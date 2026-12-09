//! Interchange with other editors (docs/TIMELINE.md section 5), written natively: OpenTimelineIO
//! JSON (`.otio`, which DaVinci Resolve reads and writes), Final Cut Pro FCPXML 1.10, Premiere
//! Pro's FCP7 XML (`xmeml`) and CMX 3600 EDL (one video track). Media references are absolute
//! file URLs to the film's files. Import reads `.otio`, FCPXML and xmeml with their video and
//! audio tracks and dissolves, and an EDL's video events. Source times in OTIO, FCPXML and EDL
//! are in each file's own timecode when its camera wrote one (ffmpeg's `timecode` tag), as the
//! other editors read them; Premiere's XML counts from the file's start.
//!
//! The other editors put a dissolve centred on a cut, with the outgoing clip running past the cut
//! and the incoming one starting before it (handles). Reelwright keeps both clips whole and
//! overlapping for the dissolve, so export picks the cut in the middle of the overlap (an EDL's
//! dissolve starts at the cut) and import puts the handles back. Times are whole frames at the
//! edit's rate; 29.97, 23.976 and 59.94 are the NTSC ratios, so they round-trip to the frame.
use super::{Clip, Image, Item, Marker, Media, Opened, Rate, Timeline, Title, Track, TrackKind, Transition, plain_path, source_name, source_path, xml::Node};
use crate::{Result, StudioError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// An interchange format.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// OpenTimelineIO JSON (DaVinci Resolve, and anything OTIO reads).
    Otio,
    /// Final Cut Pro FCPXML 1.10.
    Fcpxml,
    /// Premiere Pro's FCP7 XML (xmeml).
    Xml,
    /// CMX 3600 EDL, one video track.
    Edl,
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Otio => "otio",
            Kind::Fcpxml => "fcpxml",
            Kind::Xml => "xml",
            Kind::Edl => "edl",
        }
    }
}

fn bad(detail: impl Into<String>) -> StudioError {
    StudioError::new("interchange", "That edit file can't be read", detail, "Export it again from the other editor, then import it.")
}

/// The file URL other editors read for a path.
pub fn file_url(path: &Path) -> String {
    url::Url::from_file_path(path).map(|u| u.to_string()).unwrap_or_else(|_| format!("file:///{}", path.to_string_lossy().replace('\\', "/")))
}

/// A path from a file URL (also Premiere's `file://localhost/C%3a/...`) or a plain path.
pub fn url_path(s: &str) -> Option<PathBuf> {
    let s = s.trim();
    if s.starts_with("file:") {
        let fixed = s.replace("%3a", ":").replace("%3A", ":");
        url::Url::parse(&fixed).ok()?.to_file_path().ok()
    } else if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

fn stem(source: &str) -> String {
    Path::new(source).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| source.to_owned())
}
fn file_name(source: &str) -> String {
    Path::new(source).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| source.to_owned())
}

/// One item on a track as the other editors see it: its whole span (`at`..`end`) and the span it
/// has on the track once dissolves are cut in the middle (`lo`..`hi`), all in frames.
struct Seg<'a> {
    item: &'a Item,
    at: i64,
    end: i64,
    lo: i64,
    hi: i64,
    /// The dissolve into this item: (where it starts, the cut, where it ends).
    into: Option<(i64, i64, i64)>,
}

impl Seg<'_> {
    fn clip(&self) -> Option<&Clip> {
        if let Item::Clip(c) = self.item { Some(c) } else { None }
    }
    /// Source frame (at the edit's rate, maybe fractional with speed) at the start of `lo`.
    fn src_lo(&self, rate: Rate) -> f64 {
        match self.item {
            Item::Clip(c) => rate.frames(c.src_in) as f64 + (self.lo - self.at) as f64 * c.speed,
            _ => 0.0,
        }
    }
}

fn segments(track: &Track, rate: Rate) -> Vec<Seg<'_>> {
    let mut items: Vec<&Item> = track.items.iter().filter(|i| !matches!(i, Item::Other(_))).collect();
    items.sort_by(|a, b| a.at().total_cmp(&b.at()));
    let mut segs: Vec<Seg> = items
        .into_iter()
        .map(|item| {
            let at = rate.frames(item.at());
            let end = rate.frames(item.end());
            Seg { item, at, end, lo: at, hi: end, into: None }
        })
        .filter(|s| s.end > s.at)
        .collect();
    for k in 0..segs.len() {
        let Some(c) = segs[k].clip() else { continue };
        let Some(t) = &c.transition_in else { continue };
        let d = rate.frames(t.duration);
        if d < 1 {
            continue;
        }
        let at = segs[k].at;
        let prev = (k > 0).then(|| segs[k - 1].end).filter(|e| *e > at && segs[k - 1].clip().is_some());
        match prev {
            Some(prev_end) => {
                let cut = at + (prev_end - at) / 2;
                segs[k - 1].hi = cut;
                segs[k].lo = cut;
                segs[k].into = Some((at, cut, prev_end));
            }
            // From nothing (a fade in over what is beneath): the dissolve starts at the clip. Right
            // after another item there is no way to say that in a cut list, so it stays a cut there.
            None if k == 0 || segs[k - 1].end < at => segs[k].into = Some((at, at, at + d.min(segs[k].end - at))),
            None => {}
        }
    }
    segs
}

/// The fields of an item other editors don't carry, kept in their metadata so a round trip
/// through them keeps the edit's own ids, links and effects.
fn keep(item: &Item) -> Value {
    let mut v = serde_json::to_value(item).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        for k in ["in", "out", "at", "duration", "source", "transition_in"] {
            o.remove(k);
        }
    }
    v
}

fn timeline_meta(t: &Timeline) -> Value {
    json!({
        "fps": t.fps,
        "width": t.width,
        "height": t.height,
        "sample_rate": t.sample_rate,
        "extra": t.extra,
        "tracks": t.tracks.iter().map(|tr| json!({ "id": tr.id, "kind": tr.kind, "name": tr.name, "muted": tr.muted, "locked": tr.locked, "extra": tr.extra })).collect::<Vec<_>>(),
    })
}

/// What a probe of each source said, for media durations other editors want.
pub type Probed = HashMap<String, Media>;

/// How long a source is, in frames: probed, or at least as long as the edit uses it.
fn source_frames(t: &Timeline, source: &str, probed: &Probed) -> i64 {
    let rate = t.rate();
    let used = t
        .tracks
        .iter()
        .flat_map(|tr| tr.items.iter())
        .filter_map(|i| if let Item::Clip(c) = i { Some(c) } else { None })
        .filter(|c| c.source == source)
        .map(|c| rate.frames(c.out))
        .max()
        .unwrap_or(0);
    probed.get(source).filter(|m| m.seconds > 0.0).map(|m| ((m.seconds * rate.fps()) + 1e-6).floor() as i64).unwrap_or(0).max(used)
}

// ---------------------------------------------------------------- OpenTimelineIO

fn rt(value: f64, rate: f64) -> Value {
    json!({ "OTIO_SCHEMA": "RationalTime.1", "rate": rate, "value": value })
}
fn range(start: f64, duration: f64, rate: f64) -> Value {
    json!({ "OTIO_SCHEMA": "TimeRange.1", "duration": rt(duration, rate), "start_time": rt(start, rate) })
}

const OTIO_COLORS: &[&str] = &["pink", "red", "orange", "yellow", "green", "cyan", "blue", "purple", "magenta", "black", "white"];

/// The edit as OpenTimelineIO JSON.
pub fn write_otio(film: &Path, t: &Timeline, name: &str, probed: &Probed) -> String {
    let rate = t.rate();
    let r = rate.fps();
    let mut tracks = Vec::new();
    for track in &t.tracks {
        let mut children = Vec::new();
        let mut pos = 0i64;
        for s in segments(track, rate) {
            if s.lo > pos {
                children.push(json!({ "OTIO_SCHEMA": "Gap.1", "name": "", "metadata": {}, "source_range": range(0.0, (s.lo - pos) as f64, r), "effects": [], "markers": [], "enabled": true }));
            }
            if let Some((start, cut, end)) = s.into {
                children.push(json!({
                    "OTIO_SCHEMA": "Transition.1",
                    "name": "Cross Dissolve",
                    "metadata": {},
                    "transition_type": "SMPTE_Dissolve",
                    "in_offset": rt((cut - start) as f64, r),
                    "out_offset": rt((end - cut) as f64, r),
                }));
            }
            let dur = (s.hi - s.lo) as f64;
            let (reference, src_start, effects) = match s.item {
                Item::Clip(c) => {
                    let path = source_path(film, &c.source);
                    let avail = source_frames(t, &c.source, probed) as f64;
                    // Media time is the file's own timecode, when its camera wrote one.
                    let tc = start_of(probed, &c.source, rate) as f64;
                    let reference = json!({ "OTIO_SCHEMA": "ExternalReference.1", "name": file_name(&c.source), "metadata": {}, "target_url": file_url(&path), "available_range": range(tc, avail, r) });
                    let fx = if (c.speed - 1.0).abs() > 1e-9 {
                        json!([{ "OTIO_SCHEMA": "LinearTimeWarp.1", "name": "", "effect_name": "LinearTimeWarp", "metadata": {}, "time_scalar": c.speed }])
                    } else {
                        json!([])
                    };
                    (reference, tc + s.src_lo(rate), fx)
                }
                Item::Image(i) => (
                    json!({ "OTIO_SCHEMA": "ExternalReference.1", "name": file_name(&i.source), "metadata": {}, "target_url": file_url(&source_path(film, &i.source)), "available_range": null }),
                    0.0,
                    json!([]),
                ),
                Item::Title(x) => (
                    json!({ "OTIO_SCHEMA": "GeneratorReference.1", "name": "Title", "metadata": {}, "generator_kind": "Text", "parameters": { "text": x.text, "sub": x.sub }, "available_range": null }),
                    0.0,
                    json!([]),
                ),
                Item::Other(_) => continue,
            };
            let name = match s.item {
                Item::Clip(c) => stem(&c.source),
                Item::Image(i) => stem(&i.source),
                Item::Title(x) => x.text.clone(),
                Item::Other(_) => String::new(),
            };
            let muted = matches!(s.item, Item::Clip(c) if c.muted);
            children.push(json!({
                "OTIO_SCHEMA": "Clip.1",
                "name": name,
                "metadata": { "reelwright": keep(s.item) },
                "source_range": range(src_start, dur, r),
                "media_reference": reference,
                "effects": effects,
                "markers": [],
                "enabled": !muted,
            }));
            pos = s.hi;
        }
        tracks.push(json!({
            "OTIO_SCHEMA": "Track.1",
            "name": track.name,
            "kind": if track.kind == TrackKind::Video { "Video" } else { "Audio" },
            "metadata": { "reelwright": { "id": track.id } },
            "source_range": null,
            "effects": [],
            "markers": [],
            "enabled": !track.muted,
            "children": children,
        }));
    }
    let markers: Vec<Value> = t
        .markers
        .iter()
        .map(|m| {
            let color = OTIO_COLORS.iter().find(|c| c.eq_ignore_ascii_case(&m.color)).map(|c| c.to_ascii_uppercase()).unwrap_or_else(|| "BLUE".into());
            json!({ "OTIO_SCHEMA": "Marker.2", "name": m.name, "metadata": { "reelwright": { "color": m.color, "extra": m.extra } }, "color": color, "comment": "", "marked_range": range(rate.frames(m.at) as f64, 0.0, r) })
        })
        .collect();
    let doc = json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": name,
        "metadata": { "reelwright": timeline_meta(t) },
        "global_start_time": null,
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": "tracks",
            "metadata": {},
            "source_range": null,
            "effects": [],
            "markers": markers,
            "enabled": true,
            "children": tracks,
        },
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default() + "\n"
}

fn schema(v: &Value) -> &str {
    v.get("OTIO_SCHEMA").and_then(Value::as_str).map(|s| s.split('.').next().unwrap_or("")).unwrap_or("")
}

/// A RationalTime in frames at `rate` (fractional when the file's own rate differs).
fn otio_frames(v: Option<&Value>, rate: Rate) -> f64 {
    let Some(v) = v else { return 0.0 };
    let value = v.get("value").and_then(Value::as_f64).unwrap_or(0.0);
    let r = v.get("rate").and_then(Value::as_f64).unwrap_or(rate.fps());
    if r <= 0.0 || (r - rate.fps()).abs() < 0.01 { value } else { value / r * rate.fps() }
}

fn otio_rate(doc: &Value) -> Option<f64> {
    let mut stack = vec![doc];
    while let Some(v) = stack.pop() {
        match v {
            Value::Object(o) => {
                if o.get("OTIO_SCHEMA").and_then(Value::as_str).is_some_and(|s| s.starts_with("RationalTime"))
                    && let Some(r) = o.get("rate").and_then(Value::as_f64)
                    && r > 0.0
                {
                    return Some(r);
                }
                stack.extend(o.values());
            }
            Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    None
}

/// What a reading builds before it becomes the edit: items per track, in file order.
#[derive(Default)]
struct Draft {
    tracks: Vec<(Track, Vec<Pending>)>,
}

/// An item read from a file, with what is needed to put a dissolve's handles back.
struct Pending {
    item: Item,
    /// Frames at the edit's rate (fractional sources with speed).
    at: f64,
    end: f64,
    src: f64,
    speed: f64,
}

impl Pending {
    fn finish(mut self, rate: Rate) -> Item {
        let secs = |f: f64| f * rate.den as f64 / rate.num as f64;
        match &mut self.item {
            Item::Clip(c) => {
                c.at = secs(self.at.round());
                c.src_in = secs(self.src);
                c.out = secs(self.src + (self.end.round() - self.at.round()) * self.speed);
                c.speed = self.speed;
            }
            Item::Title(x) => {
                x.at = secs(self.at.round());
                x.duration = secs(self.end.round() - self.at.round());
            }
            Item::Image(i) => {
                i.at = secs(self.at.round());
                i.duration = secs(self.end.round() - self.at.round());
            }
            Item::Other(_) => {}
        }
        self.item
    }
}

fn new_clip(source: String) -> Clip {
    Clip { id: String::new(), source, src_in: 0.0, out: 0.0, at: 0.0, speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Map::new(), extra: Map::new() }
}

/// Restore an item's own fields kept in metadata over what was read (times always come from the file).
fn restore(item: &mut Item, kept: Option<&Value>) {
    let Some(Value::Object(kept)) = kept else { return };
    let mut v = serde_json::to_value(&*item).unwrap_or(Value::Null);
    let Some(o) = v.as_object_mut() else { return };
    if o.get("kind") != kept.get("kind") {
        return;
    }
    for (k, val) in kept {
        if !["in", "out", "at", "duration", "source", "transition_in", "speed"].contains(&k.as_str()) {
            o.insert(k.clone(), val.clone());
        }
    }
    if let Ok(i) = serde_json::from_value::<Item>(v) {
        let transition = if let Item::Clip(c) = &*item { c.transition_in.clone() } else { None };
        *item = i;
        if let Item::Clip(c) = item {
            c.transition_in = transition;
        }
    }
}

/// Read an `.otio` document.
pub fn read_otio(film: &Path, text: &str) -> Result<Timeline> {
    let doc: Value = serde_json::from_str(text).map_err(|e| bad(format!("The OTIO file isn't JSON: {e}")))?;
    let timeline = if schema(&doc) == "Timeline" { &doc } else { return Err(bad("The OTIO file has no Timeline.")) };
    let meta = timeline.pointer("/metadata/reelwright");
    let mut t = Timeline { tracks: Vec::new(), ..Timeline::default() };
    if let Some(m) = meta {
        t.fps = m.get("fps").and_then(Value::as_f64).unwrap_or(t.fps);
        t.width = m.get("width").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(t.width);
        t.height = m.get("height").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(t.height);
        t.sample_rate = m.get("sample_rate").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(t.sample_rate);
        if let Some(Value::Object(x)) = m.get("extra") {
            t.extra = x.clone();
        }
    } else if let Some(r) = otio_rate(&doc) {
        t.fps = Rate::of(r).label();
    }
    let rate = t.rate();
    let stack = timeline.get("tracks").ok_or_else(|| bad("The OTIO timeline has no tracks."))?;
    let kept_tracks: Vec<&Value> = meta.and_then(|m| m.get("tracks")).and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    let mut draft = Draft::default();
    for (n, tr) in stack.get("children").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if schema(tr) != "Track" {
            continue;
        }
        let kind = if tr.get("kind").and_then(Value::as_str) == Some("Audio") { TrackKind::Audio } else { TrackKind::Video };
        let id = tr.pointer("/metadata/reelwright/id").and_then(Value::as_str).map(str::to_owned);
        let name = tr.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        let mut track = Track::new(&id.clone().unwrap_or_default(), kind);
        track.name = name;
        track.muted = tr.get("enabled").and_then(Value::as_bool) == Some(false);
        if let Some(k) = kept_tracks.iter().find(|k| k.get("id").and_then(Value::as_str) == id.as_deref()).or(kept_tracks.get(n)) {
            track.locked = k.get("locked").and_then(Value::as_bool).unwrap_or(false);
            if let Some(Value::Object(x)) = k.get("extra") {
                track.extra = x.clone();
            }
        }
        let mut items: Vec<Pending> = Vec::new();
        let mut pos = 0.0f64;
        // A dissolve waiting for the clip after it: (in_offset, out_offset) in frames.
        let mut pending: Option<(f64, f64)> = None;
        let mut last_was_clip = false;
        for child in tr.get("children").and_then(Value::as_array).into_iter().flatten() {
            match schema(child) {
                "Gap" => {
                    pos += otio_frames(child.pointer("/source_range/duration"), rate);
                    last_was_clip = false;
                }
                "Transition" => {
                    let i = otio_frames(child.get("in_offset"), rate);
                    let o = otio_frames(child.get("out_offset"), rate);
                    if last_was_clip && let Some(prev) = items.last_mut() {
                        prev.end += o;
                    }
                    pending = Some((i, o));
                }
                "Clip" => {
                    let dur = otio_frames(child.pointer("/source_range/duration"), rate);
                    let reference = child.get("media_reference").or_else(|| {
                        let key = child.get("active_media_reference_key").and_then(Value::as_str).unwrap_or("DEFAULT_MEDIA");
                        child.get("media_references").and_then(|m| m.get(key))
                    });
                    // Source times are media time: the file's own timecode, which starts at its
                    // available range's start (Resolve writes the camera's).
                    let media_start = otio_frames(reference.and_then(|r| r.pointer("/available_range/start_time")), rate);
                    let start = otio_frames(child.pointer("/source_range/start_time"), rate) - media_start;
                    let speed = child
                        .get("effects")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .find(|e| schema(e) == "LinearTimeWarp")
                        .and_then(|e| e.get("time_scalar").and_then(Value::as_f64))
                        .filter(|s| *s > 0.0)
                        .unwrap_or(1.0);
                    let kept = child.pointer("/metadata/reelwright");
                    let enabled = child.get("enabled").and_then(Value::as_bool) != Some(false);
                    let mut item = match reference.map(schema) {
                        Some("ExternalReference") => {
                            let url = reference.and_then(|r| r.get("target_url")).and_then(Value::as_str).unwrap_or("");
                            let path = url_path(url).ok_or_else(|| bad(format!("A clip's media \"{url}\" isn't a file.")))?;
                            let source = source_name(film, &path);
                            if kept.and_then(|k| k.get("kind")).and_then(Value::as_str) == Some("image") {
                                Item::Image(Image { id: String::new(), source, at: 0.0, duration: 0.0, x: 0.0, y: 0.0, w: 0.0, h: 0.0, opacity: 1.0, extra: Map::new() })
                            } else {
                                let mut c = new_clip(source);
                                c.muted = !enabled;
                                Item::Clip(c)
                            }
                        }
                        Some("GeneratorReference") => {
                            let text = reference.and_then(|r| r.pointer("/parameters/text")).and_then(Value::as_str).unwrap_or("").to_owned();
                            let sub = reference.and_then(|r| r.pointer("/parameters/sub")).and_then(Value::as_str).unwrap_or("").to_owned();
                            Item::Title(Title { id: String::new(), text, sub, style: "title".into(), pos: "bc".into(), at: 0.0, duration: 0.0, anim: "fade".into(), extra: Map::new() })
                        }
                        _ => {
                            // Media we can't find: the time passes as a gap.
                            pos += dur;
                            last_was_clip = false;
                            pending = None;
                            continue;
                        }
                    };
                    restore(&mut item, kept);
                    let mut p = Pending { item, at: pos, end: pos + dur, src: start, speed };
                    if let Some((i, o)) = pending.take() {
                        p.at -= i;
                        p.src -= i * speed;
                        if let Item::Clip(c) = &mut p.item {
                            c.transition_in = Some(Transition::dissolve(rate.seconds((i + o).round() as i64)));
                        }
                    }
                    pos += dur;
                    items.push(p);
                    last_was_clip = matches!(items.last().map(|p| &p.item), Some(Item::Clip(_)));
                }
                _ => {
                    // A nested stack or an unknown item: its time passes as a gap.
                    pos += otio_frames(child.pointer("/source_range/duration"), rate);
                    last_was_clip = false;
                    pending = None;
                }
            }
        }
        draft.tracks.push((track, items));
    }
    t.markers = stack
        .get("markers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|m| {
            let kept = m.pointer("/metadata/reelwright");
            Marker {
                at: rate.seconds(otio_frames(m.pointer("/marked_range/start_time"), rate).round() as i64),
                name: m.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                color: kept.and_then(|k| k.get("color")).and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| m.get("color").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase()),
                extra: kept.and_then(|k| k.get("extra")).and_then(Value::as_object).cloned().unwrap_or_default(),
            }
        })
        .collect();
    Ok(assemble(t, draft))
}

/// Give the read tracks and items their ids and links, and make the edit.
fn assemble(mut t: Timeline, draft: Draft) -> Timeline {
    let rate = t.rate();
    let (mut v, mut a) = (0, 0);
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut tracks = Vec::new();
    for (mut track, items) in draft.tracks {
        let fallback = match track.kind {
            TrackKind::Video => {
                v += 1;
                format!("V{v}")
            }
            TrackKind::Audio => {
                a += 1;
                format!("A{a}")
            }
        };
        if track.id.is_empty() || used.contains(&track.id) {
            track.id = fallback;
        }
        if track.name.is_empty() {
            track.name = track.id.clone();
        }
        used.insert(track.id.clone());
        track.items = items.into_iter().map(|p| p.finish(rate)).collect();
        tracks.push(track);
    }
    // Item ids: kept ones unless two collide, else c1, c2, ...
    let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut n = 0;
    for track in &mut tracks {
        for item in &mut track.items {
            let id = item.id().to_owned();
            if id.is_empty() || !ids.insert(id.clone()) {
                let fresh = loop {
                    n += 1;
                    let f = format!("c{n}");
                    if !ids.contains(&f) && !tracks_have(&t.tracks, &f) {
                        break f;
                    }
                };
                ids.insert(fresh.clone());
                set_id(item, fresh);
            }
        }
    }
    // Links: kept ones that still name an item; otherwise a video and an audio clip of the same
    // source, times and span are each other's partner.
    let all: std::collections::HashSet<String> = ids;
    for track in &mut tracks {
        for item in &mut track.items {
            if let Item::Clip(c) = item
                && c.link.as_ref().is_some_and(|l| !all.contains(l))
            {
                c.link = None;
            }
        }
    }
    let key = |c: &Clip| (c.source.clone(), rate.frames(c.at), rate.frames(c.src_in), rate.frames(c.out));
    let mut audio: HashMap<(String, i64, i64, i64), String> = HashMap::new();
    let mut linked: std::collections::HashSet<String> = tracks.iter().flat_map(|t| t.items.iter()).filter_map(|i| if let Item::Clip(c) = i { c.link.clone() } else { None }).collect();
    for track in tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
        for item in &track.items {
            if let Item::Clip(c) = item
                && c.link.is_none()
                && !linked.contains(&c.id)
            {
                audio.entry(key(c)).or_insert_with(|| c.id.clone());
            }
        }
    }
    let mut pairs = Vec::new();
    for track in tracks.iter_mut().filter(|t| t.kind == TrackKind::Video) {
        for item in &mut track.items {
            if let Item::Clip(c) = item
                && c.link.is_none()
                && !linked.contains(&c.id)
                && let Some(partner) = audio.remove(&key(c))
            {
                c.link = Some(partner.clone());
                linked.insert(partner.clone());
                pairs.push((partner, c.id.clone()));
            }
        }
    }
    for track in tracks.iter_mut().filter(|t| t.kind == TrackKind::Audio) {
        for item in &mut track.items {
            if let Item::Clip(c) = item
                && let Some((_, video)) = pairs.iter().find(|(a, _)| *a == c.id)
            {
                c.link = Some(video.clone());
            }
        }
    }
    if tracks.is_empty() {
        tracks = Timeline::default().tracks;
    }
    t.tracks = tracks;
    t
}

fn tracks_have(tracks: &[Track], id: &str) -> bool {
    tracks.iter().flat_map(|t| t.items.iter()).any(|i| i.id() == id)
}

fn set_id(item: &mut Item, id: String) {
    match item {
        Item::Clip(c) => c.id = id,
        Item::Title(t) => t.id = id,
        Item::Image(i) => i.id = id,
        Item::Other(v) => {
            if let Some(o) = v.as_object_mut() {
                o.insert("id".into(), Value::String(id));
            }
        }
    }
}

// ---------------------------------------------------------------- FCPXML 1.10

/// "N/Ds" for whole frames at the edit's rate ("0s" for none).
fn fcp_time(frames: i64, rate: Rate) -> String {
    if frames == 0 {
        "0s".into()
    } else if rate.den == 1 {
        format!("{frames}/{}s", rate.num)
    } else {
        format!("{}/{}s", frames * rate.den as i64, rate.num)
    }
}

/// Seconds from an FCPXML time ("1001/30000s", "5s", "3.5s").
fn fcp_seconds(s: Option<&str>) -> f64 {
    let Some(s) = s else { return 0.0 };
    let s = s.trim().trim_end_matches('s');
    match s.split_once('/') {
        Some((n, d)) => n.trim().parse::<f64>().unwrap_or(0.0) / d.trim().parse::<f64>().unwrap_or(1.0).max(1e-9),
        None => s.parse().unwrap_or(0.0),
    }
}

const DISSOLVE_UID: &str = "FxPlug:4731E73A-8DAC-4113-9A30-AE85B1761265";
const BASIC_TITLE_UID: &str = ".../Titles.localized/Bumper:Opener.localized/Basic Title.localized/Basic Title.moti";

fn md(item: &Item) -> Node {
    Node::new("metadata").child(Node::new("md").attr("key", "com.reelwright.item").attr("value", keep(item).to_string()))
}

/// The edit as FCPXML 1.10: V1 is the primary storyline, other video tracks are connected lanes
/// above it and audio tracks lanes below it (runs with dissolves as secondary storylines).
pub fn write_fcpxml(film: &Path, t: &Timeline, name: &str, probed: &Probed) -> String {
    let rate = t.rate();
    let total = rate.frames(t.duration());
    let mut resources = Node::new("resources");
    resources.push(
        Node::new("format")
            .attr("id", "r1")
            .attr("frameDuration", fcp_time(1, rate))
            .attr("width", t.width)
            .attr("height", t.height)
            .attr("colorSpace", "1-1-1 (Rec. 709)"),
    );
    resources.push(Node::new("format").attr("id", "r2").attr("name", "FFVideoFormatRateUndefined"));
    resources.push(Node::new("effect").attr("id", "r3").attr("name", "Cross Dissolve").attr("uid", DISSOLVE_UID));
    resources.push(Node::new("effect").attr("id", "r4").attr("name", "Basic Title").attr("uid", BASIC_TITLE_UID));
    let mut assets: HashMap<String, String> = HashMap::new();
    let mut next = 5;
    for item in t.tracks.iter().flat_map(|tr| tr.items.iter()) {
        let (source, still) = match item {
            Item::Clip(c) => (&c.source, super::is_image(&c.source)),
            Item::Image(i) => (&i.source, true),
            _ => continue,
        };
        if assets.contains_key(source) {
            continue;
        }
        let id = format!("r{next}");
        next += 1;
        let m = probed.get(source);
        let has_video = still || m.is_none_or(|m| m.video);
        let has_audio = !still && m.is_none_or(|m| m.audio);
        let dur = if still { "0s".to_owned() } else { fcp_time(source_frames(t, source, probed), rate) };
        // The asset's time is its own timecode, when its camera wrote one.
        let start = if still { 0 } else { start_of(probed, source, rate) };
        let mut a = Node::new("asset").attr("id", &id).attr("name", stem(source)).attr("start", fcp_time(start, rate)).attr("duration", dur).attr("hasVideo", has_video as u8).attr("format", if still { "r2" } else { "r1" });
        if has_audio {
            a = a.attr("hasAudio", 1).attr("audioSources", 1).attr("audioChannels", 2).attr("audioRate", t.sample_rate);
        }
        resources.push(a.child(Node::new("media-rep").attr("kind", "original-media").attr("src", file_url(&source_path(film, source)))));
        assets.insert(source.clone(), id);
    }
    // One element on a storyline for a segment; `offset` is in its parent's local time.
    let element = |s: &Seg, offset: i64, lane: Option<i64>, audio: bool| -> Option<Node> {
        let dur = s.hi - s.lo;
        let mut n = match s.item {
            Item::Clip(c) => {
                let mut n = Node::new("asset-clip").attr("ref", &assets[&c.source]).attr("offset", fcp_time(offset, rate)).attr("name", stem(&c.source));
                let start = s.src_lo(rate).round() as i64 + start_of(probed, &c.source, rate);
                n = n.attr("start", fcp_time(start, rate)).attr("duration", fcp_time(dur, rate)).attr("tcFormat", "NDF");
                if !super::is_image(&c.source) {
                    n = n.attr("srcEnable", if audio { "audio" } else { "video" });
                }
                if c.muted {
                    n = n.attr("enabled", 0);
                }
                if (c.speed - 1.0).abs() > 1e-9 {
                    let to = (start as f64 + dur as f64 * c.speed).round() as i64;
                    n.push(
                        Node::new("timeMap")
                            .child(Node::new("timept").attr("time", fcp_time(start, rate)).attr("value", fcp_time(start, rate)).attr("interp", "linear"))
                            .child(Node::new("timept").attr("time", fcp_time(start + dur, rate)).attr("value", fcp_time(to, rate)).attr("interp", "linear")),
                    );
                }
                if c.volume_db.abs() > 0.01 && audio {
                    n.push(Node::new("adjust-volume").attr("amount", format!("{}dB", c.volume_db)));
                }
                n
            }
            Item::Image(i) => Node::new("asset-clip").attr("ref", &assets[&i.source]).attr("offset", fcp_time(offset, rate)).attr("name", stem(&i.source)).attr("start", "0s").attr("duration", fcp_time(dur, rate)),
            Item::Title(x) => {
                let mut n = Node::new("title").attr("ref", "r4").attr("offset", fcp_time(offset, rate)).attr("name", &x.text).attr("start", "0s").attr("duration", fcp_time(dur, rate));
                let style = format!("ts{}", x.id.replace(|c: char| !c.is_ascii_alphanumeric(), ""));
                let text = if x.sub.is_empty() { x.text.clone() } else { format!("{}\n{}", x.text, x.sub) };
                n.push(Node::new("text").child(Node::text("text-style", text).attr("ref", &style)));
                n.push(Node::new("text-style-def").attr("id", &style).child(Node::new("text-style").attr("font", "Helvetica").attr("fontSize", (t.height as f64 * 0.06).round()).attr("fontColor", "1 1 1 1").attr("alignment", "center")));
                n
            }
            Item::Other(_) => return None,
        };
        if let Some(l) = lane {
            n.attrs.insert(0, ("lane".into(), l.to_string()));
        }
        n.push(md(s.item));
        Some(n)
    };
    let transition = |offset: i64, frames: i64| Node::new("transition").attr("name", "Cross Dissolve").attr("offset", fcp_time(offset, rate)).attr("duration", fcp_time(frames, rate)).child(Node::new("filter-video").attr("ref", "r3").attr("name", "Cross Dissolve"));
    // The primary storyline: V1's items and gaps, covering the whole edit so everything else can connect to it.
    let first_video = t.tracks.iter().position(|tr| tr.kind == TrackKind::Video);
    let mut spine: Vec<(Node, i64, i64, i64)> = Vec::new(); // (element, timeline start, timeline end, local start)
    let mut pos = 0i64;
    let mut spine_nodes: Vec<Node> = Vec::new();
    if let Some(v1) = first_video {
        for s in segments(&t.tracks[v1], rate) {
            if s.lo > pos {
                spine.push((Node::new("gap").attr("name", "Gap").attr("offset", fcp_time(pos, rate)).attr("start", fcp_time(pos, rate)).attr("duration", fcp_time(s.lo - pos, rate)), pos, s.lo, pos));
            }
            if let Some((start, _, end)) = s.into {
                spine.push((transition(start, end - start), -1, -1, 0));
            }
            if let Some(n) = element(&s, s.lo, None, false) {
                // The element's local time starts at its start (in its asset's timecode).
                let local = match s.item {
                    Item::Clip(c) => s.src_lo(rate).round() as i64 + start_of(probed, &c.source, rate),
                    _ => 0,
                };
                spine.push((n, s.lo, s.hi, local));
            }
            pos = s.hi;
        }
    }
    let end = total.max(pos + 1);
    if end > pos {
        spine.push((Node::new("gap").attr("name", "Gap").attr("offset", fcp_time(pos, rate)).attr("start", fcp_time(pos, rate)).attr("duration", fcp_time(end - pos, rate)), pos, end, pos));
    }
    // Everything else connects to the storyline element under its start.
    let mut lane_up = 0i64;
    let mut lane_down = 0i64;
    for (k, track) in t.tracks.iter().enumerate() {
        if Some(k) == first_video {
            continue;
        }
        let lane = match track.kind {
            TrackKind::Video => {
                lane_up += 1;
                lane_up
            }
            TrackKind::Audio => {
                lane_down -= 1;
                lane_down
            }
        };
        let audio = track.kind == TrackKind::Audio;
        let segs = segments(track, rate);
        let mut k = 0;
        while k < segs.len() {
            // A run: segments joined by dissolves go in one secondary storyline.
            let mut j = k + 1;
            while j < segs.len() && segs[j].into.is_some() && segs[j - 1].end > segs[j].at {
                j += 1;
            }
            let first = &segs[k];
            let at = if first.into.is_some() { first.lo } else { first.at };
            let Some(parent) = spine.iter_mut().find(|(_, s, e, _)| *s <= at && at < *e) else {
                k = j;
                continue;
            };
            let local = |t: i64, p: &(Node, i64, i64, i64)| p.3 + (t - p.1);
            if j - k == 1 && first.into.is_none() {
                if let Some(n) = element(first, local(first.lo, parent), Some(lane), audio) {
                    parent.0.push(n);
                }
            } else {
                let base = first.into.map(|(s, _, _)| s).unwrap_or(first.lo).min(first.lo);
                let mut story = Node::new("spine").attr("lane", lane).attr("offset", fcp_time(local(base, parent), rate));
                for s in &segs[k..j] {
                    if let Some((start, _, end)) = s.into {
                        story.push(transition(start - base, end - start));
                    }
                    if let Some(n) = element(s, s.lo - base, None, audio) {
                        story.push(n);
                    }
                }
                parent.0.push(story);
            }
            k = j;
        }
    }
    for (n, ..) in spine {
        spine_nodes.push(n);
    }
    let mut seq_spine = Node::new("spine");
    seq_spine.children = spine_nodes;
    let mut sequence = Node::new("sequence").attr("format", "r1").attr("duration", fcp_time(end, rate)).attr("tcStart", "0s").attr("tcFormat", "NDF").attr("audioLayout", "stereo").attr("audioRate", if t.sample_rate == 44100 { "44.1k" } else { "48k" }).child(seq_spine);
    sequence.push(Node::new("metadata").child(Node::new("md").attr("key", "com.reelwright.timeline").attr("value", timeline_meta(t).to_string())));
    let mut project = Node::new("project").attr("name", name).child(sequence);
    if !t.markers.is_empty()
        && let Some(seq) = project.children.first_mut()
        && let Some(sp) = seq.children.first_mut()
    {
        for m in &t.markers {
            let at = rate.frames(m.at);
            if let Some(el) = sp.children.iter_mut().find(|n| n.name != "transition" && fcp_seconds(n.get("offset")) <= rate.seconds(at) + 1e-9 && rate.seconds(at) < fcp_seconds(n.get("offset")) + fcp_seconds(n.get("duration")) - 1e-9) {
                let local = fcp_seconds(el.get("start")) + rate.seconds(at) - fcp_seconds(el.get("offset"));
                el.push(Node::new("marker").attr("start", fcp_time(rate.frames(local), rate)).attr("duration", fcp_time(1, rate)).attr("value", &m.name).attr("note", &m.color));
            }
        }
    }
    let root = Node::new("fcpxml").attr("version", "1.10").child(resources).child(Node::new("library").child(Node::new("event").attr("name", "Reelwright").child(project)));
    super::xml::document(&root, "fcpxml")
}

struct FcpCtx {
    rate: Rate,
    /// Asset id: (source, the asset's start in seconds, has video, has audio).
    assets: HashMap<String, (String, f64, bool, bool)>,
    /// Items by lane: video lanes >= 0, audio lanes < 0, and the clips' own sound at
    /// `OWN_SOUND + lane`.
    lanes: std::collections::BTreeMap<i64, Vec<Pending>>,
    markers: Vec<Marker>,
}

/// The lanes the clips' own sound is read into (below every audio lane).
const OWN_SOUND: i64 = i64::MIN / 2;

impl FcpCtx {
    fn frames(&self, seconds: f64) -> f64 {
        seconds * self.rate.fps()
    }
    fn item(&mut self, lane: i64, i: usize) -> Option<&mut Pending> {
        self.lanes.get_mut(&lane).and_then(|v| v.get_mut(i))
    }
    /// Read a storyline's elements. `map` turns the container's local seconds into timeline seconds.
    fn storyline(&mut self, children: &[Node], map: &dyn Fn(f64) -> f64, lane: i64) {
        // The previous element's items, and a dissolve waiting for the next element (frames).
        let mut prev: Vec<(i64, usize)> = Vec::new();
        let mut waiting: Option<(f64, f64)> = None;
        for el in children {
            let offset = fcp_seconds(el.get("offset"));
            let dur = fcp_seconds(el.get("duration"));
            let start = fcp_seconds(el.get("start"));
            let at = map(offset);
            let el_lane = el.get("lane").and_then(|l| l.parse::<i64>().ok()).unwrap_or(lane);
            match el.name.as_str() {
                "transition" => {
                    let (s, e) = (self.frames(at), self.frames(at + dur));
                    // The element before ends at the cut; its handles run on to the dissolve's end.
                    for (l, i) in &prev {
                        if let Some(p) = self.item(*l, *i) {
                            p.end = p.end.max(e);
                        }
                    }
                    waiting = Some((s, e));
                    continue;
                }
                "spine" => {
                    self.storyline(&el.children, &|t| at + (t - start), el_lane);
                    prev.clear();
                    waiting = None;
                    continue;
                }
                _ => {}
            }
            let made = self.media(el, at, dur, start, el_lane);
            if let Some((s, e)) = waiting.take() {
                let rate = self.rate;
                for (l, i) in &made {
                    if let Some(p) = self.item(*l, *i) {
                        // The incoming clip starts before the cut by its handle.
                        let handle = (p.at - s).max(0.0);
                        p.at -= handle;
                        p.src -= handle * p.speed;
                        if let Item::Clip(c) = &mut p.item {
                            c.transition_in = Some(Transition::dissolve(rate.seconds((e - s).round() as i64)));
                        }
                    }
                }
            }
            // Items connected to this one, in its local time.
            let connected: Vec<Node> = el.children.iter().filter(|c| c.get("lane").is_some()).cloned().collect();
            self.storyline(&connected, &|t| at + (t - start), el_lane);
            prev = made;
        }
    }
    /// The items one element makes (a clip's picture and its own sound, a title, a still).
    fn media(&mut self, el: &Node, at: f64, dur: f64, start: f64, lane: i64) -> Vec<(i64, usize)> {
        let kept = el
            .first("metadata")
            .and_then(|m| m.all("md").find(|d| d.get("key") == Some("com.reelwright.item")))
            .and_then(|d| d.get("value"))
            .and_then(|v| serde_json::from_str::<Value>(v).ok());
        let enabled = el.get("enabled") != Some("0");
        let (at_f, end_f) = (self.frames(at), self.frames(at + dur));
        let mut out = Vec::new();
        let mut push = |ctx: &mut Self, lane: i64, mut item: Item, src: f64, speed: f64| {
            restore(&mut item, kept.as_ref());
            let v = ctx.lanes.entry(lane).or_default();
            v.push(Pending { item, at: at_f, end: end_f, src, speed });
            out.push((lane, v.len() - 1));
        };
        let still = |source: String| Item::Image(Image { id: String::new(), source, at: 0.0, duration: 0.0, x: 0.0, y: 0.0, w: 0.0, h: 0.0, opacity: 1.0, extra: Map::new() });
        match el.name.as_str() {
            "asset-clip" | "video" | "audio" => {
                let Some((source, a_start, has_v, has_a)) = el.get("ref").and_then(|r| self.assets.get(r)).cloned() else { return out };
                let speed = el
                    .first("timeMap")
                    .map(|m| m.all("timept").collect::<Vec<_>>())
                    .filter(|p| p.len() >= 2)
                    .map(|p| {
                        let (t0, v0) = (fcp_seconds(p[0].get("time")), fcp_seconds(p[0].get("value")));
                        let (t1, v1) = (fcp_seconds(p[p.len() - 1].get("time")), fcp_seconds(p[p.len() - 1].get("value")));
                        if t1 > t0 { (v1 - v0) / (t1 - t0) } else { 1.0 }
                    })
                    .filter(|s| *s > 0.0)
                    .unwrap_or(1.0);
                let src = self.frames(start - a_start);
                if super::is_image(&source) || kept.as_ref().and_then(|k| k.get("kind")).and_then(Value::as_str) == Some("image") {
                    push(self, lane, still(source), 0.0, 1.0);
                    return out;
                }
                let enable = el.get("srcEnable").unwrap_or("all");
                let mut clip = new_clip(source);
                clip.muted = !enabled;
                if lane < 0 || el.name == "audio" || enable == "audio" {
                    if has_a || el.name == "audio" {
                        push(self, lane.min(-1), Item::Clip(clip), src, speed);
                    }
                } else {
                    if has_v || el.name == "video" {
                        push(self, lane, Item::Clip(clip.clone()), src, speed);
                    }
                    if has_a && enable == "all" && el.name == "asset-clip" {
                        // The clip's own sound: a track of its own, linked by the reading's pairing.
                        push(self, OWN_SOUND + lane, Item::Clip(clip), src, speed);
                    }
                }
            }
            "title" => {
                let joined: String = el.first("text").map(|t| t.all("text-style").map(|s| s.text.as_str()).collect()).unwrap_or_default();
                let (text, sub) = match joined.split_once('\n') {
                    Some((a, b)) => (a.to_owned(), b.to_owned()),
                    None => (joined, String::new()),
                };
                let title = Item::Title(Title { id: String::new(), text, sub, style: "title".into(), pos: "bc".into(), at: 0.0, duration: 0.0, anim: "fade".into(), extra: Map::new() });
                push(self, lane, title, 0.0, 1.0);
            }
            "clip" | "ref-clip" | "sync-clip" | "mc-clip" => {
                // A container: its own media (no lane) is this element's picture and sound.
                for c in el.children.iter().filter(|c| matches!(c.name.as_str(), "video" | "audio" | "asset-clip") && c.get("lane").is_none()) {
                    let c_at = at + (fcp_seconds(c.get("offset")) - start);
                    out.extend(self.media(c, c_at, dur, fcp_seconds(c.get("start")), lane));
                }
            }
            _ => {}
        }
        out
    }
}

/// Read an FCPXML document.
pub fn read_fcpxml(film: &Path, text: &str) -> Result<Timeline> {
    let root = super::xml::parse(text).map_err(|e| bad(format!("The FCPXML isn't valid XML: {e}")))?;
    if root.name != "fcpxml" {
        return Err(bad("That isn't an FCPXML document."));
    }
    let resources = root.first("resources");
    let formats: HashMap<&str, &Node> = resources.into_iter().flat_map(|r| r.all("format")).filter_map(|f| Some((f.get("id")?, f))).collect();
    let sequence = root.descendants().into_iter().find(|n| n.name == "sequence").ok_or_else(|| bad("The FCPXML has no sequence (project)."))?;
    let kept = sequence
        .first("metadata")
        .and_then(|m| m.all("md").find(|d| d.get("key") == Some("com.reelwright.timeline")))
        .and_then(|d| d.get("value"))
        .and_then(|v| serde_json::from_str::<Value>(v).ok());
    let mut t = Timeline { tracks: Vec::new(), ..Timeline::default() };
    if let Some(f) = sequence.get("format").and_then(|id| formats.get(id)) {
        let fd = fcp_seconds(f.get("frameDuration"));
        if fd > 0.0 {
            t.fps = Rate::of(1.0 / fd).label();
        }
        if let (Some(w), Some(h)) = (f.get("width").and_then(|w| w.parse().ok()), f.get("height").and_then(|h| h.parse().ok())) {
            (t.width, t.height) = (w, h);
        }
    }
    t.sample_rate = match sequence.get("audioRate") {
        Some("44.1k") => 44100,
        Some("32k") => 32000,
        Some("96k") => 96000,
        _ => 48000,
    };
    if let Some(k) = &kept {
        t.fps = k.get("fps").and_then(Value::as_f64).unwrap_or(t.fps);
        t.sample_rate = k.get("sample_rate").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(t.sample_rate);
        if let Some(Value::Object(x)) = k.get("extra") {
            t.extra = x.clone();
        }
    }
    let rate = t.rate();
    let mut assets = HashMap::new();
    for a in resources.into_iter().flat_map(|r| r.all("asset")) {
        let Some(id) = a.get("id") else { continue };
        let src = a.first("media-rep").and_then(|m| m.get("src")).or(a.get("src")).unwrap_or("");
        let Some(path) = url_path(src) else { continue };
        assets.insert(id.to_owned(), (source_name(film, &path), fcp_seconds(a.get("start")), a.get("hasVideo") == Some("1"), a.get("hasAudio") == Some("1")));
    }
    let tc_start = fcp_seconds(sequence.get("tcStart"));
    let spine = sequence.first("spine").ok_or_else(|| bad("The FCPXML sequence has no storyline."))?;
    let mut ctx = FcpCtx { rate, assets, lanes: Default::default(), markers: Vec::new() };
    ctx.storyline(&spine.children, &|t| t - tc_start, 0);
    for el in &spine.children {
        for m in el.all("marker") {
            let at = fcp_seconds(el.get("offset")) - tc_start + fcp_seconds(m.get("start")) - fcp_seconds(el.get("start"));
            ctx.markers.push(Marker { at: rate.snap(at), name: m.get("value").unwrap_or("").to_owned(), color: m.get("note").unwrap_or("").to_owned(), extra: Map::new() });
        }
    }
    // Lanes become tracks: video lanes bottom to top, then the clips' own sound, then audio lanes downwards.
    let kept_tracks: Vec<Value> = kept.as_ref().and_then(|k| k.get("tracks")).and_then(Value::as_array).cloned().unwrap_or_default();
    let of = |kind: &str| kept_tracks.iter().filter(|k| k.get("kind").and_then(Value::as_str) == Some(kind)).collect::<Vec<_>>();
    let (kept_video, kept_audio) = (of("video"), of("audio"));
    let named = |kept: Option<&&Value>, kind: TrackKind| {
        let mut tr = Track::new(kept.and_then(|k| k.get("id")).and_then(Value::as_str).unwrap_or(""), kind);
        tr.name = String::new();
        if let Some(k) = kept {
            tr.name = k.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
            tr.muted = k.get("muted").and_then(Value::as_bool).unwrap_or(false);
            tr.locked = k.get("locked").and_then(Value::as_bool).unwrap_or(false);
            if let Some(Value::Object(x)) = k.get("extra") {
                tr.extra = x.clone();
            }
        }
        tr
    };
    let lanes = std::mem::take(&mut ctx.lanes);
    let (mut video, mut own, mut audio) = (Vec::new(), Vec::new(), Vec::new());
    for (lane, items) in lanes {
        if lane >= 0 {
            video.push(items);
        } else if lane < OWN_SOUND / 2 {
            own.push(items);
        } else {
            audio.push((lane, items));
        }
    }
    audio.sort_by_key(|(l, _)| -l);
    let mut draft = Draft::default();
    for (k, items) in video.into_iter().enumerate() {
        draft.tracks.push((named(kept_video.get(k), TrackKind::Video), items));
    }
    for (k, items) in own.into_iter().chain(audio.into_iter().map(|(_, i)| i)).enumerate() {
        draft.tracks.push((named(kept_audio.get(k), TrackKind::Audio), items));
    }
    t.markers = ctx.markers;
    Ok(assemble(t, draft))
}

// ---------------------------------------------------------------- Premiere (FCP7 XML, xmeml)

fn xml_rate(rate: Rate) -> Node {
    Node::new("rate").child(Node::text("timebase", rate.timebase())).child(Node::text("ntsc", if rate.ntsc() { "TRUE" } else { "FALSE" }))
}

/// Premiere's file URL: `file://localhost/C%3a/...`, or `file://server/share/...` for a share.
fn premiere_url(path: &Path) -> String {
    let plain = plain_path(path).to_string_lossy().replace('\\', "/");
    let (mut s, rest) = match plain.strip_prefix("//") {
        Some(share) => (String::from("file://"), share),
        None => (String::from("file://localhost/"), plain.trim_start_matches('/')),
    };
    for c in rest.chars() {
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '/' | '-' | '_' | '.' | '~' => s.push(c),
            ':' => s.push_str("%3a"),
            c => {
                let mut b = [0u8; 4];
                for byte in c.encode_utf8(&mut b).bytes() {
                    s.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    s
}

/// The edit as Premiere Pro's FCP7 XML (xmeml version 4).
pub fn write_xmeml(film: &Path, t: &Timeline, name: &str, probed: &Probed) -> String {
    let rate = t.rate();
    let total = rate.frames(t.duration());
    let mut files: HashMap<String, String> = HashMap::new();
    let mut ids: HashMap<String, String> = HashMap::new(); // item id -> clipitem id
    let mut place: HashMap<String, (usize, usize, &'static str)> = HashMap::new(); // item id -> (track index, clip index, mediatype)
    let mut n = 0;
    let (mut vt, mut at_) = (0, 0);
    for track in &t.tracks {
        let (kind, k) = match track.kind {
            TrackKind::Video => {
                vt += 1;
                ("video", vt)
            }
            TrackKind::Audio => {
                at_ += 1;
                ("audio", at_)
            }
        };
        let mut ci = 0;
        for s in segments(track, rate) {
            if let Item::Clip(c) = s.item {
                n += 1;
                ci += 1;
                ids.insert(c.id.clone(), format!("clipitem-{n}"));
                place.insert(c.id.clone(), (k, ci, kind));
            }
        }
    }
    let mut file_node = |source: &str| -> Node {
        if let Some(id) = files.get(source) {
            return Node::new("file").attr("id", id);
        }
        let id = format!("file-{}", files.len() + 1);
        files.insert(source.to_owned(), id.clone());
        let m = probed.get(source);
        let mut media = Node::new("media");
        if m.is_none_or(|m| m.video) {
            media.push(Node::new("video").child(Node::new("samplecharacteristics").child(xml_rate(rate)).child(Node::text("width", m.map(|m| m.width).filter(|w| *w > 0).unwrap_or(t.width))).child(Node::text("height", m.map(|m| m.height).filter(|h| *h > 0).unwrap_or(t.height)))));
        }
        if m.is_none_or(|m| m.audio) {
            media.push(Node::new("audio").child(Node::new("samplecharacteristics").child(Node::text("depth", 16)).child(Node::text("samplerate", t.sample_rate))).child(Node::text("channelcount", 2)));
        }
        Node::new("file")
            .attr("id", &id)
            .child(Node::text("name", file_name(source)))
            .child(Node::text("pathurl", premiere_url(&source_path(film, source))))
            .child(xml_rate(rate))
            .child(Node::text("duration", source_frames(t, source, probed)))
            .child(media)
    };
    let mut video = Node::new("video").child(Node::new("format").child(
        Node::new("samplecharacteristics")
            .child(xml_rate(rate))
            .child(Node::text("width", t.width))
            .child(Node::text("height", t.height))
            .child(Node::text("anamorphic", "FALSE"))
            .child(Node::text("pixelaspectratio", "square"))
            .child(Node::text("fielddominance", "none")),
    ));
    let mut audio = Node::new("audio")
        .child(Node::text("numOutputChannels", 2))
        .child(Node::new("format").child(Node::new("samplecharacteristics").child(Node::text("depth", 16)).child(Node::text("samplerate", t.sample_rate))));
    for track in &t.tracks {
        let kind = if track.kind == TrackKind::Video { "video" } else { "audio" };
        let mut tr = Node::new("track");
        for s in segments(track, rate) {
            let Item::Clip(c) = s.item else { continue };
            if let Some((start, _, end)) = s.into {
                tr.push(
                    Node::new("transitionitem")
                        .child(xml_rate(rate))
                        .child(Node::text("start", start))
                        .child(Node::text("end", end))
                        .child(Node::text("alignment", if s.lo == start { "start-black" } else { "center" }))
                        .child(
                            Node::new("effect")
                                .child(Node::text("name", if kind == "video" { "Cross Dissolve" } else { "Cross Fade (+3dB)" }))
                                .child(Node::text("effectid", if kind == "video" { "Cross Dissolve" } else { "KGAudioTransCrossFade3dB" }))
                                .child(Node::text("effectcategory", if kind == "video" { "Dissolve" } else { "crossfade" }))
                                .child(Node::text("effecttype", "transition"))
                                .child(Node::text("mediatype", kind)),
                        ),
                );
            }
            let src = s.src_lo(rate).round() as i64;
            let src_out = (s.src_lo(rate) + (s.hi - s.lo) as f64 * c.speed).round() as i64;
            let mut ci = Node::new("clipitem")
                .attr("id", &ids[&c.id])
                .child(Node::text("name", stem(&c.source)))
                .child(Node::text("enabled", if c.muted { "FALSE" } else { "TRUE" }))
                .child(Node::text("duration", source_frames(t, &c.source, probed)))
                .child(xml_rate(rate))
                .child(Node::text("start", s.lo))
                .child(Node::text("end", s.hi))
                .child(Node::text("in", src))
                .child(Node::text("out", src_out))
                .child(file_node(&c.source));
            if kind == "audio" {
                ci.push(Node::new("sourcetrack").child(Node::text("mediatype", "audio")).child(Node::text("trackindex", 1)));
            }
            if (c.speed - 1.0).abs() > 1e-9 {
                ci.push(
                    Node::new("filter").child(
                        Node::new("effect")
                            .child(Node::text("name", "Time Remap"))
                            .child(Node::text("effectid", "timeremap"))
                            .child(Node::text("effectcategory", "motion"))
                            .child(Node::text("effecttype", "motion"))
                            .child(Node::text("mediatype", "video"))
                            .child(Node::new("parameter").child(Node::text("parameterid", "speed")).child(Node::text("name", "speed")).child(Node::text("value", c.speed * 100.0))),
                    ),
                );
            }
            if let Some(partner) = c.link.as_ref().filter(|l| ids.contains_key(*l)) {
                for who in [&c.id, partner] {
                    let (track, clip, media) = place[who];
                    ci.push(Node::new("link").child(Node::text("linkclipref", &ids[who])).child(Node::text("mediatype", media)).child(Node::text("trackindex", track)).child(Node::text("clipindex", clip)));
                }
            }
            tr.push(ci);
        }
        if track.kind == TrackKind::Video {
            video.push(tr);
        } else {
            audio.push(tr);
        }
    }
    let sequence = Node::new("sequence")
        .attr("id", "sequence-1")
        .child(Node::text("name", name))
        .child(Node::text("duration", total))
        .child(xml_rate(rate))
        .child(Node::new("timecode").child(xml_rate(rate)).child(Node::text("string", "00:00:00:00")).child(Node::text("frame", 0)).child(Node::text("displayformat", "NDF")))
        .child(Node::new("media").child(video).child(audio));
    super::xml::document(&Node::new("xmeml").attr("version", "4").child(sequence), "xmeml")
}

fn xml_rate_of(n: Option<&Node>) -> Option<Rate> {
    let n = n?;
    let base: f64 = n.value("timebase")?.parse().ok()?;
    let ntsc = n.value("ntsc").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    Some(if ntsc { Rate { num: base as u32 * 1000, den: 1001 } } else { Rate::of(base) })
}

/// Read Premiere's FCP7 XML (xmeml).
pub fn read_xmeml(film: &Path, text: &str) -> Result<Timeline> {
    let root = super::xml::parse(text).map_err(|e| bad(format!("The XML isn't valid: {e}")))?;
    if root.name != "xmeml" {
        return Err(bad("That isn't a Premiere (FCP7 XML) document."));
    }
    let sequence = root.descendants().into_iter().find(|n| n.name == "sequence").ok_or_else(|| bad("The XML has no sequence."))?;
    let mut t = Timeline { tracks: Vec::new(), ..Timeline::default() };
    let rate = xml_rate_of(sequence.first("rate")).unwrap_or(Rate { num: 30, den: 1 });
    t.fps = rate.label();
    let media = sequence.first("media").ok_or_else(|| bad("The sequence has no media."))?;
    if let Some(sc) = media.first("video").and_then(|v| v.first("format")).and_then(|f| f.first("samplecharacteristics"))
        && let (Some(w), Some(h)) = (sc.value("width").and_then(|w| w.parse().ok()), sc.value("height").and_then(|h| h.parse().ok()))
    {
        (t.width, t.height) = (w, h);
    }
    if let Some(sr) = media.first("audio").and_then(|a| a.first("format")).and_then(|f| f.first("samplecharacteristics")).and_then(|s| s.value("samplerate")).and_then(|s| s.parse().ok()) {
        t.sample_rate = sr;
    }
    // Files are described once and referred to by id after.
    let mut files: HashMap<String, String> = HashMap::new();
    for f in sequence.descendants().into_iter().filter(|n| n.name == "file") {
        if let (Some(id), Some(url)) = (f.get("id"), f.value("pathurl"))
            && let Some(path) = url_path(url)
        {
            files.insert(id.to_owned(), source_name(film, &path));
        }
    }
    let num = |n: &Node, k: &str| n.value(k).and_then(|v| v.parse::<f64>().ok());
    let mut draft = Draft::default();
    for (kind, el) in [(TrackKind::Video, media.first("video")), (TrackKind::Audio, media.first("audio"))] {
        for track in el.into_iter().flat_map(|e| e.all("track")) {
            let mut items: Vec<Pending> = Vec::new();
            let mut waiting: Option<(f64, f64)> = None;
            let mut last_clip_end: Option<f64> = None;
            for el in &track.children {
                match el.name.as_str() {
                    "transitionitem" => {
                        let (s, e) = (num(el, "start").unwrap_or(0.0), num(el, "end").unwrap_or(0.0));
                        if let (Some(end), Some(p)) = (last_clip_end, items.last_mut())
                            && end > s
                        {
                            p.end = p.end.max(e);
                        }
                        waiting = Some((s, e));
                    }
                    "clipitem" => {
                        let Some(source) = el.first("file").and_then(|f| f.get("id")).and_then(|id| files.get(id)).cloned() else { continue };
                        let (mut start, mut end) = (num(el, "start").unwrap_or(0.0), num(el, "end").unwrap_or(0.0));
                        let (cin, cout) = (num(el, "in").unwrap_or(0.0), num(el, "out").unwrap_or(0.0));
                        // -1 means "at the transition": the cut is in the transition's middle.
                        if start < 0.0
                            && let Some((s, e)) = waiting
                        {
                            start = ((s + e) / 2.0).floor();
                        }
                        if end < 0.0 {
                            end = start + (cout - cin);
                        }
                        let speed = el
                            .descendants()
                            .into_iter()
                            .find(|n| n.name == "parameter" && n.value("parameterid") == Some("speed"))
                            .and_then(|p| p.value("value"))
                            .and_then(|v| v.parse::<f64>().ok())
                            .map(|v| v / 100.0)
                            .filter(|s| *s > 0.0)
                            .unwrap_or_else(|| if end > start && cout > cin { (cout - cin) / (end - start) } else { 1.0 });
                        let mut clip = new_clip(source);
                        clip.muted = el.value("enabled").is_some_and(|v| v.eq_ignore_ascii_case("false"));
                        let mut p = Pending { item: Item::Clip(clip), at: start, end, src: cin, speed };
                        if let Some((s, e)) = waiting.take() {
                            let handle = (start - s).max(0.0);
                            p.at -= handle;
                            p.src -= handle * speed;
                            if let Item::Clip(c) = &mut p.item {
                                c.transition_in = Some(Transition::dissolve(rate.seconds((e - s).round() as i64)));
                            }
                        }
                        last_clip_end = Some(end);
                        items.push(p);
                    }
                    _ => {}
                }
            }
            draft.tracks.push((Track::new("", kind), items));
        }
    }
    Ok(assemble(t, draft))
}

// ---------------------------------------------------------------- CMX 3600 EDL

/// Non-drop timecode for a frame count at the rate's whole-number base.
pub(super) fn timecode(frames: i64, rate: Rate) -> String {
    let base = rate.timebase().max(1) as i64;
    let f = frames.max(0);
    format!("{:02}:{:02}:{:02}:{:02}", f / (base * 3600), (f / (base * 60)) % 60, (f / base) % 60, f % base)
}

/// Frames from a timecode (`;` or a drop-frame header mean drop-frame counting at 29.97/59.94).
fn tc_frames(tc: &str, rate: Rate, drop: bool) -> Option<i64> {
    let drop = drop || tc.contains(';');
    let parts: Vec<i64> = tc.split([':', ';', '.']).map(|p| p.parse().ok()).collect::<Option<Vec<_>>>()?;
    let [h, m, s, f] = parts[..] else { return None };
    let base = rate.timebase().max(1) as i64;
    let mut frames = ((h * 60 + m) * 60 + s) * base + f;
    if drop && rate.ntsc() {
        let d = base / 15; // frames dropped each minute (2 at 30, 4 at 60)
        let minutes = h * 60 + m;
        frames -= d * (minutes - minutes / 10);
    }
    Some(frames)
}

/// The timecode in a line of ffmpeg's description of a file (`timecode        : 01:00:00:00`).
pub(super) fn timecode_tag(line: &str) -> Option<String> {
    let tc = line.trim().strip_prefix("timecode")?.trim_start().strip_prefix(':')?.trim();
    let parts: Vec<&str> = tc.split([':', ';', '.']).collect();
    (parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then(|| tc.to_owned())
}

/// Where a file's own time starts, in frames at the edit's rate, for OTIO and FCPXML (times in
/// seconds): its camera's start timecode counted at the file's own rate. A rate within 0.01 of
/// the edit's is the edit's (ffmpeg prints 23.976 as 23.98).
fn media_start(m: &Media, rate: Rate) -> Option<i64> {
    let own = m.fps.filter(|f| *f > 0.0 && (f - rate.fps()).abs() >= 0.01).map(Rate::of).unwrap_or(rate);
    let frames = tc_frames(m.timecode.as_deref()?, own, false)?;
    Some(rate.frames(own.seconds(frames)))
}

/// A file's start timecode as an EDL writes it: the same label (hours, minutes, seconds,
/// frames) counted at the edit's rate, since an EDL has one rate for all its timecode.
fn media_label(m: &Media, rate: Rate) -> Option<i64> {
    tc_frames(m.timecode.as_deref()?, rate, false)
}

/// A source's start in frames at the edit's rate (0 when it has no timecode), for OTIO and
/// FCPXML exports: other editors read source times in the file's own time.
fn start_of(probed: &Probed, source: &str, rate: Rate) -> i64 {
    probed.get(source).and_then(|m| media_start(m, rate)).unwrap_or(0)
}

/// A source's start timecode label in frames at the edit's rate (0 when it has none), for EDLs.
fn label_of(probed: &Probed, source: &str, rate: Rate) -> i64 {
    probed.get(source).and_then(|m| media_label(m, rate)).unwrap_or(0)
}

/// Where an EDL source's times start (frames at the edit's rate), given the source times the EDL
/// plays from it (`used`, in and out, read as the camera's timecode is: drop-frame or not).
/// - The camera's start timecode, when ffmpeg reports one and the times are at or after it; or
///   a day earlier when they wrap past midnight and then fit in the file.
/// - Else 0 when the times fit in the file counted from its start (an EDL from a tool that
///   ignores timecode), or, with the file's length unknown, when they are under an hour.
/// - Else the earliest time used: the file is taken to start there.
fn edl_source_start(m: Option<&Media>, used: &[(i64, i64)], rate: Rate) -> i64 {
    let df = m.and_then(|m| m.timecode.as_deref()).is_some_and(|tc| tc.contains(';'));
    let hour = tc_frames("01:00:00:00", rate, df).unwrap_or(1).max(1);
    let first = used.iter().map(|u| u.0).min().unwrap_or(0);
    let last = used.iter().map(|u| u.1).max().unwrap_or(0);
    let len = m.filter(|m| m.seconds > 0.0).map(|m| rate.frames(m.seconds));
    // The used times, counted from `start`, are in the file.
    let fits = |start: i64| {
        first >= start
            && match len {
                Some(len) => last - start <= len + 1,
                None => first - start < hour,
            }
    };
    if let Some(start) = m.and_then(|m| media_label(m, rate)) {
        if first >= start {
            return start;
        }
        if fits(start - 24 * hour) {
            return start - 24 * hour;
        }
    }
    if fits(0) { 0 } else { first }
}

/// The edit's first video track as a CMX 3600 EDL. Clip names and whole file paths are in
/// comments, as Resolve and Premiere read them. The exact rate (29.97 and 30 share a timecode)
/// rides in a comment of the first event: strict readers allow only TITLE and FCM before it.
/// Source times are in each file's own timecode, when its camera wrote one.
pub fn write_edl(film: &Path, t: &Timeline, name: &str, probed: &Probed) -> String {
    let rate = t.rate();
    let mut s = format!("TITLE: {name}\nFCM: NON-DROP FRAME\n\n");
    let Some(track) = t.tracks.iter().find(|tr| tr.kind == TrackKind::Video) else { return s };
    let mut n = 0;
    let segs = segments(track, rate);
    let tc = |f: i64| timecode(f, rate);
    for (k, seg) in segs.iter().enumerate() {
        let Item::Clip(c) = seg.item else { continue };
        n += 1;
        // An EDL dissolve starts at the cut, so the clip before ends where this one starts.
        let rec_in = seg.at;
        let rec_out = segs.get(k + 1).filter(|next| next.into.is_some() && next.clip().is_some() && next.at < seg.end).map(|next| next.at).unwrap_or(seg.end);
        let src_in = rate.frames(c.src_in) + label_of(probed, &c.source, rate);
        // The source side spans the media played: at 2x, twice the record length (M2 gives the speed).
        let src_out = src_in + ((rec_out - rec_in) as f64 * c.speed).round() as i64;
        let line = |n: i64, reel: &str, how: &str, a: i64, b: i64, c: i64, d: i64| format!("{n:03}  {reel:<8} V     {how:<8} {} {} {} {}\n", tc(a), tc(b), tc(c), tc(d));
        let source = plain_path(&source_path(film, &c.source)).to_string_lossy().replace('\\', "/");
        match seg.into {
            Some((start, _, end)) => {
                let d = end - start;
                let from = (k > 0).then(|| &segs[k - 1]).filter(|p| p.clip().is_some() && p.end > seg.at);
                match from.and_then(|p| p.clip().map(|pc| (p, pc))) {
                    Some((p, pc)) => {
                        let at = rate.frames(pc.src_in) + label_of(probed, &pc.source, rate) + ((seg.at - p.at) as f64 * pc.speed).round() as i64;
                        s.push_str(&line(n, "AX", "C", at, at, rec_in, rec_in));
                    }
                    None => s.push_str(&line(n, "BL", "C", 0, 0, rec_in, rec_in)),
                }
                s.push_str(&line(n, "AX", &format!("D    {d:03}"), src_in, src_out, rec_in, rec_out));
                if let Some(pc) = from.and_then(|p| p.clip()) {
                    s.push_str(&format!("* FROM CLIP NAME: {}\n", file_name(&pc.source)));
                }
                s.push_str(&format!("* TO CLIP NAME: {}\n", file_name(&c.source)));
            }
            None => {
                s.push_str(&line(n, "AX", "C", src_in, src_out, rec_in, rec_out));
                s.push_str(&format!("* FROM CLIP NAME: {}\n", file_name(&c.source)));
            }
        }
        if (c.speed - 1.0).abs() > 1e-9 {
            s.push_str(&format!("M2   AX       {:05.1}                {}\n", rate.timebase() as f64 * c.speed, tc(src_in)));
        }
        s.push_str(&format!("* SOURCE FILE: {source}\n"));
        if n == 1 {
            s.push_str(&format!("* FPS: {}\n", rate.label()));
        }
        s.push('\n');
    }
    s
}

/// A file the edit can name for a clip in an EDL: its whole path when given, else a file of
/// that name in the film's assets/, out/ or the film itself.
fn edl_source(film: &Path, name: &str, path: Option<&str>) -> String {
    if let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) {
        return source_name(film, Path::new(p));
    }
    for dir in ["assets", "out", ""] {
        let candidate = if dir.is_empty() { film.join(name) } else { film.join(dir).join(name) };
        if candidate.is_file() {
            return source_name(film, &candidate);
        }
    }
    format!("assets/{name}")
}

/// Read a CMX 3600 EDL's video events. `fps` is the edit's rate when the EDL doesn't say (a
/// "* FPS:" comment anywhere does; a drop-frame header means 29.97 or 59.94). `probe` tells each
/// file's start timecode.
pub fn read_edl(film: &Path, text: &str, fps: f64, probe: impl Fn(&Path) -> Option<Media>) -> Result<Timeline> {
    let drop = text.lines().any(|l| l.trim().eq_ignore_ascii_case("FCM: DROP FRAME"));
    let said = text.lines().filter_map(|l| l.trim().strip_prefix("* FPS:").and_then(|f| f.trim().parse::<f64>().ok())).next_back();
    let fps = match said {
        Some(f) => f,
        // Drop-frame timecode exists only at 29.97 and 59.94.
        None if drop && !Rate::of(fps).ntsc() => {
            if fps > 45.0 { 59.94 } else { 29.97 }
        }
        None => fps,
    };
    let t = Timeline { fps: Rate::of(fps).label(), tracks: Vec::new(), ..Timeline::default() };
    let rate = t.rate();
    struct Event {
        reel: String,
        how: String,
        /// A dissolve or wipe's length in frames ("D    030").
        dur: Option<i64>,
        /// Source in and out as written: they are read in the file's own timecode, below.
        src: [String; 2],
        /// Record in and out, in frames.
        rec: [i64; 2],
        from_name: Option<String>,
        to_name: Option<String>,
        file: Option<String>,
        speed: Option<f64>,
    }
    // Events in order, each one line or two (a dissolve's "from" and "to").
    let mut events: Vec<(String, Vec<Event>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(c) = line.trim().strip_prefix('*') {
            let c = c.trim();
            let Some(last) = events.last_mut().and_then(|(_, e)| e.last_mut()) else { continue };
            if let Some(v) = c.strip_prefix("FROM CLIP NAME:") {
                last.from_name = Some(v.trim().to_owned());
            } else if let Some(v) = c.strip_prefix("TO CLIP NAME:") {
                last.to_name = Some(v.trim().to_owned());
            } else if let Some(v) = c.strip_prefix("SOURCE FILE:") {
                last.file = Some(v.trim().to_owned());
            }
            continue;
        }
        if words.first() == Some(&"M2") && words.len() >= 3 {
            if let (Some(last), Ok(f)) = (events.last_mut().and_then(|(_, e)| e.last_mut()), words[2].parse::<f64>()) {
                last.speed = Some(f / rate.timebase().max(1) as f64);
            }
            continue;
        }
        if words.len() < 8 || !words[0].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let tcs = &words[words.len() - 4..];
        let (Some(rec_in), Some(rec_out)) = (tc_frames(tcs[2], rate, drop), tc_frames(tcs[3], rate, drop)) else { continue };
        if tcs[..2].iter().any(|w| tc_frames(w, rate, drop).is_none()) {
            continue;
        }
        let dur = (words.len() >= 9).then(|| words[4].parse::<i64>().ok()).flatten();
        let src = [tcs[0].to_owned(), tcs[1].to_owned()];
        let event = Event { reel: words[1].to_owned(), how: words[3].to_owned(), dur, src, rec: [rec_in, rec_out], from_name: None, to_name: None, file: None, speed: None };
        // Only picture: the track field names V (V, B, AA/V ...).
        if !words[2].contains('V') && words[2] != "B" {
            continue;
        }
        match events.last_mut() {
            Some((num, list)) if *num == words[0] => list.push(event),
            _ => events.push((words[0].to_owned(), vec![event])),
        }
    }
    // The record side starts at the edit's start. Resolve and Premiere start theirs at
    // 01:00:00:00, so the whole hours before the first event are taken off; or, when the first
    // event is more than ten minutes past the hour (bars and a slate before the hour), all the
    // time before it.
    let hour = tc_frames("01:00:00:00", rate, drop).unwrap_or(1).max(1);
    let ten = tc_frames("00:10:00:00", rate, drop).unwrap_or(1);
    let first = events.iter().flat_map(|(_, list)| list.iter()).map(|e| e.rec[0]).min().unwrap_or(0);
    let rec_start = if first - first / hour * hour > ten { first } else { first / hour * hour };
    // The picture events, each with the file it plays.
    let played: Vec<(Vec<Event>, String)> = events
        .into_iter()
        .filter_map(|(_, list)| {
            let to = list.last()?;
            if to.reel == "BL" || to.reel.eq_ignore_ascii_case("BLACK") {
                return None;
            }
            let name = to.to_name.clone().or_else(|| to.from_name.clone()).unwrap_or_else(|| to.reel.clone());
            let source = edl_source(film, &name, to.file.as_deref());
            Some((list, source))
        })
        .collect();
    // The source side is in each file's own timecode (a camera's, often the time of day), read
    // as drop-frame when it says so (`;`), or when the header does and the camera's own timecode,
    // if known, is drop-frame too. Each file's start, and whether to read its times drop-frame.
    let mut starts: HashMap<String, (i64, bool)> = HashMap::new();
    for (_, source) in &played {
        if !starts.contains_key(source) {
            let media = probe(&source_path(film, source));
            let df = drop && media.as_ref().and_then(|m| m.timecode.as_deref()).is_none_or(|tc| tc.contains(';'));
            let frames = |w: &str| tc_frames(w, rate, df).unwrap_or(0);
            let used: Vec<(i64, i64)> = played.iter().filter(|(_, s)| s == source).filter_map(|(list, _)| list.last()).map(|e| (frames(&e.src[0]), frames(&e.src[1]))).collect();
            starts.insert(source.clone(), (edl_source_start(media.as_ref(), &used, rate), df));
        }
    }
    let mut items: Vec<Pending> = Vec::new();
    for (list, source) in played {
        let Some(to) = list.last() else { continue };
        let (start, df) = starts[&source];
        let src_in = tc_frames(&to.src[0], rate, df).unwrap_or(0) - start;
        let (rec_in, rec_out) = (to.rec[0] - rec_start, to.rec[1] - rec_start);
        let speed = to.speed.filter(|s| *s > 0.0).unwrap_or(1.0);
        let mut p = Pending { item: Item::Clip(new_clip(source)), at: rec_in as f64, end: rec_out as f64, src: src_in as f64, speed };
        if to.how.starts_with('D') && list.len() == 2 {
            let d = to.dur.unwrap_or(0);
            if let Item::Clip(c) = &mut p.item {
                c.transition_in = Some(Transition::dissolve(rate.seconds(d)));
            }
            // The clip before runs on under the dissolve, when the dissolve is from it.
            let from = &list[0];
            if from.reel != "BL"
                && let Some(prev) = items.last_mut()
                && (prev.end - rec_in as f64).abs() < 0.5
            {
                prev.end += d as f64;
            }
        }
        items.push(p);
    }
    let mut draft = Draft::default();
    draft.tracks.push((Track::new("V1", TrackKind::Video), items));
    let mut t = assemble(t, draft);
    t.tracks.push(Track::new("A1", TrackKind::Audio));
    Ok(t)
}

// ---------------------------------------------------------------- the commands

/// What a probe says about each source the edit names (for media lengths other editors want).
pub fn probe_sources(film: &Path, t: &Timeline, probe: impl Fn(&Path) -> Option<Media>) -> Probed {
    let mut out = Probed::new();
    for item in t.tracks.iter().flat_map(|tr| tr.items.iter()) {
        if let Item::Clip(c) = item
            && !out.contains_key(&c.source)
            && let Some(m) = probe(&source_path(film, &c.source))
        {
            out.insert(c.source.clone(), m);
        }
    }
    out
}

/// The edit in another editor's format.
pub fn write(film: &Path, t: &Timeline, to: Kind, probed: &Probed) -> String {
    let name = film.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Reelwright edit".into());
    match to {
        Kind::Otio => write_otio(film, t, &name, probed),
        Kind::Fcpxml => write_fcpxml(film, t, &name, probed),
        Kind::Xml => write_xmeml(film, t, &name, probed),
        Kind::Edl => write_edl(film, t, &name, probed),
    }
}

/// Export the film's edit to `out/<film>.<ext>`; returns that path, film-relative.
pub fn export(film: &Path, to: Kind, probe: impl Fn(&Path) -> Option<Media>) -> Result<String> {
    let opened = super::load(film)?;
    let t = opened.timeline.ok_or_else(|| StudioError::new("timeline", "There is no edit yet", "This film has no timeline to export.", "Start an edit first."))?;
    let probed = probe_sources(film, &t, probe);
    let text = write(film, &t, to, &probed);
    let name = film.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "edit".into());
    let rel = format!("out/{name}.{}", to.extension());
    let path = film.join(&rel);
    std::fs::create_dir_all(film.join("out")).map_err(|e| StudioError::io("Making the out folder", &e))?;
    std::fs::write(&path, text).map_err(|e| StudioError::io("Writing the export", &e))?;
    Ok(rel)
}

/// Read another editor's file into an edit (not saved). `fps` is used for an EDL, which has none,
/// and `probe` for an EDL's files' start timecode.
pub fn read(film: &Path, file: &Path, fps: f64, probe: impl Fn(&Path) -> Option<Media>) -> Result<Timeline> {
    let bytes = std::fs::read(file).map_err(|e| StudioError::io("Reading the file to import", &e))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let t = match ext.as_str() {
        "otio" => read_otio(film, text)?,
        "edl" => read_edl(film, text, fps, probe)?,
        "fcpxml" | "xml" => {
            // The first 4 KB, cut where a character starts (names needn't be ASCII).
            let mut cut = text.len().min(4096);
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            let head = &text[..cut];
            if head.contains("<fcpxml") {
                read_fcpxml(film, text)?
            } else if head.contains("<xmeml") {
                read_xmeml(film, text)?
            } else {
                return Err(bad("The XML is neither FCPXML nor Premiere's FCP7 XML."));
            }
        }
        _ => return Err(bad("Import reads .otio, .fcpxml, .xml (Premiere) and .edl files.")),
    };
    super::validate(&t)?;
    Ok(t)
}

/// Import `file` (film-relative) as the film's edit; the edit before is kept as a version.
/// `probe` tells an EDL's files' start timecode.
pub fn import(film: &Path, file: &str, probe: impl Fn(&Path) -> Option<Media>) -> Result<Opened> {
    if !super::source_ok(file) || Path::new(file).is_absolute() {
        return Err(StudioError::refused("Import a file that is in this film."));
    }
    let fps = super::load(film).ok().and_then(|o| o.timeline).map(|t| t.fps).unwrap_or(30.0);
    let t = read(film, &film.join(file), fps, probe)?;
    super::replace(film, t)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn tests_tc(tc: &str, rate: Rate) -> Option<i64> {
    tc_frames(tc, rate, false)
}
