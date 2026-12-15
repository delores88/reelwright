//! The edit timeline (0.7.0, docs/TIMELINE.md): a film's multi-track edit in
//! `edit/timeline.json`, edited by the film's chat (plain JSON) and by the Studio (these
//! functions). A save carries the revision it started from (the file's SHA-256) and is refused
//! when the file changed since; every save first copies the previous file to
//! `edit/.versions/timeline-<n>.json`, which Undo walks back through.
//!
//! - [`render`]: one ffmpeg filter graph for the whole edit, encoded like Finish.
//! - [`interchange`]: OpenTimelineIO, FCPXML 1.10, Premiere's FCP7 XML and CMX 3600 EDL.
//! - [`byhand`]: the values the user set by hand, which a write from the chat doesn't change unasked.
//!
//! Unknown keys anywhere in the file (and unknown item kinds) are kept as they are, so a newer
//! Reelwright's or the chat's additions survive a save from this one.
use crate::{Result, StudioError};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

pub mod byhand;
pub mod describe;
pub mod interchange;
pub mod made;
pub mod render;
pub mod short;
mod xml;

/// The edit, relative to the film folder.
pub const FILE: &str = "edit/timeline.json";
/// Earlier saves, `timeline-<n>.json`, newest highest.
pub const VERSIONS: &str = "edit/.versions";
/// How many earlier saves are kept.
const KEEP_VERSIONS: usize = 300;

fn one() -> u32 {
    1
}
fn thirty() -> f64 {
    30.0
}
fn width() -> u32 {
    1920
}
fn height() -> u32 {
    1080
}
fn rate48k() -> u32 {
    48000
}
fn unit() -> f64 {
    1.0
}

/// A film's edit, format version 1.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Timeline {
    #[serde(default = "one")]
    pub version: u32,
    /// Frames per second; 29.97, 23.976 and 59.94 mean the NTSC rates (30000/1001 ...).
    #[serde(default = "thirty")]
    pub fps: f64,
    #[serde(default = "width")]
    pub width: u32,
    #[serde(default = "height")]
    pub height: u32,
    #[serde(default = "rate48k")]
    pub sample_rate: u32,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            version: 1,
            fps: 30.0,
            width: 1920,
            height: 1080,
            sample_rate: 48000,
            tracks: vec![Track::new("V1", TrackKind::Video), Track::new("A1", TrackKind::Audio)],
            markers: Vec::new(),
            extra: Map::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub kind: TrackKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Track {
    pub fn new(id: &str, kind: TrackKind) -> Track {
        Track { id: id.into(), kind, name: id.into(), muted: false, locked: false, items: Vec::new(), extra: Map::new() }
    }
}

/// A piece of footage or sound: source times `in`..`out`, placed at `at` on the timeline.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Clip {
    pub id: String,
    pub source: String,
    #[serde(rename = "in")]
    pub src_in: f64,
    pub out: f64,
    pub at: f64,
    #[serde(default = "unit")]
    pub speed: f64,
    #[serde(default)]
    pub volume_db: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub transition_in: Option<Transition>,
    /// Finish's `Edits` names (exposure, contrast, saturation, warmth, log, gain_db, fade_in,
    /// fade_out, loudness) plus whatever later modules add; unknown keys are kept.
    #[serde(default)]
    pub effects: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Clip {
    /// Its length on the timeline.
    pub fn duration(&self) -> f64 {
        (self.out - self.src_in) / self.speed
    }
    /// Where a video clip's picture sits, as a picture's does: `x`, `y` (its top left), `w`, `h`
    /// in the edit's pixels (0.9.0; a camera over a screen recording). None, the usual, fills
    /// the frame. A box with a size that isn't a number above 0 is none.
    pub fn frame(&self) -> Option<(f64, f64, f64, f64)> {
        let n = |k: &str| self.extra.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
        let (w, h) = (n("w")?, n("h")?);
        (w > 0.0 && h > 0.0).then(|| (n("x").unwrap_or(0.0), n("y").unwrap_or(0.0), w, h))
    }
    /// The part of the source picture a video clip shows (0.9.2): `crop` holds `x`, `y`, `w`,
    /// `h` as fractions of the source picture (0..1 from its top left), so a portrait short keeps
    /// one window on a wide source. None, the usual, shows all of it; a window that isn't inside
    /// the picture or has no size is none.
    pub fn crop(&self) -> Option<(f64, f64, f64, f64)> {
        let c = self.extra.get("crop")?;
        let n = |k: &str, d: f64| c.get(k).map_or(Some(d), |v| v.as_f64().filter(|v| v.is_finite()));
        let (x, y, w, h) = (n("x", 0.0)?, n("y", 0.0)?, n("w", 1.0)?, n("h", 1.0)?);
        let fits = x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= 1.0 + 1e-6 && y + h <= 1.0 + 1e-6;
        (fits && (w < 1.0 - 1e-6 || h < 1.0 - 1e-6)).then_some((x, y, w.min(1.0 - x), h.min(1.0 - y)))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Transition {
    /// "dissolve" (the default and the one every other editor reads), or one of ffmpeg's xfade names.
    #[serde(rename = "type", default = "dissolve")]
    pub kind: String,
    pub duration: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn dissolve() -> String {
    "dissolve".into()
}

impl Transition {
    pub fn dissolve(duration: f64) -> Transition {
        Transition { kind: dissolve(), duration, extra: Map::new() }
    }
}

/// Text over the picture, drawn the way Finish's Layers draws it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Title {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub sub: String,
    /// "lower" (a name title), "title" or "text".
    #[serde(default = "title_style")]
    pub style: String,
    /// The 9-grid position: t/m/b then l/c/r.
    #[serde(default = "bottom_centre")]
    pub pos: String,
    pub at: f64,
    pub duration: f64,
    /// "none", "fade" or "slide".
    #[serde(default = "fade")]
    pub anim: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn title_style() -> String {
    "title".into()
}
fn bottom_centre() -> String {
    "bc".into()
}
fn fade() -> String {
    "fade".into()
}

/// A still (logo, photo, watermark) at `x`, `y`, `w` x `h` timeline pixels.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Image {
    pub id: String,
    pub source: String,
    pub at: f64,
    pub duration: f64,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default = "unit")]
    pub opacity: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Marker {
    pub at: f64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One thing on a track. An item of a kind this version doesn't know is kept as it was.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Clip(Clip),
    Title(Title),
    Image(Image),
    Other(Value),
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Tagged<'a> {
    Clip(&'a Clip),
    Title(&'a Title),
    Image(&'a Image),
}

impl Serialize for Item {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Item::Clip(c) => Tagged::Clip(c).serialize(s),
            Item::Title(t) => Tagged::Title(t).serialize(s),
            Item::Image(i) => Tagged::Image(i).serialize(s),
            Item::Other(v) => {
                if !v.is_object() {
                    return Err(S::Error::custom("a timeline item must be an object"));
                }
                v.serialize(s)
            }
        }
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let mut v = Value::deserialize(d)?;
        let Some(obj) = v.as_object_mut() else { return Err(D::Error::custom("a timeline item must be an object")) };
        let kind = obj.get("kind").and_then(Value::as_str).map(str::to_owned);
        let id = obj.get("id").and_then(Value::as_str).unwrap_or("?").to_owned();
        let known = matches!(kind.as_deref(), Some("clip" | "title" | "image"));
        if known {
            obj.remove("kind");
        }
        let named = |e: serde_json::Error| D::Error::custom(format!("item {id}: {e}"));
        match kind.as_deref() {
            Some("clip") => serde_json::from_value(v).map(Item::Clip).map_err(named),
            Some("title") => serde_json::from_value(v).map(Item::Title).map_err(named),
            Some("image") => serde_json::from_value(v).map(Item::Image).map_err(named),
            _ => Ok(Item::Other(v)),
        }
    }
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Clip(c) => &c.id,
            Item::Title(t) => &t.id,
            Item::Image(i) => &i.id,
            Item::Other(v) => v.get("id").and_then(Value::as_str).unwrap_or(""),
        }
    }
    /// Where it starts on the timeline (an unknown item: its `at`, or 0).
    pub fn at(&self) -> f64 {
        match self {
            Item::Clip(c) => c.at,
            Item::Title(t) => t.at,
            Item::Image(i) => i.at,
            Item::Other(v) => v.get("at").and_then(Value::as_f64).unwrap_or(0.0),
        }
    }
    /// How long it lasts on the timeline.
    pub fn duration(&self) -> f64 {
        match self {
            Item::Clip(c) => c.duration(),
            Item::Title(t) => t.duration,
            Item::Image(i) => i.duration,
            Item::Other(v) => v.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
        }
    }
    pub fn end(&self) -> f64 {
        self.at() + self.duration()
    }
}

impl Timeline {
    /// The frame rate as a ratio (29.97 is 30000/1001).
    pub fn rate(&self) -> Rate {
        Rate::of(self.fps)
    }
    /// Where the last item ends.
    pub fn duration(&self) -> f64 {
        self.tracks.iter().flat_map(|t| t.items.iter()).map(Item::end).fold(0.0, f64::max)
    }
    pub fn find(&self, id: &str) -> Option<&Item> {
        self.tracks.iter().flat_map(|t| t.items.iter()).find(|i| i.id() == id)
    }
}

/// A frame rate as a ratio of whole numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

impl Rate {
    /// 29.97 is 30000/1001, 23.976 is 24000/1001, 59.94 is 60000/1001; whole rates are n/1.
    /// A rate within 0.006 of an NTSC rate is that rate: ffmpeg prints rates to two decimals
    /// (23.976 as 23.98, 47.952 as 47.95), at most 0.005 away.
    pub fn of(fps: f64) -> Rate {
        if !fps.is_finite() || fps <= 0.0 {
            return Rate { num: 30, den: 1 };
        }
        if (fps - fps.round()).abs() < 1e-6 {
            return Rate { num: fps.round() as u32, den: 1 };
        }
        let n = (fps * 1.001).round();
        if n >= 1.0 && (fps - n * 1000.0 / 1001.0).abs() < 0.006 {
            return Rate { num: n as u32 * 1000, den: 1001 };
        }
        let (num, den) = ((fps * 1000.0).round() as u64, 1000u64);
        let g = gcd(num, den).max(1);
        Rate { num: (num / g) as u32, den: (den / g) as u32 }
    }
    pub fn fps(self) -> f64 {
        self.num as f64 / self.den as f64
    }
    /// How the file writes it: 29.97, 23.976, 59.94, 30.
    pub fn label(self) -> f64 {
        if self.den == 1001 {
            ((self.num as f64 / 1001.0) * 1000.0).round() / 1000.0
        } else {
            self.fps()
        }
    }
    /// The nearest frame to a time.
    pub fn frames(self, seconds: f64) -> i64 {
        (seconds * self.num as f64 / self.den as f64).round() as i64
    }
    /// A frame's time.
    pub fn seconds(self, frames: i64) -> f64 {
        frames as f64 * self.den as f64 / self.num as f64
    }
    /// A time snapped to the nearest frame.
    pub fn snap(self, seconds: f64) -> f64 {
        self.seconds(self.frames(seconds))
    }
    /// The whole-number rate timecode counts in (30 for 29.97).
    pub fn timebase(self) -> u32 {
        (self.num as f64 / self.den as f64).round() as u32
    }
    pub fn ntsc(self) -> bool {
        self.den == 1001
    }
}

fn invalid(detail: impl Into<String>) -> StudioError {
    StudioError::new("timeline", "The edit can't be used as it is", detail, "Fix that part of the edit, then try again.")
}

fn stale() -> StudioError {
    StudioError::new(
        "stale",
        "The edit changed since you opened it",
        "The film's chat, or another window, saved the edit after you opened it. Your change was not saved.",
        "The edit reloads with their change; make yours again.",
    )
}

/// A source path the edit may name: relative inside the film (no `..`), or a whole path.
pub fn source_ok(source: &str) -> bool {
    let p = Path::new(source);
    !source.trim().is_empty()
        && !source.chars().any(char::is_control)
        && (p.is_absolute() || p.components().all(|c| matches!(c, Component::Normal(_))))
}

/// Check what an editor can't make sense of: numbers, ids, sources, and items that overlap on a
/// track outside a transition.
pub fn validate(t: &Timeline) -> Result<()> {
    check(t, false)
}

/// [`validate`], its reasons naming items and tracks as the docks show them, for a note in a dock:
/// a clip or picture by its file's name and a title by its text, each with where it starts on the
/// edit in the Edit dock's timecode; a track by its name. validate's own name them by id, for the chat.
pub fn validate_in_dock_words(t: &Timeline) -> Result<()> {
    check(t, true)
}

/// An item as the Edit dock shows it: "B.mov at 00:00:03:00", "“Welcome” at 00:00:01:00".
fn dock_name(item: &Item, rate: Rate) -> String {
    let file = |source: &str| Path::new(source).file_name().map_or_else(|| source.to_owned(), |n| n.to_string_lossy().into_owned());
    let name = match item {
        Item::Clip(c) => file(&c.source),
        Item::Image(x) => file(&x.source),
        Item::Title(x) if !x.text.trim().is_empty() => format!("“{}”", x.text.trim()),
        Item::Title(_) => "a title".to_owned(),
        Item::Other(_) => return item.id().to_owned(),
    };
    format!("{name} at {}", interchange::timecode(rate.frames(item.at()), rate))
}

fn check(t: &Timeline, docks: bool) -> Result<()> {
    if t.version != 1 {
        return Err(StudioError::new(
            "timeline",
            "This edit was made by a newer Reelwright",
            format!("The edit is format version {}; this Reelwright reads version 1.", t.version),
            "Update Reelwright, then open the film again.",
        ));
    }
    if !(t.fps.is_finite() && (1.0..=240.0).contains(&t.fps)) {
        return Err(invalid(format!("The frame rate {} is not one Reelwright can use (1 to 240).", t.fps)));
    }
    if !(16..=8192).contains(&t.width) || !(16..=8192).contains(&t.height) {
        return Err(invalid(format!("The picture size {}x{} is not one Reelwright can use.", t.width, t.height)));
    }
    if !(8000..=192_000).contains(&t.sample_rate) {
        return Err(invalid(format!("The sample rate {} is not one Reelwright can use.", t.sample_rate)));
    }
    let rate = t.rate();
    let frame = rate.seconds(1);
    let called = |item: &Item| if docks { dock_name(item, rate) } else { item.id().to_owned() };
    let mut tracks = std::collections::HashSet::new();
    let mut items = std::collections::HashSet::new();
    for track in &t.tracks {
        if track.id.trim().is_empty() || !tracks.insert(track.id.as_str()) {
            return Err(invalid(format!("Two tracks are called \"{}\"; each needs its own id.", track.id)));
        }
        for item in &track.items {
            let id = item.id();
            if id.trim().is_empty() || !items.insert(id) {
                return Err(invalid(format!("Two items are called \"{id}\"; each needs its own id.")));
            }
            let finite = |v: f64| v.is_finite();
            let name = || called(item);
            match item {
                Item::Clip(c) => {
                    if ![c.src_in, c.out, c.at, c.speed, c.volume_db].into_iter().all(finite) || c.src_in < 0.0 || c.at < 0.0 {
                        return Err(invalid(format!("Clip {} has a time that isn't a number of seconds from 0.", name())));
                    }
                    if c.out - c.src_in < frame * 0.5 {
                        return Err(invalid(format!("Clip {} ends before it starts: its out must be after its in.", name())));
                    }
                    if !(0.05..=20.0).contains(&c.speed) {
                        return Err(invalid(format!("Clip {} plays at {}x; speed runs from 0.05 to 20.", name(), c.speed)));
                    }
                    if !source_ok(&c.source) {
                        return Err(invalid(format!("Clip {}'s source \"{}\" must be a file in the film.", name(), c.source)));
                    }
                    if let Some(tr) = &c.transition_in
                        && !(tr.duration.is_finite() && tr.duration >= 0.0)
                    {
                        return Err(invalid(format!("Clip {}'s transition has no length.", name())));
                    }
                }
                Item::Title(x) => {
                    if !(x.at.is_finite() && x.at >= 0.0 && x.duration.is_finite() && x.duration > 0.0) {
                        return Err(invalid(format!("Title {} needs a start from 0 and a length.", name())));
                    }
                }
                Item::Image(x) => {
                    if !(x.at.is_finite() && x.at >= 0.0 && x.duration.is_finite() && x.duration > 0.0) {
                        return Err(invalid(format!("Image {} needs a start from 0 and a length.", name())));
                    }
                    if !source_ok(&x.source) {
                        return Err(invalid(format!("Image {}'s source \"{}\" must be a file in the film.", name(), x.source)));
                    }
                }
                Item::Other(_) => {}
            }
        }
        // Items on a track don't overlap except inside a transition.
        let mut sorted: Vec<&Item> = track.items.iter().filter(|i| !matches!(i, Item::Other(_))).collect();
        sorted.sort_by(|a, b| a.at().total_cmp(&b.at()));
        for pair in sorted.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let overlap = a.end() - b.at();
            if overlap <= frame * 0.5 {
                continue;
            }
            // Only a clip dissolving in from the clip before may overlap it.
            let allowed = match (a, b) {
                (Item::Clip(_), Item::Clip(c)) => c.transition_in.as_ref().map(|t| t.duration).unwrap_or(0.0),
                _ => 0.0,
            };
            if overlap > allowed + frame * 0.5 {
                let track_name = if docks && !track.name.trim().is_empty() { &track.name } else { &track.id };
                return Err(invalid(format!(
                    "On track {}, {} overlaps {} by {:.2} s; items on a track only overlap inside a transition.",
                    track_name,
                    called(b),
                    called(a),
                    overlap
                )));
            }
        }
    }
    Ok(())
}

/// The edit and the revision it was read at, as `timeline_get` returns them.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Opened {
    /// None when the film has no edit yet.
    pub timeline: Option<Timeline>,
    /// The file's SHA-256 (hex), or "" when there is no file.
    pub revision: String,
    /// Undo has an earlier edit to put back now (`can_undo`), so the Edit dock offers it only then.
    pub can_undo: bool,
    /// Said when the edit as it was before a change (the chat's, or the new edit's that made this
    /// one) should have been kept as an earlier version and couldn't be: what happened, in the
    /// dock's words. Undo still goes back to it (0.8.2: nothing said so, and Undo went past it).
    pub not_kept: Option<String>,
}

/// Undo's answer: the edit it put back, as `timeline_get` returns one, and the edit it took back,
/// which is what Redo puts back again.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Undone {
    pub timeline: Option<Timeline>,
    pub revision: String,
    pub can_undo: bool,
    /// The edit as the file held it just before this Undo; None when that wasn't an edit this
    /// version can read. A change someone else made (the chat) that the Studio hasn't shown yet is
    /// in it: Undo takes that change back, and only this answer still has it (0.8.2).
    pub took_back: Option<Timeline>,
    /// That file's revision ("" when there was no file). The Edit dock compares it with the one it
    /// last had: a different one is a change Undo took back before the dock showed it.
    pub took_back_revision: String,
}

/// A save's result.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Saved {
    pub revision: String,
    /// As `Opened::can_undo`, after the save.
    pub can_undo: bool,
    /// As `Opened::not_kept`, for the edit this save replaced.
    pub not_kept: Option<String>,
}

/// An edit's revision: what the edit says, not how its file is laid out (0.8.2). An edit this
/// Reelwright can read is hashed as its model writes it (`as_json`: every key it knows, maps in key
/// order), so the chat writing the edit as it already is, compact or with its fields in another
/// order, is the same revision: the watcher reports nothing, no Undo step that changes nothing is
/// kept, the preview isn't marked as an older edit, and the dock's next save is taken (it compared
/// the file's bytes). A whole number counts as one however it is written (`1`, `1.0`, `1e0`), in the
/// values the model keeps as they are too (effects, keys and item kinds it doesn't know). Anything
/// else (torn, not an edit) is hashed as its bytes.
pub fn revision_of(bytes: &[u8]) -> String {
    match as_json(bytes).map(whole_numbers).and_then(|v| serde_json::to_vec(&v).ok()) {
        Some(said) => digest(&said),
        None => digest(bytes),
    }
}

/// `v` with every number that is a whole one written with a fraction (`1.0`, as a writer that
/// keeps numbers as floats puts it) as the integer, so it hashes as `1` does. Only below 2^53,
/// where a float holds every whole number exactly.
fn whole_numbers(mut v: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Number(n) => {
                if let Some(f) = n.as_f64().filter(|f| n.is_f64() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0) {
                    *v = Value::from(f as i64);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            Value::Object(m) => m.values_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut v);
    v
}

/// SHA-256 of `bytes`, in hex.
pub(crate) fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn file(film: &Path) -> PathBuf {
    film.join(FILE)
}

fn versions_dir(film: &Path) -> PathBuf {
    film.join(VERSIONS)
}

fn io(what: &str) -> impl Fn(std::io::Error) -> StudioError + '_ {
    move |e| StudioError::io(what, &e)
}

fn read(film: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(file(film)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StudioError::io("Reading the edit", &e)),
    }
}

/// Read an edit file's text.
pub fn parse(bytes: &[u8]) -> Result<Timeline> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("The edit file isn't text (UTF-8)."))?;
    let t: Timeline = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| invalid(format!("edit/timeline.json: {e}")))?;
    validate(&t)?;
    Ok(t)
}

/// What the file says, pretty-printed as the chat reads it.
pub fn to_bytes(t: &Timeline) -> Result<Vec<u8>> {
    let mut s = serde_json::to_string_pretty(t).map_err(|e| invalid(e.to_string()))?;
    s.push('\n');
    Ok(s.into_bytes())
}

/// Told after the Studio itself wrote a film's edit (a save, Undo, a new edit, an import, a
/// transcript cut, a recording placed): the app keeps the film chat's history from calling that
/// a change made outside the chat (0.9.2, `harness::edit_written_by_studio`).
static ON_STUDIO_WRITE: std::sync::OnceLock<Box<dyn Fn(&Path) + Send + Sync>> = std::sync::OnceLock::new();

/// Set once, at start: what to do after the Studio writes a film's edit.
pub fn on_studio_write(f: impl Fn(&Path) + Send + Sync + 'static) {
    let _ = ON_STUDIO_WRITE.set(Box::new(f));
}

fn studio_wrote(film: &Path) {
    if let Some(f) = ON_STUDIO_WRITE.get() {
        f(film);
    }
}

/// The process's own view of each film's edit: what it last read or wrote. The watcher compares
/// against it to tell the chat's writes from the Studio's, and the same lock keeps a save, an
/// undo and a watch check from interleaving.
#[derive(Default)]
struct Seen {
    stamp: Option<(u64, SystemTime)>,
    revision: String,
    bytes: Option<Vec<u8>>,
    /// The user's values couldn't be put back because another program held the edit open: the
    /// next look tries again, though the file hasn't changed since.
    again: bool,
    /// `bytes` is only the keeper's base for the next look (the user's, with a dock save's own
    /// changes taken in: `save`), not an edit that was on disk, so it is never an Undo step.
    base_only: bool,
    /// The owed paths a dock save put on its items' lists though the app's own copy of the edit
    /// doesn't have them (`byhand::owed_lists`), and the revision of that save: a later save from
    /// that copy carries them too.
    hidden: Vec<(String, String)>,
    hidden_in: String,
    /// Earlier edits that should be kept as versions and couldn't be (a write in edit\.versions
    /// failed), oldest first. Each is newer than every kept version, since none is kept while one
    /// is held: they are Undo's newest steps, and the next keep puts them first. Only this process
    /// has them, so the dock says so when one is held (0.8.2).
    held: Vec<Vec<u8>>,
}
static SEEN: LazyLock<Mutex<HashMap<PathBuf, Seen>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn seen_lock() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Seen>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

fn stamp(film: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(file(film)).ok()?;
    Some((m.len(), m.modified().ok()?))
}

fn remember(seen: &mut HashMap<PathBuf, Seen>, film: &Path, bytes: Option<Vec<u8>>) {
    let revision = bytes.as_deref().map(revision_of).unwrap_or_default();
    let held = seen.remove(film).map(|s| s.held).unwrap_or_default();
    seen.insert(film.to_path_buf(), Seen { stamp: stamp(film), revision, bytes, again: false, base_only: false, hidden: Vec::new(), hidden_in: String::new(), held });
}

/// Keep `prev` as the newest version, after any edits held because they couldn't be kept, oldest
/// first, so the versions stay in order. What can't be kept now stays held, as Undo's newest
/// steps, and the error says why: a version that should be kept is never dropped (0.8.2).
fn keep_in_order(seen: &mut HashMap<PathBuf, Seen>, film: &Path, prev: Vec<u8>) -> Result<()> {
    let held = &mut seen.entry(film.to_path_buf()).or_default().held;
    held.push(prev);
    flush_held(film, held)
}

/// Keep the held edits as versions, oldest first, as far as they can be kept now.
fn flush_held(film: &Path, held: &mut Vec<Vec<u8>>) -> Result<()> {
    while !held.is_empty() {
        keep_version(film, &held[0])?;
        held.remove(0);
    }
    Ok(())
}

/// What the dock says when the edit as it was before a change (`whose`: the chat's, or this save's)
/// couldn't be kept as a version and is held instead.
fn not_kept_words(whose: &str, e: &StudioError) -> String {
    let why = e.detail.strip_prefix("Keeping the earlier edit: ").unwrap_or(&e.detail);
    format!("Your edit from before {whose} couldn't be kept in edit\\.versions: {why} Undo still goes back to it until you close Reelwright.")
}

/// Whether Undo has a step to take: an edit held here, or a kept version (`can_undo`).
fn can_undo_here(seen: &HashMap<PathBuf, Seen>, film: &Path) -> bool {
    seen.get(film).is_some_and(|s| !s.held.is_empty()) || can_undo(film)
}

/// When the edit is no longer what this process last read or wrote (someone else, the chat,
/// changed it), keep what it was as a version, so Undo takes their change back. One that can't be
/// kept is held: the answer is then the dock's words for it.
fn keep_before_outside_change(seen: &mut HashMap<PathBuf, Seen>, film: &Path, now: Option<&[u8]>) -> Option<String> {
    let known = seen.get(film)?;
    if known.revision == now.map(revision_of).unwrap_or_default() {
        return None;
    }
    // Only an edit that can be opened again is worth an Undo step (not a half-written file the
    // watcher happened to see).
    // A keeper's base (`base_only`) was never on disk: it's no Undo step.
    let prev = known.bytes.clone().filter(|prev| !known.base_only && now.is_some() && parse(prev).is_ok())?;
    keep_in_order(seen, film, prev).err().map(|e| not_kept_words("the chat's change", &e))
}

/// The film's edit and its revision.
pub fn load(film: &Path) -> Result<Opened> {
    load_as(film, false)
}

/// `load` for the docks that save the whole edit from their own copy of it (the Edit view): that
/// copy is now the edit on disk, so the docks show every pin an earlier save put on the lists for
/// them (`Seen::hidden`), and one of those left off the next save is the user's own release
/// (0.9.3, G4: it went back on, and the next look pinned the value again). Any other reader
/// (a render, the Transcript dock) uses `load`: the docks may still hold their earlier copy.
pub fn load_shown(film: &Path) -> Result<Opened> {
    load_as(film, true)
}

fn load_as(film: &Path, shown: bool) -> Result<Opened> {
    let mut seen = seen_lock();
    let bytes = read(film)?;
    let (timeline, revision) = match &bytes {
        None => (None, String::new()),
        Some(b) => (Some(parse(b)?), revision_of(b)),
    };
    // The user's values still owed to a chat write (another program held the edit when it was
    // looked at) stay owed: the docks reload what's there, and the next look puts them back.
    let mut not_kept = None;
    if !seen.get(film).is_some_and(|k| k.again) {
        not_kept = keep_before_outside_change(&mut seen, film, bytes.as_deref());
        remember(&mut seen, film, bytes);
    } else if let Some(k) = seen.get_mut(film).filter(|k| shown && k.hidden_in == revision) {
        k.hidden.clear();
        k.hidden_in.clear();
    }
    Ok(Opened { timeline, revision, can_undo: can_undo_here(&seen, film), not_kept })
}

/// Whether Undo has a step to take, judged as Undo goes, newest kept version first. One this
/// Reelwright can read is a step back. One it can't make sense of (Undo sets it aside, or passes it
/// by where Windows won't let it be moved) or that has gone is none, and the look goes on. One that is there but can't be opened (another program has
/// it open) stops Undo, which says so rather than skip it: that counts too, so Undo is offered and
/// Ctrl+Z says why instead of "Nothing to undo". (Both read the versions with `read_kept`.)
pub fn can_undo(film: &Path) -> bool {
    versions(film).iter().rev().any(|(_, f)| match read_kept(f) {
        Kept::Read(b) => parse(&b).is_ok(),
        Kept::Gone => false,
        Kept::Shut(_) => true,
    })
}

/// A kept version as Undo finds it.
enum Kept {
    Read(Vec<u8>),
    /// Not there: gone since the versions were listed, or a link to something that isn't there.
    Gone,
    /// There, but it can't be opened now (another program has it open, it is a folder, ...).
    Shut(std::io::Error),
}

fn read_kept(f: &Path) -> Kept {
    match std::fs::read(f) {
        Ok(b) => Kept::Read(b),
        // A link to nothing reads as not found, or (a folder junction) as not allowed: what it
        // points at isn't there either way.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || std::fs::metadata(f).is_err_and(|m| m.kind() == std::io::ErrorKind::NotFound) => Kept::Gone,
        Err(e) => Kept::Shut(e),
    }
}

/// The saved earlier versions, oldest first: (n, file).
pub fn versions(film: &Path) -> Vec<(u64, PathBuf)> {
    let mut v: Vec<(u64, PathBuf)> = std::fs::read_dir(versions_dir(film))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.strip_prefix("timeline-")?.strip_suffix(".json")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    v.sort();
    v
}

fn keep_version(film: &Path, bytes: &[u8]) -> Result<()> {
    // The same edit as the newest version (a chat that saved its own copy there first) is no new
    // Undo step: a second one would make an Undo that changes nothing.
    if versions(film).pop().and_then(|(_, newest)| std::fs::read(newest).ok()).is_some_and(|newest| revision_of(&newest) == revision_of(bytes)) {
        return Ok(());
    }
    add_version(film, version_file(film, bytes)?)
}

/// An earlier edit written whole to a temporary file beside the versions, not yet one of them.
fn version_file(film: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let dir = versions_dir(film);
    std::fs::create_dir_all(&dir).map_err(io("Keeping the earlier edit"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(io("Keeping the earlier edit"))?;
    std::io::Write::write_all(&mut tmp, bytes).map_err(io("Keeping the earlier edit"))?;
    tmp.as_file().sync_all().map_err(io("Keeping the earlier edit"))?;
    Ok(tmp)
}

/// Make a written earlier edit the newest version (whole or not at all), dropping the oldest
/// beyond the most kept.
fn add_version(film: &Path, tmp: tempfile::NamedTempFile) -> Result<()> {
    let all = versions(film);
    let n = all.last().map(|(n, _)| n + 1).unwrap_or(1);
    tmp.persist_noclobber(versions_dir(film).join(format!("timeline-{n}.json"))).map_err(|e| StudioError::io("Keeping the earlier edit", &e.error))?;
    if all.len() + 1 > KEEP_VERSIONS {
        for (_, old) in all.iter().take(all.len() + 1 - KEEP_VERSIONS) {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(())
}

/// The edit written whole to a temporary file beside it, to rename over it.
fn edit_file(film: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let path = file(film);
    let dir = path.parent().expect("the edit file has a folder");
    std::fs::create_dir_all(dir).map_err(io("Making the edit folder"))?;
    let mut tmp = crate::replace::temp_in(dir).map_err(io("Saving the edit"))?;
    std::io::Write::write_all(&mut tmp, bytes).map_err(io("Saving the edit"))?;
    tmp.as_file().sync_all().map_err(io("Saving the edit"))?;
    #[cfg(test)]
    if let Some(meanwhile) = tests::WHILE_WRITING.lock().unwrap().remove(film) {
        meanwhile();
    }
    Ok(tmp)
}

/// Write the edit file whole or not at all, while it is still `was` (stale when the chat wrote it
/// meanwhile, the second a held file is tried again included).
fn write_atomic(film: &Path, bytes: &[u8], was: Option<&[u8]>) -> Result<()> {
    persist(edit_file(film, bytes)?, film, || read(film).ok().flatten().as_deref() == was)
}

/// `replace::persist` for the edit: a write from the chat that lands before the replace (or while a
/// held file is tried again) is never replaced; that's `stale`.
fn persist(tmp: tempfile::NamedTempFile, film: &Path, still: impl Fn() -> bool) -> Result<()> {
    persist_within(tmp, film, crate::replace::HELD_FOR, still)
}

/// `persist`, trying a held file again for `held_for`. With no wait (the file is already known to
/// be held: a look tried for a second), a held file is refused at once and said as still open.
fn persist_within(tmp: tempfile::NamedTempFile, film: &Path, held_for: std::time::Duration, still: impl Fn() -> bool) -> Result<()> {
    crate::replace::persist_within(tmp, &file(film), held_for, still).map_err(|e| match e {
        crate::replace::Fail::Changed => stale(),
        crate::replace::Fail::Io(e) if held_for.is_zero() && crate::replace::held(&e) => crate::replace::still_held("Saving the edit", FILE),
        crate::replace::Fail::Io(e) => crate::replace::error("Saving the edit", FILE, &e),
    })
}

/// Save the edit over the revision `base` it was opened at ("" for a film with none yet).
/// Refused when the file changed since; the previous file is kept as a version first.
pub fn save(film: &Path, t: &Timeline, base: &str) -> Result<Saved> {
    validate(t)?;
    let mut seen = seen_lock();
    let current = read(film)?;
    let current_rev = current.as_deref().map(revision_of).unwrap_or_default();
    if base != current_rev {
        return Err(stale());
    }
    // The user's values are still owed to the chat's write this save is made from (another program
    // held the edit when it was looked at): `before` is the keeper's base, `chat` that write.
    let known_held = seen.get(film).is_some_and(|k| k.again);
    let owing = seen.get(film).filter(|k| k.again).and_then(|k| k.bytes.as_deref()).and_then(as_json).zip(current.as_deref().and_then(as_json));
    // The owed paths the docks couldn't show go on the save's lists, so the next look puts the user's
    // values back rather than read the save's list as a release.
    let mut hidden = Vec::new();
    let mut listed = None;
    if let Some((before, chat)) = &owing {
        let mut saved = serde_json::to_value(t).map_err(|e| invalid(e.to_string()))?;
        let known = seen.get(film).filter(|k| k.hidden_in == current_rev).map(|k| k.hidden.clone()).unwrap_or_default();
        hidden = byhand::owed_lists(before, chat, &mut saved, &known);
        if !hidden.is_empty() {
            listed = Some(serde_json::from_value::<Timeline>(saved).map_err(|e| invalid(e.to_string()))?);
        }
    }
    let t = listed.as_ref().unwrap_or(t);
    let bytes = to_bytes(t)?;
    // The same edit (laid out its own way, perhaps: the chat's) is no change and no Undo step.
    if current.is_some() && revision_of(&bytes) == current_rev {
        // What's owed stays owed, and the next look puts it back (0.9.3, G3: the file was
        // remembered as the app's own here, so the user's values never went back).
        if !known_held {
            remember(&mut seen, film, current);
        }
        return Ok(Saved { revision: current_rev, can_undo: can_undo_here(&seen, film), not_kept: None });
    }
    // Both files are written first; the earlier edit becomes a version only once the new one
    // has replaced it, so a save that fails leaves no Undo step that changes nothing.
    // The edit on disk is this save's Undo step. While the user's values are owed to it, the step is
    // that edit with them put back, as the next look would have written it (0.9.3, G1: the chat's
    // write was kept as it was, so Undo brought back the chat's values, still listed as the user's,
    // with nothing owed any more).
    let put_back = owing.as_ref().and_then(|(before, chat)| {
        let mut fixed = chat.clone();
        let by = byhand::keep(before, &mut fixed, fits);
        (!by.kept.is_empty() || !by.relisted.is_empty()).then_some(fixed)
    });
    let step = put_back.and_then(|fixed| serde_json::from_value::<Timeline>(fixed).ok()).and_then(|t| to_bytes(&t).ok()).or(current);
    let earlier = step.as_deref().map(|prev| version_file(film, prev)).transpose()?;
    let next = edit_file(film, &bytes)?;
    // The save doesn't settle what's owed: the next look puts back what the chat changed, from the
    // user's base with this save's own changes taken in.
    let owed = owing
        .as_ref()
        .and_then(|(before, chat)| serde_json::to_value(t).ok().map(|saved| byhand::owed_base(before, chat, &saved)))
        .and_then(|base| serde_json::from_value::<Timeline>(base).ok())
        .and_then(|base| to_bytes(&base).ok());
    // The edit from before that chat write: an Undo step, older than the one this save keeps (the
    // next look would have kept it; with the save's base, it keeps none).
    // Not when it says what this save's own step says (the chat changed only values that go back):
    // that would be an Undo that changes nothing.
    let before_chat = seen
        .get(film)
        .filter(|k| owed.is_some() && !k.base_only)
        .and_then(|k| k.bytes.clone())
        .filter(|b| step.as_deref().map(revision_of) != Some(revision_of(b)));
    // The chat may have written since the check above: it's looked at again before every try. A
    // file already known to be held (a look tried it for a second, and the put-back is owed) is
    // tried once: the save is refused at once, not after another second under the lock every
    // film's edit shares (0.9.3, W2).
    let held_for = if known_held { std::time::Duration::ZERO } else { crate::replace::HELD_FOR };
    persist_within(next, film, held_for, || read(film).ok().flatten().as_deref().map(revision_of).unwrap_or_default() == current_rev)?;
    let revision = revision_of(&bytes);
    match owed {
        Some(base) => {
            let held = seen.remove(film).map(|s| s.held).unwrap_or_default();
            seen.insert(film.to_path_buf(), Seen { stamp: stamp(film), revision: current_rev, bytes: Some(base), again: true, base_only: true, hidden, hidden_in: revision.clone(), held });
        }
        None => remember(&mut seen, film, Some(bytes)),
    }
    // The edit from before the chat's write the user's values are owed to is the older Undo step,
    // then the edit this save replaced: each becomes the newest version, after any held ones. One
    // that can't be is held and said (0.8.2: the save failed after replacing the edit, and Undo lost it).
    let before_chat_not_kept = before_chat.and_then(|prev| keep_in_order(&mut seen, film, prev).err()).map(|e| not_kept_words("the chat's change", &e));
    let not_kept = match (earlier, step) {
        (Some(earlier), Some(prev)) => keep_written(&mut seen, film, earlier, prev).err().map(|e| not_kept_words("this change", &e)),
        _ => None,
    };
    studio_wrote(film);
    Ok(Saved { revision, can_undo: can_undo_here(&seen, film), not_kept: not_kept.or(before_chat_not_kept) })
}

/// `keep_in_order` for an earlier edit (`prev`) already written beside the versions (`earlier`).
fn keep_written(seen: &mut HashMap<PathBuf, Seen>, film: &Path, earlier: tempfile::NamedTempFile, prev: Vec<u8>) -> Result<()> {
    let held = &mut seen.entry(film.to_path_buf()).or_default().held;
    let kept = flush_held(film, held).and_then(|()| add_version(film, earlier));
    if kept.is_err() {
        held.push(prev);
    }
    kept
}

/// Put the newest kept version back (it leaves the versions), so Undo again goes further back.
pub fn undo(film: &Path) -> Result<Undone> {
    let mut seen = seen_lock();
    // A change made outside since (and not yet seen) is what this Undo takes back. The answer
    // carries the file as it was, so Redo can put that change back: no version keeps it.
    let before = read(film)?;
    let took_back_revision = before.as_deref().map(revision_of).unwrap_or_default();
    // Redo puts that change back as the watcher would have taken it in: with the user's hand-set
    // values it changed put back while their paths are listed, and a list it left out put back
    // (0.8.2: Redo saved the chat's write as it was, so the chat's value replaced the user's and
    // kept the pin; 0.8.3: a write without the list lost every pin on the clip). Not written here:
    // the file is about to be the earlier edit. The revision stays the file's, which the dock compares.
    let took_back = match seen.get(film).filter(|s| s.revision != took_back_revision) {
        Some(known) => merge_by_hand(known.bytes.as_deref(), before.as_deref()).filter(|(_, by_hand)| !by_hand.kept.is_empty() || !by_hand.relisted.is_empty()).and_then(|(merged, _)| serde_json::from_value::<Timeline>(merged).ok()),
        None => None,
    }
    .or_else(|| before.as_deref().and_then(|b| parse(b).ok()));
    keep_before_outside_change(&mut seen, film, before.as_deref());
    // An earlier edit held because it couldn't be kept as a version is the newest step: Undo puts
    // it back first, never going past it (0.8.2). One this version can't read is no step, as an
    // unreadable version isn't; held only here, it has nowhere to be set aside, so it goes.
    while let Some(bytes) = seen.get(film).and_then(|s| s.held.last().cloned()) {
        let Ok(timeline) = parse(&bytes) else {
            seen.get_mut(film).expect("an edit is held").held.pop();
            continue;
        };
        write_atomic(film, &bytes, before.as_deref())?;
        seen.get_mut(film).expect("an edit is held").held.pop();
        let revision = revision_of(&bytes);
        remember(&mut seen, film, Some(bytes));
        studio_wrote(film);
        return Ok(Undone { timeline: Some(timeline), revision, can_undo: can_undo_here(&seen, film), took_back, took_back_revision });
    }
    // The newest version this Reelwright can read; any it can't (torn, hand-edited, or from a
    // newer Reelwright) is set aside as `unreadable-timeline-<n>.json`, out of Undo's way. One
    // listing, newest first, each version looked at once: Undo always comes to an end (0.8.1; it
    // listed again after each, and a link to nothing stayed listed, so Undo went round for ever).
    let mut found = None;
    for (n, newest) in versions(film).into_iter().rev() {
        let bytes = match read_kept(&newest) {
            Kept::Read(b) => b,
            Kept::Gone => continue,
            // There, but not to be opened now: Undo stops and says so. Skipping it would put back an
            // older edit, and this one would come back after that once it could be opened.
            Kept::Shut(e) => return Err(cant_open_version(n, &newest, &e)),
        };
        match parse(&bytes) {
            Ok(t) => {
                found = Some((newest, bytes, t));
                break;
            }
            Err(_) => {
                // One Windows won't let it move (another program has it open, and lets it be read but
                // not moved) is passed by where it is, as can_undo passes it by (0.8.2: Undo stopped
                // there with the move's error while the button stayed on). It holds nothing Undo can
                // put back, and in this one listing it is looked at once.
                if std::fs::rename(&newest, versions_dir(film).join(format!("unreadable-timeline-{n}.json"))).is_err() {
                    continue;
                }
            }
        }
    }
    let Some((newest, bytes, timeline)) = found else {
        return Err(StudioError::new("timeline", "Nothing to undo", "The edit has no earlier version.", "Make a change first."));
    };
    write_atomic(film, &bytes, before.as_deref())?;
    let revision = revision_of(&bytes);
    remember(&mut seen, film, Some(bytes));
    std::fs::remove_file(&newest).map_err(io("Tidying the earlier edit"))?;
    studio_wrote(film);
    Ok(Undone { timeline: Some(timeline), revision, can_undo: can_undo_here(&seen, film), took_back, took_back_revision })
}

/// Undo's answer when the newest kept version is there but can't be opened.
fn cant_open_version(n: u64, f: &Path, e: &std::io::Error) -> StudioError {
    const TITLE: &str = "Undo can't open the earlier edit";
    let name = format!("edit\\.versions\\timeline-{n}.json");
    // A folder by a version's name (made by hand, or by another program) is no edit at all.
    if std::fs::metadata(f).is_ok_and(|m| m.is_dir()) {
        return StudioError::new(
            "timeline",
            TITLE,
            format!("{name} is a folder, not an earlier edit."),
            "Move that folder out of edit\\.versions, then press Undo again. Undo doesn't skip it, so your edits stay in order.",
        );
    }
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION: another program has the file open.
    let (why, fix) = if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) {
        ("another program has it open", "Close the program that has it open, then press Undo again.")
    } else if e.kind() == std::io::ErrorKind::PermissionDenied {
        ("Windows did not allow reading it", "Check that your Windows account can open that file, then press Undo again.")
    } else {
        ("the disk reported a problem reading it", "Check that the drive is connected and working, then press Undo again.")
    };
    StudioError::new(
        "timeline",
        TITLE,
        format!("The earlier edit ({name}) is there, but {why}."),
        format!("{fix} Undo doesn't skip it, so your edits stay in order."),
    )
}

/// For the watcher: the new revision when someone other than this process (the chat) wrote the
/// edit since this process last read or wrote it. The edit as it was before their change is kept
/// as a version, so Undo takes their change back. The first check of a film only remembers it.
pub fn changed_outside(film: &Path) -> Option<String> {
    outside_change(film).map(|o| o.revision)
}

/// What the watcher found when someone else (the chat) wrote the edit.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Outside {
    /// The edit's revision now.
    pub revision: String,
    /// The user's hand-set values the app put back, and the items with such values that went.
    pub by_hand: byhand::ByHand,
    /// As `Opened::not_kept`: the edit before this change couldn't be kept as a version.
    pub not_kept: Option<String>,
}

/// `changed_outside`, with what was kept of the values the user set by hand: one the write changed
/// while its path is still in the item's `set_by_hand` is put back in the file, which the app
/// then writes itself (docs/TIMELINE.md section 2).
pub fn outside_change(film: &Path) -> Option<Outside> {
    let mut seen = seen_lock();
    let now = stamp(film);
    let known = seen.get(film);
    if known.is_some_and(|k| k.stamp == now && !k.again) {
        return None;
    }
    let bytes = read(film).ok()?;
    let revision = bytes.as_deref().map(revision_of).unwrap_or_default();
    let Some(known) = known else {
        remember(&mut seen, film, bytes);
        return None;
    };
    if known.revision == revision {
        let k = seen.get_mut(film).expect("known");
        k.stamp = now;
        return None;
    }
    let before = known.bytes.clone();
    let trying_again = known.again;
    // A put-back already tried for a second (another program held the edit) is tried once a look
    // from then on: the watcher looks twice a second and the docks before every command, all
    // under the one lock, so a second's retry each time would stall every film's edit.
    let Some((on_disk, by_hand, held)) = keep_by_hand(film, before.as_deref(), bytes.as_deref(), !trying_again) else {
        // Written again meanwhile: the next look starts from what was known before both writes.
        return None;
    };
    if held {
        // Another program held the edit open past the retry: the user's values stay the base, and
        // the next look puts them back. Said the first time only.
        let k = seen.get_mut(film).expect("known");
        k.stamp = stamp(film);
        k.again = true;
        return (!trying_again).then_some(Outside { revision, by_hand, not_kept: None });
    }
    let not_kept = keep_before_outside_change(&mut seen, film, bytes.as_deref());
    let revision = on_disk.as_deref().map(revision_of).unwrap_or_default();
    // A file this version can't read (torn, bad JSON the chat fixes a moment later) or that's gone
    // is no base to compare the next write with: that stays the last edit it could read, so the
    // user's hand-set values stay protected through it.
    let readable = |b: Option<&[u8]>| b.is_some_and(|b| parse(b).is_ok());
    if !readable(on_disk.as_deref()) && readable(before.as_deref()) {
        let k = seen.get_mut(film).expect("known");
        k.stamp = stamp(film);
        k.revision = revision.clone();
    } else {
        remember(&mut seen, film, on_disk);
    }
    Some(Outside { revision, by_hand, not_kept })
}

/// Whether an edit (as JSON) is one the app can save, or why not in the docks' words: the
/// keeper's test for putting a value back.
fn fits(v: &Value) -> std::result::Result<(), String> {
    match serde_json::from_value::<Timeline>(v.clone()) {
        Ok(t) => validate_in_dock_words(&t).map_err(|e| e.detail),
        Err(e) => Err(e.to_string()),
    }
}

/// An edit's file as JSON, with every key its model knows filled in, so two edits compare by
/// what they say. None when it isn't an edit this version can read.
fn as_json(bytes: &[u8]) -> Option<Value> {
    serde_json::to_value(parse(bytes).ok()?).ok()
}

/// `now` (the chat's write) with the user's hand-set values of `before` that it changed put back
/// while their paths are still listed, as JSON, and what was kept; nothing is written. None when
/// either isn't an edit this version can read: there is nothing to put back.
fn merge_by_hand(before: Option<&[u8]>, now: Option<&[u8]>) -> Option<(Value, byhand::ByHand)> {
    let (Some(old), Some(mut new)) = (before.and_then(as_json), now.and_then(as_json)) else {
        return None;
    };
    let kept = byhand::keep(&old, &mut new, fits);
    Some((new, kept))
}

/// Put back the user's hand-set values that `now` (the chat's write) changed while their paths
/// are still listed (`merge_by_hand`), and write the edit so. Returns the edit as it now is on
/// disk, what was kept, and whether another program held the file open so it couldn't be written
/// (try again); None when a value was to be put back but the file was written again meanwhile.
/// `retry`: a held file is tried again for about a second (`replace::HELD_FOR`); else once.
fn keep_by_hand(film: &Path, before: Option<&[u8]>, now: Option<&[u8]>, retry: bool) -> Option<(Option<Vec<u8>>, byhand::ByHand, bool)> {
    let as_written = now.map(<[u8]>::to_vec);
    let Some((new, kept)) = merge_by_hand(before, now) else {
        return Some((as_written, byhand::ByHand::default(), false));
    };
    if kept.kept.is_empty() && kept.relisted.is_empty() {
        return Some((as_written, kept, false));
    }
    // Only over the very write that was read: a newer one is looked at next time.
    let still_theirs = || read(film).ok().flatten().as_deref() == now;
    if !still_theirs() {
        return None;
    }
    let written = serde_json::from_value::<Timeline>(new).map_err(|e| e.to_string()).and_then(|t| to_bytes(&t).map_err(|e| e.detail)).and_then(|fixed| {
        let tmp = edit_file(film, &fixed).map_err(|e| e.detail)?;
        Ok((fixed, tmp))
    });
    match written {
        Ok((fixed, tmp)) => {
            // The chat may have written again while the copy was being written (as in save()), or
            // while a held file is tried again: it's looked at before every try, so the app's copy
            // never replaces a newer write.
            let held_for = if retry { crate::replace::HELD_FOR } else { std::time::Duration::ZERO };
            match crate::replace::persist_within(tmp, &file(film), held_for, still_theirs) {
                Ok(()) => Some((Some(fixed), kept, false)),
                Err(crate::replace::Fail::Changed) => None,
                Err(crate::replace::Fail::Io(e)) if crate::replace::held(&e) => Some((as_written, not_written(kept, "another program has it open. Reelwright puts them back once it's let go"), true)),
                Err(crate::replace::Fail::Io(e)) => Some((as_written, not_written(kept, &e.to_string()), false)),
            }
        }
        Err(why) => Some((as_written, not_written(kept, &why), false)),
    }
}

/// The values the keeper put back, when the edit with them couldn't be written: none were kept.
fn not_written(mut by_hand: byhand::ByHand, why: &str) -> byhand::ByHand {
    let why = format!("Reelwright couldn't write the edit: {why}");
    for k in std::mem::take(&mut by_hand.kept) {
        by_hand.not_kept.push(byhand::NotKept { item: k.item, field: k.field, value: k.value, why: why.clone() });
    }
    by_hand
}

/// What a new edit starts from.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// The film's chat-made clips (in `out/`), in the order the chat listed them, then by name.
    Clips,
    /// The film's assets: footage on V1 with its sound on A1, music and sound on A2, stills on V1.
    Assets,
    Empty,
}

/// What ffmpeg says about a source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub video: bool,
    pub audio: bool,
    /// The picture's pixel format ("yuv422p10le", ...).
    pub pix_fmt: Option<String>,
    /// The start timecode the camera wrote (ffmpeg's `timecode` tag), "HH:MM:SS:FF" (";" before
    /// the frames for drop-frame).
    pub timecode: Option<String>,
    /// When the file's timestamps start, in seconds (ffmpeg's `start:`; 0 for most files, not
    /// for MPEG-TS or some camera files): a clip's in point counts from here.
    pub start: f64,
}

/// Read ffmpeg's description of an input (its `-i` banner).
pub fn parse_media(text: &str) -> Media {
    let mut m = Media::default();
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("Duration: ") {
            let t = rest.split(',').next().unwrap_or("");
            let parts: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            if parts.len() == 3 {
                m.seconds = parts[0] * 3600.0 + parts[1] * 60.0 + parts[2];
            }
            if let Some(start) = rest.split(", ").find_map(|p| p.trim().strip_prefix("start: "))
                && let Ok(start) = start.trim().parse::<f64>()
                && start.is_finite()
            {
                m.start = start;
            }
        }
        if l.starts_with("Stream #") && l.contains("Video:") && !l.contains("attached pic") && !m.video {
            m.video = true;
            let after = l.split("Video:").nth(1).unwrap_or("");
            for part in after.split(", ") {
                let part = part.trim();
                let word = part.split('(').next().unwrap_or("").trim();
                if m.pix_fmt.is_none() && (word.starts_with("yuv") || word.starts_with("gbr") || word.starts_with("rgb") || word.starts_with("nv12") || word.starts_with("p010")) {
                    m.pix_fmt = Some(word.to_owned());
                }
                let first = part.split_whitespace().next().unwrap_or("");
                if let Some((w, h)) = first.split_once('x')
                    && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
                {
                    (m.width, m.height) = (w, h);
                }
                // As the rate it stands for (23.98 is 23.976).
                if let Some(f) = part.strip_suffix(" fps").and_then(|f| f.trim().parse::<f64>().ok()).filter(|f| *f > 0.0) {
                    m.fps = Some(Rate::of(f).label());
                }
                if m.fps.is_none()
                    && let Some(f) = part.strip_suffix(" tbr").and_then(|f| f.trim().parse::<f64>().ok()).filter(|f| *f > 0.0)
                {
                    m.fps = Some(Rate::of(f).label());
                }
            }
        }
        if l.starts_with("Stream #") && l.contains("Audio:") {
            m.audio = true;
        }
        if m.timecode.is_none() {
            m.timecode = interchange::timecode_tag(l);
        }
    }
    m
}

/// Probe a source with ffmpeg.
pub fn probe(ffmpeg: &Path, input: &Path) -> Option<Media> {
    let out = crate::finish::command(ffmpeg).arg("-hide_banner").arg("-i").arg(input).stdin(std::process::Stdio::null()).output().ok()?;
    let m = parse_media(&String::from_utf8_lossy(&out.stderr));
    (m.video || m.audio).then_some(m)
}

const VIDEO_EXT: &[&str] = &["mp4", "mov", "m4v", "mkv", "webm", "avi", "mxf", "mts", "m2ts"];
const AUDIO_EXT: &[&str] = &["wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff"];
const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"];

fn ext(path: &str) -> String {
    Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}
pub(crate) fn is_image(path: &str) -> bool {
    IMAGE_EXT.contains(&ext(path).as_str())
}

/// Film-relative files under `dir` (forward slashes), skipping hidden names.
fn files_under(film: &Path, dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![film.join(dir)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(film) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// Names compared with their numbers as numbers (shot-2 before shot-10).
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(String, u64)> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut digits = String::new();
        for c in s.to_ascii_lowercase().chars() {
            if c.is_ascii_digit() {
                digits.push(c);
            } else {
                if !digits.is_empty() {
                    parts.push((std::mem::take(&mut text), digits.parse().unwrap_or(u64::MAX)));
                    digits.clear();
                }
                text.push(c);
            }
        }
        parts.push((text, digits.parse().unwrap_or(0)));
        parts
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

/// The chat's clips in out/: its out/artifacts.json order first, then by name. The edit's own
/// renders (out/timeline-*) are left out.
fn chat_clips(film: &Path) -> Vec<String> {
    let mut clips: Vec<String> = files_under(film, "out")
        .into_iter()
        .filter(|f| VIDEO_EXT.contains(&ext(f).as_str()))
        .filter(|f| !f.rsplit('/').next().unwrap_or("").starts_with("timeline-"))
        .collect();
    let listed: Vec<String> = std::fs::read(film.join("out/artifacts.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("artifacts").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|a| a.get("path").and_then(Value::as_str))
        .map(|p| if p.starts_with("out/") { p.to_owned() } else { format!("out/{p}") })
        .collect();
    let rank = |f: &String| listed.iter().position(|l| l == f).unwrap_or(usize::MAX);
    clips.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| natural(a, b)));
    clips
}

/// The edit `timeline_new` makes: clips laid end to end on V1 with their sound linked on A1.
pub fn starting(film: &Path, from: Start, probe: impl Fn(&Path) -> Option<Media>) -> Timeline {
    let mut t = Timeline::default();
    let (videos, audios, stills) = match from {
        Start::Empty => return t,
        Start::Clips => (chat_clips(film), Vec::new(), Vec::new()),
        Start::Assets => {
            let mut all = files_under(film, "assets");
            all.sort_by(|a, b| natural(a, b));
            let pick = |exts: &[&str]| all.iter().filter(|f| exts.contains(&ext(f).as_str())).cloned().collect::<Vec<_>>();
            (pick(VIDEO_EXT), pick(AUDIO_EXT), pick(IMAGE_EXT))
        }
    };
    let probed: Vec<(String, Media)> = videos.into_iter().filter_map(|v| probe(&film.join(&v)).filter(|m| m.video && m.seconds > 0.0).map(|m| (v, m))).collect();
    if let Some((_, first)) = probed.first() {
        if first.width >= 16 && first.height >= 16 {
            (t.width, t.height) = (first.width & !1, first.height & !1);
        }
        if let Some(f) = first.fps.filter(|f| (1.0..=240.0).contains(f)) {
            t.fps = Rate::of(f).label();
        }
    }
    let rate = t.rate();
    let mut video = Vec::new();
    let mut sound = Vec::new();
    let mut at = 0i64;
    let mut n = 0;
    for (source, m) in &probed {
        // Whole frames that are inside the file.
        let frames = ((m.seconds * rate.fps()) + 1e-6).floor() as i64;
        if frames < 1 {
            continue;
        }
        n += 1;
        let id = format!("c{n}");
        let len = rate.seconds(frames);
        let clip = |id: String, link: Option<String>| Clip {
            id,
            source: source.clone(),
            src_in: 0.0,
            out: len,
            at: rate.seconds(at),
            speed: 1.0,
            volume_db: 0.0,
            muted: false,
            link,
            transition_in: None,
            effects: Map::new(),
            extra: Map::new(),
        };
        let audio_id = format!("{id}a");
        video.push(Item::Clip(clip(id.clone(), m.audio.then(|| audio_id.clone()))));
        if m.audio {
            sound.push(Item::Clip(clip(audio_id, Some(id))));
        }
        at += frames;
    }
    for still in stills {
        n += 1;
        let frames = rate.frames(5.0);
        let (w, h) = probe(&film.join(&still))
            .filter(|m| m.width > 0 && m.height > 0)
            .map(|m| {
                let k = (t.width as f64 / m.width as f64).min(t.height as f64 / m.height as f64);
                ((m.width as f64 * k).round(), (m.height as f64 * k).round())
            })
            .unwrap_or((t.width as f64, t.height as f64));
        video.push(Item::Image(Image {
            id: format!("c{n}"),
            source: still,
            at: rate.seconds(at),
            duration: rate.seconds(frames),
            x: ((t.width as f64 - w) / 2.0).round(),
            y: ((t.height as f64 - h) / 2.0).round(),
            w,
            h,
            opacity: 1.0,
            extra: Map::new(),
        }));
        at += frames;
    }
    // Audio files keep their places (one after another, in name order) on a track per kind.
    let speech = heard_speech(film);
    let mut audio: [Vec<Item>; 3] = Default::default();
    let mut at2 = 0i64;
    for a in audios {
        let Some(m) = probe(&film.join(&a)).filter(|m| m.audio && m.seconds > 0.0) else { continue };
        let frames = ((m.seconds * rate.fps()) + 1e-6).floor() as i64;
        if frames < 1 {
            continue;
        }
        n += 1;
        audio[audio_kind(&a, &speech)].push(Item::Clip(Clip {
            id: format!("c{n}"),
            source: a,
            src_in: 0.0,
            out: rate.seconds(frames),
            at: rate.seconds(at2),
            speed: 1.0,
            volume_db: 0.0,
            muted: false,
            link: None,
            transition_in: None,
            effects: Map::new(),
            extra: Map::new(),
        }));
        at2 += frames;
    }
    t.tracks[0].items = video;
    // Audio tracks are named by what is on them, so a stems export finds dialogue, music and
    // effects. A1 has the clips' own sound.
    t.tracks[1].name = AUDIO_TRACKS[0].into();
    t.tracks[1].items = sound;
    for (name, items) in AUDIO_TRACKS.into_iter().zip(audio) {
        if !items.is_empty() {
            let mut track = Track::new(&format!("A{}", t.tracks.len()), TrackKind::Audio);
            track.name = name.into();
            track.items = items;
            t.tracks.push(track);
        }
    }
    t
}

/// A new edit's audio track names, in track order (docs/TIMELINE.md section 3).
const AUDIO_TRACKS: [&str; 3] = ["Dialogue", "Music", "Effects"];

/// Which of `AUDIO_TRACKS` an audio file from the assets goes on. Its folder under `assets/`
/// decides first: `music` (the asset index's music role) is Music, `effects` or `sfx` is
/// Effects. Otherwise it is Dialogue if the asset index heard speech in it, else Music.
fn audio_kind(source: &str, speech: &HashSet<String>) -> usize {
    let parts: Vec<&str> = source.split('/').collect();
    let folder = if parts.len() > 2 { parts[1].to_ascii_lowercase() } else { String::new() };
    match folder.as_str() {
        "music" => 1,
        "effects" | "sfx" => 2,
        _ if speech.contains(source) => 0,
        _ => 1,
    }
}

/// The asset files the asset index (`asset-index.json`, written by `rw_core::assets`) heard
/// speech in: a transcript with at least one word. No index, or one that can't be read, is none.
fn heard_speech(film: &Path) -> HashSet<String> {
    let path = film.join("asset-index.json");
    let index: Value = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= 64 << 20 => std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        _ => Value::Null,
    };
    index["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| crate::transcript::words_from_row(row).is_ok_and(|w| !w.is_empty()))
        .filter_map(|row| row["file"].as_str().map(str::to_owned))
        .collect()
}

/// Start a new edit (any edit already there is kept as a version, so Undo brings it back).
pub fn new(film: &Path, from: Start, probe: impl Fn(&Path) -> Option<Media>) -> Result<Opened> {
    let t = starting(film, from, probe);
    replace(film, t)
}

/// Make `t` the film's edit, whatever is there now (kept as a version).
pub fn replace(film: &Path, t: Timeline) -> Result<Opened> {
    let base = read(film)?.as_deref().map(revision_of).unwrap_or_default();
    let saved = save(film, &t, &base)?;
    Ok(Opened { timeline: Some(t), revision: saved.revision, can_undo: saved.can_undo, not_kept: saved.not_kept })
}

/// A path without Windows' verbatim prefix, as other editors and people write it: `\\?\C:\x` is
/// `C:\x` and `\\?\UNC\server\share\x` is `\\server\share\x` (`fs::canonicalize`, which the
/// Library opens films with, gives the verbatim forms). Any other path is unchanged.
pub fn plain_path(path: &Path) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) else { return path.to_path_buf() };
    if rest.get(..4).is_some_and(|p| p.eq_ignore_ascii_case(r"UNC\")) {
        return PathBuf::from(format!(r"\\{}", &rest[4..]));
    }
    let b = rest.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { PathBuf::from(rest) } else { path.to_path_buf() }
}

/// A source as a whole path (film-relative sources are inside the film).
pub fn source_path(film: &Path, source: &str) -> PathBuf {
    let p = Path::new(source);
    if p.is_absolute() { p.to_path_buf() } else { film.join(p) }
}

/// A whole path as the edit names it: film-relative with forward slashes when it is inside the
/// film, else whole (plain, without `\\?\`).
pub fn source_name(film: &Path, path: &Path) -> String {
    let norm = |p: &Path| plain_path(p).to_string_lossy().replace('\\', "/");
    let (f, p) = (norm(film), norm(path));
    let f = f.trim_end_matches('/');
    // Bytes, not a str slice: the film's length may fall inside a character of the path.
    if p.len() > f.len() + 1 && p.as_bytes()[..f.len()].eq_ignore_ascii_case(f.as_bytes()) && p.as_bytes()[f.len()] == b'/' {
        p[f.len() + 1..].to_owned()
    } else {
        p
    }
}

#[cfg(test)]
pub(crate) mod tests;
