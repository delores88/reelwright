//! Keep decoded native presentations across live decoder eviction. Scratch files are
//! anonymous and release on drop, including cancellation. The cache stores RGBA losslessly.
use super::{Frame, Video, rgba_image};
use anyhow::{Context, Result, ensure};
use skia_safe::{AlphaType, Image};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

pub(super) const MAX_BYTES: usize = 128 * 1024 * 1024;
const FRAMES: usize = 32;

pub(super) struct Window {
    pub layer: String,
    pub path: PathBuf,
    file: File,
    width: u32,
    height: u32,
    frame_bytes: usize,
    times: Vec<f64>,
    from_ms: f64,
    until_ms: f64,
}

impl Window {
    pub fn capture(mut video: Video) -> Result<Self> {
        let first = video
            .stream
            .current
            .take()
            .context("Missing active video frame.")?;
        let width = first.image.width() as u32;
        let height = first.image.height() as u32;
        let bytes = width as usize * height as usize * 4;
        let mut window = Self {
            layer: video.layer,
            path: video.path,
            file: tempfile::tempfile()?,
            width,
            height,
            frame_bytes: bytes,
            times: Vec::new(),
            from_ms: first.time_ms.min(video.time_ms),
            until_ms: f64::INFINITY,
        };
        let capacity = (MAX_BYTES / bytes).clamp(1, FRAMES);
        let mut frame = first;
        loop {
            window.push(&frame)?;
            drop(frame);
            let next = match video.stream.next.take() {
                Some(next) => Some(next),
                None => video.stream.packet()?,
            };
            let Some(next) = next else {
                break;
            };
            ensure!(
                next.time_ms >= *window.times.last().unwrap(),
                "Source frame timestamps went backwards."
            );
            if window.times.len() >= capacity || next.time_ms >= video.out_ms {
                window.until_ms = next.time_ms;
                break;
            }
            frame = next;
        }
        Ok(window)
    }

    fn push(&mut self, frame: &Frame) -> Result<()> {
        let pixmap = frame
            .image
            .peek_pixels()
            .context("Decoded frame is not raster-backed.")?;
        let bytes = pixmap.bytes().context("Missing decoded pixels.")?;
        ensure!(
            bytes.len() == self.frame_bytes,
            "Video dimensions changed within a decoded window."
        );
        self.file
            .write_all(bytes)
            .context("Cannot temporarily store decoded picture frames.")?;
        self.times.push(frame.time_ms);
        Ok(())
    }

    pub fn bytes(&self) -> usize {
        self.frame_bytes * self.times.len()
    }

    pub fn sample(&mut self, ms: f64) -> Result<Option<Image>> {
        if ms < self.from_ms || ms >= self.until_ms {
            return Ok(None);
        }
        let index = self.times.partition_point(|&t| t <= ms).saturating_sub(1);
        self.file
            .seek(SeekFrom::Start((index * self.frame_bytes) as u64))?;
        let mut bytes = vec![0; self.frame_bytes];
        self.file.read_exact(&mut bytes)?;
        Ok(Some(rgba_image(
            self.width,
            self.height,
            bytes,
            AlphaType::Unpremul,
        )?))
    }
}
