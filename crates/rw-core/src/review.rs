//! Revision-bound reviews of generated film artifacts.
use crate::project::{self, Project, digest};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek},
    path::Path,
};

mod composition;
pub use composition::{composition_design, narrated_script_sha256};
mod narration;
pub use narration::{NarrationInputs, narration_inputs};

#[derive(Default, Serialize, Deserialize)]
pub struct GateRecord {
    pub presented: String,
    pub approved: Option<String>,
}

#[derive(Copy, Clone)]
enum Gate {
    Storyboard,
    Voice,
    Music,
    Cut,
}
impl Gate {
    fn parse(stage: &str) -> Result<Self> {
        Ok(match stage {
            "storyboard" => Self::Storyboard,
            "voice" => Self::Voice,
            "music" => Self::Music,
            "cut" => Self::Cut,
            _ => anyhow::bail!("unknown production review stage"),
        })
    }
}

fn completed<'a>(p: &'a Project, stage: &str) -> Result<&'a project::Stage> {
    p.state
        .stages
        .get(stage)
        .filter(|s| s.status == "done")
        .with_context(|| format!("the {stage} stage must finish before this review"))
}

// Keep the reviewed inputs stable until the approval and its history entry have
// been atomically published, including when an editor replaces a file by rename.
#[derive(Default)]
pub(crate) struct Pins {
    files: Vec<File>,
    pub(crate) music: Option<crate::mix::Prepared>,
    _directories: Option<crate::dirs::Outputs>,
    _design: Option<crate::scenes::RenderInputs>,
}

impl Pins {
    fn hash(&mut self, path: &Path) -> Result<String> {
        let (file, sha) = project::pin_hashed(path)?;
        self.files.push(file);
        Ok(sha)
    }

    fn json(&mut self, path: &Path) -> Result<(Value, String)> {
        let (mut file, sha) = project::pin_hashed(path)?;
        file.rewind()?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let data = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        self.files.push(file);
        Ok((data, sha))
    }
}

pub(crate) fn snapshot(p: &Project, stage: &str, pins: &mut Pins) -> Result<(String, Value)> {
    let gate = Gate::parse(stage)?;
    let (script, _) = pins.json(&p.dir.join("script.json"))?;
    if script["version"] != 2 {
        project::validate(&script)?;
    }
    let brief = pins.hash(&p.dir.join("brief.md"))?;
    let script_hash = digest(&script)?;
    let written = completed(p, "script")?;
    ensure!(
        written.inputs == brief && written.outputs == script_hash,
        "the brief or script changed; make the film again before reviewing"
    );
    if script["version"] == 2 {
        return composition::snapshot(p, stage, gate, &script, &brief, pins);
    }
    let scenes = script["scenes"].as_array().context("missing storyboard")?;
    let mut content = json!({"title": script["title"], "scenes": scenes});
    let mut cut_clock_duration = None;
    if !matches!(gate, Gate::Storyboard) {
        let voiced = completed(p, "voice")?;
        let mut narration = narration_inputs(p)?;
        pins.files.extend(narration.dictionary_pin.take());
        ensure!(
            p.state
                .voice_settings_sha256
                .as_deref()
                .map_or(narration.is_default(), |h| h == narration.sha256),
            "take selection or pronunciation dictionary changed; make the film again before reviewing"
        );
        let file = p.dir.join("voice/timeline.json");
        let (timeline, timeline_hash) = pins.json(&file)?;
        let mut wavs = BTreeMap::new();
        let mut clips = Vec::new();
        for scene in scenes {
            let id = scene["id"].as_str().context("invalid scene id")?;
            let path = format!("voice/scenes/{id}.wav");
            let sha = pins.hash(&p.dir.join(&path))?;
            clips.push(json!({"scene_id": id, "path": path, "sha256": sha}));
            wavs.insert(id, sha);
        }
        ensure!(
            digest(&json!([timeline_hash, wavs]))? == voiced.outputs,
            "narration changed; make the film again before reviewing"
        );
        content = json!({
            "scenes": clips,
            "timeline": timeline,
            "voice_inputs": voiced.inputs,
            "narration_settings_sha256": narration.sha256,
        });
        if matches!(gate, Gate::Music | Gate::Cut) {
            let mix = crate::mix::Prepared::current(p)?;
            if matches!(gate, Gate::Cut) {
                let joined = completed(p, "join")?;
                ensure!(
                    if mix.has_custom_mix() {
                        joined.report["music"] == mix.identity
                    } else {
                        joined.report["music"].is_null()
                    },
                    "soundtrack changed; make the film again before reviewing"
                );
            }
            if mix.has_custom_mix() {
                content = json!({"mix": mix.identity["settings"], "music_tracks":mix.identity["assets"], "narration":content});
            } else if matches!(gate, Gate::Music) {
                content =
                    json!({"mix": "narration_only", "music_tracks": [], "narration": content});
            }
            if matches!(gate, Gate::Music) {
                // A 0.2.0 approval predates normalization, even on a voice-only film.
                content["mix_version"] = json!(2);
            }
            pins.music = Some(mix);
        }
        if matches!(gate, Gate::Cut) {
            (content, cut_clock_duration) = cut_content(p, pins, scenes, content)?;
        }
    }
    let hash = |content: &Value| {
        digest(&json!([
            "film-review-v1",
            p.dir,
            stage,
            brief,
            script_hash,
            content
        ]))
    };
    let mut revision = hash(&content)?;
    if let Some(seconds) = cut_clock_duration
        // Preserve a legacy review made after reopening a project only
        // when its entire original snapshot still matches the saved hash.
        && p.state.reviews.get(stage).is_none_or(|old| old.presented != revision)
    {
        content["film"]["duration"] = json!(seconds);
        revision = hash(&content)?;
    }
    Ok((revision, content))
}

fn cut_content(
    p: &Project,
    pins: &mut Pins,
    scenes: &[Value],
    content: Value,
) -> Result<(Value, Option<f64>)> {
    let mut cut_clock_duration = None;
    let rendered = completed(p, "render")?;
    let joined = completed(p, "join")?;
    ensure!(
        joined.report["aspect_ratio"].as_str().unwrap_or("16:9")
            == crate::format::current(p)?.aspect_ratio,
        "the film format changed; make the film again before reviewing the cut"
    );
    let mut videos = BTreeMap::new();
    for scene in scenes {
        let id = scene["id"].as_str().context("invalid scene id")?;
        videos.insert(
            id,
            pins.hash(&p.dir.join("render").join(format!("{id}.mp4")))?,
        );
    }
    ensure!(
        digest(&json!(videos))? == rendered.outputs,
        "scene render changed; make the film again before reviewing"
    );
    let sha = pins.hash(&p.dir.join("out/film.mp4"))?;
    ensure!(
        sha == joined.outputs,
        "final cut changed; make the film again before reviewing"
    );
    let duration = joined.report["duration"]
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.0)
        .context("missing cut duration")?;
    // The join reports a duration on the MP4 movie clock. Parsing
    // its decimal seconds from state.json can shift a float by one
    // ULP. Recover the tick value before issuing a new revision.
    let scale = f64::from(crate::join::MOVIE_TIMESCALE);
    let ticks = (duration * scale).round();
    ensure!(
        ticks >= 1.0 && ticks <= u64::MAX as f64,
        "invalid cut duration"
    );
    let on_clock = ticks / scale;
    if on_clock != duration
        && serde_json::from_str::<f64>(&serde_json::to_string(&on_clock)?)? == duration
    {
        // Accept only the exact readback of that tick value. A
        // different edited duration can still fall within half a tick.
        cut_clock_duration = Some(on_clock);
    }
    let review = json!({
        "film": {"path": "out/film.mp4", "sha256": sha, "duration": duration},
        "render_inputs": rendered.inputs,
        "scene_renders": videos,
        "join_inputs": joined.inputs,
        "soundtrack": content,
    });
    Ok((review, cut_clock_duration))
}

/// Obtain the revision shown by the most recent stop/notify Make checkpoint.
pub fn inspect(dir: &Path, stage: &str) -> Result<Value> {
    let p = Project::open(dir)?;
    let mut pins = Pins::default();
    pins._directories = Some(p.outputs()?);
    let (revision, content) = snapshot(&p, stage, &mut pins)?;
    if content["status"] == "not_applicable" {
        return Ok(content);
    }
    let record = p
        .state
        .reviews
        .get(stage)
        .context("run make with this review set to stop or notify first")?;
    ensure!(
        record.presented == revision,
        "review artifacts changed; make the film again"
    );
    Ok(json!({
        "ok": true,
        "stage": stage,
        "revision": revision,
        "approved": record.approved.as_deref() == Some(&revision),
        "content": content,
    }))
}

fn review_policy(p: &Project, stage: &str) -> Result<Option<bool>> {
    let policy = match p.state.settings.get(&format!("{stage}_review")) {
        Some(setting) => setting["value"]
            .as_str()
            .context("invalid production review policy")?,
        None => "skip",
    };
    if policy == "skip" {
        return Ok(None);
    }
    ensure!(
        matches!(policy, "stop" | "notify"),
        "unsupported production review policy"
    );
    Ok(Some(policy == "stop"))
}

fn record_presentation(p: &mut Project, stage: &str, revision: &str) -> Result<bool> {
    let record = p.state.reviews.entry(stage.to_owned()).or_default();
    let changed = record.presented != revision;
    if changed {
        record.presented = revision.to_owned();
        record.approved = None;
        p.save()?;
    }
    Ok(changed)
}

/// Called after the verified preview is published, while its inputs are still pinned.
pub(crate) fn present_music_preview(p: &mut Project, revision: &str) -> Result<()> {
    if review_policy(p, "music")?.is_some() {
        record_presentation(p, "music", revision)?;
    }
    Ok(())
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn replay_preserves_approval_and_a_new_preview_requires_review() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let mut p = Project::open(scratch.path())?;
        present_music_preview(&mut p, "skipped")?;
        assert!(p.state.reviews.is_empty());
        p.state
            .settings
            .insert("music_review".into(), json!({"value": "stop"}));
        present_music_preview(&mut p, "first")?;
        p.state.reviews.get_mut("music").unwrap().approved = Some("first".into());
        p.save()?;
        present_music_preview(&mut p, "first")?;
        assert_eq!(p.state.reviews["music"].approved.as_deref(), Some("first"));
        p.state
            .settings
            .insert("music_review".into(), json!({"value": "notify"}));
        present_music_preview(&mut p, "changed")?;
        drop(p);
        let p = Project::open(scratch.path())?;
        assert_eq!(p.state.reviews["music"].presented, "changed");
        assert!(p.state.reviews["music"].approved.is_none());
        Ok(())
    }
}

/// Returns the current review when Make should stop or notify the host.
pub fn checkpoint(p: &mut Project, stage: &str) -> Result<Option<Value>> {
    if stage == "voice" && composition::no_narration(p)? {
        if p.state.reviews.remove("voice").is_some() {
            p.save()?;
        }
        return Ok(Some(composition::not_applicable()));
    }
    let Some(stop) = review_policy(p, stage)? else {
        return Ok(None);
    };
    let mut pins = Pins::default();
    pins._directories = Some(p.outputs()?);
    let (revision, content) = snapshot(p, stage, &mut pins)?;
    checkpoint_revision(p, stage, stop, &revision, content)
}

/// Retain every reviewed recording, asset, setting and clip automation curve
/// through the final mux. The producer's review policy only controls the notice.
pub struct Soundtrack {
    pins: Pins,
    pub revision: String,
}
impl Soundtrack {
    pub fn mix(&self) -> &crate::mix::Prepared {
        self.pins
            .music
            .as_ref()
            .expect("music snapshot prepared its inputs")
    }
}
pub fn soundtrack_for_render(p: &mut Project) -> Result<(Option<Value>, Soundtrack)> {
    let mut pins = Pins::default();
    pins._directories = Some(p.outputs()?);
    let (revision, content) = snapshot(p, "music", &mut pins)?;
    let notice = match review_policy(p, "music")? {
        Some(stop) => checkpoint_revision(p, "music", stop, &revision, content)?,
        None => None,
    };
    Ok((notice, Soundtrack { pins, revision }))
}

fn checkpoint_revision(
    p: &mut Project,
    stage: &str,
    stop: bool,
    revision: &str,
    content: Value,
) -> Result<Option<Value>> {
    let changed = record_presentation(p, stage, revision)?;
    let approved = p.state.reviews[stage].approved.as_deref() == Some(revision);
    if approved || (!changed && !stop) {
        return Ok(None);
    }
    Ok(Some(json!({
        "ok": true,
        "event": "stage_review",
        "status": if stop {"awaiting_review"} else {"review_available"},
        "stage": stage,
        "revision": revision,
        "content": content,
    })))
}

/// Keep the storyboard's documents, their directories, and the source bytes
/// used to compute the reviewed design pinned until the cut is published.
pub struct PictureReview {
    pins: Pins,
    pub design: String,
}

impl PictureReview {
    fn inputs(&self) -> &crate::scenes::RenderInputs {
        self.pins._design.as_ref().expect("composed storyboard")
    }

    pub fn verify(&self) -> Result<()> {
        self.inputs().verify_documents()
    }

    pub fn verify_current(&self, p: &Project) -> Result<()> {
        self.verify()?;
        let current = crate::scenes::RenderInputs::open_project(p)?;
        let aspect = crate::format::current(p)?.aspect_ratio;
        ensure!(
            current.script == self.inputs().script
                && composition_design(&current, aspect)? == self.design,
            "The picture changed after storyboard review. Make the film again."
        );
        Ok(())
    }
}

pub fn picture_for_render(
    p: &mut Project,
    script: &Value,
    aspect: &str,
) -> Result<(Option<Value>, PictureReview)> {
    let mut pins = Pins::default();
    let (revision, content) = snapshot(p, "storyboard", &mut pins)?;
    let inputs = pins
        ._design
        .as_ref()
        .context("Missing composed storyboard.")?;
    ensure!(
        &inputs.script == script && content["aspect_ratio"] == aspect,
        "The script or format changed before storyboard review. Make the film again."
    );
    inputs.verify_documents()?;
    let design = content["design_sha256"]
        .as_str()
        .context("Missing storyboard identity.")?
        .to_owned();
    let notice = match review_policy(p, "storyboard")? {
        Some(stop) => checkpoint_revision(p, "storyboard", stop, &revision, content)?,
        None => None,
    };
    Ok((notice, PictureReview { pins, design }))
}

pub(crate) fn apply(
    p: &mut Project,
    command: &str,
    args: &Value,
    prior: Option<&Value>,
    pins: &mut Pins,
) -> Result<Option<Value>> {
    ensure!(
        args.get("actor").is_none_or(|actor| actor == "user"),
        "production review approval requires a user"
    );
    let stage = args["stage"].as_str().context("review stage required")?;
    let reviewed = args["reviewed_revision"]
        .as_str()
        .context("approval requires reviewed_revision from the presented review")?;
    pins._directories = Some(p.outputs()?);
    let (current, _) = snapshot(p, stage, pins)?;
    ensure!(
        current == reviewed,
        "artifacts changed after review; reopen the review"
    );
    let record = p
        .state
        .reviews
        .get_mut(stage)
        .context("this stage has not been presented for review")?;
    ensure!(
        record.presented == current,
        "review artifacts changed; make the film again"
    );
    if let Some(previous) = prior {
        ensure!(
            previous["gate_revision"] == current
                && previous["approved_after"] == json!(record.approved),
            "stage approval changed since this history entry"
        );
    }
    let approve = command == "approve_stage";
    let desired = approve.then(|| current.clone());
    if record.approved == desired {
        return Ok(None);
    }
    let before = std::mem::replace(&mut record.approved, desired);
    let reverse = if approve {
        "unapprove_stage"
    } else {
        "approve_stage"
    };
    Ok(Some(json!({
        "command": command,
        "args": args,
        "actor": "user",
        "gate_revision": current,
        "approved_before": before,
        "approved_after": record.approved,
        "inverse": {
            "command": reverse,
            "args": {"stage": stage, "reviewed_revision": current},
        },
    })))
}
