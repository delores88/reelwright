//! Pro post tools (0.8.0): color, sound and motion effects for Finish and the timeline.
//!
//! Each effect is a pure function from its settings to an ffmpeg filter string, so the same
//! settings mean the same thing everywhere: Finish's `Edits` carries them as `color`, `audio` and
//! `motion` (serde default, so older saves still load), `finish::video_filter`/`audio_filter`
//! add them after the 0.5.3 look and before the loudness leveller, and a timeline clip's
//! `effects` object uses the same names (docs/TIMELINE.md).
//!
//! A few effects need a file or a fact first: a LUT the user dropped in the film, the camera
//! motion measured for stabilizing, the clip's frame rate for smooth slow motion, whether the
//! graphics card can encode. [`crate::finish::prepare`] finds those and keeps them in
//! [`Ready`]; without it the filters fall back (one-pass `deshake`, plain slow motion, no LUT).
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
};

pub mod audio;
pub mod color;
pub mod gpu;
pub mod motion;
pub mod scopes;
pub mod stems;
#[cfg(test)]
mod real;

/// What [`crate::finish::prepare`] resolved for one render.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ready {
    /// The user's `.cube` LUT (`color.lut`), checked to be in the film.
    pub look_lut: Option<PathBuf>,
    /// The camera motion measured by `vidstabdetect` for the part being saved.
    pub transforms: Option<PathBuf>,
    /// The clip's frame rate, for smooth slow motion.
    pub fps: Option<f64>,
    /// Encode on the graphics card (NVIDIA NVENC), checked to work on this PC.
    pub nvenc: bool,
    /// The sound's noise floor in dBFS, measured for noise reduction.
    pub noise_floor: Option<f64>,
}

/// A path written inside a filtergraph option: forward slashes, `:` and `'` escaped, the same
/// as `logfootage::filter` does for its LUT.
pub fn graph_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
}

/// A number for a filter option: up to 4 decimals, no trailing zeros, no "-0".
pub(crate) fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

/// Whether this ffmpeg has a filter, asked once per ffmpeg. If its list can't be read (its
/// layout has changed before), it is asked about the one filter instead.
pub fn has_filter(ffmpeg: &Path, name: &str) -> bool {
    static FILTERS: LazyLock<Mutex<HashMap<PathBuf, Vec<String>>>> = LazyLock::new(Mutex::default);
    let mut known = FILTERS.lock().unwrap_or_else(|e| e.into_inner());
    let list = known.entry(ffmpeg.to_path_buf()).or_insert_with(|| {
        let out = crate::finish::command(ffmpeg).args(["-hide_banner", "-filters"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        out.map(|o| parse_filters(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
    });
    if list.is_empty() {
        return described(ffmpeg, name);
    }
    list.iter().any(|f| f == name)
}

/// Whether `ffmpeg -h filter=NAME` describes the filter: "Filter vidstabdetect" when it has it,
/// "Unknown filter 'NAME'." when it doesn't (the same in ffmpeg 7 and 9).
pub(crate) fn described(ffmpeg: &Path, name: &str) -> bool {
    let out = crate::finish::command(ffmpeg).args(["-hide_banner", "-h", &format!("filter={name}")]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().next().is_some_and(|l| l.trim() == format!("Filter {name}")))
}

/// The filter names in `ffmpeg -filters`: " TSC afftdn  A->A  Denoise audio..." gives "afftdn".
/// The flags column is 3 characters up to ffmpeg 7 (timeline, slice threads, commands) and 2
/// from ffmpeg 8, which dropped the commands flag: " TS afftdn  A->A ...".
fn parse_filters(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let flags = w.next()?;
            let name = w.next()?;
            let io = w.next()?;
            let flags_ok = (2..=3).contains(&flags.len()) && flags.chars().all(|c| matches!(c, 'T' | 'S' | 'C' | '.'));
            (flags_ok && io.contains("->")).then(|| name.to_owned())
        })
        .collect()
}

/// The first video stream's frame rate from ffmpeg's description of a file ("29.97 fps").
pub fn parse_fps(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.trim_start().starts_with("Stream #") && l.contains("Video:"))?;
    line.split(", ").find_map(|part| part.trim().strip_suffix(" fps").and_then(|v| v.trim().parse::<f64>().ok())).filter(|f| *f > 0.0 && *f < 1000.0)
}

/// Standard base64 (for the scope pictures the Studio shows as data: links).
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// A setting that is plainly "off": zero within rounding.
pub(crate) fn off(v: f64) -> bool {
    !v.is_finite() || v.abs() < 1e-3
}

/// The facts a scope or stems request reports back, for the Studio.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Picture {
    /// A `data:image/png;base64,...` link.
    pub png: String,
    pub width: u32,
    pub height: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_numbers_and_tool_lists() {
        // The same escaping the log-footage LUT uses.
        let p = Path::new(r"C:\films\it's\x.cube");
        assert_eq!(format!("lut3d=file='{}':interp=tetrahedral", graph_path(p)), crate::logfootage::filter(p));
        assert_eq!(num(1.0), "1");
        assert_eq!(num(-0.00001), "0");
        assert_eq!(num(0.12345), "0.1235");
        assert_eq!(num(-2.5), "-2.5");
        // Real lines from ffmpeg 7.1 (3 flag characters) and 9.0.2 (2), legend included.
        let v7 = "Filters:\n  T.. = Timeline support\n  .S. = Slice threading\n  ..C = Command support\n  A = Audio input/output\n  | = Source or sink filter\n TSC afftdn            A->A       Denoise audio samples using FFT.\n ..C atempo            A->A       Adjust audio tempo.\n T.. deesser           A->A       Apply de-essing to the audio.\n ... vidstabdetect     V->V       Extract relative transformations, pass 1 of 2 for stabilization (see vidstabtransform for pass 2).\n ... vidstabtransform  V->V       Transform the frames, pass 2 of 2 for stabilization (see vidstabdetect for pass 1).\n .SC waveform          V->V       Video waveform monitor.\n";
        let v9 = "Filters:\n  T.. = Timeline support\n  .S. = Slice threading\n  A = Audio input/output\n  V = Video input/output\n  N = Dynamic number and/or type of input/output\n  | = Source or sink filter\n  ------\n TS aap               AA->A      Apply Affine Projection algorithm to first audio stream.\n TS afftdn            A->A       Denoise audio samples using FFT.\n .. atempo            A->A       Adjust audio tempo.\n T. deesser           A->A       Apply de-essing to the audio.\n .. vidstabdetect     V->V       Extract relative transformations, pass 1 of 2 for stabilization (see vidstabtransform for pass 2).\n .. vidstabtransform  V->V       Transform the frames, pass 2 of 2 for stabilization (see vidstabdetect for pass 1).\n .S waveform          V->V       Video waveform monitor.\n";
        let wanted = ["afftdn", "atempo", "deesser", "vidstabdetect", "vidstabtransform", "waveform"];
        assert_eq!(parse_filters(v7), wanted);
        assert_eq!(parse_filters(v9)[1..], wanted);
        assert_eq!(parse_filters(v9)[0], "aap");
        // Not filters: prose, or a flags column that isn't one.
        assert!(parse_filters("ffmpeg version 9.0.2 Copyright\n XYZ name A->A text\n T name\n").is_empty());
        let probe = "  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080, 8000 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)\n";
        assert_eq!(parse_fps(probe), Some(29.97));
        assert_eq!(parse_fps("  Stream #0:1: Audio: aac, 48000 Hz"), None);
        assert_eq!(base64(b"hi"), "aGk=");
        assert_eq!(base64(b"hey"), "aGV5");
        assert_eq!(base64(b"h"), "aA==");
        assert_eq!(base64(&[0xfb, 0xff, 0x00]), "+/8A");
    }
}
