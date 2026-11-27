use anyhow::{Context, Result};
use rw_core::review::NarrationInputs;
use rw_pronounce::dict::apply;
use serde_json::{Map, Value, json};
use std::io::Write;

pub(super) struct Plan {
    _pin: std::fs::File,
    pub path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// Narration can use a spoken spelling while the approved written line, its
/// ID and the on-screen text remain stable. Only the local narrator reads it.
pub(super) fn prepare(script: &Value, settings: &NarrationInputs) -> Result<Plan> {
    let dict = settings.dictionary.as_ref();
    let mut scenes = Map::new();
    for scene in script["scenes"].as_array().context("missing scenes")? {
        let scene_id = scene["id"].as_str().context("missing scene id")?;
        let ids = scene["sentence_ids"]
            .as_array()
            .context("missing sentence ids")?;
        let mut lines = Map::new();
        let narration = scene["narration"].as_array().context("missing narration")?;
        anyhow::ensure!(
            narration.len() == ids.len(),
            "each line in scene {scene_id} must have a sentence id"
        );
        for (id, line) in ids.iter().zip(narration) {
            let id = id.as_str().context("invalid sentence id")?;
            let written = line.as_str().context("invalid narration")?;
            let spoken = dict
                .map(|d| apply(written, d).text)
                .unwrap_or_else(|| written.to_owned());
            let pick = &settings.takes[scene_id][id];
            let seed = if pick["written_sha256"].as_str() == Some(&rw_core::project::digest(line)?)
            {
                pick["seed"].as_u64()
            } else {
                None
            };
            lines.insert(
                id.to_owned(),
                json!({"written":written,"spoken":spoken,"seed":seed}),
            );
        }
        scenes.insert(scene_id.to_owned(), Value::Object(lines));
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("plan.json");
    let mut file = std::fs::File::create_new(&path)?;
    serde_json::to_writer(&mut file, &json!({"format":1,"scenes":scenes}))?;
    file.flush()?;
    drop(file);
    let (pin, _) = rw_core::project::pin_hashed(&path)?;
    Ok(Plan {
        path,
        _dir: dir,
        _pin: pin,
    })
}
