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
/// `fps` is the source's frame rate; `tag` keeps the boxes' link names apart from anything else
/// in the same filter graph.
///
/// A box blurs every source frame on screen while it is, at any speed: the frame showing at its
/// start began up to a frame before it (a box set at a sped clip's edit frame falls between two
/// source frames), so a box reaches a frame (1/`fps`) back, less half a millisecond, so the
/// frame that ends where it starts stays out; its end reaches 2 ms on, for timestamps that are
/// only so exact (Matroska's are whole milliseconds; Finish seeks to the millisecond). Without
/// the rate, a frame is taken as a 24 fps one, which can only blur more.
pub fn blur(boxes: &[BlurBox], offset: f64, fps: Option<f64>, tag: &str) -> Option<String> {
    let frame = 1.0 / fps.filter(|f| f.is_finite() && *f >= 1.0 && *f <= 1000.0).unwrap_or(24.0);
    let mut g = Vec::new();
    for (i, b) in boxes.iter().enumerate() {
        if ![b.x, b.y, b.w, b.h, b.start, b.end, b.strength].iter().all(|v| v.is_finite()) {
            continue;
        }
        let (w, h) = (b.w.clamp(0.01, 1.0), b.h.clamp(0.01, 1.0));
        let (x, y) = (b.x.clamp(0.0, 1.0 - w), b.y.clamp(0.0, 1.0 - h));
        let r = num(0.3 + 0.7 * b.strength.clamp(0.0, 1.0));
        let t = format!("{tag}{i}");
        let enable = if b.end > b.start + 1e-3 { format!(":enable='between(t,{},{})'", num(b.start - offset - frame + 0.0005), num(b.end - offset + 0.002)) } else { String::new() };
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
        assert_eq!(blur(&m.blur, 0.0, None, "b"), None);
        assert_eq!(stabilize(0.0, None), None);
        assert_eq!(retime(&m, Some(30.0)), None);
        assert_eq!(serde_json::from_str::<Motion>("{}").unwrap(), m);
        assert!(!serde_json::from_str::<Motion>(r#"{"speed":1}"#).unwrap().changed());
    }

    #[test]
    fn a_blur_box_for_a_while() {
        let b = BlurBox { x: 0.1, y: 0.2, w: 0.3, h: 0.25, start: 3.0, end: 5.5, strength: 1.0 };
        // From a frame (1/30 s) before its start, less half a millisecond, to 2 ms after its end.
        let f = blur(std::slice::from_ref(&b), 1.0, Some(30.0), "rwb").unwrap();
        assert_eq!(
            f,
            "split[rwb0a][rwb0b];[rwb0b]crop=w='max(16,iw*0.3)':h='max(16,ih*0.25)':x='iw*0.1':y='ih*0.2',boxblur=lr='max(1,(min(w,h)/2-1)*1)':lp=3:cr='max(1,(min(cw,ch)/2-1)*1)':cp=3[rwb0c];[rwb0a][rwb0c]overlay=x='W*0.1':y='H*0.2':enable='between(t,1.9672,4.502)'"
        );
        // Two boxes chain on; a box off the edge is pulled back in; no end means the whole clip.
        // Without the rate, a frame is a 24 fps one.
        let two = blur(&[b, BlurBox { x: 0.95, w: 0.2, end: 0.0, strength: 0.0, ..Default::default() }], 0.0, None, "t").unwrap();
        assert!(two.contains("overlay=x='W*0.1':y='H*0.2':enable='between(t,2.9588,5.502)',split[t1a][t1b];[t1b]crop=w='max(16,iw*0.2)'"), "{two}");
        assert!(two.contains("x='iw*0.8'") && two.contains("*0.3)':lp=3") && two.ends_with("overlay=x='W*0.8':y='H*0.4'"), "{two}");
        assert_eq!(blur(&[BlurBox { x: f64::NAN, ..Default::default() }], 0.0, Some(30.0), "t"), None);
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
