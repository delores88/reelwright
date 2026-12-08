//! Manual finishing of what a film's chat made (0.5.3): trim it, set its look and its sound, and
//! save the result as a new version next to the original (never over it). The Studio previews the
//! same settings live: exposure is a brightness multiplier of 2^x (one stop each way), contrast and
//! saturation are 1 + x (contrast at half strength), warmth scales red up and blue down by 12% at
//! full, the same as the player's CSS filter and its warmth matrix.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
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
    g.push_str(&format!(";[v{}]null[vout]", e.layers.len()));
    g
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
    let samples: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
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
    (!f.is_empty()).then(|| f.join(","))
}

pub(crate) fn audio_filter(e: &Edits, seconds: f64) -> Option<String> {
    let mut f = Vec::new();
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

/// The ffmpeg arguments for a new version (separate so they can be checked without ffmpeg).
pub fn arguments(input: &Path, output: &Path, e: &Edits, p: &Probe, layers: &[PathBuf]) -> Result<Vec<String>> {
    let start = e.start.unwrap_or(0.0).clamp(0.0, p.seconds);
    let end = e.end.unwrap_or(p.seconds).clamp(0.0, p.seconds);
    ensure!(end - start >= 0.1, "The part to keep is too short: set Out after In.");
    let trimmed = start > 0.0 || end < p.seconds - 0.01;
    let seconds = end - start;
    let vf = video_filter(e);
    let af = if e.mute { None } else { audio_filter(e, seconds) };
    // Saving in another format is a change of its own (a ProRes master of an H.264 clip, say).
    let converting = !e.format.can_copy(p.vcodec.as_deref());
    ensure!(
        trimmed || vf.is_some() || af.is_some() || (e.mute && p.audio) || !e.layers.is_empty() || converting,
        "Nothing has changed yet: trim it, add a layer, change its look or sound, or pick another format."
    );
    ensure!(layers.len() == e.layers.len(), "A layer's picture is missing.");
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-nostats".into(), "-progress".into(), "pipe:1".into()];
    if start > 0.0 {
        a.extend(["-ss".into(), format!("{start:.3}")]);
    }
    a.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    for l in layers {
        a.extend(["-loop".into(), "1".into(), "-i".into(), l.to_string_lossy().into_owned()]);
    }
    if trimmed || !layers.is_empty() {
        a.extend(["-t".into(), format!("{seconds:.3}")]);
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
        a.extend(e.format.video_args(p.pix_fmt.as_deref()));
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
    let e = &e;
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
    let args = arguments(input, &output, e, &p, &layers)?;
    let seconds = (e.end.unwrap_or(p.seconds) - e.start.unwrap_or(0.0)).max(0.1);
    let mut child = command(ffmpeg).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("ffmpeg could not be started")?;
    let mut err = child.stderr.take().context("no ffmpeg diagnostics")?;
    let tail = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    for line in BufReader::new(child.stdout.take().context("no ffmpeg progress")?).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")).and_then(|v| v.trim().parse::<f64>().ok()) {
            progress(((us / 1e6 / seconds) * 100.0).clamp(0.0, 99.0) as u8);
        }
    }
    let status = child.wait()?;
    let said = tail.join().unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(&output);
        bail!("ffmpeg stopped: {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail"));
    }
    progress(100);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(a.contains("colorchannelmixer=rr=1.4142:gg=1.4142:bb=1.4142,colorchannelmixer=rr=1.1200:bb=0.8800"), "{a}");
        assert!(a.contains("-pix_fmt yuv422p10le"), "{a}");
        assert!(a.contains("volume=-3.00dB,afade=t=out:st=27.000:d=1.000,loudnorm=I=-14.0"), "{a}");
        // Sound only: the picture is copied, untouched.
        let s = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits { gain_db: 2.0, ..Default::default() }, &p, &[]).unwrap().join(" ");
        assert!(s.contains("-c:v copy") && s.contains("volume=2.00dB"), "{s}");
        // Nothing changed: refused.
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits::default(), &p, &[]).is_err());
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
