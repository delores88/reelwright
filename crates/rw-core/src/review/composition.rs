use super::{Gate, Pins, completed, cut_content};
use crate::{
    format,
    project::{self, Project, digest},
    scenes::RenderInputs,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn composition_design(inputs: &RenderInputs, aspect: &str) -> Result<String> {
    digest(&json!([
        aspect,
        inputs.script,
        inputs.style,
        inputs.brand,
        inputs.media_properties(&inputs.script),
        inputs.media_properties(&inputs.style)
    ]))
}

pub fn narrated_script_sha256(script: &Value) -> Result<String> {
    let projected: Vec<_> = script["scenes"]
        .as_array()
        .context("Missing narration scenes.")?
        .iter()
        .filter(|s| {
            s["narration"]
                .as_array()
                .is_some_and(|lines| !lines.is_empty())
        })
        .map(|s| json!([s["id"], s["sentence_ids"], s["narration"]]))
        .collect();
    digest(&Value::Array(projected))
}

fn has_words(script: &Value) -> bool {
    script["scenes"]
        .as_array()
        .is_some_and(|scenes| scenes.iter().any(|s| s["timing"]["kind"] == "narration"))
}

pub(super) fn no_narration(p: &Project) -> Result<bool> {
    let script = project::read(&p.dir.join("script.json"))?;
    Ok(script["version"] == 2 && !has_words(&script))
}

pub(super) fn not_applicable() -> Value {
    json!({"ok":true,"stage":"voice","status":"not_applicable","reason":"no_narration"})
}

fn recorded(p: &Project, script: &Value, schedule: &Value, pins: &mut Pins) -> Result<Value> {
    if !has_words(script) {
        return Ok(not_applicable());
    }
    let voiced = completed(p, "voice")?;
    ensure!(
        voiced.report["narrated_script_sha256"] == narrated_script_sha256(script)?,
        "Narration lines changed. Make the film again before reviewing."
    );
    let mut settings = super::NarrationInputs::for_script(p, script)?;
    pins.files.extend(settings.dictionary_pin.take());
    ensure!(
        p.state
            .voice_settings_sha256
            .as_ref()
            .map_or_else(|| settings.is_default(), |s| s == &settings.sha256),
        "Take selection or pronunciation dictionary changed. Make the film again."
    );
    let timeline = pins.hash(&p.dir.join("voice/timeline.json"))?;
    let mut wavs = BTreeMap::new();
    let mut recordings = Vec::new();
    let script_scenes = script["scenes"].as_array().context("Missing scenes.")?;
    for (scene, span) in script_scenes
        .iter()
        .zip(schedule["scenes"].as_array().context("Missing schedule.")?)
    {
        if span["narration"].is_null() {
            continue;
        }
        let id = scene["id"].as_str().context("Missing narration id.")?;
        let path = format!("voice/scenes/{id}.wav");
        let sha = pins.hash(&p.dir.join(&path))?;
        let recording = &span["narration"];
        ensure!(
            recording["sha256"] == sha && recording["wav"] == path,
            "Recording changed in scene {id}. Make the film again."
        );
        recordings.push(json!({"scene_id":id,"text":scene["narration"],"lines":recording["lines"],
            "duration_samples":span["end_sample"].as_u64().unwrap()-span["start_sample"].as_u64().unwrap(),
            "path":path,"sha256":sha}));
        wavs.insert(id, sha);
    }
    ensure!(
        digest(&json!([timeline, wavs]))? == voiced.outputs,
        "Narration changed. Make the film again before reviewing."
    );
    Ok(
        json!({"scenes":recordings,"voice_inputs":voiced.inputs,"narration_settings_sha256":settings.sha256}),
    )
}

pub(super) fn snapshot(
    p: &Project,
    stage: &str,
    gate: Gate,
    script: &Value,
    brief: &str,
    pins: &mut Pins,
) -> Result<(String, Value)> {
    if matches!(gate, Gate::Voice) && !has_words(script) {
        return Ok((String::new(), not_applicable()));
    }
    let content = match gate {
        Gate::Storyboard | Gate::Cut => {
            let inputs = RenderInputs::open_project(p)?;
            ensure!(
                &inputs.script == script,
                "Composition changed while opening the review."
            );
            let aspect = format::current(p)?.aspect_ratio;
            let design = composition_design(&inputs, &aspect)?;
            let storyboard = json!({"title":script["title"],"scenes":script["scenes"],"aspect_ratio":aspect,
                "style":inputs.style,"brand":inputs.brand,"design_sha256":design,"brief_sha256":brief});
            pins._design = Some(inputs);
            if matches!(gate, Gate::Storyboard) {
                storyboard
            } else {
                let music = soundtrack(p, pins, script)?;
                let rendered = completed(p, "render")?;
                let joined = completed(p, "join")?;
                if let Some(expected) = rendered.report["burned_caption_sha256"].as_str() {
                    ensure!(
                        pins.hash(&p.dir.join("out/captions.json"))? == expected,
                        "Burned-in captions changed. Make the film again before reviewing the cut."
                    );
                }
                let (saved, _) = pins.json(&p.dir.join("render/timeline-v2.json"))?;
                ensure!(
                    rendered.report["design_sha256"] == design
                        && joined.report["schedule_sha256"] == digest(&music["schedule"])?
                        && saved == music["schedule"]
                        && joined.report["music"] == music["mix_identity"],
                    "Picture, timeline or soundtrack changed. Make the film again before reviewing the cut."
                );
                let (mut cut, _) = cut_content(
                    p,
                    pins,
                    script["scenes"].as_array().context("Missing scenes.")?,
                    music,
                )?;
                // Use integer movie ticks as the revision input. State serialization can change an f64 by one ULP.
                let ticks = (cut["film"]["duration"].as_f64().unwrap()
                    * f64::from(crate::join::MOVIE_TIMESCALE))
                .round() as u64;
                cut["film"]["duration_ticks"] = json!(ticks);
                cut["film"]["duration"] =
                    json!(ticks as f64 / f64::from(crate::join::MOVIE_TIMESCALE));
                cut["design_sha256"] = json!(design);
                cut
            }
        }
        Gate::Voice => {
            let timing = crate::timeline::schedule(&p.dir, script)?;
            recorded(p, script, &timing, pins)?
        }
        Gate::Music => soundtrack(p, pins, script)?,
    };
    Ok((
        digest(&json!(["film-review-v2", p.dir, stage, content]))?,
        content,
    ))
}

fn soundtrack(p: &Project, pins: &mut Pins, script: &Value) -> Result<Value> {
    let mix = crate::mix::Prepared::current(p)?;
    let schedule = mix
        .schedule()
        .context("Composition soundtrack has no timeline.")?;
    let voice = recorded(p, script, schedule, pins)?;
    let content = json!({"mix_version":3,"mix":mix.identity["settings"],"music_tracks":mix.identity["assets"],
        "mix_identity":mix.identity,"schedule":schedule,"narration":voice});
    pins.music = Some(mix);
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::{GateRecord, checkpoint, inspect};

    fn save_script(p: &mut Project, script: &Value) -> Result<()> {
        project::write(&p.dir.join("script.json"), script)?;
        let brief = p.dir.join("brief.md");
        std::fs::write(&brief, "A short product film")?;
        p.complete(
            "script",
            project::file_hash(&brief)?,
            digest(script)?,
            0.,
            json!({}),
        )
    }

    #[test]
    fn storyboard_pins_existing_files_and_rejects_appearing_design() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::open(dir.path())?;
        let script = json!({"version":2,"title":"Title","scenes":[{"id":"same",
            "timing":{"kind":"silent","duration_ms":1200},
            "layers":[{"id":"caption","kind":"text","style":"title","text":"Approved"}]}]});
        save_script(&mut p, &script)?;
        std::fs::create_dir(p.dir.join("design"))?;
        let (_, picture) = crate::review::picture_for_render(&mut p, &script, "16:9")?;
        picture.verify_current(&p)?;
        assert!(
            std::fs::File::options()
                .write(true)
                .open(p.dir.join("script.json"))
                .is_err()
        );
        let path = p.dir.join("design/style.json");
        std::fs::write(&path, crate::design::EXPLAINER)?;
        assert!(
            picture
                .verify_current(&p)
                .unwrap_err()
                .to_string()
                .contains("appeared")
        );
        drop(picture);
        let (_, picture) = crate::review::picture_for_render(&mut p, &script, "16:9")?;
        assert!(std::fs::File::options().write(true).open(path).is_err());
        drop(picture);
        let mut changed = script.clone();
        changed["scenes"][0]["layers"][0]["text"] = json!("Unreviewed text");
        save_script(&mut p, &changed)?;
        assert!(crate::review::picture_for_render(&mut p, &script, "16:9").is_err());
        Ok(())
    }

    #[test]
    fn soundtrack_stays_pinned_from_its_review_gate_until_publication() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::open(dir.path())?;
        let mut script = json!({"version":2,"title":"Opening","scenes":[{"id":"quiet",
            "timing":{"kind":"silent","duration_ms":1200},"layers":[{"kind":"shape","id":"bg","shape":"rect","fill":"#123456"}]}]});
        save_script(&mut p, &script)?;
        let mut approved = String::new();
        for policy in ["skip", "notify", "stop"] {
            p.state
                .settings
                .insert("music_review".into(), json!({"value":policy}));
            if policy == "stop" {
                p.state.reviews.get_mut("music").unwrap().approved = Some(approved.clone());
            }
            let (notice, sound) = crate::review::soundtrack_for_render(&mut p)?;
            if policy == "notify" {
                assert_eq!(notice.as_ref().unwrap()["status"], "review_available");
                approved = sound.revision.clone();
            } else {
                assert!(notice.is_none());
            }
            assert_eq!(sound.mix().schedule().unwrap()["duration_samples"], 57600);
            assert!(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(p.dir.join("script.json"))
                    .is_err(),
                "A different script can enter the final join after review."
            );
            drop(sound);
        }
        script["scenes"][0]["timing"]["duration_ms"] = json!(1700);
        save_script(&mut p, &script)?;
        let (changed, sound) = crate::review::soundtrack_for_render(&mut p)?;
        assert_eq!(changed.unwrap()["status"], "awaiting_review");
        assert_ne!(approved, sound.revision);
        assert_eq!(sound.mix().schedule().unwrap()["duration_samples"], 81600);
        Ok(())
    }

    #[test]
    fn all_voice_policies_skip_a_film_without_narration_and_clear_an_old_approval() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::open(dir.path())?;
        let s = json!({"version":2,"title":"Silence","scenes":[{"id":"hold","timing":{"kind":"silent","duration_ms":100},
            "layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#000000"}]}]});
        save_script(&mut p, &s)?;
        for policy in ["stop", "notify", "skip"] {
            p.state
                .settings
                .insert("voice_review".into(), json!({"value":policy}));
            p.state.reviews.insert(
                "voice".into(),
                GateRecord {
                    presented: "old".into(),
                    approved: Some("old".into()),
                },
            );
            assert_eq!(checkpoint(&mut p, "voice")?, Some(not_applicable()));
            assert!(!p.state.reviews.contains_key("voice"));
        }
        drop(p);
        assert_eq!(inspect(dir.path(), "voice")?, not_applicable());
        Ok(())
    }

    #[test]
    fn voice_review_binds_only_narrated_lines_and_recordings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = Project::open(dir.path())?;
        let mut dirs = p.outputs()?;
        dirs.prepare_render()?;
        let mut s = json!({"version":2,"title":"Mixed","scenes":[{"id":"hold","timing":{"kind":"silent","duration_ms":100},
            "layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#000000"}]},
            {"id":"talk","timing":{"kind":"narration"},"narration":["We are open."],"sentence_ids":["line"],
            "layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#ff0000"}]}]});
        save_script(&mut p, &s)?;
        let time = p.dir.join("voice/timeline.json");
        project::write(
            &time,
            &json!({"scenes":[{"id":"talk","start":0,"end":0.1,"sentences":[{"start":0,"end":0.1}]}]}),
        )?;
        let wav = p.dir.join("voice/scenes/talk.wav");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..4800 {
            writer.write_sample(1_i16)?;
        }
        writer.finalize()?;
        let generation = narrated_script_sha256(&s)?;
        p.complete(
            "voice",
            "inputs".into(),
            digest(&json!([project::file_hash(&time)?,{"talk":project::file_hash(&wav)?}]))?,
            0.,
            json!({"narrated_script_sha256":generation}),
        )?;
        let current = |p: &Project| super::super::snapshot(p, "voice", &mut Pins::default());
        let (before, snapshot) = current(&p)?;
        assert_eq!(snapshot["scenes"].as_array().unwrap().len(), 1);
        s["scenes"][0]["timing"]["duration_ms"] = json!(500);
        save_script(&mut p, &s)?;
        assert_eq!(before, current(&p)?.0);
        s["scenes"][1]["sentence_ids"][0] = json!("new-line");
        save_script(&mut p, &s)?;
        assert!(current(&p).is_err());
        Ok(())
    }
}
