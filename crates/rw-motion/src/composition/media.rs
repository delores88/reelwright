//! Picture decoding for the composition renderer. FFmpeg's tee muxer writes the
//! native packet timestamps to one pipe and the corresponding RGBA to another.
//! Requests sample the last frame presented at the requested source time.
mod window;
use anyhow::{Context, Result, ensure};
use rw_core::{assets, scenes::RenderInputs};
use serde_json::Value;
use skia_safe::{AlphaType, ColorType, Data, Image, ImageInfo, images};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdout, Stdio},
};

const MAX_STREAMS: usize = 4;
const MAX_STILL_BYTES: usize = 96 * 1024 * 1024;
const MAX_EDGE: u32 = 4096;

pub(super) fn rgba_image(w: u32, h: u32, bytes: Vec<u8>, alpha: AlphaType) -> Result<Image> {
    let info = ImageInfo::new((w as i32, h as i32), ColorType::RGBA8888, alpha, None);
    images::raster_from_data(&info, Data::new_with_owner(bytes), w as usize * 4)
        .context("Could not create a Skia image from the decoded pixels.")
}

struct Frame {
    time_ms: f64,
    image: Image,
}

struct Stream {
    child: Child,
    pixels: ChildStdout,
    metadata: BufReader<ChildStderr>,
    size: Option<(u32, u32)>,
    ms_per_tick: Option<f64>,
    end: bool,
    current: Option<Frame>,
    next: Option<Frame>,
    edge: u32,
}

impl Drop for Stream {
    fn drop(&mut self) {
        if !self.end {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Stream {
    fn start(ffmpeg: &Path, path: &Path, edge: u32, still: bool, seek_ms: f64) -> Result<Self> {
        let mut cmd = assets::picture_decoder(ffmpeg, path, seek_ms)?;
        // The index and compositor display the same oriented, square-pixel visual.
        let filter = format!("{},format=rgba", assets::picture_scale(edge));
        cmd.args(["-map", "0:V:0", "-vf", &filter]);
        if still {
            cmd.args(["-frames:v", "1"]);
        }
        let mut child = cmd
            .args([
                "-threads:v",
                "1",
                "-enc_time_base",
                "filter",
                "-fps_mode",
                "passthrough",
                "-c:v",
                "rawvideo",
                "-f",
                "tee",
                "[f=framecrc:flush_packets=1]pipe:2|[f=rawvideo:flush_packets=1]pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not start the admitted FFmpeg picture decoder.")?;
        let pixels = child.stdout.take().expect("configured stdout");
        let metadata = BufReader::new(child.stderr.take().expect("configured stderr"));
        Ok(Self {
            child,
            pixels,
            metadata,
            size: None,
            ms_per_tick: None,
            current: None,
            next: None,
            end: false,
            edge,
        })
    }

    // Read exactly one muxed rawvideo packet. The OS pipes form the bounded
    // producer queue. There is no asynchronous frame accumulator behind them.
    fn packet(&mut self) -> Result<Option<Frame>> {
        if self.end {
            return Ok(None);
        }
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.metadata.by_ref().take(4097).read_line(&mut line)?;
            if n == 0 {
                let status = self.child.wait()?;
                self.end = true;
                ensure!(
                    status.success(),
                    "FFmpeg could not decode the selected local media."
                );
                return Ok(None);
            }
            ensure!(n <= 4096, "FFmpeg returned an oversized frame header.");
            let line = line.trim_end();
            if let Some(size) = line.strip_prefix("#dimensions 0: ") {
                let (w, h) = size
                    .split_once('x')
                    .context("Missing FFmpeg frame dimensions.")?;
                let size: (u32, u32) = (w.parse()?, h.parse()?);
                ensure!(
                    (1..=self.edge).contains(&size.0) && (1..=self.edge).contains(&size.1),
                    "Decoded picture exceeds the output bounds."
                );
                self.size = Some(size);
            } else if let Some(tb) = line.strip_prefix("#tb 0: ") {
                let (num, den) = tb
                    .split_once('/')
                    .context("Missing FFmpeg presentation time base.")?;
                let (num, den): (u32, u32) = (num.parse()?, den.parse()?);
                ensure!(num != 0 && den != 0, "Invalid media time base.");
                self.ms_per_tick = Some(1000.0 * f64::from(num) / f64::from(den));
            } else if !line.starts_with('#') {
                let mut fields = line.split(',').map(str::trim);
                ensure!(
                    fields.next() == Some("0"),
                    "FFmpeg could not decode the selected media stream."
                );
                let pts: i64 = fields.nth(1).context("Missing frame timestamp.")?.parse()?;
                let len: usize = fields.nth(1).context("Missing frame length.")?.parse()?;
                let (w, h) = self.size.context("Missing decoded image dimensions.")?;
                ensure!(
                    len == (w as usize * h as usize * 4),
                    "Unexpected length for a decoded RGBA frame."
                );
                let mut bytes = vec![0; len];
                self.pixels
                    .read_exact(&mut bytes)
                    .context("Incomplete RGBA frame from FFmpeg.")?;
                let time_ms = pts as f64
                    * self
                        .ms_per_tick
                        .context("Missing presentation time base.")?;
                return Ok(Some(Frame {
                    time_ms,
                    image: rgba_image(w, h, bytes, AlphaType::Unpremul)?,
                }));
            }
        }
    }

    fn sample(&mut self, source_ms: f64) -> Result<Image> {
        if self.current.is_none() {
            self.current = Some(
                self.packet()?
                    .context("The source contains no readable frames.")?,
            );
        }
        loop {
            if self.next.is_none() {
                self.next = self.packet()?;
            }
            let Some(next) = &self.next else {
                break;
            };
            ensure!(
                next.time_ms >= self.current.as_ref().unwrap().time_ms,
                "The decoder returned frames out of presentation order."
            );
            if next.time_ms > source_ms {
                break;
            }
            self.current = self.next.take();
        }
        Ok(self.current.as_ref().unwrap().image.clone())
    }
}

struct Video {
    layer: String,
    path: PathBuf,
    time_ms: f64,
    out_ms: f64,
    stream: Stream,
}

struct Still {
    path: PathBuf,
    image: Image,
}

impl Still {
    fn bytes(&self) -> usize {
        self.image.width() as usize * self.image.height() as usize * 4
    }
}

pub struct Decoder {
    ffmpeg: PathBuf,
    _pin: File,
    edge: u32,
    videos: VecDeque<Video>,
    windows: VecDeque<window::Window>,
    stills: VecDeque<Still>,
    still_bytes: usize,
    #[cfg(test)]
    starts: usize,
}

impl Decoder {
    pub fn new(ffmpeg: &Path, width: u32, height: u32, fps: u32) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && fps > 0,
            "Invalid output dimensions or frame rate for the picture decoder."
        );
        let ffmpeg = ffmpeg.canonicalize()?;
        let pin = rw_core::dirs::pin_sidecar(&ffmpeg, "FFmpeg")?;
        Ok(Self {
            ffmpeg,
            _pin: pin,
            edge: width.max(height).min(MAX_EDGE),
            videos: VecDeque::new(),
            windows: VecDeque::new(),
            stills: VecDeque::new(),
            still_bytes: 0,
            #[cfg(test)]
            starts: 0,
        })
    }

    pub fn image(
        &mut self,
        inputs: &RenderInputs,
        layer: &Value,
        source_ms: f64,
    ) -> Result<Option<Image>> {
        let kind = layer["kind"]
            .as_str()
            .context("A picture layer needs a kind.")?;
        if !matches!(kind, "video" | "photo" | "logo") {
            return Ok(None);
        }
        let brand = kind == "logo" && layer["source"] == "brand";
        let path = if brand {
            inputs.brand_logo()?
        } else {
            let id = layer["asset"]
                .as_str()
                .context("A media layer needs an asset id.")?;
            inputs.path(id, kind)?
        };
        if kind == "video" {
            ensure!(
                source_ms.is_finite() && source_ms >= 0.0,
                "Invalid video source time."
            );
            let layer_id = layer["id"].as_str().context("A video layer needs an id.")?;
            let out_ms = layer["out_ms"]
                .as_f64()
                .context("A video layer needs a source out-point.")?;
            let source_ms = source_ms.min(out_ms.next_down());
            self.video(path, layer_id, source_ms, out_ms).map(Some)
        } else {
            self.still(path, brand).map(Some)
        }
    }

    fn open_video(&mut self, path: &Path, source_ms: f64) -> Result<Stream> {
        #[cfg(test)]
        {
            self.starts += 1;
        }
        let mut stream = Stream::start(&self.ffmpeg, path, self.edge, false, source_ms)?;
        if source_ms > 0. {
            // Some containers cannot seek precisely to a preceding keyframe. Verify
            // the first presentation before accepting it as the lower bracket.
            stream.current = stream.packet()?;
            if stream
                .current
                .as_ref()
                .is_none_or(|f| f.time_ms > source_ms)
            {
                drop(stream);
                #[cfg(test)]
                {
                    self.starts += 1;
                }
                return Stream::start(&self.ffmpeg, path, self.edge, false, 0.);
            }
        }
        Ok(stream)
    }

    fn video(&mut self, path: &Path, layer: &str, source_ms: f64, out_ms: f64) -> Result<Image> {
        if let Some(index) = self.windows.iter().position(|w| w.layer == layer) {
            let mut cached = self.windows.remove(index).unwrap();
            if cached.path == path
                && let Some(image) = cached.sample(source_ms)?
            {
                self.windows.push_back(cached);
                return Ok(image);
            }
        }
        let cached = self
            .videos
            .iter()
            .position(|v| v.layer == layer)
            .and_then(|index| self.videos.remove(index));
        let mut video = match cached {
            Some(video) if video.path == path && source_ms >= video.time_ms => video,
            old => {
                drop(old);
                if self.videos.len() == MAX_STREAMS {
                    // Preserve forward progress for the evicted layer. Its next group
                    // of presentations needs no decoder startup or keyframe preroll.
                    // Leave room before writing, including while a source is switching.
                    while self.windows.len() >= 64
                        || self
                            .windows
                            .iter()
                            .map(window::Window::bytes)
                            .sum::<usize>()
                            + window::MAX_BYTES
                            > 512 * 1024 * 1024
                    {
                        self.windows.pop_front();
                    }
                    let oldest = self.videos.pop_front().unwrap();
                    self.windows.push_back(window::Window::capture(oldest)?);
                }
                Video {
                    layer: layer.to_owned(),
                    path: path.to_owned(),
                    time_ms: 0.0,
                    out_ms,
                    stream: self.open_video(path, source_ms)?,
                }
            }
        };
        let image = video.stream.sample(source_ms)?;
        video.time_ms = source_ms;
        video.out_ms = out_ms;
        self.videos.push_back(video);
        Ok(image)
    }

    fn still(&mut self, path: &Path, brand: bool) -> Result<Image> {
        if let Some(index) = self.stills.iter().position(|s| s.path == path) {
            let item = self.stills.remove(index).unwrap();
            let image = item.image.clone();
            self.stills.push_back(item);
            return Ok(image);
        }
        let image = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        {
            let (w, h, data) = assets::render_svg_rgba(path, self.edge, brand)?;
            rgba_image(w, h, data, AlphaType::Premul)?
        } else {
            let mut stream = Stream::start(&self.ffmpeg, path, self.edge, true, 0.)?;
            stream.sample(0.0)?
        };
        let item = Still {
            path: path.to_owned(),
            image: image.clone(),
        };
        let size = item.bytes();
        while self.still_bytes + size > MAX_STILL_BYTES || self.stills.len() >= 128 {
            let Some(oldest) = self.stills.pop_front() else {
                break;
            };
            self.still_bytes -= oldest.bytes();
        }
        self.still_bytes += size;
        self.stills.push_back(item);
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG"]
    fn five_simultaneous_clips_preserve_pixels_without_per_frame_restarts() -> Result<()> {
        let ffmpeg = PathBuf::from(
            std::env::var_os("RW_TEST_FFMPEG").context("Supply the installed FFmpeg.")?,
        );
        let tmp = tempfile::tempdir()?;
        let n = 5;
        let mut sources = Vec::new();
        let mut references = Vec::new();
        for i in 0..n {
            let path = tmp.path().join(format!("angle{i}.mp4"));
            ensure!(
                Command::new(&ffmpeg)
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc2=s=48x32:r=20:d=6",
                        "-vf",
                        &format!("hue=h={}", i * 55),
                        "-c:v",
                        "libx264",
                        "-g",
                        "6",
                        "-bf",
                        "0",
                        "-sc_threshold",
                        "0",
                        "-pix_fmt",
                        "yuv420p"
                    ])
                    .arg(&path)
                    .status()?
                    .success(),
                "Create camera {i}."
            );
            // An independent linear decode from the beginning defines the expected source pixels.
            references.push(Stream::start(&ffmpeg, &path, 96, false, 0.)?);
            sources.push((format!("angle-{i}"), path));
        }
        let mut decoder = Decoder::new(&ffmpeg, 96, 64, 20)?;
        for frame in 0..42 {
            for (i, (layer, path)) in sources.iter().enumerate() {
                let t = 2050.0 + (frame * 50 + i * 13) as f64;
                let got = decoder.video(path, layer, t, 6000.)?;
                let want = references[i].sample(t)?;
                assert_eq!(
                    got.peek_pixels().unwrap().bytes().unwrap(),
                    want.peek_pixels().unwrap().bytes().unwrap(),
                    "Different presentation at {t} in {layer}."
                );
            }
        }
        eprintln!(
            "Five overlapping clips: {} decoder starts for 210 verified frame requests.",
            decoder.starts
        );
        ensure!(
            decoder.starts <= 10,
            "Five overlapping clips started {} decoders for 210 frame requests.",
            decoder.starts
        );
        Ok(())
    }

    #[test]
    fn logo_raster_scales_vector_details_and_preserves_alpha() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let svg = tmp.path().join("logo.svg");
        fs::write(
            &svg,
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 4 2'><rect width='2' height='2' fill='red' opacity='.5'/></svg>",
        )?;
        let (w, h, rgba) = assets::render_svg_rgba(&svg, 32, true)?;
        assert_eq!((w, h), (32, 16));
        assert!((126..=129).contains(&rgba[3]));
        assert_eq!(rgba[0], rgba[3]);
        assert_eq!(&rgba[28 * 4..29 * 4], &[0; 4]);
        Ok(())
    }

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG"]
    fn vfr_pts_rotation_end_hold_and_backwards_seek() -> Result<()> {
        let ffmpeg = PathBuf::from(
            std::env::var_os("RW_TEST_FFMPEG")
                .context("Set RW_TEST_FFMPEG to the installed decoder.")?,
        );
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source.mp4");
        let rotated = tmp.path().join("rotated.mp4");
        ensure!(
            Command::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=s=32x24:r=10:d=0.3",
                    "-vf",
                    "setpts='if(eq(N,0),0,if(eq(N,1),1,5))'",
                    "-fps_mode",
                    "vfr",
                    "-enc_time_base",
                    "filter",
                    "-c:v",
                    "libx264",
                    "-bf",
                    "0",
                    "-pix_fmt",
                    "yuv420p"
                ])
                .arg(&src)
                .status()?
                .success(),
            "Could not create VFR fixture."
        );
        ensure!(
            Command::new(&ffmpeg)
                .args(["-v", "error", "-display_rotation:v:0", "90", "-i"])
                .arg(&src)
                .args(["-map", "0:v:0", "-c", "copy"])
                .arg(&rotated)
                .status()?
                .success(),
            "Could not rotate fixture."
        );
        let mut decoder = Decoder::new(&ffmpeg, 96, 64, 60)?;
        let at = |d: &mut Decoder, t: f64| -> Result<(u32, Vec<u8>)> {
            let image = d.video(&rotated, "camera", t, 1000.)?;
            assert_eq!((image.width(), image.height()), (24, 32));
            let pixels = image.peek_pixels().context("Expected a raster frame.")?;
            Ok((
                image.unique_id(),
                pixels.bytes().context("Missing decoded pixels.")?.to_vec(),
            ))
        };
        let first = at(&mut decoder, 0.0)?;
        let middle = at(&mut decoder, 100.1)?;
        assert_ne!(first.1, middle.1);
        assert_eq!(middle, at(&mut decoder, 490.0)?);
        let last = at(&mut decoder, 501.0)?;
        assert_ne!(last.1, middle.1);
        assert_eq!(last, at(&mut decoder, 800.0)?);
        assert_eq!(at(&mut decoder, 12.0)?.1, first.1);
        Ok(())
    }
}
