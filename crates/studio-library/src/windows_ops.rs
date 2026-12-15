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
/// Open a folder by name with exactly `access` (`directory` asks Windows for more). CreateFile
/// always adds SYNCHRONIZE, which a folder with an empty ACL refuses even its owner: a film the
/// Shell restored into 0.8.2's staging folder. Reading attributes and DELETE still come from the
/// folder it is in, and its owner keeps READ_CONTROL and WRITE_DAC.
#[doc(hidden)]
pub fn entry(path: &Path, access: u32, share: u32) -> Result<File> {
    use std::ptr::{null, null_mut};
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_DIRECTORY_FILE, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
                NtOpenFile,
            },
        },
        Win32::{
            Foundation::{OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING},
            System::IO::IO_STATUS_BLOCK,
        },
    };
    let wide: Vec<u16> = std::path::absolute(path)?.as_os_str().encode_wide().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let body = wide.strip_prefix(verbatim.as_slice()).unwrap_or(&wide);
    ensure!(
        body.get(1) == Some(&u16::from(b':')),
        "a folder on a local drive is required"
    );
    let mut name: Vec<u16> = r"\??\".encode_utf16().chain(body.iter().copied()).collect();
    let bytes = u16::try_from(name.len() * 2)?;
    let unicode = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: null_mut(),
        ObjectName: &unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut io = IO_STATUS_BLOCK {
        Anonymous: unsafe { std::mem::zeroed() },
        Information: 0,
    };
    let mut raw = null_mut();
    let status = unsafe {
        NtOpenFile(
            &mut raw,
            access,
            &attributes,
            &mut io,
            share,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT,
        )
    };
    if status < 0 {
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(anyhow::Error::new(std::io::Error::from_raw_os_error(code as i32))
            .context(format!("open directory {}", path.display())));
    }
    let f = unsafe { File::from_raw_handle(raw) };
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

/// The destination as FileRenameInfo takes it. A path of 248 characters or more (past Windows'
/// 260-character limit once a file in it is named) goes in its long form, `\\?\C:\...` or
/// `\\?\UNC\server\share\...`, as Rust's own `fs::rename` sends it; a shorter one goes as it is.
fn rename_target(absolute: &Path) -> Vec<u16> {
    let plain: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    let text = absolute.to_string_lossy();
    if plain.len() < 248 || text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        return plain;
    }
    let long = match text.strip_prefix(r"\\") {
        Some(unc) => format!(r"\\?\UNC\{unc}"),
        None => format!(r"\\?\{text}"),
    };
    std::ffi::OsStr::new(&long).encode_wide().collect()
}

#[doc(hidden)]
pub fn rename_dir(file: &File, destination: &Path) -> Result<()> {
    let wide = rename_target(&std::path::absolute(destination)?);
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

/// The ACEs of `dacl` that were set on the object itself (not inherited), as a new ACL. A null
/// DACL gives an empty one.
unsafe fn explicit_acl(dacl: *const windows_sys::Win32::Security::ACL) -> Result<Vec<u32>> {
    use windows_sys::Win32::Security::{
        ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION, AclSizeInformation, AddAce, GetAce,
        GetAclInformation, INHERITED_ACE, InitializeAcl,
    };
    let mut kept = Vec::new();
    let mut revision = ACL_REVISION;
    unsafe {
        if !dacl.is_null() {
            revision = u32::from((*dacl).AclRevision);
            let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
            ensure!(
                GetAclInformation(
                    dacl,
                    (&raw mut info).cast(),
                    size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation
                ) != 0,
                "cannot read the folder's permissions: {}",
                std::io::Error::last_os_error()
            );
            for n in 0..info.AceCount {
                let mut ace = std::ptr::null_mut();
                ensure!(GetAce(dacl, n, &mut ace) != 0, "cannot read a permission entry");
                let header = &*ace.cast::<ACE_HEADER>();
                if u32::from(header.AceFlags) & INHERITED_ACE == 0 {
                    kept.push((ace.cast_const(), u32::from(header.AceSize)));
                }
            }
        }
        let bytes = size_of::<ACL>() + kept.iter().map(|(_, n)| *n as usize).sum::<usize>();
        let mut acl = vec![0u32; bytes.div_ceil(4)];
        ensure!(
            InitializeAcl(acl.as_mut_ptr().cast(), (acl.len() * 4) as u32, revision) != 0,
            "cannot prepare permissions: {}",
            std::io::Error::last_os_error()
        );
        for (ace, size) in kept {
            ensure!(
                AddAce(acl.as_mut_ptr().cast(), revision, u32::MAX, ace, size) != 0,
                "cannot copy a permission entry: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(acl)
    }
}

/// Hand an empty staging folder back to normal inheritance from the folder it is in, so that
/// anything Windows later restores into it (the Shell recreates the same path, or finds this
/// one if it outlived its removal) inherits the Library's permissions. 0.8.2 left it protected
/// with ACEs nothing inherits, and the Shell's Restore re-inherited the film from it: an empty
/// ACL, unreadable by anyone. Only the folder's own ACL changes: a handle's SetSecurityInfo does
/// not propagate to children.
#[doc(hidden)]
pub fn stage_inherits(stage: &File) -> Result<()> {
    use windows_sys::Win32::Security::{
        Authorization::{SE_FILE_OBJECT, SetSecurityInfo},
        DACL_SECURITY_INFORMATION, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    unsafe {
        let acl = explicit_acl(std::ptr::null())?;
        let rc = SetSecurityInfo(
            stage.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl.as_ptr().cast(),
            std::ptr::null(),
        );
        ensure!(
            rc == 0,
            "cannot return the staging folder to the Library's permissions: {}",
            std::io::Error::from_raw_os_error(rc as i32)
        );
    }
    Ok(())
}

/// Give a film folder, and everything in it, the inheritable ACEs of the folder it is in again,
/// keeping every explicit ACE. A folder whose own permissions are protected is left as it is
/// (false). This is what undoes an ACL the Shell re-inherited from 0.8.2's staging folder; for
/// an intact film it changes nothing. Non-elevated, the owner's implicit READ_CONTROL and
/// WRITE_DAC are enough, even where the ACL grants nothing.
#[doc(hidden)]
pub fn reinherit_tree(path: &Path) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW},
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, SE_DACL_PROTECTED,
            UNPROTECTED_DACL_SECURITY_INFORMATION,
        },
    };
    let name: Vec<u16> = std::path::absolute(path)?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    unsafe {
        let mut dacl = std::ptr::null_mut();
        let mut sd = std::ptr::null_mut();
        let rc = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        );
        ensure!(
            rc == 0,
            "cannot read the film folder's permissions: {}",
            std::io::Error::from_raw_os_error(rc as i32)
        );
        let mut control = 0u16;
        let mut revision = 0u32;
        let read = GetSecurityDescriptorControl(sd, &mut control, &mut revision);
        let explicit = explicit_acl(dacl);
        LocalFree(sd);
        ensure!(read != 0, "cannot read the film folder's permissions");
        if control & SE_DACL_PROTECTED != 0 {
            return Ok(false);
        }
        let acl = explicit?;
        // SetNamedSecurityInfo recomputes inherited ACEs down the whole tree.
        let rc = SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl.as_ptr().cast(),
            std::ptr::null(),
        );
        ensure!(
            rc == 0,
            "cannot restore the film's permissions: {}",
            std::io::Error::from_raw_os_error(rc as i32)
        );
    }
    Ok(true)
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

/// Mark an empty staging folder for deletion when its last handle closes. Fails, and changes
/// nothing, if anything is in it.
#[doc(hidden)]
pub fn remove_empty_stage(stage: &File) -> Result<()> {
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
