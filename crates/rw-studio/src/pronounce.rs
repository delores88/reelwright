//! Pronunciation by example from the audio review (docs/VOICE.md section 2):
//! a word marked as said wrong, the user's clip of how it should sound,
//! candidate spellings ranked against that clip by `rw-pronounce rank`, and
//! the one the user picks by ear saved with `rw-pronounce dict add` in the
//! brand kit's dictionary ([`crate::review::dictionary_path`]).
//!
//! The candidate spellings come from the film's own writer session
//! ([`suggest`]: `rw-agents pronunciation`, which resumes the completed
//! writer's native thread on its original provider and returns six to ten
//! spellings). Nothing here makes spellings up: a film without its writer
//! session gets none, and the user types their own.

use crate::{Result, StudioError, library, make, tools::Tools};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A word as the dictionary takes it: it starts and ends with a letter or digit.
pub fn check_word(word: &str) -> Result<String> {
    let w = word.trim();
    let ok = !w.is_empty()
        && w.chars().count() <= 64
        && w.chars().next().is_some_and(char::is_alphanumeric)
        && w.chars().last().is_some_and(char::is_alphanumeric)
        && !w.chars().any(char::is_control);
    if !ok {
        return Err(StudioError::new("refused", "Mark one word", "A pronunciation is for one word or name that starts and ends with a letter or digit.", "Click the word in the line, then record or type how it sounds."));
    }
    Ok(w.to_owned())
}

/// Spellings for a marked word from the film's writer session, or why there are none.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestions {
    pub word: String,
    /// `done`, `writer_unavailable` (no completed writer session of this film's own), `needs_sign_in` or `cancelled` (stopped by the owner; no spellings).
    pub status: &'static str,
    /// Six to ten distinct spellings, exactly as the writer returned them.
    pub candidates: Vec<String>,
    /// The writer's provider, model and effort (done), or the provider to sign in to.
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// `not_signed_in`, `expired` or `subscription_required` (needs_sign_in).
    pub reason: Option<String>,
}

/// Ask the film's own writer session for spellings of `word`
/// (`rw-agents pronunciation --project DIR --word WORD`). This is one provider
/// turn on the user's subscription, so the interface runs it only on request.
/// The word must appear in the narration; the script is not changed.
pub fn suggest(tools: &Tools, film: &Path, word: &str) -> Result<Suggestions> {
    suggest_with_start(tools, film, word, |_| {})
}

/// `suggest`, telling the caller the suggestion's own request id as soon as
/// the engine admits it (`PronunciationStarted`, before any provider is
/// contacted). Keep it as a string and pass it to [`stop`]; the id belongs to
/// this suggestion only.
pub fn suggest_with_start(tools: &Tools, film: &Path, word: &str, mut started: impl FnMut(&str)) -> Result<Suggestions> {
    let word = check_word(word)?;
    let mut cmd = Command::new(&tools.agents);
    cmd.args(["pronunciation".as_ref(), "--project".as_ref(), film.as_os_str(), "--word".as_ref(), word.as_ref()]);
    make::provider_env(tools, &mut cmd);
    make::hide(&mut cmd);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| {
        StudioError::new("engine", "The writer could not be reached", format!("Starting {} failed: {e}.", library::display(&tools.agents)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
        }
        text
    });
    let mut last: Option<Value> = None;
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(std::result::Result::ok) {
            let Ok(row) = serde_json::from_str::<Value>(line.trim()) else { continue };
            if let Some(id) = start_id(&row) {
                started(id);
            }
            last = Some(row);
        }
    }
    let _ = child.wait();
    let stderr = stderr_reader.join().unwrap_or_default();
    suggestions_from(&word, last.as_ref(), stderr.trim())
}

/// The suggestion id in the engine's start line, when this row is that line.
fn start_id(row: &Value) -> Option<&str> {
    let id = row["request_id"].as_str()?;
    (row["event"] == "PronunciationStarted" && row["status"] == "running" && make::request_id_ok(id)).then_some(id)
}

/// Stop the suggestion with this id (`rw-agents cancel --project DIR
/// --request-id ID`). Only that suggestion: a finished, replaced or foreign id
/// is refused by the engine. The suggestion's own process then ends with a
/// `cancelled` answer and no spellings. Nothing is changed in the film.
pub fn stop(tools: &Tools, film: &Path, request_id: &str) -> Result<()> {
    if !make::request_id_ok(request_id) {
        return Err(StudioError::refused("That is not one of the writer's requests."));
    }
    let (row, stderr) = make::agents_call(tools, &["cancel".as_ref(), "--project".as_ref(), film.as_os_str(), "--request-id".as_ref(), request_id.as_ref()])?;
    match row {
        Some(r) if r["ok"] == true && r["status"] == "cancelled" => Ok(()),
        other => {
            let message = other.as_ref().and_then(|r| r["message"].as_str()).unwrap_or(&stderr);
            Err(StudioError::new("refused", "That suggestion already ended", message.chars().take(300).collect::<String>(), "Ask the writer again if you still want spellings."))
        }
    }
}

fn suggestions_from(word: &str, row: Option<&Value>, stderr: &str) -> Result<Suggestions> {
    let text = |k: &str| row.and_then(|r| r[k].as_str()).map(str::to_owned);
    let none = |status| Suggestions { word: word.to_owned(), status, candidates: Vec::new(), provider: text("provider"), model: None, effort: None, reason: None };
    match row {
        Some(r) if r["ok"] == true && r["status"] == "done" && r["word"] == word => {
            let candidates: Vec<String> = r["candidates"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            if !(6..=10).contains(&candidates.len()) {
                return Err(StudioError::new("engine", "The writer's spellings could not be used", "It did not return six to ten spellings.", "Ask again, or type your own spellings."));
            }
            Ok(Suggestions { candidates, model: text("model"), effort: text("effort"), ..none("done") })
        }
        Some(r) if r["ok"] == true && r["status"] == "writer_unavailable" => Ok(none("writer_unavailable")),
        // Stopped by the owner: no spellings, nothing changed.
        Some(r) if r["ok"] == true && r["status"] == "cancelled" => Ok(none("cancelled")),
        Some(r) if r["status"] == "needs_sign_in" || r["event"] == "NeedsSignIn" => Ok(Suggestions { reason: text("reason"), ..none("needs_sign_in") }),
        other => {
            let message = other.and_then(|r| r["message"].as_str()).unwrap_or(stderr);
            let m = message.to_ascii_lowercase();
            Err(if m.contains("no longer appears in the film narration") || m.contains("select one word") {
                StudioError::new("refused", "That word is not in the narration now", "The writer suggests spellings only for a word the film says.", "Voice review is read again; mark the word in its line.")
            } else if m.contains("narration changed while") {
                StudioError::new("script", "The script changed while the writer was suggesting", "Its spellings were for the earlier narration, so none were kept.", "Ask the writer again.")
            } else if m.contains("another") && m.contains("using this project") || m.contains("already running") {
                StudioError::new("busy", "The writer is busy with this film", "Another writer request is running in this film's folder.", "Wait for it to finish, then ask again.")
            } else {
                StudioError::new("engine", "The writer could not suggest spellings", message.chars().take(400).collect::<String>(), "Try again, or type your own spellings.")
            })
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Ranked {
    pub candidate: String,
    /// Acoustic distance to the user's clip (lower is closer).
    pub score: f64,
    pub clip: String,
    pub duration_ratio: f64,
    /// `aligned`, or `fallback` when the word's edges were guessed.
    pub segmentation: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct Ranking {
    pub word: String,
    /// The user's clip, as used for the ranking (trimmed to the word).
    pub reference: String,
    pub reference_trimmed: Option<String>,
    /// Best first.
    pub candidates: Vec<Ranked>,
    pub run_dir: String,
    pub seconds: f64,
}

const AUDIO: [&str; 7] = ["wav", "m4a", "mp3", "aac", "flac", "ogg", "mp4"];

/// Rank spellings against the user's clip: `rw-pronounce rank`, in the film's
/// `.reelwright\pronounce` folder (each run in its own folder). It voices every
/// candidate with the locked narrator, so it takes about 8 s a candidate on the CPU.
pub fn rank(pronounce: &Path, tools: &Tools, film: &Path, word: &str, clip: &Path, candidates: &[String]) -> Result<Ranking> {
    let word = check_word(word)?;
    let ext = clip.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !clip.is_absolute() || !clip.is_file() || !AUDIO.contains(&ext.as_str()) {
        return Err(StudioError::new("refused", "That recording cannot be used", "Use a WAV, M4A, MP3, AAC, FLAC or OGG clip of the word.", "Record the word again, or choose another clip."));
    }
    let list: Vec<&String> = candidates.iter().filter(|c| !c.trim().is_empty() && c.chars().count() <= 64).take(12).collect();
    if list.len() < 2 {
        return Err(StudioError::new("refused", "Two spellings at least", "The ranking compares spellings with each other.", "Add another spelling, then rank again."));
    }
    let out = film.join(".reelwright").join("pronounce");
    fs::create_dir_all(&out).map_err(|e| StudioError::io("Making the pronunciation folder", &e))?;
    let mut cmd = Command::new(pronounce);
    cmd.args(["rank", "--reference"]).arg(clip).arg("--word").arg(&word);
    for c in &list {
        cmd.arg("--candidate").arg(c.as_str());
    }
    cmd.arg("--out-dir").arg(&out).arg("--voice-exe").arg(&tools.voice).arg("--weights").arg(&tools.weights).arg("--anchor").arg(&tools.anchor).arg("--ffmpeg").arg(&tools.ffmpeg);
    make::hide(&mut cmd);
    let t = std::time::Instant::now();
    let done = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(|e| {
        StudioError::new("engine", "The pronunciation ranker could not start", format!("Starting {} failed: {e}.", library::display(pronounce)), "Reinstall Reelwright, or check engine.json.")
    })?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr).trim().trim_start_matches("rw-pronounce: ").chars().take(400).collect::<String>();
        let lower = why.to_lowercase();
        return Err(if lower.contains("speech") || lower.contains("silent") || lower.contains("quiet") {
            StudioError::new("refused", "The clip is too quiet", why, "Record the word again, a little closer to the microphone.")
        } else {
            StudioError::new("engine", "The spellings could not be ranked", why, "Try again. If it keeps failing, record the word again.")
        });
    }
    let v: Value = serde_json::from_slice(&done.stdout).map_err(|_| StudioError::new("engine", "The ranker gave no result", "rw-pronounce printed no ranking.", "Try again."))?;
    let ranked = v
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Ranked {
                candidate: c.get("candidate")?.as_str()?.to_owned(),
                score: c.get("score")?.as_f64()?,
                clip: library::display(Path::new(c.get("clip")?.as_str()?)),
                duration_ratio: c.get("duration_ratio").and_then(Value::as_f64).unwrap_or(0.0),
                segmentation: c.get("segmentation").and_then(Value::as_str).unwrap_or("").to_owned(),
            })
        })
        .collect();
    Ok(Ranking {
        word,
        reference: library::display(clip),
        reference_trimmed: v.get("reference_trimmed_clip").and_then(Value::as_str).map(|p| library::display(Path::new(p))),
        candidates: ranked,
        run_dir: v.get("run_dir").and_then(Value::as_str).map(|p| library::display(Path::new(p))).unwrap_or_default(),
        seconds: (t.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    })
}

/// Save the picked spelling in the brand kit's dictionary (`rw-pronounce dict
/// add`), with the user's clip and the picked candidate's clip.
pub fn pick(pronounce: &Path, dict: &Path, written: &str, spoken: &str, reference: Option<&Path>, chosen: Option<&Path>) -> Result<u64> {
    let written = check_word(written)?;
    let spoken = spoken.trim();
    if spoken.is_empty() || spoken.chars().count() > 64 || spoken.chars().any(char::is_control) {
        return Err(StudioError::new("refused", "Type how it sounds", "A spelling is a few letters or words.", "Pick one of the spellings, or type your own."));
    }
    if let Some(parent) = dict.parent() {
        fs::create_dir_all(parent).map_err(|e| StudioError::io("Making the brand kit folder", &e))?;
    }
    let mut cmd = Command::new(pronounce);
    cmd.args(["dict", "add", "--dict"]).arg(dict).arg("--written").arg(&written).arg("--spoken").arg(spoken);
    for (flag, p) in [("--reference", reference), ("--chosen", chosen)] {
        if let Some(p) = p.filter(|p| p.is_file()) {
            cmd.arg(flag).arg(p);
        }
    }
    make::hide(&mut cmd);
    let done = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(|e| {
        StudioError::new("engine", "The dictionary could not be updated", format!("Starting {} failed: {e}.", library::display(pronounce)), "Reinstall Reelwright, or check engine.json.")
    })?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr).trim().trim_start_matches("rw-pronounce: ").chars().take(400).collect::<String>();
        return Err(StudioError::new("engine", "The pronunciation was not saved", why, "Try again."));
    }
    let v: Value = serde_json::from_slice(&done.stdout).unwrap_or(Value::Null);
    Ok(v.get("entries").and_then(Value::as_u64).unwrap_or(0))
}

/// Clips a pronunciation can come from: the film's own recordings, newest first.
pub fn clips(film: &Path) -> Vec<PathBuf> {
    let mut list: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(film.join("recordings"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str())))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.0));
    list.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows `rw-agents pronunciation` prints (spikes/slice3-agents/evidence/protocol.json and legacy.json).
    #[test]
    fn the_writers_spellings_and_its_refusals() {
        assert!(check_word(".NET").is_err() && check_word("AT&T").is_ok());
        let done = serde_json::json!({"ok":true,"stage":"pronunciation","status":"done","word":"Worcestershire",
            "candidates":["Wuss-ter-sher","Woos-ter-sheer","Wuss-tuh-shuh","Wor-ster-shire","Woos-ter-shur","Wor-ces-ter-shire"],
            "provider":"codex","writer_request_id":"1764","script_sha256":"ab","attempts":2,"model":"gpt-6.1-sol","effort":"medium"});
        let s = suggestions_from("Worcestershire", Some(&done), "").unwrap();
        assert_eq!((s.status, s.candidates.len(), s.candidates[2].as_str(), s.provider.as_deref(), s.model.as_deref()), ("done", 6, "Wuss-tuh-shuh", Some("codex"), Some("gpt-6.1-sol")));
        // A reply for another word is not taken as this word's spellings.
        assert!(suggestions_from("Worcestershire", Some(&serde_json::json!({"ok":true,"status":"done","word":"Worcester","candidates":done["candidates"]})), "").is_err());
        let unavailable = serde_json::json!({"ok":true,"stage":"pronunciation","status":"writer_unavailable","word":"Worcestershire","message":"This film has no completed, locally owned writer session."});
        let s = suggestions_from("Worcestershire", Some(&unavailable), "").unwrap();
        assert_eq!((s.status, s.candidates.len()), ("writer_unavailable", 0), "no made-up spellings");
        let signin = serde_json::json!({"ok":true,"stage":"pronunciation","status":"needs_sign_in","word":"Worcestershire","provider":"claude","reason":"expired","event":"NeedsSignIn"});
        let s = suggestions_from("Worcestershire", Some(&signin), "").unwrap();
        assert_eq!((s.status, s.provider.as_deref(), s.reason.as_deref()), ("needs_sign_in", Some("claude"), Some("expired")));
        let cancelled = serde_json::json!({"event":"RequestCancelled","ok":true,"provider":"codex","request_id":"296574115540869846174958876311090949689","stage":"pronunciation","status":"cancelled","word":"Worcestershire","writer_request_id":"1764"});
        let s = suggestions_from("Worcestershire", Some(&cancelled), "").unwrap();
        assert_eq!((s.status, s.candidates.len()), ("cancelled", 0), "a stopped suggestion has no spellings");
        // Only the engine's start line carries the id Stop may use.
        let start = serde_json::json!({"event":"PronunciationStarted","provider":"codex","request_id":"296574115540869846174958876311090949689","stage":"pronunciation","status":"running","word":"Worcestershire","writer_request_id":"1764"});
        assert_eq!(start_id(&start), Some("296574115540869846174958876311090949689"));
        assert_eq!(start_id(&cancelled), None);
        assert_eq!(start_id(&done), None);
        assert_eq!(start_id(&serde_json::json!({"event":"PronunciationStarted","status":"running","request_id":"../x"})), None);
        let gone = serde_json::json!({"ok":false,"code":"stage_failed","message":"selected word no longer appears in the film narration"});
        assert_eq!(suggestions_from("Worcestershire", Some(&gone), "").unwrap_err().title, "That word is not in the narration now");
    }
}
