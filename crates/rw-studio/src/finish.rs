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
}

fn command(ffmpeg: &Path) -> Command {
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
            // "h264 (High 4:2:2) (avc1 / ...), yuv422p10le(tv, bt709, progressive), 3840x2160, ..."
            p.pix_fmt = after
                .split(", ")
                .map(|s| s.split('(').next().unwrap_or("").trim())
                .find(|s| s.starts_with("yuv") || s.starts_with("gbr") || s.starts_with("rgb") || s.starts_with("nv12"))
                .map(str::to_owned);
        }
        if l.starts_with("Stream #") && l.contains("Audio:") {
            p.audio = true;
        }
    }
    p
}

pub fn probe(ffmpeg: &Path, input: &Path) -> Result<Probe> {
    let out = command(ffmpeg).arg("-hide_banner").arg("-i").arg(input).stdin(Stdio::null()).output().context("ffmpeg could not be started")?;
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

fn video_filter(e: &Edits) -> Option<String> {
    let mut f = Vec::new();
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

fn audio_filter(e: &Edits, seconds: f64) -> Option<String> {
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

/// The next free name for a new version of `input` in its folder: <stem>-edit-N.mp4.
pub fn version_path(input: &Path) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new("."));
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    // Versions of a version count on from the original's name.
    let base = match stem.rsplit_once("-edit-") {
        Some((b, n)) if n.chars().all(|c| c.is_ascii_digit()) => b,
        _ => stem,
    };
    (1..).map(|n| dir.join(format!("{base}-edit-{n}.mp4"))).find(|p| !p.exists()).unwrap()
}

/// The ffmpeg arguments for a new version (separate so they can be checked without ffmpeg).
pub fn arguments(input: &Path, output: &Path, e: &Edits, p: &Probe) -> Result<Vec<String>> {
    let start = e.start.unwrap_or(0.0).clamp(0.0, p.seconds);
    let end = e.end.unwrap_or(p.seconds).clamp(0.0, p.seconds);
    ensure!(end - start >= 0.1, "The part to keep is too short: set Out after In.");
    let trimmed = start > 0.0 || end < p.seconds - 0.01;
    let seconds = end - start;
    let vf = video_filter(e);
    let af = if e.mute { None } else { audio_filter(e, seconds) };
    ensure!(trimmed || vf.is_some() || af.is_some() || (e.mute && p.audio), "Nothing has changed yet: trim it, or change its look or sound first.");
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-nostats".into(), "-progress".into(), "pipe:1".into()];
    if start > 0.0 {
        a.extend(["-ss".into(), format!("{start:.3}")]);
    }
    a.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    if trimmed {
        a.extend(["-t".into(), format!("{seconds:.3}")]);
    }
    a.extend(["-map".into(), "0:v:0".into()]);
    if p.audio && !e.mute {
        a.extend(["-map".into(), "0:a:0?".into()]);
    }
    if vf.is_none() && !trimmed {
        a.extend(["-c:v".into(), "copy".into()]);
    } else {
        if let Some(vf) = vf {
            a.extend(["-vf".into(), vf]);
        }
        let keep = ["yuv420p", "yuv422p", "yuv444p", "yuv420p10le", "yuv422p10le", "yuv444p10le"];
        let pix = p.pix_fmt.as_deref().filter(|f| keep.contains(f)).unwrap_or("yuv420p");
        a.extend(["-c:v", "libx264", "-preset", "medium", "-crf", "16", "-pix_fmt", pix].map(String::from));
    }
    if p.audio && !e.mute {
        match af {
            Some(af) => a.extend(["-af".into(), af, "-c:a".into(), "aac".into(), "-b:a".into(), "320k".into()]),
            None if trimmed => a.extend(["-c:a", "aac", "-b:a", "320k"].map(String::from)),
            None => a.extend(["-c:a".into(), "copy".into()]),
        }
    }
    a.extend(["-movflags".into(), "+faststart".into(), output.to_string_lossy().into_owned()]);
    Ok(a)
}

/// Render a new version of `input` with the user's edits. Calls `progress` with 0..=100.
/// Returns the new file's path.
pub fn render(ffmpeg: &Path, input: &Path, e: &Edits, mut progress: impl FnMut(u8)) -> Result<PathBuf> {
    let p = probe(ffmpeg, input)?;
    let output = version_path(input);
    let args = arguments(input, &output, e, &p)?;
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

    #[test]
    fn reads_ffmpeg_and_builds_a_version() {
        let text = "Input #0, mov,mp4\n  Duration: 00:00:59.55, start: 0.000000, bitrate: 46000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High 4:2:2) (avc1 / 0x31637661), yuv422p10le(tv, bt709, progressive), 3840x2160, 45000 kb/s, 60 fps\n  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 320 kb/s\n";
        let p = parse_probe(text);
        assert_eq!(p, Probe { seconds: 59.55, pix_fmt: Some("yuv422p10le".into()), audio: true });
        let e = Edits { start: Some(2.0), end: Some(30.0), exposure: 0.5, warmth: 1.0, gain_db: -3.0, fade_out: 1.0, loudness: Some(-14.0), ..Default::default() };
        let a = arguments(Path::new("in.mp4"), Path::new("out.mp4"), &e, &p).unwrap().join(" ");
        assert!(a.contains("-ss 2.000 -i in.mp4 -t 28.000"), "{a}");
        assert!(a.contains("colorchannelmixer=rr=1.4142:gg=1.4142:bb=1.4142,colorchannelmixer=rr=1.1200:bb=0.8800"), "{a}");
        assert!(a.contains("-pix_fmt yuv422p10le"), "{a}");
        assert!(a.contains("volume=-3.00dB,afade=t=out:st=27.000:d=1.000,loudnorm=I=-14.0"), "{a}");
        // Sound only: the picture is copied, untouched.
        let s = arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits { gain_db: 2.0, ..Default::default() }, &p).unwrap().join(" ");
        assert!(s.contains("-c:v copy") && s.contains("volume=2.00dB"), "{s}");
        // Nothing changed: refused.
        assert!(arguments(Path::new("in.mp4"), Path::new("o.mp4"), &Edits::default(), &p).is_err());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("ad-edit-1.mp4");
        std::fs::write(&src, b"x").unwrap();
        assert_eq!(version_path(&src).file_name().unwrap(), "ad-edit-2.mp4");
    }
}

#[cfg(test)]
mod real {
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
        let out = super::render(&ff, &src, &e, |p| last = p).unwrap();
        let p = super::probe(&ff, &out).unwrap();
        println!("out {:?} {:.2}s {:?} audio {} progress {last}", out.file_name().unwrap(), p.seconds, p.pix_fmt, p.audio);
        assert!((p.seconds - 3.0).abs() < 0.2);
    }
}
