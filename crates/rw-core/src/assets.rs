//! Local user media. The manifest is a snapshot of originals, while costly derivatives are
//! reusable across project-relative filenames. The caller holds the film lock in `Project`.
mod media;
pub(crate) mod svg;
#[doc(hidden)]
pub use media::{picture_decoder, picture_scale};
#[doc(hidden)]
pub use svg::render_svg_rgba;

use crate::dirs::{check_file_if_present, disk, pin_sidecar};
use crate::project::{self, Project};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FILE_WRITE_ATTRIBUTES, FileDispositionInfo, SetFileInformationByHandle,
    },
};

const INDEX: &str = "asset-index.json";
const EXTRACTOR_VERSION: u32 = 3;
const ANCHOR: &str = "!directory-anchor";
/// A file with a step that was stopped at its time limit (media::Limits) isn't read again for this long, unless it
/// or the tools change: every bin call reads the folder, and each would wait out the limit again.
const STOPPED_KEPT_S: u64 = 60 * 60;

static STEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `rw assets … --steps` (0.8.1): before each file and each step of reading it, print
/// `{"event":"asset_step","step":…,"file"?:…,"limit_ms"?:…}` on stdout, so the Studio can say what is being read and
/// stop an engine that says nothing for longer than the step's limit. The reply is still the last line.
pub fn report_steps() {
    STEPS.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn step(mut event: Value) {
    if STEPS.load(std::sync::atomic::Ordering::Relaxed) {
        event["event"] = json!("asset_step");
        let _ = crate::child::progress(&event);
    }
}

/// How often a long hash or copy says how far it has got (timeline-core's review M1, 0.8.1): every GiB read, or every
/// 30 s, whichever comes first. Outside a step with its own limit the Studio stops an engine that says nothing for
/// 10 min, so without these a large file on a slow disk (a 300 GB clip on a hard disk) was stopped on every read.
pub(crate) const SAY_EVERY: (u64, Duration) = (1 << 30, Duration::from_secs(30));

/// A reader that says how far it has got: `say(bytes read so far)` once `every.0` more bytes have been read, or
/// `every.1` has passed, since it last said so. A read that never returns says nothing, so a stalled disk is still
/// stopped.
pub(crate) struct Saying<R, F: FnMut(u64)> {
    inner: R,
    every: (u64, Duration),
    done: u64,
    said: (u64, Instant),
    say: F,
}

impl<R, F: FnMut(u64)> Saying<R, F> {
    pub(crate) fn new(inner: R, every: (u64, Duration), say: F) -> Self {
        Self { inner, every, done: 0, said: (0, Instant::now()), say }
    }
}

impl<R: Read, F: FnMut(u64)> Read for Saying<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if n > 0 && (self.done - self.said.0 >= self.every.0 || self.said.1.elapsed() >= self.every.1) {
            (self.say)(self.done);
            self.said = (self.done, Instant::now());
        }
        Ok(n)
    }
}

/// `inner`, read with a step line `{"step":…,"file":…,"done_bytes":…,"bytes":…}` as it goes (`SAY_EVERY`).
pub(crate) fn saying<'a, R: Read>(inner: R, step_name: &'a str, file: &'a str, bytes: u64) -> Saying<R, impl FnMut(u64) + 'a> {
    Saying::new(inner, SAY_EVERY, move |done| step(json!({"step": step_name, "file": file, "done_bytes": done, "bytes": bytes})))
}

/// `project::pin_hashed`, saying how far the hash has got.
fn pin_hashed_saying(path: &Path, step_name: &str, file: &str) -> Result<(File, String)> {
    let pin = disk::project_regular(path, false, false, false)?;
    let bytes = pin.metadata()?.len();
    let hash = project::hash_reader(saying(&pin, step_name, file, bytes))?;
    Ok((pin, hash))
}

/// What a stopped `rw assets` call can leave behind, cleared by the next read of the folder (timeline-core's review
/// L2, L3). Every `rw assets` call holds the film's lock, and only these calls make these names, so whatever is
/// found under them now was left by a call that was stopped:
/// - `STAGED`: a copy being added (import_file) or put back (crate::originals), staged in the film's folder;
/// - `.tmp` and six letters (tempfile's names) in a file's `asset-cache` folder: the scratch folder a read works in
///   (the sound it decodes for speech recognition, the poster before it's published) and receipts being written.
pub(crate) const STAGED: &str = ".rw-asset-copy-";

fn sweep_stopped(project: &Project) {
    let swept = |dir: &Path, left: &dyn Fn(&str) -> bool| {
        let Ok(list) = fs::read_dir(dir) else { return };
        for entry in list.flatten() {
            let name = entry.file_name();
            if !name.to_str().is_some_and(left) {
                continue;
            }
            // A link is removed as a link: neither call follows one.
            let _ = match entry.file_type() {
                Ok(t) if t.is_dir() => fs::remove_dir_all(entry.path()),
                _ => fs::remove_file(entry.path()),
            };
        }
    };
    swept(project.root.path(), &|name| name.starts_with(STAGED));
    let scratch = |name: &str| {
        name.strip_prefix(".tmp").is_some_and(|rest| {
            let rest = rest.split('.').next().unwrap_or(rest);
            rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    };
    // Opened as the rest of rw opens a film's folders (timeline-ui's review 4): an asset-cache that is a link (a
    // junction to a folder elsewhere), or a file's folder in it that is one, is refused and left alone, so the sweep
    // never reaches outside the film. The read then refuses the linked asset-cache itself ("unsafe directory").
    let Ok(cache) = project.root.sub(Path::new("asset-cache"), false) else { return };
    let Ok(list) = fs::read_dir(cache.path()) else { return };
    for entry in list.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if let Ok(id) = cache.sub(Path::new(&entry.file_name()), false) {
            swept(id.path(), &scratch);
        }
    }
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

struct Source {
    parent: disk::ProjectDir,
    relative: String,
    name: String,
}

impl Source {
    fn path(&self) -> PathBuf {
        self.parent.path().join(&self.name)
    }
}

// Keep hashes bound to their bytes until the complete manifest is published, including the
// surviving duplicate when one alias is removed. Directory handles retain the entire parent chain.
struct Entry {
    source: Source,
    file: File,
    row: Value,
}

pub(crate) fn valid_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.eq_ignore_ascii_case(ANCHOR)
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|s| {
                matches!(
                    s,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

pub fn source_kind(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "mpeg" | "mpg" | "mts" | "m2ts" | "ts"
        | "mxf" | "wmv" | "3gp" | "ogv" => "video",
        "png" | "jpeg" | "jpg" | "webp" | "bmp" | "tif" | "tiff" | "gif" | "heic" | "heif"
        | "avif" => "photo",
        "mp3" | "m4a" | "wav" | "aif" | "aiff" | "aac" | "flac" | "ogg" | "oga" | "opus"
        | "wma" => "audio",
        "svg" => "logo",
        "ttf" | "otf" => "font",
        "cube" => "lut",
        "pdf" | "txt" | "md" | "doc" | "docx" | "rtf" | "csv" | "srt" | "vtt" | "json" | "xls"
        | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" => "document",
        _ => "other",
    }
}

fn role<'a>(relative: &str, kind: &'a str) -> &'a str {
    let folder = relative.split('/').nth(1).unwrap_or("");
    match kind {
        "audio" if folder.eq_ignore_ascii_case("music") => "music",
        "photo" if folder.eq_ignore_ascii_case("logos") => "logo",
        _ => kind,
    }
}

fn collect(root: disk::ProjectDir) -> Result<Vec<Source>> {
    let mut dirs = vec![(root, String::from("assets"))];
    let mut sources = Vec::new();
    while let Some((parent, prefix)) = dirs.pop() {
        for entry in fs::read_dir(parent.path())? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("An asset filename is not valid Unicode."))?;
            if name.eq_ignore_ascii_case(ANCHOR) {
                continue;
            }
            ensure!(valid_component(&name), "Invalid asset filename: {name:?}");
            let relative = format!("{prefix}/{name}");
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push((parent.sub(Path::new(&name), false)?, relative));
            } else {
                // The regular-file check opens the leaf itself with OPEN_REPARSE_POINT.
                sources.push(Source {
                    parent: parent.clone(),
                    relative,
                    name,
                });
            }
        }
    }
    sources.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(sources)
}

fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

fn read_cache(cache: &disk::ProjectDir, receipt: &Path, revision: &Value) -> Result<Option<Value>> {
    let saved = match project::read(receipt) {
        Ok(v) => v,
        Err(e) if missing(&e) || e.downcast_ref::<serde_json::Error>().is_some() => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let result = &saved["result"];
    // A result with a stopped step is kept a while as it is (STOPPED_KEPT_S); other failed results are read again.
    let kept = saved["stopped_at"].as_u64().is_some_and(|at| now_s().saturating_sub(at) < STOPPED_KEPT_S);
    if saved["revision"] != *revision
        || (!kept && !result["warnings"].as_array().is_some_and(Vec::is_empty))
        || (!kept && result["transcript"]["status"] == "unavailable")
        || result["transcript"]["words"].as_array().is_none()
        || saved["result_hash"].as_str() != Some(project::digest(result)?.as_str())
    {
        return Ok(None);
    }
    match result.get("poster") {
        Some(Value::Null) => (),
        Some(p) if p == "poster.jpg" => {
            match project::project_hash(&cache.path().join("poster.jpg")) {
                Ok(hash) if Some(hash.as_str()) == saved["poster_hash"].as_str() => (),
                Ok(_) => return Ok(None),
                Err(e) if missing(&e) => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(result.clone()))
}

fn analysis(
    cache: &disk::ProjectDir,
    path: &Path,
    kind: &str,
    ffmpeg: Option<&Path>,
    revision: &Value,
) -> Result<Value> {
    // Only fixed, engine-owned filenames enter the derived store. A source's display name never
    // becomes a cache path, and a cached poster pointer never selects an arbitrary file to open.
    let receipt = cache.path().join(format!("analysis-{kind}.json"));
    if let Some(result) = read_cache(cache, &receipt, revision)? {
        return Ok(result);
    }
    let scratch = tempfile::tempdir_in(cache.path())?;
    let scratch_dir = cache
        .sub(
            Path::new(
                scratch
                    .path()
                    .file_name()
                    .context("missing temporary folder name")?,
            ),
            false,
        )?
        .for_publish()?;
    let result = media::extract(path, kind, ffmpeg, scratch_dir.path())?;
    let poster_hash = match result.get("poster") {
        Some(Value::Null) => None,
        Some(p) if p == "poster.jpg" => {
            let mut input =
                disk::project_regular(&scratch_dir.path().join("poster.jpg"), false, false, false)?;
            let mut temp = tempfile::NamedTempFile::new_in(cache.path())?;
            std::io::copy(&mut input, &mut temp)?;
            temp.as_file().sync_all()?;
            temp.rewind()?;
            let hash = project::hash_reader(temp.as_file())?;
            let path = cache.path().join("poster.jpg");
            check_file_if_present(&path)?;
            // A read again (a clip with no speech or a warning is read on each visit) makes the same picture: the
            // poster already there is kept as it is, so opening a film never rewrites its files (0.9.2 newcomer).
            match project::project_hash(&path) {
                Ok(old) if old == hash => drop(temp),
                Ok(_) => _ = temp.persist(&path)?,
                Err(e) if missing(&e) => _ = temp.persist(&path)?,
                Err(e) => return Err(e),
            }
            Some(hash)
        }
        _ => anyhow::bail!("The asset extractor returned an invalid poster name."),
    };
    check_file_if_present(&receipt)?;
    let stopped = result["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(media::was_stopped)));
    let saved = json!({
        "revision":revision, "result_hash": project::digest(&result)?, "result":result, "poster_hash":poster_hash,
        "stopped_at": stopped.then(now_s)
    });
    write_if_changed(&receipt, &saved)?;
    Ok(result)
}

/// Writes `value` unless the file already holds it, so a read that finds nothing new leaves the film's files (and
/// their times, which the Library shows as "last edited") as they were.
fn write_if_changed(path: &Path, value: &Value) -> Result<()> {
    match project::read(path) {
        Ok(old) if old == *value => Ok(()),
        Ok(_) => project::write(path, value),
        Err(e) if missing(&e) || e.downcast_ref::<serde_json::Error>().is_some() => project::write(path, value),
        Err(e) => Err(e),
    }
}

fn assets_dir(project: &Project) -> Result<disk::ProjectDir> {
    let index = project.dir.join(INDEX);
    check_file_if_present(&index)?;
    // After a completed scan, an unavailable root must not replace the last good manifest
    // with an empty one. Ordinary removals of individual dropped files still reconcile.
    let first_scan = !index.try_exists()?;
    project.root.sub(Path::new("assets"), first_scan)
}

fn scan(project: &Project, ffmpeg: Option<&Path>) -> Result<Vec<Entry>> {
    sweep_stopped(project);
    let sources = collect(assets_dir(project)?)?;
    let cache = project.root.sub(Path::new("asset-cache"), true)?;
    let ffmpeg_pin = ffmpeg.map(|path| pin_sidecar(path, "ffmpeg")).transpose()?;
    let ffmpeg_hash = ffmpeg_pin.as_ref().map(project::hash_reader).transpose()?;
    let speech = sources
        .iter()
        .any(|s| matches!(source_kind(&s.name), "audio" | "video"))
        .then(media::recognizer_identity)
        .flatten();
    let mut memo = HashMap::<(String, &str), Value>::new();
    let mut entries = Vec::with_capacity(sources.len());
    for source in sources {
        step(json!({"step":"file","file":source.relative}));
        let path = source.path();
        let (file, id) = pin_hashed_saying(&path, "file", &source.relative)?;
        let kind = source_kind(&source.name);
        let key = (id.clone(), kind);
        let mut row = match memo.get(&key) {
            Some(result) => result.clone(),
            None => {
                let dir = cache.sub(Path::new(&id), true)?.for_publish()?;
                let uses_decoder = matches!(kind, "video" | "photo" | "audio" | "logo");
                let uses_speech = matches!(kind, "video" | "audio");
                let raster = matches!(kind, "photo" | "video")
                    || (kind == "logo" && !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")));
                let revision = json!({
                    "extractor": if raster { EXTRACTOR_VERSION } else { 2 },
                    "ffmpeg": if uses_decoder { ffmpeg_hash.as_ref() } else { None },
                    "speech": if uses_speech { speech.as_ref() } else { None }
                });
                let result = analysis(&dir, &path, kind, ffmpeg, &revision)?;
                memo.insert(key, result.clone());
                result
            }
        };
        row["kind"] = json!(role(&source.relative, row["kind"].as_str().unwrap_or(kind)));
        if !row["poster"].is_null() {
            row["poster"] = json!(format!("asset-cache/{id}/poster.jpg"));
        }
        row["id"] = json!(id);
        row["file"] = json!(source.relative);
        row["size"] = json!(file.metadata()?.len());
        entries.push(Entry { source, file, row });
    }
    Ok(entries)
}

fn publish(project: &Project, entries: &[Entry]) -> Result<Value> {
    let index = json!({"version":1,"assets":entries.iter().map(|e| &e.row).collect::<Vec<_>>()});
    let path = project.dir.join(INDEX);
    check_file_if_present(&path)?;
    write_if_changed(&path, &index)?;
    // Not in the published index: the originals deleted or replaced outside the app, for the dock.
    Ok(json!({"ok":true,"index":index,"originals":crate::originals::missing(project)}))
}

pub fn index(project: &Project, ffmpeg: Option<&Path>) -> Result<Value> {
    publish(project, &scan(project, ffmpeg)?)
}

/// A request-bound Make must use the original indexed files. Compare current
/// sources without publishing a new manifest or regenerating media derivatives.
pub fn check_retry_sources(project: &Project) -> Result<()> {
    let index = project::read(&project.dir.join(INDEX))?;
    let rows = index["assets"].as_array().context("Invalid asset index.")?;
    let sources = collect(project.root.sub(Path::new("assets"), false)?)?;
    let changed = "The asset folder changed since this writer request. Refresh the assets and start a new request.";
    ensure!(rows.len() == sources.len(), "{changed}");
    for (row, source) in rows.iter().zip(sources) {
        ensure!(row["file"] == source.relative && row["id"] == project::project_hash(&source.path())?, "{changed}");
    }
    Ok(())
}

pub fn add(project: &Project, source: &Path, ffmpeg: Option<&Path>) -> Result<Value> {
    let path = std::path::absolute(source)?;
    ensure!(
        matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
        "Choose a file on a local drive."
    );
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|n| valid_component(n))
        .context("Choose a file with a valid asset name.")?;
    let _source_parent =
        disk::ProjectDir::root(path.parent().context("File has no parent.")?, false)?;
    let shown = format!("assets/{name}");
    step(json!({"step":"copy","file":shown}));
    let (file, expected) = pin_hashed_saying(&path, "copy", &shown)?;
    import_file(project,name,file,&expected,ffmpeg)
}

pub(crate) fn add_granted(project:&Project, attachment:&rw_agents::attachments::Attachment, ffmpeg:Option<&Path>)->Result<Value>{
    ensure!(valid_component(&attachment.name) && attachment.id.len()==64 &&
        attachment.id.bytes().all(|b|b.is_ascii_digit() || matches!(b,b'a'..=b'f')),
        "Invalid granted attachment identity.");
    let suffix=Path::new(&attachment.name).extension().and_then(OsStr::to_str).context("Choose an attachment with a filename extension.")?.to_ascii_lowercase();
    let leaf=format!("{}.{suffix}",attachment.id);
    ensure!(attachment.path==format!("attachments/{leaf}"),"The attachment does not belong to this film.");
    let dir=project.root.sub(Path::new("attachments"),false)?;
    let shown=format!("assets/{}",attachment.name);
    step(json!({"step":"copy","file":shown}));
    let (file,actual)=pin_hashed_saying(&dir.path().join(leaf),"copy",&shown)?;
    ensure!(actual==attachment.id && file.metadata()?.len()==attachment.bytes,"The attachment changed after it was selected.");
    import_file(project,&attachment.name,file,&actual,ffmpeg)
}

fn import_file(project:&Project,name:&str,mut file:File,expected:&str,ffmpeg:Option<&Path>)->Result<Value>{
    let dir = assets_dir(project)?.for_publish()?;
    let dest = dir.path().join(name);
    let shown = format!("assets/{name}");
    let added = match pin_hashed_saying(&dest, "copy", &shown) {
        Ok((_pin, actual)) => {
            ensure!(expected == actual, "Another asset already uses the filename {name:?}.");
            false
        }
        Err(e) if missing(&e) => {
            // Still the "copy" step that add() and add_granted() announced. Stage in the film root. A partial copy cannot be indexed as a dropped asset; one a stopped add
            // leaves there is cleared by the next read (sweep_stopped).
            let mut temp = tempfile::Builder::new().prefix(STAGED).tempfile_in(&project.dir)?;
            file.rewind()?;
            let bytes = file.metadata()?.len();
            std::io::copy(&mut saying(&mut file, "copy", &shown, bytes), &mut temp)?;
            temp.as_file().sync_all()?;
            match temp.persist_noclobber(&dest) {
                Ok(_) => true,
                Err(e) if e.error.kind() == ErrorKind::AlreadyExists => false,
                Err(e) => return Err(e.into()),
            }
        }
        Err(e) => return Err(e),
    };
    // The user's original: read-only, with a second name to put it back from (crate::originals).
    crate::originals::keep(project, &dir, name, expected);
    let indexed = (|| {
        let (_imported, actual) = pin_hashed_saying(&dest, "copy", &shown)?;
        ensure!(
            actual == expected,
            "Another asset already uses the filename {name:?}."
        );
        index(project, ffmpeg)
    })();
    let mut result = match indexed {
        Ok(index) => index,
        // A successful no-clobber publish already changed the film's asset folder.
        Err(_) if added => json!({"ok":true,"index_updated":false,
            "message":"The asset was added. Check the asset folder and refresh the asset index."}),
        Err(error) => return Err(error),
    };
    result["file_changed"] = json!(added);
    Ok(result)
}

fn contains_id(v: &Value, id: &str) -> bool {
    match v {
        Value::String(s) => s == id,
        Value::Array(a) => a.iter().any(|v| contains_id(v, id)),
        Value::Object(o) => o.values().any(|v| contains_id(v, id)),
        _ => false,
    }
}

pub fn remove(
    project: &Project,
    file: &str,
    expected_id: &str,
    ffmpeg: Option<&Path>,
) -> Result<Value> {
    ensure!(
        expected_id.len() == 64
            && expected_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Expected a lowercase SHA-256 asset id."
    );
    let suffix = file
        .strip_prefix("assets/")
        .context("Choose a file inside assets/.")?;
    ensure!(
        suffix.split('/').all(valid_component),
        "Choose an indexed asset pathname."
    );
    let mut entries = scan(project, ffmpeg)?;
    let Some(at) = entries.iter().position(|e| e.source.relative == file) else {
        // Refuse case/spelling aliases of a real file instead of reporting removal.
        ensure!(
            !entries
                .iter()
                .any(|e| e.source.relative.eq_ignore_ascii_case(file)),
            "Use the exact indexed asset pathname."
        );
        let mut result = publish(project, &entries)?;
        result["file_changed"] = json!(false);
        return Ok(result);
    };
    let target = entries.remove(at);
    ensure!(
        target.row["id"] == expected_id,
        "The asset has changed since you reviewed it."
    );
    let alternate = entries
        .iter()
        .any(|e| e.row["id"] == expected_id && e.row["kind"] == target.row["kind"]);
    if !alternate {
        let path = project.dir.join("script.json");
        match project::read(&path) {
            Ok(script) => ensure!(
                script["version"] != 2 || !contains_id(&script, expected_id),
                "This asset is still used by the film. Replace its reference before removing the last copy."
            ),
            Err(e) if missing(&e) => (),
            Err(e) => return Err(e),
        }
    }
    drop(target.file);
    let path = target.source.path();
    let mut options = OpenOptions::new();
    options
        .access_mode(GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let pin = disk::checked_regular(options, &path, true, true)?;
    step(json!({"step":"remove","file":file}));
    let bytes = pin.metadata()?.len();
    ensure!(
        project::hash_reader(saying(&pin, "remove", file, bytes))? == expected_id,
        "The asset changed before removal."
    );
    // An original the app keeps is read-only (crate::originals), which Windows won't delete.
    let id = crate::originals::identity(&pin);
    let read_only = pin.metadata()?.permissions().readonly();
    if read_only {
        crate::originals::set_read_only(&pin, false)?;
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Mark the exact opened and hashed file for deletion. A swapped pathname cannot select
    // another user's file, and an interrupted publication is repaired by the next full scan.
    let removed = unsafe {
        SetFileInformationByHandle(
            pin.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if removed == 0 {
        let error = std::io::Error::last_os_error();
        if read_only {
            let _ = crate::originals::set_read_only(&pin, true);
        }
        return Err(error).context("remove indexed asset");
    }
    drop(pin);
    if let Some(name) = file.strip_prefix("assets/").filter(|n| !n.contains('/')) {
        crate::originals::removed(project, name, id);
    }
    // The verified pathname has already been unlinked. A denied manifest
    // rename cannot turn that user-visible effect into a failed/no-op edit.
    let mut result = publish(project, &entries).unwrap_or_else(|_| json!({
        "ok":true, "index_updated":false,
        "message":"The asset was removed. Close any file using the index, then refresh the asset index."
    }));
    result["file_changed"] = json!(true);
    Ok(result)
}

#[cfg(test)]
mod saying_tests {
    use super::*;

    /// A disk that hands over 64 KiB every 20 ms: about 3 MB/s.
    struct Slow(u64);
    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(20));
            let n = buf.len().min(64 << 10).min(self.0 as usize);
            buf[..n].fill(7);
            self.0 -= n as u64;
            Ok(n)
        }
    }

    /// Timeline-core's review M1: a hash of a large file on a slow disk keeps saying how far it has got, so the
    /// Studio's watch (its clock starts again at every line) never takes it for a stalled engine. Here the time rule
    /// is 300 ms (30 s in the engine) and the byte rule 64 MiB (1 GiB): the slow read never reaches the byte rule,
    /// and still says so at least every 300 ms and one read.
    #[test]
    fn a_slow_hash_keeps_saying_how_far_it_has_got() {
        let total = 6u64 << 20;
        let started = Instant::now();
        let mut said = Vec::<(Duration, u64)>::new();
        let hash = project::hash_reader(Saying::new(Slow(total), (64 << 20, Duration::from_millis(300)), |done| {
            said.push((started.elapsed(), done))
        }))
        .unwrap();
        let took = started.elapsed();
        assert_eq!(hash, project::hash_reader(std::io::repeat(7).take(total)).unwrap(), "the hash read through it differs");
        assert!(took > Duration::from_millis(1500), "the slow disk was not slow: {took:?}");
        assert!(said.len() >= 4, "{} lines in {took:?}: {said:?}", said.len());
        let mut last = (Duration::ZERO, 0);
        for &(at, done) in said.iter().chain([(took, total)].iter()) {
            assert!(at - last.0 <= Duration::from_millis(300 + 150), "silent from {:?} to {at:?}: {said:?}", last.0);
            assert!(done > last.1 || at == took, "it said {done} bytes after {}", last.1);
            last = (at, done);
        }
    }

    /// The byte rule: a fast read says so every `every.0` bytes, and not between.
    #[test]
    fn a_fast_hash_says_so_every_so_many_bytes() {
        let mut said = Vec::new();
        let mut reader = Saying::new(std::io::repeat(1).take(10 << 20), (4 << 20, Duration::from_secs(3600)), |done| said.push(done));
        std::io::copy(&mut reader, &mut std::io::sink()).unwrap();
        assert_eq!(said, [4 << 20, 8 << 20]);
    }
}
