//! Manual finishing of what a film's chat made (0.5.3): trim it, set its look and its sound, and
//! save the result as a new version next to the original (never over it). The Studio previews the
//! same settings live: exposure is a brightness multiplier of 2^x (one stop each way), contrast and
//! saturation are 1 + x (contrast at half strength), warmth scales red up and blue down by 12% at
//! full, the same as the player's CSS filter and its warmth matrix.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// What the user set. Look values run -1..1 with 0 as the original.
#[derive(Deserialize, Serialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Edits {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub exposure: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub warmth: f64,
    pub gain_db: f64,
    pub mute: bool,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Integrated loudness to level to (LUFS), or none to keep the level.
    pub loudness: Option<f64>,
    /// Titles, text and logos over the picture, bottom first.
    pub layers: Vec<Layer>,
    /// What the new version is saved as: an H.264 delivery file (the default) or a master.
    pub format: Format,
    /// Convert log footage (Sony S-Log3) to normal Rec.709 color first (rw_studio::logfootage).
    pub log: Option<crate::logfootage::Log>,
    /// The conversion's LUT file, written by `render` for `log`.
    #[serde(skip)]
    pub lut: Option<PathBuf>,
    /// 0.8.0 color: wheels, curves, tone, white balance, noise reduction, sharpening, a LUT (rw_studio::effects::color).
    pub color: crate::effects::color::Color,
    /// 0.8.0 sound: voice cleanup, high-pass, EQ, compressor, de-esser (rw_studio::effects::audio).
    pub audio: crate::effects::audio::Audio,
    /// 0.8.0 fixes: stabilizing, speed, blur boxes (rw_studio::effects::motion).
    pub motion: crate::effects::motion::Motion,
    /// Encode H.264 and HEVC on the graphics card when it can (rw_studio::effects::gpu).
    pub gpu: bool,
    /// The paths of the values the user set by hand (`audio.cleanup`, `color.gain`), sorted; the
    /// film's chat leaves those as they are unless the user asks it (docs/TIMELINE.md section 2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_by_hand: Vec<String>,
    /// What `prepare` found for this render: the LUT file, the camera's motion, the frame rate.
    #[serde(skip)]
    pub ready: crate::effects::Ready,
}

/// The file a new version is saved as. H.264 is for watching and posting; the others are
/// masters for grading, archiving or another editor, at full chroma and 10-bit depth.
#[derive(Deserialize, Serialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// H.264 in MP4, keeping the source's chroma and bit depth where H.264 can (4:2:0, 4:2:2 or 4:4:4; 8 or 10-bit).
    #[default]
    H264,
    /// HEVC (H.265) 10-bit in MP4, at the source's chroma.
    Hevc10,
    /// Apple ProRes 422 HQ: 10-bit 4:2:2 in a QuickTime MOV with 24-bit PCM sound.
    ProresHq,
    /// Apple ProRes 4444: 10-bit 4:4:4, with the source's alpha channel when it has one, MOV with PCM.
    /// Named as the Studio sends it, like `prores_hq` (snake case alone would make it `prores4444`).
    #[serde(rename = "prores_4444", alias = "prores4444")]
    Prores4444,
    /// Avid DNxHR HQX: 10-bit 4:2:2 in a MOV with 24-bit PCM sound.
    DnxhrHqx,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::H264 | Format::Hevc10 => "mp4",
            Format::ProresHq | Format::Prores4444 | Format::DnxhrHqx => "mov",
        }
    }
    /// A master keeps uncompressed sound; the delivery formats use AAC.
    pub(crate) fn master(self) -> bool {
        self.extension() == "mov"
    }
    /// Whether the source's picture can be kept as it is (no picture change asked for):
    /// only into the same delivery codec. A master is always encoded, so it is exactly the
    /// format asked for (a ProRes source may be another ProRes flavour).
    fn can_copy(self, vcodec: Option<&str>) -> bool {
        match self {
            Format::H264 => vcodec == Some("h264"),
            Format::Hevc10 => vcodec == Some("hevc"),
            _ => false,
        }
    }
    pub(crate) fn video_args(self, pix: Option<&str>) -> Vec<String> {
        let pix = pix.unwrap_or("yuv420p");
        let chroma = if pix.starts_with("yuv444") || pix.starts_with("yuva444") || pix.starts_with("gbr") || pix.starts_with("rgb") {
            "444"
        } else if pix.starts_with("yuv422") || pix.starts_with("yuva422") {
            "422"
        } else {
            "420"
        };
        let alpha = ["yuva", "rgba", "argb", "bgra", "abgr", "gbrap"].iter().any(|a| pix.starts_with(a));
        let v: Vec<String> = match self {
            Format::H264 => {
                let keep = ["yuv420p", "yuv422p", "yuv444p", "yuv420p10le", "yuv422p10le", "yuv444p10le"];
                let pix = if keep.contains(&pix) { pix } else { "yuv420p" };
                ["-c:v", "libx264", "-preset", "medium", "-crf", "16", "-pix_fmt", pix].map(String::from).to_vec()
            }
            Format::Hevc10 => {
                let pix = format!("yuv{chroma}p10le");
                ["-c:v", "libx265", "-preset", "medium", "-crf", "16", "-x265-params", "log-level=error", "-tag:v", "hvc1", "-pix_fmt", &pix].map(String::from).to_vec()
            }
            Format::ProresHq => ["-c:v", "prores_ks", "-profile:v", "3", "-vendor", "apl0", "-pix_fmt", "yuv422p10le"].map(String::from).to_vec(),
            Format::Prores4444 => {
                let pix = if alpha { "yuva444p10le" } else { "yuv444p10le" };
                ["-c:v", "prores_ks", "-profile:v", "4", "-vendor", "apl0", "-pix_fmt", pix].map(String::from).to_vec()
            }
            Format::DnxhrHqx => ["-c:v", "dnxhd", "-profile:v", "dnxhr_hqx", "-pix_fmt", "yuv422p10le"].map(String::from).to_vec(),
        };
        v
    }
}

/// One layer over the picture. A title or text layer arrives as a full-frame transparent PNG the
/// Studio drew (the same picture its preview shows); a logo is an image file in the film, scaled
/// to `w` x `h` pixels at `x`, `y`. Times are on the clip's own timeline.
#[derive(Deserialize, Serialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Layer {
    pub png: Option<String>,
    pub file: Option<String>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub start: f64,
    pub end: f64,
    /// "none", "fade" or "slide" (a fade with a short rise).
    pub anim: String,
    pub opacity: f64,
}

const ANIM: f64 = 0.4;

/// Decode standard base64 (the Studio's PNG data), ignoring whitespace and an optional data: prefix.
fn base64(text: &str) -> Result<Vec<u8>> {
    let text = text.split_once("base64,").map(|(_, b)| b).unwrap_or(text);
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => bail!("A layer's picture is not valid."),
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// The filter graph for the look and the layers, from [0:v] to [vout]; layer i is input i + 1.
fn layer_graph(e: &Edits, start: f64, seconds: f64) -> String {
    let mut g = format!("[0:v]{}[v0]", video_filter(e).unwrap_or_else(|| "null".into()));
    for (i, l) in e.layers.iter().enumerate() {
        let k = i + 1;
        let (s, t) = ((l.start - start).max(0.0), (l.end - start).min(seconds));
        let d = ANIM.min(((t - s) / 2.0).max(0.01));
        let mut f = String::from("format=rgba");
        if l.png.is_none() {
            f.push_str(&format!(",scale={}:{}", l.w.round().max(2.0), l.h.round().max(2.0)));
        }
        let a = if l.opacity > 0.0 && l.opacity < 1.0 { l.opacity } else { 1.0 };
        if a < 1.0 {
            f.push_str(&format!(",colorchannelmixer=aa={a:.3}"));
        }
        if l.anim != "none" {
            f.push_str(&format!(",fade=t=in:st={s:.3}:d={d:.3}:alpha=1,fade=t=out:st={:.3}:d={d:.3}:alpha=1", (t - d).max(s)));
        }
        let (x, y) = if l.png.is_some() { (0.0, 0.0) } else { (l.x.round(), l.y.round()) };
        let y = if l.anim == "slide" {
            format!("'{y}+H*0.04*(1-min(1,max(0,(t-{s:.3})/{d:.3})))+H*0.04*min(1,max(0,(t-{:.3})/{d:.3}))'", t - d)
        } else {
            format!("{y}")
        };
        g.push_str(&format!(";[{k}:v]{f}[l{k}];[v{}][l{k}]overlay=x={x}:y={y}:enable='between(t,{s:.3},{t:.3})':shortest=1[v{k}]", k - 1));
    }
    // A speed change (0.8.0) comes after the layers, which are timed on the clip.
    let retime = crate::effects::motion::retime(&e.motion, e.ready.fps);
    g.push_str(&format!(";[v{}]{}[vout]", e.layers.len(), retime.as_deref().unwrap_or("null")));
    g
}

/// Where ffmpeg starts reading for an In point: cut down to the millisecond, never rounded up, as
/// the scopes do. ffmpeg starts at the first frame at or after it, so a frame's own time
/// (1.33467 s) rounded up (1.335) skipped that frame on a file with exact timestamps (MP4), and
/// the save began on the next one. The save and its stabilize measurement both read from here.
fn seek_to(start: f64) -> String {
    format!("{:.3}", (start * 1000.0 + 1e-6).floor() / 1000.0)
}

pub(crate) fn command(ffmpeg: &Path) -> Command {
    let mut c = Command::new(ffmpeg);
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    c
}

/// A video's length, pixel format and whether it has sound, read from ffmpeg's description of it.
#[derive(Debug, Default, PartialEq)]
pub struct Probe {
    pub seconds: f64,
    pub pix_fmt: Option<String>,
    /// The picture's codec as ffmpeg names it: "h264", "hevc", "prores", "dnxhd", ...
    pub vcodec: Option<String>,
    /// The first sound stream's codec: "aac", "pcm_s24le", ...
    pub acodec: Option<String>,
    pub audio: bool,
}

fn parse_probe(text: &str) -> Probe {
    let mut p = Probe::default();
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("Duration: ") {
            let t = rest.split(',').next().unwrap_or("");
            let parts: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            if parts.len() == 3 {
                p.seconds = parts[0] * 3600.0 + parts[1] * 60.0 + parts[2];
            }
        }
        if l.starts_with("Stream #") && l.contains("Video:") && p.pix_fmt.is_none() {
            let after = l.split("Video:").nth(1).unwrap_or("");
            p.vcodec = after.split_whitespace().next().map(|c| c.trim_end_matches(',').to_owned());
            // "h264 (High 4:2:2) (avc1 / ...), yuv422p10le(tv, bt709, progressive), 3840x2160, ..."
            p.pix_fmt = after
                .split(", ")
                .map(|s| s.split('(').next().unwrap_or("").trim())
                .find(|s| s.starts_with("yuv") || s.starts_with("gbr") || s.starts_with("rgb") || s.starts_with("nv12"))
                .map(str::to_owned);
        }
        if l.starts_with("Stream #") && l.contains("Audio:") {
            if !p.audio {
                let after = l.split("Audio:").nth(1).unwrap_or("");
                p.acodec = after.split_whitespace().next().map(|c| c.trim_end_matches(',').to_owned());
            }
            p.audio = true;
        }
    }
    p
}

pub fn probe(ffmpeg: &Path, input: &Path) -> Result<Probe> {
    probe_input(command(ffmpeg), input)
}

/// Probe the same local MP4 demuxer used by the publishing encode.
pub(crate) fn probe_publish_mp4(ffmpeg: &Path, input: &Path) -> Result<Probe> {
    let mut cmd = command(ffmpeg);
    cmd.args(["-protocol_whitelist", "file", "-f", "mov"]);
    probe_input(cmd, input)
}

fn probe_input(mut cmd: Command, input: &Path) -> Result<Probe> {
    let out = cmd.arg("-hide_banner").arg("-i").arg(input).stdin(Stdio::null()).output().context("ffmpeg could not be started")?;
    let p = parse_probe(&String::from_utf8_lossy(&out.stderr));
    ensure!(p.seconds > 0.0, "ffmpeg could not read that video.");
    Ok(p)
}

/// The sound's level over time: one value per 50 ms, 0 (-60 dBFS or quieter) to 100 (0 dBFS).
pub fn levels(ffmpeg: &Path, input: &Path) -> Result<Vec<u8>> {
    let mut child = command(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(input)
        .args(["-vn", "-ac", "1", "-ar", "4000", "-f", "s16le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("ffmpeg could not be started")?;
    let mut raw = Vec::new();
    child.stdout.take().context("no sound")?.read_to_end(&mut raw)?;
    let _ = child.wait();
    let samples: Vec<i16> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    Ok(samples
        .chunks(200)
        .map(|w| {
            let peak = w.iter().map(|s| (*s as i32).unsigned_abs()).max().unwrap_or(0) as f64 / 32768.0;
            let db = if peak <= 0.0 { -60.0 } else { 20.0 * peak.log10() };
            (((db.clamp(-60.0, 0.0) + 60.0) / 60.0) * 100.0).round() as u8
        })
        .collect())
}

pub(crate) fn video_filter(e: &Edits) -> Option<String> {
    let mut f = Vec::new();
    // Log footage becomes normal color before the look is applied on top.
    if let Some(lut) = &e.lut {
        f.push(crate::logfootage::filter(lut));
    }
    let k = 2f64.powf(e.exposure.clamp(-1.0, 1.0));
    if (k - 1.0).abs() > 1e-3 {
        f.push(format!("colorchannelmixer=rr={k:.4}:gg={k:.4}:bb={k:.4}"));
    }
    let (c, s) = (1.0 + 0.5 * e.contrast.clamp(-1.0, 1.0), 1.0 + e.saturation.clamp(-1.0, 1.0));
    if (c - 1.0).abs() > 1e-3 || (s - 1.0).abs() > 1e-3 {
        f.push(format!("eq=contrast={c:.4}:saturation={s:.4}"));
    }
    let w = e.warmth.clamp(-1.0, 1.0) * 0.12;
    if w.abs() > 1e-3 {
        f.push(format!("colorchannelmixer=rr={:.4}:bb={:.4}", 1.0 + w, 1.0 - w));
    }
    // 0.8.0 (rw_studio::effects): color, then the blur boxes (on what the user drew them
    // over), then stabilizing. A speed change is Finish's own and comes in `arguments`.
    f.extend(crate::effects::color::filter(&e.color, e.ready.look_lut.as_deref()));
    let mixed = e.motion.smooth && e.motion.factor() < 1.0 - 1e-3;
    f.extend(crate::effects::motion::blur(&e.motion.blur, e.start.unwrap_or(0.0), e.ready.fps, &e.ready.frames, mixed, &blur_tag()));
    f.extend(crate::effects::motion::stabilize(e.motion.stabilize, e.ready.transforms.as_deref()));
    (!f.is_empty()).then(|| f.join(","))
}

/// A new name for a filter graph's blur-box links, so two clips' boxes never share one.
fn blur_tag() -> String {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    format!("rwblur{}x", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

pub(crate) fn audio_filter(e: &Edits, seconds: f64) -> Option<String> {
    // 0.8.0: the voice tools come first, before the level, the fades and the leveller.
    let f: Vec<String> = crate::effects::audio::filter(&e.audio, e.ready.noise_floor).into_iter().chain(level_filter(e, seconds)).collect();
    (!f.is_empty()).then(|| f.join(","))
}

/// The part of `audio_filter` after the voice tools: the level, the fades and the leveller. The
/// edit's preview keeps each clip's sound from before it (0.9.2), so the player can play these live.
pub(crate) fn level_filter(e: &Edits, seconds: f64) -> Option<String> {
    let mut f: Vec<String> = Vec::new();
    if e.gain_db.abs() > 0.01 {
        f.push(format!("volume={:.2}dB", e.gain_db.clamp(-60.0, 24.0)));
    }
    if e.fade_in > 0.0 {
        f.push(format!("afade=t=in:st=0:d={:.3}", e.fade_in.min(seconds)));
    }
    if e.fade_out > 0.0 {
        let d = e.fade_out.min(seconds);
        f.push(format!("afade=t=out:st={:.3}:d={d:.3}", (seconds - d).max(0.0)));
    }
    if let Some(l) = e.loudness {
        f.push(format!("loudnorm=I={:.1}:TP=-1:LRA=11,aresample=48000", l.clamp(-30.0, -5.0)));
    }
    (!f.is_empty()).then(|| f.join(","))
}

/// The next free name for a new version of `input` in its folder: <stem>-edit-N.<ext>
/// (mp4 for delivery files, mov for masters).
pub fn version_path(input: &Path, ext: &str) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new("."));
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    // Versions of a version count on from the original's name.
    let base = match stem.rsplit_once("-edit-") {
        Some((b, n)) if n.chars().all(|c| c.is_ascii_digit()) => b,
        _ => stem,
    };
    (1..).map(|n| dir.join(format!("{base}-edit-{n}.{ext}"))).find(|p| !p.exists()).unwrap()
}

/// Why a save with nothing to do is refused. An In the user moved but left inside the first
/// frame went back to that frame's start, 0: "trim it" would tell them to do what they did.
fn nothing_changed(e: &Edits) -> String {
    match e.ready.in_on_first_frame {
        Some(at) => format!(
            "Nothing has changed yet: In is already on the first frame ({} s is still inside it). Move In past it or Out earlier, add a layer, change its look, sound or speed, or pick another format.",
            crate::effects::num(at)
        ),
        None => "Nothing has changed yet: trim it, add a layer, change its look, sound or speed, or pick another format.".into(),
    }
}

/// The ffmpeg arguments for a new version (separate so they can be checked without ffmpeg).
pub fn arguments(input: &Path, output: &Path, e: &Edits, p: &Probe, layers: &[PathBuf]) -> Result<Vec<String>> {
    let start = e.start.unwrap_or(0.0).clamp(0.0, p.seconds);
    let end = e.end.unwrap_or(p.seconds).clamp(0.0, p.seconds);
    ensure!(end - start >= 0.1, "The part to keep is too short: set Out after In.");
    let trimmed = start > 0.0 || end < p.seconds - 0.01;
    let seconds = end - start;
    let vf = video_filter(e);
    let af = if e.mute { None } else { audio_filter(e, seconds) };
    // 0.8.0: a speed change comes last on the picture (after the layers when there are any)
    // and on the sound (pitch kept), and the new version is that much shorter or longer.
    let speed = e.motion.factor();
    let retimed = (speed - 1.0).abs() > 1e-3;
    let join = |a: Option<String>, b: Option<String>| match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a},{b}")),
        (a, b) => a.or(b),
    };
    let vf = join(vf, crate::effects::motion::retime(&e.motion, e.ready.fps));
    let af = if e.mute { None } else { join(af, crate::effects::audio::tempo(speed)) };
    // Saving in another format is a change of its own (a ProRes master of an H.264 clip, say).
    let converting = !e.format.can_copy(p.vcodec.as_deref());
    ensure!(
        trimmed || vf.is_some() || af.is_some() || (e.mute && p.audio) || !e.layers.is_empty() || converting,
        "{}",
        nothing_changed(e)
    );
    ensure!(layers.len() == e.layers.len(), "A layer's picture is missing.");
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-nostats".into(), "-progress".into(), "pipe:1".into()];
    if start > 0.0 {
        a.extend(["-ss".into(), seek_to(start)]);
    }
    a.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    for l in layers {
        a.extend(["-loop".into(), "1".into(), "-i".into(), l.to_string_lossy().into_owned()]);
    }
    if trimmed || !layers.is_empty() || retimed {
        a.extend(["-t".into(), format!("{:.3}", seconds / speed)]);
    }
    let graph = !layers.is_empty();
    if graph {
        a.extend(["-filter_complex".into(), layer_graph(e, start, seconds), "-map".into(), "[vout]".into()]);
    } else {
        a.extend(["-map".into(), "0:v:0".into()]);
    }
    if p.audio && !e.mute {
        a.extend(["-map".into(), "0:a:0?".into()]);
    }
    if vf.is_none() && !trimmed && !graph && !converting {
        a.extend(["-c:v".into(), "copy".into()]);
    } else {
        if let (Some(vf), false) = (vf, graph) {
            a.extend(["-vf".into(), vf]);
        }
        // On the graphics card when `prepare` found it can encode this (0.8.0), else as before.
        let card = if e.ready.nvenc { crate::effects::gpu::args(e.format, p.pix_fmt.as_deref()) } else { None };
        a.extend(card.unwrap_or_else(|| e.format.video_args(p.pix_fmt.as_deref())));
    }
    if p.audio && !e.mute {
        // A master keeps its sound uncompressed (24-bit PCM, 48 kHz); delivery files use AAC.
        let (codec, rate): (&[&str], &[&str]) = if e.format.master() {
            (&["-c:a", "pcm_s24le"], &["-ar", "48000"])
        } else {
            (&["-c:a", "aac"], &["-b:a", "320k"])
        };
        match af {
            Some(af) => {
                a.extend(["-af".into(), af]);
                a.extend(codec.iter().chain(rate).map(|s| s.to_string()));
            }
            None if trimmed || converting => a.extend(codec.iter().chain(rate).map(|s| s.to_string())),
            None => a.extend(["-c:a".into(), "copy".into()]),
        }
    }
    a.extend(["-movflags".into(), "+faststart".into(), output.to_string_lossy().into_owned()]);
    Ok(a)
}

/// Render a new version of `input` with the user's edits. Calls `progress` with 0..=100.
/// Returns the new file's path.
pub fn render(ffmpeg: &Path, film: &Path, input: &Path, e: &Edits, mut progress: impl FnMut(u8)) -> Result<PathBuf> {
    let p = probe(ffmpeg, input)?;
    let output = version_path(input, e.format.extension());
    let tmp = tempfile::tempdir()?;
    let mut e = e.clone();
    if let Some(log) = e.log {
        e.lut = Some(crate::logfootage::lut_file(tmp.path(), log)?);
    }
    // 0.8.0: the LUT, the camera's motion, the frame rate and the graphics card. Measuring the
    // motion for stabilizing is the first 30% of the progress when it has to run.
    let mut base = 0u32;
    prepare(ffmpeg, film, input, &p, &mut e, |pct| {
        base = 30;
        progress((pct as u32 * 30 / 100) as u8)
    })?;
    let mut layers = Vec::new();
    for (i, l) in e.layers.iter().enumerate() {
        let path = match (&l.png, &l.file) {
            (Some(data), _) => {
                let path = tmp.path().join(format!("layer{i}.png"));
                std::fs::write(&path, base64(data)?)?;
                path
            }
            (None, Some(file)) => {
                let rel = Path::new(file);
                ensure!(!file.is_empty() && !rel.is_absolute() && rel.components().all(|c| matches!(c, std::path::Component::Normal(_))), "A logo must be a file in this film.");
                let path = film.join(rel);
                ensure!(path.is_file(), "The logo file {file} is missing.");
                path
            }
            _ => bail!("A layer has no picture."),
        };
        layers.push(path);
    }
    let seconds = ((e.end.unwrap_or(p.seconds) - e.start.unwrap_or(0.0)) / e.motion.factor()).max(0.1);
    let mut report = |pct: u8| progress((base + pct as u32 * (100 - base) / 100) as u8);
    let args = arguments(input, &output, &e, &p, &layers)?;
    if let Err(said) = run(ffmpeg, &args, seconds, &mut report) {
        let _ = std::fs::remove_file(&output);
        // A save the graphics card couldn't make is made again on the processor, without a word.
        if !e.ready.nvenc {
            bail!("ffmpeg stopped: {said}");
        }
        e.ready.nvenc = false;
        let args = arguments(input, &output, &e, &p, &layers)?;
        if let Err(said) = run(ffmpeg, &args, seconds, &mut report) {
            let _ = std::fs::remove_file(&output);
            bail!("ffmpeg stopped: {said}");
        }
    }
    progress(100);
    Ok(output)
}

/// Run ffmpeg with `-progress pipe:1` among its arguments, telling `progress` 0..=99 of
/// `seconds` of output; on failure, its last line of diagnostics.
fn run(ffmpeg: &Path, args: &[String], seconds: f64, progress: &mut impl FnMut(u8)) -> std::result::Result<(), String> {
    let mut child = command(ffmpeg).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| "ffmpeg could not be started".to_owned())?;
    let mut err = child.stderr.take().ok_or("no ffmpeg diagnostics")?;
    let tail = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    for line in BufReader::new(child.stdout.take().ok_or("no ffmpeg progress")?).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")).and_then(|v| v.trim().parse::<f64>().ok()) {
            progress(((us / 1e6 / seconds.max(0.1)) * 100.0).clamp(0.0, 99.0) as u8);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let said = tail.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail").trim().to_owned())
    }
}

/// Find what the 0.8.0 effects need before a render, into `e.ready`: the user's LUT (checked to
/// be a .cube in the film), the camera's motion for stabilizing (measured once for each version
/// of the clip and part of it, kept in the film's `work/.stabilize`; `progress` hears 0..=100
/// while it's measured), the frame rate for a speed change, and whether the graphics card can
/// encode when `gpu` is asked for, and the sound's noise floor for noise reduction. The
/// timeline calls `prepare_frames` for each clip instead.
pub fn prepare(ffmpeg: &Path, film: &Path, input: &Path, p: &Probe, e: &mut Edits, progress: impl FnMut(u8)) -> Result<()> {
    prepare_frames(ffmpeg, film, input, p, e, Frames::Seek, progress)
}

/// Which frames the stabilizing measurement reads. vid.stab's transform takes the moves in
/// order, one per frame, so the measurement must start on the very frame the render starts on.
pub enum Frames<'a> {
    /// From `e.start` to `e.end`, seeking the file to the millisecond, as a Finish save does.
    /// Older measurements are pruned straight after a new one.
    Seek,
    /// The frames a timeline clip's own input gives: `args` (its `-ss`, `-t` and `-i` options),
    /// then `filter` on that input's picture, `seconds` long. The caller prunes once its
    /// render's measurements are all made (`prune_motion`), so none goes before the render reads it.
    Input { args: &'a [String], filter: &'a str, seconds: f64 },
}

/// The measurements kept in a film's `work/.stabilize` at most, besides those in use.
const MOTION_KEPT: usize = 24;

/// Remove the oldest stabilizing measurements once there are more than a few, never one in `keep`
/// (those a render is about to read). A measurement is "used" when made or found again.
pub fn prune_motion(film: &Path, keep: &[PathBuf]) {
    let dir = film.join("work").join(".stabilize");
    let mut old: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|x| x == "trf") && !p.to_string_lossy().ends_with(".part.trf"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    if old.len() <= MOTION_KEPT {
        return;
    }
    old.sort();
    let extra = old.len() - MOTION_KEPT;
    for (_, f) in old.iter().filter(|(_, f)| !keep.contains(f)).take(extra) {
        let _ = std::fs::remove_file(f);
    }
}

/// `prepare`, with the stabilizing measurement read from `frames`.
pub fn prepare_frames(ffmpeg: &Path, film: &Path, input: &Path, p: &Probe, e: &mut Edits, frames: Frames, mut progress: impl FnMut(u8)) -> Result<()> {
    use crate::effects::{gpu, has_filter, motion};
    // Finish's In is where the playhead stopped (or the chat put it), inside the frame on screen
    // there. ffmpeg's seek keeps only the frames starting at or after it, so the save lost that
    // frame and ran a frame early from then on. In moves back to the frame's start, and the
    // save, its stabilize measurement and its blur boxes all count from there.
    if matches!(frames, Frames::Seek)
        && let Some(at) = e.start.filter(|s| s.is_finite() && *s > 0.0)
        && let Some(t) = motion::frame_start(ffmpeg, input, at)
    {
        e.start = Some(t.max(0.0));
        // Inside the first frame, In is back on the clip's start: nothing is trimmed.
        if t <= 0.0 {
            e.ready.in_on_first_frame = Some(at);
        }
    }
    e.ready.look_lut = match &e.color.lut {
        Some(rel) => Some(crate::effects::color::find_lut(film, rel)?),
        None => None,
    };
    let retimed = (e.motion.factor() - 1.0).abs() > 1e-3;
    // A blur box for a while covers the frames on screen while it is: their times, and the
    // rate for when they can't be read.
    let timed_blur = e.motion.blur.iter().any(|b| b.end > b.start + 1e-3);
    if (retimed || timed_blur) && e.ready.fps.is_none() {
        let out = command(ffmpeg).arg("-hide_banner").arg("-i").arg(input).stdin(Stdio::null()).output();
        e.ready.fps = out.ok().and_then(|o| crate::effects::parse_fps(&String::from_utf8_lossy(&o.stderr)));
    }
    if timed_blur && e.ready.frames.is_empty() {
        e.ready.frames = motion::frame_times(ffmpeg, input, &e.motion.blur);
    }
    if e.audio.cleanup > 1e-3 && p.audio && e.ready.noise_floor.is_none() {
        let start = e.start.unwrap_or(0.0).clamp(0.0, p.seconds);
        e.ready.noise_floor = crate::effects::audio::noise_floor(ffmpeg, input, start, e.end.unwrap_or(p.seconds).clamp(start, p.seconds) - start)?;
    }
    e.ready.nvenc = e.gpu && gpu::encoder(e.format).is_some_and(|enc| gpu::args(e.format, p.pix_fmt.as_deref()).is_some() && gpu::works(ffmpeg, enc));
    let s = e.motion.stabilize.clamp(0.0, 1.0);
    e.ready.transforms = None;
    if s < 1e-3 || !has_filter(ffmpeg, "vidstabdetect") || !has_filter(ffmpeg, "vidstabtransform") {
        return Ok(());
    }
    let start = e.start.unwrap_or(0.0).clamp(0.0, p.seconds);
    let end = e.end.unwrap_or(p.seconds).clamp(start, p.seconds);
    let meta = std::fs::metadata(input)?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0);
    let rel = input.strip_prefix(film).unwrap_or(input).to_string_lossy().replace('\\', "/");
    let shaky = motion::detect(s, Path::new("x"));
    // The key names exactly the frames measured: Finish's millisecond seek, or the timeline
    // clip's input and chain (its seek point and lengths to the microsecond; not where the
    // film's folder is, which the file's own name above stands for).
    let cut = match &frames {
        Frames::Seek => format!("{}|{end:.3}", seek_to(start)),
        Frames::Input { args, filter, .. } => {
            let opts: Vec<&str> = args.iter().map(String::as_str).filter(|a| Path::new(a) != input).collect();
            format!("input|{}|{filter}", opts.join(" "))
        }
    };
    let key: String = sha2::Sha256::digest(format!("{rel}|{}|{mtime}|{cut}|{shaky}", meta.len()).as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let dir = film.join("work").join(".stabilize");
    let trf = dir.join(format!("{key}.trf"));
    if trf.is_file() {
        // Found again: it counts as new, so pruning keeps it longest.
        if let Ok(f) = std::fs::File::options().write(true).open(&trf) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
    } else {
        std::fs::create_dir_all(&dir)?;
        let part = dir.join(format!("{key}.part.trf"));
        let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-nostats", "-progress", "pipe:1"].map(String::from).to_vec();
        let seconds = match &frames {
            Frames::Seek => {
                if start > 0.0 {
                    a.extend(["-ss".into(), seek_to(start)]);
                }
                a.extend(["-i".into(), input.to_string_lossy().into_owned(), "-t".into(), format!("{:.3}", end - start)]);
                a.extend(["-map".into(), "0:v:0".into(), "-vf".into(), motion::detect(s, &part)]);
                end - start
            }
            Frames::Input { args, filter, seconds } => {
                a.extend(args.iter().cloned());
                a.extend(["-filter_complex".into(), format!("[0:v]{filter},{}[m]", motion::detect(s, &part)), "-map".into(), "[m]".into()]);
                *seconds
            }
        };
        a.extend(["-f".into(), "null".into(), "-".into()]);
        run(ffmpeg, &a, seconds, &mut progress).map_err(|said| {
            let _ = std::fs::remove_file(&part);
            anyhow::anyhow!("The camera's motion couldn't be measured for stabilizing: {said}")
        })?;
        std::fs::rename(&part, &trf)?;
        if matches!(frames, Frames::Seek) {
            prune_motion(film, std::slice::from_ref(&trf));
        }
    }
    progress(100);
    e.ready.transforms = Some(trf);
    Ok(())
}

/// The scopes for the frame of `input` at `at` seconds, with the look as it would be saved
/// (0.8.0): Log footage, exposure to white balance, the LUT, noise reduction and sharpening; drawn
/// at `size`, the device pixels the app shows them at.
pub fn scopes(ffmpeg: &Path, film: &Path, input: &Path, at: f64, e: &Edits, size: crate::effects::scopes::Size) -> Result<crate::effects::scopes::Scopes> {
    let tmp = tempfile::tempdir()?;
    let mut e = Edits { motion: Default::default(), layers: vec![], ..e.clone() };
    if let Some(log) = e.log {
        e.lut = Some(crate::logfootage::lut_file(tmp.path(), log)?);
    }
    if let Some(rel) = &e.color.lut {
        e.ready.look_lut = Some(crate::effects::color::find_lut(film, rel)?);
    }
    crate::effects::scopes::read(ffmpeg, input, at, video_filter(&e).as_deref(), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finish keeps the paths the user set by hand (docs/TIMELINE.md section 2): the dock sends
    /// them with Save and they come back; edits without any have no list in their JSON.
    #[test]
    fn edits_keep_the_paths_set_by_hand() {
        let e: Edits = serde_json::from_str(r#"{"exposure":0.3,"audio":{"cleanup":1},"set_by_hand":["audio.cleanup","exposure"]}"#).unwrap();
        assert_eq!(e.set_by_hand, ["audio.cleanup", "exposure"]);
        let back = serde_json::to_value(&e).unwrap();
        assert_eq!(back["set_by_hand"], serde_json::json!(["audio.cleanup", "exposure"]));
        assert!(serde_json::to_value(Edits::default()).unwrap().get("set_by_hand").is_none());
    }

    /// Pruning keeps the newest measurements, never one in use, and never a half-made one.
    #[test]
    fn pruning_keeps_what_a_render_reads() {
        let film = tempfile::tempdir().unwrap();
        let dir = film.path().join("work").join(".stabilize");
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let trf: Vec<PathBuf> = (0..30)
            .map(|i| {
                let p = dir.join(format!("{i:02}.trf"));
                std::fs::write(&p, "x").unwrap();
                std::fs::File::options().write(true).open(&p).unwrap().set_modified(t0 + std::time::Duration::from_secs(i)).unwrap();
                p
            })
            .collect();
        std::fs::write(dir.join("99.part.trf"), "x").unwrap();
        // The three oldest are in use: the six oldest of the rest go.
        prune_motion(film.path(), &trf[..3]);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let want: Vec<String> = (0..3).chain(9..30).map(|i| format!("{i:02}.trf")).chain(["99.part.trf".to_owned()]).collect();
        assert_eq!(left, want);
        // 24 and fewer: nothing goes.
        prune_motion(film.path(), &[]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 25);
    }

    /// ffmpeg 9.x nests a MOV's streams under a stream group when it has a timecode track (camera
    /// files do); the streams are read the same (9.0.2's own words).
    #[test]
    fn reads_ffmpeg_9_stream_groups() {
        let text = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'tc.mov':
  Metadata:
    major_brand     : qt  
    minor_version   : 512
    compatible_brands: qt  
    encoder         : Lavf63.1.102
  Duration: 00:00:01.00, start: 0.000000, bitrate: 82 kb/s
  Stream group #0:0[0x2]: Track Reference:
    Stream #0:0[0x1]: Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 96x64 [SAR 1:1 DAR 3:2], 68 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)
      Metadata:
        handler_name    : VideoHandler
        vendor_id       : FFMP
        encoder         : Lavc63.1.102 libx264
        timecode        : 01:00:00;00
    Stream #0:1[0x2](eng): Data: none (tmcd / 0x64636D74), 0 kb/s
      Metadata:
        handler_name    : TimeCodeHandler
        timecode        : 01:00:00;00
At least one output file must be specified
"#;
        assert_eq!(parse_probe(text), Probe { seconds: 1.0, pix_fmt: Some("yuv420p".into()), vcodec: Some("h264".into()), acodec: None, audio: false });
    }

    #[test]
    fn reads_ffmpeg_and_builds_a_version() {
        let text = "Input #0, mov,mp4\n  Duration: 00:00:59.55, start: 0.000000, bitrate: 46000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High 4:2:2) (avc1 / 0x31637661), yuv422p10le(tv, bt709, progressive), 3840x2160, 45000 kb/s, 60 fps\n  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 320 kb/s\n";
        let p = parse_probe(text);
        assert_eq!(p, Probe { seconds: 59.55, pix_fmt: Some("yuv422p10le".into()), vcodec: Some("h264".into()), acodec: Some("aac".into()), audio: true });
        let e = Edits { start: Some(2.0), end: Some(30.0), exposure: 0.5, warmth: 1.0, gain_db: -3.0, fade_out: 1.0, loudness: Some(-14.0), ..Default::default() };
        let a = arguments(Path::new("in.mp4"), Path::new("out.mp4"), &e, &p, &[]).unwrap().join(" ");
        assert!(a.contains("-ss 2.000 -i in.mp4 -t 28.000"), "{a}");
        // An In on a frame's own time is cut down to the millisecond, never rounded up past that frame.
        assert_eq!((seek_to(40.0 * 1001.0 / 30000.0), seek_to(5.005), seek_to(2.0)), ("1.334".into(), "5.005".into(), "2.000".into()));
        assert!(a.contains("colorchannelmixer=rr=1.4142:gg=1.4142:bb=1.4142,colorchannelmixer=rr=1.1200:bb=0.8800"), "{a}");
        assert!(a.contains("-pix_fmt yuv422p10le"), "{a}");
        assert!(a.contains("volume=-3.00dB,afade=t=out:st=27.000:d=1.000,loudnorm=I=-14.0"), "{a}");
        // Sound only: the picture is copied, untouched.
        let s = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits { gain_db: 2.0, ..Default::default() }, &p, &[]).unwrap().join(" ");
        assert!(s.contains("-c:v copy") && s.contains("volume=2.00dB"), "{s}");
        // Nothing changed: refused.
        let none = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits::default(), &p, &[]).unwrap_err().to_string();
        assert!(none.starts_with("Nothing has changed yet: trim it,"), "{none}");
        // In moved, but inside the first frame: prepare put it back on 0, so still nothing to do,
        // and the refusal says In is on the first frame (not "trim it", which the user did).
        let mut first = Edits { start: Some(0.0), ..Default::default() };
        first.ready.in_on_first_frame = Some(0.02);
        let said = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &first, &p, &[]).unwrap_err().to_string();
        assert_eq!(said, "Nothing has changed yet: In is already on the first frame (0.02 s is still inside it). Move In past it or Out earlier, add a layer, change its look, sound or speed, or pick another format.");
        // With Out earlier too, it's trimmed: saved.
        first.end = Some(30.0);
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &first, &p, &[]).is_ok());
        // A lower third from 1 s to 5 s, sliding in: a graph with the overlay timed on the clip.
        let lower = Edits { layers: vec![Layer { png: Some("iVBORw0KGgo=".into()), start: 1.0, end: 5.0, anim: "slide".into(), ..Default::default() }], ..Default::default() };
        let g = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &lower, &p, &[PathBuf::from("l0.png")]).unwrap().join(" ");
        assert!(g.contains("-loop 1 -i l0.png -t 59.550 -filter_complex [0:v]null[v0];[1:v]format=rgba,fade=t=in:st=1.000:d=0.400:alpha=1"), "{g}");
        assert!(g.contains("enable='between(t,1.000,5.000)':shortest=1[v1];[v1]null[vout] -map [vout]"), "{g}");
        assert_eq!(base64("data:image/png;base64,aGk=").unwrap(), b"hi");
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("ad-edit-1.mp4");
        std::fs::write(&src, b"x").unwrap();
        assert_eq!(version_path(&src, "mp4").file_name().unwrap(), "ad-edit-2.mp4");
        assert_eq!(version_path(&src, "mov").file_name().unwrap(), "ad-edit-1.mov");
    }

    #[test]
    fn masters_are_encoded_in_their_own_codec_and_container() {
        let prores = Probe { seconds: 10.0, pix_fmt: Some("yuv422p10le".into()), vcodec: Some("prores".into()), acodec: Some("pcm_s24le".into()), audio: true };
        // A ProRes source with only a sound change is encoded, not copied: MP4 can't carry ProRes.
        let h = arguments(Path::new("in.mov"), Path::new("o.mp4"), &Edits { gain_db: 2.0, ..Default::default() }, &prores, &[]).unwrap().join(" ");
        assert!(h.contains("-c:v libx264") && h.contains("-pix_fmt yuv422p10le") && h.contains("-c:a aac") && !h.contains("-c:v copy"), "{h}");
        // Saving as a master is a change of its own, and each master is its own codec, depth and chroma,
        // with uncompressed 24-bit sound in a MOV.
        for (f, codec, pix) in [
            (Format::ProresHq, "-c:v prores_ks -profile:v 3", "yuv422p10le"),
            (Format::Prores4444, "-c:v prores_ks -profile:v 4", "yuv444p10le"),
            (Format::DnxhrHqx, "-c:v dnxhd -profile:v dnxhr_hqx", "yuv422p10le"),
            (Format::Hevc10, "-c:v libx265", "yuv422p10le"),
        ] {
            let a = arguments(Path::new("in.mov"), Path::new("o"), &Edits { format: f, ..Default::default() }, &prores, &[]).unwrap().join(" ");
            assert!(a.contains(codec) && a.contains(&format!("-pix_fmt {pix}")), "{f:?}: {a}");
            assert_eq!(a.contains("-c:a pcm_s24le -ar 48000"), f.extension() == "mov", "{f:?}: {a}");
        }
        // ProRes 4444 keeps an alpha channel; HEVC follows the source's chroma.
        let alpha = Probe { pix_fmt: Some("yuva444p10le".into()), ..Probe { seconds: 10.0, audio: false, ..Default::default() } };
        let a = arguments(Path::new("in.mov"), Path::new("o"), &Edits { format: Format::Prores4444, ..Default::default() }, &alpha, &[]).unwrap().join(" ");
        assert!(a.contains("-pix_fmt yuva444p10le"), "{a}");
        let h264 = Probe { seconds: 10.0, pix_fmt: Some("yuv420p".into()), vcodec: Some("h264".into()), acodec: Some("aac".into()), audio: true };
        let a = arguments(Path::new("in.mp4"), Path::new("o"), &Edits { format: Format::Hevc10, ..Default::default() }, &h264, &[]).unwrap().join(" ");
        assert!(a.contains("-pix_fmt yuv420p10le") && a.contains("-tag:v hvc1"), "{a}");
        // The same delivery format with nothing changed is still nothing to do.
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits::default(), &h264, &[]).is_err());
        assert_eq!(serde_json::from_str::<Format>("\"prores_hq\"").unwrap(), Format::ProresHq);
        // Log footage is converted to Rec.709 first, before the look, and that counts as a change.
        let slog = Edits { log: Some(crate::logfootage::Log::Slog3Cine), lut: Some(PathBuf::from("C:/t/x.cube")), exposure: 0.2, ..Default::default() };
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &slog, &h264, &[]).unwrap().join(" ");
        assert!(a.contains("-vf lut3d=file=C\\\\:/t/x.cube:interp=tetrahedral,colorchannelmixer"), "{a}");
        assert_eq!(serde_json::from_str::<Edits>(r#"{"log":"slog3_cine"}"#).unwrap().log, Some(crate::logfootage::Log::Slog3Cine));
        assert_eq!(serde_json::from_str::<Edits>("{}").unwrap().format, Format::H264);
    }

    #[test]
    fn pro_post_settings_join_the_look_the_sound_and_the_speed() {
        use crate::effects::{audio::Audio, color::Color, motion::{BlurBox, Motion}};
        let p = Probe { seconds: 59.55, pix_fmt: Some("yuv420p".into()), vcodec: Some("h264".into()), acodec: Some("aac".into()), audio: true };
        // An older save, without the 0.8.0 settings, still loads as it was.
        let old: Edits = serde_json::from_str(r#"{"exposure":0.2,"layers":[],"format":"h264"}"#).unwrap();
        assert!(!old.color.changed() && !old.audio.changed() && !old.motion.changed() && !old.gpu);
        // Color goes after the 0.5.3 look, then the blur box (timed from In), then stabilizing.
        let e = Edits {
            start: Some(2.0),
            warmth: 0.5,
            color: Color { shadows: 0.5, ..Default::default() },
            motion: Motion { stabilize: 0.5, blur: vec![BlurBox { start: 3.0, end: 4.0, ..Default::default() }], ..Default::default() },
            ..Default::default()
        };
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &e, &p, &[]).unwrap().join(" ");
        let at = |s: &str| a.find(s).unwrap_or_else(|| panic!("{s} missing: {a}"));
        assert!(at("colorchannelmixer=rr=1.0600") < at("curves=interp=pchip") && at("curves=") < at("split[rwblur") && at("split[rwblur") < at("deshake"), "{a}");
        // Its frames' times and rate unknown here: from two 24 fps frames before the box to 2 ms after it.
        assert!(a.contains("enable='between(t,0.9172,2.002)'"), "{a}");
        // The voice tools come before the level, the fades and the leveller.
        let v = Edits { gain_db: -2.0, loudness: Some(-16.0), audio: Audio::voice(), ..Default::default() };
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &v, &p, &[]).unwrap().join(" ");
        assert!(a.contains("-af highpass=f=80:p=2,afftdn") && a.contains("makeup=") && a.find("acompressor").unwrap() < a.find("volume=-2.00dB").unwrap() && a.contains("loudnorm=I=-16.0"), "{a}");
        assert!(a.contains("-c:v copy"), "sound only still copies the picture: {a}");
        // Twice the speed: half as long, the picture retimed to the clip's rate, the sound's pitch kept.
        let mut f = Edits { start: Some(2.0), end: Some(30.0), motion: Motion { speed: 2.0, ..Default::default() }, ..Default::default() };
        f.ready.fps = Some(30.0);
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &f, &p, &[]).unwrap().join(" ");
        assert!(a.contains("-t 14.000") && a.contains("-vf setpts=PTS/2+0.0083/TB,fps=30") && a.contains("-af atempo=2 -c:a aac"), "{a}");
        // A speed change alone is a change; at 1x nothing is.
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits { motion: Motion { speed: 0.5, ..Default::default() }, ..Default::default() }, &p, &[]).is_ok());
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits { motion: Motion { speed: 1.0, ..Default::default() }, ..Default::default() }, &p, &[]).is_err());
        // With layers, the speed change comes after them; the layers keep their clip times.
        let l = Edits { motion: Motion { speed: 2.0, ..Default::default() }, layers: vec![Layer { png: Some("x".into()), start: 1.0, end: 5.0, anim: "none".into(), ..Default::default() }], ..Default::default() };
        let g = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &l, &p, &[PathBuf::from("l0.png")]).unwrap().join(" ");
        assert!(g.contains("-t 29.775") && g.contains("enable='between(t,1.000,5.000)'") && g.contains("[v1]setpts=PTS/2[vout]"), "{g}");
        // On the graphics card when prepare found it works, and only for what it can keep.
        let mut c = Edits { exposure: 0.2, gpu: true, ..Default::default() };
        c.ready.nvenc = true;
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &c, &p, &[]).unwrap().join(" ");
        assert!(a.contains("-c:v h264_nvenc") && !a.contains("libx264"), "{a}");
        let p422 = Probe { pix_fmt: Some("yuv422p10le".into()), ..p };
        let a = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &c, &p422, &[]).unwrap().join(" ");
        assert!(a.contains("-c:v libx264") && a.contains("-pix_fmt yuv422p10le"), "{a}");
    }
}

#[cfg(test)]
mod real {
    /// RW_FFMPEG=<ffmpeg> RW_CLIP=<a video> cargo test -p rw-studio real_masters -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_masters() {
        use super::Format;
        let ff = std::path::PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip.mov");
        std::fs::copy(std::env::var("RW_CLIP").unwrap(), &src).unwrap();
        let source = super::probe(&ff, &src).unwrap();
        println!("source {:?} {:?} {:.2}s", source.vcodec, source.pix_fmt, source.seconds);
        for f in [Format::H264, Format::Hevc10, Format::ProresHq, Format::Prores4444, Format::DnxhrHqx] {
            let e = super::Edits { start: Some(0.5), end: Some(2.5), warmth: 0.3, format: f, ..Default::default() };
            let t = std::time::Instant::now();
            let out = super::render(&ff, dir.path(), &src, &e, |_| {}).unwrap();
            let p = super::probe(&ff, &out).unwrap();
            println!("{f:?}: {} {:?} {:?} {:.2}s audio {} in {:.1}s", out.file_name().unwrap().to_string_lossy(), p.vcodec, p.pix_fmt, p.seconds, p.audio, t.elapsed().as_secs_f64());
            assert!((p.seconds - 2.0).abs() < 0.2, "{f:?}");
            assert_eq!(out.extension().unwrap(), f.extension());
        }
    }
    /// RW_FFMPEG=<ffmpeg> RW_CLIP=<a video> cargo test -p rw-studio real_finish -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_finish() {
        let ff = std::path::PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip.mp4");
        std::fs::copy(std::env::var("RW_CLIP").unwrap(), &src).unwrap();
        let lv = super::levels(&ff, &src).unwrap();
        println!("levels: {} values, max {}", lv.len(), lv.iter().max().unwrap_or(&0));
        let e = super::Edits { start: Some(1.0), end: Some(4.0), exposure: 0.3, contrast: 0.2, saturation: 0.2, warmth: 0.6, gain_db: -2.0, fade_in: 0.5, loudness: Some(-14.0), ..Default::default() };
        let mut last = 0;
        let out = super::render(&ff, dir.path(), &src, &e, |p| last = p).unwrap();
        let p = super::probe(&ff, &out).unwrap();
        println!("out {:?} {:.2}s {:?} audio {} progress {last}", out.file_name().unwrap(), p.seconds, p.pix_fmt, p.audio);
        assert!((p.seconds - 3.0).abs() < 0.2);
        // A logo layer sliding in at 80%, over a trimmed clip.
        let logo = dir.path().join("logo.png");
        let ok = std::process::Command::new(&ff).args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0x2b8bff:s=200x80", "-frames:v", "1"]).arg(&logo).status().unwrap();
        assert!(ok.success());
        let e = super::Edits { start: Some(1.0), end: Some(4.0), layers: vec![super::Layer { file: Some("logo.png".into()), x: 40.0, y: 40.0, w: 200.0, h: 80.0, start: 1.5, end: 3.5, anim: "slide".into(), opacity: 0.8, ..Default::default() }], ..Default::default() };
        let out = super::render(&ff, dir.path(), &src, &e, |_| {}).unwrap();
        let p = super::probe(&ff, &out).unwrap();
        println!("layer out {:?} {:.2}s", out.file_name().unwrap(), p.seconds);
        assert!((p.seconds - 3.0).abs() < 0.2);
    }
}
