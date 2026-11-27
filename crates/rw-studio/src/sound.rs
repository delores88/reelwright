//! Music and the film's mix, over the film engine's own commands:
//! `rw music search|get|import|list` (Openverse search, a verified get, an
//! import of your own or licensed audio with its credit) and `rw film mix` /
//! `rw film mix-preview` (the mix settings in the film, and the audio-only
//! preview whose revision the music review gate accepts). 0.2.1 adds
//! `rw music remove` (a track out of the film), `rw music pixabay` (the
//! user's own Claude or Codex session fetching a Pixabay track in a window
//! they can see) and the import of a Recorder clip as a track.
//!
//! Every value the interface sends is checked here before it reaches `rw`,
//! and passed as `--flag=value` (or after `--`) so no value can read as a flag.
use crate::{Result, StudioError, library, make, media, tools::Tools};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::Path,
    process::{Command, Stdio},
};

/// One short `rw` call: its last JSON line, or the engine's message as a card.
fn rw_json(rw: &Path, args: Vec<OsString>, what: &str) -> Result<Value> {
    let mut call = Command::new(rw);
    call.args(args);
    run_json(call, what)
}

/// Run a prepared `rw` command: its last JSON line, or the engine's message as a card.
fn run_json(mut call: Command, what: &str) -> Result<Value> {
    make::hide(&mut call);
    let rw = std::path::PathBuf::from(call.get_program());
    let out = call.stdout(Stdio::piped()).stderr(Stdio::null()).output().map_err(|e| {
        StudioError::new("engine", "The film engine could not start", format!("Starting {} failed: {e}.", library::display(&rw)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let last = String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).unwrap_or(Value::Null);
    if out.status.success() && last["ok"] == true {
        return Ok(last);
    }
    Err(sound_error(what, last["message"].as_str().unwrap_or("the film engine gave no answer")))
}

fn arg(s: impl Into<OsString>) -> OsString {
    s.into()
}
fn flag(name: &str, value: &str) -> OsString {
    OsString::from(format!("--{name}={value}"))
}

/// An engine refusal about music or the mix, in plain words.
fn sound_error(what: &str, message: &str) -> StudioError {
    let m = message.to_ascii_lowercase();
    if m.contains("another film operation is using this project") {
        return make::engine_error("busy", message);
    }
    if m.contains("openverse") && (m.contains("error sending request") || m.contains("timed out") || m.contains("dns") || m.contains("connect")) {
        return StudioError::new("network", "Openverse could not be reached", "The music search needs the internet.", "Check the connection and search again.");
    }
    if m.contains("additional conditions or a custom credit") {
        return StudioError::new("music", "This track asks for its own credit", "Its page on Wikimedia Commons sets extra conditions or a custom credit, so it cannot be added automatically.", "Open its page, download it yourself, and add it with Import with the credit the page asks for.");
    }
    if m.contains("source and search license differ") {
        return StudioError::new("music", "The track's license changed at its source", "Wikimedia Commons now shows a different license from the search.", "Open its page and check the license; add it with Import if you may use it.");
    }
    if m.contains("256 mib") || m.contains("unsupported audio") {
        return StudioError::new("music", "That audio can't be used", "It is not an audio file the film engine takes, or it is larger than 256 MB.", "Choose an MP3, WAV, OGG, FLAC or M4A file.");
    }
    if m.contains("cancel") && (m.contains("pixabay") || m.contains("session") || m.contains("user")) {
        return StudioError::new("cancelled", "Nothing was imported", "The session was cancelled before the track came into the film.", "Start it again when you want the track.");
    }
    if m.contains("pixabay music track page") {
        return StudioError::new("music", "That is not a Pixabay music page", "A Pixabay import needs the link to the track's own page, like pixabay.com/music/…-123456/.", "Copy the link from the track's page on Pixabay and try again.");
    }
    if m.contains("--license is required") {
        return StudioError::new("music", "Say what license it has", "Licensed music needs the name of its license.", "Fill in the license and try again.");
    }
    if m.contains("public http(s) link") {
        return StudioError::new("music", "That link can't be used", "Links must be ordinary web pages (https://…).", "Check the page link and try again.");
    }
    if m.contains("empty, multiline or oversized music metadata") {
        return StudioError::new("music", "Fill in the title and artist", "Each track needs a title and an artist on one line.", "Fill them in and try again.");
    }
    if m.contains("unknown music asset") {
        return StudioError::new("music", "That track is not in this film", "The mix names a track the film does not have.", "Add the track again, then set the mix.");
    }
    if m.contains("selected music file changed") || m.contains("stored music bytes have changed") {
        return StudioError::new("music", "A music file changed on disk", "The film's copy of a track is not the one that was added.", "Remove the track from the mix and add it again.");
    }
    if m.contains("invalid track timing or gain") || m.contains("keyframes") || m.contains("at most 16") {
        return StudioError::new("music", "That mix can't be used", message.to_owned(), "Check the start, trim, length and levels, then try again.");
    }
    if m.contains("missing reviewed narration") || m.contains("narration") && m.contains("missing") {
        return StudioError::new("music", "There is no narration to mix yet", "The mix plays under the narration, and this film has not been voiced.", "Make the film until it is voiced, then play the mix.");
    }
    if m.contains("ffmpeg") && (m.contains("not found") || m.contains("missing")) {
        return StudioError::new("engine", "FFmpeg is missing", "Playing the mix needs FFmpeg, and it was not found.", "Open Settings and get the film engine's parts again.");
    }
    make::engine_error("music", &format!("{what}: {message}"))
}

/* ------------------------------------------------------------ music */

/// Search Openverse (CC BY and CC0 audio on Wikimedia Commons). Each result
/// has its preview and source links, artist, license and the provider notice.
pub fn search(rw: &Path, query: &str, limit: u8) -> Result<Value> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 200 || query.chars().any(char::is_control) {
        return Err(StudioError::refused("Search for a few words on one line (200 characters at most)."));
    }
    let limit = limit.clamp(1, 20);
    rw_json(rw, vec![arg("music"), arg("search"), flag("limit", &limit.to_string()), arg("--"), arg(query)], "The music search failed")
}

/// An Openverse id: 36 characters, hex digits with dashes at 8, 13, 18 and 23.
pub fn openverse_id_ok(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
}

/// Get one Openverse track into the film: the engine checks its license at
/// Wikimedia Commons first and records its credit.
pub fn get(rw: &Path, film: &Path, id: &str) -> Result<Value> {
    if !openverse_id_ok(id) {
        return Err(StudioError::refused("That is not a track from the music search."));
    }
    let mut row = rw_json(rw, vec![arg("music"), arg("get"), arg(film), arg(id)], "The track could not be added")?;
    with_media(film, &mut row["asset"]);
    Ok(row)
}

/// What the import form says about a file: where it came from and its credit.
#[derive(Debug, Clone, Deserialize)]
pub struct Rights {
    /// `own`, `licensed` or `pixabay`.
    pub provider: String,
    pub title: String,
    pub artist: String,
    pub source_url: Option<String>,
    pub license: Option<String>,
    pub license_url: Option<String>,
    pub content_id_note: Option<String>,
}

fn one_line(v: &str, max: usize) -> bool {
    let v = v.trim();
    !v.is_empty() && v.chars().count() <= max && !v.chars().any(char::is_control)
}

impl Rights {
    fn args(&self) -> Result<Vec<OsString>> {
        if !matches!(self.provider.as_str(), "own" | "licensed" | "pixabay") {
            return Err(StudioError::refused("Choose where the music comes from: your own, licensed, or Pixabay."));
        }
        if !one_line(&self.title, 512) || !one_line(&self.artist, 1024) {
            return Err(StudioError::new("music", "Fill in the title and artist", "Each track needs a title and an artist on one line.", "Fill them in and try again."));
        }
        let mut out = vec![flag("provider", &self.provider), flag("title", self.title.trim()), flag("artist", self.artist.trim())];
        for (name, value, max) in [
            ("source-url", &self.source_url, 2048),
            ("license", &self.license, 256),
            ("license-url", &self.license_url, 2048),
            ("content-id-note", &self.content_id_note, 1024),
        ] {
            let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else { continue };
            if !one_line(v, max) {
                return Err(StudioError::refused(format!("The {} is too long or has more than one line.", name.replace('-', " "))));
            }
            // Pixabay's license is recorded by the engine; the form does not send one.
            if self.provider == "pixabay" && (name == "license" || name == "license-url") {
                continue;
            }
            out.push(flag(name, v));
        }
        Ok(out)
    }
}

/// Copy a chosen audio file into the film with its credit (`rw music import`).
pub fn import(rw: &Path, film: &Path, file: &Path, rights: &Rights) -> Result<Value> {
    let mut args = vec![arg("music"), arg("import"), arg(film), arg(file)];
    args.extend(rights.args()?);
    let mut row = rw_json(rw, args, "The music could not be imported")?;
    with_media(film, &mut row["asset"]);
    Ok(row)
}

/// The film's music, each with its credit and a playable reference.
pub fn list(rw: &Path, film: &Path) -> Result<Value> {
    let mut row = rw_json(rw, vec![arg("music"), arg("list"), arg(film)], "The film's music could not be read")?;
    let mut assets: Vec<Value> = match row["assets"].take() {
        Value::Object(map) => map.into_iter().map(|(_, v)| v).collect(),
        Value::Array(list) => list,
        _ => Vec::new(),
    };
    for a in &mut assets {
        with_media(film, a);
    }
    Ok(json!({"ok": true, "assets": assets}))
}

/// Add a `media` reference for the stored file, so the interface can play it.
fn with_media(film: &Path, asset: &mut Value) {
    if let Some(rel) = asset["path"].as_str().filter(|p| p.starts_with("music/") && !p.contains("..")) {
        let path = film.join(rel.replace('/', "\\"));
        asset["media"] = json!(media::reference(&path));
    }
}

/// A track's id in the film's catalog (`rw music list`): hex digits only, so it can never read as a flag or a path.
pub fn asset_id_ok(id: &str) -> bool {
    (16..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn remove_args(film: &Path, asset: &str) -> Result<Vec<OsString>> {
    if !asset_id_ok(asset) {
        return Err(StudioError::refused("That is not a track in this film."));
    }
    Ok(vec![arg("music"), arg("remove"), arg(film), arg(asset)])
}

/// Take a track out of the film (`rw music remove PROJECT ASSET`): its mix rows
/// and catalog entry go, and its file is deleted unless another film uses it.
pub fn remove(rw: &Path, film: &Path, asset: &str) -> Result<Value> {
    rw_json(rw, remove_args(film, asset)?, "The track could not be removed")
}

/// What the Pixabay session is asked to fetch: a search the user picks a
/// track from in the session, or one track page they already found.
#[derive(Debug, Clone, Deserialize)]
pub struct PixabayAsk {
    /// `claude` or `codex`: the user's own signed-in session.
    pub session: String,
    pub track_url: Option<String>,
    pub query: Option<String>,
}

/// A Pixabay music track page: https, pixabay.com, `/music/<slug>-<digits>/`.
pub fn pixabay_page_ok(page: &str) -> bool {
    let Ok(url) = url::Url::parse(page.trim()) else { return false };
    url.scheme() == "https"
        && matches!(url.host_str(), Some("pixabay.com" | "www.pixabay.com"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.path_segments().is_some_and(|parts| {
            let mut parts = parts.skip_while(|p| *p != "music");
            parts.next().is_some() && parts.next().is_some_and(|slug| slug.rsplit('-').next().is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())))
        })
}

impl PixabayAsk {
    fn args(&self, film: &Path) -> Result<Vec<OsString>> {
        if !matches!(self.session.as_str(), "claude" | "codex") {
            return Err(StudioError::refused("Choose Claude or Codex for the Pixabay session."));
        }
        let mut out = vec![arg("music"), arg("pixabay"), arg(film), flag("session", &self.session)];
        let page = self.track_url.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let query = self.query.as_deref().map(str::trim).filter(|v| !v.is_empty());
        match (page, query) {
            (Some(page), None) => {
                if !pixabay_page_ok(page) {
                    return Err(StudioError::new("music", "That is not a Pixabay music page", "The session needs the link to the track's own page, like https://pixabay.com/music/…-123456/.", "Copy the link from the track's page on Pixabay and try again."));
                }
                out.push(flag("track-url", page));
            }
            (None, Some(query)) => {
                if query.chars().count() > 200 || query.chars().any(char::is_control) {
                    return Err(StudioError::refused("Search for a few words on one line (200 characters at most)."));
                }
                out.push(flag("query", query));
            }
            _ => return Err(StudioError::refused("Give the session a few words to search for, or one track page on Pixabay.")),
        }
        Ok(out)
    }
}

/// The `rw music pixabay` command: its checked arguments, and the installed
/// provider programs passed the way `rw film make` gets them
/// (`make::provider_env`: RW_CLAUDE_EXE, RW_CODEX_EXE, RW_AGENT_MCP_EXE).
fn pixabay_command(tools: &Tools, film: &Path, ask: &PixabayAsk) -> Result<Command> {
    let mut call = Command::new(&tools.rw);
    call.args(ask.args(film)?);
    make::provider_env(tools, &mut call);
    Ok(call)
}

/// Fetch a Pixabay track with the user's own Claude or Codex session
/// (`rw music pixabay`). The engine shows its own confirmation, progress and
/// cancel dialogs, and the session works in a browser window the user can
/// see; the user picks the track (in query mode), selects the download and
/// confirms its credit there. One final reply: `{"ok":true,"asset":…}`,
/// `{"ok":true,"cancelled":true}` (nothing imported), or the engine's error.
pub fn pixabay(tools: &Tools, film: &Path, ask: &PixabayAsk) -> Result<Value> {
    let mut row = run_json(pixabay_command(tools, film, ask)?, "The Pixabay session did not bring a track")?;
    if row["cancelled"] == true {
        return Ok(json!({"ok": true, "cancelled": true}));
    }
    if !row["asset"].is_object() {
        return Err(make::engine_error("music", "rw music pixabay gave neither a track nor a cancellation"));
    }
    with_media(film, &mut row["asset"]);
    Ok(row)
}

/// The file a Recorder clip plays from (rw-record's trimmed copy), when the id is one of rw-record's.
fn clip_file(film: &Path, clip: &str) -> Result<std::path::PathBuf> {
    let ok = clip.len() <= 64 && clip.split('-').count() == 3 && clip.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !ok {
        return Err(StudioError::refused("That is not a clip from the Recorder."));
    }
    let unreadable = || StudioError::new("recorder", "That clip could not be read", "The Recorder no longer has this clip, or its file changed.", "Choose another clip, or record it again.");
    let store = rw_record::Store::open(film, false).map_err(|_| unreadable())?;
    let routed = store.route(clip, rw_record::Destination::Local).map_err(|_| unreadable())?;
    routed["path"].as_str().map(std::path::PathBuf::from).filter(|p| p.is_file()).ok_or_else(unreadable)
}

/// Add a Recorder clip to the film's sound: its trimmed copy is imported as
/// the user's own audio (`rw music import … --provider=own`), with its credit.
pub fn import_clip(rw: &Path, film: &Path, clip: &str, rights: &Rights) -> Result<Value> {
    if rights.provider != "own" {
        return Err(StudioError::refused("A Recorder clip is your own recording."));
    }
    let file = clip_file(film, clip)?;
    import(rw, film, &file, rights)
}

/* ------------------------------------------------------------ the mix */

/// Read the film's mix (`settings` is None) or replace it. The engine checks
/// every track, time and level; an empty track list clears the music.
pub fn mix(rw: &Path, film: &Path, settings: Option<&Value>) -> Result<Value> {
    let mut args = vec![arg("film"), arg("mix"), arg(film)];
    if let Some(s) = settings {
        if !s.is_object() {
            return Err(StudioError::refused("That is not a mix the film engine takes."));
        }
        let text = s.to_string();
        if text.len() > 64 * 1024 {
            return Err(StudioError::refused("That mix is too large."));
        }
        args.push(flag("settings", &text));
    }
    rw_json(rw, args, "The mix could not be saved")
}

/// The mix as the film will play it, audio only: `rw film mix-preview`. Its
/// `revision` is the music review's, so approving with it approves what was heard.
pub fn mix_preview(rw: &Path, ffmpeg: &Path, film: &Path) -> Result<Value> {
    let mut row = rw_json(rw, vec![arg("film"), arg("mix-preview"), arg(film), flag("ffmpeg", &ffmpeg.to_string_lossy())], "The mix could not be played")?;
    let ok = row["path"].as_str().is_some_and(|p| p.starts_with("out/music-preview-") && p.ends_with(".m4a") && !p.contains(".."));
    let rev = row["revision"].as_str().is_some_and(|r| r.len() == 64 && r.bytes().all(|c| c.is_ascii_hexdigit()));
    if !ok || !rev {
        return Err(make::engine_error("music", "rw film mix-preview gave an unexpected answer"));
    }
    let rel = row["path"].as_str().unwrap_or_default().replace('/', "\\");
    row["media"] = json!(media::reference(&film.join(rel)));
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real `rw` (RW_TEST_RW) with this module's own argument forms: an
    /// import whose artist starts with a dash, the list with its media, a
    /// manual mix saved and read back, a refused Pixabay page, (0.2.1) a
    /// 0.2.0 mix read with its defaults, a Recorder clip imported, every
    /// kind with mute, solo, pan and the narration bus saved and read back,
    /// and `rw music remove` twice, and (with RW_TEST_LIVE=1) one live
    /// Openverse search. `rw music pixabay` is never run here: it starts a
    /// live provider session.
    #[test]
    #[ignore = "requires RW_TEST_RW pointing to rw.exe"]
    fn the_engine_takes_these_arguments() {
        let rw = std::path::PathBuf::from(std::env::var("RW_TEST_RW").expect("RW_TEST_RW"));
        let temp = tempfile::tempdir().unwrap();
        let film = temp.path().join("Film");
        std::fs::create_dir(&film).unwrap();
        let wav = temp.path().join("bed.wav");
        let mut bytes = b"RIFF\x00\x00\x00\x00WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data".to_vec();
        let data = vec![0u8; 16000];
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(&data);
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        std::fs::write(&wav, bytes).unwrap();
        let pix = |url: &str| Rights { provider: "pixabay".into(), title: "Calm Horizons".into(), artist: "-A. Composer".into(), source_url: Some(url.into()), license: None, license_url: None, content_id_note: Some("Registered with Content ID".into()) };
        let refused = import(&rw, &film, &wav, &pix("https://pixabay.com/sound-effects/")).unwrap_err();
        assert_eq!(refused.title, "That is not a Pixabay music page", "{refused:?}");
        let row = import(&rw, &film, &wav, &pix("https://pixabay.com/music/ambient-calm-horizons-1234/")).unwrap();
        let asset = &row["asset"];
        let id = asset["id"].as_str().unwrap().to_owned();
        assert_eq!(asset["artist"], "-A. Composer");
        assert!(asset["credit"].as_str().unwrap().starts_with("“Calm Horizons” by -A. Composer (Pixabay Content License)"), "{asset}");
        assert_eq!(asset["content_id_note"], "Registered with Content ID");
        assert!(asset["media"]["path"].as_str().unwrap().ends_with(".wav"), "{asset}");
        let listed = list(&rw, &film).unwrap();
        assert_eq!(listed["assets"].as_array().unwrap().len(), 1);
        let settings = json!({"mode":"manual","tracks":[{"asset_id":id,"gain":0.5,"start_seconds":1.5,"trim_seconds":0,"duration_seconds":null,"keyframes":[{"seconds":0.5,"gain":0.25}]}]});
        let saved = mix(&rw, &film, Some(&settings)).unwrap();
        assert_eq!(saved["settings"]["mode"], "manual");
        let read = mix(&rw, &film, None).unwrap();
        assert_eq!(read["settings"]["tracks"][0]["start_seconds"], 1.5);
        assert_eq!(read["settings"]["tracks"][0]["keyframes"][0]["gain"], 0.25);
        assert_eq!(read["credits"].as_array().unwrap().len(), 1);
        let bad = mix(&rw, &film, Some(&json!({"mode":"auto","tracks":[{"asset_id":id,"gain":9.0}]}))).unwrap_err();
        assert_eq!(bad.title, "That mix can't be used", "{bad:?}");

        // 0.2.1: the 0.2.0 music-only mix above reads back with the narration bus and the track's kind, mute, solo and pan at their defaults.
        let old = mix(&rw, &film, None).unwrap();
        assert_eq!(old["settings"]["narration"]["gain"], 1.0, "{old}");
        assert_eq!(old["settings"]["tracks"][0]["kind"], "music", "{old}");
        assert_eq!(old["settings"]["tracks"][0]["mute"], false, "{old}");
        // A Recorder clip (rw-record's own store) comes in as your own audio, then the mix carries every kind and control.
        let store = rw_record::Store::open(&film, false).unwrap();
        let clip_wav = temp.path().join("knock.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: rw_record::RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&clip_wav, spec).unwrap();
        for i in 0..rw_record::RATE {
            writer.write_sample(((i as f32 / 20.0).sin() * 8000.0) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let clip = rw_record::import_wav(&store, &clip_wav, rw_record::Annotation { label: rw_record::Label::Sound, ..Default::default() }).unwrap();
        // As in the app: the Recorder's store is closed again before rw runs.
        drop(store);
        let own = Rights { provider: "own".into(), title: "Door knock".into(), artist: "-Me".into(), source_url: None, license: None, license_url: None, content_id_note: None };
        let knock = import_clip(&rw, &film, &clip.id, &own).unwrap();
        let knock_id = knock["asset"]["id"].as_str().unwrap().to_owned();
        assert!(knock["asset"]["credit"].as_str().unwrap().starts_with("“Door knock” by -Me (Original work)"), "{knock}");
        let all = json!({"mode":"manual","narration":{"gain":1.2,"mute":false,"solo":true,"pan":-0.25,"keyframes":[{"seconds":0.5,"gain":1.0}]},
            "tracks":[{"asset_id":id,"kind":"ambience","gain":0.2,"mute":true,"solo":false,"pan":0.5,"start_seconds":0,"trim_seconds":0,"duration_seconds":null,"keyframes":[]},
                      {"asset_id":knock_id,"kind":"recording","gain":0.7,"mute":false,"solo":true,"pan":-1,"start_seconds":0.25,"trim_seconds":0,"duration_seconds":0.5,"keyframes":[{"seconds":0.1,"gain":0.5}]}]});
        mix(&rw, &film, Some(&all)).unwrap();
        let back = mix(&rw, &film, None).unwrap();
        let s = &back["settings"];
        assert_eq!((s["narration"]["solo"].clone(), s["narration"]["pan"].clone(), s["narration"]["keyframes"][0]["gain"].clone()), (json!(true), json!(-0.25), json!(1.0)), "{back}");
        assert_eq!((s["tracks"][0]["kind"].clone(), s["tracks"][0]["mute"].clone(), s["tracks"][0]["pan"].clone()), (json!("ambience"), json!(true), json!(0.5)), "{back}");
        assert_eq!((s["tracks"][1]["kind"].clone(), s["tracks"][1]["solo"].clone(), s["tracks"][1]["duration_seconds"].clone()), (json!("recording"), json!(true), json!(0.5)), "{back}");
        assert_eq!(back["credits"].as_array().unwrap().len(), 2, "{back}");
        let far = mix(&rw, &film, Some(&json!({"mode":"auto","tracks":[{"asset_id":id,"kind":"effects","gain":0.5,"pan":2.0}]}))).unwrap_err();
        assert_eq!(far.title, "That mix can't be used", "{far:?}");
        // rw music remove: out of the mix and the catalog; a second remove finds it gone.
        let gone = remove(&rw, &film, &knock_id).unwrap();
        assert_eq!((gone["removed"].clone(), gone["shared_file"].clone()), (json!(true), json!(false)), "{gone}");
        let after = mix(&rw, &film, None).unwrap();
        assert_eq!(after["settings"]["tracks"].as_array().unwrap().len(), 1, "{after}");
        assert_eq!(list(&rw, &film).unwrap()["assets"].as_array().unwrap().len(), 1);
        let again = remove(&rw, &film, &knock_id).unwrap();
        assert_eq!(again["removed"], false, "{again}");
        eprintln!("0.2.1 real rw: mix {back}\nremove {gone}\nremove again {again}");
        if std::env::var("RW_TEST_LIVE").as_deref() == Ok("1") {
            let found = search(&rw, "-piano", 3).unwrap();
            assert!(found["provider_notice"].as_str().unwrap().contains("Openverse"));
            eprintln!("live search: {} results", found["results"].as_array().map_or(0, Vec::len));
            for r in found["results"].as_array().into_iter().flatten() {
                assert!(openverse_id_ok(r["id"].as_str().unwrap()) && !r["artist"].as_str().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn rights_become_flags_and_pixabay_sends_no_license() {
        let r = Rights { provider: "pixabay".into(), title: "Science Documentary".into(), artist: "-Lexin_Music".into(), source_url: Some("https://pixabay.com/music/beats-science-documentary-169621/".into()), license: Some("x".into()), license_url: None, content_id_note: Some("Registered with Content ID".into()) };
        let a: Vec<String> = r.args().unwrap().into_iter().map(|s| s.into_string().unwrap()).collect();
        assert_eq!(a[0], "--provider=pixabay");
        assert!(a.contains(&"--artist=-Lexin_Music".to_owned()));
        assert!(a.iter().any(|s| s.starts_with("--source-url=https://pixabay.com/music/")));
        assert!(!a.iter().any(|s| s.starts_with("--license")));
        assert!(a.contains(&"--content-id-note=Registered with Content ID".to_owned()));
    }

    #[test]
    fn rights_refuse_an_unknown_source_and_a_multiline_title() {
        let mut r = Rights { provider: "jamendo".into(), title: "A".into(), artist: "B".into(), source_url: None, license: None, license_url: None, content_id_note: None };
        assert!(r.args().is_err());
        r.provider = "own".into();
        r.title = "two\nlines".into();
        assert!(r.args().is_err());
    }

    #[test]
    fn openverse_ids_are_checked_before_they_reach_rw() {
        assert!(openverse_id_ok("2c3a6e1b-0f4d-4a6a-9d1e-1234567890ab"));
        assert!(!openverse_id_ok("--project=../x"));
        assert!(!openverse_id_ok("2c3a6e1b0f4d4a6a9d1e1234567890abcdef"));
    }

    #[test]
    fn remove_sends_the_film_and_a_checked_track_id() {
        let film = Path::new(r"C:\Films\Film");
        let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let a = remove_args(film, id).unwrap();
        assert_eq!(a, vec![arg("music"), arg("remove"), arg(film), arg(id)]);
        assert!(remove_args(film, "--project=x").is_err());
        assert!(remove_args(film, r"..\music").is_err());
        assert!(remove_args(film, "abc").is_err());
    }

    #[test]
    fn the_pixabay_session_gets_its_provider_and_one_track_page() {
        let film = Path::new(r"C:\Films\Film");
        let page = "https://pixabay.com/music/beats-science-documentary-169621/";
        let ask = |session: &str, track_url: Option<&str>, query: Option<&str>| PixabayAsk { session: session.into(), track_url: track_url.map(Into::into), query: query.map(Into::into) };
        let a = ask("claude", Some(page), None).args(film).unwrap();
        assert_eq!(a, vec![arg("music"), arg("pixabay"), arg(film), arg("--session=claude"), OsString::from(format!("--track-url={page}"))]);
        let b = ask("codex", None, Some("-calm piano")).args(film).unwrap();
        assert_eq!(b[3], arg("--session=codex"));
        assert_eq!(b[4], arg("--query=-calm piano"));
        assert!(ask("gemini", Some(page), None).args(film).is_err());
        assert!(ask("claude", Some("https://pixabay.com/sound-effects/rain-123/"), None).args(film).is_err());
        assert!(ask("claude", Some("http://pixabay.com/music/beats-a-1/"), None).args(film).is_err());
        assert!(ask("claude", Some("https://evil.example/music/beats-a-1/"), None).args(film).is_err());
        assert!(ask("claude", Some(page), Some("piano")).args(film).is_err());
        assert!(ask("claude", None, None).args(film).is_err());
        assert!(ask("claude", None, Some("two\nlines")).args(film).is_err());
    }

    #[test]
    fn the_pixabay_session_gets_the_installed_providers_as_rw_film_make_does() {
        let temp = tempfile::tempdir().unwrap();
        let agents = temp.path().join("rw-agents.exe");
        std::fs::write(temp.path().join("rw-agent-mcp.exe"), b"").unwrap();
        let claude = temp.path().join("claude.exe");
        let tools = Tools { rw: "rw.exe".into(), agents, voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: Some(claude.clone()) };
        let ask = PixabayAsk { session: "claude".into(), track_url: None, query: Some("calm piano".into()) };
        let call = pixabay_command(&tools, Path::new(r"C:\Films\Film"), &ask).unwrap();
        assert_eq!(call.get_program(), "rw.exe");
        let args: Vec<_> = call.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["music", "pixabay", r"C:\Films\Film", "--session=claude", "--query=calm piano"]);
        let envs: std::collections::BTreeMap<_, _> = call.get_envs().map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_owned()))).collect();
        assert_eq!(envs.get("RW_CLAUDE_EXE"), Some(&Some(claude.into_os_string())));
        assert!(!envs.contains_key("RW_CODEX_EXE"));
        if std::env::var_os("RW_AGENT_MCP_EXE").is_none() {
            assert!(envs.contains_key("RW_AGENT_MCP_EXE"));
        }
    }

    #[test]
    fn a_recorder_clip_is_imported_only_as_your_own_and_only_by_its_id() {
        let temp = tempfile::tempdir().unwrap();
        let own = Rights { provider: "own".into(), title: "Door knock".into(), artist: "Me".into(), source_url: None, license: None, license_url: None, content_id_note: None };
        let rw = Path::new("rw-not-run.exe");
        let clip = "1764100000-sound-0123456789abcdef0123456789abcdef";
        assert_eq!(import_clip(rw, temp.path(), r"..\..\x", &own).unwrap_err().kind, "refused");
        assert_eq!(import_clip(rw, temp.path(), clip, &own).unwrap_err().kind, "recorder");
        let licensed = Rights { provider: "licensed".into(), license: Some("CC BY 4.0".into()), ..own };
        assert_eq!(import_clip(rw, temp.path(), clip, &licensed).unwrap_err().kind, "refused");
    }

    #[test]
    fn engine_refusals_read_plainly() {
        assert_eq!(sound_error("x", "pixabay session cancelled by the user").title, "Nothing was imported");
        assert_eq!(sound_error("x", "source specifies additional conditions or a custom credit; import manually with its attribution").title, "This track asks for its own credit");
        assert_eq!(sound_error("x", "expected a Pixabay music track page").title, "That is not a Pixabay music page");
    }
}
