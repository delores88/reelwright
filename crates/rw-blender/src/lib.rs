//! Windows headless Blender spike. Every run is bound to the S5-installed pin.
mod catalog;
mod process;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::{NamedTempFile, TempDir};

const DRIVER: &str = include_str!("../blender/driver.py");
const OVERLAP: &str = include_str!("../blender/overlap.py");
pub const VERSION: &str = "4.5.16";
const BLENDER_EXE: &str = "installed/blender/4.5.16/blender-4.5.16-windows-x64/blender.exe";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub template: Template,
    pub width: u32,
    pub height: u32,
    pub first: u32,
    pub last: u32,
    pub samples: u32,
    /// Optional ceiling on Cycles worker threads. Omit to use Blender's automatic setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_limit: Option<std::num::NonZeroUsize>,
    /// Packed .blend file relative to the shot JSON, or an absolute path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<PathBuf>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Template {
    Turntable,
    Blend,
}

impl Shot {
    fn validate(&self) -> Result<()> {
        ensure!(
            (16..=8192).contains(&self.width) && (16..=8192).contains(&self.height),
            "width and height must be 16–8192 pixels"
        );
        ensure!(
            self.first > 0
                && self.last >= self.first
                && self.last <= 1_048_574
                && self.last - self.first < 10_000,
            "invalid frame interval"
        );
        ensure!(
            (1..=4096).contains(&self.samples),
            "invalid Cycles sample count"
        );
        ensure!(
            self.blend.is_some() == (self.template == Template::Blend),
            "the blend template requires exactly one blend path"
        );
        Ok(())
    }
}

fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
}

fn atomic_json(path: &Path, data: &Value) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    serde_json::to_writer(&mut file, data)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn digest(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .with_context(|| format!("occupied slot or job: {}", path.display()))?;
    Ok(file)
}

fn check_png(path: &Path, width: u32, height: u32) -> Result<()> {
    let mut file = File::open(path)?;
    let mut header = [0; 24];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..16] == b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
        "bad PNG header"
    );
    ensure!(
        header[16..20] == width.to_be_bytes() && header[20..24] == height.to_be_bytes(),
        "unexpected PNG dimensions"
    );
    file.seek(SeekFrom::End(-12))?;
    let mut tail = [0; 12];
    file.read_exact(&mut tail)?;
    ensure!(&tail == b"\0\0\0\0IEND\xaeB\x60\x82", "PNG did not finish");
    Ok(())
}

fn frame_paths(job: &Path, frame: u32) -> (PathBuf, PathBuf) {
    (
        job.join(format!("frame-{frame:06}.png")),
        job.join(format!("frame-{frame:06}.json")),
    )
}

fn complete(job: &Path, frame: u32, shot: &Shot) -> Result<bool> {
    let (path, receipt) = frame_paths(job, frame);
    if !path.try_exists()? || !receipt.try_exists()? {
        return Ok(false);
    }
    let receipt = read_json(&receipt)?;
    Ok(receipt["frame"] == frame
        && check_png(&path, shot.width, shot.height).is_ok()
        && receipt["sha256"].as_str() == Some(digest(&path)?.as_str()))
}

/// The spike intentionally serializes local hardware use across projects and
/// independent component roots. Process death releases both OS-backed locks.
pub struct Driver {
    catalog: catalog::Catalog,
    slot: PathBuf,
}

impl Driver {
    /// Forward the running Reelwright host version to the component verifier.
    /// `signature` is the catalog's signature file, or `-` for none (a release
    /// whose rw-components pins the catalog's SHA-256).
    pub fn from_components(
        root: &Path,
        manifest: &Path,
        signature: &Path,
        app_version: &str,
    ) -> Result<Self> {
        let catalog = catalog::Catalog::new(root, manifest, signature, app_version)?;
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA missing")?)
            .join("Reelwright/locks");
        fs::create_dir_all(&dir)?;
        Ok(Self {
            catalog,
            slot: dir.join("blender-local.lock"),
        })
    }

    pub fn fetch(&self) -> Result<()> {
        self.catalog.operation("fetch")
    }

    pub fn devices(&self, stop: &AtomicBool, mut event: impl FnMut(&Value)) -> Result<()> {
        let _slot = lock(&self.slot)?;
        let temp = tempfile::tempdir()?;
        self.run(&temp, json!({"mode":"devices"}), stop, |e| {
            event(e);
            Ok(())
        })
    }

    pub fn render(
        &self,
        spec: &Path,
        out: &Path,
        device: &str,
        stop: &AtomicBool,
        mut event: impl FnMut(&Value),
    ) -> Result<()> {
        let shot: Shot = serde_json::from_reader(File::open(spec)?)?;
        shot.validate()?;
        let _slot = lock(&self.slot)?;
        fs::create_dir_all(out)?;
        let out = out.canonicalize()?;
        let _job = lock(&out.join("render.lock"))?;
        let manifest = out.join("job.json");
        if !manifest.try_exists()? {
            for entry in fs::read_dir(&out)? {
                ensure!(
                    entry?.file_name() == "render.lock",
                    "use an empty output directory for a new job"
                );
            }
        }
        let template = shot
            .blend
            .as_ref()
            .map(|path| spec.parent().unwrap_or(Path::new("")).join(path));
        let blend_hash = template.as_deref().map(digest).transpose()?;
        let identity = json!({
            "schema":1, "shot":shot, "blendSha256":blend_hash, "device":device,
            "blender":VERSION, "driverSha256":hex::encode(Sha256::digest([DRIVER, OVERLAP].concat()))
        });
        if manifest.try_exists()? {
            ensure!(
                read_json(&manifest)? == identity,
                "job inputs changed; use a fresh output directory"
            );
        } else {
            atomic_json(&manifest, &identity)?;
        }
        // Publish job identity before creating large private copies. A killed
        // copy can be retried against the same inputs and never becomes a frame.
        let temp = tempfile::Builder::new()
            .prefix("rw-run-")
            .tempdir_in(&out)?;
        let run_name = temp
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .context("run identifier")?;
        let active = out.join("active.json");
        if let Some(src) = template {
            let private_copy = temp.path().join("template.blend");
            fs::copy(&src, &private_copy)
                .with_context(|| format!("copying template {}", src.display()))?;
            ensure!(
                Some(digest(&private_copy)?) == blend_hash,
                "template changed during private copy"
            );
        }
        let mut frames = Vec::new();
        for f in shot.first..=shot.last {
            if complete(&out, f, &shot)? {
                event(&json!({"kind":"resumed_frame","frame":f}));
            } else {
                frames.push(f);
            }
        }
        let selected = out.join("selected.json");
        let requested = if selected.try_exists()? {
            read_json(&selected)?
                .as_str()
                .context("invalid device receipt")?
                .to_owned()
        } else {
            device.to_owned()
        };
        let threads = shot.thread_limit.map(|limit| {
            std::thread::available_parallelism().map_or(limit.get(), |n| n.get().min(limit.get()))
        });
        let request = json!({"mode":"render","shot":shot,"device":requested,"threads":threads,"frames":frames});
        let mut cursor = 0;
        atomic_json(&active, &json!(run_name))?;
        let result = self.run(&temp, request, stop, |e| {
            if e["kind"] == "selected" {
                let backend = e["device"]["backend"].as_str().context("missing backend")?;
                let id = e["device"]["id"].as_str().context("missing device id")?;
                atomic_json(&selected, &json!(format!("{backend}:{id}")))?;
            }
            if e["kind"] == "frame" {
                let frame = *frames.get(cursor).context("extra frame event")?;
                ensure!(e["frame"] == frame, "unexpected frame event");
                let src = temp.path().join(format!("frame-{frame}.png"));
                check_png(&src, shot.width, shot.height)?;
                let hash = digest(&src)?;
                let (png, receipt) = frame_paths(&out, frame);
                fs::rename(src, &png)?;
                atomic_json(&receipt, &json!({"frame":frame,"sha256":hash,"seconds":e["seconds"],"device":e["device"]}))?;
                cursor += 1;
            }
            event(e);
            Ok(())
        });
        let cleanup = fs::remove_file(&active);
        result?;
        cleanup.context("clearing the finished render marker")?;
        ensure!(
            cursor == frames.len(),
            "Blender exited with missing frame receipts"
        );
        Ok(())
    }

    fn run(
        &self,
        temp: &TempDir,
        req: Value,
        stop: &AtomicBool,
        mut consume: impl FnMut(&Value) -> Result<()>,
    ) -> Result<()> {
        let root = temp.path();
        fs::write(root.join("driver.py"), DRIVER)?;
        fs::write(root.join("overlap.py"), OVERLAP)?;
        atomic_json(&root.join("request.json"), &req)?;
        let log = root.join("events.jsonl");
        File::create(&log)?;
        let args: Vec<OsString> = [
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--offline-mode",
            "--python-exit-code",
            "17",
            "--python",
            "driver.py",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let process = process::Process::spawn(&self.catalog.executable()?, &args, root)
            .context("starting Blender")?;
        let mut reader = BufReader::new(File::open(log)?);
        let mut done = false;
        let mut error = None;
        loop {
            if stop.load(Ordering::Relaxed) || root.join("cancel").try_exists()? {
                process.cancel()?;
                bail!("render cancelled; committed frames are ready to resume");
            }
            let status = process.status(75)?;
            loop {
                let position = reader.stream_position()?;
                let mut line = String::new();
                let len = (&mut reader).take(65537).read_line(&mut line)?;
                ensure!(len <= 65536, "oversized Blender event");
                if !line.ends_with('\n') {
                    ensure!(status.is_none() || len == 0, "truncated Blender event");
                    reader.seek(SeekFrom::Start(position))?;
                    break;
                }
                let message: Value = serde_json::from_str(&line)?;
                if message["kind"] == "done" {
                    done = true;
                }
                if message["kind"] == "error" {
                    error = message["message"].as_str().map(str::to_owned);
                }
                consume(&message)?;
            }
            if let Some(code) = status {
                ensure!(
                    code == 0 && done && error.is_none(),
                    "Blender exit {code}: {}",
                    error.as_deref().unwrap_or("no successful completion event")
                );
                return Ok(());
            }
        }
    }
}

pub fn cancel(job: &Path) -> Result<()> {
    let marker = read_json(&job.join("active.json")).context("no active render")?;
    let run = marker.as_str().context("invalid run identifier")?;
    ensure!(
        run.strip_prefix("rw-run-")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        "invalid run identifier"
    );
    // A previous run's marker cannot cancel a later run with a new private directory.
    fs::write(job.join(run).join("cancel"), [])?;
    Ok(())
}
