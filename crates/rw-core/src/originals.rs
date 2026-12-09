//! The user's originals in a film's `assets/` (te-originals). A film's chat runs with every
//! permission, and the GUIDE's "never overwrite, replace or delete an original" is only a request.
//! So a file that arrives through the app (the Assets dock's Add or a drop, an attachment the
//! Director imports) is made read-only, which turns away an in-place re-encode (`ffmpeg -y`), a
//! write over it (the chat's Write tool, PowerShell's Set-Content, Python) and an ordinary delete
//! (`del`, `Remove-Item`, `os.remove`). It also gets a second name in `.reelwright/originals/`: a
//! hard link, the same bytes on disk, so it costs no space while the asset is there. A tool that
//! deletes or replaces read-only files anyway (Git Bash's `rm` and `cp -f`, Node's unlink, any
//! `-Force` or `/f`) takes only the name in `assets/`; the bytes stay under the second name, and
//! the Assets dock offers to put the file back, or to let it go and free the space.
//!
//! Not covered: a tool that clears the read-only flag and then writes into the file changes the
//! bytes under both names (they are one file). A film in a OneDrive folder gets the flag but no
//! second name (OneDrive would upload it twice), and so does a drive without hard links (FAT,
//! exFAT). The disk layer accepts exactly this pair of links (`disk::kept_original`).
use crate::assets::valid_component;
use crate::dirs::disk;
use crate::project::Project;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr::from_ref,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_DISPOSITION_INFO,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo,
    GetFileInformationByHandle, SetFileInformationByHandle,
};

/// Where the second names live, film-relative.
pub const STORE: &str = ".reelwright/originals";

/// A file's identity on its volume; None for a reparse point or a file Windows can't describe.
pub(crate) fn identity(file: &File) -> Option<(u32, u32, u32)> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is live and i is initialized writable storage.
    let read = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } != 0;
    (read && i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
        .then_some((i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow))
}

/// Open a name to read its identity or change its attributes, without following a link.
fn attributes(path: &Path, write: bool) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | if write { FILE_WRITE_ATTRIBUTES } else { 0 })
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Two names of one plain file.
fn same(a: &Path, b: &Path) -> bool {
    match (attributes(a, false), attributes(b, false)) {
        (Ok(a), Ok(b)) => identity(&a).is_some() && identity(&a) == identity(&b),
        _ => false,
    }
}

/// How many names the file has: 2 for an original and its second name; more when something
/// outside the film holds it too, as the Recycle Bin does after Explorer's Delete.
fn links(file: &File) -> u32 {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is live and i is initialized writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 { 0 } else { i.nNumberOfLinks }
}

/// Set or clear a file's read-only flag through a handle opened with FILE_WRITE_ATTRIBUTES.
/// (`File::set_permissions` would send no attributes at all, "leave them", for a file whose only
/// one was read-only.)
pub(crate) fn set_read_only(file: &File, on: bool) -> Result<()> {
    let now = file.metadata()?.file_attributes();
    let attrs = if on { now | FILE_ATTRIBUTE_READONLY } else { now & !FILE_ATTRIBUTE_READONLY };
    let info = FILE_BASIC_INFO { FileAttributes: if attrs == 0 { FILE_ATTRIBUTE_NORMAL } else { attrs }, ..Default::default() };
    // SAFETY: the handle is live and info is a complete FILE_BASIC_INFO; zero times are unchanged.
    let done = unsafe { SetFileInformationByHandle(file.as_raw_handle(), FileBasicInfo, from_ref(&info).cast(), size_of::<FILE_BASIC_INFO>() as u32) };
    ensure!(done != 0, "set the read-only flag: {}", std::io::Error::last_os_error());
    Ok(())
}

/// Delete one name of a file through a handle (clearing its read-only flag first).
fn delete_name(path: &Path) -> Result<()> {
    let file = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    ensure!(file.metadata()?.is_file() && identity(&file).is_some(), "{} is not a plain file", path.display());
    set_read_only(&file, false)?;
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is live and was opened with DELETE.
    let done = unsafe { SetFileInformationByHandle(file.as_raw_handle(), FileDispositionInfo, from_ref(&disposition).cast(), size_of::<FILE_DISPOSITION_INFO>() as u32) };
    ensure!(done != 0, "delete {}: {}", path.display(), std::io::Error::last_os_error());
    Ok(())
}

/// True when the folder sits inside a OneDrive folder (as rw_studio::location says it). The
/// film's folder comes canonical (`\\?\C:\...`); the environment's roots don't.
fn in_onedrive(path: &Path) -> bool {
    let lower = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\");
        let s = match s.strip_prefix(r"\\?\UNC\") {
            Some(unc) => format!(r"\\{unc}"),
            None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned(),
        };
        s.trim_end_matches('\\').to_lowercase()
    };
    let here = lower(path);
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(root) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
            let root = lower(&root);
            if !root.is_empty() && (here == root || here.starts_with(&format!("{root}\\"))) {
                return true;
            }
        }
    }
    path.components().any(|c| c.as_os_str().to_string_lossy().to_lowercase().starts_with("onedrive"))
}

/// A name for `name` that neither folder has: `interview (earlier).mov`, `interview (earlier 2).mov`.
fn free_name(dirs: &[&Path], name: &str, word: &str) -> Result<String> {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (1..1000)
        .map(|n| if n == 1 { format!("{stem} ({word}){ext}") } else { format!("{stem} ({word} {n}){ext}") })
        .find(|c| valid_component(c) && dirs.iter().all(|d| matches!(fs::symlink_metadata(d.join(c)), Err(e) if e.kind() == ErrorKind::NotFound)))
        .context("no free name")
}

/// The name in `assets/` an asset path gives, when it's a file directly inside it.
fn top_level(file: &str) -> Result<&str> {
    file.strip_prefix("assets/").filter(|n| valid_component(n)).context("Choose a file directly inside assets/.")
}

/// Make a file that has just arrived in `assets/` (directly inside it, as `name`) read-only and
/// give it its second name. Best effort: an import never fails because of it.
pub(crate) fn keep(project: &Project, assets: &disk::ProjectDir, name: &str, hash: &str) {
    let _ = (|| -> Result<()> {
        let path = assets.path().join(name);
        let file = attributes(&path, true)?;
        ensure!(file.metadata()?.is_file() && identity(&file).is_some(), "not a plain file");
        set_read_only(&file, true)?;
        if in_onedrive(&project.dir) {
            return Ok(());
        }
        let store = project.root.sub(Path::new(STORE), true)?.for_publish()?;
        let link = store.path().join(name);
        if same(&path, &link) {
            return Ok(());
        }
        // An earlier original kept under this name (its asset was deleted outside the app) stays
        // kept, under a name of its own, unless it is these very bytes added again.
        if let Ok(earlier) = fs::symlink_metadata(&link) {
            let again = earlier.is_file()
                && fs::metadata(&path).is_ok_and(|m| m.len() == earlier.len())
                // Still the "copy" step of the add that keeps it: a large earlier original says how far its hash
                // has got, so a slow disk isn't taken for a stuck engine (timeline-ui's review 6).
                && File::open(&link)
                    .map_err(anyhow::Error::from)
                    .and_then(|f| crate::project::hash_reader(crate::assets::saying(f, "copy", &format!("assets/{name}"), earlier.len())))
                    .is_ok_and(|h| h == hash);
            if again {
                delete_name(&link)?;
            } else {
                let aside = free_name(&[store.path(), assets.path()], name, "earlier")?;
                fs::rename(&link, store.path().join(aside))?;
            }
        }
        fs::hard_link(&path, &link)?;
        Ok(())
    })();
}

/// After a Library copy of a film (Duplicate, Short, or Add folder of a film's folder), which leaves `.reelwright/originals/` out
/// so the copy doesn't hold a second full copy of every original: each original the copy has as
/// the source keeps it gets its second name in the copy too. An original the source keeps but no
/// longer has in `assets/` stays with the source, to put back there. Best effort, like `keep`.
pub fn relink_copy(source: &Path, copy: &Path) {
    let _ = (|| -> Result<()> {
        let kept = source.join(STORE);
        let Ok(entries) = fs::read_dir(&kept) else { return Ok(()) };
        if in_onedrive(copy) {
            return Ok(());
        }
        let mut store = None;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| valid_component(n)) else { continue };
            if !same(&source.join("assets").join(name), &kept.join(name)) {
                continue;
            }
            let asset = copy.join("assets").join(name);
            let (Ok(a), Ok(k)) = (fs::symlink_metadata(&asset), fs::metadata(kept.join(name))) else { continue };
            if !a.is_file() || a.len() != k.len() {
                continue;
            }
            if store.is_none() {
                store = Some(disk::ProjectDir::root(copy, false)?.sub(Path::new(STORE), true)?.for_publish()?);
            }
            let held = store.as_ref().expect("store held");
            if let Ok(f) = attributes(&asset, true) {
                let _ = set_read_only(&f, true);
            }
            let _ = fs::hard_link(&asset, held.path().join(name));
        }
        Ok(())
    })();
}

/// The kept originals whose name in `assets/` no longer holds them: `deleted` (nothing there) or
/// `changed` (another file there), each with its size, for the Assets dock.
pub fn missing(project: &Project) -> Vec<Value> {
    let Ok(store) = project.root.sub(Path::new(STORE), false) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(store.path()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| valid_component(n)).collect();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let Ok(kept) = attributes(&store.path().join(&name), false) else { continue };
        let (Ok(meta), Some(id)) = (kept.metadata(), identity(&kept)) else { continue };
        if !meta.is_file() {
            continue;
        }
        let state = match attributes(&project.dir.join("assets").join(&name), false) {
            Err(e) if e.kind() == ErrorKind::NotFound => "deleted",
            Err(_) => continue,
            Ok(now) if identity(&now) == Some(id) => continue,
            Ok(_) => "changed",
        };
        out.push(json!({ "file": format!("assets/{name}"), "state": state, "size": meta.len() }));
    }
    out
}

/// Put a kept original back in `assets/` under its name (read-only again). Another file there now
/// is kept beside it as `<name> (changed)`.
pub fn restore(project: &Project, file: &str) -> Result<()> {
    let name = top_level(file)?;
    let gone = || "Reelwright keeps no original of that file.";
    let store = project.root.sub(Path::new(STORE), false).context(gone())?.for_publish()?;
    let link = store.path().join(name);
    let kept = attributes(&link, false).context(gone())?;
    ensure!(kept.metadata()?.is_file() && identity(&kept).is_some(), "{}", gone());
    let assets = project.root.sub(Path::new("assets"), true)?.for_publish()?;
    let dest = assets.path().join(name);
    match attributes(&dest, false) {
        Ok(now) if identity(&now) == identity(&kept) => {}
        Ok(now) => {
            ensure!(now.metadata()?.is_file(), "Something other than a file is in its place in assets/.");
            drop(now);
            let aside = free_name(&[assets.path(), store.path()], name, "changed")?;
            fs::rename(&dest, assets.path().join(aside))?;
            put_back(&project.dir, &store, &link, &kept, &dest)?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => put_back(&project.dir, &store, &link, &kept, &dest)?,
        Err(e) => return Err(e.into()),
    }
    set_read_only(&attributes(&dest, true)?, true)
}

/// Give the kept original its name in `assets/` again. When nothing else holds it, that is a
/// link. When something outside the film still does (the Recycle Bin, after Explorer's Delete), a
/// third name would leave a file the disk check refuses, so its bytes are copied in, checked, and
/// paired anew; the Recycle Bin keeps its own. The copy is staged in the film's folder, as an add's
/// is (crate::assets::STAGED), and named in `assets/` only once it is checked: a put-back that is
/// stopped part way (the Studio stops an engine that goes quiet) leaves nothing in `assets/`, and the
/// next read of the folder clears the staged copy.
fn put_back(film: &Path, store: &disk::ProjectDir, link: &Path, kept: &File, dest: &Path) -> Result<()> {
    if links(kept) <= 1 {
        return Ok(fs::hard_link(link, dest)?);
    }
    let name = dest.file_name().context("name")?.to_string_lossy().into_owned();
    // A large original on a slow disk keeps saying how far it has got (crate::assets::saying), so the Studio
    // doesn't take the copy for a stalled engine.
    let shown = format!("assets/{name}");
    crate::assets::step(json!({"step": "restore", "file": shown}));
    let hash = |f: File| -> Result<String> {
        let bytes = f.metadata()?.len();
        crate::project::hash_reader(crate::assets::saying(f, "restore", &shown, bytes))
    };
    // Dropped on any error before it's named in assets/, the staged copy is deleted.
    let mut staged = tempfile::Builder::new().prefix(crate::assets::STAGED).tempfile_in(film)?;
    let mut from = File::open(link)?;
    let bytes = from.metadata()?.len();
    std::io::copy(&mut crate::assets::saying(&mut from, "restore", &shown, bytes), &mut staged)?;
    staged.as_file().sync_all()?;
    ensure!(hash(staged.reopen()?)? == hash(File::open(link)?)?, "The copy put back does not match the original.");
    staged.persist_noclobber(dest).map_err(|e| e.error).context("Something else is now in its place in assets/.")?;
    // Pair the copy: the old second name steps aside, then goes once the new one is in place.
    let old = store.path().join(free_name(&[store.path()], &name, "replaced")?);
    fs::rename(link, &old)?;
    if let Err(e) = fs::hard_link(dest, link) {
        let _ = fs::rename(&old, link);
        return Err(e.into());
    }
    let _ = delete_name(&old);
    Ok(())
}

/// Let a kept original go: its second name is deleted, which frees its space unless something
/// else (the Recycle Bin, a copy put back meanwhile) still holds it.
pub fn forget(project: &Project, file: &str) -> Result<()> {
    let name = top_level(file)?;
    let store = project.root.sub(Path::new(STORE), false).context("Reelwright keeps no original of that file.")?.for_publish()?;
    let link = store.path().join(name);
    ensure!(!same(&link, &project.dir.join("assets").join(name)), "That original is still in the film's assets. Remove it there instead.");
    delete_name(&link)
}

/// After the app's own Remove took `name` out of `assets/`: its second name goes too, when it is
/// the same file (`id`, read before the removal).
pub(crate) fn removed(project: &Project, name: &str, id: Option<(u32, u32, u32)>) {
    let Ok(store) = project.root.sub(Path::new(STORE), false) else {
        return;
    };
    let link = store.path().join(name);
    if id.is_some() && attributes(&link, false).ok().as_ref().and_then(identity) == id {
        let _ = delete_name(&link);
    }
}
