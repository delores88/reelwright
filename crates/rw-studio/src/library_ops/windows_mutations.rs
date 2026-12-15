use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    mem::size_of,
    path::{Component, Path, PathBuf, Prefix},
};
pub(super) use studio_library::windows_ops::{directory, folder_id, id_for_handle, rename_dir};
#[cfg(test)]
pub(super) use studio_library::windows_ops::{moved_path, resolve_saved};
use windows::{
    Win32::{Storage::FileSystem::*, System::Com::*, UI::Shell::*},
    core::HSTRING,
};
pub(crate) fn copy_new(from: &Path, to: &Path) -> Result<()> {
    // CopyFile keeps Windows file attributes and alternate streams. The caller
    // holds a checked source and destination directory; forbid replacement.
    unsafe {
        CopyFileW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
            true,
        )?;
    }
    Ok(())
}
pub(crate) fn recycle_confirmed(
    index: &mut studio_library::Library,
    source: File,
    original: &Path,
    expected_id: &str,
) -> Result<()> {
    use studio_library::windows_ops::{
        remove_empty_stage, set_stage_sealed, stage_control, stage_inherits,
    };
    let parent = original.parent().context("missing film parent")?;
    let name = original.file_name().context("missing film name")?;
    ensure!(
        id_for_handle(&source)? == expected_id,
        "the confirmed film changed"
    );
    let stage_path = tempfile::Builder::new()
        .prefix(".rw-recycle-")
        .tempdir_in(parent)?
        .keep();
    // Never arm recursive temporary-directory cleanup around a user's film.
    let stage = stage_control(&stage_path)?;
    let stage_id = id_for_handle(&stage)?;
    set_stage_sealed(&stage, false)?;
    index.plan_recycle(expected_id, original, &stage_path, &stage_id)?;
    let staged = stage_path.join(name);
    rename_patiently(&source, &staged)?;
    set_stage_sealed(&stage, true)?;
    // FAT and other filesystems that ignore ACLs must refuse the handoff.
    match directory(&stage_path, FILE_ADD_SUBDIRECTORY.0, 7) {
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
                == Some(5) => {}
        _ => anyhow::bail!("the staging volume cannot protect the confirmed film name"),
    }
    // The original handle excluded other deletes through staging and sealing.
    // Shell may now move this child out; the sealed parent excludes substitutes.
    drop(source);
    if let Err(e) = shell_recycle(&staged, expected_id) {
        // The film is still staged: the next Library refresh puts it back.
        set_stage_sealed(&stage, false)?;
        return Err(e);
    }
    // The film is in the Bin and the staging folder is empty. A Restore puts the film back at
    // its recorded path and re-inherits its ACL from the folder it lands in, so hand the folder
    // back to the Library's permissions (0.8.2 left it protected with nothing to inherit, and
    // restored films were unreadable), then remove it: the Shell recreates the path as a plain
    // folder of the Library. The folder goes when this handle closes.
    if stage_inherits(&stage).is_err() {
        set_stage_sealed(&stage, false)?;
    }
    let _ = remove_empty_stage(&stage);
    index.mark_recycled(expected_id)
}

/// How long a film's move into its stage is tried again while a file in it is still open.
const LET_GO: std::time::Duration = std::time::Duration::from_millis(1500);

/// Moves the film into its stage. A file open in the film refuses the move with Access is denied
/// (or a sharing violation) until it is let go: the app's player can still be finishing a read for
/// the film it just closed. Such a refusal is tried again for up to LET_GO; any other error, or one
/// that outlasts it, is the move's error as before.
fn rename_patiently(source: &File, staged: &Path) -> Result<()> {
    let until = std::time::Instant::now() + LET_GO;
    loop {
        match rename_dir(source, staged) {
            Err(e) if held_open(&e) && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(50)),
            result => return result,
        }
    }
}

/// Access is denied (5) or a sharing violation (32), as Windows refuses a folder move with a file open in it.
fn held_open(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<windows::core::Error>())
        .any(|w| matches!(w.code().0 as u32, 0x8007_0005 | 0x8007_0020))
}

/// An emptied project's folder, to the Recycle Bin, checked to still be the folder `expected_id`.
pub(crate) fn recycle_folder(path: &Path, expected_id: &str) -> Result<()> {
    ensure!(folder_id(path)? == expected_id, "the project changed");
    shell_recycle(path, expected_id)
}

fn shell_recycle(path: &Path, expected_id: &str) -> Result<()> {
    // A dedicated STA also works when the caller is a Tauri MTA thread.
    // Shell parsing accepts a DOS path, including one originally returned by
    // GetFinalPathNameByHandleW with a verbatim disk prefix.
    let absolute = std::path::absolute(path)?;
    let mut components = absolute.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        anyhow::bail!("missing drive");
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        anyhow::bail!("a local Recycle Bin is required");
    };
    let root = PathBuf::from(format!("{}:\\", char::from(letter)));
    let mut path = root.clone();
    for part in components {
        match part {
            Component::RootDir => (),
            Component::Normal(name) => path.push(name),
            _ => anyhow::bail!("invalid folder path"),
        }
    }
    let expected_id = expected_id.to_owned();
    std::thread::spawn(move || -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() }
            }
        }
        let _apartment = Apartment;
        unsafe {
            let mut bin = SHQUERYRBINFO {
                cbSize: size_of::<SHQUERYRBINFO>() as u32,
                ..Default::default()
            };
            SHQueryRecycleBinW(&HSTRING::from(root.as_os_str()), &raw mut bin)
                .context("Recycle Bin unavailable on this volume")?;
            let selected = directory(&path, FILE_READ_ATTRIBUTES.0, 7)?;
            ensure!(
                id_for_handle(&selected)? == expected_id,
                "the selected film changed"
            );
            let from: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(
                FOFX_RECYCLEONDELETE | FOF_NO_UI | FOFX_EARLYFAILURE | FOFX_NOCOPYHOOKS,
            )?;
            op.DeleteItem(&from, None)?;
            op.PerformOperations()?;
            ensure!(
                !op.GetAnyOperationsAborted()?.as_bool(),
                "recycling was cancelled"
            );
            studio_library::windows_ops::verified_bin_path(&selected, &expected_id)?;
        }
        Ok(())
    })
    .join()
    .map_err(|_| anyhow::anyhow!("recycle worker exited"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_supports_every_buffer_alignment_for_dos_and_verbatim_paths() -> Result<()> {
        let root = tempfile::tempdir()?;
        for (index, parent) in [root.path().to_owned(), root.path().canonicalize()?]
            .iter()
            .enumerate()
        {
            for suffix in ["x", "xx", "xxx", "xxxx"] {
                let old = root.path().join(format!("draft-{index}-{suffix}"));
                std::fs::create_dir(&old)?;
                let id = folder_id(&old)?;
                let handle = directory(&old, FILE_READ_ATTRIBUTES.0 | DELETE.0, 3)?;
                let target = parent.join(format!("output-{index}-{suffix}"));
                rename_dir(&handle, &target)?;
                drop(handle);
                assert_eq!(folder_id(&target)?, id);
            }
        }
        Ok(())
    }
}
