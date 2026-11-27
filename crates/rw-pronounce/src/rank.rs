//! Voice candidate spellings with the real narrator and rank them against the user's recording.
use crate::audio::{self, Clip};
use crate::{dtw, features};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Where the narrator lives. All paths come from the caller (the app knows them).
#[derive(Clone, Debug)]
pub struct Narrator {
    /// The `rw-voice` executable (the CPU build or the CUDA build).
    pub voice_exe: PathBuf,
    /// Ming-3.0-tts weights folder.
    pub weights: PathBuf,
    /// The Charlotte anchor file.
    pub anchor: PathBuf,
    pub threads: usize,
    /// The one seed every film take starts from.
    pub seed: u64,
}

#[derive(Clone, Debug)]
pub struct RankRequest {
    pub reference: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    /// The written form (kept in the report; e.g. "SQL").
    pub word: String,
    /// TODO(engine): replace by whisper.cpp word timing; tonight the caller passes the trim.
    pub trim_start: Option<f64>,
    pub trim_end: Option<f64>,
    pub candidates: Vec<String>,
    pub out_dir: PathBuf,
    pub narrator: Narrator,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Ranked {
    pub candidate: String,
    /// Normalized DTW cost; lower is closer. 0 is an identical clip.
    pub score: f64,
    /// Candidate speech seconds divided by reference speech seconds.
    pub duration_ratio: f64,
    pub speech_seconds: f64,
    /// The isolated word (what was compared and what the user should hear).
    pub clip: String,
    /// The whole carrier sentence it was cut from.
    pub carrier_clip: String,
    /// "aligned" when the word was cut between the aligned carrier prefix and suffix; "fallback" when they
    /// left no room (fixed margins were cut instead; treat the score with care).
    pub segmentation: String,
}

fn slug(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let t = t.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if t.is_empty() { "x".into() } else { t }
}

const PREFIX: &str = "We work with,";
const SUFFIX: &str = "every day.";

/// What the narrator is asked to say for a candidate: a carrier sentence (docs/VOICE.md uses
/// "We work with ___ every day."), with commas so the voice pauses either side. A lone word
/// cannot be voiced alone: the narrator refuses it as far too long for its length.
fn narration(candidate: &str) -> String {
    let t = candidate.trim().trim_end_matches(['.', '!', '?', ',']);
    format!("{PREFIX} {t}, {SUFFIX}")
}

/// Cut the candidate word out of its carrier sentence. The prefix and suffix are voiced on their
/// own (same voice, same seed) and aligned to the start and the end of the carrier by DTW; what
/// lies between is the word. Returns the sample range of the (trimmed) carrier, or None if the
/// two alignments leave no room for a word.
pub fn isolate_word(carrier: &Clip, prefix: &[[f32; features::DIM]], suffix: &[[f32; features::DIM]]) -> Option<(usize, usize)> {
    let f = features::mfcc_delta(&carrier.samples, audio::SR);
    let pre_end = dtw::open_end(prefix, &f)?;
    let rev: Vec<_> = f.iter().rev().copied().collect();
    let suf_rev: Vec<_> = suffix.iter().rev().copied().collect();
    let suf_start = f.len() - 1 - dtw::open_end(&suf_rev, &rev)?;
    // frame t covers samples t*160 .. t*160+400
    let (s, e) = ((pre_end + 1) * 160 + 120, suf_start * 160 + 120);
    (e > s + 1600).then_some((s, e.min(carrier.samples.len())))
}

/// Voice every candidate in ONE `rw-voice script` call (one model load), seed fixed so the
/// same spelling always gives the same clip (rw-voice reuses identical takes found in its
/// output folder). Returns each candidate's clip path (a copy under `out_dir/clips`) and the
/// seconds the narrator took.
pub fn voice_candidates(n: &Narrator, candidates: &[String], out_dir: &Path) -> Result<(Vec<PathBuf>, [PathBuf; 2], f64)> {
    let voice_exe = audio::native_exe(&n.voice_exe, "rw-voice")?;
    // `out_dir` is this run's private folder (see `rank`); nothing is shared with another run.
    let work = out_dir.join("voice");
    std::fs::create_dir_all(&work)?;
    let work_real = work.canonicalize()?;
    let clips_dir = out_dir.join("clips");
    std::fs::create_dir_all(&clips_dir)?;
    // A clip the narrator names must be a file inside this run's voice folder.
    let inside = |src: &str| -> Result<PathBuf> {
        let p = Path::new(src);
        let p = if p.is_absolute() { p.to_path_buf() } else { work.join(p) };
        let real = p.canonicalize().with_context(|| format!("narrator clip {src}"))?;
        if !real.starts_with(&work_real) || !real.is_file() {
            return Err(anyhow!("rw-voice named a clip outside the run folder: {src}"));
        }
        Ok(real)
    };
    let mut scenes: Vec<Value> = candidates.iter().enumerate().map(|(i, c)| json!({"id": format!("c{i:02}"), "narration": narration(c), "seeds": [n.seed]})).collect();
    // The carrier's fixed parts, voiced alone, are the templates that find the word's edges.
    scenes.push(json!({"id": "pre", "narration": PREFIX, "seeds": [n.seed]}));
    scenes.push(json!({"id": "suf", "narration": SUFFIX, "seeds": [n.seed]}));
    let plan = work.join("plan.json");
    std::fs::write(&plan, serde_json::to_string_pretty(&json!({"scenes": scenes}))?)?;
    let t = Instant::now();
    let mut cmd = Command::new(&voice_exe);
    cmd.arg("script").arg("--model").arg(&n.weights).arg("--voice").arg(&n.anchor).arg("--plan").arg(&plan).arg("--out-dir").arg(&work).arg("--threads").arg(n.threads.to_string());
    // Model load plus about 8 s a sentence on the CPU build (measured), with generous room.
    let limit = std::time::Duration::from_secs(300 + 40 * (candidates.len() as u64 + 2));
    let out = audio::run_limited(&mut cmd, limit, "rw-voice")?;
    if !out.status.success() {
        return Err(anyhow!("rw-voice failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let seconds = t.elapsed().as_secs_f64();
    let report: Value = serde_json::from_slice(&out.stdout).context("rw-voice printed no JSON report")?;
    let rows = report["scenes"].as_array().ok_or_else(|| anyhow!("rw-voice report has no scenes"))?;
    let mut paths = Vec::new();
    for (i, c) in candidates.iter().enumerate() {
        let id = format!("c{i:02}");
        let row = rows.iter().find(|r| r["scene"] == id.as_str()).ok_or_else(|| anyhow!("rw-voice did not voice {c:?}"))?;
        let src = inside(row["wav"].as_str().ok_or_else(|| anyhow!("no wav for {c:?}"))?)?;
        let dst = clips_dir.join(format!("{i:02}-{}.wav", slug(c)));
        std::fs::copy(&src, &dst).with_context(|| format!("copying {}", src.display()))?;
        paths.push(audio::abs(&dst));
    }
    let mut fixed = Vec::new();
    for (id, name) in [("pre", "carrier-prefix.wav"), ("suf", "carrier-suffix.wav")] {
        let row = rows.iter().find(|r| r["scene"] == id).ok_or_else(|| anyhow!("rw-voice did not voice the carrier {id}"))?;
        let dst = clips_dir.join(name);
        std::fs::copy(inside(row["wav"].as_str().ok_or_else(|| anyhow!("no wav for {id}"))?)?, &dst)?;
        fixed.push(audio::abs(&dst));
    }
    let suf = fixed.pop().unwrap();
    let pre = fixed.pop().unwrap();
    Ok((paths, [pre, suf], seconds))
}

/// Features of the part of a clip that is speech.
fn speech_features(c: &Clip, strongest_only: bool) -> (Vec<[f32; features::DIM]>, f64) {
    let t = audio::normalize(&if strongest_only { audio::trim_silence(c) } else { audio::trim_edges(c) });
    (features::mfcc_delta(&t.samples, audio::SR), t.seconds())
}

pub struct RankOutcome {
    pub json: Value,
    pub ranked: Vec<Ranked>,
}

/// Run the whole ranking in a new private folder `out_dir/run-<unique>`; its `ranking.json` names
/// that folder as `run_dir`.
pub fn rank(req: &RankRequest) -> Result<RankOutcome> {
    if req.candidates.is_empty() {
        return Err(anyhow!("no candidate spellings given"));
    }
    audio::native_exe(&req.narrator.voice_exe, "rw-voice")?;
    std::fs::create_dir_all(&req.out_dir)?;
    let started = Instant::now();
    let full = audio::read_clip(&req.reference, req.ffmpeg.as_deref())?;
    let cut = audio::cut(&full, req.trim_start, req.trim_end);
    audio::require_speech(&cut)?; // before any narrator time is spent
    let (ref_feat, ref_secs) = speech_features(&cut, true);
    if ref_feat.len() < 10 {
        return Err(anyhow!("the reference holds no speech after trimming ({:.2} s)", ref_secs));
    }
    // Everything this run writes goes in its own new folder under the caller's; two runs never meet.
    let run_dir = req.out_dir.join(format!("run-{}", audio::unique_tag()));
    std::fs::create_dir(&run_dir).with_context(|| format!("creating {}", run_dir.display()))?;
    let run_dir = run_dir.canonicalize()?;
    let run_dir = run_dir.to_str().and_then(|t| t.strip_prefix(r"\\?\")).map_or(run_dir.clone(), PathBuf::from);
    let req = &RankRequest { out_dir: run_dir, ..req.clone() };
    // Keep the trimmed reference next to the results so the user can hear exactly what was compared.
    let ref_clip = audio::abs(&req.out_dir.join("reference-trimmed.wav"));
    audio::write_wav(&ref_clip, &audio::trim_silence(&cut))?;

    let mut seen = std::collections::HashSet::new();
    let candidates: Vec<String> = req.candidates.iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty() && seen.insert(c.clone())).collect();
    let (paths, fixed, voice_seconds) = voice_candidates(&req.narrator, &candidates, &req.out_dir)?;

    let t = Instant::now();
    let (pre_feat, _) = speech_features(&audio::read_wav(&fixed[0])?, false);
    let (suf_feat, _) = speech_features(&audio::read_wav(&fixed[1])?, false);
    let words_dir = req.out_dir.join("words");
    std::fs::create_dir_all(&words_dir)?;
    let mut ranked: Vec<Ranked> = Vec::new();
    for (i, (c, p)) in candidates.iter().zip(&paths).enumerate() {
        let carrier = audio::normalize(&audio::trim_edges(&audio::read_wav(p)?));
        let (range, segmentation) = match isolate_word(&carrier, &pre_feat, &suf_feat) {
            Some(r) => (r, "aligned"),
            None => ((audio::SR as usize * 65 / 100, carrier.samples.len().saturating_sub(audio::SR as usize * 65 / 100)), "fallback"),
        };
        let word = Clip { samples: carrier.samples.get(range.0..range.1.max(range.0)).unwrap_or(&[]).to_vec() };
        let word_path = audio::abs(&words_dir.join(format!("{i:02}-{}.wav", slug(c))));
        audio::write_wav(&word_path, &audio::trim_edges(&word))?;
        let (feat, secs) = speech_features(&word, false);
        ranked.push(Ranked {
            candidate: c.clone(),
            score: dtw::normalized_cost(&ref_feat, &feat) as f64,
            duration_ratio: secs / ref_secs,
            speech_seconds: secs,
            clip: word_path.display().to_string(),
            carrier_clip: p.display().to_string(),
            segmentation: segmentation.into(),
        });
    }
    let rank_seconds = t.elapsed().as_secs_f64();
    ranked.sort_by(|a, b| a.score.total_cmp(&b.score));
    let top3: Vec<&str> = ranked.iter().take(3).map(|r| r.clip.as_str()).collect();
    let json = json!({
        "word": req.word,
        "run_dir": req.out_dir.display().to_string(),
        "reference_clip": audio::abs(&req.reference).display().to_string(),
        "reference_trimmed_clip": ref_clip.display().to_string(),
        "reference_speech_seconds": ref_secs,
        "trim": {"start": req.trim_start, "end": req.trim_end},
        "method": "MFCC c1-12 + deltas, CMN, DTW cost per step (lower = closer)",
        "candidates": ranked,
        "top_three_clips": top3,
        "timing": {"voicing_seconds": voice_seconds, "ranking_seconds": rank_seconds, "total_seconds": started.elapsed().as_secs_f64()},
    });
    // Published last and atomically: a reader sees the whole result or none.
    let tmp = req.out_dir.join("ranking.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&json)?)?;
    std::fs::rename(&tmp, req.out_dir.join("ranking.json"))?;
    Ok(RankOutcome { json, ranked })
}
