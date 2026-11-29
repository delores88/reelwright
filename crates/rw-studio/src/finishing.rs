//! Finish a selected output from the active film. Export writes only the file chosen in
//! the native picker. Publishing prepares the MP4 used by the existing review and click.
mod toolkit;
pub use toolkit::{BLENDER_DOWNLOAD, Toolkit, toolkit};

use crate::{
    Result, StudioError,
    film02::{FORMATS, FilmFormat},
    library::display,
    make, pin,
};
use anyhow::{Context, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Seek},
    path::Path,
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

#[derive(Debug, Serialize)]
pub struct Finished {
    pub path: String,
    /// For publish_review and publish_export, this is the prepared basename under out/.
    pub video: String,
    pub bytes: u64,
    pub sha256: String,
}

fn failed(e: anyhow::Error) -> StudioError {
    StudioError::new(
        "export",
        "The selected output could not be finished",
        format!("{e:#}"),
        "Check the file and export destination, then try again.",
    )
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn format(shape: Option<&str>) -> anyhow::Result<Option<FilmFormat>> {
    match shape {
        None | Some("source") => Ok(None),
        Some(id) => Ok(Some(
            FORMATS
                .into_iter()
                .find(|f| f.aspect_ratio == id)
                .context("Choose source, 16:9, 9:16, 1:1 or 4:5.")?,
        )),
    }
}

fn still(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "bmp" | "webp" | "avif")
}

pub fn suggested_name(relative: &str, shape: Option<&str>) -> Result<String> {
    let file = Path::new(relative);
    let name = file
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| StudioError::refused("Choose a file in out/."))?;
    let Some(f) = format(shape).map_err(failed)? else {
        return Ok(name.to_string());
    };
    let suffix = if still(&extension(file)) {
        "png"
    } else {
        "mp4"
    };
    Ok(format!(
        "{}-{}.{}",
        file.file_stem().unwrap_or_default().to_string_lossy(),
        f.aspect_ratio.replace(':', "x"),
        suffix
    ))
}

fn temporary(dir: &Path, suffix: &str) -> anyhow::Result<NamedTempFile> {
    Ok(tempfile::Builder::new()
        .prefix(".rw-export-")
        .suffix(suffix)
        .tempfile_in(dir)?)
}

fn describe(file: &mut File) -> anyhow::Result<(u64, String)> {
    file.rewind()?;
    let mut hash = Sha256::new();
    let bytes = io::copy(file, &mut hash)?;
    Ok((bytes, format!("{:x}", hash.finalize())))
}

fn mp4_header(file: &mut File) -> anyhow::Result<()> {
    file.rewind()?;
    let mut header = [0; 12];
    file.read_exact(&mut header)
        .context("The video is incomplete.")?;
    ensure!(
        &header[4..8] == b"ftyp",
        "The selected file is not an MP4 container."
    );
    file.rewind()?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Mp4,
    Png,
    Linkedin,
    Instagram,
}

/// FFmpeg receives a private copy of the selected open file, including for MP4s
/// with their index at the end. It cannot reopen a renamed or replaced project file.
fn render(
    input: &mut File,
    ext: &str,
    target: &NamedTempFile,
    encoding: Encoding,
    shape: Option<FilmFormat>,
    ffmpeg: Option<&Path>,
) -> anyhow::Result<()> {
    let exe =
        ffmpeg.context("Install FFmpeg in Reelwright's engine setup to convert this output.")?;
    let demux = match ext {
        "mp4" | "m4v" | "mov" | "avif" => "mov",
        "webm" | "mkv" => "matroska",
        "ogv" | "ogg" => "ogg",
        "avi" => "avi",
        "ts" | "mts" | "m2ts" => "mpegts",
        "mpg" | "mpeg" => "mpeg",
        "gif" => "gif",
        "png" => "png_pipe",
        "jpg" | "jpeg" => "jpeg_pipe",
        "bmp" => "bmp_pipe",
        "webp" => "webp_pipe",
        _ => anyhow::bail!(
            "Choose a video or raster image to convert, or export this file in its original format."
        ),
    };
    let mut staged = temporary(
        target.path().parent().context("Missing export folder.")?,
        ".input",
    )?;
    io::copy(input, staged.as_file_mut())?;
    let mut cmd = Command::new(exe);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-xerror",
        "-y",
        "-protocol_whitelist",
        "file",
        "-f",
        demux,
        "-i",
    ])
    .arg(staged.path());
    let mut audio = "0:a:0?";
    let mut video = "0:v:0";
    if encoding == Encoding::Linkedin {
        video = "0:V:0"; // Exclude cover art from the upload.
        let probe = crate::finish::probe_publish_mp4(exe, staged.path())?;
        // A fragmented input may omit the movie duration. FFmpeg can still determine it.
        let seconds = rw_core::join::mp4_seconds(staged.as_file_mut())
            .ok()
            .filter(|s| *s > 0.0)
            .unwrap_or(probe.seconds);
        rw_publish::check_linkedin_duration(seconds)?;
        if !probe.audio {
            cmd.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-shortest"]);
            cmd.args(["-t", &seconds.to_string()]);
            audio = "1:a:0";
        }
        // Budget for AAC and the container. VBV filler keeps even still, silent cuts
        // above the desktop composer's minimum video bitrate.
        let target_kbps = ((480_000_000.0 * 8.0 / seconds / 1000.0 - 192.0) as u32).min(6_000);
        let rate = format!("{target_kbps}k");
        cmd.args(["-b:v", &rate, "-minrate:v", &rate, "-maxrate:v", &rate,
            "-bufsize:v", &format!("{}k", 2 * target_kbps), "-x264-params", "filler=1"]);
        cmd.args(["-ac", "2", "-ar", "48000", "-map_metadata", "-1", "-map_metadata:s", "-1", "-map_chapters", "-1"]);
    }
    if encoding == Encoding::Instagram {
        video = "0:V:0"; // Exclude cover art from the upload.
        let probe = crate::finish::probe_publish_mp4(exe, staged.path())?;
        let seconds = rw_core::join::mp4_seconds(staged.as_file_mut())
            .ok()
            .filter(|s| *s > 0.0)
            .unwrap_or(probe.seconds);
        rw_publish::check_instagram_duration(seconds)?;
        // Instagram's Reels limits: 300 MB, VBR at most 25 Mb/s, AAC at most 48 kHz.
        let target_kbps = ((280_000_000.0 * 8.0 / seconds / 1000.0 - 128.0) as u32).clamp(500, 8_000);
        cmd.args(["-b:v", &format!("{target_kbps}k"), "-maxrate:v", &format!("{}k", (2 * target_kbps).min(20_000)),
            "-bufsize:v", &format!("{}k", 2 * target_kbps)]);
        cmd.args(["-ac", "2", "-ar", "48000", "-map_metadata", "-1", "-map_metadata:s", "-1", "-map_chapters", "-1"]);
    }
    cmd.args(["-map", video]);
    let mut filters = Vec::new();
    if still(ext) && encoding != Encoding::Png {
        filters.push("fps=30,tpad=stop_mode=clone:stop_duration=3".to_owned());
        cmd.args(["-t", "3"]);
    }
    if encoding == Encoding::Linkedin {
        // Keep the film's shape. Letterbox wider-than-16:9 and taller-than-9:16 cuts.
        filters.push("fps=30,scale=w='if(gte(dar,1),1920,1080)':h='if(gte(dar,1),1080,1920)':force_original_aspect_ratio=decrease:force_divisible_by=2:reset_sar=1,pad=w='max(iw,1080)':h='max(ih,1080)':x=(ow-iw)/2:y=(oh-ih)/2,setsar=1".into());
    } else if encoding == Encoding::Instagram {
        // At most 1920 pixels wide; 9:16 at 1080x1920 is Instagram's recommended shape.
        filters.push("fps=30,scale=w='if(gte(dar,1),1920,1080)':h='if(gte(dar,1),1080,1920)':force_original_aspect_ratio=decrease:force_divisible_by=2:reset_sar=1,setsar=1".into());
    } else if let Some(f) = shape {
        filters.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2:reset_sar=1,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1", w=f.width,h=f.height));
    } else if encoding != Encoding::Png {
        filters.push("pad=ceil(iw/2)*2:ceil(ih/2)*2".to_owned());
    }
    if !filters.is_empty() {
        cmd.args(["-vf", &filters.join(",")]);
    }
    if encoding == Encoding::Png {
        cmd.args([
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2",
            "-update",
            "1",
        ]);
    } else {
        if !matches!(encoding, Encoding::Linkedin | Encoding::Instagram) {
            cmd.args(["-crf", "18"]);
        }
        let audio_rate = if encoding == Encoding::Instagram { "128k" } else { "192k" };
        cmd.args([
            "-map",
            audio,
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            audio_rate,
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ]);
    }
    cmd.arg(target.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    make::hide(&mut cmd);
    let result = cmd.output().context("Starting FFmpeg.")?;
    ensure!(
        result.status.success(),
        "FFmpeg could not convert this file: {}",
        String::from_utf8_lossy(&result.stderr)
            .trim()
            .chars()
            .take(1000)
            .collect::<String>()
    );
    ensure!(
        target.as_file().metadata()?.len() > 0,
        "FFmpeg returned an empty file."
    );
    Ok(())
}

fn finish(
    film: &Path,
    relative: &str,
    destination: Option<&Path>,
    shape: Option<&str>,
    ffmpeg: Option<&Path>,
    platform: Option<Encoding>,
) -> anyhow::Result<Finished> {
    let shape = format(shape)?;
    let mut input = rw_core::creative_files::open_output(film, relative)?;
    let film_dir = pin::plain_dir(film)?;
    let out_dir = pin::child_dir(&film_dir, OsStr::new("out"))?;
    let dir = match destination {
        Some(path) => {
            ensure!(
                path.is_absolute(),
                "Choose an absolute destination in the Save As window."
            );
            pin::plain_dir(path.parent().context("Choose a file to export to.")?)?
        }
        None => pin::plain_dir(film_dir.path())?,
    };
    let src_ext = extension(Path::new(relative));
    let target_ext = destination.map(extension).unwrap_or_else(|| "mp4".into());
    let unchanged = platform.is_none() && shape.is_none() && target_ext == src_ext;
    let mut prepared = temporary(dir.path(), ".part")?;
    if unchanged {
        if destination.is_none() {
            mp4_header(&mut input)?;
        }
        io::copy(&mut input, prepared.as_file_mut())?;
    } else {
        let png = target_ext == "png" && still(&src_ext);
        ensure!(
            target_ext == "mp4" || png,
            "Choose MP4 for a video, PNG for a still, or the original file extension."
        );
        let encoding = if let Some(platform) = platform {
            platform
        } else if png {
            Encoding::Png
        } else {
            Encoding::Mp4
        };
        render(&mut input, &src_ext, &prepared, encoding, shape, ffmpeg)?;
        if platform == Some(Encoding::Instagram) {
            let seconds = rw_core::join::mp4_seconds(prepared.as_file_mut())?;
            rw_publish::check_instagram_duration(seconds)?;
            rw_publish::check_instagram_size(prepared.as_file().metadata()?.len())?;
        }
        if platform == Some(Encoding::Linkedin) {
            // Check the complete encoded file, including its precise MP4 presentation duration.
            let seconds = rw_core::join::mp4_seconds(prepared.as_file_mut())?;
            let bytes = prepared.as_file().metadata()?.len();
            rw_publish::check_linkedin_duration(seconds)?;
            rw_publish::check_linkedin_size(bytes)?;
            let kbps = bytes as f64 * 8.0 / seconds / 1000.0;
            ensure!((192.0..=30_000.0).contains(&kbps),
                "LinkedIn desktop posts accept bitrates from 192 kb/s to 30 Mb/s. This export is {kbps:.1} kb/s.");
        }
    }
    prepared.as_file().sync_all()?;
    let (bytes, sha256) = describe(prepared.as_file_mut())?;
    let path = if let Some(destination) = destination {
        let target = dir.path().join(
            destination
                .file_name()
                .context("Choose a destination filename.")?,
        );
        // Preserve the source even if the user picks it in the native Save As dialog.
        if std::fs::canonicalize(&target).ok() == Some(pin::final_path(&input)?) {
            ensure!(
                unchanged,
                "Choose another filename to preserve the original output."
            );
        } else {
            prepared.persist(&target).context("Saving the export.")?;
        }
        target
    } else {
        let prefix = match platform {
            Some(Encoding::Linkedin) => "linkedin",
            Some(Encoding::Instagram) => "instagram",
            _ => "publish",
        };
        let target = out_dir.path().join(format!("{prefix}-{sha256}.mp4"));
        if let Err(e) = prepared.persist_noclobber(&target) {
            if e.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(e.error.into());
            }
            let (_, existing) = rw_core::project::pin_hashed(&target)?;
            ensure!(
                existing == sha256,
                "The prepared publishing file has changed. Rename it before preparing again."
            );
        }
        target
    };
    Ok(Finished {
        path: display(&path),
        video: path.file_name().unwrap().to_string_lossy().into_owned(),
        bytes,
        sha256,
    })
}

pub fn export(
    film: &Path,
    relative: &str,
    target: &Path,
    shape: Option<&str>,
    ffmpeg: Option<&Path>,
) -> Result<Finished> {
    finish(film, relative, Some(target), shape, ffmpeg, None).map_err(failed)
}

pub fn prepare_publish(
    film: &Path,
    relative: &str,
    shape: Option<&str>,
    ffmpeg: Option<&Path>,
) -> Result<Finished> {
    finish(film, relative, None, shape, ffmpeg, None).map_err(failed)
}

/// Prepare the selected master for either LinkedIn workflow, before the card or export.
pub fn prepare_linkedin(film: &Path, video: &str, ffmpeg: Option<&Path>) -> Result<Finished> {
    let path = Path::new(video);
    if path.file_name() != Some(OsStr::new(video)) || extension(path) != "mp4" {
        return Err(StudioError::refused("Choose an MP4 film in the out folder."));
    }
    finish(film, &format!("out/{video}"), None, None, ffmpeg, Some(Encoding::Linkedin)).map_err(failed)
}

/// Prepare the selected master as an Instagram Reel (MP4, H.264, AAC), before the card or export.
pub fn prepare_instagram(film: &Path, video: &str, ffmpeg: Option<&Path>) -> Result<Finished> {
    let path = Path::new(video);
    if path.file_name() != Some(OsStr::new(video)) || extension(path) != "mp4" {
        return Err(StudioError::refused("Choose an MP4 film in the out folder."));
    }
    finish(film, &format!("out/{video}"), None, None, ffmpeg, Some(Encoding::Instagram)).map_err(failed)
}

#[cfg(test)]
mod tests;
