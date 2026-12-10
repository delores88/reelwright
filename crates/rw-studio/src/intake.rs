//! A film folder's own inputs: its brief, and bringing a film kept elsewhere
//! into the Library ("Add existing folder", BRIEF item 6).
//!
//! The Library's file operations (duplicate, rename, move, archive, Recycle
//! Bin) belong to `library` and are delivered by the Codex builder; this
//! module only uses `library`'s public checks, so the two can merge cleanly.

use crate::{Result, StudioError, library, pin};
use serde::Serialize;
use std::{
    fs, io::Write,
    path::{Path, PathBuf},
};

/// A film folder the interface named: inside the Library, and a film (a
/// top-level folder with a film marker, or a folder directly in a project),
/// never the root or a project.
pub fn film_dir(root: &Path, path: &str) -> Result<PathBuf> {
    let dir = library::inside(root, Path::new(path))?;
    let root = fs::canonicalize(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    let parent = dir.parent().unwrap_or(&root);
    let top_film = parent == root && is_film(&dir);
    let in_project = parent.parent() == Some(root.as_path()) && !is_film(parent);
    if !(top_film || in_project) {
        return Err(StudioError::refused("Only a film can be made or changed here, not a project or a folder inside a film."));
    }
    Ok(dir)
}

fn is_film(dir: &Path) -> bool {
    library::FILM_MARKERS.iter().any(|m| dir.join(m).is_file())
}

/// A film's brief, as text.
pub fn brief(root: &Path, film: &str) -> Result<String> {
    let dir = film_dir(root, film)?;
    let path = dir.join("brief.md");
    if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 1024 * 1024 {
        return Err(StudioError::refused("The brief is larger than 1 MB."));
    }
    Ok(fs::read_to_string(path).unwrap_or_default())
}

/// Replace a film's brief. Making the film after this writes a new script.
pub fn set_brief(root: &Path, film: &str, text: &str) -> Result<()> {
    let dir = film_dir(root, film)?;
    if text.len() > 1024 * 1024 {
        return Err(StudioError::refused("A brief can be at most 1 MB."));
    }
    let tmp = dir.join("brief.md.tmp");
    fs::write(&tmp, format!("{}\n", text.trim_end())).map_err(|e| StudioError::io("Writing the brief", &e))?;
    fs::rename(&tmp, dir.join("brief.md")).map_err(|e| StudioError::io("Writing the brief", &e))
}

/// Files a copy leaves behind: the engine's locks, this app's logs, and a film's second names of
/// its originals (`rw_core::originals::relink_copy` makes the copy's own).
fn skip_in_copy(rel: &Path) -> bool {
    let name = rel.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(name.as_str(), ".rw-film.lock" | ".rw-stage.lock")
        || rel.starts_with(Path::new(".reelwright").join("logs"))
        || rel.starts_with(Path::new(".reelwright").join("originals"))
}

#[cfg(windows)]
fn is_link(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}
#[cfg(not(windows))]
fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

const COPY_LIMIT_FILES: u64 = 200_000;
const COPY_LIMIT_BYTES: u64 = 50 * 1024 * 1024 * 1024;
/// Folders deeper than this inside a film are not copied (and are named in the result).
const COPY_LIMIT_DEPTH: usize = 64;
/// At most this many left-out entries are named; the rest are counted.
const SKIPPED_NAMED: usize = 100;

/// A first estimate of the size, so a folder far over the limits is refused
/// before anything is copied: (entries, bytes). Links are not followed. It
/// is only an estimate; the copy counts again and names what it could not read.
fn measure(dir: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(meta) = fs::symlink_metadata(e.path()) else { continue };
            if is_link(&meta) {
                continue;
            }
            files += 1;
            if files > COPY_LIMIT_FILES {
                return (files, bytes);
            }
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

/// Something in the folder that was not copied, and why.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Skipped {
    /// The entry's path inside the film folder, with backslashes.
    pub path: String,
    /// `link` (links, junctions and mount points are never followed),
    /// `unreadable` (Windows refused to list, open or read it), `too_deep`, or
    /// `other` (neither a file nor a folder).
    pub reason: &'static str,
}

/// What Add existing folder made.
#[derive(Debug, Clone, Serialize)]
pub struct Added {
    /// The new film folder, as Explorer shows it.
    pub path: String,
    /// Files and folders copied.
    pub files: u64,
    pub bytes: u64,
    /// Entries left out (the first hundred), so a partial copy never looks complete.
    pub skipped: Vec<Skipped>,
    /// How many entries were left out in all.
    pub skipped_total: u64,
}

#[derive(Default)]
struct Copier {
    files: u64,
    bytes: u64,
    skipped: Vec<Skipped>,
    skipped_total: u64,
}

impl Copier {
    fn skip(&mut self, rel: &Path, reason: &'static str) {
        self.skipped_total += 1;
        if self.skipped.len() < SKIPPED_NAMED {
            self.skipped.push(Skipped { path: rel.display().to_string(), reason });
        }
    }
    fn skip_error(&mut self, rel: &Path, e: &std::io::Error) {
        self.skip(rel, if pin::is_not_plain(e) { "link" } else { "unreadable" });
    }
    fn count(&mut self, bytes: u64) -> Result<()> {
        self.files += 1;
        self.bytes += bytes;
        if self.files > COPY_LIMIT_FILES || self.bytes > COPY_LIMIT_BYTES {
            return Err(too_large());
        }
        Ok(())
    }

    /// Copy the held folder `src` into the held, empty folder `dst`. Each
    /// child is opened by name inside its held parent without following a
    /// link, checked on that handle, and read from that same handle. What
    /// cannot be listed, opened or read is named in the result; a failure to
    /// write the copy ends the import.
    fn tree(&mut self, src: &pin::HeldDir, dst: &pin::HeldDir, rel: &Path, depth: usize) -> Result<()> {
        let entries = match fs::read_dir(src.path()) {
            Ok(entries) => entries,
            Err(e) => {
                self.skip_error(rel, &e);
                return Ok(());
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    // A failed step ends the listing; the rest of this folder is not copied.
                    self.skip_error(&rel.join("*"), &e);
                    break;
                }
            };
            let name = entry.file_name();
            let child = rel.join(&name);
            if skip_in_copy(&child) {
                continue;
            }
            // The listing's own type, which does not follow a link; checked again on the handle.
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) => {
                    self.skip_error(&child, &e);
                    continue;
                }
            };
            if kind.is_dir() {
                if depth >= COPY_LIMIT_DEPTH {
                    self.skip(&child, "too_deep");
                    continue;
                }
                let held = match pin::child_dir(src, &name) {
                    Ok(held) => held,
                    Err(e) => {
                        self.skip_error(&child, &e);
                        continue;
                    }
                };
                self.count(0)?;
                fs::create_dir(dst.path().join(&name)).map_err(|e| StudioError::io("Copying a folder", &e))?;
                let made = pin::child_dir(dst, &name).map_err(|e| StudioError::io("Copying a folder", &e))?;
                self.tree(&held, &made, &child, depth + 1)?;
            } else if kind.is_file() {
                let (mut from, meta) = match pin::plain_file(&src.path().join(&name), false) {
                    Ok(opened) => opened,
                    Err(e) => {
                        self.skip_error(&child, &e);
                        continue;
                    }
                };
                self.count(meta.len())?;
                let dest = dst.path().join(&name);
                // create_new never opens something already there, a link included.
                let mut to = fs::OpenOptions::new().write(true).create_new(true).open(&dest).map_err(|e| StudioError::io("Copying a file", &e))?;
                if let Err(e) = std::io::copy(&mut from, &mut to) {
                    // Name the file and leave no part-copy behind. (A full disk shows here too.)
                    drop(to);
                    fs::remove_file(&dest).map_err(|e| StudioError::io("Copying a file", &e))?;
                    self.files -= 1;
                    self.bytes -= meta.len();
                    self.skip_error(&child, &e);
                    continue;
                }
                let mut times = fs::FileTimes::new();
                if let Ok(t) = meta.modified() {
                    times = times.set_modified(t);
                }
                if let Ok(t) = meta.accessed() {
                    times = times.set_accessed(t);
                }
                let _ = to.set_times(times);
            } else if kind.is_symlink() || fs::symlink_metadata(entry.path()).is_ok_and(|m| is_link(&m)) {
                self.skip(&child, "link");
            } else {
                self.skip(&child, "other");
            }
        }
        Ok(())
    }
}

fn too_large() -> StudioError {
    StudioError::refused("That folder is too large to copy here (over 50 GB or 200,000 files). Move it into the Library folder in Explorer instead.")
}

/// Reserve a new folder named `base` (or `base 2`, `base 3`, ...) directly
/// inside the held `parent`. The name is taken by creating the folder, which
/// fails when anything already has that name, so two imports can never share
/// a folder: each owns exactly the folder its own create made.
fn reserve(parent: &pin::HeldDir, base: &str) -> Result<pin::HeldDir> {
    for n in 1..=1000 {
        let name = if n == 1 { base.to_owned() } else { library::plain_name(&format!("{base} {n}"))? };
        let path = parent.path().join(&name);
        match fs::create_dir(&path) {
            Ok(()) => {
                return pin::child_dir(parent, name.as_ref()).map_err(|e| {
                    // This call made the folder: remove it only if it is still the empty folder made here
                    // (remove_dir never follows a link and never removes contents).
                    let _ = fs::remove_dir(&path);
                    StudioError::io("Making the film's folder in the Library", &e)
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(StudioError::io("Making the film's folder in the Library", &e)),
        }
    }
    Err(StudioError::refused(format!("There are too many films called \"{base}\" already.")))
}

/// Bring a film kept elsewhere into the Library: its folder is copied (the
/// original stays exactly where and as it was) into a project, under a free
/// name. With no project named, the copy goes into a project named after the
/// folder (0.9.2: every film is in a project), made when there is none.
///
/// The destination is anchored: the Library root, the project and the new
/// folder are each held open (`pin`) and must sit directly inside one
/// another, so neither a hostile project name nor a junction can send the
/// copy outside the Library. The new folder's name is reserved by creating
/// it; if the copy fails, only that folder is removed. Links (never
/// followed) and entries that could not be read are named in the result.
pub fn add_folder(root: &Path, source: &Path, project: Option<&str>) -> Result<Added> {
    let src = pin::dir(source).map_err(|_| StudioError::refused("That folder is not there any more, or it is not a folder."))?;
    library::ensure_root(root)?;
    let lib = pin::dir(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    if src.path().starts_with(lib.path()) {
        return Err(StudioError::refused("That folder is already in the Library."));
    }
    if lib.path().starts_with(src.path()) {
        return Err(StudioError::refused("That folder holds the Library itself."));
    }
    let (files, bytes) = measure(src.path());
    if files > COPY_LIMIT_FILES || bytes > COPY_LIMIT_BYTES {
        return Err(too_large());
    }
    let base = library::plain_name(&src.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Film".into()))?;
    let (p, made) = match project.filter(|p| !p.is_empty()) {
        Some(p) => (library::plain_name(p)?, false),
        None => library::ensure_project(root, &base)?,
    };
    let none = || StudioError::refused(format!("There is no project called \"{p}\"."));
    let made_dir = made.then(|| root.join(&p));
    let undo = |e: StudioError| {
        if let Some(dir) = &made_dir {
            library::remove_empty_project(dir);
        }
        e
    };
    // Directly inside the root, and not a link or junction to somewhere else.
    let project_dir = pin::child_dir(&lib, p.as_ref()).map_err(|_| undo(none()))?;
    if is_film(project_dir.path()) {
        return Err(none());
    }
    let target = match reserve(&project_dir, &base) {
        Ok(target) => target,
        Err(e) => {
            drop(project_dir);
            return Err(undo(e));
        }
    };
    let mut copy = Copier::default();
    let copied = copy.tree(&src, &target, Path::new(""), 0).and_then(|()| {
        if !is_film(target.path()) {
            // A producer's source can be any project tree. Give only the copy
            // its Library marker and leave every existing input untouched.
            let brief = target.path().join("brief.md");
            if brief.try_exists().map_err(|e| StudioError::io("Checking the film brief", &e))? {
                let mut marker = fs::File::create_new(target.path().join("film.json"))
                    .map_err(|e| StudioError::io("Marking the imported film", &e))?;
                marker.write_all(b"{}\n").map_err(|e| StudioError::io("Marking the imported film", &e))?;
            } else {
                let mut marker = fs::File::create_new(&brief).map_err(|e| StudioError::io("Creating the film brief", &e))?;
                writeln!(marker,"# {base}").map_err(|e| StudioError::io("Writing the film brief", &e))?;
            }
        }
        library::prepare_creative_folder(target.path())?;
        rw_core::originals::relink_copy(src.path(), target.path());
        Ok(())
    });
    match copied {
        Ok(()) => Ok(Added { path: library::display(target.path()), files: copy.files, bytes: copy.bytes, skipped: copy.skipped, skipped_total: copy.skipped_total }),
        Err(e) => {
            // Only the folder this call reserved is removed. Its handle is let go first.
            let mine = target.path().to_path_buf();
            drop(target);
            let _ = fs::remove_dir_all(&mine);
            drop(project_dir);
            Err(undo(e))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    /// A directory junction (no administrator rights needed), as `mklink /J` makes it.
    pub(crate) fn junction(link: &Path, target: &Path) {
        let out = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(out.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&out.stderr));
        assert!(fs::symlink_metadata(link).map(|m| is_link(&m)).unwrap_or(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use super::tests_support::junction;

    fn scratch(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rw-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))
    }

    fn old_film(base: &Path) -> PathBuf {
        let outside = base.join("Elsewhere").join("Old film");
        fs::create_dir_all(outside.join("render")).unwrap();
        fs::write(outside.join("script.json"), "{}").unwrap();
        fs::write(outside.join("render").join("s01.mp4"), b"video").unwrap();
        fs::write(outside.join(".rw-film.lock"), b"").unwrap();
        outside
    }

    /// Add folder of a film's own folder: its originals are paired in the copy as in the source
    /// (rw_core::originals), read-only, one file each; no second full copy, nothing reads as replaced.
    #[test]
    fn a_film_folder_added_to_the_library_keeps_its_originals_paired() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let id = |p: &Path| {
            let f = fs::File::open(p).unwrap();
            let mut i = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: f is live and i is writable.
            assert_ne!(unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) }, 0);
            (i.nFileIndexHigh, i.nFileIndexLow, i.nNumberOfLinks)
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let source = temp.path().join("Shop film");
        fs::create_dir_all(source.join("assets")).unwrap();
        fs::create_dir_all(source.join(".reelwright/originals")).unwrap();
        fs::write(source.join("brief.md"), "fixture").unwrap();
        fs::write(source.join("film.json"), "{}").unwrap();
        fs::write(source.join("assets/take.wav"), b"the user's take").unwrap();
        fs::hard_link(source.join("assets/take.wav"), source.join(".reelwright/originals/take.wav")).unwrap();
        fs::write(source.join(".reelwright/originals/gone.wav"), b"deleted by a chat").unwrap();
        let added = add_folder(&root, &source, None).unwrap();
        let copy = Path::new(&added.path);
        let (a, k) = (id(&copy.join("assets/take.wav")), id(&copy.join(".reelwright/originals/take.wav")));
        assert_eq!((a.0, a.1), (k.0, k.1), "the copy's second name is its own original");
        assert_eq!(a.2, 2, "one file, two names");
        assert!(fs::metadata(copy.join("assets/take.wav")).unwrap().permissions().readonly());
        assert_eq!(fs::read(copy.join("assets/take.wav")).unwrap(), b"the user's take");
        assert!(!copy.join(".reelwright/originals/gone.wav").exists());
        assert_eq!(id(&source.join("assets/take.wav")).2, 2, "the source's pair is as it was");
    }

    #[test]
    fn unmarked_production_folder_becomes_a_complete_editable_library_copy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let source = temp.path().join("Outdoor ad");
        for (name, bytes) in [("stage/compose.py", b"print('hello')".as_slice()),
            ("footage/scene.mp4", b"footage"), ("music/bed.wav", b"music"),
            ("out/edit.mp4", b"previous cut"), ("notes.txt", b"production notes")] {
            let file = source.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        let imported = add_folder(&root, &source, None).unwrap();
        assert_eq!(imported.skipped_total, 0);
        let copy = Path::new(&imported.path);
        assert_eq!(film_dir(&root,&imported.path).unwrap(), fs::canonicalize(copy).unwrap());
        for name in ["stage/compose.py","footage/scene.mp4","music/bed.wav","out/edit.mp4","notes.txt"] {
            assert_eq!(fs::read(copy.join(name)).unwrap(),fs::read(source.join(name)).unwrap());
        }
        for name in ["brief.md","assets","work",".reelwright"] {
            assert!(!source.join(name).exists(),"{name} was written to the source");
        }
        let new_film = library::new_film(&root,None,"Blank").unwrap();
        for dir in [copy, Path::new(&new_film.path)] {
            for part in ["assets","work/previews","out"] {assert!(dir.join(part).is_dir(),"{part}");}
        }
    }

    #[test]
    fn briefs_and_folders_stay_inside_the_library() {
        let base = scratch("intake");
        let root = base.join("Reelwright");
        library::new_project(&root, "Retail", None).unwrap();
        let film = library::new_film_with_brief(&root, Some("Retail"), "Shelf", Some("Make a three-scene film.")).unwrap();
        assert_eq!(brief(&root, &film.path).unwrap(), "Make a three-scene film.\n");
        set_brief(&root, &film.path, "A new brief.").unwrap();
        assert_eq!(brief(&root, "Retail/Shelf").unwrap(), "A new brief.\n");
        // A project is not a film, and nothing outside the root is reachable.
        assert!(film_dir(&root, "Retail").is_err());
        assert!(film_dir(&root, "..").is_err());
        assert!(set_brief(&root, base.to_str().unwrap(), "x").is_err());
        // Add existing folder: a film elsewhere is copied in; the original is untouched.
        let outside = old_film(&base);
        let added = add_folder(&root, &outside, Some("Retail")).unwrap();
        let added = PathBuf::from(added.path);
        assert!(added.join("render").join("s01.mp4").is_file() && !added.join(".rw-film.lock").exists());
        assert!(outside.join("script.json").is_file());
        let again = add_folder(&root, &outside, None).unwrap();
        assert_eq!(Path::new(&again.path).file_name().unwrap(), "Old film");
        assert_eq!((again.files, again.bytes, again.skipped_total), (3, 7, 0), "script.json, render, render/s01.mp4");
        let third = add_folder(&root, &outside, None).unwrap();
        assert_eq!(Path::new(&third.path).file_name().unwrap(), "Old film 2");
        assert!(add_folder(&root, &added, None).is_err(), "already in the Library");
        assert!(add_folder(&root, &base, None).is_err(), "cannot copy a parent of the Library into itself");
        let _ = fs::remove_dir_all(base);
    }

    /// Finding 1: two imports of the same name at the same moment. Before the
    /// fix the loser's create failed and its clean-up removed the winner's
    /// folder; now each reserves its own folder and both films survive.
    #[test]
    fn concurrent_imports_of_one_name_each_keep_their_own_folder() {
        let base = scratch("intake-race");
        let root = base.join("Reelwright");
        library::new_project(&root, "Retail", None).unwrap();
        let source = old_film(&base);
        for _ in 0..16 {
            fs::write(source.join("render").join(format!("s{:02}.mp4", fs::read_dir(source.join("render")).unwrap().count() + 1)), vec![7u8; 64 * 1024]).unwrap();
        }
        let rounds = 12;
        for round in 0..rounds {
            let gate = Arc::new(Barrier::new(2));
            let runs: Vec<_> = (0..2)
                .map(|_| {
                    let (gate, root, source) = (gate.clone(), root.clone(), source.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        add_folder(&root, &source, Some("Retail"))
                    })
                })
                .collect();
            let results: Vec<_> = runs.into_iter().map(|r| r.join().unwrap()).collect();
            let paths: Vec<PathBuf> = results.into_iter().map(|r| PathBuf::from(r.expect("both imports succeed").path)).collect();
            assert_ne!(paths[0], paths[1], "round {round}: each import has its own folder");
            for p in &paths {
                assert_eq!(fs::read_dir(p.join("render")).unwrap().count(), 17, "round {round}: {} is a whole copy", p.display());
            }
        }
        let films = fs::read_dir(root.join("Retail")).unwrap().flatten().filter(|e| e.path().join("script.json").is_file()).count();
        assert_eq!(films, 2 * rounds, "every import left a complete film");
        let _ = fs::remove_dir_all(base);
    }

    /// Finding 2: a hostile project name, a project that is a junction to a
    /// folder outside the Library, a junction inside the film, and a file
    /// another program holds open. Nothing lands outside the root, and what
    /// was left out is named.
    #[test]
    fn hostile_names_and_junctions_stay_inside_and_partial_reads_are_named() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = scratch("intake-hostile");
        let root = base.join("Reelwright");
        library::new_project(&root, "Retail", None).unwrap();
        let source = old_film(&base);
        let outside = base.join("Outside");
        fs::create_dir_all(&outside).unwrap();
        let before = || fs::read_dir(&outside).unwrap().count();
        for name in ["..", "../..", "..\\..", "Retail\\..\\..", "Retail/../..", "C:\\Windows", "\\\\?\\C:\\Temp", "..\\Outside", "Outside:stream", "CON", " .. ", "Retail."] {
            assert!(add_folder(&root, &source, Some(name)).is_err(), "project name {name:?} is refused");
        }
        let evil = root.join("Evil");
        junction(&evil, &outside);
        assert!(add_folder(&root, &source, Some("Evil")).is_err(), "a project that is a junction is refused");
        assert_eq!(before(), 0, "nothing was written through the junction");
        assert!(base.join("Old film").symlink_metadata().is_err() && !root.join("Old film").exists());

        // Inside the film: a junction to a secret folder, and a file held open without sharing.
        let secret = base.join("Secret");
        fs::create_dir_all(&secret).unwrap();
        fs::write(secret.join("private.txt"), b"not for the Library").unwrap();
        junction(&source.join("render").join("linked"), &secret);
        fs::write(source.join("render").join("busy.mp4"), b"held").unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(source.join("render").join("busy.mp4")).unwrap();
        let added = add_folder(&root, &source, Some("Retail")).unwrap();
        drop(held);
        let dir = PathBuf::from(&added.path);
        assert!(dir.starts_with(fs::canonicalize(&root).map(|p| PathBuf::from(library::display(&p))).unwrap()));
        assert!(!dir.join("render").join("linked").exists(), "the junction is not followed or copied");
        assert!(!dir.join("render").join("busy.mp4").exists());
        assert!(dir.join("render").join("s01.mp4").is_file());
        let mut skipped = added.skipped.clone();
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(
            skipped,
            vec![Skipped { path: "render\\busy.mp4".into(), reason: "unreadable" }, Skipped { path: "render\\linked".into(), reason: "link" }],
            "both left-out entries are named"
        );
        assert_eq!(added.skipped_total, 2);
        assert!(secret.join("private.txt").is_file(), "the outside folder is untouched");
        // Reserving a taken name never touches the folder already there.
        let lib = pin::dir(&root).unwrap();
        fs::create_dir(root.join("Taken")).unwrap();
        fs::write(root.join("Taken").join("keep.txt"), b"theirs").unwrap();
        let mine = reserve(&lib, "Taken").unwrap();
        assert!(mine.path().ends_with("Taken 2") && root.join("Taken").join("keep.txt").is_file());
        drop((mine, lib));
        let _ = fs::remove_dir_all(base);
    }
}
