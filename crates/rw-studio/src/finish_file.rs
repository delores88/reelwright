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
    replace,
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
/// Where the app keeps the last good settings it saw for each clip, under the same names (0.9.2): a
/// file the chat removes while its clip isn't open is offered back the next time the clip plays.
pub const KEPT_DIR: &str = ".reelwright/finish-kept";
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
    /// Anything but a list here (null, a string) reads as no list: the keeper puts it back (K7).
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "list_or_none")]
    pub set_by_hand: Vec<String>,
}

fn list_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(l) => l.into_iter().filter_map(|p| p.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    })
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
    let name = p.file_name().expect("a clip's path ends in its name").to_string_lossy();
    let file = if name.encode_utf16().count() > LONG_NAME {
        // Past what a file name can hold with .json after it: shortened, and told apart by the
        // clip's path (docs/SETTINGS.md, "Finish").
        let hash = sha2::Sha256::digest(clip.replace('\\', "/").as_bytes());
        let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("{}~{hex}.json", name.chars().take(SHORT_NAME).collect::<String>())
    } else {
        format!("{name}.json")
    };
    Ok(film.join(DIR).join(p.parent().unwrap_or(Path::new(""))).join(file))
}

/// The clip's settings file, and where the app keeps the last good copy of it it saw.
fn files(film: &Path, clip: &str) -> Result<(PathBuf, PathBuf)> {
    let file = path_of(film, clip)?;
    let rel = file.strip_prefix(film.join(DIR)).expect("a settings file is under edit/finish").to_path_buf();
    Ok((file, film.join(KEPT_DIR).join(rel)))
}

/// Keep `bytes` (good settings) as the clip's last good copy, unless it already is. A copy that
/// can't be written is no harm: the file itself is the settings.
fn keep_copy(kept: &Path, bytes: &[u8]) {
    if std::fs::read(replace::long(kept)).ok().as_deref() == Some(bytes) {
        return;
    }
    let Some(dir) = kept.parent() else { return };
    let _ = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(replace::long(dir))?;
        let mut tmp = replace::temp_in(dir)?;
        std::io::Write::write_all(&mut tmp, bytes)?;
        tmp.persist(replace::long(kept)).map_err(|e| e.error)?;
        Ok(())
    })();
}

/// The last good settings the app saw in the clip's file, if it kept them.
fn last_kept(kept: &Path) -> Option<Settings> {
    std::fs::read(replace::long(kept)).ok().and_then(|b| parse(&b).ok())
}

/// Where a clip's removed settings wait for the user's answer ("put it back?"), beside its kept
/// copy. Its own file, so nothing the app or the user writes to the clip before they answer (the
/// log footage its camera file names, a slider they try) replaces what is offered.
fn offer_of(kept: &Path) -> PathBuf {
    let mut name = kept.as_os_str().to_owned();
    name.push(".removed");
    PathBuf::from(name)
}

/// `over`'s values that aren't the clip as it was made (`made`), put on `base`, value by value (a
/// list is one value); the list set by hand is left to [`with_since`].
fn overlay(base: &mut Value, over: &Value, made: &Value) {
    if let (Value::Object(b), Value::Object(o), Value::Object(m)) = (&mut *base, over, made) {
        for (k, v) in o.iter().filter(|(k, _)| k.as_str() != BY_HAND) {
            if b.contains_key(k) && m.contains_key(k) {
                overlay(b.get_mut(k).expect("has the key"), v, &m[k]);
            } else if m.get(k) != Some(v) {
                b.insert(k.clone(), v.clone());
            }
        }
    } else if over != made {
        *base = over.clone();
    }
}

/// The removed settings with what the clip was given since on top: every value of `since` that
/// isn't the clip as made, and its paths set by hand with the removed ones.
fn with_since(removed: &Settings, since: &Settings) -> Settings {
    let made = serde_json::to_value(Settings::default()).expect("settings are JSON");
    let mut v = serde_json::to_value(removed).expect("settings are JSON");
    overlay(&mut v, &serde_json::to_value(since).expect("settings are JSON"), &made);
    let mut list = removed.set_by_hand.clone();
    list.extend(since.set_by_hand.iter().cloned());
    v[BY_HAND] = json!(list);
    serde_json::from_value::<Settings>(v).map(Settings::normal).unwrap_or_else(|_| removed.clone())
}

/// A clip name longer than this (in UTF-16 units, as Windows counts) has a shortened settings file
/// name: its first `SHORT_NAME` characters, `~`, and 16 hex digits of the SHA-256 of its path.
pub const LONG_NAME: usize = 200;
pub const SHORT_NAME: usize = 100;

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
    /// The file on disk couldn't be read when the user's change was saved, so the change went on
    /// the last good values the app had (never on the defaults): why it couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mended: Option<String>,
    /// The clip opened with no file, but it had one the app saw (the chat removed it, perhaps
    /// while the clip wasn't open): the last good settings it held, which [`put_back`] writes
    /// again. They stay offered, whatever is written to the clip meanwhile, until the user answers
    /// ([`put_back`] or [`let_go`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<Value>,
}

/// The process's own view of each settings file: what it last read or wrote.
#[derive(Default)]
struct Seen {
    stamp: Option<(u64, SystemTime)>,
    bytes: Option<Vec<u8>>,
    /// The user's values couldn't be put back because another program held the file open: they
    /// stay the base, and the next look (or change) tries again, though the file hasn't changed.
    again: bool,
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

/// Write the file whole or not at all, unless it changed from `was` meanwhile (Err(None) then).
/// A held file is tried again for `held_for`.
fn write_over(file: &Path, bytes: &[u8], was: Option<&[u8]>, held_for: std::time::Duration) -> std::result::Result<(), Option<StudioError>> {
    let dir = file.parent().expect("a settings file has a folder");
    std::fs::create_dir_all(replace::long(dir)).map_err(|e| Some(StudioError::io("Making the clip's settings folder", &e)))?;
    let mut tmp = replace::temp_in(dir).map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    std::io::Write::write_all(&mut tmp, bytes).map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    tmp.as_file().sync_all().map_err(|e| Some(StudioError::io("Saving the clip's settings", &e)))?;
    #[cfg(test)]
    if let Some(meanwhile) = tests::WHILE_WRITING.lock().unwrap().remove(file) {
        meanwhile();
    }
    // The chat may have written since it was read, or writes while a held file is tried again:
    // it's looked at before every try, and a newer write is never replaced.
    replace::persist_within(tmp, file, held_for, || read(file).ok().flatten().as_deref() == was).map_err(|e| match e {
        replace::Fail::Changed => None,
        replace::Fail::Io(e) => Some(replace::error("Saving the clip's settings", &shown(file), &e)),
    })
}

fn remember(seen: &mut HashMap<PathBuf, Seen>, file: &Path, kept: &Path, bytes: Option<Vec<u8>>) {
    if let Some(b) = bytes.as_deref().filter(|b| parse(b).is_ok()) {
        keep_copy(kept, b);
    }
    seen.insert(file.to_path_buf(), Seen { stamp: stamp(file), bytes, again: false });
}

/// What is on disk now, after keeping the user's hand-set values against a write from outside (the
/// chat's) since the app last read or wrote the file. `fresh`: whether there was such a write.
fn absorb(seen: &mut HashMap<PathBuf, Seen>, file: &Path, copy: &Path) -> Result<(Option<Vec<u8>>, ByHand, bool)> {
    for _ in 0..3 {
        let now = read(file)?;
        let Some(known) = seen.get(file) else {
            remember(seen, file, copy, now.clone());
            return Ok((now, ByHand::default(), false));
        };
        if known.bytes == now {
            seen.get_mut(file).expect("known").stamp = stamp(file);
            return Ok((now, ByHand::default(), false));
        }
        let before = known.bytes.clone();
        let (Some(old), Some(new)) = (before.as_deref().and_then(as_json), now.as_deref().and_then(as_json)) else {
            // Nothing to keep against (a first file, one gone, or one that can't be read). A file that
            // can't be read or is gone is never the base: the last good one stays it, so the user's
            // values stay protected through it, and a change goes on them (`set`).
            if now.as_deref().is_none_or(|b| parse(b).is_err()) && before.as_deref().is_some_and(|b| parse(b).is_ok()) {
                seen.get_mut(file).expect("known").stamp = stamp(file);
            } else {
                remember(seen, file, copy, now.clone());
            }
            return Ok((now, ByHand::default(), true));
        };
        let mut new_e = as_edit(&new);
        // A list the chat wrote, even an empty one, is its list; one it left out releases nothing
        // (byhand::keep puts it back). The settings can't tell the two apart; the file can.
        if lists_hand(now.as_deref().unwrap_or_default()) {
            new_e["tracks"][0]["items"][0]["effects"][BY_HAND] = new.get(BY_HAND).cloned().unwrap_or_else(|| json!([]));
        }
        let fits = |e: &Value| serde_json::from_value::<Settings>(from_edit(e)).map(|_| ()).map_err(|e| e.to_string());
        let kept = byhand::keep(&as_edit(&old), &mut new_e, fits);
        if kept.kept.is_empty() && kept.relisted.is_empty() {
            remember(seen, file, copy, now.clone());
            return Ok((now, kept, true));
        }
        let fixed: Settings = serde_json::from_value(from_edit(&new_e)).map_err(|e| StudioError::new("finish", "The clip's settings could not be kept", e.to_string(), "Try again."))?;
        let bytes = to_bytes(&fixed.normal());
        // A put-back already tried for a second (the file held) is tried once a look from then on:
        // the watcher looks twice a second, under the lock every clip's settings share.
        let held_for = if seen.get(file).is_some_and(|k| k.again) { std::time::Duration::ZERO } else { replace::HELD_FOR };
        match write_over(file, &bytes, now.as_deref(), held_for) {
            Ok(()) => {
                remember(seen, file, copy, Some(bytes.clone()));
                return Ok((Some(bytes), kept, true));
            }
            // Written again meanwhile: look at the newer write, from what was known before both.
            Err(None) => continue,
            Err(Some(e)) => {
                let held = e.kind == "held";
                let mut not = kept;
                let why = if held { "another program has it open. Reelwright puts them back once it's let go".to_owned() } else { e.detail };
                for k in std::mem::take(&mut not.kept) {
                    not.not_kept.push(byhand::NotKept { item: k.item, field: k.field, value: k.value, why: format!("Reelwright couldn't write the clip's settings: {why}") });
                }
                if held {
                    // The user's values stay the base, and the next look puts them back. Said the
                    // first time only.
                    let k = seen.get_mut(file).expect("known");
                    k.stamp = stamp(file);
                    let first = !std::mem::replace(&mut k.again, true);
                    return Ok((now, if first { not } else { ByHand::default() }, first));
                }
                remember(seen, file, copy, now.clone());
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
        None => State { settings: None, revision, unreadable: None, by_hand, mended: None, removed: None },
        Some(Ok(s)) => State { settings: serde_json::to_value(s).ok(), revision, unreadable: None, by_hand, mended: None, removed: None },
        Some(Err(why)) => State { settings: None, revision, unreadable: Some(why), by_hand, mended: None, removed: None },
    }
}

/// A clip's settings now (none while it has no file), after keeping the user's values against a
/// write from outside since the app last saw the file.
pub fn load(film: &Path, clip: &str) -> Result<State> {
    let (file, kept) = files(film, clip)?;
    let mut seen = seen_lock();
    let (now, by_hand, _) = absorb(&mut seen, &file, &kept)?;
    // The docks open on what is there: with no file, a change goes on the clip as it was made, not
    // on values from before it was removed (those are kept only while the docks still show them).
    // The last good values the app saw are offered back (0.9.1 forgot them, saying nothing), and
    // set aside until the user answers.
    let offer = offer_of(&kept);
    if now.is_none() {
        remember(&mut seen, &file, &kept, None);
        if let Some(last) = last_kept(&kept) {
            // Removed again before the user answered: what was offered, with what the clip was
            // given since on top.
            let all = match last_kept(&offer) {
                Some(before) => with_since(&before, &last),
                None => last,
            };
            keep_copy(&offer, &to_bytes(&all.normal()));
            if last_kept(&offer).is_some() {
                let _ = std::fs::remove_file(replace::long(&kept));
            }
        }
    }
    let removed = last_kept(&offer).and_then(|s| serde_json::to_value(s).ok());
    Ok(State { removed, ..state(now.as_deref(), by_hand) })
}

/// "Put back": write the settings the chat removed as the clip's file again, the user's list of
/// values set by hand with them. What the clip was given since (by the app, the user or the chat)
/// stays on top of them. Refused when nothing is offered.
pub fn put_back(film: &Path, clip: &str) -> Result<State> {
    let (file, kept) = files(film, clip)?;
    let offer = offer_of(&kept);
    let mut seen = seen_lock();
    for _ in 0..3 {
        let (now, by_hand, _) = absorb(&mut seen, &file, &kept)?;
        // The user's values are still owed to the chat's write (see `set`).
        if seen.get(&file).is_some_and(|k| k.again) {
            return Err(replace::error("Putting the clip's settings back", &shown(&file), &std::io::Error::from_raw_os_error(32)));
        }
        let Some(last) = last_kept(&offer).or_else(|| if now.is_none() { last_kept(&kept) } else { None }) else {
            return Err(StudioError::new("finish", "There are no settings to put back", "Reelwright has no copy of this clip's settings from before they were removed.", "Set the clip again in the docks, or ask the chat."));
        };
        let all = match now.as_deref().map(parse) {
            Some(Ok(since)) => with_since(&last, &since),
            _ => last,
        };
        let bytes = to_bytes(&all.normal());
        if now.as_deref() != Some(bytes.as_slice()) {
            match write_over(&file, &bytes, now.as_deref(), replace::HELD_FOR) {
                Ok(()) => remember(&mut seen, &file, &kept, Some(bytes.clone())),
                Err(None) => continue,
                Err(Some(e)) => return Err(e),
            }
        }
        let _ = std::fs::remove_file(replace::long(&offer));
        return Ok(state(Some(&bytes), by_hand));
    }
    Err(StudioError::new("finish", "The clip's settings kept changing", "The chat kept writing the clip's settings while they were put back.", "Choose Put back again in a moment."))
}

/// "Leave removed": the removed settings go, and aren't offered again.
pub fn let_go(film: &Path, clip: &str) -> Result<()> {
    let (file, kept) = files(film, clip)?;
    let gone = |p: &Path| match std::fs::remove_file(replace::long(p)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(StudioError::io("Forgetting the clip's settings", &e)),
        _ => Ok(()),
    };
    gone(&offer_of(&kept))?;
    // With no file, the kept copy is the removed settings too (the clip wasn't opened since).
    if !replace::long(&file).exists() {
        gone(&kept)?;
    }
    Ok(())
}

/// For the watcher: the clip's settings when someone other than this process (the chat) wrote the
/// file since this process last read or wrote it; None otherwise. The first look only remembers it.
pub fn outside_change(film: &Path, clip: &str) -> Option<State> {
    let (file, kept) = files(film, clip).ok()?;
    let mut seen = seen_lock();
    if seen.get(&file).is_some_and(|k| k.stamp == stamp(&file) && !k.again) {
        return None;
    }
    let (now, by_hand, fresh) = absorb(&mut seen, &file, &kept).ok()?;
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
/// The file's own JSON has a `set_by_hand` list (an empty one included; anything else is no list, K7).
fn lists_hand(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).is_ok_and(|v| v.get(BY_HAND).is_some_and(Value::is_array))
}

/// Write the user's changes (`changes` by dotted path, and paths `add`ed to the list of values set
/// by hand or `drop`ped from it) over the clip's file as it is now. A file that can't be read is
/// never the base, nor are the defaults in its place: the change goes on the last good values the
/// app had, and the reply says so (`mended`). With none, nothing is written unless `whole` says the
/// changes are every value the docks have (then they are the file).
pub fn set(film: &Path, clip: &str, changes: &Map<String, Value>, add: &[String], drop: &[String], whole: bool) -> Result<State> {
    let (file, kept) = files(film, clip)?;
    let mut seen = seen_lock();
    let mut said = ByHand::default();
    for _ in 0..3 {
        let (now, by_hand, _) = absorb(&mut seen, &file, &kept)?;
        // The user's values are still owed to the chat's write (another program holds the file
        // past the retry): a change on that write would make it the base and lose them.
        if seen.get(&file).is_some_and(|k| k.again) {
            return Err(replace::error("Saving the clip's settings", &shown(&file), &std::io::Error::from_raw_os_error(32)));
        }
        said.kept.extend(by_hand.kept);
        said.not_kept.extend(by_hand.not_kept);
        said.released.extend(by_hand.released);
        let mut mended = None;
        let last_good = || seen.get(&file).and_then(|s| s.bytes.as_deref()).and_then(|b| parse(b).ok());
        let mut v = match now.as_deref().map(parse) {
            Some(Ok(s)) => serde_json::to_value(s).expect("settings are JSON"),
            // No file: the clip as it was made, unless the app had a good one that was removed
            // since; then the change goes on that, and the reply says so.
            None => match last_good() {
                Some(s) => {
                    mended = Some("the file was removed".to_owned());
                    serde_json::to_value(s).expect("settings are JSON")
                }
                None => serde_json::to_value(Settings::default()).expect("settings are JSON"),
            },
            Some(Err(why)) => {
                let base = match last_good() {
                    Some(s) => serde_json::to_value(s).expect("settings are JSON"),
                    None if whole => serde_json::to_value(Settings::default()).expect("settings are JSON"),
                    None => {
                        return Err(StudioError::new(
                            "unreadable",
                            "The clip's settings file can't be read",
                            format!("{} isn't settings ({why}), and the app has no earlier copy of it, so nothing was written.", shown(&file)),
                            "Your values are still in the docks; the app writes them all.",
                        ));
                    }
                };
                mended = Some(why);
                base
            }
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
        match write_over(&file, &bytes, now.as_deref(), replace::HELD_FOR) {
            Ok(()) => {
                remember(&mut seen, &file, &kept, Some(bytes.clone()));
                return Ok(State { mended, ..state(Some(&bytes), said) });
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

    /// For a test: something that happens as the app writes a clip's file, after its temporary
    /// file is written and before it replaces the file (the chat taking hold of it, say).
    pub(super) static WHILE_WRITING: LazyLock<Mutex<HashMap<PathBuf, Meanwhile>>> = LazyLock::new(Default::default);
    pub(super) type Meanwhile = Box<dyn FnOnce() + Send>;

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

    /// as-091-finish-removed-closed: the chat removes a clip's file while the clip isn't open (in
    /// this run of the app, or after it was closed and started again): the next open offers the
    /// last good values back, Put back writes them (the user's list with them), and Leave it removed
    /// forgets them. 0.9.1 opened on the clip as made (exposure 0.0) and said nothing.
    #[test]
    fn a_file_the_chat_removes_while_the_clip_is_closed_is_offered_back() {
        for restarted in [false, true] {
            let f = film();
            let (film, clip) = (f.path(), "out/intro.mp4");
            set(film, clip, &map(json!({ "exposure": 0.4, "contrast": 0.2 })), &["exposure".into()], &[], false).unwrap();
            let file = path_of(film, clip).unwrap();
            if restarted {
                seen_lock().remove(&file);
            }
            std::fs::remove_file(&file).unwrap();
            let st = load(film, clip).unwrap();
            assert!(st.settings.is_none(), "restarted {restarted}: the docks open on what is there");
            let r = st.removed.unwrap_or_else(|| panic!("restarted {restarted}: the removed values weren't offered back"));
            assert_eq!((r["exposure"].clone(), r["contrast"].clone(), r[BY_HAND].clone()), (json!(0.4), json!(0.2), json!(["exposure"])));
            let back = put_back(film, clip).unwrap();
            assert_eq!(back.settings.as_ref().map(|s| s["exposure"].clone()), Some(json!(0.4)));
            let v = on_disk(film, clip);
            assert_eq!((v["exposure"].clone(), v["contrast"].clone(), v[BY_HAND].clone()), (json!(0.4), json!(0.2), json!(["exposure"])), "restarted {restarted}");
            // A file there again is nothing to put back; one the user leaves removed isn't offered again.
            assert!(put_back(film, clip).is_err());
            std::fs::remove_file(&file).unwrap();
            assert!(load(film, clip).unwrap().removed.is_some());
            let_go(film, clip).unwrap();
            assert!(load(film, clip).unwrap().removed.is_none(), "restarted {restarted}: offered again after Leave it removed");
            assert!(put_back(film, clip).is_err());
        }
    }

    /// The offer waits for the user's answer: what the app writes on its own as the clip opens (the
    /// log footage its camera file names) or the user sets before answering neither loses the
    /// removed values nor takes the question away, in this run or after a restart; Put back then
    /// writes them with what was set since on top; and a second removal before the answer still
    /// offers them all.
    #[test]
    fn the_removed_values_stay_offered_until_the_user_answers() {
        let forget = |file: &Path| {
            seen_lock().remove(file);
        };
        for restarted in [false, true] {
            let f = film();
            let (film, clip) = (f.path(), "out/intro.mp4");
            set(film, clip, &map(json!({ "exposure": 0.4, "contrast": 0.2, "audio.cleanup": 0.5 })), &["exposure".into()], &[], false).unwrap();
            let file = path_of(film, clip).unwrap();
            std::fs::remove_file(&file).unwrap();
            assert!(load(film, clip).unwrap().removed.is_some());
            // The app sets the clip's log footage as it opens, and the user tries a slider.
            set(film, clip, &map(json!({ "log": "slog3_cine" })), &[], &[], false).unwrap();
            set(film, clip, &map(json!({ "saturation": 0.3, "audio.low_db": 2.0 })), &["saturation".into()], &[], false).unwrap();
            if restarted {
                forget(&file);
            }
            let st = load(film, clip).unwrap();
            assert_eq!(st.settings.as_ref().map(|s| (s["saturation"].clone(), s["exposure"].clone())), Some((json!(0.3), json!(0.0))), "restarted {restarted}: the docks show what is there");
            let r = st.removed.unwrap_or_else(|| panic!("restarted {restarted}: a write before the answer took the offer away"));
            assert_eq!((r["exposure"].clone(), r["contrast"].clone(), r["audio"]["cleanup"].clone()), (json!(0.4), json!(0.2), json!(0.5)), "restarted {restarted}: the removed values were lost");
            // Removed again before the answer: everything is still offered.
            std::fs::remove_file(&file).unwrap();
            if restarted {
                forget(&file);
            }
            let r = load(film, clip).unwrap().removed.expect("offered after the second removal");
            assert_eq!((r["exposure"].clone(), r["saturation"].clone(), r["log"].clone()), (json!(0.4), json!(0.3), json!("slog3_cine")), "restarted {restarted}");
            // The user sets one more value, then Put back: the removed values, with it on top.
            set(film, clip, &map(json!({ "warmth": -0.1 })), &["warmth".into()], &[], false).unwrap();
            let back = put_back(film, clip).unwrap();
            let v = on_disk(film, clip);
            assert_eq!(back.settings.as_ref(), Some(&v), "restarted {restarted}");
            assert_eq!(
                (v["exposure"].clone(), v["contrast"].clone(), v["saturation"].clone(), v["warmth"].clone(), v["log"].clone(), v["audio"]["cleanup"].clone(), v["audio"]["low_db"].clone()),
                (json!(0.4), json!(0.2), json!(0.3), json!(-0.1), json!("slog3_cine"), json!(0.5), json!(2.0)),
                "restarted {restarted}"
            );
            assert_eq!(v[BY_HAND], json!(["exposure", "saturation", "warmth"]), "restarted {restarted}");
            // Answered: not offered again while the clip has its file.
            assert!(load(film, clip).unwrap().removed.is_none(), "restarted {restarted}: offered again after Put back");
            // Leave removed with the clip written since: the offer goes, the clip's file stays.
            std::fs::remove_file(&file).unwrap();
            assert!(load(film, clip).unwrap().removed.is_some());
            set(film, clip, &map(json!({ "contrast": 0.1 })), &[], &[], false).unwrap();
            let_go(film, clip).unwrap();
            let st = load(film, clip).unwrap();
            assert!(st.removed.is_none() && st.settings.is_some_and(|s| s["contrast"] == json!(0.1)), "restarted {restarted}");
        }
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
        let s = set(f, clip, &map(json!({ "exposure": 0.4, "audio.cleanup": 0.6, "start": 1.5 })), &["audio.cleanup".into(), "exposure".into()], &[], false).unwrap();
        let v = on_disk(f, clip);
        assert_eq!(s.settings.as_ref(), Some(&v));
        assert_eq!((v["exposure"].clone(), v["audio"]["cleanup"].clone(), v["start"].clone()), (json!(0.4), json!(0.6), json!(1.5)));
        assert_eq!(v[BY_HAND], json!(["audio.cleanup", "exposure"]));
        // Let the AI set it: off the list, the value stays.
        set(f, clip, &Map::new(), &[], &["exposure".into()], false).unwrap();
        assert_eq!((on_disk(f, clip)["exposure"].clone(), on_disk(f, clip)[BY_HAND].clone()), (json!(0.4), json!(["audio.cleanup"])));
        // Its own write is not an outside change.
        assert_eq!(outside_change(f, clip), None);
        assert!(set(f, clip, &map(json!({ "format": "gif" })), &[], &[], false).is_err(), "a value the setting doesn't take");
        assert!(set(f, clip, &map(json!({ "set_by_hand": [] })), &[], &[], false).is_err(), "the list is changed by add and drop");
    }

    /// The rule on Finish: the chat sets a value, the user overrides it, and the override survives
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
        set(f, clip, &map(json!({ "exposure": -0.2, "mute": true })), &["exposure".into(), "item.muted".into()], &[], false).unwrap();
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

    /// A chat's short file (only the keys it set, no `set_by_hand`) releases nothing: the user's
    /// values stay and the list is written back. Only a list it writes without a path releases it.
    #[test]
    fn a_short_chat_write_without_the_list_keeps_every_pin() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "contrast": 0.3, "audio.cleanup": 0.7, "mute": true })), &["audio.cleanup".into(), "contrast".into(), "item.muted".into()], &[], false).unwrap();
        chat_writes(f, clip, json!({ "exposure": 0.6 }));
        let r = outside_change(f, clip).expect("seen");
        let v = on_disk(f, clip);
        assert_eq!((v["exposure"].clone(), v["contrast"].clone(), v["audio"]["cleanup"].clone(), v["mute"].clone()), (json!(0.6), json!(0.3), json!(0.7), json!(true)), "a pin fell to its default");
        assert_eq!(v[BY_HAND], json!(["audio.cleanup", "contrast", "item.muted"]), "the list wasn't written back");
        assert!(r.by_hand.released.is_empty(), "released by leaving the list out: {:?}", r.by_hand.released);
        assert_eq!(r.by_hand.kept.len(), 3);
        // Even with no value changed, a write that leaves the list out gets it back.
        chat_writes(f, clip, { let mut c = on_disk(f, clip); c.as_object_mut().unwrap().remove(BY_HAND); c });
        outside_change(f, clip).expect("seen");
        assert_eq!(on_disk(f, clip)[BY_HAND], json!(["audio.cleanup", "contrast", "item.muted"]));
        // The user asked the chat: it writes the list without the path, and that path is the chat's.
        chat_writes(f, clip, json!({ "contrast": 0.0, "audio": { "cleanup": 0.7 }, "mute": true, "set_by_hand": ["audio.cleanup", "item.muted"] }));
        let r = outside_change(f, clip).expect("seen");
        assert_eq!((on_disk(f, clip)["contrast"].clone(), r.by_hand.released.len()), (json!(0.0), 1));
        // An empty list it writes is its list too.
        chat_writes(f, clip, json!({ "audio": { "cleanup": 0.7 }, "mute": true, "set_by_hand": [] }));
        let r = outside_change(f, clip).expect("seen");
        assert_eq!((r.by_hand.released.len(), r.by_hand.kept.len(), on_disk(f, clip)[BY_HAND].clone()), (2, 0, json!([])));
    }

    /// 0.9.0 review: a clip name of 251 characters made a file name past 255, and a settings path
    /// past 260 characters failed as "not there any more". Both are saved and read now.
    #[test]
    fn a_clip_with_a_very_long_name_or_path_has_a_settings_file() {
        let d = film();
        let f = d.path();
        let clip = format!("out/{}.mp4", "n".repeat(247));
        let p = path_of(f, &clip).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.len() <= 255 && name.starts_with(&"n".repeat(100)) && name.contains('~') && name.ends_with(".json"), "{name}");
        assert!(p.parent().unwrap().ends_with("edit/finish/out"));
        assert_ne!(p, path_of(f, &format!("out/{}x.mp4", "n".repeat(246))).unwrap(), "two long names share a file");
        assert_eq!(path_of(f, "out/intro.mp4").unwrap().file_name().unwrap(), "intro.mp4.json");
        set(f, &clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).expect("a long name is saved");
        assert_eq!(load(f, &clip).unwrap().settings.unwrap()["exposure"], json!(0.4));
        let mut deep = String::from("assets");
        while f.join(DIR).join(&deep).as_os_str().len() < 270 {
            deep.push_str("/a-folder-with-a-long-name");
        }
        let clip = format!("{deep}/clip.mov");
        assert!(path_of(f, &clip).unwrap().as_os_str().len() > 261);
        set(f, &clip, &map(json!({ "warmth": 0.2 })), &["warmth".into()], &[], false).expect("a long path is saved");
        assert_eq!(load(f, &clip).unwrap().settings.unwrap()["warmth"], json!(0.2));
    }

    /// 0.9.0 review: the chat holding the file open (a reader that doesn't let it be replaced) made
    /// the user's change fail as "could not use a folder", with no second try.
    #[cfg(windows)]
    #[test]
    fn a_settings_file_held_open_is_saved_once_let_go_and_said_plainly_if_not() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
        let file = path_of(f, clip).unwrap();
        let held = crate::replace::tests::hold(&file);
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        set(f, clip, &map(json!({ "warmth": 0.2 })), &["warmth".into()], &[], false).expect("saved once let go");
        release.join().unwrap();
        assert_eq!((on_disk(f, clip)["warmth"].clone(), on_disk(f, clip)["exposure"].clone()), (json!(0.2), json!(0.4)));
        let _held = crate::replace::tests::hold(&file);
        let e = set(f, clip, &map(json!({ "contrast": 0.1 })), &[], &[], false).unwrap_err();
        assert_eq!(e.kind, "held", "{e:?}");
        assert!(!e.title.contains("folder") && e.detail.contains("edit/finish/out/intro.mp4.json"), "{e:?}");
    }

    /// 0.9.0 review M1 (H2): the user's change is tried again while the chat holds the file, and
    /// the chat writes it 300 ms in (as Python's open "r+" or a .NET writer does), then lets go. Its
    /// write stays, and the user's change goes on it.
    #[cfg(windows)]
    #[test]
    fn a_chat_write_during_a_held_change_is_never_replaced() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
        let mut chat = on_disk(f, clip);
        chat["contrast"] = json!(0.77);
        let (file, bytes) = (path_of(f, clip).unwrap(), serde_json::to_vec_pretty(&chat).unwrap());
        let writer = std::sync::Arc::new(Mutex::new(None));
        let w = writer.clone();
        // It takes hold of the file as the app's copy is written, and writes 300 ms into the retries.
        let hold_at = file.clone();
        WHILE_WRITING.lock().unwrap().insert(file, Box::new(move || *w.lock().unwrap() = Some(crate::replace::tests::write_while_holding(&hold_at, bytes, std::time::Duration::from_millis(300)))));
        let r = set(f, clip, &map(json!({ "warmth": 0.2 })), &["warmth".into()], &[], false);
        writer.lock().unwrap().take().expect("the app wrote its copy").join().unwrap();
        r.expect("saved on the chat's write");
        let v = on_disk(f, clip);
        assert_eq!((v["contrast"].clone(), v["warmth"].clone(), v["exposure"].clone()), (json!(0.77), json!(0.2), json!(0.4)), "the chat's write was replaced");
    }

    /// S1: a put-back the chat's open file blocks is said once and tried again: by the next look
    /// once it's let go, or by the user's next change before that. A change while it's still held
    /// is refused, not made on the chat's write.
    #[cfg(windows)]
    #[test]
    fn a_held_put_back_is_tried_again_once_let_go() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        let file = path_of(f, clip).unwrap();
        for next_is_a_change in [false, true] {
            set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
            chat_writes(f, clip, json!({ "exposure": 0.9, "set_by_hand": ["exposure"] }));
            let held = crate::replace::tests::hold(&file);
            let s = outside_change(f, clip).expect("said");
            let [nk] = s.by_hand.not_kept.as_slice() else { panic!("{:?}", s.by_hand) };
            assert!(nk.why.contains("puts them back once it's let go"), "{}", nk.why);
            assert!(outside_change(f, clip).is_none(), "said again while still held");
            let e = set(f, clip, &map(json!({ "warmth": 0.1 })), &[], &[], false).unwrap_err();
            assert_eq!(e.kind, "held");
            assert_eq!(on_disk(f, clip)["exposure"], json!(0.9));
            drop(held);
            if next_is_a_change {
                set(f, clip, &map(json!({ "contrast": 0.2 })), &[], &[], false).unwrap();
                assert_eq!(on_disk(f, clip)["contrast"], json!(0.2));
            } else {
                let s = outside_change(f, clip).expect("tried again");
                assert_eq!(s.by_hand.kept.iter().map(|k| k.field.as_str()).collect::<Vec<_>>(), ["exposure"]);
            }
            assert_eq!(on_disk(f, clip)["exposure"], json!(0.4), "next is a change: {next_is_a_change}");
            assert!(outside_change(f, clip).is_none());
        }
    }

    /// 0.9.0 review W1: a put-back already tried for a second while the chat holds the file is
    /// tried once by each later look (the watcher's, twice a second), and the user's change while
    /// it's still held is refused at once, not after a second with the lock every clip's settings
    /// share held. The quickest of five is measured, so a busy test run can't decide it alone.
    #[cfg(windows)]
    #[test]
    fn a_held_put_back_is_tried_once_by_each_later_look() {
        use std::time::{Duration, Instant};
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        let file = path_of(f, clip).unwrap();
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
        chat_writes(f, clip, json!({ "exposure": 0.9, "set_by_hand": ["exposure"] }));
        let held = crate::replace::tests::hold(&file);
        let t0 = Instant::now();
        outside_change(f, clip).expect("said");
        assert!(t0.elapsed() >= Duration::from_millis(900), "the first look tried for {:?}, not a second", t0.elapsed());
        let quickest = |what: &str, look: &dyn Fn()| {
            let q = (0..5)
                .map(|_| {
                    let t = Instant::now();
                    look();
                    t.elapsed()
                })
                .min()
                .unwrap();
            assert!(q < Duration::from_millis(300), "{what} while it's still held took {q:?}");
        };
        quickest("a look", &|| assert!(outside_change(f, clip).is_none(), "said again while still held"));
        quickest("the user's change", &|| assert_eq!(set(f, clip, &map(json!({ "warmth": 0.1 })), &[], &[], false).unwrap_err().kind, "held"));
        drop(held);
        let s = outside_change(f, clip).expect("tried again once let go");
        assert_eq!(s.by_hand.kept.iter().map(|k| k.field.as_str()).collect::<Vec<_>>(), ["exposure"]);
        assert_eq!(on_disk(f, clip)["exposure"], json!(0.4));
    }

    /// K7: a `set_by_hand` that isn't a list (null, a string) is no list: the file reads, nothing
    /// is released, and the user's values and list go back.
    #[test]
    fn a_list_that_isnt_a_list_releases_nothing() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
        for odd in [Value::Null, json!("exposure")] {
            chat_writes(f, clip, json!({ "exposure": 0.9, "contrast": 0.2, "set_by_hand": odd }));
            let r = outside_change(f, clip).expect("seen");
            assert_eq!(r.unreadable, None, "{odd}");
            assert!(r.by_hand.released.is_empty(), "{odd}: {:?}", r.by_hand.released);
            let v = on_disk(f, clip);
            assert_eq!((v["exposure"].clone(), v["contrast"].clone(), v[BY_HAND].clone()), (json!(0.4), json!(0.2), json!(["exposure"])), "{odd}");
        }
    }

    /// The review's case: the user set exposure 0.4 and warmth 0.2; the chat writes only
    /// {"contrast":0.2}. Both of the user's values stay, and so does the list.
    #[test]
    fn the_chats_contrast_only_file_keeps_the_users_exposure_and_warmth() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4, "warmth": 0.2 })), &["exposure".into(), "warmth".into()], &[], false).unwrap();
        chat_writes(f, clip, json!({ "contrast": 0.2 }));
        let r = outside_change(f, clip).expect("seen");
        let v = on_disk(f, clip);
        assert_eq!((v["exposure"].clone(), v["warmth"].clone(), v["contrast"].clone(), v[BY_HAND].clone()), (json!(0.4), json!(0.2), json!(0.2), json!(["exposure", "warmth"])));
        assert!(r.by_hand.released.is_empty(), "{:?}", r.by_hand.released);
    }

    /// A dock change saved while the chat's broken file is on disk (before the watcher saw it) goes
    /// on the last good values, never the defaults; with none known, nothing is written unless the
    /// docks send every value.
    #[test]
    fn a_change_over_a_file_that_cant_be_read_keeps_the_last_good_values() {
        let d = film();
        let (f, clip) = (d.path(), "out/intro.mp4");
        set(f, clip, &map(json!({ "contrast": 0.3, "exposure": 0.2, "format": "prores_hq" })), &["contrast".into(), "format".into()], &[], false).unwrap();
        chat_writes(f, clip, json!("not settings"));
        let s = set(f, clip, &map(json!({ "saturation": 0.5 })), &["saturation".into()], &[], false).unwrap();
        let v = on_disk(f, clip);
        assert_eq!((v["contrast"].clone(), v["exposure"].clone(), v["format"].clone(), v["saturation"].clone()), (json!(0.3), json!(0.2), json!("prores_hq"), json!(0.5)), "the other values fell to their defaults");
        assert_eq!(v[BY_HAND], json!(["contrast", "format", "saturation"]));
        assert!(s.mended.is_some(), "the reply doesn't say the file couldn't be read");
        // A broken file the app never saw good: nothing is written from the defaults.
        let other = "out/other.mp4";
        chat_writes(f, other, json!("not settings"));
        let before = std::fs::read(path_of(f, other).unwrap()).unwrap();
        let e = set(f, other, &map(json!({ "saturation": 0.5 })), &["saturation".into()], &[], false).unwrap_err();
        assert_eq!(e.kind, "unreadable");
        assert_eq!(std::fs::read(path_of(f, other).unwrap()).unwrap(), before, "written from the defaults");
        // A good file the chat removed: the next change goes on the last good values too.
        std::fs::remove_file(path_of(f, clip).unwrap()).unwrap();
        assert!(outside_change(f, clip).is_some_and(|r| r.settings.is_none()), "the removal is seen");
        let s = set(f, clip, &map(json!({ "warmth": 0.1 })), &[], &[], false).unwrap();
        let v = on_disk(f, clip);
        assert_eq!((v["contrast"].clone(), v["saturation"].clone(), v["warmth"].clone()), (json!(0.3), json!(0.5), json!(0.1)), "a removed file reset the rest");
        assert!(s.mended.is_some());
        // Opened again with no file, the docks show the clip as made: a change goes on that.
        std::fs::remove_file(path_of(f, clip).unwrap()).unwrap();
        assert!(load(f, clip).unwrap().settings.is_none());
        let s = set(f, clip, &map(json!({ "warmth": 0.1 })), &[], &[], false).unwrap();
        assert_eq!((on_disk(f, clip)["contrast"].clone(), s.mended), (json!(0.0), None));
        // The docks then send every value they have: that's the file.
        let s = set(f, other, &map(json!({ "saturation": 0.5, "exposure": 0.1 })), &["saturation".into()], &[], true).unwrap();
        assert_eq!((on_disk(f, other)["saturation"].clone(), s.mended.is_some()), (json!(0.5), true));
    }

    #[test]
    fn a_change_the_dock_makes_right_after_the_chats_write_keeps_both() {
        let d = film();
        let (f, clip) = (d.path(), "assets/A.mov");
        set(f, clip, &map(json!({ "warmth": 0.2 })), &["warmth".into()], &[], false).unwrap();
        let mut chat = on_disk(f, clip);
        chat["warmth"] = json!(-0.5);
        chat["saturation"] = json!(0.3);
        chat_writes(f, clip, chat);
        // The watcher hasn't looked yet; the dock's next change goes over the chat's write.
        let s = set(f, clip, &map(json!({ "gain_db": -3 })), &["gain_db".into()], &[], false).unwrap();
        let v = on_disk(f, clip);
        assert_eq!((v["warmth"].clone(), v["saturation"].clone(), v["gain_db"].clone()), (json!(0.2), json!(0.3), json!(-3.0)));
        assert_eq!(s.by_hand.kept.len(), 1, "the kept Warmth is said with the dock's change");
        assert_eq!(outside_change(f, clip), None);
    }

    #[test]
    fn a_file_the_chat_broke_is_said_and_the_users_values_stay_protected() {
        let d = film();
        let (f, clip) = (d.path(), "out/a.mp4");
        set(f, clip, &map(json!({ "exposure": 0.4 })), &["exposure".into()], &[], false).unwrap();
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
