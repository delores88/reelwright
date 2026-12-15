//! Finished takes on the film's edit: at the playhead, each on a new pair of tracks (its picture
//! on a video track above the others, its sound on an audio track), the picture and sound linked
//! like dropped footage. A camera recorded with the screen sits in a corner over the screen in a
//! box (`x`, `y`, `w`, `h` on the clip, in the edit's pixels, as a picture's), so the user or the
//! chat can move and resize it later; nothing is baked into either file.

use super::{Result, Saved, Source};
use crate::timeline::{self, Clip, Item, Opened, Timeline, Track, TrackKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::Path;

/// Where the camera sits over the screen.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Corner {
    Tl,
    Tr,
    Bl,
    #[default]
    Br,
}

/// What `place` puts down.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Placed {
    /// The ids of the new clips: each take's picture, then its sound (when it has some).
    pub clips: Vec<String>,
    /// The ids of the new tracks.
    pub tracks: Vec<String>,
    pub opened: Opened,
}

/// The camera's share of the edit's width when it sits over the screen.
pub const PIP_WIDTH: f64 = 0.25;
/// Its distance from the edges, as a share of the edit's height.
pub const PIP_MARGIN: f64 = 0.04;

/// The camera's box over a screen take in an edit of `w` x `h`: a quarter of the width, the
/// camera's own shape, in `corner`, whole pixels.
pub fn pip_box(w: u32, h: u32, cam: (u32, u32), corner: Corner) -> (f64, f64, f64, f64) {
    let (w, h) = (w as f64, h as f64);
    let bw = (w * PIP_WIDTH).round();
    let aspect = if cam.0 > 0 && cam.1 > 0 { cam.1 as f64 / cam.0 as f64 } else { 9.0 / 16.0 };
    let bh = (bw * aspect).round().min(h);
    let m = (h * PIP_MARGIN).round();
    let x = match corner {
        Corner::Tl | Corner::Bl => m,
        Corner::Tr | Corner::Br => w - bw - m,
    };
    let y = match corner {
        Corner::Tl | Corner::Tr => m,
        Corner::Bl | Corner::Br => h - bh - m,
    };
    (x.max(0.0), y.max(0.0), bw, bh)
}

fn taken(t: &Timeline) -> std::collections::HashSet<String> {
    let mut ids: std::collections::HashSet<String> = t.tracks.iter().map(|tr| tr.id.clone()).collect();
    ids.extend(t.tracks.iter().flat_map(|tr| tr.items.iter()).map(|i| i.id().to_owned()));
    ids
}

fn fresh(ids: &mut std::collections::HashSet<String>, stem: &str, mut n: usize) -> String {
    loop {
        let id = format!("{stem}{n}");
        if ids.insert(id.clone()) {
            return id;
        }
        n += 1;
    }
}

/// The audio track's name: what is on it, in the words the stems read (a voice is dialogue).
fn sound_name(take: &Saved) -> &'static str {
    match (take.source, take.sound.as_str()) {
        (Source::Camera, _) => "Camera voice",
        (Source::Screen, "mic" | "both") => "Screen voice",
        (Source::Screen, _) => "Screen sound",
    }
}

/// `t` with the takes placed at `at` (snapped to a frame). An edit with nothing in it takes the
/// first take's size and rate (the screen's when there is one), and its empty V1 and A1 are used
/// before new tracks are made.
pub fn placed(mut t: Timeline, at: f64, takes: &[Saved], corner: Corner) -> (Timeline, Vec<String>, Vec<String>) {
    let empty = t.tracks.iter().all(|tr| tr.items.is_empty());
    // The screen first, so the camera's tracks come above it.
    let mut order: Vec<&Saved> = takes.iter().filter(|s| s.seconds > 0.0).collect();
    order.sort_by_key(|s| matches!(s.source, Source::Camera));
    if empty && let Some(first) = order.first() {
        if first.width >= 16 && first.height >= 16 {
            (t.width, t.height) = (first.width & !1, first.height & !1);
        }
        if (1.0..=240.0).contains(&first.fps) {
            t.fps = timeline::Rate::of(first.fps).label();
        }
    }
    let rate = t.rate();
    let at = rate.snap(at.max(0.0));
    let with_screen = order.iter().any(|s| s.source == Source::Screen);
    let mut ids = taken(&t);
    let (mut clips, mut tracks) = (Vec::new(), Vec::new());
    let mut reuse_video = empty && t.tracks.iter().any(|tr| tr.kind == TrackKind::Video);
    let mut reuse_audio = empty && t.tracks.iter().any(|tr| tr.kind == TrackKind::Audio);
    for take in order {
        // Whole frames that are inside the file.
        let frames = ((take.seconds * rate.fps()) + 1e-6).floor() as i64;
        if frames < 1 {
            continue;
        }
        let len = rate.seconds(frames);
        let stem = match take.source {
            Source::Camera => "cam",
            Source::Screen => "scr",
        };
        // A take recorded with no sound may still hold a silent track (the window records one so
        // the file starts when the take did): it gets no audio clip.
        let sound = take.audio && take.sound != "none";
        // Its sound's id is the picture's with an `a`, so a picture's id is used only when that one
        // is free too (an earlier take's sound can outlive its picture).
        let vid = (1..).map(|n| format!("{stem}{n}")).find(|v| !ids.contains(v) && !(sound && ids.contains(&format!("{v}a")))).unwrap_or_default();
        let aid = sound.then(|| format!("{vid}a"));
        ids.extend([Some(vid.clone()), aid.clone()].into_iter().flatten());
        let mut extra = Map::new();
        if take.source == Source::Camera && with_screen {
            let (x, y, w, h) = pip_box(t.width, t.height, (take.width, take.height), corner);
            for (k, v) in [("x", x), ("y", y), ("w", w), ("h", h)] {
                extra.insert(k.into(), json!(v));
            }
        }
        let clip = |id: String, link: Option<String>, extra: Map<String, Value>| Clip {
            id,
            source: take.file.clone(),
            src_in: 0.0,
            out: len,
            at,
            speed: 1.0,
            volume_db: 0.0,
            muted: false,
            link,
            transition_in: None,
            effects: Map::new(),
            extra,
        };
        let v_item = Item::Clip(clip(vid.clone(), aid.clone(), extra));
        // Video tracks stack bottom to top in order: a new one goes after the last video track.
        if reuse_video && let Some(tr) = t.tracks.iter_mut().find(|tr| tr.kind == TrackKind::Video) {
            reuse_video = false;
            tr.items.push(v_item);
            tracks.push(tr.id.clone());
        } else {
            let n = t.tracks.iter().filter(|tr| tr.kind == TrackKind::Video).count() + 1;
            let mut tr = Track::new(&fresh(&mut ids, "V", n), TrackKind::Video);
            tr.name = match take.source {
                Source::Camera => "Camera".into(),
                Source::Screen => "Screen".into(),
            };
            tr.items.push(v_item);
            let after = t.tracks.iter().rposition(|tr| tr.kind == TrackKind::Video).map(|i| i + 1).unwrap_or(0);
            tracks.push(tr.id.clone());
            t.tracks.insert(after, tr);
        }
        clips.push(vid.clone());
        if let Some(aid) = aid {
            let a_item = Item::Clip(clip(aid.clone(), Some(vid.clone()), Map::new()));
            if reuse_audio && let Some(tr) = t.tracks.iter_mut().find(|tr| tr.kind == TrackKind::Audio) {
                reuse_audio = false;
                tr.name = sound_name(take).into();
                tr.items.push(a_item);
                tracks.push(tr.id.clone());
            } else {
                let n = t.tracks.iter().filter(|tr| tr.kind == TrackKind::Audio).count() + 1;
                let mut tr = Track::new(&fresh(&mut ids, "A", n), TrackKind::Audio);
                tr.name = sound_name(take).into();
                tr.items.push(a_item);
                tracks.push(tr.id.clone());
                t.tracks.push(tr);
            }
            clips.push(aid);
        }
    }
    (t, clips, tracks)
}

/// Put finished takes on the film's edit at `at` seconds and save it (the edit before is kept
/// for Undo). A film with no edit gets one. When the edit before the takes couldn't be kept as a
/// version, `opened.not_kept` says so in the Edit dock's words, as `timeline::replace` does (0.8.2).
pub fn place(film: &Path, at: f64, takes: &[Saved], corner: Corner) -> Result<Placed> {
    place_on(film, timeline::load(film)?, at, takes, corner)
}

/// `place`, on the edit as `timeline::load` just answered. Reading the edit can itself find that
/// the edit before the chat's change couldn't be kept, and it says so only once: those words are
/// passed on when the save has none of its own (0.9.1 dropped them, so nothing told the user).
pub(super) fn place_on(film: &Path, opened: Opened, at: f64, takes: &[Saved], corner: Corner) -> Result<Placed> {
    let base = opened.revision.clone();
    let t = opened.timeline.unwrap_or_default();
    let (t, clips, tracks) = placed(t, at, takes, corner);
    let saved = timeline::save(film, &t, &base)?;
    Ok(Placed { clips, tracks, opened: Opened { timeline: Some(t), revision: saved.revision, can_undo: saved.can_undo, not_kept: saved.not_kept.or(opened.not_kept) } })
}
