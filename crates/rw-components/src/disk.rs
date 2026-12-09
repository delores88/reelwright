use anyhow::{Context, Result, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle,
};

#[path = "cloud.rs"]
pub(crate) mod cloud;
pub(crate) type Dir = CheckedDir<false>;
pub(crate) type ProjectDir = CheckedDir<true>;

#[derive(Clone)]
pub(crate) struct CheckedDir<const PROJECT: bool>(Arc<HeldDir<PROJECT>>);
struct HeldDir<const PROJECT: bool> {
    path: PathBuf,
    _handle: File,
    _parent: Option<CheckedDir<PROJECT>>,
    _anchor: Option<File>,
}

pub(crate) fn plain(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

impl<const PROJECT: bool> CheckedDir<PROJECT> {
    pub(crate) fn root(path: &Path, create: bool) -> Result<Self> {
        let path = std::path::absolute(path)?;
        // Retain the whole chain. Checking metadata and later opening the same
        // pathname would let an ancestor be replaced in between.
        let ancestors: Vec<_> = path.ancestors().collect();
        let mut pending = ancestors.into_iter().rev();
        let volume = pending.next().context("store has no volume root")?;
        let mut held = Self::open(volume.to_owned(), false, None)?;
        for ancestor in pending {
            held = Self::open(ancestor.to_owned(), create, Some(held))?;
        }
        Ok(held)
    }
    fn open(path: PathBuf, create: bool, parent: Option<Self>) -> Result<Self> {
        if create {
            match fs::create_dir(&path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                result => result?,
            }
        }
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .with_context(|| format!("open component directory {}", path.display()))?;
        let meta = handle.metadata()?;
        ensure!(
            meta.is_dir() && eligible_handle(&handle, &meta, PROJECT, false)?,
            "unsafe directory {}",
            path.display()
        );
        Ok(Self(Arc::new(HeldDir {
            path,
            _handle: handle,
            _parent: parent,
            _anchor: None,
        })))
    }
    pub(crate) fn sub(&self, path: &Path, create: bool) -> Result<Self> {
        let mut current = self.clone();
        for part in path.components() {
            let Component::Normal(name) = part else {
                anyhow::bail!("unsafe directory")
            };
            current = Self::open(current.path().join(name), create, Some(current))?;
        }
        Ok(current)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    /// Win32 rename needs write sharing on the destination directory. Pin a
    /// child before enabling it: NTFS cannot attach a directory reparse point
    /// to a nonempty directory. Neither the child nor its parent shares DELETE.
    pub(crate) fn for_publish(self) -> Result<Self> {
        let anchor = regular_mode(
            &self.path().join("!directory-anchor"),
            true,
            false,
            true,
            PROJECT,
        )?;
        Self::published_dir(self.path(), self.0._parent.clone(), anchor)
    }

    pub(crate) fn registry_snapshot(&self) -> Result<Self> {
        self.anchored_child(std::ffi::OsStr::new("registry"))
    }

    /// Open an existing anchored child without briefly denying write sharing
    /// to another publisher at the same directory.
    pub(crate) fn anchored_child(&self, name: &std::ffi::OsStr) -> Result<Self> {
        ensure!(
            Path::new(name).file_name() == Some(name),
            "invalid child directory"
        );
        let path = self.path().join(name);
        // The anchor is permanent. Hold its non-deletable handle while reading
        // the registry, without blocking an in-progress publisher's atomic rename.
        let anchor = regular_mode(&path.join("!directory-anchor"), false, false, true, PROJECT)?;
        Self::published_dir(&path, Some(self.clone()), anchor)
    }

    fn published_dir(path: &Path, parent: Option<Self>, anchor: File) -> Result<Self> {
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = handle.metadata()?;
        ensure!(
            meta.is_dir() && eligible_handle(&handle, &meta, PROJECT, false)?,
            "unsafe registry or install directory"
        );
        Ok(Self(Arc::new(HeldDir {
            path: path.to_owned(),
            _handle: handle,
            _parent: parent,
            _anchor: Some(anchor),
        })))
    }
}

// Inspect the opened handle before truncating or writing. OPEN_REPARSE_POINT
// avoids following a swapped leaf; denying shared writes protects validation.
pub(crate) fn regular(path: &Path, write: bool, new: bool, lock_file: bool) -> Result<File> {
    regular_mode(path, write, new, lock_file, false)
}
pub(crate) fn project_regular(
    path: &Path,
    write: bool,
    new: bool,
    lock_file: bool,
) -> Result<File> {
    regular_mode(path, write, new, lock_file, true)
}
fn regular_mode(
    path: &Path,
    write: bool,
    new: bool,
    lock_file: bool,
    project: bool,
) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(write)
        .create(write)
        .create_new(new)
        .share_mode(if lock_file {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    checked_regular(options, path, project, true)
}

pub(crate) fn snapshot_file(path: &Path) -> Result<File> {
    snapshot_mode(path, false, false)
}
pub(crate) fn project_snapshot(path: &Path) -> Result<File> {
    snapshot_mode(path, true, true)
}
pub(crate) fn project_inspect(path: &Path) -> Result<File> {
    snapshot_mode(path, true, false)
}
fn snapshot_mode(path: &Path, project: bool, hydrate: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    checked_regular(options, path, project, hydrate)
}

fn eligible_handle(file: &File, meta: &fs::Metadata, project: bool, hydrate: bool) -> Result<bool> {
    if project {
        cloud::accepted(file, meta, hydrate)
    } else {
        cloud::plain_handle(file)
    }
}

pub(crate) fn checked_regular(
    options: OpenOptions,
    path: &Path,
    project: bool,
    hydrate: bool,
) -> Result<File> {
    let file = options
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && eligible_handle(&file, &meta, project, hydrate)?,
        "unsafe file {}",
        path.display()
    );
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is live and info is initialized writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        info.nNumberOfLinks == 1
            || (project && info.nNumberOfLinks == 2 && kept_original(&info, path)),
        "hard-linked file {}",
        path.display()
    );
    Ok(file)
}

/// A film's original in `assets/` and its second name in `.reelwright/originals/` (rw-core's
/// `originals`) are one file with two links, both in the same film, so a deleted or replaced
/// original can be put back. That pair is the only hard link a project file may have: `path` is
/// one of the two names and the other is checked to be this very file.
fn kept_original(info: &BY_HANDLE_FILE_INFORMATION, path: &Path) -> bool {
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let twin = if named(dir, "assets") {
        dir.parent().map(|film| film.join(".reelwright").join("originals").join(name))
    } else if named(dir, "originals") && dir.parent().is_some_and(|p| named(p, ".reelwright")) {
        dir.parent().and_then(Path::parent).map(|film| film.join("assets").join(name))
    } else {
        None
    };
    let Some(twin) = twin else {
        return false;
    };
    let Ok(other) = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&twin)
    else {
        return false;
    };
    let mut o = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: other is live and o is initialized writable storage.
    let read = unsafe { GetFileInformationByHandle(other.as_raw_handle(), &mut o) } != 0;
    read && o.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && o.dwVolumeSerialNumber == info.dwVolumeSerialNumber
        && o.nFileIndexHigh == info.nFileIndexHigh
        && o.nFileIndexLow == info.nFileIndexLow
}
