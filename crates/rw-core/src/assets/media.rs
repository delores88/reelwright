//! Extract derivatives from a seekable, inherited input handle. Only the fd
//! protocol is enabled on inputs, so demuxers cannot open other project files
//! or network resources. The caller pins the source and the output directory.
use crate::child;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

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

fn probe(ffmpeg: &Path, input: &Path) -> Result<Probe> {
    let mut process = decoder(ffmpeg, input, "info")?
        .args([
            "-map", "0:V:0?", "-map", "0:a:0?", "-t", "0", "-c", "copy", "-f", "null", "-",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start the installed FFmpeg component.")?;
    let mut pipe = process
        .stderr
        .take()
        .context("Missing FFmpeg diagnostic stream.")?;
    let mut log = Vec::new();
    // Metadata is user data. Bound retained diagnostics, then drain the rest
    // so a file containing a long comment cannot wedge the child on a pipe.
    let read = (|| -> std::io::Result<()> {
        pipe.by_ref().take(1024 * 1024).read_to_end(&mut log)?;
        std::io::copy(&mut pipe, &mut std::io::sink())?;
        Ok(())
    })();
    if read.is_err() {
        let _ = process.kill();
    }
    let status = process.wait()?;
    read?;
    ensure!(
        status.success(),
        "FFmpeg could not read a supported local media stream from this file."
    );
    parse_probe(&String::from_utf8_lossy(&log))
}

/// Shared square-pixel conversion for the writer's poster and final picture.
/// The scale expressions also work on FFmpeg builds without scale.reset_sar.
pub fn picture_scale(edge: u32) -> String {
    format!(
        "scale=w='max(1,round(min({edge},min(iw*sar,{edge}*dar))))':h='max(1,round(min({edge},min(ih,{edge}/dar))))',setsar=1"
    )
}

fn poster(ffmpeg: &Path, input: &Path, output: &Path) -> Result<()> {
    let file = File::create_new(output)?;
    let status = decoder(ffmpeg, input, "error")?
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
        .stderr(Stdio::null())
        .status()?;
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
    let output = speech_host()
        .ok()?
        .env("RW_ASSET_SPEECH_MODE", "identity")
        .output()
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

fn transcribe(ffmpeg: &Path, input: &Path, dir: &Path, duration: Option<u64>) -> Result<Value> {
    let audio = tempfile::Builder::new()
        .suffix(".wav")
        .tempfile_in(dir)?
        .into_temp_path();
    // A regular output file lets the WAV muxer finish its length fields.
    // Preserve any initial video-only interval and discontinuities as silence.
    let status = decoder(ffmpeg, input, "error")?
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
        .stderr(Stdio::null())
        .status()?;
    ensure!(
        status.success(),
        "FFmpeg could not decode the source audio for speech recognition."
    );
    let recognized = speech_host()?
        .env("RW_ASSET_SPEECH_MODE", "transcribe")
        .env("RW_ASSET_WAV", &audio as &Path)
        .output()?;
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
        .and_then(|exe| probe(exe, path).map(|p| (exe, p)));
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
        match poster(ffmpeg, path, &cache_dir.join("poster.jpg")) {
            Ok(()) => fields["poster"] = json!("poster.jpg"),
            Err(err) => warnings.push(err.to_string()),
        }
    }
    if probe.has_audio {
        fields["transcript"] = match transcribe(ffmpeg, path, cache_dir, probe.duration_ms) {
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
}
