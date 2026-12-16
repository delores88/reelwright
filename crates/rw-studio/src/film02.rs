//! 0.2's film choices over the film engine: the film's shape (`rw film format`),
//! optional captions (stored in the film's `film.json`, passed to `rw film make
//! --captions`), and per-destination post drafts (`rw film post-text`).
//!
//! The format and the drafts are the engine's own commands; this module checks
//! what the interface sends, runs them hidden, and says failures in plain words.
//! The captions choice is the film's setting kept beside the format in
//! `film.json`, written under the film's lock like the engine's own writes.
use crate::{Result, StudioError, library, make, tools::Tools};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[path = "../../film-format.rs"]
mod canvas;
pub use canvas::{FORMATS, FilmFormat};

/* ------------------------------------------------------------ captions */

/// Whether a make adds captions, and how (`rw film make --captions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Captions {
    #[default]
    Off,
    /// Subtitle files beside the film: out\captions.srt and out\captions.vtt.
    Export,
    /// Drawn into the picture.
    BurnIn,
    Both,
}
impl Captions {
    pub const ALL: [Self; 4] = [Self::Off, Self::Export, Self::BurnIn, Self::Both];
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Export => "export",
            Self::BurnIn => "burn-in",
            Self::Both => "both",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == s)
    }
}

/// The film's shape and captions as the Look and Export docks show them.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FilmLook {
    pub aspect_ratio: String,
    pub width: u32,
    pub height: u32,
    /// `off`, `export`, `burn-in` or `both`.
    pub captions: String,
    /// The subtitle files the last captioned make wrote (out\captions.srt, out\captions.vtt).
    pub subtitles: Vec<Subtitle>,
    /// The film's values the user set by hand, by their names in film.json (`set_by_hand`, 0.9.0):
    /// the film's chat leaves them as they are. A film from before 0.9.0 has no list; there a
    /// shape or captions other than the default reads as set by hand.
    pub set_by_hand: Vec<String>,
    /// film.json has its own `set_by_hand` list. A chat write without one (or with something that
    /// isn't a list) changes nothing in it: the app puts the user's list and values back.
    pub hand_listed: bool,
    /// The film's chat sets the look and sound of each clip the user adds (`ai_sets_new_clips`; on
    /// unless it is `false`).
    pub ai_sets_new_clips: bool,
    /// The film's review (0.9.2, `approval`): `approved`, `changes` (needs changes), or empty when
    /// nobody has reviewed it yet.
    pub approval: String,
    /// What needs changing, with `changes` (`approval_note`); empty otherwise.
    pub approval_note: String,
    /// When that review was made, in milliseconds since 1970: the time of its line in
    /// `approval_log`; 0 when the log has no line for it. A preview made after it is one the
    /// review didn't see.
    pub approval_ms: u64,
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Subtitle {
    /// "srt" or "vtt".
    pub kind: String,
    pub path: String,
    pub bytes: u64,
}

const JSON_LIMIT: u64 = 1024 * 1024;

pub(crate) fn metadata(dir: &Path) -> Value {
    let path = dir.join("film.json");
    let Ok(meta) = fs::symlink_metadata(&path) else { return json!({}) };
    if !meta.is_file() || meta.len() > JSON_LIMIT {
        return json!({});
    }
    fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(strip_bom(&b)).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}
fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)
}

/// The film's format as rw-core reads it: `aspect_ratio`, else a Short's, else 16:9.
pub fn format_of(meta: &Value) -> FilmFormat {
    meta.get("aspect_ratio")
        .or_else(|| meta.pointer("/short/aspect_ratio"))
        .and_then(Value::as_str)
        .and_then(|r| FORMATS.into_iter().find(|f| f.aspect_ratio == r))
        .unwrap_or(FORMATS[0])
}

/// The captions this film is made with (off unless the user chose them).
pub fn stored_captions(dir: &Path) -> Captions {
    metadata(dir).get("captions").and_then(Value::as_str).and_then(Captions::parse).unwrap_or_default()
}

/// The film.json values the app shows and keeps for the user, by their names there (docs/SETTINGS.md, "The film").
pub const FILM_KEYS: [&str; 4] = ["aspect_ratio", "ai_sets_new_clips", "captions", "approval"];

/// A film's review (0.9.2): approved, or needs changes.
pub const APPROVALS: [&str; 2] = ["approved", "changes"];
/// What film.json keeps with a review, beside `approval` itself: its note, and every review the film had.
pub const REVIEW_KEYS: [&str; 2] = ["approval_note", "approval_log"];
/// The longest note kept with a review, in characters.
const NOTE_LIMIT: usize = 4000;
/// How many reviews `approval_log` keeps, newest last.
const LOG_LIMIT: usize = 200;

/// The film's review as film.json has it: (`approval`, `approval_note`); an unknown value reads as none.
pub fn approval_of(meta: &Value) -> (String, String) {
    let state = meta.get("approval").and_then(Value::as_str).filter(|s| APPROVALS.contains(s)).unwrap_or_default();
    let note = if state != "changes" { "" } else { meta.get("approval_note").and_then(Value::as_str).unwrap_or_default() };
    (state.to_owned(), note.to_owned())
}

/// When the film's review was made: `at_ms` of the last line of `approval_log`, when that line is
/// of the review film.json has now; 0 otherwise (no review, or a review written without its line).
pub fn approval_ms_of(meta: &Value) -> u64 {
    let (state, _) = approval_of(meta);
    let last = meta.get("approval_log").and_then(Value::as_array).and_then(|log| log.last());
    match last {
        Some(line) if !state.is_empty() && line.get("approval").and_then(Value::as_str) == Some(state.as_str()) => line.get("at_ms").and_then(Value::as_u64).unwrap_or(0),
        _ => 0,
    }
}

/// The values set by hand: film.json's `set_by_hand`, or (a film from before 0.9.0) the choices
/// that aren't the default.
fn hand_of(meta: &Value) -> Vec<String> {
    let mut list: Vec<String> = match meta.get("set_by_hand").and_then(Value::as_array) {
        Some(l) => l.iter().filter_map(Value::as_str).filter(|k| FILM_KEYS.contains(k)).map(str::to_owned).collect(),
        None => {
            let mut v = vec![];
            if format_of(meta).aspect_ratio != FORMATS[0].aspect_ratio {
                v.push("aspect_ratio".to_owned());
            }
            if meta.get("captions").and_then(Value::as_str).and_then(Captions::parse).unwrap_or_default() != Captions::Off {
                v.push("captions".to_owned());
            }
            v
        }
    };
    list.sort();
    list.dedup();
    list
}

pub fn look(dir: &Path) -> FilmLook {
    let meta = metadata(dir);
    let format = format_of(&meta);
    let subtitles = ["srt", "vtt"]
        .into_iter()
        .filter_map(|kind| {
            let path = dir.join("out").join(format!("captions.{kind}"));
            let m = fs::metadata(&path).ok().filter(|m| m.is_file())?;
            Some(Subtitle { kind: kind.to_owned(), path: library::display(&path), bytes: m.len() })
        })
        .collect();
    FilmLook {
        aspect_ratio: format.aspect_ratio.to_owned(),
        width: format.width,
        height: format.height,
        captions: meta.get("captions").and_then(Value::as_str).and_then(Captions::parse).unwrap_or_default().id().to_owned(),
        subtitles,
        set_by_hand: hand_of(&meta),
        hand_listed: meta.get("set_by_hand").is_some_and(Value::is_array),
        ai_sets_new_clips: meta.get("ai_sets_new_clips").and_then(Value::as_bool).unwrap_or(true),
        approval: approval_of(&meta).0,
        approval_note: approval_of(&meta).1,
        approval_ms: approval_ms_of(&meta),
    }
}

/// A choice the interface does not offer (a mistyped id): refused before anything runs.
fn not_offered(detail: impl Into<String>) -> StudioError {
    StudioError::new("refused", "That choice is not offered", detail, "Choose one of the options shown, then try again.")
}

fn busy() -> StudioError {
    StudioError::new("busy", "The film is being made right now", "Its settings change when the engine has finished with this film's folder.", "Wait for the job to finish, or stop it in the Jobs dock, then try again.")
}

/// Keep the captions choice in film.json, under the film's lock (the engine takes the same lock).
pub fn set_captions(dir: &Path, choice: &str) -> Result<FilmLook> {
    save_captions(dir, choice)?;
    Ok(look(dir))
}

/// Compare the saved choice under the same lock used to update it. The Look
/// dock's display fallback ("off" for unreadable settings) is not a saved choice.
pub(crate) fn save_captions(dir: &Path, choice: &str) -> Result<bool> {
    let captions = Captions::parse(choice).ok_or_else(|| not_offered(format!("\"{choice}\" is not a captions choice.")))?;
    update_meta(dir, |object| {
        if object.get("captions").and_then(Value::as_str) == Some(captions.id()) {
            return Ok(false);
        }
        object.insert("captions".into(), json!(captions.id()));
        Ok(true)
    })
}

/// Change the film's own values in film.json (0.9.0): `changes` by their names there (`captions`,
/// `ai_sets_new_clips`; the shape changes with `set_format`), and the values set by hand, `add`ed
/// to the list or `drop`ped from it. Written under the film's lock, the rest of film.json as it was.
pub fn set_film(dir: &Path, changes: &Map<String, Value>, add: &[String], drop: &[String]) -> Result<FilmLook> {
    let mut checked = vec![];
    for (key, value) in changes {
        let v = match key.as_str() {
            "captions" => value.as_str().and_then(Captions::parse).map(|c| json!(c.id())).ok_or_else(|| not_offered(format!("{value} is not a captions choice.")))?,
            "ai_sets_new_clips" => value.as_bool().map(Value::Bool).ok_or_else(|| not_offered("ai_sets_new_clips is true or false."))?,
            "aspect_ratio" => return Err(not_offered("The film's shape changes with its own command, so the engine sizes the film to it.")),
            // The review (0.9.2): put back as it was after a chat's turn; "" is none.
            "approval" => value.as_str().filter(|s| s.is_empty() || APPROVALS.contains(s)).map(|s| json!(s)).ok_or_else(|| not_offered("approval is \"approved\", \"changes\" or \"\"."))?,
            "approval_note" => value.as_str().map(|s| json!(note_text(s))).ok_or_else(|| not_offered("approval_note is text."))?,
            _ => return Err(not_offered(format!("\"{key}\" isn't one of the film's settings."))),
        };
        checked.push((key.clone(), v));
    }
    if let Some(k) = add.iter().chain(drop).find(|k| !FILM_KEYS.contains(&k.as_str())) {
        return Err(not_offered(format!("\"{k}\" isn't one of the film's settings.")));
    }
    update_meta(dir, |object| {
        let before = Value::Object(object.clone());
        for (k, v) in &checked {
            if v.as_str() == Some("") {
                object.remove(k);
            } else {
                object.insert(k.clone(), v.clone());
            }
        }
        let mut list = hand_of(&before);
        list.extend(add.iter().cloned());
        list.retain(|k| !drop.contains(k));
        list.sort();
        list.dedup();
        object.insert("set_by_hand".into(), json!(list));
        Ok(Value::Object(object.clone()) != before)
    })?;
    Ok(look(dir))
}

fn note_text(s: &str) -> String {
    s.trim().chars().take(NOTE_LIMIT).collect()
}

/// The user reviewed the film (0.9.2, the Review screen): `approved`, or `changes` with a note
/// of what to change. Kept in film.json as `approval` and `approval_note`, listed as set by hand
/// (the film's chat leaves it as it is), and added to `approval_log` with the time, so the film
/// keeps every review it had. Written under the film's lock, the rest of film.json as it was.
///
/// A review is not an edit of the film: film.json and the film's folder keep the times they had, so
/// the Library's "last edited" (the newest time in the folder) stays where it was and reviewing a
/// row of films doesn't reorder them. The review's own time is in `approval_log`.
pub fn set_approval(dir: &Path, approval: &str, note: &str) -> Result<FilmLook> {
    if !APPROVALS.contains(&approval) {
        return Err(not_offered(format!("\"{approval}\" isn't a review: approved or changes.")));
    }
    let note = if approval == "changes" { note_text(note) } else { String::new() };
    if approval == "changes" && note.is_empty() {
        return Err(StudioError::new("refused", "Say what needs changing", "A film marked Needs changes takes a note of what to change.", "Write the note, then mark it again."));
    }
    let at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    update_meta_at(dir, true, |object| {
        let before = Value::Object(object.clone());
        object.insert("approval".into(), json!(approval));
        if note.is_empty() {
            object.remove("approval_note");
        } else {
            object.insert("approval_note".into(), json!(note));
        }
        let mut log: Vec<Value> = object.get("approval_log").and_then(Value::as_array).cloned().unwrap_or_default();
        log.push(json!({ "approval": approval, "note": note, "at_ms": at_ms, "by": "you" }));
        let skip = log.len().saturating_sub(LOG_LIMIT);
        object.insert("approval_log".into(), Value::Array(log.into_iter().skip(skip).collect()));
        let mut list = hand_of(&before);
        list.push("approval".into());
        list.sort();
        list.dedup();
        object.insert("set_by_hand".into(), json!(list));
        Ok(true)
    })?;
    Ok(look(dir))
}

/// Read film.json, let `change` change it, and write it back if it says it changed: under the
/// film's lock (the engine takes the same lock), a missing or empty file as `{}`.
fn update_meta(dir: &Path, change: impl FnOnce(&mut Map<String, Value>) -> Result<bool>) -> Result<bool> {
    update_meta_at(dir, false, change)
}

/// Give a file or a folder a modified time.
fn set_modified(path: &Path, time: std::time::SystemTime) -> std::io::Result<()> {
    let mut open = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS: Windows opens a folder only with it.
        open.write(true).custom_flags(0x0200_0000);
    }
    #[cfg(not(windows))]
    {
        if path.is_dir() { open.read(true) } else { open.write(true) };
    }
    open.open(path)?.set_modified(time)
}

/// [`update_meta`]; with `keep_times`, film.json and the film's folder keep the modified times they
/// had (a write that isn't an edit of the film: its review).
fn update_meta_at(dir: &Path, keep_times: bool, change: impl FnOnce(&mut Map<String, Value>) -> Result<bool>) -> Result<bool> {
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    let lock_path = dir.join(".rw-film.lock");
    // Before the lock: making it the first time is a change in the folder too.
    let folder_was = modified(dir).filter(|_| keep_times);
    let lock_was_there = lock_path.exists();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| StudioError::io("Opening the film's lock", &e))?;
    lock.try_lock().map_err(|_| busy())?;
    let path = dir.join("film.json");
    let file_was = modified(&path).filter(|_| keep_times);
    // A film.json made just now must not be the film's newest file either: the Library's "last edited" counts
    // the times of the film's files, not its folder's (studio-library scan.rs). It takes the newest time of the
    // film's other files beside it, else the time the folder was made.
    let made_at = || {
        let newest = fs::read_dir(dir).ok().and_then(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_str().is_some_and(|n| !n.starts_with('.') && n != "film.json"))
                .filter_map(|e| e.metadata().ok().filter(fs::Metadata::is_file).and_then(|m| m.modified().ok()))
                .max()
        });
        newest.or_else(|| fs::metadata(dir).and_then(|m| m.created()).ok())
    };
    let new_file_at = if keep_times && file_was.is_none() { made_at() } else { None };
    let mut meta = match fs::read(&path) {
        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => json!({}),
        Ok(bytes) => serde_json::from_slice::<Value>(strip_bom(&bytes)).map_err(|_| unreadable())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(StudioError::io("Reading the film's settings", &e)),
    };
    if meta.is_null() {
        meta = json!({});
    }
    let Some(object) = meta.as_object_mut() else { return Err(unreadable()) };
    if !change(object)? {
        return Ok(false);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| StudioError::io("Saving the film's settings", &e))?;
    let body = serde_json::to_vec_pretty(&meta).unwrap_or_default();
    tmp.write_all(&body).and_then(|_| tmp.write_all(b"\n")).and_then(|_| tmp.as_file().sync_all()).map_err(|e| StudioError::io("Saving the film's settings", &e))?;
    tmp.persist(&path).map_err(|e| StudioError::io("Saving the film's settings", &e.error))?;
    // The times as they were (film.json made just now: see new_file_at): best effort, the write stands either way.
    if let Some(time) = file_was.or(new_file_at).or(folder_was) {
        let _ = set_modified(&path, time);
    }
    if let Some(time) = folder_was {
        if !lock_was_there {
            let _ = set_modified(&lock_path, time);
        }
        let _ = set_modified(dir, time);
    }
    Ok(true)
}
fn unreadable() -> StudioError {
    StudioError::new("refused", "The film's settings file cannot be read", "film.json in the film's folder is not a settings object.", "Fix or remove film.json, then try again.")
}

/* ------------------------------------------------------------ format */

/// Choose the film's shape for its next render (`rw film format DIR --aspect-ratio R`).
pub fn set_format(rw: &Path, dir: &Path, ratio: &str) -> Result<FilmLook> {
    if !FORMATS.iter().any(|f| f.aspect_ratio == ratio) {
        return Err(not_offered(format!("\"{ratio}\" is not one of the film shapes (16:9, 9:16, 1:1 or 4:5).")));
    }
    let mut cmd = Command::new(rw);
    cmd.arg("film").arg("format").arg(dir).arg("--aspect-ratio").arg(ratio);
    let row = engine(&mut cmd)?;
    if row["ok"] == true && row["aspect_ratio"] == ratio {
        return Ok(look(dir));
    }
    let m = row["message"].as_str().unwrap_or("rw film format gave no answer");
    if m.to_ascii_lowercase().contains("in use") || m.to_ascii_lowercase().contains("another film operation") {
        return Err(busy());
    }
    Err(make::engine_error("format", m))
}

/* ------------------------------------------------------------ post text */

pub const DESTINATIONS: [&str; 7] = ["youtube", "linkedin", "tiktok", "instagram", "x", "facebook", "vimeo"];
pub const FIELDS: [&str; 6] = ["title", "description", "hashtags", "tags", "chapters", "captions"];

/// The selection `rw film post-text --destinations` takes: each chosen destination and its chosen fields.
pub fn destinations_json(selection: &BTreeMap<String, Vec<String>>) -> Result<String> {
    if selection.is_empty() {
        return Err(not_offered("Choose at least one destination for the post text."));
    }
    let mut out = BTreeMap::new();
    for (platform, fields) in selection {
        if !DESTINATIONS.contains(&platform.as_str()) {
            return Err(not_offered(format!("\"{platform}\" is not a destination Reelwright writes for.")));
        }
        let mut chosen: Vec<&str> = Vec::new();
        for f in fields {
            let f = FIELDS.iter().find(|x| **x == f.as_str()).ok_or_else(|| not_offered(format!("\"{f}\" is not a part of a post.")))?;
            if !chosen.contains(f) {
                chosen.push(f);
            }
        }
        if chosen.is_empty() {
            return Err(not_offered("Turn on at least one part of the post for each destination."));
        }
        out.insert(platform.as_str(), chosen);
    }
    Ok(serde_json::to_string(&out).unwrap_or_default())
}

/// Draft the chosen parts for each destination (`rw film post-text`). Text comes
/// from the film's own finished writer session; captions only need the subtitle
/// files. Nothing is posted: the drafts go to the review cards and exports.
pub fn post_text(tools: &Tools, dir: &Path, selection: &BTreeMap<String, Vec<String>>) -> Result<Value> {
    let destinations = destinations_json(selection)?;
    let mut cmd = Command::new(&tools.rw);
    cmd.arg("film").arg("post-text").arg(dir).arg("--destinations").arg(&destinations);
    make::provider_env(tools, &mut cmd);
    let row = engine(&mut cmd)?;
    if row["ok"] == true && row["destinations"].is_object() {
        return Ok(row);
    }
    Err(post_error(row["message"].as_str().unwrap_or("rw film post-text gave no answer")))
}

fn engine(cmd: &mut Command) -> Result<Value> {
    make::hide(cmd);
    let out = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output().map_err(|e| {
        StudioError::new("engine", "The film engine could not start", format!("Starting rw.exe failed: {e}."), "Reinstall Reelwright, or check engine.json.")
    })?;
    Ok(String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()).unwrap_or(Value::Null))
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}...", s.chars().take(n).collect::<String>()) }
}

/// A captions failure from the engine, in plain words: None when it is not about captions.
pub fn caption_error(message: &str) -> Option<StudioError> {
    let m = message.to_ascii_lowercase();
    if m.contains("does not support burned-in captions") {
        return Some(StudioError::new("captions", "This renderer cannot burn captions in", "The installed motion renderer is older than the film engine.", "Choose Subtitle files for Captions in the Look dock, or reinstall Reelwright so its parts match."));
    }
    if m.contains("align captions again") || m.contains("caption export is stale") || m.contains("caption voice revision is stale") || m.contains("caption export bytes changed") {
        return Some(StudioError::new("captions", "The captions are out of date", "The narration changed after the captions were lined up with it.", "Make the film again with captions on; it lines them up with the new narration."));
    }
    if m.contains("captions have not been exported") || m.contains("export subtitles before attaching them") {
        return Some(StudioError::new("captions", "There are no subtitle files yet", "This film has not been made with subtitle files.", "Choose Subtitle files or Both for Captions in the Look dock, then make the film again."));
    }
    if m.contains("before aligning captions") {
        return Some(StudioError::new("captions", "Captions need the narration first", "The narration is not finished, so there is nothing to line the captions up with.", "Make the film; captions follow the narration."));
    }
    if m.contains("speech aligner") || m.contains("caption alignment") || m.contains("captions require") || m.contains("caption line has no spoken words") {
        return Some(StudioError::new("captions", "The captions could not be lined up with the narration", format!("Reelwright lines captions up with the English speech recognizer built into Windows, and it could not match this narration ({}).", clip(message, 200)), "Make the film again, or set Captions to Off to make it without them."));
    }
    None
}

/// A post-text failure, in plain words.
pub fn post_error(message: &str) -> StudioError {
    if let Some(e) = caption_error(message) {
        return e;
    }
    let m = message.to_ascii_lowercase();
    if m.contains("another film operation") || m.contains("in use") {
        return busy();
    }
    if m.contains("has no writer session") || m.contains("no completed native writer session") {
        return StudioError::new("post", "There is no writer to ask for this film", "Post text comes from the session that wrote this film's script, and this film has none Reelwright can go back to.", "Write the post text yourself in the boxes, or turn on only Captions.");
    }
    if m.contains("writer has not finished") {
        return StudioError::new("post", "The script is not finished yet", "Post text is written from the finished script.", "Make the film first, then write the post text.");
    }
    if m.contains("missing rendered timeline") || m.contains("missing film duration") || m.contains("invalid scene start") {
        return StudioError::new("post", "Chapters need the finished film", "Chapter times come from the made film, and it is not made yet.", "Make the film first, or turn Chapters off.");
    }
    if m.contains("unknown destination") || m.contains("select at least one") {
        return not_offered(clip(message, 200));
    }
    let e = make::engine_error("post", message);
    if e.title == "The film could not be made" {
        return StudioError::new("post", "The post text could not be written", clip(message, 400), "Try again, or write the post text yourself.");
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_choice_is_kept_in_film_json_beside_the_format() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        assert_eq!(look(film), FilmLook { aspect_ratio: "16:9".into(), width: 1920, height: 1080, captions: "off".into(), subtitles: vec![], set_by_hand: vec![], hand_listed: false, ai_sets_new_clips: true, approval: String::new(), approval_note: String::new(), approval_ms: 0 });
        fs::write(film.join("film.json"), r#"{"short":{"aspect_ratio":"9:16"},"archived":false}"#).unwrap();
        let l = set_captions(film, "both").unwrap();
        assert_eq!((l.width, l.height, l.captions.as_str()), (1080, 1920, "both"));
        let kept: Value = serde_json::from_slice(&fs::read(film.join("film.json")).unwrap()).unwrap();
        assert_eq!(kept, json!({"short":{"aspect_ratio":"9:16"},"archived":false,"captions":"both"}));
        assert_eq!(stored_captions(film), Captions::Both);
        assert!(set_captions(film, "always").is_err());
        fs::create_dir(film.join("out")).unwrap();
        fs::write(film.join("out/captions.srt"), "1\n00:00:00,000 --> 00:00:01,000\nHi\n").unwrap();
        let l = set_captions(film, "export").unwrap();
        assert_eq!(l.subtitles.len(), 1);
        assert_eq!(l.subtitles[0].kind, "srt");
        fs::write(film.join("film.json"), r#"{"aspect_ratio":"4:5","captions":"burn-in"}"#).unwrap();
        let l = look(film);
        assert_eq!((l.aspect_ratio.as_str(), l.width, l.height, l.captions.as_str()), ("4:5", 1080, 1350, "burn-in"));
        fs::write(film.join("film.json"), "[1]").unwrap();
        assert!(set_captions(film, "off").is_err(), "a film.json that is not an object is left alone");
    }

    /// 0.9.0: the film's own values the user set by hand are listed in film.json for the chat, a
    /// release takes one off the list and leaves the value, and a film from before the list reads
    /// a choice other than the default as the user's.
    #[test]
    fn the_films_values_set_by_hand_are_listed_and_a_release_keeps_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        fs::write(film.join("film.json"), r#"{"aspect_ratio":"9:16","captions":"burn-in","title":"Kept"}"#).unwrap();
        let l = look(film);
        assert_eq!(l.set_by_hand, ["aspect_ratio", "captions"], "a film from before 0.9.0: its choices are the user's");
        assert!(!l.hand_listed);
        assert!(l.ai_sets_new_clips, "on unless film.json says false");
        let changes = |v: Value| v.as_object().unwrap().clone();
        let l = set_film(film, &changes(json!({})), &[], &["captions".to_owned()]).unwrap();
        assert_eq!((l.captions.as_str(), l.set_by_hand.clone()), ("burn-in", vec!["aspect_ratio".to_owned()]), "the release changed the value");
        let l = set_film(film, &changes(json!({"captions": "export", "ai_sets_new_clips": false})), &["captions".to_owned(), "ai_sets_new_clips".to_owned()], &[]).unwrap();
        assert_eq!((l.captions.as_str(), l.ai_sets_new_clips), ("export", false));
        assert_eq!(l.set_by_hand, ["ai_sets_new_clips", "aspect_ratio", "captions"]);
        assert!(l.hand_listed);
        let kept: Value = serde_json::from_slice(&fs::read(film.join("film.json")).unwrap()).unwrap();
        assert_eq!(kept, json!({"aspect_ratio":"9:16","captions":"export","title":"Kept","ai_sets_new_clips":false,"set_by_hand":["ai_sets_new_clips","aspect_ratio","captions"]}));
        // The list is the truth once written: an empty one is nothing set by hand, whatever the values.
        let l = set_film(film, &changes(json!({})), &[], &["aspect_ratio".to_owned(), "captions".to_owned(), "ai_sets_new_clips".to_owned()]).unwrap();
        assert!(l.set_by_hand.is_empty() && l.aspect_ratio == "9:16" && l.captions == "export");
        let before = fs::read(film.join("film.json")).unwrap();
        for (bad, add) in [(json!({"captions": "always"}), vec![]), (json!({"ai_sets_new_clips": "yes"}), vec![]), (json!({"aspect_ratio": "1:1"}), vec![]), (json!({"theme": "dark"}), vec![]), (json!({}), vec!["theme".to_owned()])] {
            assert_eq!(set_film(film, &changes(bad.clone()), &add, &[]).unwrap_err().kind, "refused", "{bad} {add:?}");
        }
        assert_eq!(fs::read(film.join("film.json")).unwrap(), before, "a refused change wrote the file");
    }

    /// 0.9.2: a review is the film's own value in film.json: the Review screen's Approve or Needs
    /// changes (with its note) is listed as set by hand, every review is kept in `approval_log`, and
    /// the chat's write of `approval` (put back by the app after its turn) goes through set_film.
    #[test]
    fn a_review_is_kept_in_film_json_with_its_note_and_its_history() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        fs::write(film.join("film.json"), r#"{"aspect_ratio":"4:5","title":"Kept"}"#).unwrap();
        assert_eq!(look(film).approval, "", "nobody reviewed it yet");
        assert_eq!(set_approval(film, "changes", "   ").unwrap_err().kind, "refused", "Needs changes takes a note");
        let l = set_approval(film, "changes", "  Trim the first two seconds  ").unwrap();
        assert_eq!((l.approval.as_str(), l.approval_note.as_str()), ("changes", "Trim the first two seconds"));
        assert!(l.set_by_hand.contains(&"approval".to_owned()), "the user's review is listed as set by hand");
        assert!(l.set_by_hand.contains(&"aspect_ratio".to_owned()), "the film's own list from before 0.9.0 is kept");
        let l = set_approval(film, "approved", "ignored").unwrap();
        assert_eq!((l.approval.as_str(), l.approval_note.as_str()), ("approved", ""));
        let kept: Value = serde_json::from_slice(&fs::read(film.join("film.json")).unwrap()).unwrap();
        assert_eq!(kept["title"], "Kept");
        assert!(kept.get("approval_note").is_none());
        let log = kept["approval_log"].as_array().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!((log[0]["approval"].as_str(), log[0]["note"].as_str(), log[0]["by"].as_str()), (Some("changes"), Some("Trim the first two seconds"), Some("you")));
        assert_eq!(log[1]["approval"], "approved");
        assert!(log[1]["at_ms"].as_u64().unwrap() >= log[0]["at_ms"].as_u64().unwrap());
        // When the review was made is the time of its own line in the log.
        assert_eq!(l.approval_ms, log[1]["at_ms"].as_u64().unwrap());
        assert!(l.approval_ms > 0);
        assert_eq!(set_approval(film, "maybe", "").unwrap_err().kind, "refused");
        // The chat writes another value; the app puts the user's back (and the note with it) with set_film.
        fs::write(film.join("film.json"), serde_json::to_vec(&json!({"approval":"bogus","approval_note":"x"})).unwrap()).unwrap();
        assert_eq!(look(film).approval, "", "an unknown review reads as none");
        assert_eq!(look(film).approval_ms, 0, "no review has no time");
        // A review written without its line in the log (the chat's, or the app's put-back) has no time of its own.
        fs::write(film.join("film.json"), serde_json::to_vec(&json!({"approval":"approved","approval_log":[{"approval":"changes","note":"x","at_ms":5,"by":"you"}]})).unwrap()).unwrap();
        assert_eq!(look(film).approval_ms, 0, "the log's last line is of another review");
        fs::write(film.join("film.json"), serde_json::to_vec(&json!({"approval":"approved","approval_log":[{"approval":"approved","note":"","at_ms":7,"by":"chat"}]})).unwrap()).unwrap();
        assert_eq!(look(film).approval_ms, 7);
        fs::write(film.join("film.json"), serde_json::to_vec(&json!({"approval":"bogus","approval_note":"x"})).unwrap()).unwrap();
        let changes = |v: Value| v.as_object().unwrap().clone();
        let l = set_film(film, &changes(json!({"approval": "changes", "approval_note": "Louder music"})), &["approval".to_owned()], &[]).unwrap();
        assert_eq!((l.approval.as_str(), l.approval_note.as_str()), ("changes", "Louder music"));
        let l = set_film(film, &changes(json!({"approval": "", "approval_note": ""})), &[], &["approval".to_owned()]).unwrap();
        assert_eq!((l.approval.as_str(), l.set_by_hand.contains(&"approval".to_owned())), ("", false));
        let kept: Value = serde_json::from_slice(&fs::read(film.join("film.json")).unwrap()).unwrap();
        assert!(kept.get("approval").is_none() && kept.get("approval_note").is_none(), "none is no key: {kept}");
        assert_eq!(set_film(film, &changes(json!({"approval": "great"})), &[], &[]).unwrap_err().kind, "refused");
    }

    /// 0.9.2 review: a review is not an edit of the film. The Library's "last edited" is the newest
    /// modified time in the film's folder, so a review that moved film.json's time (or the folder's)
    /// reordered the Library as films were reviewed. An edit of the film (its captions) still moves it.
    #[test]
    fn a_review_keeps_the_modified_times_of_the_film() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Film");
        fs::create_dir(&film).unwrap();
        fs::write(film.join("film.json"), r#"{"title":"Kept"}"#).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        set_modified(&film.join("film.json"), old).unwrap();
        set_modified(&film, old).unwrap();
        let times = || (fs::metadata(film.join("film.json")).unwrap().modified().unwrap(), fs::metadata(&film).unwrap().modified().unwrap());
        let before = times();
        assert!(before.0 < std::time::SystemTime::now() - std::time::Duration::from_secs(3000), "the test's own times took");
        let l = set_approval(&film, "changes", "Trim the start").unwrap();
        assert_eq!(l.approval, "changes");
        assert_eq!(times(), before, "Needs changes moved the film's times");
        set_approval(&film, "approved", "").unwrap();
        assert_eq!(times(), before, "Approve moved the film's times");
        // Nothing in the folder is newer (the lock made by the first review too).
        for entry in fs::read_dir(&film).unwrap().flatten() {
            assert!(entry.metadata().unwrap().modified().unwrap() <= before.1, "{} is newer than the film was", entry.path().display());
        }
        // A film with no film.json yet: the review makes it, and it is not the film's newest file. It takes the
        // newest time of the film's other files, else the time the folder was made (the Library's "last edited"
        // counts the film's files, not its folder's own time).
        let bare = dir.path().join("Bare");
        fs::create_dir(&bare).unwrap();
        set_modified(&bare, old).unwrap();
        let was = fs::metadata(&bare).unwrap().modified().unwrap();
        let made = fs::metadata(&bare).unwrap().created().unwrap_or(was);
        set_approval(&bare, "approved", "").unwrap();
        assert_eq!(look(&bare).approval, "approved");
        assert_eq!(fs::metadata(&bare).unwrap().modified().unwrap(), was);
        assert_eq!(fs::metadata(bare.join("film.json")).unwrap().modified().unwrap(), made, "film.json made by a review is not the time the folder was made");
        let shot = dir.path().join("Shot");
        fs::create_dir(&shot).unwrap();
        fs::write(shot.join("take.mp4"), b"footage").unwrap();
        set_modified(&shot.join("take.mp4"), old).unwrap();
        set_modified(&shot, old).unwrap();
        let take_at = fs::metadata(shot.join("take.mp4")).unwrap().modified().unwrap();
        let shot_was = fs::metadata(&shot).unwrap().modified().unwrap();
        set_approval(&shot, "approved", "").unwrap();
        assert_eq!(fs::metadata(shot.join("film.json")).unwrap().modified().unwrap(), take_at, "film.json made by a review is newer than the film's footage");
        assert_eq!(fs::metadata(&shot).unwrap().modified().unwrap(), shot_was);
        // An edit of the film is an edit: its time moves.
        set_captions(&film, "both").unwrap();
        assert!(times().0 > before.0 + std::time::Duration::from_secs(3000), "an edit of the film kept the old time");
    }

    #[test]
    fn a_busy_film_keeps_its_captions_choice() {
        let dir = tempfile::tempdir().unwrap();
        let held = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.path().join(".rw-film.lock")).unwrap();
        held.try_lock().unwrap();
        let e = set_captions(dir.path(), "export").unwrap_err();
        assert_eq!(e.kind, "busy");
        assert!(!dir.path().join("film.json").exists());
    }

    #[test]
    fn post_text_selection_is_checked_before_the_engine_runs() {
        let mut s = BTreeMap::new();
        assert!(destinations_json(&s).is_err());
        s.insert("youtube".to_owned(), vec!["title".to_owned(), "tags".into(), "captions".into(), "title".into()]);
        s.insert("x".to_owned(), vec!["description".to_owned(), "hashtags".into()]);
        assert_eq!(destinations_json(&s).unwrap(), r#"{"x":["description","hashtags"],"youtube":["title","tags","captions"]}"#);
        s.insert("myspace".to_owned(), vec!["title".to_owned()]);
        assert!(destinations_json(&s).is_err());
        s.remove("myspace");
        s.insert("vimeo".to_owned(), vec![]);
        assert!(destinations_json(&s).is_err());
        s.insert("vimeo".to_owned(), vec!["seo".to_owned()]);
        assert!(destinations_json(&s).is_err());
    }

    #[test]
    fn caption_and_post_failures_are_said_plainly() {
        let stale = post_error("narration changed; align captions again");
        assert_eq!(stale.title, "The captions are out of date");
        assert!(make::engine_error("film_error", "the selected motion engine does not support burned-in captions; install the matching renderer").title.contains("cannot burn captions in"));
        assert!(make::engine_error("film_error", "caption alignment failed: no recognizer").title.contains("could not be lined up"));
        assert_eq!(post_error("captions have not been exported for this film").title, "There are no subtitle files yet");
        assert_eq!(post_error("this film has no writer session").title, "There is no writer to ask for this film");
        assert_eq!(post_error("missing rendered timeline").title, "Chapters need the finished film");
        assert_eq!(post_error("something odd").title, "The post text could not be written");
        for e in [stale, post_error("the film writer has not finished")] {
            assert!(!format!("{} {} {}", e.title, e.detail, e.fix).contains("rw-"), "no engine ids");
        }
    }
}
