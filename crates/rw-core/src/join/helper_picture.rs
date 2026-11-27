use super::{Atom, bytes, children, media_time, one, track_duration};
use anyhow::{Result, ensure};
use std::{fs::File, path::Path};

fn contents(file: &mut File, parent: Atom) -> Result<Vec<Atom>> {
    children(file, parent.data, parent.end)
}

fn u32_at(file: &mut File, atom: Atom, offset: u64) -> Result<u32> {
    Ok(u32::from_be_bytes(bytes(
        file,
        atom.data + offset,
        atom.end,
    )?))
}

fn self_contained_data(file: &mut File, info: &[Atom]) -> Result<()> {
    let data = contents(file, one(info, b"dinf")?)?;
    let refs = one(&data, b"dref")?;
    ensure!(
        u32_at(file, refs, 0)? == 0 && u32_at(file, refs, 4)? == 1,
        "Helper picture must have one local data reference."
    );
    let entries = children(file, refs.data + 8, refs.end)?;
    let entry = one(&entries, b"url ")?;
    ensure!(
        entries.len() == 1 && entry.end - entry.data == 4 && u32_at(file, entry, 0)? == 1,
        "Helper picture references external data."
    );
    Ok(())
}

fn picture_size(file: &mut File, table: &[Atom], width: u32, height: u32) -> Result<()> {
    let description = one(table, b"stsd")?;
    ensure!(
        u32_at(file, description, 0)? == 0 && u32_at(file, description, 4)? == 1,
        "Helper picture needs a single H.264 sample description."
    );
    let entries = children(file, description.data + 8, description.end)?;
    let avc = one(&entries, b"avc1")?;
    ensure!(
        entries.len() == 1 && u16::from_be_bytes(bytes(file, avc.data + 6, avc.end)?) == 1,
        "Helper picture needs a local H.264 sample entry."
    );
    let coded_width = u16::from_be_bytes(bytes(file, avc.data + 24, avc.end)?);
    let coded_height = u16::from_be_bytes(bytes(file, avc.data + 26, avc.end)?);
    ensure!(
        (u32::from(coded_width), u32::from(coded_height)) == (width, height),
        "Helper H.264 sample dimensions differ from the planned canvas."
    );
    let extensions = children(file, avc.data + 78, avc.end)?;
    let config = one(&extensions, b"avcC")?;
    ensure!(
        bytes::<1>(file, config.data, config.end)? == [1]
            && bytes::<1>(file, config.data + 5, config.end)?[0] & 31 != 0,
        "Helper has no H.264 sequence configuration."
    );
    if extensions.iter().any(|e| &e.kind == b"pasp") {
        let aspect = one(&extensions, b"pasp")?;
        let spacing = u32_at(file, aspect, 0)?;
        ensure!(
            spacing != 0 && spacing == u32_at(file, aspect, 4)?,
            "Helper picture requires square pixels."
        );
    }
    ensure!(
        extensions.iter().all(|e| &e.kind != b"clap"),
        "Helper picture has an unexpected display crop."
    );
    Ok(())
}

fn sample_timing(file: &mut File, table: &[Atom], scale: u32, fps: u32, frames: u32) -> Result<()> {
    let sizes = one(table, b"stsz")?;
    let uniform_size = u32_at(file, sizes, 4)?;
    let table_bytes = if uniform_size == 0 {
        u64::from(frames) * 4
    } else {
        0
    };
    ensure!(
        u32_at(file, sizes, 0)? == 0
            && u32_at(file, sizes, 8)? == frames
            && sizes.end - sizes.data == 12 + table_bytes,
        "Helper picture sample count differs from the planned frame count."
    );
    let timing = one(table, b"stts")?;
    // The local rawvideo -> libx264 encoder emits one constant-duration run.
    ensure!(
        timing.end - timing.data == 16
            && u32_at(file, timing, 0)? == 0
            && u32_at(file, timing, 4)? == 1
            && u32_at(file, timing, 8)? == frames
            && u64::from(u32_at(file, timing, 12)?) * u64::from(fps) == u64::from(scale),
        "Helper picture sample timing differs from the planned frame rate."
    );
    Ok(())
}

/// Verify the non-fragmented scene container against the local render plan.
/// The caller also pins the bytes and fully decodes the stream before publication.
pub fn verify_helper_picture(
    path: &Path,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
) -> Result<()> {
    ensure!(
        width > 0
            && width <= u32::from(u16::MAX)
            && height > 0
            && height <= u32::from(u16::MAX)
            && fps > 0
            && frames > 0,
        "Invalid planned helper picture dimensions or timing."
    );
    let frames = u32::try_from(frames)?;
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let top = children(&mut file, 0, len)?;
    let data = one(&top, b"mdat")?;
    ensure!(
        data.end > data.data && top.iter().all(|a| &a.kind != b"moof"),
        "Expected one complete helper scene."
    );
    let movie = contents(&mut file, one(&top, b"moov")?)?;
    ensure!(
        movie.iter().all(|a| &a.kind != b"mvex"),
        "Fragmented helper pictures cannot be joined."
    );
    let (movie_scale, movie_ticks) = media_time(&mut file, one(&movie, b"mvhd")?)?;
    let track = contents(&mut file, one(&movie, b"trak")?)?;
    let header = one(&track, b"tkhd")?;
    let ticks = track_duration(&mut file, header)?;
    // ffmpeg rounds the presentation duration to a whole movie tick.
    let target = u128::from(frames) * u128::from(movie_scale);
    ensure!(
        movie_ticks == ticks
            && ticks > 0
            && (u128::from(ticks) * u128::from(fps)).abs_diff(target) < u128::from(fps),
        "Helper presentation duration differs from the planned scene."
    );
    let matrix_at = if bytes::<1>(&mut file, header.data, header.end)? == [0] {
        40
    } else {
        52
    };
    let matrix = bytes::<36>(&mut file, header.data + matrix_at, header.end)?;
    let identity = [65536_u32, 0, 0, 0, 65536, 0, 0, 0, 1 << 30].map(u32::to_be_bytes);
    ensure!(
        matrix
            .chunks_exact(4)
            .eq(identity.iter().map(|v| v.as_slice()))
            && u32_at(&mut file, header, matrix_at + 36)? == width << 16
            && u32_at(&mut file, header, matrix_at + 40)? == height << 16,
        "Helper display dimensions or orientation differ from the planned canvas."
    );
    let media = contents(&mut file, one(&track, b"mdia")?)?;
    let handler = one(&media, b"hdlr")?;
    ensure!(
        bytes::<4>(&mut file, handler.data + 8, handler.end)? == *b"vide",
        "Helper scene requires a video track."
    );
    let (scale, duration) = media_time(&mut file, one(&media, b"mdhd")?)?;
    ensure!(
        u128::from(duration) * u128::from(fps) == u128::from(frames) * u128::from(scale),
        "Helper media duration differs from its frame count."
    );
    let info = contents(&mut file, one(&media, b"minf")?)?;
    self_contained_data(&mut file, &info)?;
    let samples = contents(&mut file, one(&info, b"stbl")?)?;
    picture_size(&mut file, &samples, width, height)?;
    sample_timing(&mut file, &samples, scale, fps, frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn generated_scene_matches_only_the_planned_picture() -> Result<()> {
        let ffmpeg = std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("scene.mp4");
        let status = crate::child::hidden(Path::new(&ffmpeg))
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x32:rate=60",
                "-frames:v",
                "7",
                "-an",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-bf",
                "2",
                "-movflags",
                "+faststart",
            ])
            .arg(&path)
            .status()?;
        ensure!(
            status.success(),
            "Could not generate helper picture fixture."
        );
        verify_helper_picture(&path, 64, 32, 60, 7)?;
        assert!(verify_helper_picture(&path, 32, 64, 60, 7).is_err());
        assert!(verify_helper_picture(&path, 64, 32, 30, 7).is_err());
        assert!(verify_helper_picture(&path, 64, 32, 60, 8).is_err());
        let with_audio = dir.path().join("audio.mp4");
        let status = crate::child::hidden(Path::new(&ffmpeg))
            .arg("-i")
            .arg(&path)
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-shortest",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
            ])
            .arg(&with_audio)
            .status()?;
        ensure!(status.success(), "Could not generate extra-track fixture.");
        assert!(verify_helper_picture(&with_audio, 64, 32, 60, 7).is_err());
        Ok(())
    }
}
