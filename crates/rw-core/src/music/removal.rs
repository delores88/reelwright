use super::*;
use crate::dirs::disk;
use std::fs;
use std::io::ErrorKind;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FileDispositionInfo, SetFileInformationByHandle,
    },
};

fn forget(p: &mut Project, id: &str) {
    p.state.music_assets.remove(id);
    if let Some(tracks) = p
        .state
        .settings
        .get_mut("music_mix")
        .and_then(|mix| mix.get_mut("tracks"))
        .and_then(Value::as_array_mut)
    {
        tracks.retain(|t| t["asset_id"].as_str() != Some(id));
    }
}

// On interruption before the unlink, leave the film as it was. After the
// unlink, finish the catalog change. Recovery never unlinks a file itself.
pub(crate) fn recover_removal(p: &mut Project) -> Result<()> {
    let Some(id) = p.state.pending_music_removal.take() else {
        return Ok(());
    };
    if let Some(asset) = p.state.music_assets.get(&id) {
        let dir = p.root.sub(Path::new("music"), false)?;
        if !dir.path().join(asset.filename()?).try_exists()? {
            forget(p, &id);
        }
    }
    p.save()
}

pub(super) fn remove(p: &mut Project, id: &str) -> Result<Value> {
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid music asset ID"
    );
    let Some(asset) = p.state.music_assets.get(id) else {
        return Ok(json!({"ok":true,"asset_id":id,"removed":false}));
    };
    ensure!(asset.id == id, "inconsistent music asset ID");
    let name = asset.filename()?;
    let shared = p
        .state
        .music_assets
        .iter()
        .any(|(key, other)| key != id && other.path.eq_ignore_ascii_case(&asset.path));
    if !shared {
        let dir = p.root.sub(Path::new("music"), false)?.for_publish()?;
        let path = dir.path().join(name);
        let mut options = fs::OpenOptions::new();
        options
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        match disk::checked_regular(options, &path, true, true) {
            Ok(file) => {
                ensure!(
                    project::hash_reader(&file)? == asset.sha256,
                    "stored music bytes have changed"
                );
                p.state.pending_music_removal = Some(id.to_owned());
                p.save()?;
                let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
                // The handle identifies the same checked file we hashed. No other
                // writer can replace it between the check and this disposition.
                let ok = unsafe {
                    SetFileInformationByHandle(
                        file.as_raw_handle(),
                        FileDispositionInfo,
                        std::ptr::from_ref(&disposition).cast(),
                        size_of::<FILE_DISPOSITION_INFO>() as u32,
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error()).context("remove stored audio");
                }
            }
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound) => {}
            Err(e) => return Err(e.context("open stored audio for removal")),
        }
    }
    forget(p, id);
    p.state.pending_music_removal = None;
    p.save()?;
    Ok(json!({"ok":true,"asset_id":id,"removed":true,"shared_file":shared}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(p: &mut Project, title: &str) -> Result<Asset> {
        let rights = ImportRights {
            provider: Source::Own,
            title: title.into(),
            artist: "Me".into(),
            source_url: None,
            license: None,
            license_url: None,
            content_id_note: None,
        };
        store(p, rights.metadata()?, &b"RIFF\0\0\0\0WAVEfixture"[..])
    }

    #[test]
    fn remove_all_uses_and_only_unlink_the_last_copy() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let mut p = Project::open(scratch.path())?;
        let a = track(&mut p, "One")?;
        let b = track(&mut p, "Two")?;
        let path = p.dir.join(&a.path);
        assert_eq!(a.path, b.path);
        p.state.settings.insert(
            "music_mix".into(),
            json!({
                "mode":"manual","narration":{"pan":0.5},
                "tracks":[{"asset_id":a.id},{"asset_id":b.id},{"asset_id":a.id}]
            }),
        );
        assert_eq!(remove(&mut p, &a.id)?["shared_file"], true);
        assert_eq!(
            p.state.settings["music_mix"]["tracks"],
            json!([{"asset_id":b.id}])
        );
        assert!(path.is_file());
        // An active reader leaves the catalog and mix intact on refusal.
        let pin = project::pin_hashed(&path)?.0;
        assert!(remove(&mut p, &b.id).is_err());
        drop(pin);
        assert!(p.state.music_assets.contains_key(&b.id));
        assert!(remove(&mut p, &b.id)?["removed"] == true && !path.exists());
        drop(p);
        let mut p = Project::open(scratch.path())?;
        assert_eq!(p.state.settings["music_mix"]["narration"]["pan"], 0.5);
        assert_eq!(p.state.settings["music_mix"]["tracks"], json!([]));
        assert_eq!(remove(&mut p, &b.id)?["removed"], false);
        Ok(())
    }

    #[test]
    fn interrupted_removal_recovers_on_either_side_of_unlink() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let mut p = Project::open(scratch.path())?;
        let a = track(&mut p, "Track")?;
        p.state.pending_music_removal = Some(a.id.clone());
        p.save()?;
        drop(p);
        let mut p = Project::open(scratch.path())?;
        assert!(p.state.music_assets.contains_key(&a.id));
        assert!(p.state.pending_music_removal.is_none());
        p.state.pending_music_removal = Some(a.id.clone());
        p.save()?;
        fs::remove_file(p.dir.join(&a.path))?;
        drop(p);
        let p = Project::open(scratch.path())?;
        assert!(p.state.pending_music_removal.is_none() && p.state.music_assets.is_empty());
        Ok(())
    }
}
