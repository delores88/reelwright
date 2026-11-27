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
use serde_json::{Value, json};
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
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Subtitle {
    /// "srt" or "vtt".
    pub kind: String,
    pub path: String,
    pub bytes: u64,
}

const JSON_LIMIT: u64 = 1024 * 1024;

fn metadata(dir: &Path) -> Value {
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
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(".rw-film.lock"))
        .map_err(|e| StudioError::io("Opening the film's lock", &e))?;
    lock.try_lock().map_err(|_| busy())?;
    let path = dir.join("film.json");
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
    if object.get("captions").and_then(Value::as_str) == Some(captions.id()) {
        return Ok(false);
    }
    object.insert("captions".into(), json!(captions.id()));
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| StudioError::io("Saving the film's settings", &e))?;
    let body = serde_json::to_vec_pretty(&meta).unwrap_or_default();
    tmp.write_all(&body).and_then(|_| tmp.write_all(b"\n")).and_then(|_| tmp.as_file().sync_all()).map_err(|e| StudioError::io("Saving the film's settings", &e))?;
    tmp.persist(&path).map_err(|e| StudioError::io("Saving the film's settings", &e.error))?;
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
        assert_eq!(look(film), FilmLook { aspect_ratio: "16:9".into(), width: 1920, height: 1080, captions: "off".into(), subtitles: vec![] });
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
