//! Motion (0.8.0): stabilizing shaky footage, a constant speed change with the sound's pitch
//! kept, smooth slow motion, and privacy blur boxes over part of the picture for a while.
//!
//! Stabilizing is two passes with vid.stab where ffmpeg has it (it does in the build Reelwright
//! installs): `vidstabdetect` measures the camera's motion over the part being saved into a
//! transforms file (`finish::prepare` keeps it in the film's `work/.stabilize`), then
//! `vidstabtransform` smooths that path. Without vid.stab, `deshake` does it in one pass.
//! The blur boxes come before stabilizing, so a box stays on what the user drew it over.
//!
//! Speed is Finish's own (a timeline clip has its own `speed`), so it isn't part of
//! `finish::video_filter`/`audio_filter`; `finish::arguments` adds it at the end of the chain.
use super::{num, off};
use crate::logfootage::filter_path;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The motion tools' settings. Everything at its default is the clip as it was.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Motion {
    /// How steady to make it, 0 (off) .. 1 (as steady as a tripod allows).
    pub stabilize: f64,
    /// Playback speed, 0.25..4; 0 or 1 is the original.
    pub speed: f64,
    /// Smooth slow motion: in-between frames are made (`minterpolate`) when slower than 1x.
    pub smooth: bool,
    /// Blurred boxes over the picture.
    pub blur: Vec<BlurBox>,
}

/// A blurred box: `x`, `y`, `w`, `h` are fractions of the frame (0..1, from the top left);
/// `start` and `end` are times on the clip, the whole clip when `end` isn't after `start`;
/// `strength` 0..1 (1, the default, leaves nothing readable).
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct BlurBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub start: f64,
    pub end: f64,
    pub strength: f64,
}

impl Default for BlurBox {
    fn default() -> Self {
        BlurBox { x: 0.4, y: 0.4, w: 0.2, h: 0.2, start: 0.0, end: 0.0, strength: 1.0 }
    }
}

impl Motion {
    /// The speed to play at: 1 unless a speed in 0.25..4 is set.
    pub fn factor(&self) -> f64 {
        if self.speed.is_finite() && self.speed > 0.0 { self.speed.clamp(0.25, 4.0) } else { 1.0 }
    }
    /// Whether anything here changes the clip.
    pub fn changed(&self) -> bool {
        !off(self.stabilize.clamp(0.0, 1.0)) || !off(self.factor() - 1.0) || !self.blur.is_empty()
    }
}

/// The blur boxes as one chain (each box is cut out, blurred and laid back over its place).
/// `offset` is where the saved part starts on the clip (Finish's In), so box times line up;
/// `tag` keeps the boxes' link names apart from anything else in the same filter graph.
///
/// A box blurs every source frame on screen while it is, at any speed, however long each frame
/// stays on screen (phones drop frames, and the one before a gap stays on for two or more):
/// `frames`, when the source's frames start (as [`frame_times`] read them), puts a box's edges
/// halfway between the frames either side of them, so it covers exactly those frames, whatever
/// their times are rounded to. `mixed`: smooth slow motion mixes each frame with the next, so a
/// box also covers the first frame after it, and no in-between frame inside it mixes in one
/// that isn't blurred. Where its frames' times weren't read, a box can't know how long the
/// frame on screen at its start has been on, so it reaches back two frames (2/`fps`, or two
/// 24 fps ones, which can only blur more) or the longest gap between the frames read, whichever
/// is longer, less half a millisecond; and 2 ms past its end, that much more with `mixed`.
pub fn blur(boxes: &[BlurBox], offset: f64, fps: Option<f64>, frames: &[f64], mixed: bool, tag: &str) -> Option<String> {
    let frame = 1.0 / fps.filter(|f| f.is_finite() && *f >= 1.0 && *f <= 1000.0).unwrap_or(24.0);
    let reach = frames.windows(2).map(|w| w[1] - w[0]).fold(2.0 * frame, f64::max);
    let mut g = Vec::new();
    for (i, b) in boxes.iter().enumerate() {
        if ![b.x, b.y, b.w, b.h, b.start, b.end, b.strength].iter().all(|v| v.is_finite()) {
            continue;
        }
        let (w, h) = (b.w.clamp(0.01, 1.0), b.h.clamp(0.01, 1.0));
        let (x, y) = (b.x.clamp(0.0, 1.0 - w), b.y.clamp(0.0, 1.0 - h));
        let r = num(0.3 + 0.7 * b.strength.clamp(0.0, 1.0));
        let t = format!("{tag}{i}");
        let enable = if b.end > b.start + 1e-3 {
            let (from, to) = on_screen(frames, b.start, b.end, mixed, frame).unwrap_or((b.start - reach + 0.0005, b.end + 0.002 + if mixed { reach } else { 0.0 }));
            format!(":enable='between(t,{},{})'", num(from - offset), num(to - offset))
        } else {
            String::new()
        };
        g.push(format!(
            "split[{t}a][{t}b];[{t}b]crop=w='max(16,iw*{w})':h='max(16,ih*{h})':x='iw*{x}':y='ih*{y}',boxblur=lr='max(1,(min(w,h)/2-1)*{r})':lp=3:cr='max(1,(min(cw,ch)/2-1)*{r})':cp=3[{t}c];[{t}a][{t}c]overlay=x='W*{x}':y='H*{y}'{enable}",
            w = num(w),
            h = num(h),
            x = num(x),
            y = num(y)
        ));
    }
    (!g.is_empty()).then(|| g.join(","))
}

/// When a box from `start` to `end` is on, given when the source's frames start (sorted): from
/// halfway between the frame on screen at its start and the one before, to halfway between the
/// last frame that starts by its end (with `mixed`, the frame after that) and the next. The
/// frame on screen at the start is the last to start at or before it: a frame starting even a
/// fraction of a millisecond after the start leaves the one before on screen at it ("Start at
/// the playhead" near the end of a frame), so both are blurred. A frame starting up to 2 ms
/// after the end counts as on screen by then: the timeline shows each frame up to a millisecond
/// early, and its in point is rounded to the source's time base (whole milliseconds in
/// Matroska). None if the frames there weren't read.
fn on_screen(frames: &[f64], start: f64, end: f64, mixed: bool, frame: f64) -> Option<(f64, f64)> {
    let first = frames.iter().rposition(|t| *t <= start)?;
    let mut last = frames.iter().rposition(|t| *t <= end + 0.002)?.max(first);
    if mixed && last + 1 < frames.len() {
        last += 1;
    }
    let from = if first > 0 { (frames[first - 1] + frames[first]) / 2.0 } else { frames[first] - frame / 2.0 };
    // No frame after it was read: none starts for a while (`frame_times` reads 1.5 s past the end).
    let to = frames.get(last + 1).map_or(end + 1.0, |next| (frames[last] + next) / 2.0);
    Some((from, to))
}

/// When the source's frames start around timed blur boxes, for [`blur`]: from a second before
/// the first box to 1.5 s after the last, in seconds from the file's start as `-ss` counts them,
/// sorted. Read from the file's packets, so nothing is decoded. Empty if they can't be read
/// (the boxes then reach back two frames or more).
pub fn frame_times(ffmpeg: &Path, input: &Path, boxes: &[BlurBox]) -> Vec<f64> {
    let timed: Vec<&BlurBox> = boxes.iter().filter(|b| b.start.is_finite() && b.end.is_finite() && b.end > b.start + 1e-3).collect();
    if timed.is_empty() {
        return Vec::new();
    }
    let lo = timed.iter().map(|b| b.start).fold(f64::INFINITY, f64::min) - 1.0;
    let hi = timed.iter().map(|b| b.end).fold(f64::NEG_INFINITY, f64::max) + 2.0;
    frames_between(ffmpeg, input, lo, hi)
}

/// The start of the source frame on screen at `at` seconds (from the file's start, as `-ss`
/// counts them): the last frame starting by then, or up to half a millisecond after (an In
/// typed to the millisecond). None if the frames there can't be read.
pub fn frame_start(ffmpeg: &Path, input: &Path, at: f64) -> Option<f64> {
    frames_between(ffmpeg, input, at - 1.0, at + 1.0).into_iter().rev().find(|t| *t < at + 0.0005)
}

/// When the source's frames start from the frame on screen at `lo` seconds to half a second
/// before `hi`, sorted (see [`frame_times`]).
fn frames_between(ffmpeg: &Path, input: &Path, lo: f64, hi: f64) -> Vec<f64> {
    let lo = lo.max(0.0);
    let read = |from: f64| -> Vec<f64> {
        // `-copyts -start_at_zero` keeps the times from the file's start; the copy starts at
        // the key frame before `from`, so the frame on screen there is in it.
        let out = crate::finish::command(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-v", "error", "-copyts", "-start_at_zero", "-ss", &num(from), "-t", &num(hi - from), "-i"])
            .arg(input)
            .args(["-map", "0:v:0", "-c", "copy", "-copyinkf", "-copypriorss", "1", "-f", "framecrc", "-"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => packet_times(&String::from_utf8_lossy(&o.stdout)),
            _ => Vec::new(),
        }
    };
    let mut t = read(lo);
    // A seek that landed after `lo` (some files seek only roughly) could miss the frame on
    // screen there: read from the file's start instead.
    if lo > 0.0 && t.first().is_none_or(|f| *f > lo + 0.001) {
        t = read(0.0);
    }
    // The last half second can lack frames that come later in the file than frames after them.
    t.retain(|x| *x <= hi - 0.5);
    t
}

/// The packets' times in a `framecrc` listing (its `#tb 0: 1/15360` time base, then one line
/// per packet: stream, dts, pts, duration, size, checksum), sorted.
fn packet_times(text: &str) -> Vec<f64> {
    let Some(tb) = text.lines().find_map(|l| l.strip_prefix("#tb 0:")).and_then(|r| r.trim().split_once('/')).and_then(|(a, b)| Some(a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?)) else {
        return Vec::new();
    };
    let mut t: Vec<f64> = text.lines().filter(|l| l.starts_with("0,")).filter_map(|l| l.split(',').nth(2)?.trim().parse::<i64>().ok()).filter(|p| *p > i64::MIN / 2).map(|p| p as f64 * tb).filter(|t| t.is_finite()).collect();
    t.sort_by(f64::total_cmp);
    t.dedup();
    t
}

/// How much the camera's path is smoothed: frames each way for vid.stab's low-pass.
fn smoothing(stabilize: f64) -> u32 {
    (6.0 + 34.0 * stabilize.clamp(0.0, 1.0)).round() as u32
}

/// The first pass: measure the camera's motion into `transforms`.
pub fn detect(stabilize: f64, transforms: &Path) -> String {
    let shaky = (4.0 + 6.0 * stabilize.clamp(0.0, 1.0)).round() as u32;
    format!("vidstabdetect=shakiness={shaky}:accuracy=15:stepsize=6:result={}", filter_path(transforms))
}

/// Stabilizing: with the measured `transforms`, vid.stab's smoothing (zoomed just enough to hide
/// the moving edges, then lightly re-sharpened); without them, `deshake` in one pass.
pub fn stabilize(stabilize: f64, transforms: Option<&Path>) -> Option<String> {
    let s = stabilize.clamp(0.0, 1.0);
    if off(s) {
        return None;
    }
    Some(match transforms {
        // vid.stab's transform crashes ffmpeg on packed RGB, which a LUT or a log conversion
        // before it leaves the picture in, so it always gets planar YUV (its formats are 8-bit).
        Some(t) => format!("format=pix_fmts=yuv444p|yuv422p|yuv420p,vidstabtransform=input={}:smoothing={}:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15", filter_path(t), smoothing(s)),
        None => "deshake=rx=32:ry=32:edge=mirror".to_owned(),
    })
}

/// The picture's speed change: new timestamps (`setpts`), with in-between frames first for
/// smooth slow motion, then back to the clip's frame rate when it's known. None at 1x.
pub fn retime(m: &Motion, fps: Option<f64>) -> Option<String> {
    let s = m.factor();
    if off(s - 1.0) {
        return None;
    }
    let fps = fps.filter(|f| f.is_finite() && *f > 0.0 && *f <= 240.0);
    let mut f = Vec::new();
    match fps {
        Some(rate) if m.smooth && s < 1.0 => {
            f.push(format!("minterpolate=fps={}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1", num(rate / s)));
            f.push(format!("setpts=PTS/{}", num(s)));
        }
        // Faster or slower, the source's frames fall between the output's (at 2x every other
        // one exactly halfway), and `fps`, which rounds to the nearest, took a frame that starts
        // after an output frame for it: 2x showed the in point's next frame, never the in
        // point's. A quarter of a frame later, as on the timeline, each output frame shows the
        // source frame on screen at its time (in + k x speed), as the live preview plays it.
        Some(rate) => f.push(format!("setpts=PTS/{}+{}/TB", num(s), num(0.25 / rate))),
        None => f.push(format!("setpts=PTS/{}", num(s))),
    }
    if let Some(rate) = fps {
        f.push(format!("fps={}", num(rate)));
    }
    Some(f.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_set_is_no_filter() {
        let m = Motion::default();
        assert!(!m.changed());
        assert_eq!(m.factor(), 1.0);
        assert_eq!(blur(&m.blur, 0.0, None, &[], false, "b"), None);
        assert_eq!(stabilize(0.0, None), None);
        assert_eq!(retime(&m, Some(30.0)), None);
        assert_eq!(serde_json::from_str::<Motion>("{}").unwrap(), m);
        assert!(!serde_json::from_str::<Motion>(r#"{"speed":1}"#).unwrap().changed());
    }

    #[test]
    fn a_blur_box_covers_the_frames_on_screen_while_it_is() {
        // 30 fps with frame 45 (1.5 s) dropped, so frame 44 is on screen from 1.4667 s to 1.5333 s.
        let frames: Vec<f64> = (40..60).filter(|n| *n != 45).map(|n| n as f64 / 30.0).collect();
        let at = |start: f64, end: f64, mixed: bool| {
            let b = BlurBox { x: 0.6, y: 0.3, w: 0.25, h: 0.4, start, end, strength: 1.0 };
            let f = blur(&[b], 1.0, Some(30.0), &frames, mixed, "b").unwrap();
            f.rsplit_once("enable=").unwrap().1.to_owned()
        };
        // From halfway between frames 43 and 44 (44 is on screen at 1.52 s, two frames after it
        // started) to halfway between 52, the last to start by 1.75 s, and 53; the save is from 1 s.
        assert_eq!(at(1.52, 1.75, false), "'between(t,0.45,0.75)'");
        // Smooth slow motion: to halfway between 53, the frame after the box, and 54.
        assert_eq!(at(1.52, 1.75, true), "'between(t,0.45,0.7833)'");
        // A box from a frame's start leaves the frame before it sharp; one from 0.4 ms before it
        // blurs the frame before too (44, on screen then). A frame starting up to 2 ms after the
        // end is taken as on screen by then (53, 1.5 ms after), one 2.5 ms after isn't.
        assert_eq!(at(46.0 / 30.0, 52.0 / 30.0, false), "'between(t,0.5,0.75)'");
        assert_eq!(at(46.0 / 30.0 - 0.0004, 52.0 / 30.0 - 0.0008, false), "'between(t,0.45,0.75)'");
        assert_eq!(at(1.52, 53.0 / 30.0 - 0.0015, false), "'between(t,0.45,0.7833)'");
        assert_eq!(at(1.52, 53.0 / 30.0 - 0.0025, false), "'between(t,0.45,0.75)'");
        // From halfway between 56 and 57, which starts at 1.9 s; no frame read after the box:
        // none starts for a while, so to a second after it.
        assert_eq!(at(1.9, 2.5, false), "'between(t,0.8833,2.5)'");
        // The box starts before the first frame read: back by the longest gap read (two
        // frames, at the dropped one) or two frames, as without its frames.
        assert_eq!(at(1.3, 1.4, false), "'between(t,0.2338,0.402)'");
    }

    #[test]
    fn frame_times_come_from_a_packet_listing() {
        let text = [
            "#format: frame checksums",
            "#tb 0: 1/15360",
            "#media_type 0: video",
            "0,      -1024,       1024,      512,     4182, 0x1",
            "0,       -512,          0,      512,      321, 0x2",
            "0,          0,        512,      512,      300, 0x3",
            "0,        512,        512,      512,      300, 0x4",
        ]
        .join("\n");
        assert_eq!(packet_times(&text), vec![0.0, 512.0 / 15360.0, 1024.0 / 15360.0]);
        // Without the time base, nothing.
        assert!(packet_times("0, 0, 0, 1, 2, 0x0").is_empty());
    }

    #[test]
    fn a_blur_box_for_a_while() {
        let b = BlurBox { x: 0.1, y: 0.2, w: 0.3, h: 0.25, start: 3.0, end: 5.5, strength: 1.0 };
        // Its frames' times unknown: from two frames (2/30 s) before its start, less half a
        // millisecond, to 2 ms after its end.
        let f = blur(std::slice::from_ref(&b), 1.0, Some(30.0), &[], false, "rwb").unwrap();
        assert_eq!(
            f,
            "split[rwb0a][rwb0b];[rwb0b]crop=w='max(16,iw*0.3)':h='max(16,ih*0.25)':x='iw*0.1':y='ih*0.2',boxblur=lr='max(1,(min(w,h)/2-1)*1)':lp=3:cr='max(1,(min(cw,ch)/2-1)*1)':cp=3[rwb0c];[rwb0a][rwb0c]overlay=x='W*0.1':y='H*0.2':enable='between(t,1.9338,4.502)'"
        );
        // Two boxes chain on; a box off the edge is pulled back in; no end means the whole clip.
        // Without the rate, a frame is a 24 fps one: two of them before the start.
        let two = blur(&[b, BlurBox { x: 0.95, w: 0.2, end: 0.0, strength: 0.0, ..Default::default() }], 0.0, None, &[], false, "t").unwrap();
        assert!(two.contains("overlay=x='W*0.1':y='H*0.2':enable='between(t,2.9172,5.502)',split[t1a][t1b];[t1b]crop=w='max(16,iw*0.2)'"), "{two}");
        assert!(two.contains("x='iw*0.8'") && two.contains("*0.3)':lp=3") && two.ends_with("overlay=x='W*0.8':y='H*0.4'"), "{two}");
        assert_eq!(blur(&[BlurBox { x: f64::NAN, ..Default::default() }], 0.0, Some(30.0), &[], false, "t"), None);
    }

    #[test]
    fn stabilizing_in_two_passes_or_one() {
        let t = Path::new(r"C:\film\work\.stabilize\a.trf");
        assert_eq!(detect(0.5, t), "vidstabdetect=shakiness=7:accuracy=15:stepsize=6:result=C\\\\:/film/work/.stabilize/a.trf");
        assert_eq!(stabilize(0.5, Some(t)).unwrap(), "format=pix_fmts=yuv444p|yuv422p|yuv420p,vidstabtransform=input=C\\\\:/film/work/.stabilize/a.trf:smoothing=23:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15");
        // A folder name with an apostrophe, a comma or brackets reaches vid.stab as it is.
        assert!(detect(0.5, Path::new(r"C:\O'Brien [1], a\x.trf")).ends_with(r"result=C\\:/O\\\'Brien \[1\]\, a/x.trf"));
        assert_eq!(stabilize(1.0, None).unwrap(), "deshake=rx=32:ry=32:edge=mirror");
    }

    #[test]
    fn speed_changes_and_smooth_slow_motion() {
        let fast = Motion { speed: 2.0, ..Default::default() };
        // A quarter of a frame later, each output frame shows the source frame on screen at its time.
        assert_eq!(retime(&fast, Some(30.0)).unwrap(), "setpts=PTS/2+0.0083/TB,fps=30");
        assert_eq!(retime(&Motion { speed: 0.5, ..Default::default() }, Some(29.97)).unwrap(), "setpts=PTS/0.5+0.0083/TB,fps=29.97");
        assert_eq!(retime(&fast, None).unwrap(), "setpts=PTS/2");
        let slow = Motion { speed: 0.5, smooth: true, ..Default::default() };
        assert_eq!(retime(&slow, Some(29.97)).unwrap(), "minterpolate=fps=59.94:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1,setpts=PTS/0.5,fps=29.97");
        // Smooth only slows down, and needs the frame rate.
        assert_eq!(retime(&Motion { smooth: true, ..fast.clone() }, Some(30.0)).unwrap(), "setpts=PTS/2+0.0083/TB,fps=30");
        assert_eq!(retime(&slow, None).unwrap(), "setpts=PTS/0.5");
        assert_eq!(Motion { speed: 9.0, ..Default::default() }.factor(), 4.0);
        assert!(fast.changed());
    }
}
