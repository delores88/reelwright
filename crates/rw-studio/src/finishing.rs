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

/// FFmpeg receives a private copy of the selected open file, including for MP4s
/// with their index at the end. It cannot reopen a renamed or replaced project file.
fn render(
    input: &mut File,
    ext: &str,
    target: &NamedTempFile,
    as_png: bool,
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
    .arg(staged.path())
    .args(["-map", "0:v:0"]);
    let mut filters = Vec::new();
    if still(ext) && !as_png {
        filters.push("fps=30,tpad=stop_mode=clone:stop_duration=3".to_owned());
        cmd.args(["-t", "3"]);
    }
    if let Some(f) = shape {
        filters.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2:reset_sar=1,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1", w=f.width,h=f.height));
    } else if !as_png {
        filters.push("pad=ceil(iw/2)*2:ceil(ih/2)*2".to_owned());
    }
    if !filters.is_empty() {
        cmd.args(["-vf", &filters.join(",")]);
    }
    if as_png {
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
        cmd.args([
            "-map",
            "0:a:0?",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-crf",
            "18",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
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
    let unchanged = shape.is_none() && target_ext == src_ext;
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
        render(&mut input, &src_ext, &prepared, png, shape, ffmpeg)?;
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
        let target = out_dir.path().join(format!("publish-{sha256}.mp4"));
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
    finish(film, relative, Some(target), shape, ffmpeg).map_err(failed)
}

pub fn prepare_publish(
    film: &Path,
    relative: &str,
    shape: Option<&str>,
    ffmpeg: Option<&Path>,
) -> Result<Finished> {
    finish(film, relative, None, shape, ffmpeg).map_err(failed)
}

#[cfg(test)]
mod tests;
