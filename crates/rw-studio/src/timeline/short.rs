//! A Short cut from an edit (0.9.2, "Make a Short from this"): a range of the edit in a 9:16,
//! 4:5 or 1:1 frame, every picture seen through ONE crop window for the whole Short (a steady
//! crop, never a different punch-in per shot). The window is the largest one of the Short's shape
//! inside the edit's frame, slid across (and down) it; it goes on each full-frame video clip as
//! `crop` (fractions of the picture, `Clip::crop`), which the renderer cuts out for the preview
//! and the export alike. Nothing is baked: the Short stays an edit of the same sources.
use super::{Clip, Item, Timeline, TrackKind};
use crate::{Result, StudioError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn half() -> f64 {
    0.5
}

/// What the user, or the film's chat, chose for a Short.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Plan {
    /// "9:16", "4:5" or "1:1".
    pub aspect: String,
    /// Where the window sits across the picture: 0 at its left edge, 0.5 in the centre, 1 at its
    /// right edge.
    #[serde(default = "half")]
    pub across: f64,
    /// The same from top (0) to bottom (1), for a window less tall than the picture.
    #[serde(default = "half")]
    pub down: f64,
    /// Where the Short starts on the edit, in seconds.
    #[serde(default)]
    pub from: f64,
    /// Where it ends on the edit, in seconds; none is the edit's end.
    #[serde(default)]
    pub to: Option<f64>,
}

fn not_made(detail: impl Into<String>, fix: &str) -> StudioError {
    StudioError::new("short", "The Short could not be made", detail, fix)
}

/// The Short's frame for a shape: 1080 wide.
pub fn frame(aspect: &str) -> Result<(u32, u32)> {
    match aspect.trim() {
        "9:16" => Ok((1080, 1920)),
        "4:5" => Ok((1080, 1350)),
        "1:1" => Ok((1080, 1080)),
        other => Err(not_made(format!("A Short is 9:16, 4:5 or 1:1, not \"{other}\"."), "Pick one of the three shapes.")),
    }
}

/// The crop window (x, y, w, h as fractions of a `width` x `height` picture, from its top left):
/// the largest window of the `shape` (width, height) inside the picture, slid `across` and `down`
/// it (0..1 each; anything else is kept inside).
pub fn window(shape: (u32, u32), width: u32, height: u32, across: f64, down: f64) -> (f64, f64, f64, f64) {
    let want = f64::from(shape.0) / f64::from(shape.1.max(1));
    let have = f64::from(width.max(1)) / f64::from(height.max(1));
    let (w, h) = if want <= have { (want / have, 1.0) } else { (1.0, have / want) };
    let place = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 };
    // Six decimals, and the place worked out from the rounded size, so a window at the right or
    // bottom edge ends on the picture's edge, not a millionth past it.
    let r = |v: f64| (v * 1e6).round() / 1e6;
    let (w, h) = (r(w), r(h));
    (r(place(across) * (1.0 - w)), r(place(down) * (1.0 - h)), w, h)
}

/// Six decimals: a window's fractions as they are written to the edit.
fn r6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// The part of a clip between `from` and `to` on the edit, moved so `from` is 0; none when it
/// has none there. A cut head loses its transition (it would start part way through).
fn clip_in(c: &Clip, from: f64, to: f64) -> Option<Clip> {
    let (start, end) = (c.at, c.at + c.duration());
    if !(end > from + 1e-9 && start < to - 1e-9) {
        return None;
    }
    let mut c = c.clone();
    if start < from {
        c.src_in += (from - start) * c.speed;
        c.at = from;
        c.transition_in = None;
    }
    if end > to {
        c.out -= (end - to) * c.speed;
    }
    c.at -= from;
    (c.out - c.src_in > 1e-6).then_some(c)
}

/// The part of a title or picture (`at`, `duration`) in the range, moved the same way.
fn span_in(at: f64, duration: f64, from: f64, to: f64) -> Option<(f64, f64)> {
    let (start, end) = (at.max(from), (at + duration).min(to));
    (end - start > 1e-6).then_some((start - from, end - start))
}

/// The edit's length in seconds: the end of its last item.
pub fn length(t: &Timeline) -> f64 {
    let end = |i: &Item| match i {
        Item::Clip(c) => c.at + c.duration(),
        Item::Title(x) => x.at + x.duration,
        Item::Image(x) => x.at + x.duration,
        Item::Other(_) => 0.0,
    };
    t.tracks.iter().flat_map(|k| k.items.iter()).map(end).fold(0.0, f64::max)
}

/// The Short of `t`: the plan's range of it, in the plan's frame, each full-frame video clip
/// showing the one window. A clip in a box (a camera over a screen recording) and a picture keep
/// their place in the window: their boxes move and scale with it, and one that falls wholly
/// outside it is left out. Sound is cut to the range and otherwise untouched.
/// A start inside a dissolve opens on the clip fading in. An edit that is itself a Short is cut
/// inside the window its clips already have (`short.crop` is the new window on that edit's frame;
/// each clip's `crop` stays in fractions of its source picture).
pub fn cut(t: &Timeline, plan: &Plan) -> Result<Timeline> {
    let (fw, fh) = frame(&plan.aspect)?;
    let end = length(t);
    let from = if plan.from.is_finite() { plan.from.max(0.0) } else { 0.0 };
    let to = plan.to.filter(|v| v.is_finite()).map_or(end, |v| v.min(end));
    if to - from < 0.1 {
        return Err(not_made("That part of the edit is empty.", "Pick a start before the end, inside the edit."));
    }
    let (x, y, w, h) = window((fw, fh), t.width, t.height, plan.across, plan.down);
    // The window in the edit's pixels, and how much it grows to fill the Short's frame.
    let (wx, wy) = (x * f64::from(t.width), y * f64::from(t.height));
    let k = f64::from(fw) / (w * f64::from(t.width)).max(1.0);
    let moved = |bx: f64, by: f64, bw: f64, bh: f64| {
        let (nx, ny, nw, nh) = ((bx - wx) * k, (by - wy) * k, bw * k, bh * k);
        (nx + nw > 0.0 && ny + nh > 0.0 && nx < f64::from(fw) && ny < f64::from(fh)).then_some((nx.round(), ny.round(), nw.round(), nh.round()))
    };
    let mut s = t.clone();
    (s.width, s.height) = (fw, fh);
    for track in &mut s.tracks {
        let video = track.kind == TrackKind::Video;
        // A start inside a dissolve finds two clips of the track there: the one fading out and the
        // one fading in. Both would open the Short, overlapping with no transition left (an edit
        // the app refuses), so the Short opens on the one fading in and the other's tail is left out.
        let opens = track
            .items
            .iter()
            .filter_map(|i| if let Item::Clip(c) = i { Some(c) } else { None })
            .filter(|c| c.at < from && c.at + c.duration() > from + 1e-9)
            .map(|c| c.at)
            .fold(f64::NEG_INFINITY, f64::max);
        track.items = std::mem::take(&mut track.items)
            .into_iter()
            .filter_map(|item| match item {
                Item::Clip(c) => {
                    if c.at < from && c.at < opens - 1e-9 {
                        return None;
                    }
                    let mut c = clip_in(&c, from, to)?;
                    if video {
                        match c.frame() {
                            Some((bx, by, bw, bh)) => {
                                let (nx, ny, nw, nh) = moved(bx, by, bw, bh)?;
                                for (key, v) in [("x", nx), ("y", ny), ("w", nw), ("h", nh)] {
                                    c.extra.insert(key.into(), json!(v));
                                }
                            }
                            None => {
                                // A clip that already shows a window (the edit is itself a Short)
                                // keeps it: the new window is a part of that one, never of the
                                // picture outside it.
                                let (cx, cy, cw, ch) = match c.crop() {
                                    Some((ox, oy, ow, oh)) => (r6(ox + x * ow), r6(oy + y * oh), r6(w * ow), r6(h * oh)),
                                    None => (x, y, w, h),
                                };
                                c.extra.insert("crop".into(), json!({ "x": cx, "y": cy, "w": cw, "h": ch }));
                            }
                        }
                    }
                    Some(Item::Clip(c))
                }
                Item::Title(mut x) => {
                    (x.at, x.duration) = span_in(x.at, x.duration, from, to)?;
                    Some(Item::Title(x))
                }
                Item::Image(mut i) => {
                    (i.at, i.duration) = span_in(i.at, i.duration, from, to)?;
                    if i.w > 0.0 && i.h > 0.0 {
                        (i.x, i.y, i.w, i.h) = moved(i.x, i.y, i.w, i.h)?;
                    }
                    Some(Item::Image(i))
                }
                other => Some(other),
            })
            .collect();
    }
    s.markers = std::mem::take(&mut s.markers)
        .into_iter()
        .filter(|m| m.at >= from && m.at <= to)
        .map(|mut m| {
            m.at -= from;
            m
        })
        .collect();
    // What the Short was cut with, for the app's dialog and the film's chat to read back.
    s.extra.insert("short".into(), json!({ "aspect": plan.aspect.trim(), "across": plan.across, "down": plan.down, "from": from, "to": to, "crop": { "x": x, "y": y, "w": w, "h": h } }));
    Ok(s)
}

/// What Make a Short needs to know of a film before it asks anything: whether the film has an
/// edit to cut by hand, and that edit's picture size and length. Read from the file as it is,
/// nothing remembered or watched, so asking about a film that isn't open changes nothing.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Source {
    /// False for a film with no edit (one the chat writes scene by scene): there is nothing to cut
    /// by hand, and Make a Short makes a copy whose brief asks the chat for the shape.
    pub edit: bool,
    /// The edit's picture, in pixels (0 with no edit): a Short's frame when the film is a Short.
    pub width: u32,
    pub height: u32,
    /// The edit's length in seconds (0 with no edit), which is not the narration's length.
    pub seconds: f64,
}

/// [`Source`] of the film at `film`.
pub fn source(film: &std::path::Path) -> Result<Source> {
    let Ok(bytes) = std::fs::read(super::file(film)) else {
        return Ok(Source { edit: false, width: 0, height: 0, seconds: 0.0 });
    };
    let t = super::parse(&bytes)?;
    Ok(Source { edit: true, width: t.width, height: t.height, seconds: length(&t) })
}

/// Turns the edit of the film at `film` (a copy made for the Short) into the Short: `cut`, saved
/// as any change to the edit is, so Undo brings the whole copy back. Returns what was written to
/// the edit's `short` key; none when the film has no edit (a film the chat writes scene by scene
/// has nothing to cut here: its brief carries the shape instead).
pub fn apply(film: &std::path::Path, plan: &Plan) -> Result<Option<Value>> {
    let opened = super::load(film)?;
    let Some(t) = &opened.timeline else {
        frame(&plan.aspect)?;
        return Ok(None);
    };
    let short = cut(t, plan)?;
    super::save(film, &short, &opened.revision)?;
    Ok(short.extra.get("short").cloned())
}
