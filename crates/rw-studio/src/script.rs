//! A film's script as the Script review area shows it (BRIEF item 4): scene
//! by scene, each line with its spoken length, what changed since the last
//! approval, and where the review gate stands.
//!
//! Lengths are measured once a line is voiced (`voice/timeline.json`, and
//! only while the line's text still matches what was voiced, by the digest
//! rw-core keeps in `state.json`); before that they are estimated from the
//! narrator's pace on this laptop (S9: 5 words in 2.13 s, 8 words in 2.99 s
//! and 3.15 s).
//!
//! The gate is rw-core's: `state.json` holds the script stage's status and
//! the digest of the script it stopped on, and `approved_script` holds the
//! digest the user approved. [`digest`] computes the same digest rw-core
//! does (SHA-256 of the compact JSON with sorted keys).

use crate::{Result, StudioError, library};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

const JSON_LIMIT: u64 = 8 * 1024 * 1024;

/// Seconds the narrator takes for a line, before it is voiced.
pub fn estimate_line(text: &str) -> f64 {
    let words = words(text);
    if words == 0 { 0.0 } else { 0.35 + 0.34 * words as f64 }
}
/// The pause between two lines in one scene, and the tail after a scene.
const GAP_S: f64 = 0.35;
const TAIL_S: f64 = 0.8;

pub fn words(text: &str) -> u32 {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count() as u32
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// rw-core's digest of a JSON value: SHA-256 of compact JSON, keys sorted.
pub fn digest(v: &Value) -> String {
    let mut out = Vec::new();
    canonical(v, &mut out);
    hex(&Sha256::digest(&out))
}
fn canonical(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(map) => {
            out.push(b'{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                out.extend(serde_json::to_vec(k).unwrap_or_default());
                out.push(b':');
                canonical(&map[*k], out);
            }
            out.push(b'}');
        }
        Value::Array(list) => {
            out.push(b'[');
            for (i, item) in list.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                canonical(item, out);
            }
            out.push(b']');
        }
        other => out.extend(serde_json::to_vec(other).unwrap_or_default()),
    }
}
pub fn file_sha256(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(hex(&h.finalize()))
}

pub fn read_json(path: &Path) -> Option<Value> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > JSON_LIMIT {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// A scene id that may name a file (`render\<id>.mp4`, `voice\scenes\<id>.wav`):
/// the rule `rw-agents` applies when it validates a film's script. 1 to 64
/// ASCII letters, digits, `_` and `-`, and not a Windows device name. A
/// script.json brought in from elsewhere is not trusted to follow it.
pub fn scene_file_id(id: &str) -> bool {
    let upper = id.to_ascii_uppercase();
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        && !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")).is_some_and(|s| s.len() == 1 && s.bytes().all(|c| c.is_ascii_digit()))
}

/// `<film>\<sub>\<scene>.<ext>`, or none when the scene id may not name a file.
pub fn scene_file(film: &Path, sub: &[&str], scene: &str, ext: &str) -> Option<PathBuf> {
    scene_file_id(scene).then(|| sub.iter().fold(film.to_path_buf(), |p, s| p.join(s)).join(format!("{scene}.{ext}")))
}

/// The scene ids in script order, once there is a script.
pub fn scene_ids(film: &Path) -> Result<Option<Vec<String>>> {
    let Some(script) = read_json(&film.join("script.json")) else { return Ok(None) };
    Ok(Some(
        script
            .get("scenes")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_owned)).collect())
            .unwrap_or_default(),
    ))
}

/// What a make of this film is expected to do, for its first finish time.
#[derive(Debug, Clone, Default)]
pub struct Work {
    pub scenes: Vec<String>,
    pub lines: u32,
    pub frames: u64,
    /// True when rw has not yet hashed the voice model for this film.
    pub hash_needed: bool,
}
pub fn estimate_work(film: &Path) -> Work {
    let mut w = Work::default();
    if let Some(script) = read_json(&film.join("script.json")) {
        for scene in script.get("scenes").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = scene.get("id").and_then(Value::as_str) {
                w.scenes.push(id.to_owned());
            }
            let lines: Vec<&str> = scene.get("narration").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            w.lines += lines.len() as u32;
            w.frames += (scene_seconds(&lines) * 60.0) as u64;
        }
    }
    let state = read_json(&film.join("state.json"));
    w.hash_needed = !state
        .as_ref()
        .and_then(|s| s.get("fingerprints"))
        .and_then(Value::as_object)
        .is_some_and(|f| f.keys().any(|k| k.ends_with("model.safetensors")));
    w
}
pub(crate) fn scene_seconds(lines: &[&str]) -> f64 {
    let speech: f64 = lines.iter().map(|l| estimate_line(l)).sum();
    speech + GAP_S * lines.len().saturating_sub(1) as f64 + TAIL_S
}

/// Where the script stands against rw-core's review gate.
#[derive(Debug, Clone, Serialize)]
pub struct Gate {
    /// `none` (no script), `review` (stopped for review on this very script),
    /// `approved` (this script was approved), or `open` (written or edited, not approved).
    pub state: &'static str,
    /// The script review setting rw-core recorded for this film.
    pub policy: Option<String>,
    /// True once any version of this script was approved.
    pub approved_once: bool,
    /// The brief changed after the script was written: making the film writes a new script.
    pub brief_changed: bool,
    /// The script stage finished (done or awaiting review) for the current brief.
    pub script_done: bool,
    pub provider: Option<String>,
    pub tokens: Option<u64>,
}

pub fn gate(film: &Path) -> Gate {
    let script = read_json(&film.join("script.json"));
    let state = read_json(&film.join("state.json")).unwrap_or(Value::Null);
    let stage = state.pointer("/stages/script");
    let status = stage.and_then(|s| s.get("status")).and_then(Value::as_str).unwrap_or("");
    let outputs = stage.and_then(|s| s.get("outputs")).and_then(Value::as_str);
    let inputs = stage.and_then(|s| s.get("inputs")).and_then(Value::as_str);
    let approved = state.get("approved_script").and_then(Value::as_str);
    let brief = file_sha256(&film.join("brief.md"));
    let brief_changed = inputs.is_some() && brief.as_deref() != inputs;
    let script_done = matches!(status, "done" | "awaiting_review") && !brief_changed;
    let current = script.as_ref().map(digest);
    let st = match current.as_deref() {
        None => "none",
        Some(h) if !brief_changed && approved == Some(h) && state.get("approved_brief").and_then(Value::as_str).is_none_or(|approval| Some(approval) == brief.as_deref()) => "approved",
        Some(h) if status == "awaiting_review" && outputs == Some(h) => "review",
        Some(_) => "open",
    };
    Gate {
        state: st,
        policy: state.pointer("/settings/script_review/value").and_then(Value::as_str).map(str::to_owned),
        approved_once: approved.is_some() || history(&state).iter().any(script_approval),
        brief_changed,
        script_done,
        provider: stage.and_then(|s| s.pointer("/report/provider")).and_then(Value::as_str).map(str::to_owned),
        tokens: stage.and_then(|s| s.pointer("/report/tokens")).and_then(Value::as_u64),
    }
}

// Old script approvals predate the stage argument. Other production reviews
// have their own revisions and must never reset the script comparison baseline.
fn script_approval(entry: &Value) -> bool {
    entry["command"] == "approve_stage"
        && entry.pointer("/args/stage").is_none_or(|stage| stage == "script")
}

fn history(state: &Value) -> Vec<Value> {
    state.get("history").and_then(Value::as_array).cloned().unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewLine {
    /// rw-core's sentence id (`s02-n001`); none until the first make assigns ids.
    pub id: Option<String>,
    pub text: String,
    pub words: u32,
    pub seconds: f64,
    pub estimated: bool,
    /// The text at the baseline, when this line changed since.
    pub was: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ReviewScene {
    pub id: String,
    pub template: String,
    pub name: String,
    pub on_screen: Vec<String>,
    pub seconds: f64,
    pub estimated: bool,
    /// The scene's render exists.
    pub rendered: bool,
    pub lines: Vec<ReviewLine>,
    /// A pending v2 draft's layers in plain words, back to front (crate::draft); none for a v1 script.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// A pending v2 draft's scene timing in words: Narrated, Silent or Live sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ScriptReview {
    /// Digest of the script value used to build the displayed scene rows.
    pub reviewed_script_sha256: Option<String>,
    pub path: String,
    pub title: Option<String>,
    pub gate: Gate,
    pub words: u32,
    pub seconds: f64,
    pub estimated: bool,
    /// Lines changed since the baseline.
    pub changes: u32,
    /// `approval` (since the last approval) or `draft` (since the writer's draft).
    pub baseline: &'static str,
    pub scenes: Vec<ReviewScene>,
    /// A pending v2 first draft (crate::draft): shown instead of script.json,
    /// which does not exist until it is approved. Approval sends its revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<crate::draft::Draft>,
}

/// The script of one film inside the Library, for the review area.
pub fn review(root: &Path, film: &str) -> Result<ScriptReview> {
    let dir = library::inside(root, Path::new(film))?;
    review_dir(&dir)
}

pub fn review_dir(dir: &Path) -> Result<ScriptReview> {
    let script = read_json(&dir.join("script.json"));
    let state = read_json(&dir.join("state.json")).unwrap_or(Value::Null);
    // A pending v2 draft is what the script stage stopped on: the engine approves
    // it, not script.json, so it is the review. A v1 film never has one.
    if !state["pending_draft"].is_null() {
        let envelope = rw_core::draft::inspect_review(dir).map_err(|e| {
            StudioError::new("script", "The first draft could not be read", format!("{e:#}").chars().take(300).collect::<String>(), "Ask the Director for a fresh draft.")
        })?;
        if let Some(review) = envelope.and_then(|env| crate::draft::review(dir, &env, gate(dir))) {
            return Ok(review);
        }
    }
    let timeline = read_json(&dir.join("voice").join("timeline.json"));
    let gate = gate(dir);
    // Changes since the last approval (or since the writer's draft): the
    // first inverse recorded for each sentence after that point holds its text then.
    let hist = history(&state);
    let since = hist.iter().rposition(script_approval);
    let mut was = std::collections::BTreeMap::<String, String>::new();
    for e in hist.iter().skip(since.map_or(0, |i| i + 1)) {
        if e.get("command").and_then(Value::as_str) != Some("set_sentence_text") {
            continue;
        }
        let (Some(id), Some(old)) = (e.pointer("/inverse/args/sentence_id").and_then(Value::as_str), e.pointer("/inverse/args/text").and_then(Value::as_str)) else { continue };
        was.entry(id.to_owned()).or_insert_with(|| old.to_owned());
    }
    let mut scenes = Vec::new();
    for (i, scene) in script.as_ref().and_then(|s| s.get("scenes")).and_then(Value::as_array).into_iter().flatten().enumerate() {
        let id = scene.get("id").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("s{:02}", i + 1));
        let params = scene.get("params").and_then(Value::as_object);
        let param = |k: &str| params.and_then(|p| p.get(k)).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
        let name = param("title").or_else(|| param("heading")).or_else(|| param("text")).or_else(|| param("eyebrow")).unwrap_or(&id).to_owned();
        let texts: Vec<String> = scene.get("narration").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
        let ids: Vec<Option<String>> = (0..texts.len())
            .map(|k| scene.get("sentence_ids").and_then(Value::as_array).and_then(|a| a.get(k)).and_then(Value::as_str).map(str::to_owned))
            .collect();
        let tl = timeline.as_ref().and_then(|t| t.get("scenes")).and_then(Value::as_array).and_then(|l| l.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(&id)));
        let voiced = state.pointer(&format!("/scenes/{id}/sentences"));
        let mut lines = Vec::new();
        for (k, text) in texts.iter().enumerate() {
            let sid = ids[k].clone();
            let measured = sid.as_ref().and_then(|sid| {
                let same = voiced.and_then(|v| v.get(sid)).and_then(Value::as_str) == Some(digest(&Value::String(text.clone())).as_str());
                let span = tl?.get("sentences")?.as_array()?.get(k)?;
                let (a, b) = (span.get("start")?.as_f64()?, span.get("end")?.as_f64()?);
                same.then_some(b - a)
            });
            let changed = sid.as_ref().and_then(|s| was.get(s)).filter(|old| *old != text).cloned();
            lines.push(ReviewLine { id: sid, words: words(text), seconds: measured.unwrap_or_else(|| estimate_line(text)), estimated: measured.is_none(), text: text.clone(), was: changed });
        }
        let all_measured = !lines.is_empty() && lines.iter().all(|l| !l.estimated);
        let span = tl.and_then(|t| Some(t.get("end")?.as_f64()? - t.get("start")?.as_f64()?));
        let seconds = match (all_measured, span) {
            (true, Some(s)) => s,
            _ => scene_seconds(&texts.iter().map(String::as_str).collect::<Vec<_>>()),
        };
        let on_screen = params.map(|p| p.values().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned).collect()).unwrap_or_default();
        scenes.push(ReviewScene {
            rendered: scene_file(dir, &["render"], &id, "mp4").is_some_and(|p| p.is_file()),
            id,
            template: scene.get("template").and_then(Value::as_str).unwrap_or("").to_owned(),
            name,
            on_screen,
            estimated: !(all_measured && span.is_some()),
            seconds,
            lines,
            layers: Vec::new(),
            timing: None,
        });
    }
    Ok(ScriptReview {
        reviewed_script_sha256: script.as_ref().map(digest),
        path: library::display(dir),
        title: script.as_ref().and_then(|s| s.get("title")).and_then(Value::as_str).map(str::to_owned),
        words: scenes.iter().flat_map(|s| &s.lines).map(|l| l.words).sum(),
        seconds: scenes.iter().map(|s| s.seconds).sum(),
        estimated: scenes.iter().any(|s| s.estimated),
        changes: scenes.iter().flat_map(|s| &s.lines).filter(|l| l.was.is_some()).count() as u32,
        baseline: if since.is_some() { "approval" } else { "draft" },
        gate,
        scenes,
        draft: None,
    })
}

/// Refuse a script line that rw-core would refuse, with words for a card.
pub fn check_line(text: &str) -> Result<String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err(StudioError::new("script", "A line cannot be empty", "Every narration line is one whole sentence.", "Type the sentence, or ask the Director to remove the line."));
    }
    if t.chars().count() > 400 {
        return Err(StudioError::new("script", "That line is too long", "A narration line is one sentence, and this one has more than 400 characters.", "Split it into two lines, or shorten it."));
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn production_reviews_preserve_the_script_change_baseline() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = json!({"scenes":[{"id":"s01","narration":["Revised."],"sentence_ids":["l1"]}]});
        std::fs::write(dir.join("script.json"), script.to_string()).unwrap();
        let edit = json!({"command":"set_sentence_text","inverse":{"args":{"sentence_id":"l1","text":"Draft."}}});
        let cut = json!({"command":"approve_stage","args":{"stage":"cut"}});
        for (history, approved, baseline) in [
            (json!([edit, cut]), false, "draft"),
            (json!([{"command":"approve_stage"}, edit, cut]), true, "approval"),
            (json!([{"command":"approve_stage","args":{"stage":"script"}}, edit, cut]), true, "approval"),
        ] {
            std::fs::write(dir.join("state.json"), json!({"history":history}).to_string()).unwrap();
            let review = review_dir(dir).unwrap();
            assert_eq!(review.gate.approved_once, approved);
            assert_eq!(review.baseline, baseline);
            assert_eq!(review.changes, 1);
            assert_eq!(review.scenes[0].lines[0].was.as_deref(), Some("Draft."));
        }
    }

    #[test]
    fn digest_matches_rw_core() {
        // rw-core reads with sorted keys and hashes compact JSON; key order in the file must not matter.
        let a: Value = serde_json::from_str(r#"{"title":"T","scenes":[{"id":"s01","narration":["A."],"params":{"title":"X","eyebrow":"Y"}}]}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"scenes":[{"params":{"eyebrow":"Y","title":"X"},"narration":["A."],"id":"s01"}],"title":"T"}"#).unwrap();
        assert_eq!(digest(&a), digest(&b));
        let compact = r#"{"scenes":[{"id":"s01","narration":["A."],"params":{"eyebrow":"Y","title":"X"}}],"title":"T"}"#;
        assert_eq!(digest(&a), hex(&Sha256::digest(compact.as_bytes())));
        // rw-core's per-sentence digest is of the JSON string.
        assert_eq!(digest(&json!("Empty shelves.")), hex(&Sha256::digest(br#""Empty shelves.""#)));
    }

    #[test]
    fn estimates_follow_the_narrators_pace() {
        assert!((estimate_line("Empty shelves tell a story.") - 2.05).abs() < 0.01);
        assert!((estimate_line("The busiest shop runs out of apples first.") - 3.07).abs() < 0.01);
        assert_eq!(words("Ninety-two percent, again."), 3);
        assert!(check_line("   ").is_err());
        assert_eq!(check_line(" Two  words ").unwrap(), "Two words");
    }
}
