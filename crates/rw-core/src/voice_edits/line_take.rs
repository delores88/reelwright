use super::*;
use std::io::{ErrorKind, Seek};
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO, FILE_SHARE_READ, FileRenameInfo,
        SetFileInformationByHandle,
    },
};

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

// Commit the sidecar last, without replacing an existing take. A process
// death after the immutable WAV was published leaves the synced recovery
// receipt, so even a nondeterministic backend never has to recreate its bytes.
fn finish(pending: &File, sidecar: &Path) -> Result<()> {
    // FILE_RENAME_INFO takes the UTF-16 path length excluding the trailing NUL.
    // Zero initialization keeps ReplaceIfExists false and RootDirectory null.
    let wide: Vec<u16> = std::path::absolute(sidecar)?
        .as_os_str()
        .encode_wide()
        .collect();
    let bytes = wide.len() * size_of::<u16>();
    let len = (std::mem::offset_of!(FILE_RENAME_INFO, FileName) + bytes + size_of::<u16>())
        .max(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0usize; len.div_ceil(size_of::<usize>())];
    unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).FileNameLength = bytes.try_into()?;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            wide.len(),
        );
        if SetFileInformationByHandle(
            pending.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            len.try_into()?,
        ) == 0
        {
            return Err(std::io::Error::last_os_error()).context("commit additional take receipt");
        }
    }
    Ok(())
}

fn pin_receipt(pending: &Path, identity: &Value) -> Result<(File, Value)> {
    let mut options = fs::OpenOptions::new();
    options
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = disk::checked_regular(options, pending, true, true)?;
    ensure!(
        file.metadata()?.len() <= MAX_SIDECAR_BYTES,
        "invalid pending take size"
    );
    let receipt: Value = serde_json::from_reader(&file)?;
    ensure!(
        receipt["identity"] == *identity,
        "pending take identity changed"
    );
    Ok((file, receipt))
}

/// Native inputs required to generate a new candidate against reviewed audio.
pub struct TakeSynthesis<'a> {
    pub identity: &'a Value,
    pub weights_sha256: &'a str,
    pub threads: u64,
}

impl<'a> TakeSynthesis<'a> {
    fn reviewed(identity: &'a Value) -> Result<Self> {
        let narrator = &identity["narrator"];
        let weights_sha256 = narrator["model"]["revision"].as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .context("the reviewed take has no full model SHA-256; re-voice the film before generating another take")?;
        let threads = narrator["threads"].as_u64().filter(|n| *n > 0).context(
            "the reviewed take has no positive narrator thread count; re-voice the film",
        )?;
        Ok(Self {
            identity,
            weights_sha256,
            threads,
        })
    }
}

/// Generate exactly one alternate with the existing narrator. A host should
/// retain the requested seed across retries. The callback receives a private
/// empty directory and the expected native take identity. Only artifacts that
/// match the reviewed narrator, spoken sentence, seed and WAV checksum enter
/// the film. Selection, scene mixes and history remain the user's current ones.
pub fn additional_take(
    project_dir: &Path,
    scene_id: &str,
    sentence_id: &str,
    written_sha256: &str,
    seed: u64,
    generate: impl FnOnce(&Path, TakeSynthesis<'_>) -> Result<()>,
) -> Result<Value> {
    let mut p = Project::open(project_dir)?;
    // The film locks serialize native operations. Hold these input files as
    // well, since an external editor can save without observing those locks.
    let _state = disk::project_regular(&p.dir.join("state.json"), false, false, false)?;
    p.state = serde_json::from_value(project::read(&p.dir.join("state.json"))?)?;
    let _script = disk::project_regular(&p.dir.join("script.json"), false, false, false)?;
    let mut script = p.script()?;
    project::assign_ids(&mut script)?;
    let scene = script["scenes"]
        .as_array()
        .and_then(|s| s.iter().find(|s| s["id"] == scene_id))
        .context("unknown scene_id")?;
    let ordinal = scene["sentence_ids"]
        .as_array()
        .and_then(|s| s.iter().position(|s| s == sentence_id))
        .context("unknown sentence_id")?;
    let line = &scene["narration"][ordinal];
    ensure!(
        digest(line)? == written_sha256,
        "written sentence revision changed; reopen its takes"
    );
    let written = line.as_str().context("invalid sentence")?;
    let pick = matching_pick(picks(&p)?, scene_id, ordinal, written)?;
    let narration = narration_inputs(&p)?;
    let directory = p.root.sub(Path::new("voice/takes"), false)?.for_publish()?;
    let dir = directory.path();
    let mut budget = ReadBudget {
        remaining: u64::MAX,
        truncated: false,
    };
    let (original, _original_side, reviewed) =
        reviewed_take(dir, &narration, pick, written, &mut budget)?;
    let _original_wav = verified_audio(dir, &original, &reviewed, &mut budget)?;
    let mut identity = reviewed["identity"].clone();
    identity["seed"] = seed.into();
    let name = stem(&identity)?;
    let wav = dir.join(format!("{name}.wav"));
    let side = dir.join(format!("{name}.json"));
    let pending = dir.join(format!("{name}.pending"));
    let reply = |reused: bool, receipt: &Value| {
        json!({"ok":true,"scene_id":scene_id,
        "sentence_id":sentence_id,"written_sha256":written_sha256,"seed":seed,
        "reused":reused,"wav_sha256":receipt["wav_sha256"]})
    };

    if present(&side)? {
        let (_pin, receipt) = sidecar(dir, &name, &mut budget)?;
        ensure!(
            receipt["identity"] == identity,
            "existing take identity changed"
        );
        let _wav = verified_audio(dir, &name, &receipt, &mut budget)?;
        return Ok(reply(true, &receipt));
    }
    let recovery = if present(&pending)? {
        Some(pin_receipt(&pending, &identity)?)
    } else {
        None
    };
    if present(&wav)? {
        let (marker, receipt) =
            recovery.context("existing take audio has no matching recovery receipt")?;
        let _pin = verified_audio(dir, &name, &receipt, &mut budget)?;
        finish(&marker, &side)?;
        return Ok(reply(true, &receipt));
    }
    drop(recovery); // No published WAV exists. A fresh attempt may produce different bytes.

    let take = TakeSynthesis::reviewed(&identity)?;
    let scratch = tempfile::tempdir()?;
    generate(scratch.path(), take)?;
    let (_side, receipt) = sidecar(scratch.path(), &name, &mut budget)
        .context("narrator did not produce a take for this voice, sentence and seed")?;
    ensure!(
        receipt["identity"] == identity,
        "generated take identity changed"
    );
    let mut audio = verified_audio(scratch.path(), &name, &receipt, &mut budget)?;
    audio.rewind()?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut audio, &mut temporary)?;
    temporary.as_file().sync_all()?;
    project::write(&pending, &receipt)?;
    let (marker, stored) = pin_receipt(&pending, &identity)?;
    ensure!(
        stored == receipt,
        "pending take receipt changed before publication"
    );
    temporary
        .persist_noclobber(&wav)
        .context("publish additional take audio")?;
    let _published = verified_audio(dir, &name, &stored, &mut budget)?;
    finish(&marker, &side)?;
    Ok(reply(false, &receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_take_requires_full_weights_and_positive_threads_for_synthesis() {
        for revision in [Value::Null, json!("November model"), json!("z".repeat(64))] {
            let identity = json!({"narrator":{"model":{"revision":revision},"threads":2}});
            assert!(
                TakeSynthesis::reviewed(&identity)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("no full model SHA-256")
            );
        }
        for threads in [Value::Null, json!(0)] {
            let identity =
                json!({"narrator":{"model":{"revision":"a".repeat(64)},"threads":threads}});
            assert!(
                TakeSynthesis::reviewed(&identity)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("no positive narrator thread count")
            );
        }
    }
}
