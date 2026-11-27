use crate::disk;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*, System::Com::*, UI::Shell::*};

pub(crate) fn handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}
#[doc(hidden)]
pub fn directory(path: &Path, access: u32, share: u32) -> Result<File> {
    let f = OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)
        .with_context(|| format!("open directory {}", path.display()))?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_dir() && disk::cloud::accepted(&f, &meta, false)?,
        "unsafe directory {}",
        path.display()
    );
    Ok(f)
}
fn info(f: &File) -> Result<FILE_ID_INFO> {
    let mut id = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle(f),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?;
    }
    Ok(id)
}
#[doc(hidden)]
pub fn id_for_handle(f: &File) -> Result<String> {
    let id = info(f)?;
    let bytes = id.FileId.Identifier.map(|n| format!("{n:02x}")).concat();
    Ok(format!("{:016x}-{bytes}", id.VolumeSerialNumber))
}
pub fn folder_id(path: &Path) -> Result<String> {
    let _parents = disk::ProjectDir::root(path, false)?;
    id_for_handle(&directory(path, FILE_READ_ATTRIBUTES.0, 7)?)
}
fn volume_and_id(text: &str) -> Result<(u64, [u8; 16])> {
    let (vol, object) = text.split_once('-').context("invalid folder identity")?;
    ensure!(
        vol.len() == 16 && object.len() == 32 && object.is_ascii(),
        "invalid folder identity"
    );
    let mut bytes = [0; 16];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&object[2 * i..2 * i + 2], 16)?;
    }
    Ok((u64::from_str_radix(vol, 16)?, bytes))
}
fn path_for_handle(f: &File) -> Result<PathBuf> {
    let mut buf = vec![0; 256];
    loop {
        let len = unsafe {
            GetFinalPathNameByHandleW(handle(f), &mut buf, GETFINALPATHNAMEBYHANDLE_FLAGS(0))
        } as usize;
        ensure!(
            len > 0,
            "cannot resolve the current folder path: {}",
            std::io::Error::last_os_error()
        );
        if len < buf.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buf[..len])));
        }
        buf.resize(len + 1, 0);
    }
}
#[doc(hidden)]
pub fn moved_path(saved: &Path, expected: &str) -> Result<Option<PathBuf>> {
    let (vol, id) = volume_and_id(expected)?;
    let absolute = std::path::absolute(saved)?;
    ensure!(
        matches!(absolute.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
        "expected a local drive"
    );
    let volume = absolute.ancestors().last().context("missing volume")?;
    let Ok(hint) = directory(volume, FILE_READ_ATTRIBUTES.0, 7) else {
        return Ok(None);
    };
    if info(&hint)?.VolumeSerialNumber != vol {
        return Ok(None);
    }
    let mut desc = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: ExtendedFileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 {
            ExtendedFileId: FILE_ID_128 { Identifier: id },
        },
    };
    let open = |d: &FILE_ID_DESCRIPTOR| unsafe {
        OpenFileById(
            handle(&hint),
            d,
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    let raw = match open(&desc) {
        Ok(h) => h,
        Err(_) if id[8..] == [0; 8] => {
            desc.Type = FileIdType;
            desc.Anonymous = FILE_ID_DESCRIPTOR_0 {
                FileId: i64::from_le_bytes(id[..8].try_into()?),
            };
            let Ok(h) = open(&desc) else { return Ok(None) };
            h
        }
        Err(_) => return Ok(None),
    };
    let f = unsafe { File::from_raw_handle(raw.0) };
    if id_for_handle(&f)? != expected || !f.metadata()?.is_dir() {
        return Ok(None);
    }
    Ok(Some(path_for_handle(&f)?))
}
pub fn resolve_saved(saved: &Path, expected: &str) -> Result<Option<PathBuf>> {
    if folder_id(saved).ok().as_deref() == Some(expected) {
        return Ok(Some(saved.to_owned()));
    }
    let Some(found) = moved_path(saved, expected)? else {
        return Ok(None);
    };
    if found
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case("$Recycle.Bin"))
        || folder_id(&found).ok().as_deref() != Some(expected)
    {
        return Ok(None);
    }
    Ok(Some(found))
}

pub fn documents() -> Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None)?;
        let result = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(result)
    }
}

#[doc(hidden)]
pub fn rename_dir(file: &File, destination: &Path) -> Result<()> {
    let wide: Vec<u16> = std::path::absolute(destination)?
        .as_os_str()
        .encode_wide()
        .collect();
    let bytes = wide.len() * 2;
    // FileNameLength counts the path bytes only. The Win32 path conversion
    // also consumes a terminating WCHAR; never rely on allocator padding.
    let len = std::mem::offset_of!(FILE_RENAME_INFO, FileName) + bytes + size_of::<u16>();
    let mut space = vec![
        0usize;
        len.max(size_of::<FILE_RENAME_INFO>())
            .div_ceil(size_of::<usize>())
    ];
    unsafe {
        let data = space.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*data).FileNameLength = bytes.try_into()?;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            (&raw mut (*data).FileName).cast(),
            wide.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            data.cast(),
            len.try_into()?,
        )
        .with_context(|| format!("move film to {}", destination.display()))
    }
}

#[doc(hidden)]
pub fn stage_control(stage: &Path) -> Result<File> {
    // SetSecurityInfo explicitly does not propagate ACEs to child objects for
    // a MAXIMUM_ALLOWED handle. Only the operation-created parent is changed.
    directory(stage, 0x0200_0000, 3)
}

#[doc(hidden)]
pub fn set_stage_sealed(stage: &File, sealed: bool) -> Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SE_FILE_OBJECT,
                SetSecurityInfo,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
            PROTECTED_DACL_SECURITY_INFORMATION,
        },
    };
    // These ACEs have no inheritance flags. Only the owner and SYSTEM can
    // operate this temporary folder. During Shell's call, nobody can introduce
    // a different child under the selected name, even if the original moves.
    let sddl = if sealed {
        "D:P(D;;0x6;;;WD)(A;;FA;;;OW)(A;;FA;;;SY)"
    } else {
        "D:P(A;;FA;;;OW)(A;;FA;;;SY)"
    };
    let sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut sd = null_mut();
    unsafe {
        ensure!(
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                null_mut()
            ) != 0,
            "cannot prepare private staging permissions: {}",
            std::io::Error::last_os_error()
        );
        let mut acl = null_mut();
        let mut present = 0;
        let mut defaulted = 0;
        let result = if GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
            || present == 0
            || acl.is_null()
        {
            Err(anyhow::anyhow!("invalid staging permission descriptor"))
        } else {
            let rc = SetSecurityInfo(
                stage.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                acl,
                null(),
            );
            if rc == 0 {
                Ok(())
            } else {
                Err(std::io::Error::from_raw_os_error(rc as i32).into())
            }
        };
        LocalFree(sd);
        result
    }
}

#[doc(hidden)]
pub fn is_bin_payload(path: &Path) -> bool {
    let mut names = path
        .components()
        .skip_while(|p| !matches!(p, Component::RootDir))
        .skip(1);
    let (
        Some(Component::Normal(bin)),
        Some(Component::Normal(sid)),
        Some(Component::Normal(payload)),
    ) = (names.next(), names.next(), names.next())
    else {
        return false;
    };
    names.next().is_none()
        && bin.eq_ignore_ascii_case("$Recycle.Bin")
        && sid.to_string_lossy().starts_with("S-1-")
        && payload.to_string_lossy().starts_with("$R")
}

#[doc(hidden)]
pub fn verified_bin_path(file: &File, expected_id: &str) -> Result<PathBuf> {
    let path = path_for_handle(file)?;
    ensure!(
        id_for_handle(file)? == expected_id && is_bin_payload(&path),
        "Windows did not place the confirmed film in the Recycle Bin"
    );
    Ok(path)
}

pub(crate) fn remove_empty_stage(stage: &File) -> Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            handle(stage),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )?;
    }
    Ok(())
}
