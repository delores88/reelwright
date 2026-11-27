//! Audio projections of composed layers. A direct recording is another stem in the same bus.
mod pcm;
#[cfg(test)]
mod tests;
use super::{Keyframe, Mix};
use crate::{design, project::Project, scenes::Sources};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Clip,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Override {
    kind: Kind,
    clip_id: String,
    #[serde(default = "unity")]
    gain: f64,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    pub(super) solo: bool,
    #[serde(default)]
    pan: f64,
    #[serde(default)]
    keyframes: Vec<Keyframe>,
}
fn unity() -> f64 {
    1.
}

struct Stem {
    id: String,
    scene: usize,
    layer: Value,
}

/// A media read uses a path only while both its verified file and ancestors remain pinned.
pub(super) struct Plan {
    pub(super) schedule: Value,
    pub(super) identity: Value,
    stems: Vec<Stem>,
    style: Value,
    input_paths: BTreeMap<String, PathBuf>,
    _sources: Sources,
}

fn sound_layer(layer: &Value) -> Option<Value> {
    if layer["kind"] != "video" {
        return None;
    }
    let tracks: Vec<_> = layer["keyframes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|k| {
            matches!(
                k["property"].as_str(),
                Some(
                    "/audio"
                        | "/audio/gain"
                        | "/audio/enabled"
                        | "/asset"
                        | "/in_ms"
                        | "/out_ms"
                        | "/speed"
                )
            )
        })
        .collect();
    let can_enable = tracks.iter().any(|t| {
        t["keys"].as_array().into_iter().flatten().any(|k| {
            t["property"] == "/audio/enabled" && k["value"] == true
                || t["property"] == "/audio" && k["value"]["enabled"] == true
        })
    });
    if layer["audio"]["enabled"] != true && !can_enable {
        return None;
    }
    let mut output = json!({"kind":"video","id":layer["id"],"asset":layer["asset"],"in_ms":layer["in_ms"],"out_ms":layer["out_ms"]});
    for key in ["audio", "speed", "start_ms", "end_ms"] {
        if let Some(v) = layer.get(key) {
            output[key] = v.clone();
        }
    }
    if !tracks.is_empty() {
        output["keyframes"] = json!(tracks);
    }
    Some(output)
}

impl Plan {
    pub(super) fn prepare(p: &Project, mix: &Mix, production: bool) -> Result<Option<Self>> {
        let script = design::optional_json(&p.dir.join("script.json"))?;
        let Some(script) = script.filter(|s| s["version"] == 2) else {
            ensure!(
                production || mix.clips().next().is_none(),
                "Clip controls need a layered film."
            );
            return Ok(None);
        };
        let mut stems = Vec::new();
        for (scene, s) in script["scenes"]
            .as_array()
            .context("Missing film scenes.")?
            .iter()
            .enumerate()
        {
            let scene_id = s["id"].as_str().context("Missing scene id.")?;
            let timing = &s["timing"];
            if timing["kind"] == "silent" {
                continue;
            }
            if timing["kind"] == "live_audio" && timing.get("asset").is_some() {
                let layer = json!({"kind":"video","id":"span","asset":timing["asset"],"in_ms":timing["in_ms"],"out_ms":timing["out_ms"],
                    "speed":timing["speed"].as_f64().unwrap_or(1.),"audio":{"enabled":true,"gain":timing["gain"].as_f64().unwrap_or(1.)}});
                stems.push(Stem {
                    id: format!("{scene_id}/@span"),
                    scene,
                    layer,
                });
            }
            for layer in s["layers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(sound_layer)
            {
                let id = layer["id"].as_str().context("Missing clip layer id.")?;
                stems.push(Stem {
                    id: format!("{scene_id}/{id}"),
                    scene,
                    layer,
                });
            }
        }
        let active: HashSet<_> = stems.iter().map(|s| s.id.as_str()).collect();
        let mut checked = HashSet::new();
        for ctl in mix.clips() {
            // Preserve dormant overrides through a cut or undo. A newly submitted setting must
            // refer to a current clip; stale solo flags cannot silence the surviving film.
            ensure!(
                production || active.contains(ctl.clip_id.as_str()),
                "Choose a current clip id: {:?} has no stem.",
                ctl.clip_id
            );
            ensure!(
                checked.insert(&ctl.clip_id),
                "Each clip may have at most one mixer override."
            );
            super::validate_controls(ctl.gain, ctl.pan, &ctl.keyframes)?;
        }
        let mut plan = Self {
            stems,
            schedule: Value::Null,
            identity: Value::Null,
            style: Value::Null,
            input_paths: BTreeMap::new(),
            _sources: Sources::default(),
        };
        if !production {
            return Ok(Some(plan));
        }
        plan.schedule = crate::timeline::schedule(&p.dir, &script)?;
        let default: Value = serde_json::from_str(design::EXPLAINER)?;
        let style = design::snapshot(p, design::Kind::Look)?.unwrap_or(default);
        plan.style = json!({"motion":{"ease":style["motion"]["ease"]}});
        let mut needed = HashSet::new();
        let inputs: Vec<_> = plan
            .stems
            .iter()
            .map(|s| -> Result<Value> {
                let changes = s.layer["keyframes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["property"] == "/asset")
                    .flat_map(|track| {
                        track["keys"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|k| &k["value"])
                    });
                for value in std::iter::once(&s.layer["asset"]).chain(changes) {
                    let id = value
                        .as_str()
                        .filter(|v| {
                            v.len() == 64
                                && v.bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        })
                        .context("Choose a clip source by its content id.")?;
                    needed.insert(id.to_owned());
                }
                Ok(json!({"id":s.id,"scene":s.scene,"source":s.layer}))
            })
            .collect::<Result<_>>()?;
        plan._sources = Sources::resolve(&p.root, &needed)?;
        for id in &needed {
            ensure!(
                plan._sources.rows.iter().any(|row| row["id"] == *id
                    && matches!(row["kind"].as_str(), Some("video" | "audio" | "music"))),
                "Clip source {id} changed or is missing. Re-index the project before reviewing its soundtrack."
            );
        }
        for row in &plan._sources.rows {
            if row["has_audio"] == true
                && matches!(row["kind"].as_str(), Some("video" | "audio" | "music"))
            {
                let id = row["id"].as_str().context("Missing clip asset id.")?;
                let path = row["file"].as_str().context("Missing clip asset file.")?;
                plan.input_paths
                    .entry(id.into())
                    .or_insert_with(|| p.dir.join(path));
            }
        }
        plan.identity = json!({"version":1,"schedule":plan.schedule,"stems":inputs,
            "source_ids":plan.input_paths.keys().collect::<Vec<_>>(),"motion":plan.style["motion"]});
        Ok(Some(plan))
    }

    pub(super) fn has_stems(&self) -> bool {
        !self.stems.is_empty()
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = &str> {
        self.stems.iter().map(|s| s.id.as_str())
    }

    pub(super) fn solo(&self, mix: &Mix) -> bool {
        (mix.narration.solo
            && self.schedule["scenes"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|s| s["kind"] == "narration"))
            || mix.manual().any(|t| t.solo)
            || mix
                .clips()
                .any(|c| c.solo && self.ids().any(|id| id == c.clip_id))
    }

    pub(super) fn render(
        &self,
        ffmpeg: &Path,
        scratch: &Path,
        mix: &Mix,
    ) -> Result<Option<tempfile::NamedTempFile>> {
        if self.stems.is_empty() {
            return Ok(None);
        }
        pcm::render(self, ffmpeg, scratch, mix).map(Some)
    }
}
