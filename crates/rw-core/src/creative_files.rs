//! Project files shared by the creative-session host and its preview URI handler.
//! File responses keep an admitted handle, so playback never reopens a supplied path.
use crate::{
    assets::valid_component,
    dirs::disk::{self, ProjectDir},
    project,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const ANCHOR: &str = "!directory-anchor";
const JOURNAL: &str = "restore.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub path: String,
    pub kind: &'static str,
    pub bytes: u64,
    pub modified_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub turn_id: String,
    pub created_ms: u64,
    pub file_count: usize,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Contents {
    sha256: String,
    bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema: u32,
    version: Version,
    directories: Vec<String>,
    files: BTreeMap<String, Contents>,
}

pub(crate) fn safe_relative(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(valid_component)
}

fn kind(path: &str) -> Option<&'static str> {
    match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "svg" => Some("image"),
        "mp4" | "m4v" | "webm" | "mov" | "ogv" => Some("video"),
        _ => None,
    }
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn under<'a>(root: &ProjectDir, relative: &'a str, create: bool) -> Result<(ProjectDir, &'a str)> {
    ensure!(
        safe_relative(relative),
        "Invalid project-relative filename."
    );
    let (parent, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    Ok((root.sub(Path::new(parent), create)?, name))
}

/// Valid paths use forward slashes, beginning with out/ or work/previews/.
pub fn open_candidate(project: &Path, relative: &str) -> Result<File> {
    ensure!(
        relative
            .strip_prefix("out/")
            .or_else(|| relative.strip_prefix("work/previews/"))
            .is_some_and(safe_relative)
            && kind(relative).is_some(),
        "Choose a listed project preview."
    );
    open_project_file(project, relative)
}

/// Open the exact deliverable chosen for export. Documents, audio and other
/// output formats can be copied even when the viewer has no built-in decoder.
pub fn open_output(project: &Path, relative: &str) -> Result<File> {
    ensure!(
        relative.strip_prefix("out/").is_some_and(safe_relative),
        "Choose a file under out/."
    );
    open_project_file(project, relative)
}

pub(crate) fn open_project_file(project: &Path, relative: &str) -> Result<File> {
    let root = ProjectDir::root(project, false)?;
    let (parent, name) = under(&root, relative, false)?;
    disk::project_snapshot(&parent.path().join(name))
}

/// Read the current directory contents each time. A file still open for writing
/// becomes available on a later refresh without hiding other completed previews.
pub fn candidates(project: &Path) -> Result<Vec<Candidate>> {
    let root = ProjectDir::root(project, false)?;
    let mut found = Vec::new();
    for section in ["out", "work/previews"] {
        let admitted = match root.sub(Path::new(section), false) {
            Ok(dir) => dir,
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut dirs = vec![(section.to_owned(), admitted)];
        while let Some((prefix, dir)) = dirs.pop() {
            for entry in fs::read_dir(dir.path())? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str().filter(|s| valid_component(s)) else {
                    continue;
                };
                let relative = format!("{prefix}/{name}");
                let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if !disk::cloud::eligible(&entry.path(), &meta).unwrap_or(false) {
                    continue;
                }
                if meta.is_dir() {
                    if let Ok(child) = dir.sub(Path::new(name), false) {
                        dirs.push((relative, child));
                    }
                } else if let Some(kind) = kind(name) {
                    let Ok(pin) = disk::project_inspect(&entry.path()) else {
                        continue;
                    };
                    let meta = pin.metadata()?;
                    found.push(Candidate {
                        path: relative,
                        kind,
                        bytes: meta.len(),
                        modified_ms: millis(meta.modified()?),
                    });
                }
            }
        }
    }
    found.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.path.cmp(&b.path)));
    Ok(found)
}

struct Store {
    root: ProjectDir,
    state: ProjectDir,
    blobs: ProjectDir,
    versions: ProjectDir,
    _lock: File,
}

impl Store {
    fn open(project: &Path) -> Result<Self> {
        let root = ProjectDir::root(project, false)?.for_publish()?;
        let state = root
            .sub(Path::new(".reelwright/creative"), true)?
            .for_publish()?;
        let lock = disk::project_regular(&state.path().join("files.lock"), true, false, true)?;
        lock.try_lock()
            .context("Another output snapshot or restore is in progress.")?;
        let blobs = state.sub(Path::new("blobs"), true)?.for_publish()?;
        let versions = state.sub(Path::new("versions"), true)?.for_publish()?;
        let store = Self {
            root,
            state,
            blobs,
            versions,
            _lock: lock,
        };
        store.finish_restore()?;
        Ok(store)
    }

    fn version_path(&self, turn: &str) -> Result<std::path::PathBuf> {
        ensure!(
            !turn.is_empty() && turn.len() <= 4096 && !turn.chars().any(char::is_control),
            "Provide the creative turn id."
        );
        Ok(self
            .versions
            .path()
            .join(format!("{:x}.json", Sha256::digest(turn.as_bytes()))))
    }

    fn read_manifest(&self, path: &Path) -> Result<Manifest> {
        let m: Manifest = serde_json::from_reader(disk::project_snapshot(path)?)?;
        ensure!(
            m.schema == 1 && self.version_path(&m.version.turn_id)? == path,
            "Invalid output version."
        );
        ensure!(
            m.version.file_count == m.files.len()
                && m.files
                    .values()
                    .try_fold(0u64, |sum, f| sum.checked_add(f.bytes))
                    == Some(m.version.bytes),
            "Invalid output version totals."
        );
        let mut paths = BTreeSet::new();
        for name in m.directories.iter().chain(m.files.keys()) {
            ensure!(
                safe_relative(name) && paths.insert(name.to_lowercase()),
                "Invalid or duplicate output path."
            );
        }
        for data in m.files.values() {
            ensure!(
                data.sha256.len() == 64 && data.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid output content hash."
            );
        }
        Ok(m)
    }
}

pub fn prepare(project: &Path) -> Result<()> {
    let store = Store::open(project)?;
    for dir in ["assets", "work/previews", "out"] {
        store.root.sub(Path::new(dir), true)?;
    }
    Ok(())
}

pub fn versions(project: &Path) -> Result<Vec<Version>> {
    let store = Store::open(project)?;
    let mut versions = Vec::new();
    for entry in fs::read_dir(store.versions.path())? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            versions.push(store.read_manifest(&path)?.version);
        }
    }
    versions.sort_by(|a, b| {
        b.created_ms
            .cmp(&a.created_ms)
            .then(a.turn_id.cmp(&b.turn_id))
    });
    Ok(versions)
}

// Hold every source and ancestor until the manifest is published. Recheck each
// directory's members after streaming to catch concurrent additions.
struct Tree {
    dirs: BTreeMap<String, (ProjectDir, BTreeSet<String>)>,
    files: BTreeMap<String, File>,
}

fn names(dir: &ProjectDir) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(dir.path())? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Unreadable output filename."))?;
        if name == ANCHOR {
            continue;
        }
        ensure!(valid_component(&name), "Invalid output filename {name:?}.");
        names.insert(name);
    }
    Ok(names)
}

impl Tree {
    fn pin(root: ProjectDir) -> Result<Self> {
        let mut tree = Self {
            dirs: BTreeMap::new(),
            files: BTreeMap::new(),
        };
        let mut stack = vec![(String::new(), root)];
        while let Some((prefix, dir)) = stack.pop() {
            let members = names(&dir)?;
            for name in &members {
                let key = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let path = dir.path().join(name);
                let meta = fs::symlink_metadata(&path)?;
                ensure!(
                    disk::cloud::eligible(&path, &meta)?,
                    "Unsafe output entry {key:?}."
                );
                if meta.is_dir() {
                    stack.push((key, dir.sub(Path::new(name), false)?));
                } else {
                    tree.files
                        .insert(key, disk::project_regular(&path, false, false, false)?);
                }
            }
            tree.dirs.insert(prefix, (dir, members));
        }
        Ok(tree)
    }

    fn verify(&self) -> Result<()> {
        for (dir, members) in self.dirs.values() {
            ensure!(
                *members == names(dir)?,
                "Output files changed during capture. Retry the snapshot."
            );
        }
        Ok(())
    }
}

fn copy_hash(reader: &mut File, writer: &mut File) -> Result<Contents> {
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut bytes = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        bytes += n as u64;
    }
    writer.sync_all()?;
    Ok(Contents {
        sha256: hex::encode(hash.finalize()),
        bytes,
    })
}

/// The first completed capture of a turn wins, including an empty output tree.
/// Replaying that turn returns its existing version without rereading live output.
pub fn snapshot(project: &Path, turn_id: &str) -> Result<Version> {
    let store = Store::open(project)?;
    let path = store.version_path(turn_id)?;
    if present(&path)? {
        return Ok(store.read_manifest(&path)?.version);
    }
    let mut tree = Tree::pin(store.root.sub(Path::new("out"), false)?)?;
    let mut files = BTreeMap::new();
    let mut bytes = 0u64;
    for (name, source) in &mut tree.files {
        let mut temp = tempfile::NamedTempFile::new_in(store.blobs.path())?;
        let data = copy_hash(source, temp.as_file_mut())?;
        let dest = store.blobs.path().join(&data.sha256);
        if present(&dest)? {
            ensure!(
                project::project_hash(&dest)? == data.sha256,
                "Archived output content changed."
            );
        } else {
            temp.persist_noclobber(&dest)?;
        }
        bytes = bytes
            .checked_add(data.bytes)
            .context("Output snapshot is too large.")?;
        files.insert(name.clone(), data);
    }
    tree.verify()?;
    let version = Version {
        turn_id: turn_id.into(),
        created_ms: millis(SystemTime::now()),
        file_count: files.len(),
        bytes,
    };
    let directories = tree
        .dirs
        .keys()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    let manifest = Manifest {
        schema: 1,
        version: version.clone(),
        directories,
        files,
    };
    let mut tmp = tempfile::NamedTempFile::new_in(store.versions.path())?;
    serde_json::to_writer(&mut tmp, &manifest)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(version)
}

#[derive(Serialize, Deserialize)]
struct Restore {
    transaction: String,
    turn_id: String,
}

impl Store {
    fn verify_tree(&self, dir: ProjectDir, manifest: &Manifest) -> Result<()> {
        let mut tree = Tree::pin(dir)?;
        ensure!(
            tree.dirs
                .keys()
                .filter(|p| !p.is_empty())
                .eq(manifest.directories.iter())
                && tree.files.keys().eq(manifest.files.keys()),
            "The staged restore changed."
        );
        for (name, file) in &mut tree.files {
            ensure!(
                file.metadata()?.len() == manifest.files[name].bytes
                    && project::hash_reader(file)? == manifest.files[name].sha256,
                "Restored output {name:?} differs from the turn snapshot."
            );
        }
        tree.verify()
    }

    // The prepared directory and displaced output live beside the recovery
    // record on the same volume. Directory renames expose a whole generation.
    // A crash between renames can be resumed without spending another turn.
    fn finish_restore(&self) -> Result<()> {
        let journal = self.state.path().join(JOURNAL);
        if !present(&journal)? {
            return Ok(());
        }
        let op: Restore = serde_json::from_reader(disk::project_snapshot(&journal)?)?;
        ensure!(
            valid_component(&op.transaction) && op.transaction.starts_with("swap-"),
            "Invalid restore transaction."
        );
        let manifest = self.read_manifest(&self.version_path(&op.turn_id)?)?;
        let tx = self
            .state
            .sub(Path::new(&op.transaction), false)?
            .for_publish()?;
        let new = tx.path().join("new");
        let old = tx.path().join("old");
        let out = self.root.path().join("out");
        if present(&new)? {
            self.verify_tree(tx.sub(Path::new("new"), false)?, &manifest)?;
            if !present(&old)? {
                let original = Tree::pin(self.root.sub(Path::new("out"), false)?)?;
                original.verify()?;
                drop(original);
                fs::rename(&out,&old).context("Could not set aside the current output. Close any editor writing out/ and retry.")?;
            }
            ensure!(
                !present(&out)?,
                "Another process created out/ during restore. Its files were preserved."
            );
            fs::rename(&new, &out)
                .context("The output restore is pending. Retry to finish publishing it.")?;
        } else {
            self.verify_tree(self.root.sub(Path::new("out"), false)?, &manifest)?;
        }
        if present(&old)? {
            // The private transaction directory is pinned and this fixed child
            // is checked. Windows remove_dir_all removes links without following them.
            drop(tx.sub(Path::new("old"), false)?);
            fs::remove_dir_all(&old)
                .context("Close any open output file and retry the pending restore.")?;
        }
        fs::remove_file(journal)?;
        let tx_path = tx.path().to_owned();
        drop(tx);
        // Publishing the version succeeded; cleaning an empty private directory
        // afterwards is housekeeping. Its permanent NTFS anchor is disposable.
        let _ = fs::remove_file(tx_path.join(ANCHOR));
        let _ = fs::remove_dir(tx_path);
        Ok(())
    }
}

pub fn restore(project: &Path, turn_id: &str) -> Result<Version> {
    let store = Store::open(project)?;
    let manifest = store.read_manifest(&store.version_path(turn_id)?)?;
    let temp = tempfile::Builder::new()
        .prefix("swap-")
        .tempdir_in(store.state.path())?;
    let name = temp
        .path()
        .file_name()
        .and_then(|v| v.to_str())
        .context("Invalid restore directory.")?
        .to_owned();
    let tx = store.state.sub(Path::new(&name), false)?;
    let new = tx.sub(Path::new("new"), true)?;
    for dir in &manifest.directories {
        new.sub(Path::new(dir), true)?;
    }
    for (relative, data) in &manifest.files {
        let (dir, leaf) = under(&new, relative, false)?;
        let mut dest = disk::project_regular(&dir.path().join(leaf), true, true, false)?;
        let mut blob =
            disk::project_regular(&store.blobs.path().join(&data.sha256), false, false, false)?;
        let actual = copy_hash(&mut blob, &mut dest)?;
        ensure!(
            actual.sha256 == data.sha256 && actual.bytes == data.bytes,
            "Archived content for {relative:?} changed."
        );
    }
    drop(new);
    drop(tx);
    // Keep the source directory alive before publishing its recovery record.
    // A crash here leaves an unreferenced staging directory, never a half-written out/.
    let prepared = temp.keep();
    if let Err(e) = project::write(
        &store.state.path().join(JOURNAL),
        &Restore {
            transaction: name,
            turn_id: turn_id.into(),
        },
    ) {
        let _ = fs::remove_dir_all(prepared);
        return Err(e);
    }
    store.finish_restore()?;
    Ok(manifest.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creative_output_snapshots_restore_exactly_and_candidates_remain_live() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        prepare(root)?;
        fs::create_dir_all(root.join("out/cards/empty"))?;
        fs::write(root.join("out/cards/hero.png"), b"first picture")?;
        fs::write(root.join("out/credits.txt"), b"all credits")?;
        fs::write(root.join("work/previews/rough.mp4"), b"draft movie")?;
        fs::write(root.join("assets/input.jpg"), b"source")?;
        assert_eq!(candidates(root)?.len(), 2);
        let first = snapshot(root, "turn:one")?;
        assert_eq!(first.file_count, 2);
        fs::write(root.join("out/cards/hero.png"), b"replacement")?;
        fs::remove_file(root.join("out/credits.txt"))?;
        fs::remove_dir(root.join("out/cards/empty"))?;
        fs::write(root.join("out/final.mp4"), b"movie")?;
        assert_eq!(snapshot(root, "turn:one")?, first);
        let second = snapshot(root, "turn:two")?;
        assert_eq!(candidates(root)?.len(), 3);
        assert_eq!(restore(root, "turn:one")?, first);
        assert_eq!(fs::read(root.join("out/cards/hero.png"))?, b"first picture");
        assert!(root.join("out/cards/empty").is_dir());
        assert!(root.join("out/credits.txt").is_file());
        assert!(!root.join("out/final.mp4").exists());
        assert_eq!(
            fs::read(root.join("work/previews/rough.mp4"))?,
            b"draft movie"
        );
        assert_eq!(fs::read(root.join("assets/input.jpg"))?, b"source");
        assert_eq!(versions(root)?.len(), 2);
        assert_eq!(restore(root, "turn:two")?, second);
        assert_eq!(candidates(root)?.len(), 3);
        Ok(())
    }

    #[test]
    fn creative_file_admission_refuses_escape_and_preserves_previous_output() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        prepare(&root)?;
        let sentinel = temp.path().join("private.png");
        fs::write(&sentinel, b"outside")?;
        let out = root.join("out");
        fs::write(out.join("good.png"), b"good")?;
        snapshot(&root, "safe")?;
        fs::hard_link(&sentinel, out.join("alias.png"))?;
        for path in [
            "out/alias.png",
            "out/../private.png",
            "assets/input.jpg",
            "out/a:b.png",
            "out\\alias.png",
            "work/previews/../../private.png",
        ] {
            assert!(open_candidate(&root, path).is_err(), "{path}");
        }
        assert_eq!(candidates(&root)?.len(), 1);
        assert!(snapshot(&root, "invalid").is_err());
        assert!(restore(&root, "safe").is_err());
        assert_eq!(fs::read(&sentinel)?, b"outside");
        fs::remove_file(out.join("alias.png"))?;
        prepare(&root)?;
        assert_eq!(versions(&root)?.len(), 1);
        assert_eq!(fs::read(out.join("good.png"))?, b"good");
        let outside_dir = temp.path().join("outside");
        fs::create_dir(&outside_dir)?;
        fs::write(outside_dir.join("private.png"), b"private")?;
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(out.join("redirect"))
            .arg(&outside_dir)
            .output()?;
        ensure!(
            status.status.success(),
            "Could not create the junction fixture"
        );
        assert!(open_output(&root, "out/redirect/private.png").is_err());
        assert!(snapshot(&root, "junction").is_err());
        assert_eq!(candidates(&root)?.len(), 1);
        assert_eq!(versions(&root)?.len(), 1);
        Ok(())
    }
}
