//! Voice a whole film project (docs/SLICE.md): `script.json` in, `voice/takes/`,
//! `voice/scenes/<scene_id>.wav` and `voice/timeline.json` out.
//!
//! - Every sentence is voiced with the locked profile, one take at a time in the seed order
//!   7, 107, 207, â€¦. A stored take is reused only when its sidecar matches the text, the
//!   prepared text, the model files and every setting (`Narrator::take_stored`).
//! - A narration plan may supply a spoken spelling and an exact chosen take. With automatic
//!   selection the first take that passes the stop and length checks wins. `all_takes`
//!   records the other attempts for review.
//! - Nothing is written unless it is complete: every file goes to a temporary name and is
//!   renamed, and a file whose content did not change is left untouched.
//! - Any sentence without an acceptable take fails the whole run with an error that names it.

use crate::error::VoiceError;
use crate::narrator::{Narrator, publish, write_scene};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct FilmOptions {
    /// The project folder; `script.json` is read from it and `voice/` is written into it.
    pub project: PathBuf,
    /// Takes to try per sentence (seeds 7 + 100 * k), at least 1.
    pub takes: usize,
    /// Voice every take even after one passes.
    pub all_takes: bool,
    /// Silence after the last sentence of each scene, inside the scene's WAV.
    pub tail_seconds: f64,
}

/// A failure of the whole run: a short code and a plain message that names the scene and sentence.
#[derive(Debug)]
pub struct FilmError {
    pub code: &'static str,
    pub message: String,
}

impl FilmError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

struct Scene {
    id: String,
    sentences: Vec<Line>,
}

#[derive(Debug)]
struct Line {
    written: String,
    spoken: String,
    seed: Option<u64>,
}

fn plan_line(plan: Option<&Value>, scene: &str, sentence: Option<&str>, written: &str) -> Result<Line, FilmError> {
    let Some(plan) = plan else {
        return Ok(Line { written: written.to_owned(), spoken: written.to_owned(), seed: None });
    };
    let mismatch = || FilmError::new("bad_plan", format!("the narration plan no longer matches scene {scene}"));
    let item = &plan["scenes"][scene][sentence.ok_or_else(mismatch)?];
    if item["written"].as_str() != Some(written) {
        return Err(mismatch());
    }
    let spoken = item["spoken"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(mismatch)?;
    let seed = match &item["seed"] {
        Value::Null => None,
        value => Some(value.as_u64().ok_or_else(mismatch)?),
    };
    Ok(Line { written: written.to_owned(), spoken: spoken.to_owned(), seed })
}

fn read_script(opts: &FilmOptions, plan: Option<&Value>) -> Result<Vec<Scene>, FilmError> {
    let path = opts.project.join("script.json");
    let text = std::fs::read_to_string(&path).map_err(|e| FilmError::new("no_script", format!("cannot read {}: {e}", path.display())))?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| FilmError::new("bad_script", format!("{} is not valid JSON: {e}", path.display())))?;
    let list = v["scenes"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| FilmError::new("bad_script", "script.json has no scenes"))?;
    let mut scenes: Vec<Scene> = Vec::new();
    for (n, sc) in list.iter().enumerate() {
        let id = sc["id"].as_str().ok_or_else(|| FilmError::new("bad_script", format!("scene {} has no id", n + 1)))?;
        // The id becomes a file name (voice/scenes/<id>.wav), so it may only hold safe characters.
        let safe = !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !safe {
            return Err(FilmError::new("bad_scene_id", format!("scene id {id:?} must be 1 to 64 letters, digits, '_' or '-'")));
        }
        if scenes.iter().any(|s| s.id.eq_ignore_ascii_case(id)) {
            return Err(FilmError::new("bad_scene_id", format!("scene id {id:?} is used twice")));
        }
        let narration = sc["narration"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| FilmError::new("bad_script", format!("scene {id:?} has no narration list")))?;
        let mut sentences = Vec::new();
        for (i, s) in narration.iter().enumerate() {
            let s = s.as_str().ok_or_else(|| FilmError::new("bad_script", format!("scene {id:?}, sentence {}: not text", i + 1)))?;
            sentences.push(plan_line(plan, id, sc["sentence_ids"][i].as_str(), s)?);
        }
        scenes.push(Scene { id: id.to_string(), sentences });
    }
    Ok(scenes)
}

fn code_of(e: &anyhow::Error) -> &'static str {
    match e.downcast_ref::<VoiceError>() {
        Some(VoiceError::EmptyText) | Some(VoiceError::NothingToSay { .. }) => "empty_sentence",
        Some(VoiceError::UnsupportedText { .. }) => "unsupported_text",
        Some(VoiceError::LineDoesNotFit { .. }) => "line_does_not_fit",
        Some(VoiceError::TakeFailed { .. }) => "no_acceptable_take",
        Some(VoiceError::TokenOutOfRange { .. }) | Some(VoiceError::TokenizerMismatch(_)) | Some(VoiceError::ModelMismatch(_)) => "model",
        Some(VoiceError::SplitLostText { .. }) => "bad_script",
        None => "failed",
    }
}

/// Voice the project. `progress` receives one JSON object per finished sentence and scene.
/// Returns the final report; `voice/timeline.json` is written last, only on success.
pub fn voice_film(n: &mut Narrator, opts: &FilmOptions, progress: &mut dyn FnMut(Value)) -> Result<Value, FilmError> {
    voice_film_with_plan(n, opts, None, progress)
}

pub fn voice_film_with_plan(n: &mut Narrator, opts: &FilmOptions, plan: Option<&Value>, progress: &mut dyn FnMut(Value)) -> Result<Value, FilmError> {
    let t0 = std::time::Instant::now();
    if plan.is_some_and(|p| p["format"] != 1 || !p["scenes"].is_object()) {
        return Err(FilmError::new("bad_plan", "unsupported narration plan"));
    }
    let scenes = read_script(opts, plan)?;
    let total: usize = scenes.iter().map(|s| s.sentences.len()).sum();
    let at = |sc: &Scene, i: usize| format!("scene {:?}, sentence {} ({:?})", sc.id, i + 1, sc.sentences[i].written);

    // Check every sentence before voicing any: empty lines and lines that cannot fit fail here.
    for sc in &scenes {
        for i in 0..sc.sentences.len() {
            n.plan(&sc.sentences[i].spoken).map_err(|e| FilmError::new(code_of(&e), format!("{}: {e:#}", at(sc, i))))?;
        }
    }

    let voice = opts.project.join("voice");
    let (takes_dir, scenes_dir) = (voice.join("takes"), voice.join("scenes"));
    for d in [&takes_dir, &scenes_dir] {
        std::fs::create_dir_all(d).map_err(|e| FilmError::new("io", format!("cannot create {}: {e}", d.display())))?;
    }

    let (mut done, mut reused, mut voiced) = (0usize, 0usize, 0usize);
    let (mut gen_s, mut audio_s) = (0f64, 0f64);
    let (mut timeline, mut picks) = (Vec::new(), Vec::new());
    let mut film_seconds = 0f64;
    for sc in &scenes {
        let mut waves: Vec<Vec<f32>> = Vec::new();
        for (i, sentence) in sc.sentences.iter().enumerate() {
            let mut picked = None;
            let mut failures: Vec<String> = Vec::new();
            let attempts = if sentence.seed.is_some() { 1 } else { opts.takes.max(1) };
            for k in 0..attempts {
                if picked.is_some() && !opts.all_takes {
                    break;
                }
                let seed = sentence.seed.unwrap_or_else(|| 7 + 100 * k as u64);
                // Takes are named by the hash of their text and settings only (docs/SLICE.md), never by
                // position, so moving or inserting sentences does not voice unchanged text again.
                match n.take_stored(&takes_dir, "take", &sentence.spoken, seed) {
                    Ok(t) => {
                        if t.reused {
                            reused += 1;
                        } else {
                            voiced += 1;
                            gen_s += t.result["gen_seconds"].as_f64().unwrap_or(0.0);
                            audio_s += t.result["model_audio_seconds"].as_f64().unwrap_or(0.0);
                        }
                        if picked.is_none() {
                            picked = Some((seed, t));
                        }
                    }
                    // This take failed its checks: try the next seed.
                    Err(e) if matches!(e.downcast_ref::<VoiceError>(), Some(VoiceError::TakeFailed { .. })) => failures.push(format!("{e:#}")),
                    Err(e) => return Err(FilmError::new(code_of(&e), format!("{}: {e:#}", at(sc, i)))),
                }
            }
            let Some((seed, t)) = picked else {
                return Err(FilmError::new("no_acceptable_take", format!("{}: none of {} takes passed the stop and length checks. {}", at(sc, i), attempts, failures.join(" | "))));
            };
            done += 1;
            let steps: u64 = t.result["chunks"].as_array().map_or(0, |c| c.iter().filter_map(|x| x["steps"].as_u64()).sum());
            let wav = t.wav.display().to_string();
            progress(json!({"stage": "voice", "done": done, "total": total, "scene": sc.id, "sentence": i + 1, "take_seed": seed,
                "reused": t.reused, "steps": steps, "speech_seconds": t.result["speech_seconds"], "take": wav}));
            picks.push(json!({"scene": sc.id, "sentence": i + 1, "text": sentence.written, "spoken_text": sentence.spoken, "take_seed": seed, "reused": t.reused, "take": wav}));
            waves.push(t.wave48);
        }
        let refs: Vec<(&str, &[f32])> = sc.sentences.iter().map(|line| line.written.as_str()).zip(waves.iter().map(Vec::as_slice)).collect();
        let path = scenes_dir.join(format!("{}.wav", sc.id));
        let scene = write_scene(&path, &refs, opts.tail_seconds).map_err(|e| FilmError::new("io", format!("scene {:?}: {e:#}", sc.id)))?;
        let r = |x: f64| (x * 10_000.0).round() / 10_000.0;
        let (start, end) = (film_seconds, film_seconds + scene.seconds);
        timeline.push(json!({"id": sc.id, "start": r(start), "end": r(end),
            "sentences": scene.sentences.iter().map(|&(a, b)| json!({"start": r(start + a), "end": r(start + b)})).collect::<Vec<_>>()}));
        progress(json!({"stage": "join", "scene": sc.id, "seconds": r(scene.seconds), "changed": scene.changed, "wav": path.display().to_string()}));
        film_seconds = end;
    }

    let r = |x: f64| (x * 10_000.0).round() / 10_000.0;
    let timeline_path = voice.join("timeline.json");
    let body = serde_json::to_string_pretty(&json!({"scenes": timeline, "duration": r(film_seconds)})).map_err(|e| FilmError::new("failed", e.to_string()))?;
    let timeline_changed = publish(&timeline_path, body.as_bytes()).map_err(|e| FilmError::new("io", format!("{e:#}")))?;
    Ok(json!({"ok": true, "stage": "voice", "scenes": scenes.len(), "sentences": total, "takes_reused": reused, "takes_voiced": voiced,
        "duration": r(film_seconds), "tail_seconds": opts.tail_seconds, "timeline": timeline_path.display().to_string(), "timeline_changed": timeline_changed,
        "seconds": r(t0.elapsed().as_secs_f64()), "voicing_seconds": r(gen_s), "model_audio_seconds": r(audio_s), "picks": picks}))
}
