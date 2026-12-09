//! A clip's Finish settings, kept where the film's chat can read and change them (0.9.0;
//! docs/SETTINGS.md, "Finish"): `edit/finish/<the clip's path in the film>.json`, so the clip
//! `out/intro.mp4` has `edit/finish/out/intro.mp4.json`. The Finish dock reads the file when the clip
//! plays and writes each change the user makes; the chat writes it as it writes the edit. The values
//! have the names the edit's effects have, with Finish's own (`start`, `end`, `format`, `layers`).
//!
//! What the user set by hand is listed in `set_by_hand`, as on a timeline clip, and kept the same
//! way (timeline::byhand): when the chat writes the file and changes a listed value without taking
//! its path off the list, the app puts the user's value back and says so. The settings stay in the
//! file after Save, so a saved version can be made again with a change.
use crate::{
    Result, StudioError,
    effects::{audio::Audio, color::Color, motion::Motion},
    finish::Format,
    logfootage::Log,
    timeline::byhand::{self, BY_HAND, ByHand},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::Digest;
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

/// Where the clips' Finish settings are, in the film.
pub const DIR: &str = "edit/finish";
/// A settings file is a few kilobytes; anything far bigger isn't one.
const MOST_BYTES: u64 = 4 * 1024 * 1024;

/// A title, text or logo over the picture, as the Finish dock draws it (its Layers dock).
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Layer {
    pub id: String,
    pub kind: LayerKind,
    /// A title's or a name title's first line, or the text.
    pub text: String,
    /// A name title's role, or the line under a title.
    pub sub: String,
    /// A logo's image, its path in the film.
    pub file: Option<String>,
    pub pos: Place,
    /// 0.5..2, 1 is the dock's size.
    pub size: f64,
    /// Seconds on the clip.
    pub start: f64,
    pub end: f64,
    pub anim: Anim,
    /// A logo's opacity, 0.1..1.
    pub opacity: f64,
    pub hidden: bool,
}

impl Default for Layer {
    fn default() -> Self {
        Layer { id: String::new(), kind: LayerKind::Text, text: String::new(), sub: String::new(), file: None, pos: Place::Tc, size: 1.0, start: 0.0, end: 0.0, anim: Anim::Fade, opacity: 1.0, hidden: false }
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LayerKind {
    /// A name title (a name and a role, like an interview's lower third).
    Lower,
    Title,
    Text,
    Logo,
}

/// Where a layer sits: top, middle or bottom, then left, centre or right.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Tl,
    Tc,
    Tr,
    Ml,
    Mc,
    Mr,
    Bl,
    Bc,
    Br,
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Anim {
    None,
    Fade,
    Slide,
}

/// One clip's Finish settings: everything the Finish dock sets but the graphics card (this PC's
/// choice, not the film's). A key that's left out has its default, the clip as it was made.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Trim: where the new version starts and ends in the clip (seconds), none for its start or end.
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub exposure: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub warmth: f64,
    pub log: Option<Log>,
    pub color: Color,
    pub motion: Motion,
    pub gain_db: f64,
    pub mute: bool,
    pub fade_in: f64,
    pub fade_out: f64,
    pub loudness: Option<f64>,
    pub audio: Audio,
    pub layers: Vec<Layer>,
    pub format: Format,
    /// The paths the user set by hand, sorted (`audio.cleanup`, `start`, `item.muted` for Mute).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_by_hand: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            start: None,
            end: None,
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            warmth: 0.0,
            log: None,
            color: Color::default(),
            motion: Motion { speed: 1.0, ..Motion::default() },
            gain_db: 0.0,
            mute: false,
            fade_in: 0.0,
            fade_out: 0.0,
            loudness: None,
            audio: Audio::default(),
            layers: Vec::new(),
            format: Format::default(),
            set_by_hand: Vec::new(),
        }
    }
}

impl Settings {
    /// The same settings said one way: speed 0 is 1 (both the original), the list sorted, once each.
    fn normal(mut self) -> Settings {
        if self.motion.speed == 0.0 {
            self.motion.speed = 1.0;
        }
        self.set_by_hand.sort();
        self.set_by_hand.dedup();
        self
    }
}

/// The settings file of a clip in the film, or why there can't be one.
pub fn path_of(film: &Path, clip: &str) -> Result<PathBuf> {
    let p = Path::new(clip);
    let ok = !clip.trim().is_empty() && !clip.chars().any(char::is_control) && p.components().all(|c| matches!(c, Component::Normal(_))) && !clip.ends_with(['/', '\\']);
    if !ok {
        return Err(StudioError::refused(format!("\"{clip}\" is not a clip in the film.")));
    }
    let mut name = p.as_os_str().to_owned();
    name.push(".json");
    Ok(film.join(DIR).join(name))
}

/// A clip's settings as the app knows them now, and what it kept of the user's own.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The settings, every key filled in; none while the clip has no file.
    pub settings: Option<Value>,
    /// The file's revision ("" with no file).
    pub revision: String,
    /// The file is there but can't be read as settings: why. The dock keeps what it had.
    pub unreadable: Option<String>,
    /// The user's hand-set values the app put back (or couldn't) after the chat wrote the file.
    pub by_hand: ByHand,
}

/// The process's own view of each settings file: what it last read or wrote.
#[derive(Default)]
struct Seen {
    stamp: Option<(u64, SystemTime)>,
    bytes: Option<Vec<u8>>,
}
static SEEN: LazyLock<Mutex<HashMap<PathBuf, Seen>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn seen_lock() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Seen>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

fn stamp(file: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

fn revision_of(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn read(file: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.len() > MOST_BYTES => return Err(StudioError::new("finish", "The clip's settings file is too big", format!("{} is over 4 MB, which no settings file is.", shown(file)), "Remove the file, or put back the one the app wrote.")),
        _ => {}
    }
    match std::fs::read(file) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StudioError::io("Reading the clip's settings", &e)),
    }
}

/// The file's path from the film, for a message: `edit/finish/out/intro.mp4.json`.
fn shown(file: &Path) -> String {
    let s = file.to_string_lossy().replace('\\', "/");
    s.find(DIR).map(|i| s[i..].to_owned()).unwrap_or(s)
}

/// Settings as the file says them, or why they can't be read.
pub fn parse(bytes: &[u8]) -> std::result::Result<Settings, String> {
    serde_json::from_slice::<Settings>(bytes).map(Settings::normal).map_err(|e| e.to_string())
}

/// The file's text for settings: every key, two-space indented, a newline at the end.
pub fn to_bytes(s: &Settings) -> Vec<u8> {
    let mut text = serde_json::to_string_pretty(s).expect("settings are JSON");
    text.push('\n');
    text.into_bytes()
}

fn as_json(bytes: &[u8]) -> Option<Value> {
    serde_json::to_value(parse(bytes).ok()?).ok()
}

/// The settings as an edit with one clip, so timeline::byhand keeps their hand-set values the way it
/// keeps a timeline clip's: Mute is the clip's own `muted` (`item.muted`), the rest its effects.
fn as_edit(settings: &Value) -> Value {
    let mut fx = settings.clone();
    let muted = fx.as_object_mut().and_then(|o| o.remove("mute")).unwrap_or(Value::Bool(false));
    json!({ "tracks": [{ "id": "finish", "kind": "video", "items": [{ "id": "clip", "kind": "clip", "muted": muted, "effects": fx }] }] })
}

fn from_edit(edit: &Value) -> Value {
    let item = &edit["tracks"][0]["items"][0];
    let mut fx = item.get("effects").cloned().unwrap_or_else(|| json!({}));
    if let Some(o) = fx.as_object_mut() {
        o.insert("mute".into(), item.get("muted").cloned().unwrap_or(Value::Bool(false)));
    }
    fx
}

/// Write the file whole or not at all, unless it changed from `was` meanwhile (Err(false) then).
fn write_over(file: &Path, bytes: &[u8], was: Option<&[u8]>) -> std::result::Result<(), Option<StudioError>> {
    let dir = file.parent().expect("a settings file has a folder");
    std::fs::create_dir_all(dir).map_err(|e| Some(StudioError::io("Making the clip's settings folder", &e)))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    std::io::Write::write_all(&mut tmp, bytes).map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    tmp.as_file().sync_all().map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    // The chat may have written since it was read: look again just before replacing.
    if read(file).ok().flatten().as_deref() != was {
        return Err(None);
    }
    tmp.persist(file).map_err(|e| Some(StudioError::io("Saving the clip's settings", &e.error)))?;
    Ok(())
}

fn remember(seen: &mut HashMap<PathBuf, Seen>, file: &Path, bytes: Option<Vec<u8>>) {
    seen.insert(file.to_path_buf(), Seen { stamp: stamp(file), bytes });
}

/// What is on disk now, after keeping the user's hand-set values against a write from outside (the
/// chat's) since the app last read or wrote the file. `fresh`: whether there was such a write.
fn absorb(seen: &mut HashMap<PathBuf, Seen>, file: &Path) -> Result<(Option<Vec<u8>>, ByHand, bool)> {
    for _ in 0..3 {
        let now = read(file)?;
        let Some(known) = seen.get(file) else {
            remember(seen, file, now.clone());
            return Ok((now, ByHand::default(), false));
        };
        if known.bytes == now {
            seen.get_mut(file).expect("known").stamp = stamp(file);
            return Ok((now, ByHand::default(), false));
        }
        let before = known.bytes.clone();
        let (Some(old), Some(new)) = (before.as_deref().and_then(as_json), now.as_deref().and_then(as_json)) else {
            // Nothing to keep against (a first file, one gone, or one that can't be read): a file that
            // can't be read stays no base, so the user's values stay protected through it.
            if now.as_deref().is_some_and(|b| parse(b).is_err()) && before.as_deref().is_some_and(|b| parse(b).is_ok()) {
                seen.get_mut(file).expect("known").stamp = stamp(file);
            } else {
                remember(seen, file, now.clone());
            }
            return Ok((now, ByHand::default(), true));
        };
        let mut new_e = as_edit(&new);
        let fits = |e: &Value| serde_json::from_value::<Settings>(from_edit(e)).map(|_| ()).map_err(|e| e.to_string());
        let kept = byhand::keep(&as_edit(&old), &mut new_e, fits);
        if kept.kept.is_empty() {
            remember(seen, file, now.clone());
            return Ok((now, kept, true));
        }
        let fixed: Settings = serde_json::from_value(from_edit(&new_e)).map_err(|e| StudioError::new("finish", "The clip's settings could not be kept", e.to_string(), "Try again."))?;
        let bytes = to_bytes(&fixed.normal());
        match write_over(file, &bytes, now.as_deref()) {
            Ok(()) => {
                remember(seen, file, Some(bytes.clone()));
                return Ok((Some(bytes), kept, true));
            }
            // Written again meanwhile: look at the newer write, from what was known before both.
            Err(None) => continue,
            Err(Some(e)) => {
                let mut not = kept;
                for k in std::mem::take(&mut not.kept) {
                    not.not_kept.push(byhand::NotKept { item: k.item, field: k.field, value: k.value, why: format!("Reelwright couldn't write the clip's settings: {}", e.detail) });
                }
                remember(seen, file, now.clone());
                return Ok((now, not, true));
            }
        }
    }
    let now = read(file)?;
    Ok((now, ByHand::default(), true))
}

fn state(bytes: Option<&[u8]>, by_hand: ByHand) -> State {
    let revision = bytes.map(revision_of).unwrap_or_default();
    match bytes.map(parse) {
        None => State { settings: None, revision, unreadable: None, by_hand },
        Some(Ok(s)) => State { settings: serde_json::to_value(s).ok(), revision, unreadable: None, by_hand },
        Some(Err(why)) => State { settings: None, revision, unreadable: Some(why), by_hand },
    }
}

/// A clip's settings now (none while it has no file), after keeping the user's values against a
/// write from outside since the app last saw the file.
pub fn load(film: &Path, clip: &str) -> Result<State> {
    let file = path_of(film, clip)?;
    let mut seen = seen_lock();
    let (now, by_hand, _) = absorb(&mut seen, &file)?;
    Ok(state(now.as_deref(), by_hand))
}

/// For the watcher: the clip's settings when someone other than this process (the chat) wrote the
/// file since this process last read or wrote it; None otherwise. The first look only remembers it.
pub fn outside_change(film: &Path, clip: &str) -> Option<State> {
    let file = path_of(film, clip).ok()?;
    let mut seen = seen_lock();
    if seen.get(&file).is_some_and(|k| k.stamp == stamp(&file)) {
        return None;
    }
    let (now, by_hand, fresh) = absorb(&mut seen, &file).ok()?;
    fresh.then(|| state(now.as_deref(), by_hand))
}

/// Put `value` at a dotted path of the settings (`exposure`, `color.lift`, `layers`).
fn put(v: &mut Value, path: &str, value: Value) -> Result<()> {
    let bad = || StudioError::new("finish", "That setting isn't one Finish has", format!("\"{path}\" is not a Finish setting."), "Use a name from the settings reference.");
    let keys: Vec<&str> = path.split('.').collect();
    if keys.iter().any(|k| k.is_empty()) || keys[0] == BY_HAND {
        return Err(bad());
    }
    let (last, parents) = keys.split_last().expect("one key at least");
    let mut at = v.as_object_mut().ok_or_else(bad)?;
    for k in parents {
        if !at.get(*k).is_some_and(Value::is_object) {
            at.insert((*k).to_owned(), Value::Object(Map::new()));
        }
        at = at.get_mut(*k).and_then(Value::as_object_mut).expect("an object");
    }
    at.insert((*last).to_owned(), value);
    Ok(())
}

/// Change a clip's settings: `changes` by dotted path over the file as it is now (so a chat write
/// that landed meanwhile stays, kept against the user's values first), with `add` put on the list of
/// paths set by hand and `drop` taken off it. Writes the file whole; returns what it now holds.
pub fn set(film: &Path, clip: &str, changes: &Map<String, Value>, add: &[String], drop: &[String]) -> Result<State> {
    let file = path_of(film, clip)?;
    let mut seen = seen_lock();
    let mut said = ByHand::default();
    for _ in 0..3 {
        let (now, by_hand, _) = absorb(&mut seen, &file)?;
        said.kept.extend(by_hand.kept);
        said.not_kept.extend(by_hand.not_kept);
        said.released.extend(by_hand.released);
        let mut v = match now.as_deref().map(parse) {
            Some(Ok(s)) => serde_json::to_value(s).expect("settings are JSON"),
            // A file that can't be read is replaced by the user's change on the defaults; the chat's
            // broken write is in the reply as `unreadable` until then.
            Some(Err(_)) | None => serde_json::to_value(Settings::default()).expect("settings are JSON"),
        };
        for (path, value) in changes {
            put(&mut v, path, value.clone())?;
        }
        let mut list = byhand::hand_of(&json!({ "effects": v }));
        list.extend(add.iter().cloned());
        list.retain(|p| !drop.contains(p));
        v[BY_HAND] = json!(list);
        let s = serde_json::from_value::<Settings>(v).map_err(|e| StudioError::new("finish", "That isn't a value the setting takes", e.to_string(), "Use a value from the settings reference."))?.normal();
        let bytes = to_bytes(&s);
        if now.as_deref() == Some(bytes.as_slice()) {
            return Ok(state(Some(&bytes), said));
        }
        match write_over(&file, &bytes, now.as_deref()) {
            Ok(()) => {
                remember(&mut seen, &file, Some(bytes.clone()));
                return Ok(state(Some(&bytes), said));
            }
            Err(None) => continue,
            Err(Some(e)) => return Err(e),
        }
    }
    Err(StudioError::new("finish", "The clip's settings kept changing", "The chat kept writing the clip's settings while yours were saved.", "Make the change again in a moment."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }
    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    fn on_disk(film: &Path, clip: &str) -> Value {
        serde_json::from_slice(&std::fs::read(path_of(film, clip).unwrap()).unwrap()).unwrap()
    }
    /// The chat writes the file as a program outside the app does (and the clock moves on, so its
    /// size or time differs from the app's own write).
    fn chat_writes(film: &Path, clip: &str, v: Value) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let f = path_of(film, clip).unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    }

    #[test]
    fn a_clips_file_is_under_edit_finish_by_its_path_in_the_film() {
        let f = Path::new("F");
        assert_eq!(path_of(f, "out/intro.mp4").unwrap(), f.join("edit/finish").join("out/intro.mp4.json"));
        for bad in ["", "../x.mp4", "/abs.mp4", "C:/abs.mp4", "out/../../x.mp4", "out/", "a\u{7}b.mp4"] {
            assert!(path_of(f, bad).is_err(), "{bad:?} was taken");
        }
    }

    #[test]
    fn the_file_has_every_setting_by_the_names_the_reference_gives() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        for key in ["start", "end", "exposure", "contrast", "saturation", "warmth", "log", "color", "motion", "gain_db", "mute", "fade_in", "fade_out", "loudness", "audio", "layers", "format"] {
            assert!(v.get(key).is_some(), "no {key}");
        }
        assert!(v.get("gpu").is_none(), "the graphics card is the PC's, not the film's");
        assert!(v.get(BY_HAND).is_none(), "an empty list is left out");
        assert_eq!(v["motion"]["speed"], json!(1.0));
        // A chat's short file is the defaults for the rest; speed 0 is the original, as 1 is.
        let s = parse(br#"{ "exposure": 0.4, "motion": { "stabilize": 0.5 }, "layers": [{ "kind": "lower", "text": "Ada", "pos": "bl" }] }"#).unwrap();
        assert_eq!((s.exposure, s.motion.stabilize, s.motion.speed), (0.4, 0.5, 1.0));
        assert_eq!((s.layers[0].kind, s.layers[0].pos, s.layers[0].size, s.layers[0].anim), (LayerKind::Lower, Place::Bl, 1.0, Anim::Fade));
        assert!(parse(br#"{ "format": "gif" }"#).is_err() && parse(br#"{ "layers": [{ "pos": "middle" }] }"#).is_err());
        assert_eq!(parse(br#"{ "format": "prores_4444" }"#).unwrap().format, Format::Prores4444);
    }

    #[test]
    fn the_dock_writes_a_change_and_lists_what_the_user_set() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        assert_eq!(load(f, clip).unwrap(), State::default(), "no file yet");
        let s = set(f, clip, &map(json!({ "exposure": 0.4, "audio.cleanup": 0.6, "start": 1.5 })), &["audio.cleanup".into(), "exposure".into()], &[]).unwrap();
        let v = on_disk(f, clip);
        assert_eq!(s.settings.as_ref(), Some(&v));
        assert_eq!((v["exposure"].clone(), v["audio"]["cleanup"].clone(), v["start"].clone()), (json!(0.4), json!(0.6), json!(1.5)));
        assert_eq!(v[BY_HAND], json!(["audio.cleanup", "exposure"]));
        // Let the AI set it: off the list, the value stays.
        set(f, clip, &Map::new(), &[], &["exposure".into()]).unwrap();
        assert_eq!((on_disk(f, clip)["exposure"].clone(), on_disk(f, clip)[BY_HAND].clone()), (json!(0.4), json!(["audio.cleanup"])));
        // Its own write is not an outside change.
        assert_eq!(outside_change(f, clip), None);
        assert!(set(f, clip, &map(json!({ "format": "gif" })), &[], &[]).is_err(), "a value the setting doesn't take");
        assert!(set(f, clip, &map(json!({ "set_by_hand": [] })), &[], &[]).is_err(), "the list is changed by add and drop");
    }

    /// Ben's rule on Finish: the chat sets a value, the user overrides it, and the override survives
    /// the chat's next change, while the chat's other values stay and a released path is the chat's.
    #[test]
    fn the_users_override_survives_the_chats_next_change() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        load(f, clip).unwrap();
        // The chat sets the look first.
        chat_writes(f, clip, json!({ "exposure": 0.3, "contrast": 0.1, "loudness": -16 }));
        let seen = outside_change(f, clip).expect("the chat's write is seen");
        assert_eq!(seen.settings.as_ref().unwrap()["exposure"], json!(0.3));
        assert!(seen.by_hand.is_empty());
        // The user overrides Exposure and Mute.
        set(f, clip, &map(json!({ "exposure": -0.2, "mute": true })), &["exposure".into(), "item.muted".into()], &[]).unwrap();
        // The chat writes again from what it read before: Exposure, Contrast and Mute changed, the list as it was.
        let mut chat = on_disk(f, clip);
        chat["exposure"] = json!(0.5);
        chat["contrast"] = json!(0.25);
        chat["mute"] = json!(false);
        chat_writes(f, clip, chat);
        let after = outside_change(f, clip).expect("seen");
        let v = on_disk(f, clip);
        assert_eq!(v["exposure"], json!(-0.2), "the user's Exposure is put back in the file");
        assert_eq!(v["mute"], json!(true), "and their Mute");
        assert_eq!(v["contrast"], json!(0.25), "the chat's Contrast stays");
        let kept: Vec<&str> = after.by_hand.kept.iter().map(|k| k.field.as_str()).collect();
        assert_eq!(kept, vec!["exposure", "item.muted"]);
        assert_eq!(after.settings.as_ref(), Some(&v));
        // The user asked the chat for Exposure: it takes the path off the list, and its value stays.
        let mut chat = on_disk(f, clip);
        chat["exposure"] = json!(0.1);
        chat[BY_HAND] = json!(["item.muted"]);
        chat_writes(f, clip, chat);
        let r = outside_change(f, clip).expect("seen");
        assert_eq!(on_disk(f, clip)["exposure"], json!(0.1));
        assert_eq!(r.by_hand.released.len(), 1);
        assert!(r.by_hand.kept.is_empty());
    }

    #[test]
    fn a_change_the_dock_makes_right_after_the_chats_write_keeps_both() {
        let d = film();
        let (f, clip) = (d.path(), "assets/A.mov");
        set(f, clip, &map(json!({ "warmth": 0.2 })), &["warmth".into()], &[]).unwrap();
        let mut chat = on_disk(f, clip);
        chat["warmth"] = json!(-0.5);
        chat["saturation"] = json!(0.3);
        chat_writes(f, clip, chat);
        // The watcher hasn't looked yet; the dock's next change goes over the chat's write.
        let s = set(f, clip, &map(json!({ "gain_db": -3 })), &["gain_db".into()], &[]).unwrap();
        let v = on_disk(f, clip);
        assert_eq!((v["warmth"].clone(), v["saturation"].clone(), v["gain_db"].clone()), (json!(0.2), json!(0.3), json!(-3.0)));
        assert_eq!(s.by_hand.kept.len(), 1, "the kept Warmth is said with the dock's change");
        assert_eq!(outside_change(f, clip), None);
    }

    #[test]
    fn a_file_the_chat_broke_is_said_and_the_users_values_stay_protected() {
        let d = film();
        let (f, clip) = (d.path(), "out/a.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[]).unwrap();
        chat_writes(f, clip, json!("not settings"));
        let r = outside_change(f, clip).expect("seen");
        assert!(r.unreadable.is_some() && r.settings.is_none());
        // Fixed a moment later with the user's value changed: compared with the last readable file.
        let mut chat = serde_json::to_value(Settings::default()).unwrap();
        chat["exposure"] = json!(0.9);
        chat[BY_HAND] = json!(["exposure"]);
        chat_writes(f, clip, chat);
        let r = outside_change(f, clip).expect("seen");
        assert_eq!(on_disk(f, clip)["exposure"], json!(0.4));
        assert_eq!(r.by_hand.kept.len(), 1);
    }
}
