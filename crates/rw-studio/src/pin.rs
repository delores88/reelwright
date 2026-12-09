//! Folders and files held open while they are used, so a path that was
//! checked once still names the same object when it is used.
//!
//! A folder is held without delete sharing: while it is held it cannot be
//! renamed, removed or replaced by a link, and NTFS refuses to rename any
//! folder above it (spikes/ui-fixes/RESULT.md records that check). Paths
//! below a held folder therefore keep naming what they named when checked;
//! only the last name can change, and it is opened without following a
//! link and checked on the handle.
//!
//! Links, junctions and mount points are refused. Windows Cloud Files
//! placeholders (OneDrive) are data, not redirections, and are accepted, by
//! the same check rw-core's component store uses.

use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};

// rw-components' cloud.rs is already in the crate, inside the Library's disk module: the same
// functions (it keeps no state), loaded once.
use crate::library_ops::disk::cloud;

/// The error a link or junction gets, so callers can tell it from a read failure.
pub const NOT_PLAIN: &str = "a link, junction or mount point";

fn not_plain() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, NOT_PLAIN)
}
/// True when the error came from refusing a link rather than from the disk.
pub fn is_not_plain(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::InvalidInput && e.to_string() == NOT_PLAIN
}

/// A folder held open (see the module notes). `path` is its final path, in
/// the `\\?\C:\...` form `fs::canonicalize` gives.
pub struct HeldDir {
    path: PathBuf,
    _handle: File,
}

impl HeldDir {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The final path of an open handle, in the `\\?\C:\...` form `fs::canonicalize` gives.
pub fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: the handle is live; buf is writable for buf.len() u16s.
        let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf)));
        }
        buf.resize(n + 1, 0);
    }
}

fn plain(file: &File, meta: &Metadata) -> io::Result<bool> {
    cloud::accepted(file, meta, false).map_err(|e| io::Error::other(e.to_string()))
}

fn open_dir(path: &Path, follow: bool) -> io::Result<HeldDir> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS | if follow { 0 } else { FILE_FLAG_OPEN_REPARSE_POINT };
    // Write sharing lets this app and the engine add and rename entries inside;
    // no delete sharing keeps the folder itself (and every folder above it) where it is.
    let handle = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).custom_flags(flags).open(path)?;
    let meta = handle.metadata()?;
    // A junction opened as itself does not count as a folder, so this check comes first.
    if !follow && !plain(&handle, &meta)? {
        return Err(not_plain());
    }
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
    }
    Ok(HeldDir { path: final_path(&handle)?, _handle: handle })
}

/// Hold a folder, following a link to it: for the Library root and a folder the user picked.
pub fn dir(path: &Path) -> io::Result<HeldDir> {
    open_dir(path, true)
}

/// Hold a folder that must not itself be a link, junction or mount point.
pub fn plain_dir(path: &Path) -> io::Result<HeldDir> {
    open_dir(path, false)
}

/// Hold `name` directly inside `parent`, refusing a link, and check it is still directly inside.
pub fn child_dir(parent: &HeldDir, name: &std::ffi::OsStr) -> io::Result<HeldDir> {
    let held = plain_dir(&parent.path.join(name))?;
    if held.path.parent() != Some(parent.path.as_path()) {
        return Err(not_plain());
    }
    Ok(held)
}

/// Open a regular file for reading without following a link. Writers are
/// shut out (and the file cannot be renamed or removed) while it is open
/// when `deny_writes`; otherwise only rename and removal are.
pub fn plain_file(path: &Path, deny_writes: bool) -> io::Result<(File, Metadata)> {
    let share = if deny_writes { FILE_SHARE_READ } else { FILE_SHARE_READ | FILE_SHARE_WRITE };
    let file = OpenOptions::new().read(true).share_mode(share).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !plain(&file, &meta)? {
        return Err(not_plain());
    }
    Ok((file, meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The property the module relies on: NTFS will not rename a folder, or
    /// any folder above it, while a handle without delete sharing is open.
    #[test]
    fn a_held_folder_and_its_parents_stay_put() {
        let base = std::env::temp_dir().join(format!("rw-pin-{}-{}", std::process::id(), crate::pin::tests::nanos()));
        let deep = base.join("a").join("b");
        fs::create_dir_all(&deep).unwrap();
        let held = plain_dir(&deep).unwrap();
        assert!(fs::rename(&deep, base.join("a").join("b2")).is_err(), "the held folder cannot be renamed");
        assert!(fs::rename(base.join("a"), base.join("a2")).is_err(), "nor can a folder above it");
        assert_eq!(held.path(), fs::canonicalize(&deep).unwrap());
        drop(held);
        fs::rename(base.join("a"), base.join("a2")).unwrap();
        let _ = fs::remove_dir_all(base);
    }

    pub(crate) fn nanos() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    }
}
