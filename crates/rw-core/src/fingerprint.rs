//! SHA-256 receipts shared by this Windows user's films. File paths and project
//! state are never evidence of identity. The filesystem may decline to supply a USN.
use crate::{dirs::disk, project};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Read,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr::{from_mut, from_ref, null_mut},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ,
        FileAttributeTagInfo, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_READ_FILE_USN_DATA, READ_FILE_USN_DATA, USN_RECORD_V2, USN_RECORD_V3},
    },
    UI::Shell::{CSIDL_LOCAL_APPDATA, SHGetFolderPathW},
};

#[derive(Serialize, Deserialize, PartialEq)]
struct Stamp {
    volume: u64,
    file_id: [u8; 16],
    bytes: u64,
    created: i64,
    written: i64,
    changed: i64,
    usn: i64,
}

impl Stamp {
    fn read(file: &File, bytes: u64) -> Option<Self> {
        let handle = file.as_raw_handle();
        let mut id = FILE_ID_INFO::default();
        let mut basic = FILE_BASIC_INFO::default();
        // The file handle denies writes and delete sharing throughout lookup/hashing.
        unsafe {
            if GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                from_mut(&mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            ) == 0
                || GetFileInformationByHandleEx(
                    handle,
                    FileBasicInfo,
                    from_mut(&mut basic).cast(),
                    size_of::<FILE_BASIC_INFO>() as u32,
                ) == 0
            {
                return None;
            }
        }
        if id.VolumeSerialNumber == 0 || id.FileId.Identifier == [0; 16] || basic.ChangeTime <= 0 {
            return None;
        }
        Some(Self {
            volume: id.VolumeSerialNumber,
            file_id: id.FileId.Identifier,
            bytes,
            created: basic.CreationTime,
            written: basic.LastWriteTime,
            changed: basic.ChangeTime,
            usn: usn(file)?,
        })
    }
}

fn usn(file: &File) -> Option<i64> {
    let request = READ_FILE_USN_DATA {
        MinMajorVersion: 2,
        MaxMajorVersion: 3,
    };
    let mut buffer = [0u8; 1024];
    let mut returned = 0;
    // V2 and V3 share a length/version header. The variable-length record may
    // end before the nominal Rust struct size, so read only the reported fields.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_READ_FILE_USN_DATA,
            from_ref(&request).cast(),
            size_of::<READ_FILE_USN_DATA>() as u32,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let data = buffer.get(..returned as usize)?;
    let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let data = data.get(..size)?;
    let version = u16::from_le_bytes(data.get(4..6)?.try_into().ok()?);
    let offset = match version {
        2 => offset_of!(USN_RECORD_V2, Usn),
        3 => offset_of!(USN_RECORD_V3, Usn),
        _ => return None,
    };
    let usn = i64::from_le_bytes(data.get(offset..offset + 8)?.try_into().ok()?);
    (usn > 0).then_some(usn)
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    stamp: Stamp,
    sha256: String,
}

pub struct Fingerprint {
    pub file: File,
    pub sha256: String,
    pub bytes_hashed: u64,
    pub cache: &'static str,
}

/// The narrator reopens these inputs by name. Hold the directories, link objects
/// and link targets so a child gets the same files as the coordinator hashed.
#[derive(Default)]
pub struct ModelPaths(BTreeMap<PathBuf, File>);

impl ModelPaths {
    pub fn hold(&mut self, path: &Path) -> Result<()> {
        self.hold_chain(path, 0)
    }

    fn hold_chain(&mut self, path: &Path, hops: usize) -> Result<()> {
        ensure!(hops < 32, "too many model path redirections");
        let absolute = std::path::absolute(path)?;
        for component in absolute.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if self.0.contains_key(component) {
                continue;
            }
            let handle = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(component)
                .with_context(|| format!("pin model path {}", component.display()))?;
            let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
            if handle.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                ensure!(
                    unsafe {
                        GetFileInformationByHandleEx(
                            handle.as_raw_handle(),
                            FileAttributeTagInfo,
                            from_mut(&mut tag).cast(),
                            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
                        )
                    } != 0,
                    "cannot identify model reparse point"
                );
            }
            self.0.insert(component.to_owned(), handle);
            // A name-surrogate tag redirects traversal. Other tags, including
            // cloud-file attributes, do not introduce another pathname.
            if tag.ReparseTag & 0x2000_0000 != 0 {
                let target = fs::read_link(component)
                    .with_context(|| format!("resolve model path {}", component.display()))?;
                let parent = component.parent().context("missing link parent")?;
                self.hold_chain(&parent.join(target), hops + 1)?;
            }
        }
        Ok(())
    }
}

pub struct Cache(Option<disk::Dir>);

impl Cache {
    pub fn open() -> Self {
        if std::env::var_os("RW_DISABLE_FINGERPRINT_CACHE").is_some() {
            return Self(None);
        }
        // Ask Windows for this user's LocalAppData. A film cannot redirect the
        // cache via its project metadata or working directory.
        let mut buf = [0u16; 260];
        let hr = unsafe {
            SHGetFolderPathW(
                null_mut(),
                CSIDL_LOCAL_APPDATA as i32,
                null_mut(),
                0,
                buf.as_mut_ptr(),
            )
        };
        if hr != 0 {
            return Self(None);
        }
        let dir = buf.iter().position(|&v| v == 0).and_then(|n| {
            let path = PathBuf::from(OsString::from_wide(&buf[..n]));
            if !path.is_absolute() {
                return None;
            }
            disk::Dir::root(&path.join("DeloresStudio/Reelwright/fingerprints/v1"), true)
                .and_then(|dir| dir.for_publish())
                .ok()
        });
        Self(dir)
    }

    pub fn fingerprint(&self, path: &Path) -> Result<Fingerprint> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .with_context(|| format!("open immutable input {}", path.display()))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file(),
            "expected a regular file at {}",
            path.display()
        );
        let bytes = meta.len();
        let entry = self.0.as_ref().and_then(|dir| {
            let stamp = Stamp::read(&file, bytes)?;
            let key = format!("{:016x}-{}", stamp.volume, hex::encode(stamp.file_id));
            let lock =
                disk::regular(&dir.path().join(format!("{key}.lock")), true, false, true).ok()?;
            lock.lock().ok()?;
            Some((stamp, dir.path().join(format!("{key}.json")), lock))
        });
        if let Some((stamp, path, _lock)) = entry {
            let saved = disk::snapshot_file(&path).ok().and_then(|r| {
                if r.metadata().ok()?.len() > 2048 {
                    return None;
                }
                serde_json::from_reader::<_, Receipt>(r.take(2048)).ok()
            });
            if let Some(saved) = saved
                && saved.stamp == stamp
                && saved.sha256.len() == 64
                && saved.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Ok(Fingerprint {
                    file,
                    sha256: saved.sha256,
                    bytes_hashed: 0,
                    cache: "hit",
                });
            }
            let sha256 = project::hash_reader(&file)?;
            let receipt = Receipt {
                stamp,
                sha256: sha256.clone(),
            };
            let cache = if project::write(&path, &receipt).is_ok() {
                "miss"
            } else {
                "uncached"
            };
            return Ok(Fingerprint {
                file,
                sha256,
                bytes_hashed: bytes,
                cache,
            });
        }
        let sha256 = project::hash_reader(&file)?;
        Ok(Fingerprint {
            file,
            sha256,
            bytes_hashed: bytes,
            cache: "uncached",
        })
    }
}
