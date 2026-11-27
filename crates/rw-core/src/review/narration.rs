use crate::{
    dirs::disk,
    project::{Project, digest, pin_hashed},
};
use anyhow::{Context, Result, ensure};
use rw_pronounce::dict::Dictionary;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufReader, Seek},
    os::windows::ffi::OsStrExt,
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

/// Host-local settings. Keep this object alive until the narrator has finished
/// consuming the plan. Neither the selected file path nor the dictionary
/// belongs in provider messages, film review output or progress events.
pub struct NarrationInputs {
    pub sha256: String,
    pub takes: Value,
    pub dictionary: Option<Dictionary>,
    pub(super) dictionary_pin: Option<File>,
}

impl NarrationInputs {
    pub fn for_script(p: &Project, script: &Value) -> Result<Self> {
        if script["version"] != 2 {
            return narration_inputs(p);
        }
        let scenes = script["scenes"].as_array().context("Missing scenes.")?;
        if !scenes.iter().any(|s| s["timing"]["kind"] == "narration") {
            return Ok(Self {
                sha256: digest(&json!(["narration-settings-v1", {}, null]))?,
                takes: json!({}),
                dictionary: None,
                dictionary_pin: None,
            });
        }
        let mut settings = narration_inputs(p)?;
        if let Some(takes) = settings.takes.as_object_mut() {
            takes.retain(|id, rows| {
                let Some(scene) = scenes
                    .iter()
                    .find(|s| s["id"] == *id && s["timing"]["kind"] == "narration")
                else {
                    return false;
                };
                if let Some(rows) = rows.as_object_mut() {
                    rows.retain(|line, _| {
                        scene["sentence_ids"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|s| s == line))
                    });
                    !rows.is_empty()
                } else {
                    false
                }
            });
        }
        if !settings.is_default() {
            settings.sha256 = digest(&json!([
                "composition-narration-settings-v2",
                settings.takes,
                settings.dictionary,
                p.state.settings.get("pronunciation_dictionary")
            ]))?;
        } else {
            settings.sha256 = digest(&json!(["narration-settings-v1", {}, null]))?;
        }
        Ok(settings)
    }
    pub fn is_default(&self) -> bool {
        self.takes.as_object().is_some_and(|m| m.is_empty()) && self.dictionary.is_none()
    }
}

fn id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn picks(p: &Project) -> Result<Value> {
    let Some(setting) = p.state.settings.get("voice_takes") else {
        return Ok(json!({}));
    };
    let rows = setting
        .get("value")
        .and_then(Value::as_object)
        .context("voice_takes.value must be a scene map")?;
    for (scene, lines) in rows {
        ensure!(id(scene), "invalid take scene ID");
        for (line, pick) in lines
            .as_object()
            .context("take selections must be keyed by sentence ID")?
        {
            // Existing films may carry arbitrary nonempty stable sentence IDs.
            // These are map keys, never filenames.
            ensure!(!line.is_empty(), "invalid take sentence ID");
            ensure!(pick["seed"].as_u64().is_some(), "invalid take seed");
            let written = pick["written_sha256"]
                .as_str()
                .context("missing take text revision")?;
            ensure!(
                written.len() == 64
                    && written
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
                "invalid take text revision"
            );
        }
    }
    Ok(Value::Object(rows.clone()))
}

fn local_disk(path: &Path, query: impl FnOnce(&Path) -> u32) -> Result<()> {
    ensure!(
        path.is_absolute()
            && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
        "select a pronunciation dictionary on a local drive"
    );
    let root = path
        .ancestors()
        .last()
        .context("missing dictionary drive root")?;
    ensure!(
        matches!(query(root), 2 | 3 | 5 | 6),
        "select a pronunciation dictionary on a local volume"
    );
    Ok(())
}

pub fn narration_inputs(p: &Project) -> Result<NarrationInputs> {
    let takes = picks(p)?;
    let selected = p
        .state
        .settings
        .get("pronunciation_dictionary")
        .map(|s| {
            s.get("value")
                .context("missing pronunciation dictionary selection")
        })
        .transpose()?;
    let mut pin = None;
    let mut dictionary = None;
    let mut identity = Value::Null;
    if let Some(value) = selected.filter(|v| !v.is_null()) {
        let path = Path::new(
            value
                .as_str()
                .context("pronunciation dictionary must be a local file")?,
        );
        local_disk(path, |root| {
            let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
            unsafe { GetDriveTypeW(wide.as_ptr()) }
        })?;
        let dir = disk::ProjectDir::root(
            path.parent().context("missing dictionary directory")?,
            false,
        )?;
        let file = dir
            .path()
            .join(path.file_name().context("missing dictionary filename")?);
        let (mut handle, sha) = pin_hashed(&file)?;
        handle.rewind()?;
        let data: Dictionary = serde_json::from_reader(BufReader::new(&handle))
            .context("invalid pronunciation dictionary JSON")?;
        ensure!(
            data.version == 1,
            "unsupported pronunciation dictionary version"
        );
        for entry in &data.entries {
            ensure!(
                !entry.written.trim().is_empty() && !entry.spoken.trim().is_empty(),
                "pronunciation dictionary entry needs written and spoken text"
            );
        }
        identity = json!([file, sha]);
        // No pathname is reopened after this point. Retain the validated file,
        // and release the ancestor pins so Make can publish its own files even
        // when the user keeps the dictionary inside the film folder.
        pin = Some(handle);
        dictionary = Some(data);
    }
    let sha256 = digest(&json!(["narration-settings-v1", takes, identity]))?;
    Ok(NarrationInputs {
        sha256,
        takes,
        dictionary,
        dictionary_pin: pin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_remote_or_unc_dictionary_before_access() {
        assert!(local_disk(Path::new("Q:/kit/pronunciation.json"), |_| 4).is_err());
        assert!(
            local_disk(Path::new(r"\\server\kit\pronunciation.json"), |_| panic!(
                "queried UNC"
            ))
            .is_err()
        );
    }
}
