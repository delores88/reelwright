//! Admission of the installed compositor and exactly one flat, owner-bound scene package.
use rw_bridge::protocol::{InputFile, JobSpec, codes, render_plan};
use rw_bridge::transfer::pin_plan_entry as pin;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::Path,
    process::Command,
};

fn digest(file: &mut File) -> Option<(u64, String)> {
    let mut sha = Sha256::new();
    let size = std::io::copy(file, &mut sha).ok()?;
    Some((size, format!("{:x}", sha.finalize())))
}

fn runtime(root: &Path) -> Option<(Vec<File>, String, String)> {
    let folder = pin(root, true)?;
    let mut motion = pin(&root.join("rw-motion.exe"), false)?;
    let mut ffmpeg = pin(&root.join("ffmpeg.exe"), false)?;
    let (motion_size, motion_hash) = digest(&mut motion)?;
    let (decoder_size, decoder_hash) = digest(&mut ffmpeg)?;
    (motion_size > 0 && decoder_size > 0).then_some((
        vec![folder, motion, ffmpeg],
        motion_hash,
        decoder_hash,
    ))
}

pub fn capability(root: &Path) -> Option<String> {
    let (_, motion, decoder) = runtime(root)?;
    Some(render_plan::capability(&motion, &decoder))
}

pub fn available(root: &Path) -> bool {
    ["rw-motion.exe", "ffmpeg.exe"].iter().all(|name| {
        pin(&root.join(name), false)
            .and_then(|file| file.metadata().ok())
            .is_some_and(|meta| meta.len() > 0)
    })
}

/// Keep the package, executable and decoder identities stable until the process exits.
pub struct Admitted {
    _pins: Vec<File>,
    worker: std::path::PathBuf,
    folder: std::path::PathBuf,
}

impl Admitted {
    pub fn open(
        worker: &Path,
        folder: &Path,
        spec: &JobSpec,
        files: &[InputFile],
    ) -> Result<Self, &'static str> {
        let (motion, decoder) = render_plan::runtimes(spec).ok_or(codes::BAD_REQUEST)?;
        let (mut pins, actual_motion, actual_decoder) =
            runtime(worker).ok_or(codes::PROGRAM_MISSING)?;
        if actual_motion != motion || actual_decoder != decoder {
            return Err(codes::PROGRAM_MISSING);
        }
        let jobs = folder.parent().ok_or(codes::INPUT_MISMATCH)?;
        let input = folder.join("in");
        let output = folder.join("out");
        for dir in [jobs, folder, &input, &output] {
            pins.push(pin(dir, true).ok_or(codes::INPUT_MISMATCH)?);
        }
        if fs::read_dir(&output)
            .map_err(|_| codes::STORAGE)?
            .next()
            .is_some()
        {
            return Err(codes::INPUT_MISMATCH);
        }
        let mut present = std::collections::BTreeSet::new();
        for entry in fs::read_dir(&input).map_err(|_| codes::INPUT_MISMATCH)? {
            present.insert(
                entry
                    .map_err(|_| codes::INPUT_MISMATCH)?
                    .file_name()
                    .into_string()
                    .map_err(|_| codes::INPUT_MISMATCH)?,
            );
        }
        let mut plan = None;
        for item in files {
            if !rw_bridge::protocol::safe_file_name(&item.name) || !present.remove(&item.name) {
                return Err(codes::INPUT_MISMATCH);
            }
            let mut file = pin(&input.join(&item.name), false).ok_or(codes::INPUT_MISMATCH)?;
            let (size, hash) = digest(&mut file).ok_or(codes::INPUT_MISMATCH)?;
            if item.size != size || item.sha256 != hash {
                return Err(codes::INPUT_MISMATCH);
            }
            if item.name == "plan.json" {
                if size == 0 || size > render_plan::MAX_PLAN_BYTES {
                    return Err(codes::BAD_REQUEST);
                }
                file.rewind().map_err(|_| codes::STORAGE)?;
                plan = Some(
                    serde_json::from_reader::<_, serde_json::Value>((&mut file).take(size))
                        .map_err(|_| codes::BAD_REQUEST)?,
                );
            }
            pins.push(file);
        }
        let plan = plan.ok_or(codes::INPUT_MISMATCH)?;
        if !present.is_empty()
            || !render_plan::inventory(&plan, files)
            || plan["motion_sha256"] != motion
            || plan["ffmpeg_sha256"] != decoder
        {
            return Err(codes::INPUT_MISMATCH);
        }
        let scratch = folder.join("scratch");
        match fs::create_dir(&scratch) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(codes::STORAGE),
        }
        pins.push(pin(&scratch, true).ok_or(codes::STORAGE)?);
        Ok(Self {
            _pins: pins,
            worker: worker.to_owned(),
            folder: folder.to_owned(),
        })
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(self.worker.join("rw-motion.exe"));
        cmd.args(["render-plan", "--input"])
            .arg(self.folder.join("in/plan.json"))
            .arg("--output")
            .arg(self.folder.join("out"))
            .arg("--ffmpeg")
            .arg(self.worker.join("ffmpeg.exe"))
            .env("TMP", self.folder.join("scratch"))
            .env("TEMP", self.folder.join("scratch"))
            .current_dir(&self.folder);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> InputFile {
        fs::write(dir.join(name), bytes).unwrap();
        InputFile {
            name: name.into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        }
    }

    #[test]
    fn runtime_identity_exact_inventory_and_fixed_child_arguments_are_rechecked_at_run() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let job = root.join("jobs/request");
        let input = job.join("in");
        fs::create_dir_all(&input).unwrap();
        fs::create_dir(job.join("out")).unwrap();
        assert!(capability(root).is_none());
        let motion = file(root, "rw-motion.exe", b"motion");
        let ffmpeg = file(root, "ffmpeg.exe", b"decoder");
        let spec = render_plan::spec(&motion.sha256, &ffmpeg.sha256).unwrap();
        assert_eq!(
            capability(root).unwrap(),
            render_plan::capability(&motion.sha256, &ffmpeg.sha256)
        );
        let contents = b"fixture bytes";
        let image = file(
            &input,
            &format!("{:x}.png", Sha256::digest(contents)),
            contents,
        );
        let plan = json!({"version":2,"scene":{"id":"opening"},"inputs":[{"asset":image.sha256,"sha256":image.sha256,
            "name":image.name,"size":image.size}],"motion_sha256":motion.sha256,"ffmpeg_sha256":ffmpeg.sha256});
        let manifest = file(&input, "plan.json", &serde_json::to_vec(&plan).unwrap());
        let files = [manifest, image];
        let admitted = Admitted::open(root, &job, &spec, &files).unwrap();
        let cmd = admitted.command();
        assert_eq!(Path::new(cmd.get_program()), root.join("rw-motion.exe"));
        let args = cmd.get_args().collect::<Vec<_>>();
        assert_eq!(args.len(), 7);
        assert_eq!(Path::new(args[2]), input.join("plan.json"));
        assert_eq!(Path::new(args[4]), job.join("out"));
        assert_eq!(Path::new(args[6]), root.join("ffmpeg.exe"));
        assert!(job.join("scratch").is_dir());
        assert!(
            cmd.get_envs()
                .filter(|(k, _)| *k == "TEMP" || *k == "TMP")
                .all(|(_, v)| v.map(Path::new) == Some(job.join("scratch").as_path()))
        );
        drop(admitted);
        let extra = input.join("extra.png");
        fs::write(&extra, b"undeclared").unwrap();
        assert!(matches!(
            Admitted::open(root, &job, &spec, &files),
            Err(codes::INPUT_MISMATCH)
        ));
        fs::remove_file(extra).unwrap();
        fs::write(root.join("ffmpeg.exe"), b"updated").unwrap();
        assert!(matches!(
            Admitted::open(root, &job, &spec, &files),
            Err(codes::PROGRAM_MISSING)
        ));
    }
}
