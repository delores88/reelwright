//! Windows Cloud Files tags describe data placeholders and never redirect a path.
use anyhow::{Context, Result};
use std::{
    fs::{File, Metadata, OpenOptions},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileAttributeTagInfo, GetFileInformationByHandleEx,
};

const CLOUD: u32 = 0x9000_001a;
const CLOUD_VARIANT: u32 = 0x0000_f000;
#[link(name = "CldApi")]
unsafe extern "system" {
    fn CfGetPlaceholderStateFromAttributeTag(attributes: u32, tag: u32) -> u32;
    fn CfHydratePlaceholder(
        handle: *mut std::ffi::c_void,
        offset: i64,
        length: i64,
        flags: u32,
        overlapped: *mut std::ffi::c_void,
    ) -> i32;
}

fn is_cloud_tag(tag: u32) -> bool {
    tag & !CLOUD_VARIANT == CLOUD
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlSetThreadPlaceholderCompatibilityMode(mode: i8) -> i8;
}

fn attribute_tag(file: &File) -> Result<FILE_ATTRIBUTE_TAG_INFO> {
    // Windows may disguise placeholders for the host executable. Expose them
    // only for this handle query and restore the caller's thread preference.
    let previous = unsafe { RtlSetThreadPlaceholderCompatibilityMode(2) };
    anyhow::ensure!(
        previous >= 0,
        "cannot inspect Windows placeholder attributes"
    );
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // The caller opened this exact object with OPEN_REPARSE_POINT.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            std::mem::size_of_val(&tag) as u32,
        )
    };
    let error = (ok == 0).then(std::io::Error::last_os_error);
    unsafe { RtlSetThreadPlaceholderCompatibilityMode(previous) };
    if let Some(error) = error {
        return Err(error).context("querying the reparse tag on the selected object");
    }
    Ok(tag)
}

pub(crate) fn plain_handle(file: &File) -> Result<bool> {
    Ok(attribute_tag(file)?.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

pub(crate) fn accepted(file: &File, meta: &Metadata, hydrate: bool) -> Result<bool> {
    let tag = attribute_tag(file)?;
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(true);
    }
    if !is_cloud_tag(tag.ReparseTag) {
        return Ok(false);
    }
    // Resident files can be read even when the sync provider is offline.
    const PARTIAL: u32 = 0x10;
    if hydrate
        && meta.is_file()
        && unsafe { CfGetPlaceholderStateFromAttributeTag(tag.FileAttributes, tag.ReparseTag) }
            & PARTIAL
            != 0
    {
        // The synchronous call materializes any missing byte ranges on the same handle.
        let hr =
            unsafe { CfHydratePlaceholder(file.as_raw_handle(), 0, -1, 0, std::ptr::null_mut()) };
        anyhow::ensure!(
            hr >= 0,
            "Cloud file is unavailable locally (HRESULT 0x{:08X}). Make the file available offline and retry.",
            hr as u32
        );
    }
    Ok(true)
}

/// Inspect a directory entry without opening its contents or following a name surrogate.
pub(crate) fn eligible(path: &Path, meta: &Metadata) -> Result<bool> {
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(true);
    }
    let pin = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    accepted(&pin, &pin.metadata()?, false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_sixteen_cloud_tags_qualify() {
        for variant in 0..16 {
            assert!(super::is_cloud_tag(0x9000_001a | (variant << 12)));
        }
        for other in [
            0xa000_0003,
            0xa000_000c,
            0x8000_0015,
            0x8000_0021,
            0x9001_001a,
            0,
        ] {
            assert!(!super::is_cloud_tag(other));
        }
    }
}
