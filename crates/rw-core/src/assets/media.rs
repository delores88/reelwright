//! Extract derivatives from a seekable, inherited input handle. Only the fd
//! protocol is enabled on inputs, so demuxers cannot open other project files
//! or network resources. The caller pins the source and the output directory.
use crate::child;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

/// How long each step of reading one media file may run before it's stopped (0.8.1). The asset bin's
/// calls on a film take turns, so a step that never ends (FFmpeg on a damaged file, a speech host that
/// stalls) would hold every later drop, Add and Remove on that film. A stopped step becomes a warning
/// on that file, as a failed step does, and the read goes on. The limits grow with the file's length,
/// so a long clip read at a normal pace is never cut off: Windows speech recognized 95.6 s of speech in
/// 10.5 s on a laptop, host start included, against a limit of 2 min 23 s for that clip.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// Reading the file's streams and making its preview picture.
    pub step: Duration,
    /// The least time decoding the sound and recognizing its speech each get.
    pub floor: Duration,
    /// Speech recognition may take this share of the clip's length, in percent.
    pub speech_percent: u32,
    /// Decoding the sound and recognizing speech in a file whose length FFmpeg didn't give.
    pub unknown_length: Duration,
}

impl Limits {
    pub const NORMAL: Limits = Limits {
        step: Duration::from_secs(120),
        floor: Duration::from_secs(120),
        speech_percent: 150,
        unknown_length: Duration::from_secs(30 * 60),
    };
    fn audio(&self, duration_ms: Option<u64>) -> Duration {
        duration_ms.map_or(self.unknown_length, |ms| self.floor.max(Duration::from_millis(ms)))
    }
    fn speech(&self, duration_ms: Option<u64>) -> Duration {
        duration_ms.map_or(self.unknown_length, |ms| {
            let share = ms.saturating_mul(u64::from(self.speech_percent)) / 100;
            self.floor.max(Duration::from_millis(share))
        })
    }
}

/// The words a stopped step's warning holds (see `run_within`), so a stopped result can be told from a failed one.
const STOPPED: &str = " was stopped after ";

pub(super) fn was_stopped(warning: &str) -> bool {
    warning.contains(STOPPED)
}

/// A limit in words: "45 s", "3 min", "3 min 20 s".
fn spoken(limit: Duration) -> String {
    let s = limit.as_secs().max(1);
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// Read a step's output pipe as it runs, keeping at most `keep` bytes. Metadata is user data: a file
/// with a long comment can't wedge the step on a full pipe, nor grow the reply without bound.
fn drain<R: Read + Send + 'static>(pipe: Option<R>, keep: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.by_ref().take(keep).read_to_end(&mut kept);
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        kept
    })
}

/// Run one step (`who` doing `what`), waiting for it at most `limit`. Past that it's stopped and
/// fails in plain words. The caller sets its pipes; the piped ones come back in the output. `step`
/// names it in the step report (`super::step`), with its limit.
fn run_within(command: &mut Command, limit: Duration, step: &str, who: &str, what: &str) -> Result<Output> {
    super::step(json!({"step": step, "limit_ms": u64::try_from(limit.as_millis()).unwrap_or(u64::MAX)}));
    let mut process = command
        .spawn()
        .with_context(|| format!("{who} could not start {what}."))?;
    let stdout = drain(process.stdout.take(), 64 << 20);
    let stderr = drain(process.stderr.take(), 1 << 20);
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = process.try_wait()? {
            let stdout = stdout.join().unwrap_or_default();
            let stderr = stderr.join().unwrap_or_default();
            return Ok(Output { status, stdout, stderr });
        }
        let now = Instant::now();
        if now >= end {
            let _ = process.kill();
            let _ = process.wait();
            // The drains end with the pipes. They aren't waited for, in case something the step
            // started still holds one; rw's job ends them all when rw exits.
            bail!(
                "{who}{STOPPED}{} {what}, far longer than this file should take. It's read again in an hour, or as soon as the file changes.",
                spoken(limit)
            );
        }
        std::thread::sleep((end - now).min(Duration::from_millis(20)));
    }
}

const FORMATS: &str = concat!(
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,asf,flv,mxf,",
    "wav,aiff,mp3,flac,ogg,opus,aac,ac3,eac3,amr,caf,wv,ape,",
    "png_pipe,jpeg_pipe,mjpeg,bmp_pipe,webp_pipe,tiff_pipe,gif,apng,",
    "avif,heif,jpegxl_pipe,j2k_pipe,targa_pipe"
);

fn decoder_options(ffmpeg: &Path, input: &Path, level: &str, options: &[&str]) -> Result<Command> {
    let mut command = child::hidden(ffmpeg);
    command
        .args([
            "-hide_banner",
            "-nostdin",
            "-nostats",
            "-loglevel",
            level,
            "-xerror",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            FORMATS,
        ])
        .args(options)
        .args(["-i", "fd:"])
        .stdin(Stdio::from(File::open(input)?));
    Ok(command)
}

fn decoder(ffmpeg: &Path, input: &Path, level: &str) -> Result<Command> {
    decoder_options(ffmpeg, input, level, &[])
}

/// Render from a seekable inherited input handle. The caller holds the admitted
/// asset path and executable pinned through the lifetime of the child.
pub fn picture_decoder(ffmpeg: &Path, input: &Path, seek_ms: f64) -> Result<Command> {
    ensure!(
        seek_ms.is_finite() && seek_ms >= 0.,
        "Invalid picture seek time."
    );
    let mut args = vec![
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-max_pixels",
        "67108864",
        "-copyts",
        "-start_at_zero",
    ];
    let seconds;
    if seek_ms > 0. {
        seconds = format!("{:.6}", seek_ms / 1000.);
        // Include the keyframe preceding the target (it can be a held VFR frame),
        // while preserving timestamps relative to the original container's start.
        args.extend(["-noaccurate_seek", "-ss", &seconds]);
    }
    decoder_options(ffmpeg, input, "error", &args)
}

#[derive(Default, Debug)]
struct Probe {
    duration_ms: Option<u64>,
    has_audio: bool,
    has_video: bool,
    still: bool,
    width: Option<u32>,
    height: Option<u32>,
    rotation: Option<f64>,
    fps: Option<f64>,
}

fn timestamp_ms(value: &str) -> Option<u64> {
    let mut parts = value.split(':');
    let hours: u32 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || minutes >= 60 || !(0.0..60.0).contains(&seconds) {
        return None;
    }
    Some((u64::from(hours) * 60 + u64::from(minutes)) * 60_000 + (seconds * 1000.0).round() as u64)
}

fn dimensions(field: &str) -> Option<(u32, u32)> {
    let (width, height) = field.split_whitespace().next()?.split_once('x')?;
    let size = (width.parse().ok()?, height.parse().ok()?);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

// FFmpeg prints input details in its banner even for stream copy. Restrict
// parsing to the input section and the first non-cover video stream.
fn parse_probe(log: &str) -> Result<Probe> {
    let mut result = Probe::default();
    let mut in_input = false;
    let mut selected_video = false;
    for line in log.lines() {
        if let Some(header) = line.strip_prefix("Input #0, ") {
            in_input = true;
            let format = header.split(", from ").next().unwrap_or("");
            result.still = format.ends_with("_pipe") || format == "mjpeg";
            continue;
        }
        if line.starts_with("Stream mapping:") || line.starts_with("Output #") {
            break;
        }
        if !in_input {
            continue;
        }
        if let Some(duration) = line.strip_prefix("  Duration: ") {
            result.duration_ms = duration.split(',').next().and_then(timestamp_ms);
        } else if let Some(stream) = line.trim_start().strip_prefix("Stream #0:") {
            selected_video = false;
            if stream.contains(": Audio: ") {
                result.has_audio = true;
            }
            if !result.has_video && !stream.contains("(attached pic)") {
                if let Some((_, video)) = stream.split_once(": Video: ") {
                    result.has_video = true;
                    selected_video = true;
                    for part in video.split(',').map(str::trim) {
                        if let Some((width, height)) = dimensions(part) {
                            result.width = Some(width);
                            result.height = Some(height);
                        }
                        if let Some(rate) = part.strip_suffix(" fps") {
                            result.fps = rate
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite() && *n > 0.0);
                        }
                    }
                    result.rotation = Some(0.0);
                }
            }
        } else if selected_video {
            let line = line.trim();
            let matrix = line
                .strip_prefix("Display Matrix: rotation of ")
                .or_else(|| line.strip_prefix("displaymatrix: rotation of "));
            if let Some(angle) = matrix
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
            {
                // libavutil reports counterclockwise display-matrix angles.
                result.rotation = Some((-angle).rem_euclid(360.0));
            }
        }
    }
    ensure!(
        result.has_video || result.has_audio,
        "No readable picture or audio stream was found."
    );
    Ok(result)
}

fn probe(ffmpeg: &Path, input: &Path, limit: Duration) -> Result<Probe> {
    // The diagnostics (at most 1 MiB kept, the rest drained: see `drain`) are the probe.
    let out = run_within(
        decoder(ffmpeg, input, "info")?
            .args([
                "-map", "0:V:0?", "-map", "0:a:0?", "-t", "0", "-c", "copy", "-f", "null", "-",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped()),
        limit,
        "probe",
        "FFmpeg",
        "reading this file",
    )?;
    ensure!(
        out.status.success(),
        "FFmpeg could not read a supported local media stream from this file."
    );
    parse_probe(&String::from_utf8_lossy(&out.stderr))
}

/// Shared square-pixel conversion for the writer's poster and final picture.
/// The scale expressions also work on FFmpeg builds without scale.reset_sar.
pub fn picture_scale(edge: u32) -> String {
    format!(
        "scale=w='max(1,round(min({edge},min(iw*sar,{edge}*dar))))':h='max(1,round(min({edge},min(ih,{edge}/dar))))',setsar=1"
    )
}

fn poster(ffmpeg: &Path, input: &Path, output: &Path, limit: Duration) -> Result<()> {
    let file = File::create_new(output)?;
    let status = run_within(
        decoder(ffmpeg, input, "error")?
            .args([
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
                "-vf",
                &picture_scale(640),
                "-c:v",
                "mjpeg",
                "-q:v",
                "3",
                "-f",
                "image2pipe",
                "pipe:1",
            ])
            .stdout(Stdio::from(file))
            .stderr(Stdio::null()),
        limit,
        "poster",
        "FFmpeg",
        "making its preview picture",
    )?
    .status;
    ensure!(
        status.success() && fs::metadata(output)?.len() > 0,
        "FFmpeg could not decode a poster frame."
    );
    Ok(())
}

fn speech_host() -> Result<Command> {
    let mut system = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    ensure!(
        len > 0 && len < system.len(),
        "Could not locate the Windows speech host."
    );
    let path = PathBuf::from(OsString::from_wide(&system[..len]))
        .join("WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = child::hidden(&path);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        include_str!("transcribe.ps1"),
    ]);
    Ok(cmd)
}

pub(super) fn recognizer_identity() -> Option<String> {
    let output = run_within(
        speech_host()
            .ok()?
            .env("RW_ASSET_SPEECH_MODE", "identity")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        Duration::from_secs(60),
        "speech_setup",
        "Windows speech",
        "naming its recognizer",
    )
    .ok()?;
    let model: Value = serde_json::from_slice(&output.stdout).ok()?;
    (output.status.success() && model["id"].is_string()).then(|| model.to_string())
}

#[derive(Deserialize)]
struct Words {
    words: Vec<Word>,
}

#[derive(Deserialize, serde::Serialize)]
struct Word {
    text: String,
    start_ms: u64,
    end_ms: u64,
}

fn transcribe(
    ffmpeg: &Path,
    input: &Path,
    dir: &Path,
    duration: Option<u64>,
    limits: &Limits,
) -> Result<Value> {
    let audio = tempfile::Builder::new()
        .suffix(".wav")
        .tempfile_in(dir)?
        .into_temp_path();
    // A regular output file lets the WAV muxer finish its length fields.
    // Preserve any initial video-only interval and discontinuities as silence.
    let status = run_within(
        decoder(ffmpeg, input, "error")?
            .args([
                "-map",
                "0:a:0",
                "-af",
                "aresample=16000:async=1:first_pts=0",
                "-ac",
                "1",
                "-ar",
                "16000",
                "-c:a",
                "pcm_s16le",
                "-f",
                "wav",
                "-y",
            ])
            .arg(&audio as &Path)
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        limits.audio(duration),
        "sound",
        "FFmpeg",
        "decoding its sound for speech recognition",
    )?
    .status;
    ensure!(
        status.success(),
        "FFmpeg could not decode the source audio for speech recognition."
    );
    let recognized = run_within(
        speech_host()?
            .env("RW_ASSET_SPEECH_MODE", "transcribe")
            .env("RW_ASSET_WAV", &audio as &Path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        limits.speech(duration),
        "speech",
        "Windows speech recognition",
        "listening for speech",
    )?;
    ensure!(
        recognized.status.success(),
        "Windows speech recognition failed: {}",
        String::from_utf8_lossy(&recognized.stderr).trim()
    );
    let result: Words = serde_json::from_slice(&recognized.stdout)
        .context("Windows speech returned unreadable word timings.")?;
    let mut previous = 0;
    for word in &result.words {
        ensure!(
            !word.text.trim().is_empty()
                && previous <= word.start_ms
                && word.start_ms < word.end_ms
                && duration.is_none_or(|end| word.end_ms <= end),
            "Windows speech returned word timings outside the source audio."
        );
        previous = word.end_ms;
    }
    let status = if result.words.is_empty() {
        "no_speech"
    } else {
        "ready"
    };
    Ok(json!({"status":status, "language":"en-US", "words":result.words}))
}

pub(super) fn extract(
    path: &Path,
    kind: &str,
    ffmpeg: Option<&Path>,
    cache_dir: &Path,
) -> Result<Value> {
    extract_within(path, kind, ffmpeg, cache_dir, &Limits::NORMAL)
}

/// [`extract`] with each step held to `limits`.
fn extract_within(
    path: &Path,
    kind: &str,
    ffmpeg: Option<&Path>,
    cache_dir: &Path,
    limits: &Limits,
) -> Result<Value> {
    let mut fields = json!({"kind":kind, "duration_ms":null, "width":null, "height":null,
        "fps":null, "has_audio":null, "rotation":null, "poster":null,
        "transcript":{"status":"not_applicable","language":null,"words":[]}, "warnings":[]});
    if !matches!(kind, "video" | "photo" | "audio" | "music" | "logo") {
        return Ok(fields);
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        match super::svg::preview(path, cache_dir) {
            Ok((width, height)) => {
                fields["width"] = json!(width);
                fields["height"] = json!(height);
                fields["has_audio"] = json!(false);
                fields["rotation"] = json!(0);
                fields["poster"] = json!("poster.jpg");
            }
            Err(err) => fields["warnings"] = json!([format!("Could not preview this SVG: {err}")]),
        }
        return Ok(fields);
    }

    let probed = ffmpeg
        .context("Install the FFmpeg component to inspect this media file.")
        .and_then(|exe| probe(exe, path, limits.step).map(|p| (exe, p)));
    let (ffmpeg, probe) = match probed {
        Ok(value) => value,
        Err(err) => {
            fields["warnings"] = json!([err.to_string()]);
            if matches!(kind, "video" | "audio" | "music") {
                fields["transcript"] =
                    json!({"status":"unavailable","language":"en-US","words":[]});
            }
            return Ok(fields);
        }
    };
    let still = probe.has_video
        && !probe.has_audio
        && (probe.still || (matches!(kind, "photo" | "logo") && probe.duration_ms.is_none()));
    fields["kind"] = json!(if still {
        if kind == "logo" { "logo" } else { "photo" }
    } else if probe.has_video {
        "video"
    } else if kind == "music" {
        "music"
    } else {
        "audio"
    });
    fields["has_audio"] = json!(probe.has_audio);
    fields["width"] = json!(probe.width);
    fields["height"] = json!(probe.height);
    fields["rotation"] = match probe.rotation {
        Some(angle) if angle.fract() == 0.0 => json!(angle as u32),
        angle => json!(angle),
    };
    if !still {
        fields["duration_ms"] = json!(probe.duration_ms);
        fields["fps"] = json!(probe.fps);
    }
    let mut warnings = Vec::new();
    if probe.has_video {
        match poster(ffmpeg, path, &cache_dir.join("poster.jpg"), limits.step) {
            Ok(()) => fields["poster"] = json!("poster.jpg"),
            Err(err) => warnings.push(err.to_string()),
        }
    }
    if probe.has_audio {
        fields["transcript"] = match transcribe(ffmpeg, path, cache_dir, probe.duration_ms, limits) {
            Ok(transcript) => transcript,
            Err(err) => {
                warnings.push(err.to_string());
                json!({"status":"unavailable","language":"en-US","words":[]})
            }
        };
    }
    fields["warnings"] = json!(warnings);
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ffmpeg 7.1's and 9.0.2's own words for the same files. 9.x indents metadata and side data
    /// one level less, spells the rotation "Display Matrix", and nests a MOV's streams under a
    /// stream group when it has a timecode track (camera files do).
    const ROTATED_71: &str = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'rot.mp4':
  Metadata:
    major_brand     : isom
    minor_version   : 512
    compatible_brands: isomiso2avc1mp41
    encoder         : Lavf63.1.102
  Duration: 00:00:02.00, start: 0.000000, bitrate: 126 kb/s
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 96x64 [SAR 1:1 DAR 3:2], 45 kb/s, 12 fps, 12 tbr, 12288 tbn (default)
      Metadata:
        handler_name    : VideoHandler
        vendor_id       : [0][0][0][0]
        encoder         : Lavc63.1.102 libx264
      Side data:
        displaymatrix: rotation of 90.00 degrees
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, mono, fltp, 70 kb/s (default)
      Metadata:
        handler_name    : SoundHandler
        vendor_id       : [0][0][0][0]
Stream mapping:
"#;
    const ROTATED_902: &str = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'rot.mp4':
  Metadata:
    major_brand     : isom
    minor_version   : 512
    compatible_brands: isomiso2avc1mp41
    encoder         : Lavf63.1.102
  Duration: 00:00:02.00, start: 0.000000, bitrate: 126 kb/s
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 96x64 [SAR 1:1 DAR 3:2], 45 kb/s, 12 fps, 12 tbr, 12288 tbn (default)
    Metadata:
      handler_name    : VideoHandler
      encoder         : Lavc63.1.102 libx264
    Side data:
      Display Matrix: rotation of 90.00 degrees
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, mono, fltp, 70 kb/s (default)
    Metadata:
      handler_name    : SoundHandler
Stream mapping:
"#;
    const TIMECODE_TRACK_902: &str = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'tc.mov':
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

    #[test]
    fn reads_ffmpeg_7_and_9_descriptions() {
        for log in [ROTATED_71, ROTATED_902] {
            let p = parse_probe(log).unwrap();
            assert_eq!(
                (
                    p.duration_ms,
                    p.width,
                    p.height,
                    p.fps,
                    p.rotation,
                    p.has_video,
                    p.has_audio,
                    p.still
                ),
                (
                    Some(2000),
                    Some(96),
                    Some(64),
                    Some(12.0),
                    Some(270.0),
                    true,
                    true,
                    false
                )
            );
        }
        let p = parse_probe(TIMECODE_TRACK_902).unwrap();
        assert_eq!(
            (
                p.duration_ms,
                p.width,
                p.height,
                p.fps,
                p.rotation,
                p.has_video,
                p.has_audio
            ),
            (
                Some(1000),
                Some(96),
                Some(64),
                Some(29.97),
                Some(0.0),
                true,
                false
            )
        );
    }

    #[test]
    fn limits_grow_with_the_clip_and_never_drop_below_the_floor() {
        let l = Limits::NORMAL;
        assert_eq!(l.speech(Some(10_000)), Duration::from_secs(120));
        assert_eq!(l.speech(Some(95_600)), Duration::from_millis(143_400));
        assert_eq!(l.speech(Some(3_600_000)), Duration::from_secs(5_400));
        assert_eq!(l.audio(Some(10_000)), Duration::from_secs(120));
        assert_eq!(l.audio(Some(3_600_000)), Duration::from_secs(3_600));
        assert_eq!(l.speech(None), Duration::from_secs(1_800));
        assert_eq!(l.audio(None), Duration::from_secs(1_800));
        assert_eq!(spoken(Duration::from_millis(1)), "1 s");
        assert_eq!(spoken(Duration::from_secs(45)), "45 s");
        assert_eq!(spoken(Duration::from_secs(180)), "3 min");
        assert_eq!(spoken(Duration::from_secs(200)), "3 min 20 s");
    }

    fn powershell(script: &str) -> Command {
        let mut command = child::hidden(Path::new("powershell.exe"));
        command
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    #[test]
    fn a_step_within_its_limit_gives_its_output() -> Result<()> {
        let out = run_within(&mut powershell("'hello'"), Duration::from_secs(60), "hello", "PowerShell", "saying hello")?;
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
        Ok(())
    }

    #[test]
    fn a_step_past_its_limit_is_stopped_and_says_so() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("still-running.txt");
        // Writes the marker only if it is still running 4 s after it started.
        let script = format!(
            "Start-Sleep -Seconds 4; Set-Content -LiteralPath '{}' -Value x",
            marker.display()
        );
        let started = Instant::now();
        let err = run_within(&mut powershell(&script), Duration::from_secs(1), "wait", "PowerShell", "waiting")
            .expect_err("a step past its limit");
        let took = started.elapsed();
        assert_eq!(
            err.to_string(),
            "PowerShell was stopped after 1 s waiting, far longer than this file should take. It's read again in an hour, or as soon as the file changes."
        );
        assert!(was_stopped(&err.to_string()));
        assert!(took < Duration::from_secs(3), "stopping it took {took:?}");
        std::thread::sleep(Duration::from_secs(5));
        assert!(!marker.exists(), "the step went on running after it was stopped");
        Ok(())
    }

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn a_stopped_step_is_a_warning_on_the_file_and_the_rest_is_read() -> Result<()> {
        let ffmpeg =
            PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?);
        let dir = tempfile::tempdir()?;
        let clip = dir.path().join("tone.mp4");
        let made = child::hidden(&ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
                "testsrc2=size=320x240:rate=30:duration=3", "-f", "lavfi", "-i",
                "sine=frequency=440:duration=3", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a",
                "aac", "-shortest",
            ])
            .arg(&clip)
            .status()?;
        ensure!(made.success(), "FFmpeg could not make the test clip.");
        // Speech recognition gets no time at all: it's stopped, and the rest of the file is read.
        let none = Limits {
            step: Duration::from_secs(120),
            floor: Duration::from_millis(1),
            speech_percent: 0,
            unknown_length: Duration::from_millis(1),
        };
        let cache = tempfile::tempdir()?;
        let started = Instant::now();
        let fields = extract_within(&clip, "video", Some(&ffmpeg), cache.path(), &none)?;
        let warnings = fields["warnings"].to_string();
        assert!(
            warnings.contains("Windows speech recognition was stopped after 1 s listening for speech"),
            "{warnings}"
        );
        assert_eq!(fields["transcript"]["status"], "unavailable");
        assert_eq!(fields["poster"], "poster.jpg");
        assert_eq!(fields["kind"], "video");
        assert!(
            fields["duration_ms"].as_u64().is_some_and(|ms| (2900..=3100).contains(&ms)),
            "{fields}"
        );
        assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
        // The normal limits don't cut a normal read short.
        let cache = tempfile::tempdir()?;
        let fields = extract_within(&clip, "video", Some(&ffmpeg), cache.path(), &Limits::NORMAL)?;
        assert!(!fields["warnings"].to_string().contains("was stopped"), "{fields}");
        assert_ne!(fields["transcript"]["status"], "unavailable", "{fields}");
        Ok(())
    }
}
