//! Rendering an edit (docs/TIMELINE.md section 4).
//!
//! An ffmpeg gives back a clip's decoder and frames only when it ends, so the picture is cut into
//! windows of a few clips each (`windows`), and each window is its own ffmpeg whose raw frames
//! are passed on to one encoder: memory follows a window's clips, not the edit's. The next window
//! starts while one plays (its clips open and decode meanwhile), so two run at once at most.
//! - In a window, each clip is an `-i` input (`-ss` to seek, decoded on its own threads, turned
//!   upright like any ffmpeg input), trimmed to the frame (`trim`), retimed (`setpts`), given its
//!   effects with the filter builders Finish uses, and placed at its time over a black canvas of
//!   the edit's size (`overlay` with `enable`). Clips joined by a dissolve are one `xfade` run.
//!   Titles (drawn like Finish's Layers) and images are overlays too.
//! - A clip, title or image cut by a window's edge keeps its own times on both sides, so each
//!   piece shows exactly the frames it would have shown whole.
//! - The sound comes first, in batches of audio clips, one ffmpeg each: each clip reads its file
//!   in the graph (`amovie`), is trimmed to the sample (`atrim`) and retimed (`atempo`), whole,
//!   and saved raw; the app adds each into the edit's sound at its sample, as `amix` would, for
//!   the encoder.
//!
//! The result is encoded like Finish: H.264 for the preview and delivery, or the chosen master
//! format. Renders read the original files.
use super::{Clip, Image, Item, Media, Rate, Timeline, Title, TrackKind, is_image, source_path, validate};
use crate::{
    StudioError,
    effects::{Ready, gpu},
    finish::{self, Edits, Format},
};
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

/// A quick look for the player, or the finished film.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// 960 pixels wide, encoded fast: what the player shows.
    Preview,
    /// Full size in the chosen format, saved to `out/`.
    Final,
}

/// The preview's width.
pub const PREVIEW_WIDTH: u32 = 960;

/// Everything one ffmpeg needs: a window of the picture, or the sound.
#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    /// Each input's options and `-i` path, in input order (a window's clips).
    pub inputs: Vec<Vec<String>>,
    /// The filter graph, ending in `[vout]` (a window) or `[aout]` (the sound).
    pub filter: String,
    /// Text files the graph's titles read (drawtext `textfile`), to write before ffmpeg starts.
    pub files: Vec<(PathBuf, String)>,
    /// The frames it makes: the window's, or the whole edit's for the sound.
    pub frames: i64,
    /// The edit's rate.
    pub rate: Rate,
    /// The whole render's length in seconds.
    pub seconds: f64,
    /// The picture's size.
    pub width: u32,
    pub height: u32,
    /// The pixel format the picture is composed and encoded in.
    pub pix_fmt: &'static str,
}

/// How deep the picture is composed: 8-bit 4:2:0 for previews and 8-bit sources, 10-bit for
/// masters and 10-bit sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Depth {
    /// The canvas and output format.
    pix: &'static str,
    /// Each layer's format (with alpha).
    layer: &'static str,
    /// overlay's `format`.
    overlay: &'static str,
    /// The layer format of clips joined by dissolves: xfade takes only 4:4:4, so they are made
    /// 4:4:4 whether or not a window holds the clip they dissolve with.
    run: &'static str,
}

fn depth(quality: Quality, format: Format, ten_bit_sources: bool) -> Depth {
    let d = |pix, layer: &'static str, overlay| Depth { pix, layer, overlay, run: if layer.contains("10") { "yuva444p10le" } else { "yuva444p" } };
    match (quality, format) {
        (Quality::Preview, _) => d("yuv420p", "yuva420p", "yuv420"),
        (_, Format::H264) if !ten_bit_sources => d("yuv420p", "yuva420p", "yuv420"),
        (_, Format::H264 | Format::Hevc10) => d("yuv420p10le", "yuva420p10le", "yuv420p10"),
        (_, Format::ProresHq | Format::DnxhrHqx) => d("yuv422p10le", "yuva422p10le", "yuv422p10"),
        (_, Format::Prores4444) => d("yuv444p10le", "yuva444p10le", "yuv444p10"),
    }
}

use crate::logfootage::filter_path;

/// Decoding threads for a sound clip, and the fewest for a picture clip.
const DEC_THREADS: u32 = 2;

/// Decoding threads for a picture clip (`-threads` before its `-i`) from a source of `pixels`.
/// Every clip in a window has its own decoder, primed when the window starts (overlay reads each
/// layer's first frame) and kept until the window's ffmpeg ends, so threads cost memory. In a
/// final the encoder sets the pace and 2 keep up with it (8 on a 4K clip held a third more and
/// made only an H.264 4K final quicker, 51 s against 61). In a preview the encoder is quick and
/// the decoders set the pace: 4 per 1080p of source, at most 8.
fn decode_threads(preview: bool, pixels: u64) -> u32 {
    if !preview {
        return DEC_THREADS;
    }
    let per = (pixels as f64 / (1920.0 * 1080.0)).max(1.0);
    ((2.0 * DEC_THREADS as f64 * per).round() as u32).clamp(2 * DEC_THREADS, 8)
}

/// What a pipe between two ffmpegs holds. Raw 4K 10-bit frames are 25 MB each: through the
/// system's usual pipe (64 KB) they pass at about 38 a second, slower than the encoder takes
/// them; through 16 MB, 73 (measured on Windows, ffmpeg to ffmpeg through a relay as here).
const PIPE_BYTES: u32 = 16 << 20;

/// A new name for a frame pipe: this process, a count, and a UUID v4's 122 random bits from the
/// system. A pipe has one instance, so another program that guessed the name could take it in
/// the instant before the render opens it, and the render would fail.
pub(crate) fn pipe_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(r"\\.\pipe\reelwright-render-{}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed), uuid::Uuid::new_v4().simple())
}

/// A pipe for raw frames that holds `PIPE_BYTES`: its read end and its write end.
fn frame_pipe() -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
    use windows_sys::Win32::{
        Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_INBOUND},
        System::Pipes::{CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT},
    };
    let name = pipe_name();
    let wide: Vec<u16> = std::ffi::OsStr::new(&name).encode_wide().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated name; no security attributes (the default, not
    // inherited: `Command` passes the child its own copy of the handle).
    let read = unsafe { CreateNamedPipeW(wide.as_ptr(), PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, PIPE_BYTES, PIPE_BYTES, 0, std::ptr::null()) };
    if read == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a handle just made and owned by nothing else.
    let read = unsafe { std::fs::File::from_raw_handle(read) };
    // SAFETY: as above; the pipe's other end, opened by its name.
    let write = unsafe { CreateFileW(wide.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut()) };
    if write == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above.
    Ok((read, unsafe { std::fs::File::from_raw_handle(write) }))
}

/// Seconds of source a piece of a clip is read from before its first frame, at least: the read
/// starts a whole number of seconds after the clip's own (`clip_input`), so up to a second more.
const PRE_ROLL: f64 = 0.5;

/// What a window's clips may hold, by `clip_cost`'s estimate: about 6 1080p clips, or one 4K
/// 10-bit clip (measured on ffmpeg 9.0.2: about 50 MB a 1080p H.264 clip, 550 MB a 4K HEVC 10-bit
/// one, mostly decoded frames queued for the graph). Two windows run at once (the next one
/// starts early), and the encoder's own memory comes on top.
pub const WINDOW_BYTES: u64 = 512 << 20;

/// At most this many `-i` inputs in one window, so its command line stays short.
const WINDOW_INPUTS: usize = 48;

fn num(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_owned() }
}

/// A video clip's source frames from `skip` frames into it to `skip + frames`, as its `-i`
/// input's options and the filter after the input's label: timed in source seconds from the
/// clip's in point (whatever the window), so a piece of a clip shows the same frames as the
/// whole clip. The render's pieces and the stabilizing measurement both read this, so they see
/// the same frames. `from_in`: read from (a second before) the in point rather than from
/// PRE_ROLL before the piece, for a look that carries from frame to frame (`from_in_point`).
#[allow(clippy::too_many_arguments)]
fn clip_input(film: &Path, media: Option<&Media>, rate: Rate, c: &Clip, skip: i64, frames: i64, from_in: bool, preview: bool) -> (Vec<String>, String) {
    let path = source_path(film, &c.source).to_string_lossy().into_owned();
    // Seconds of source before this piece, and to one source frame past its last frame (so
    // `fps` sees what follows it).
    let off = rate.seconds(skip) * c.speed;
    let src_fps = media.and_then(|m| m.fps).filter(|f| *f >= 1.0).unwrap_or(24.0);
    let end = rate.seconds(skip + frames) * c.speed + 1.0 / src_fps;
    // A piece is read from PRE_ROLL to PRE_ROLL + 1 s before its first frame (not before the in
    // point), so `fps` sees the frames before it as it would whole. `-ss` seeks there exactly
    // (after the file's own start time) and counts the input's timestamps, and `-t`, from there.
    // ffmpeg turns the seek into timestamps rounded to the nearest unit of the source's time
    // base, so the read starts a whole number of seconds after the clip's own (a whole number of
    // units in any 1/n time base): only then are the piece's timestamps, put back by the lead,
    // exactly the whole clip's, and every source frame lands on the edit frame it lands on in one
    // window. Both seeks are written from the in point in whole microseconds, as `-ss` reads it.
    let lead = if from_in { 0 } else { (off - PRE_ROLL).max(0.0).floor() as i64 };
    // The source frame on screen at the in point mostly started before it, and seeking drops
    // every frame that starts before the seek point. So a read from the in point (the whole
    // clip, and a piece near its start) starts a whole second before it (before the file's
    // start, if need be), and the frames before the in point come below 0: `fps` keeps the last
    // one at or before each edit frame. A piece read from a lead starts PRE_ROLL or more before
    // its first frame already.
    let back = i64::from(lead == 0);
    let put = lead - back;
    let at = (c.src_in * 1e6).round() as i64;
    let pixels = media.map_or(0, |m| u64::from(m.width) * u64::from(m.height));
    let threads = decode_threads(preview, pixels).to_string();
    let seek = num((at + put * 1_000_000) as f64 / 1e6);
    let args = ["-threads", &threads, "-ss", &seek, "-t", &num(end - put as f64 + 1.0), "-i", &path].map(String::from).to_vec();
    // The whole seconds put back, so the frames count from the in point exactly as a seek to it
    // would. `round`: setpts truncates, and put/TB worked out in floating point can fall a unit
    // short.
    let shift = if put > 0 { format!("setpts=PTS+round({put}/TB),") } else { format!("setpts=PTS-round({}/TB),", -put) };
    // At the file's end the last frame has nothing after it, and `fps` would drop it; a copy of
    // it one frame later (cut off by `trim=end_frame`) keeps it.
    let first = if back > 0 { "-1" } else { "0" };
    (args, format!("{shift}trim=start={first}:end={},tpad=stop_mode=clone:stop=1", num(end)))
}

/// Whether a clip's look must come before the speed change, `fps` and `scale`, on the source's own
/// frames: vid.stab's moves are one per source frame in source pixels, blur boxes are timed on
/// the source, and the fast noise reduction (`hqdn3d`) carries from frame to frame, so it must
/// see a piece's read-ahead (the frames `fps` drops before the piece) to give the frames after a
/// window join it gives whole. Any other look comes after them, at the edit's size and rate,
/// which is less work.
fn look_on_source(e: &Edits) -> bool {
    let carries = e.motion.stabilize > 1e-3 || (!crate::effects::off(e.color.denoise.clamp(0.0, 1.0)) && !e.color.denoise_hq);
    carries || !e.motion.blur.is_empty()
}

/// Whether every piece of a clip is read from its in point: stabilizing carries from frame to
/// frame (vid.stab counts the frames it is given against its measurement, and zooms by all of
/// it; `deshake` follows the camera from the first frame), so a piece in a later window sees all
/// the frames before it, as it would whole, and the clip's one measurement fits every piece.
fn from_in_point(e: &Edits) -> bool {
    e.motion.stabilize > 1e-3
}

/// The effects Finish knows, as its `Edits` (unknown keys are for later modules and ignored here).
/// 0.8.0's `color`, `audio` and `motion` come too, except `motion.speed` and `motion.smooth`:
/// a timeline clip has its own `speed`, so Finish's would change it twice.
pub fn edits(id: &str, effects: &Map<String, Value>) -> Result<Edits, StudioError> {
    const KNOWN: &[&str] = &["exposure", "contrast", "saturation", "warmth", "log", "gain_db", "fade_in", "fade_out", "loudness", "color", "audio", "motion", "gpu"];
    let known: Map<String, Value> = effects.iter().filter(|(k, v)| KNOWN.contains(&k.as_str()) && !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut e: Edits = serde_json::from_value(Value::Object(known)).map_err(|e| {
        StudioError::new("timeline", "The edit can't be used as it is", format!("Clip {id}'s effects: {e}"), "Fix that clip's effects, then try again.")
    })?;
    e.motion.speed = 1.0;
    e.motion.smooth = false;
    Ok(e)
}

/// Whether a clip's effects need `finish::prepare` before a render: its LUT found, its noise
/// floor measured, or the camera's motion measured for stabilizing.
fn needs_prepare(e: &Edits) -> bool {
    e.color.lut.is_some() || e.audio.cleanup > 1e-3 || e.motion.stabilize > 1e-3 || e.motion.blur.iter().any(|b| b.end > b.start + 1e-3)
}

/// `atempo` steps for a speed (each step between 0.5 and 2).
fn atempo(speed: f64) -> Vec<String> {
    let mut s = speed;
    let mut f = Vec::new();
    while s > 2.0 + 1e-9 {
        f.push("atempo=2".to_owned());
        s /= 2.0;
    }
    while s < 0.5 - 1e-9 {
        f.push("atempo=0.5".to_owned());
        s /= 0.5;
    }
    if (s - 1.0).abs() > 1e-6 {
        f.push(format!("atempo={}", num(s)));
    }
    f
}

/// The fonts titles are drawn in: Segoe UI as the Studio draws them, or Arial.
#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub regular: Option<PathBuf>,
    pub semibold: Option<PathBuf>,
    pub bold: Option<PathBuf>,
}

impl Fonts {
    /// The Windows fonts folder's Segoe UI (Arial if it isn't there).
    pub fn system() -> Fonts {
        let dir = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
        let pick = |names: &[&str]| names.iter().map(|n| dir.join(n)).find(|p| p.is_file());
        Fonts { regular: pick(&["segoeui.ttf", "arial.ttf"]), semibold: pick(&["seguisb.ttf", "segoeui.ttf", "arialbd.ttf"]), bold: pick(&["segoeuib.ttf", "arialbd.ttf"]) }
    }
    fn option(font: &Option<PathBuf>) -> String {
        match font {
            Some(p) => format!("fontfile={}", filter_path(p)),
            None => "font=Sans".into(),
        }
    }
}

/// A text's width at a font size, estimated from Segoe UI's letter widths (for the name title's
/// box only; text positions themselves use ffmpeg's measured width).
fn text_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|c| match c {
            ' ' => 0.27,
            'i' | 'l' | 'j' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' | 'I' => 0.26,
            'f' | 't' | 'r' => 0.37,
            'm' | 'w' => 0.84,
            'M' | 'W' => 0.94,
            c if c.is_uppercase() => 0.66,
            _ => 0.55,
        })
        .sum::<f64>()
        * size
}

/// Where a box sits for a 9-grid position inside safe margins (layerDraw.ts `anchor`).
fn anchor(pos: &str, w: f64, h: f64, bw: f64, bh: f64) -> (f64, f64) {
    let (mx, my) = (w * 0.05, h * 0.07);
    let b = pos.as_bytes();
    let row = b.first().copied().unwrap_or(b'b');
    let col = b.get(1).copied().unwrap_or(b'c');
    let x = match col {
        b'l' => mx,
        b'r' => w - mx - bw,
        _ => (w - bw) / 2.0,
    };
    let y = match row {
        b't' => my,
        b'b' => h - my - bh,
        _ => (h - bh) / 2.0,
    };
    (x, y)
}

struct Builder<'a> {
    film: &'a Path,
    scratch: &'a Path,
    rate: Rate,
    sample_rate: u32,
    /// The picture's size and its scale from the edit's pixels.
    w: u32,
    h: u32,
    k: f64,
    depth: Depth,
    /// A preview (decoding sets its pace), not a final.
    preview: bool,
    media: &'a HashMap<String, Media>,
    fonts: &'a Fonts,
    /// What `finish::prepare` found for each clip (by its id): LUT, noise floor, motion.
    ready: &'a HashMap<String, Ready>,
    /// The window, in the edit's frames, and what its title files' names start with.
    from: i64,
    to: i64,
    tag: String,
    inputs: Vec<Vec<String>>,
    chains: Vec<String>,
    files: Vec<(PathBuf, String)>,
    luts: HashMap<&'static str, PathBuf>,
    labels: usize,
}

impl Builder<'_> {
    fn label(&mut self, tag: &str) -> String {
        self.labels += 1;
        format!("{tag}{}", self.labels)
    }
    fn fps(&self) -> String {
        format!("{}/{}", self.rate.num, self.rate.den)
    }
    /// A timeline time in whole frames.
    fn f(&self, seconds: f64) -> i64 {
        self.rate.frames(seconds)
    }
    fn secs(&self, frames: i64) -> String {
        num(self.rate.seconds(frames))
    }
    fn media(&self, c: &Clip) -> Result<&Media, StudioError> {
        self.media.get(&c.source).ok_or_else(|| missing(&c.id, &c.source))
    }

    fn input(&mut self, args: Vec<String>) -> usize {
        self.inputs.push(args);
        self.inputs.len() - 1
    }

    /// The part of an item at `at` for `frames` inside this window: where it starts in the
    /// window, how many of its frames come before the window, and how many are in it.
    fn piece(&self, at: i64, frames: i64) -> Option<(i64, i64, i64)> {
        let (s, e) = (at.max(self.from), (at + frames).min(self.to));
        (e > s).then_some((s - self.from, s - at, e - s))
    }

    /// A picture file repeated at the edit's rate, its frames numbered from `skip`.
    fn still(&self, source: &str, skip: i64) -> String {
        let file = filter_path(&source_path(self.film, source));
        let n = if skip > 0 { format!("N+{skip}") } else { "N".into() };
        format!("movie={file},loop=loop=-1:size=1,settb=expr={}/{},setpts={n}", self.rate.den, self.rate.num)
    }

    /// Where a clip's source starts reading: its in point after the file's own start time (the
    /// timestamps `atrim` compares against).
    fn source_from(&self, c: &Clip) -> f64 {
        self.media.get(&c.source).map(|m| m.start).unwrap_or(0.0) + c.src_in
    }

    /// The source frames of a clip from `skip` frames into it to `skip + frames`, timed in source
    /// seconds from the clip's in point (whatever the window), so a piece of a clip shows the
    /// same frames as the whole clip (`clip_input`).
    fn picture(&mut self, c: &Clip, skip: i64, frames: i64, from_in: bool) -> String {
        if is_image(&c.source) {
            return self.still(&c.source, skip);
        }
        let (args, chain) = clip_input(self.film, self.media.get(&c.source), self.rate, c, skip, frames, from_in, self.preview);
        let n = self.input(args);
        format!("[{n}:v]{chain}")
    }

    /// The sound a clip plays, from its in point for `len` seconds of source, starting at 0.
    fn sound(&self, c: &Clip, len: f64) -> String {
        let file = filter_path(&source_path(self.film, &c.source));
        format!("amovie={file}:seek_point={}:dec_threads={DEC_THREADS},atrim=start={}:duration={},asetpts=PTS-STARTPTS", num(c.src_in), num(self.source_from(c)), num(len))
    }

    /// A clip's look, from Finish's builder, with what prepare found for it: blur boxes and the
    /// stabilizing measurement count from the clip's in point, as every piece's times do.
    fn look(&mut self, c: &Clip) -> Result<Option<String>, StudioError> {
        let mut e = edits(&c.id, &c.effects)?;
        e.start = Some(c.src_in);
        if let Some(r) = self.ready.get(&c.id) {
            e.ready = r.clone();
        }
        // Blur boxes reach back a frame of the source's rate (`motion::blur`).
        if e.ready.fps.is_none() {
            e.ready.fps = self.media.get(&c.source).and_then(|m| m.fps);
        }
        if let Some(log) = e.log {
            let lut = match self.luts.get(log.label()) {
                Some(p) => p.clone(),
                None => {
                    let p = crate::logfootage::lut_file(self.scratch, log).map_err(|err| failed(err.to_string()))?;
                    self.luts.insert(log.label(), p.clone());
                    p
                }
            };
            e.lut = Some(lut);
        }
        Ok(finish::video_filter(&e))
    }

    /// One video clip from `skip` frames into it, `frames` long, at the canvas size with alpha
    /// around the picture. Its frames keep the clip's own times (frame `skip` first) until it is
    /// placed. The one builder of a clip's picture chain: effects go in here. `in_run`: the clip
    /// dissolves with another (in this window or not).
    fn video_clip(&mut self, c: &Clip, skip: i64, frames: i64, fade_in: Option<i64>, in_run: bool) -> Result<String, StudioError> {
        let e = edits(&c.id, &c.effects)?;
        let mut f = vec![self.picture(c, skip, frames, from_in_point(&e))];
        // A look that stabilizes or blurs comes first, on the source's own frames at their own
        // size, as a Finish save has them (`look_on_source`); any other look after `scale`.
        let look = self.look(c)?;
        let on_source = look_on_source(&e);
        if on_source && let Some(l) = &look {
            f.push(l.clone());
        }
        // A clip's crop window (`crop`, fractions of the source picture) comes after a look that
        // works on the source's own frames and before the scale, so it fills the frame or its box.
        if let Some((x, y, w, h)) = c.crop() {
            f.push(format!("crop=w=trunc(iw*{}/2)*2:h=trunc(ih*{}/2)*2:x=trunc(iw*{}):y=trunc(ih*{})", num(w), num(h), num(x), num(y)));
        }
        // Each edit frame shows the source frame on screen at its time (in + k x speed in source
        // time), at any speed and from a source at any rate. The source's frames fall between the
        // edit's (at 2x every other one exactly halfway; a 25 or 60 fps source anywhere), and
        // `fps` rounding to the nearest took a frame that starts after an edit frame for it: 2x
        // showed the in point's next frame, and a 60 fps clip at 1x or 2x the next frame on
        // almost every edit frame. So `fps` rounds up, and each frame's time is a millisecond
        // earlier first, before the speed change (a container's timestamps are only so exact:
        // Matroska's are whole milliseconds), so a frame that starts on an edit frame still
        // counts as on screen there.
        //
        // The times are counted on a clock of 1000 x the rate's numerator ticks a second, where
        // an edit frame is a whole number of ticks, and a piece's first frame is taken off them
        // (the clip's frame `skip`, to the tick), so every piece's frames sit on the clip's own
        // grid from 0. `fps` given the piece's start as `start_time` rounded it up to the source's
        // time base (to Matroska's whole millisecond), and a frame up to that much after an edit
        // frame went on it in a later window but not in one.
        let speed = if (c.speed - 1.0).abs() > 1e-6 { format!("(PTS-0.001/TB)/{}", num(c.speed)) } else { "PTS-0.001/TB".into() };
        let first = skip.max(0) as u64 * u64::from(self.rate.den) * 1000;
        let first = if first > 0 { format!("-{first}") } else { String::new() };
        f.push(format!("settb=1/{},setpts={speed}{first}", u64::from(self.rate.num) * 1000));
        // Frames on the edit's grid from the clip's in point; a piece starts on its own frame.
        f.push(format!("fps={}:start_time=0:round=up", self.fps()));
        f.push(format!("trim=end_frame={frames}"));
        // The picture fills the frame, or its box (`x`, `y`, `w`, `h` in the edit's pixels, like
        // a picture's), fitted in its shape and centred in the box, kept inside the frame.
        let boxed = self.box_of(c);
        match boxed {
            Some((_, _, bw, bh)) => f.push(format!("scale={bw}:{bh}:force_original_aspect_ratio=decrease")),
            // A crop window that fills the frame is the frame's shape to within a pixel of the
            // source (it is cut on even pixels): it is grown to cover the frame and the pixel over
            // trimmed, so a Short has no hairline bars at its edges.
            None if c.crop().is_some() => f.push(format!("scale={0}:{1}:force_original_aspect_ratio=increase,crop={0}:{1}", self.w, self.h)),
            None => f.push(format!("scale={}:{}:force_original_aspect_ratio=decrease", self.w, self.h)),
        }
        f.push("setsar=1".into());
        if !on_source && let Some(l) = look {
            f.push(l);
        }
        f.push(format!("format={}", if in_run { self.depth.run } else { self.depth.layer }));
        match boxed {
            Some((bx, by, bw, bh)) => f.push(format!("pad={}:{}:{bx}+({bw}-iw)/2:{by}+({bh}-ih)/2:color=black@0", self.w, self.h)),
            None => f.push(format!("pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black@0", self.w, self.h)),
        }
        if let Some(d) = fade_in {
            f.push(format!("fade=t=in:st=0:d={}:alpha=1", self.secs(d)));
        }
        let out = self.label("v");
        self.chains.push(format!("{}[{out}]", f.join(",")));
        Ok(out)
    }

    /// Where a video clip's picture goes in this render's pixels, (x, y, w, h), when it has a box
    /// (`Clip::frame`); none fills the frame. A box is kept inside the frame, at least 2 pixels a side.
    fn box_of(&self, c: &Clip) -> Option<(i64, i64, i64, i64)> {
        let (fw, fh) = (i64::from(self.w), i64::from(self.h));
        let (x, y, w, h) = c.frame()?;
        let px = |v: f64| (v * self.k).round() as i64;
        let (w, h) = (px(w).clamp(2, fw), px(h).clamp(2, fh));
        Some((px(x).clamp(0, fw - w), px(y).clamp(0, fh - h), w, h))
    }

    /// Half a frame before frame `frames`, in seconds: between two frames' times, so rounding
    /// to microseconds can't move it past either.
    fn half_before(&self, frames: i64) -> String {
        num((frames as f64 - 0.5) * self.rate.den as f64 / self.rate.num as f64)
    }

    /// Put a stream that starts at 0 onto the picture at `at` frames, for `frames`, its top left at x, y.
    fn place(&mut self, base: String, layer: String, at: i64, frames: i64, (x, y): (String, String)) -> String {
        let moved = self.label("p");
        self.chains.push(format!("[{layer}]setpts=PTS-STARTPTS+{at}[{moved}]"));
        let out = self.label("c");
        // Shown from frame `at` to frame `at + frames - 1`: the window is half a frame wider at
        // the start and half a frame shorter at the end than those frames' times.
        self.chains.push(format!(
            "[{base}][{moved}]overlay=x={x}:y={y}:format={}:eof_action=pass:enable='between(t,{},{})'[{out}]",
            self.depth.overlay,
            self.half_before(at),
            self.half_before(at + frames)
        ));
        out
    }

    /// A run of clips joined by dissolves, as one stream from the first clip's start: each
    /// (clip, where it starts in the window, frames before the window, frames in it).
    fn run(&mut self, run: &[(&Clip, i64, i64, i64)], fade_in: Option<i64>) -> Result<String, StudioError> {
        let (first, start, skip, frames) = run[0];
        let mut acc = self.video_clip(first, skip, frames, fade_in, true)?;
        let mut acc_end = start + frames;
        for &(c, at, skip, frames) in &run[1..] {
            let overlap = (acc_end - at).max(0);
            let d = overlap.min(self.f(c.transition_in.as_ref().map(|t| t.duration).unwrap_or(0.0))).min(frames).max(1);
            let next = self.video_clip(c, skip, frames, None, true)?;
            let out = self.label("x");
            let kind = c.transition_in.as_ref().map(|t| xfade_name(&t.kind)).unwrap_or("fade");
            self.chains.push(format!("[{acc}][{next}]xfade=transition={kind}:duration={}:offset={}[{out}]", self.secs(d), self.secs(at - start)));
            acc = out;
            acc_end = at + frames;
        }
        Ok(acc)
    }

    /// A title `frames` long, from `skip` frames into it for `n` frames. Only those `n` are drawn:
    /// they start at the title's frame `skip` (the source counts in frames), so its fades keep
    /// their times when a window cuts it.
    fn title(&mut self, t: &Title, frames: i64, skip: i64, n: i64) -> String {
        let (w, h) = (self.w as f64, self.h as f64);
        let size = t.extra.get("size").and_then(Value::as_f64).filter(|s| *s > 0.05 && *s < 20.0).unwrap_or(1.0);
        let dur = self.secs(n);
        let mut f = vec![format!("color=c=black@0:s={}x{}:r={}:d={dur}", self.w, self.h, self.fps()), "format=rgba".to_owned()];
        if skip > 0 {
            f.push(format!("setpts=PTS+{skip}"));
        }
        let k = self.files.len();
        let text = |this: &mut Self, s: &str, font: &Option<PathBuf>, px: f64, color: &str, x: String, base: f64, shadow: bool| {
            let file = this.scratch.join(format!("title-{}-{k}-{}.txt", this.tag, this.files.len()));
            this.files.push((file.clone(), s.to_owned()));
            let mut d = format!(
                "drawtext={}:textfile={}:expansion=none:fontsize={}:fontcolor={color}:x={x}:y={}-ascent",
                Fonts::option(font),
                filter_path(&file),
                num(px.round().max(1.0)),
                num(base.round())
            );
            if shadow {
                d.push_str(&format!(":shadowcolor=black@0.5:shadowx=0:shadowy={}", num((h * 0.004).round().max(1.0))));
            }
            d
        };
        if t.style == "lower" {
            let (name, sub) = (h * 0.045 * size, h * 0.028 * size);
            let (pad, bar) = (h * 0.02 * size, h * 0.007 * size);
            let bw = text_width(&t.text, name).max(if t.sub.is_empty() { 0.0 } else { text_width(&t.sub, sub) }) + pad * 2.2 + bar;
            let bh = pad * 2.0 + name * 1.12 + if t.sub.is_empty() { 0.0 } else { sub * 1.45 };
            let (x, y) = anchor(&t.pos, w, h, bw, bh);
            let r = |v: f64| num(v.round());
            f.push(format!("drawbox=x={}:y={}:w={}:h={}:color=0x080f26@0.84:t=fill:replace=1", r(x), r(y), r(bw), r(bh)));
            f.push(format!("drawbox=x={}:y={}:w={}:h={}:color=0x39ecff:t=fill:replace=1", r(x), r(y), r(bar.max(1.0)), r(bh / 2.0)));
            f.push(format!("drawbox=x={}:y={}:w={}:h={}:color=0x2b8bff:t=fill:replace=1", r(x), r(y + bh / 2.0), r(bar.max(1.0)), r(bh - (bh / 2.0).round())));
            let tx = r(x + bar + pad * 1.1);
            let fonts = self.fonts.clone();
            f.push(text(self, &t.text, &fonts.semibold, name, "0xf3f6ff", tx.clone(), y + pad + name * 0.92, false));
            if !t.sub.is_empty() {
                f.push(text(self, &t.sub, &fonts.regular, sub, "0xa9b8e0", tx, y + pad + name * 1.12 + sub * 1.15, false));
            }
        } else {
            let big = t.style == "title";
            let px = h * if big { 0.085 } else { 0.05 } * size;
            let sub = h * 0.034 * size;
            let all: Vec<&str> = t.text.split('\n').collect();
            let lines: Vec<&str> = if all.len() == 1 { all } else { all.into_iter().filter(|l| !l.is_empty()).collect() };
            let lh = px * 1.12;
            let with_sub = big && !t.sub.is_empty();
            let bh = lh * lines.len() as f64 + if with_sub { sub * 1.6 } else { 0.0 };
            // The box's width cancels out of every alignment (each line is placed by its measured width).
            let (x, y) = anchor(&t.pos, w, h, 0.0, bh);
            let col = t.pos.as_bytes().get(1).copied().unwrap_or(b'c');
            let place = |left: f64| match col {
                b'l' => num(left.round()),
                b'r' => format!("{}-text_w", num(left.round())),
                _ => format!("{}-text_w/2", num(left.round())),
            };
            let anchor_x = match col {
                b'l' => x,
                b'r' => x,
                _ => w / 2.0,
            };
            let fonts = self.fonts.clone();
            let font = if big { fonts.bold.clone() } else { fonts.semibold.clone() };
            for (i, line) in lines.iter().enumerate() {
                if line.is_empty() {
                    continue;
                }
                f.push(text(self, line, &font, px, "white", place(anchor_x), y + lh * i as f64 + px * 0.9, true));
            }
            if with_sub {
                f.push(text(self, &t.sub, &fonts.regular, sub, "0xdfe7ff", place(anchor_x), y + lh * lines.len() as f64 + sub * 1.2, true));
            }
        }
        let anim = (0.4f64).min((self.rate.seconds(frames) / 2.0).max(0.01));
        if t.anim != "none" {
            let end = (self.rate.seconds(frames) - anim).max(0.0);
            f.push(format!("fade=t=in:st=0:d={}:alpha=1,fade=t=out:st={}:d={}:alpha=1", num(anim), num(end), num(anim)));
        }
        f.push(format!("trim=end_frame={n}"));
        let out = self.label("t");
        self.chains.push(format!("{}[{out}]", f.join(",")));
        out
    }

    /// An image as a stream starting at 0, and where its top left goes.
    fn image(&mut self, i: &Image, frames: i64) -> (String, (String, String)) {
        // No size given: the whole frame.
        let (w, h) = if i.w > 0.0 && i.h > 0.0 { (i.w, i.h) } else { (self.w as f64 / self.k, self.h as f64 / self.k) };
        let px = |v: f64| ((v * self.k).round() as i64).max(2);
        let mut f = vec![self.still(&i.source, 0), format!("trim=end_frame={frames}"), format!("scale={}:{}", px(w), px(h)), "setsar=1".to_owned(), "format=rgba".to_owned()];
        if i.opacity > 0.0 && i.opacity < 1.0 {
            f.push(format!("colorchannelmixer=aa={}", num(i.opacity)));
        }
        let out = self.label("i");
        self.chains.push(format!("{}[{out}]", f.join(",")));
        let at = |v: f64| num((v * self.k).round());
        (out, (at(i.x), at(i.y)))
    }

    /// The edit's sample that frame `at` starts on.
    fn sample_of(&self, at: i64) -> i64 {
        (self.rate.seconds(at) * self.sample_rate as f64).round() as i64
    }

    /// An audio clip's sound, whole: from 0, or `adelay`ed to its place when `place`. It ends
    /// in 32-bit float stereo at the edit's rate, at least as long as the clip, so a mix of them
    /// adds in float however the clips are grouped.
    fn audio_clip(&mut self, p: &Part, place: bool) -> Result<String, StudioError> {
        let (c, frames) = (p.clip, p.frames);
        let len = self.rate.seconds(frames);
        let mut f = vec![self.sound(c, len * c.speed)];
        f.extend(atempo(c.speed));
        f.push(format!("aresample={}", self.sample_rate));
        f.push(format!("aformat=sample_fmts=fltp:sample_rates={}:channel_layouts=stereo", self.sample_rate));
        f.push(format!("atrim=duration={}", num(len)));
        if c.volume_db.abs() > 0.01 {
            f.push(format!("volume={}dB", num(c.volume_db.clamp(-60.0, 24.0))));
        }
        let mut e = edits(&c.id, &c.effects)?;
        if let Some(r) = self.ready.get(&c.id) {
            e.ready = r.clone();
        }
        if let Some(af) = finish::audio_filter(&e, len) {
            f.push(af);
        }
        self.audio_end(f, p, place)
    }

    /// A clip's sound in two (0.9.2): for the edit's preview, its sound before its level, fades
    /// and leveller (the voice tools and its timeline volume applied), for the player to play
    /// those live; and, when it is heard in the mix, the sound `audio_clip` makes, from the same
    /// decode. Both whole, from 0, in 32-bit float stereo at the edit's rate.
    ///
    /// A clip in the mix with a loudness target is the exception (`leveled`): ffmpeg's leveller
    /// follows the sound as it goes, which no one level in the player matches (measured against
    /// an export: up to 1.6 dB apart, 5 dB inside a fade). Its stem is its sound after its level,
    /// fades and leveller, as the mix has it, so the player plays it exactly as rendered while its
    /// target stands.
    fn audio_clip_stem(&mut self, p: &Part) -> Result<(String, Option<String>), StudioError> {
        let (c, frames) = (p.clip, p.frames);
        let len = self.rate.seconds(frames);
        let mut f = vec![self.sound(c, len * c.speed)];
        f.extend(atempo(c.speed));
        f.push(format!("aresample={}", self.sample_rate));
        f.push(format!("aformat=sample_fmts=fltp:sample_rates={}:channel_layouts=stereo", self.sample_rate));
        f.push(format!("atrim=duration={}", num(len)));
        if c.volume_db.abs() > 0.01 {
            f.push(format!("volume={}dB", num(c.volume_db.clamp(-60.0, 24.0))));
        }
        let mut e = edits(&c.id, &c.effects)?;
        if let Some(r) = self.ready.get(&c.id) {
            e.ready = r.clone();
        }
        f.extend(crate::effects::audio::filter(&e.audio, e.ready.noise_floor));
        let stem_end = [format!("aformat=sample_fmts=fltp:sample_rates={}:channel_layouts=stereo", self.sample_rate), format!("apad=whole_dur={}", num(len))];
        let stem = self.label("s");
        if !p.in_mix {
            f.extend(stem_end);
            self.chains.push(format!("{}[{stem}]", f.join(",")));
            return Ok((stem, None));
        }
        let (pre, rest) = (self.label("p"), self.label("q"));
        let leveled = e.loudness.is_some();
        if leveled {
            f.extend(finish::level_filter(&e, len));
        }
        f.push("asplit=2".to_owned());
        self.chains.push(format!("{}[{pre}][{rest}]", f.join(",")));
        self.chains.push(format!("[{pre}]{}[{stem}]", stem_end.join(",")));
        let mut g = vec![format!("[{rest}]anull")];
        if !leveled {
            g.extend(finish::level_filter(&e, len));
        }
        let mix = self.audio_end(g, p, false)?;
        Ok((stem, Some(mix)))
    }

    /// The end of a clip's sound for the mix: the dissolves' fades, the edit's rate, padded to
    /// its length, and `adelay`ed to its place when `place`.
    fn audio_end(&mut self, mut f: Vec<String>, p: &Part, place: bool) -> Result<String, StudioError> {
        let (frames, fade_in, fade_out) = (p.frames, p.fade_in, p.fade_out);
        let len = self.rate.seconds(frames);
        if fade_in > 0.0 {
            f.push(format!("afade=t=in:st=0:d={}", num(fade_in)));
        }
        if fade_out > 0.0 {
            f.push(format!("afade=t=out:st={}:d={}", num((len - fade_out).max(0.0)), num(fade_out)));
        }
        // Finish's loudness filter ends at 48 kHz: back to the edit's rate, which amix would
        // have done, and the raw sound added into the mix needs.
        f.push(format!("aformat=sample_fmts=fltp:sample_rates={}:channel_layouts=stereo", self.sample_rate));
        // A clip past the end of its file's sound (a recording whose sound stops before its
        // picture) gets no samples there: silence to its length, as amix has it, and a batch's
        // output that isn't empty (ffmpeg stops the whole batch on one that is).
        f.push(format!("apad=whole_dur={}", num(len)));
        let samples = self.sample_of(p.at);
        if place && samples > 0 {
            f.push(format!("adelay=delays={samples}S:all=1"));
        }
        let out = self.label("a");
        self.chains.push(format!("{}[{out}]", f.join(",")));
        Ok(out)
    }
}

/// An audio clip in the edit's sound: where it starts and how long it is, in frames, and its
/// fades in seconds.
struct Part<'t> {
    clip: &'t Clip,
    at: i64,
    frames: i64,
    fade_in: f64,
    fade_out: f64,
    /// Heard in the mix: false for a muted clip, or one on a muted track, which the preview's
    /// stems still carry (0.9.2), so unmuting it is heard at once.
    in_mix: bool,
    /// Its track's place in the edit, and the stem it goes in (`lanes`).
    track: usize,
    lane: usize,
}

/// Reelwright's transition names to xfade's: a dissolve is xfade's `fade` (xfade's own
/// `dissolve` is a grainy pixel dissolve).
fn xfade_name(kind: &str) -> &str {
    const XFADE: &[&str] = &[
        "fade", "wipeleft", "wiperight", "wipeup", "wipedown", "slideleft", "slideright", "slideup", "slidedown", "circlecrop", "rectcrop", "distance",
        "fadeblack", "fadewhite", "radial", "smoothleft", "smoothright", "smoothup", "smoothdown", "circleopen", "circleclose", "vertopen", "vertclose",
        "horzopen", "horzclose", "pixelize", "diagtl", "diagtr", "diagbl", "diagbr", "hlslice", "hrslice", "vuslice", "vdslice", "hblur", "fadegrays",
        "squeezeh", "squeezev", "zoomin",
    ];
    match kind {
        "dissolve" | "cross_dissolve" | "crossfade" => "fade",
        k if XFADE.contains(&k) => k,
        _ => "fade",
    }
}

fn missing(id: &str, source: &str) -> StudioError {
    StudioError::new("timeline", "A clip's file is missing", format!("Clip {id} plays {source}, which ffmpeg can't open."), "Put the file back, or take the clip out of the edit.")
}

fn failed(detail: String) -> StudioError {
    StudioError::new("render", "The edit could not be rendered", detail, "Check the edit and try again.")
}

/// The picture's size for a quality: the edit's own, or 960 pixels wide (even sizes).
pub fn size(t: &Timeline, quality: Quality) -> (u32, u32) {
    match quality {
        Quality::Final => (t.width & !1, t.height & !1),
        Quality::Preview if t.width > PREVIEW_WIDTH => (PREVIEW_WIDTH, (((PREVIEW_WIDTH as f64 * t.height as f64 / t.width as f64) / 2.0).round() as u32 * 2).max(2)),
        Quality::Preview => (t.width & !1, t.height & !1),
    }
}

/// The depth an edit is composed in: 10-bit when a master asks for it or a picture source is.
fn depth_of(t: &Timeline, quality: Quality, format: Format, media: &HashMap<String, Media>) -> Depth {
    let ten = t.tracks.iter().filter(|tr| tr.kind == TrackKind::Video && !tr.muted).flat_map(|tr| tr.items.iter()).any(|i| match i {
        Item::Clip(c) => media.get(&c.source).and_then(|m| m.pix_fmt.as_deref()).is_some_and(|p| p.contains("10") || p.contains("12") || p.contains("16")),
        _ => false,
    });
    depth(quality, format, ten)
}

/// A builder for frames `from..to` of the edit, and the edit's length in frames.
#[allow(clippy::too_many_arguments)]
fn builder<'a>(film: &'a Path, t: &Timeline, quality: Quality, format: Format, media: &'a HashMap<String, Media>, fonts: &'a Fonts, scratch: &'a Path, ready: &'a HashMap<String, Ready>, (from, to): (i64, i64), tag: String) -> Result<(Builder<'a>, i64), StudioError> {
    validate(t)?;
    let rate = t.rate();
    let total = rate.frames(t.duration());
    if total < 1 {
        return Err(StudioError::new("timeline", "The edit is empty", "There is nothing on the timeline to render.", "Add clips to the edit first."));
    }
    let (w, h) = size(t, quality);
    let b = Builder {
        film,
        scratch,
        rate,
        sample_rate: t.sample_rate,
        w,
        h,
        k: w as f64 / t.width as f64,
        depth: depth_of(t, quality, format, media),
        preview: quality == Quality::Preview,
        media,
        fonts,
        ready,
        from: from.clamp(0, total),
        to: to.clamp(0, total),
        tag,
        inputs: Vec::new(),
        chains: Vec::new(),
        files: Vec::new(),
        luts: HashMap::new(),
        labels: 0,
    };
    Ok((b, total))
}

/// `-x` or `+x` after a name in an expression, for any sign of x.
fn minus(x: f64) -> String {
    if x < 0.0 { format!("+{}", num(-x)) } else { format!("-{}", num(x)) }
}

/// The picture of frames `from..to` of the edit, as one ffmpeg's graph (ending in `[vout]`)
/// with the window's clips as its inputs. `media` holds what ffmpeg said about each source the
/// edit names (by its name in the edit); `scratch` is where LUTs and title text files go.
#[allow(clippy::too_many_arguments)]
pub fn video(film: &Path, t: &Timeline, quality: Quality, format: Format, media: &HashMap<String, Media>, fonts: &Fonts, scratch: &Path, window: (i64, i64)) -> Result<Graph, StudioError> {
    video_ready(film, t, quality, format, media, fonts, scratch, &HashMap::new(), window)
}

/// `video`, with what `finish::prepare` found for each clip (by its id): its LUT and vid.stab's
/// measurement of the camera's motion.
#[allow(clippy::too_many_arguments)]
pub fn video_ready(film: &Path, t: &Timeline, quality: Quality, format: Format, media: &HashMap<String, Media>, fonts: &Fonts, scratch: &Path, ready: &HashMap<String, Ready>, window: (i64, i64)) -> Result<Graph, StudioError> {
    let (mut b, total) = builder(film, t, quality, format, media, fonts, scratch, ready, window, format!("{}", window.0))?;
    let frames = b.to - b.from;
    if frames < 1 {
        return Err(failed(format!("Frames {}..{} are not in the edit's {total} frames.", window.0, window.1)));
    }
    let (w, h, pix) = (b.w, b.h, b.depth.pix);
    b.chains.push(format!("color=c=black:s={w}x{h}:r={},trim=end_frame={frames},format={pix}[base]", b.fps()));
    let mut picture = "base".to_owned();
    for track in t.tracks.iter().filter(|tr| !tr.muted && tr.kind == TrackKind::Video) {
        let mut items: Vec<&Item> = track.items.iter().filter(|i| !matches!(i, Item::Other(_))).collect();
        items.sort_by(|a, b| a.at().total_cmp(&b.at()));
        let mut i = 0;
        while i < items.len() {
            let item = items[i];
            i += 1;
            let at = b.f(item.at());
            let frames = b.f(item.end()) - at;
            if frames < 1 {
                continue;
            }
            match item {
                Item::Clip(c) if c.muted => {}
                Item::Clip(c) => {
                    let m = b.media(c)?;
                    if !m.video && !is_image(&c.source) {
                        continue;
                    }
                    // The clips after it that dissolve in from it make one run.
                    let mut run = vec![(c, at, frames)];
                    let mut end = at + frames;
                    while let Some(Item::Clip(next)) = items.get(i) {
                        let nat = b.f(next.at);
                        let nframes = b.f(next.at + next.duration()) - nat;
                        if next.muted || nframes < 1 || next.transition_in.is_none() || nat >= end || b.media(next).is_ok_and(|m| !m.video && !is_image(&next.source)) {
                            break;
                        }
                        run.push((next, nat, nframes));
                        end = nat + nframes;
                        i += 1;
                    }
                    // The run's clips inside this window (a window never cuts through a dissolve).
                    let members: Vec<(&Clip, i64, i64, i64)> = run.iter().filter_map(|&(c, at, frames)| b.piece(at, frames).map(|(at, skip, n)| (c, at, skip, n))).collect();
                    let Some(&(first, start, skip, n)) = members.first() else { continue };
                    let last = members[members.len() - 1];
                    // A transition with nothing before it to dissolve from fades in over what is beneath.
                    let fade = c.transition_in.as_ref().map(|t| b.f(t.duration).min(frames)).filter(|d| *d > 0 && std::ptr::eq(first, c));
                    let layer = if members.len() == 1 { b.video_clip(first, skip, n, fade, run.len() > 1)? } else { b.run(&members, fade)? };
                    picture = b.place(picture, layer, start, last.1 + last.3 - start, ("0".into(), "0".into()));
                }
                Item::Title(x) => {
                    let Some((start, skip, n)) = b.piece(at, frames) else { continue };
                    let layer = b.title(x, frames, skip, n);
                    let y = if x.anim == "slide" {
                        // Its slide keeps its times, counted from this window's start.
                        let s = b.rate.seconds(at - b.from);
                        let d = (0.4f64).min((b.rate.seconds(frames) / 2.0).max(0.01));
                        let e = b.rate.seconds(at + frames - b.from) - d;
                        format!("'H*0.04*(1-min(1,max(0,(t{})/{})))+H*0.04*min(1,max(0,(t{})/{}))'", minus(s), num(d), minus(e), num(d))
                    } else {
                        "0".into()
                    };
                    picture = b.place(picture, layer, start, n, ("0".into(), y));
                }
                Item::Image(x) => {
                    let Some((start, _, n)) = b.piece(at, frames) else { continue };
                    let (layer, xy) = b.image(x, n);
                    picture = b.place(picture, layer, start, n, xy);
                }
                Item::Other(_) => {}
            }
        }
    }
    b.chains.push(format!("[{picture}]format={pix}[vout]"));
    Ok(Graph { inputs: b.inputs, filter: b.chains.join(";\n"), files: b.files, frames, rate: b.rate, seconds: b.rate.seconds(total), width: w, height: h, pix_fmt: pix })
}

/// The audio clips the edit's sound mixes, in the order they are mixed; with `stems`, also the
/// muted ones (and those on muted tracks) whose file is there, for the preview's stems only.
fn sound_parts<'t>(b: &Builder, t: &'t Timeline, stems: bool) -> Result<Vec<Part<'t>>, StudioError> {
    let mut parts = Vec::new();
    for (ti, track) in t.tracks.iter().enumerate().filter(|(_, tr)| (stems || !tr.muted) && tr.kind == TrackKind::Audio) {
        let mut items: Vec<&Item> = track.items.iter().filter(|i| !matches!(i, Item::Other(_))).collect();
        items.sort_by(|a, b| a.at().total_cmp(&b.at()));
        let clips: Vec<&Clip> = items.iter().copied().filter_map(|i| if let Item::Clip(c) = i { Some(c) } else { None }).collect();
        for (k, c) in clips.iter().enumerate() {
            let in_mix = !c.muted && !track.muted;
            if !in_mix && !stems {
                continue;
            }
            let m = match b.media(c) {
                Ok(m) => m,
                // A muted clip's file isn't needed for the mix: without it, it has no stem.
                Err(_) if !in_mix => continue,
                Err(e) => return Err(e),
            };
            if !m.audio {
                continue;
            }
            let at = b.f(c.at);
            let frames = b.f(c.at + c.duration()) - at;
            if frames < 1 {
                continue;
            }
            // A dissolve on sound is a crossfade: this clip fades in over the overlap, and
            // the clip before fades out over it (from silence when they don't overlap).
            let overlap = |prev: Option<&&Clip>, next: &Clip| prev.map(|p| (b.f(p.at + p.duration()) - b.f(next.at)).max(0)).unwrap_or(0);
            let fade_in = c.transition_in.as_ref().map(|t| {
                let o = overlap(k.checked_sub(1).and_then(|j| clips.get(j)), c);
                if o > 0 { b.rate.seconds(o) } else { t.duration }
            });
            let fade_out = clips.get(k + 1).filter(|n| n.transition_in.is_some() && !n.muted).map(|n| overlap(Some(c), n)).filter(|o| *o > 0).map(|o| b.rate.seconds(o));
            let len = b.rate.seconds(frames);
            parts.push(Part { clip: c, at, frames, fade_in: fade_in.unwrap_or(0.0).min(len), fade_out: fade_out.unwrap_or(0.0).min(len), in_mix, track: ti, lane: 0 });
        }
    }
    Ok(parts)
}

/// Puts each part in a stem: one per track, and another wherever clips on it overlap (a dissolve),
/// so the player can set each clip's level on its own. Returns each stem's track index.
fn lanes(parts: &mut [Part]) -> Vec<usize> {
    let mut lanes: Vec<(usize, i64)> = Vec::new();
    for p in parts.iter_mut() {
        let free = lanes.iter().position(|(tr, end)| *tr == p.track && *end <= p.at);
        p.lane = match free {
            Some(k) => k,
            None => {
                lanes.push((p.track, 0));
                lanes.len() - 1
            }
        };
        lanes[p.lane].1 = p.at + p.frames;
    }
    lanes.into_iter().map(|(tr, _)| tr).collect()
}

/// The edit's sound as one ffmpeg's graph, ending in `[aout]`: every audio clip `adelay`ed to
/// its place and `amix`ed over silence. That ffmpeg holds every clip's decoder until it ends
/// (about 3.4 MB a clip), so a render mixes `sound_batches` instead: this is the mix they make.
#[cfg(test)]
pub fn sound(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path) -> Result<Graph, StudioError> {
    sound_ready(film, t, media, scratch, &HashMap::new())
}

/// `sound`, with what `finish::prepare` found for each clip (by its id): its noise floor.
#[cfg(test)]
pub fn sound_ready(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path, ready: &HashMap<String, Ready>) -> Result<Graph, StudioError> {
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let (mut b, total) = builder(film, t, Quality::Preview, Format::H264, media, &fonts, scratch, ready, (0, i64::MAX), "sound".into())?;
    let mut sounds = Vec::new();
    for p in &sound_parts(&b, t, false)? {
        sounds.push(b.audio_clip(p, true)?);
    }
    let seconds = b.rate.seconds(total);
    let samples = (seconds * t.sample_rate as f64).round() as i64;
    let ins: String = sounds.iter().map(|s| format!("[{s}]")).collect();
    b.chains.push(format!(
        "anullsrc=r={}:cl=stereo,atrim=end_sample={samples}[silence];[silence]{ins}amix=inputs={}:duration=first:dropout_transition=0:normalize=0[aout]",
        t.sample_rate,
        sounds.len() + 1
    ));
    Ok(Graph { inputs: Vec::new(), filter: b.chains.join(";\n"), files: b.files, frames: total, rate: b.rate, seconds, width: b.w, height: b.h, pix_fmt: b.depth.pix })
}

/// Audio clips one ffmpeg of the sound pass reads: each holds its decoder until that ffmpeg
/// ends, about 3.4 MB, so a batch holds about 110 MB however long the edit.
const SOUND_BATCH: usize = 32;

/// Raw sound one batch's clips may come to: each is saved whole (32-bit float stereo) in the
/// scratch folder before it is added in, so this is the scratch a batch takes beside the mix.
/// 1 GiB is about 46 minutes at 48 kHz; a clip longer than that is a batch of its own.
const SOUND_BATCH_BYTES: u64 = 1 << 30;

/// Where clips of these lengths (in samples) are cut into batches, in order: at most
/// `SOUND_BATCH` clips and `SOUND_BATCH_BYTES` of raw sound each, or one clip.
fn sound_batch_spans(lengths: &[i64]) -> Vec<std::ops::Range<usize>> {
    let mut spans = Vec::new();
    let (mut start, mut bytes) = (0, 0u64);
    for (i, n) in lengths.iter().enumerate() {
        let b = n.max(&0).unsigned_abs() * 8;
        if i > start && (i - start == SOUND_BATCH || bytes + b > SOUND_BATCH_BYTES) {
            spans.push(start..i);
            (start, bytes) = (i, 0);
        }
        bytes += b;
    }
    if start < lengths.len() {
        spans.push(start..lengths.len());
    }
    spans
}

/// One ffmpeg of the sound pass: its graph, with an output per audio clip (whole, from 0).
pub struct SoundBatch {
    pub filter: String,
    /// Each output's label and the edit's sample it starts on, in the order they are added.
    pub outputs: Vec<(String, i64)>,
    /// The preview's stems (0.9.2): each clip's sound before its level, its label, the edit's
    /// sample it starts on, and its place in `Sound::clips`.
    pub stems: Vec<(String, i64, usize)>,
}

/// The edit's sound in batches of audio clips, and its length in samples.
pub struct Sound {
    pub batches: Vec<SoundBatch>,
    pub samples: i64,
    /// The edit's sample rate.
    pub rate: u32,
    /// The preview's stems: each one's track (an index into the edit's tracks). Empty for a final.
    pub lanes: Vec<usize>,
    /// What the player needs about each clip in the stems.
    pub clips: Vec<StemClip>,
}

/// An audio clip in the preview's stems, as the preview was made (0.9.2): the player plays its
/// stem at the level its settings give now, so a change to them is heard without a render.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StemClip {
    pub id: String,
    pub track: String,
    /// Its stem (an index into the preview's stems).
    pub lane: usize,
    /// Where it starts and how long it plays, in seconds, on whole frames as rendered.
    pub at: f64,
    pub len: f64,
    /// The dissolves' fades at its start and end, in seconds.
    pub xfade_in: f64,
    pub xfade_out: f64,
    /// The timeline volume already in its stem (dB).
    pub volume_db: f64,
    /// It is in the preview's mix (not muted, nor on a muted track).
    pub in_mix: bool,
    /// Its stem is its sound after its level, fades and loudness target, as the mix has it (a
    /// clip in the mix with a loudness target); else before them.
    #[serde(default)]
    pub leveled: bool,
    /// Its effects as rendered.
    pub effects: Map<String, Value>,
    /// The integrated loudness of its stem (LUFS), for a loudness target; none for silence.
    pub lufs: Option<f64>,
}

/// The edit's sound in batches of up to `SOUND_BATCH` audio clips and `SOUND_BATCH_BYTES` of
/// raw sound (`sound_batch_spans`). Each clip is made whole by one batch (so loudness and speed
/// filters see all of it), and added into the mix at its sample in the order amix adds them:
/// the same mix as one ffmpeg, to the sample, with what a batch holds in memory and on disk.
pub fn sound_batches(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path) -> Result<Sound, StudioError> {
    sound_batches_ready(film, t, media, scratch, &HashMap::new())
}

/// `sound_batches`, with what `finish::prepare` found for each clip (by its id): its noise floor.
pub fn sound_batches_ready(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path, ready: &HashMap<String, Ready>) -> Result<Sound, StudioError> {
    sound_pass(film, t, media, scratch, ready, false)
}

/// `sound_batches_ready`, with the preview's stems (0.9.2): every audio clip's sound before its
/// level, fades and leveller, muted ones too, in one stem per track (two where clips overlap).
pub fn sound_with_stems(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path, ready: &HashMap<String, Ready>) -> Result<Sound, StudioError> {
    sound_pass(film, t, media, scratch, ready, true)
}

fn sound_pass(film: &Path, t: &Timeline, media: &HashMap<String, Media>, scratch: &Path, ready: &HashMap<String, Ready>, stems: bool) -> Result<Sound, StudioError> {
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let (b, total) = builder(film, t, Quality::Preview, Format::H264, media, &fonts, scratch, ready, (0, i64::MAX), "sound".into())?;
    let mut parts = sound_parts(&b, t, stems)?;
    let lanes = if stems { lanes(&mut parts) } else { Vec::new() };
    let clips: Vec<StemClip> = if stems {
        parts
            .iter()
            .map(|p| StemClip {
                id: p.clip.id.clone(),
                track: t.tracks[p.track].id.clone(),
                lane: p.lane,
                at: b.rate.seconds(p.at),
                len: b.rate.seconds(p.frames),
                xfade_in: p.fade_in,
                xfade_out: p.fade_out,
                volume_db: p.clip.volume_db.clamp(-60.0, 24.0),
                in_mix: p.in_mix,
                leveled: p.in_mix && edits(&p.clip.id, &p.clip.effects).is_ok_and(|e| e.loudness.is_some()),
                effects: p.clip.effects.clone(),
                lufs: None,
            })
            .collect()
    } else {
        Vec::new()
    };
    let samples = (b.rate.seconds(total) * t.sample_rate as f64).round() as i64;
    let lengths: Vec<i64> = parts.iter().map(|p| b.sample_of(p.at + p.frames) - b.sample_of(p.at)).collect();
    let mut batches = Vec::new();
    for (k, span) in sound_batch_spans(&lengths).into_iter().enumerate() {
        let (mut b, _) = builder(film, t, Quality::Preview, Format::H264, media, &fonts, scratch, ready, (0, i64::MAX), format!("sound-{k}"))?;
        let mut outputs = Vec::with_capacity(span.len());
        let mut stem_outs = Vec::new();
        for i in span {
            let p = &parts[i];
            if stems {
                let (stem, mix) = b.audio_clip_stem(p)?;
                stem_outs.push((stem, b.sample_of(p.at), i));
                if let Some(label) = mix {
                    outputs.push((label, b.sample_of(p.at)));
                }
            } else {
                let label = b.audio_clip(p, false)?;
                outputs.push((label, b.sample_of(p.at)));
            }
        }
        batches.push(SoundBatch { filter: b.chains.join(";\n"), outputs, stems: stem_outs });
    }
    Ok(Sound { batches, samples, rate: t.sample_rate, lanes, clips })
}

/// Bytes of one 4:2:0 picture.
fn frame_bytes(w: u32, h: u32, deep: bool) -> u64 {
    (w as u64 * h as u64 * 3 / 2) * if deep { 2 } else { 1 }
}

/// What one clip holds while its window renders, estimated: its decoder's reference frames and
/// frame threads and its chain's frames at the source's size, plus its layers at the canvas's.
fn clip_cost(m: Option<&Media>, (w, h): (u32, u32), deep: bool) -> u64 {
    let deep_source = m.and_then(|m| m.pix_fmt.as_deref()).is_some_and(|p| p.contains("10") || p.contains("12") || p.contains("16"));
    let (sw, sh) = m.filter(|m| m.width > 0 && m.height > 0).map(|m| (m.width, m.height)).unwrap_or((w, h));
    20 * frame_bytes(sw, sh, deep_source) + 4 * frame_bytes(w, h, deep) * 5 / 3
}

/// Where the picture is cut into windows, each its own ffmpeg: a window's clips stay under
/// `WINDOW_BYTES` by `clip_cost` and under `WINDOW_INPUTS` inputs, and no cut falls inside a
/// dissolve or a fade in. Titles, images and long clips may be cut through: their pieces show
/// the frames they would whole. Frames `from..to` of the edit, in order, covering all of it.
pub fn windows(t: &Timeline, media: &HashMap<String, Media>, quality: Quality, format: Format) -> Vec<(i64, i64)> {
    let rate = t.rate();
    let total = rate.frames(t.duration());
    let canvas = size(t, quality);
    let deep = depth_of(t, quality, format, media).pix.contains("10");
    // A title or picture is RGBA at the canvas's size, held from the window's start (its overlay
    // reads its first frame), plus its filters' own state: measured on ffmpeg 9.0.2 about 40 MB a
    // 1080p title and 18 MB at the preview's size. Counted half again, for a margin: two windows
    // and the encoder stay under 2 GB at 1080p even when a window is all titles.
    let layer = 6 * u64::from(canvas.0) * u64::from(canvas.1) * 4 + (12 << 20);
    // Each picture item: its frames, what it holds, its inputs; and where no cut may fall.
    let mut units: Vec<(i64, i64, u64, usize)> = Vec::new();
    let mut zones: Vec<(i64, i64)> = Vec::new();
    for track in t.tracks.iter().filter(|tr| !tr.muted && tr.kind == TrackKind::Video) {
        let mut items: Vec<&Item> = track.items.iter().filter(|i| !matches!(i, Item::Other(_))).collect();
        items.sort_by(|a, b| a.at().total_cmp(&b.at()));
        let mut prev_end: Option<i64> = None;
        for item in items {
            let at = rate.frames(item.at());
            let end = rate.frames(item.end());
            if end <= at {
                continue;
            }
            match item {
                Item::Clip(c) => {
                    let m = media.get(&c.source);
                    if c.muted || !(m.is_some_and(|m| m.video) || is_image(&c.source)) {
                        continue;
                    }
                    if let Some(tr) = &c.transition_in {
                        let d = rate.frames(tr.duration).max(1);
                        zones.push(match prev_end {
                            Some(p) if p > at => (at, p),
                            _ => (at, at + d),
                        });
                    }
                    let image = is_image(&c.source);
                    units.push((at, end, if image { layer } else { clip_cost(m, canvas, deep) }, usize::from(!image)));
                    prev_end = Some(end);
                }
                Item::Title(_) | Item::Image(_) => units.push((at, end, layer, 0)),
                Item::Other(_) => {}
            }
        }
    }
    units.sort_by_key(|u| u.0);
    let mut out = Vec::new();
    let mut s = 0;
    while s < total {
        let active = units.iter().filter(|u| u.0 <= s && s < u.1);
        let (mut bytes, mut inputs) = active.fold((0u64, 0usize), |(b, n), u| (b + u.2, n + u.3));
        let mut cut = total;
        for u in units.iter().filter(|u| u.0 > s && u.0 < total) {
            if bytes + u.2 > WINDOW_BYTES || inputs + u.3 > WINDOW_INPUTS {
                cut = u.0;
                break;
            }
            bytes += u.2;
            inputs += u.3;
        }
        // Not inside a dissolve or a fade in: back to where it starts, or past it when that
        // would leave this window empty.
        for _ in 0..zones.len() + 1 {
            match zones.iter().find(|z| z.0 < cut && cut < z.1) {
                Some(z) => cut = if z.0 > s { z.0 } else { z.1 },
                None => break,
            }
        }
        let cut = cut.clamp(s + 1, total);
        out.push((s, cut));
        s = cut;
    }
    out
}

/// One window's ffmpeg: its clips as inputs, its graph read from `script`, its frames raw on
/// standard output (one frame queued for the pipe, not ffmpeg's default eight: 200 MB at 4K).
pub fn window_arguments(g: &Graph, script: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostats", "-loglevel", "error"].map(String::from).to_vec();
    for i in &g.inputs {
        a.extend(i.iter().cloned());
    }
    a.extend(["-/filter_complex".into(), script.to_string_lossy().into_owned(), "-map".into(), "[vout]".into(), "-fps_mode".into(), "passthrough".into()]);
    a.extend(["-frames:v".into(), g.frames.to_string(), "-thread_queue_size".into(), "1".into(), "-f".into(), "rawvideo".into(), "pipe:1".into()]);
    a
}

/// A sound ffmpeg: its graph read from `script`, each output label saved as raw 32-bit float
/// stereo to its file.
pub fn sound_arguments(script: &Path, outputs: &[(&str, &Path)]) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-y", "-nostats", "-loglevel", "error", "-/filter_complex"].map(String::from).to_vec();
    a.push(script.to_string_lossy().into_owned());
    for (label, file) in outputs {
        a.extend(["-map".into(), format!("[{label}]"), "-c:a".into(), "pcm_f32le".into(), "-f".into(), "f32le".into(), file.to_string_lossy().into_owned()]);
    }
    a
}

/// Adds a clip's sound (raw 32-bit float stereo in `clip`) into the mix in `mix` from sample
/// `at`, up to the mix's `samples`: one float addition a sample, as amix makes it.
fn add_into(mix: &mut std::fs::File, samples: i64, clip: &Path, at: i64) -> std::io::Result<()> {
    const BLOCK: usize = 1 << 20;
    let mut src = std::fs::File::open(clip)?;
    let (mut a, mut m) = (vec![0u8; BLOCK], vec![0u8; BLOCK]);
    let (mut pos, end) = (at.max(0) as u64 * 8, samples.max(0) as u64 * 8);
    while pos < end {
        let want = ((end - pos) as usize).min(BLOCK);
        let mut n = 0;
        while n < want {
            match src.read(&mut a[n..want]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let got = n / 8 * 8;
        if got == 0 {
            break;
        }
        mix.seek(SeekFrom::Start(pos))?;
        mix.read_exact(&mut m[..got])?;
        for (x, y) in m[..got].as_chunks_mut::<4>().0.iter_mut().zip(a[..got].as_chunks::<4>().0) {
            *x = (f32::from_le_bytes(*x) + f32::from_le_bytes(*y)).to_le_bytes();
        }
        mix.seek(SeekFrom::Start(pos))?;
        mix.write_all(&m[..got])?;
        pos += got as u64;
        if n < want {
            break;
        }
    }
    Ok(())
}

/// The scratch file of the preview's stem `k` (raw 32-bit float stereo, as long as the edit).
pub(crate) fn lane_file(scratch: &Path, k: usize) -> PathBuf {
    scratch.join(format!("lane-{k}.f32"))
}

/// The sound pass: silence as long as the edit in `out`, then each batch's ffmpeg (its graph in
/// `scripts`), its clips added in. With stems (`sound.lanes`), each clip's sound before its level
/// is added into its stem's file (`lane_file`) too; returns their loudness, by `sound.clips`.
pub(crate) fn mix_sound(ffmpeg: &Path, sound: &Sound, scripts: &[PathBuf], scratch: &Path, out: &Path) -> anyhow::Result<Vec<Option<f64>>> {
    let blank = |path: &Path| -> anyhow::Result<std::fs::File> {
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).context("making the sound file")?;
        f.set_len(sound.samples.max(0) as u64 * 8).context("making the sound file")?;
        Ok(f)
    };
    let mut mix = blank(out)?;
    let mut lanes = (0..sound.lanes.len()).map(|k| blank(&lane_file(scratch, k))).collect::<anyhow::Result<Vec<_>>>()?;
    let mut lufs = vec![None; sound.clips.len()];
    for (k, (batch, script)) in sound.batches.iter().zip(scripts).enumerate() {
        let files: Vec<PathBuf> = (0..batch.outputs.len()).map(|i| scratch.join(format!("sound-{k}-{i}.f32"))).collect();
        let stems: Vec<PathBuf> = (0..batch.stems.len()).map(|i| scratch.join(format!("stem-{k}-{i}.f32"))).collect();
        let mut outputs: Vec<(&str, &Path)> = batch.outputs.iter().zip(&files).map(|((label, _), f)| (label.as_str(), f.as_path())).collect();
        outputs.extend(batch.stems.iter().zip(&stems).map(|((label, _, _), f)| (label.as_str(), f.as_path())));
        let said = finish::command(ffmpeg).args(sound_arguments(script, &outputs)).stdin(Stdio::null()).output().context("ffmpeg could not be started")?;
        if !said.status.success() {
            bail!("ffmpeg stopped on the sound: {}", last_said(&String::from_utf8_lossy(&said.stderr)));
        }
        for ((_, at), f) in batch.outputs.iter().zip(&files) {
            add_into(&mut mix, sound.samples, f, *at).context("mixing the sound")?;
            let _ = std::fs::remove_file(f);
        }
        for ((_, at, i), f) in batch.stems.iter().zip(&stems) {
            let c = &sound.clips[*i];
            lufs[*i] = loudness_of(f, (c.len * sound.rate as f64).round() as u64, sound.rate).context("measuring a clip's loudness")?;
            add_into(&mut lanes[c.lane], sound.samples, f, *at).context("making the preview's stems")?;
            let _ = std::fs::remove_file(f);
        }
    }
    Ok(lufs)
}

/// The integrated loudness of the first `samples` of raw 32-bit float stereo in `path`.
fn loudness_of(path: &Path, samples: u64, rate: u32) -> std::io::Result<Option<f64>> {
    let mut m = crate::effects::audio::Loudness::new(rate);
    let mut f = std::fs::File::open(path)?.take(samples * 8);
    let mut buf = vec![0u8; 1 << 20];
    let mut held = 0;
    loop {
        let n = f.read(&mut buf[held..])?;
        if n == 0 {
            break;
        }
        let have = held + n;
        let whole = have / 8 * 8;
        m.push_raw(&buf[..whole]);
        buf.copy_within(whole..have, 0);
        held = have - whole;
    }
    Ok(m.integrated())
}

/// The encoder's command line: the windows' raw frames on standard input (`g` is any window, for
/// the picture's size, depth and rate) and the raw sound from `sound`, encoded like Finish.
pub fn arguments(g: &Graph, quality: Quality, format: Format, sample_rate: u32, sound: &Path, output: &Path) -> Vec<String> {
    arguments_on(g, quality, format, sample_rate, sound, output, false)
}

/// The encoder a render's picture would use on the graphics card (0.8.0), or None for the
/// processor: a preview on the card whenever it can (it's a scratch file); a final only when
/// the user asked (`gpu`, Use the graphics card), and only for 4:2:0: H.264 from an 8-bit
/// picture, or HEVC, which the edit composes in 10-bit, as NVENC's Main 10 (p010). 10-bit
/// H.264, 4:2:2 and the masters stay on the processor.
pub fn card_encoder(g: &Graph, quality: Quality, format: Format, gpu: bool) -> Option<&'static str> {
    let card_keeps = matches!((format, g.pix_fmt), (Format::H264, "yuv420p") | (Format::Hevc10, "yuv420p10le"));
    match quality {
        Quality::Preview => Some("h264_nvenc"),
        Quality::Final if gpu && card_keeps && gpu::args(format, Some(g.pix_fmt)).is_some() => gpu::encoder(format),
        Quality::Final => None,
    }
}

/// `arguments`, with the picture encoded on the graphics card when `card` (see `card_encoder`).
pub fn arguments_on(g: &Graph, quality: Quality, format: Format, sample_rate: u32, sound: &Path, output: &Path, card: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-y", "-nostats", "-progress", "pipe:1"].map(String::from).to_vec();
    a.extend(["-f".into(), "rawvideo".into(), "-pixel_format".into(), g.pix_fmt.into(), "-video_size".into(), format!("{}x{}", g.width, g.height)]);
    a.extend(["-framerate".into(), format!("{}/{}", g.rate.num, g.rate.den), "-i".into(), "pipe:0".into()]);
    a.extend(["-f".into(), "f32le".into(), "-sample_rate".into(), sample_rate.to_string(), "-ch_layout".into(), "stereo".into(), "-i".into(), sound.to_string_lossy().into_owned()]);
    a.extend(["-map", "0:v", "-map", "1:a"].map(String::from));
    match quality {
        Quality::Preview if card => {
            // As the player's preview copies are made on the card (playable.rs).
            a.extend(["-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "23", "-b:v", "0", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"].map(String::from));
        }
        Quality::Preview => {
            a.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"].map(String::from));
        }
        Quality::Final => {
            let on_card = if card { gpu::args(format, Some(g.pix_fmt)) } else { None };
            a.extend(on_card.unwrap_or_else(|| format.video_args(Some(g.pix_fmt))));
            if format.master() {
                a.extend(["-c:a".into(), "pcm_s24le".into()]);
            } else {
                a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "320k".into()]);
            }
        }
    }
    a.extend(["-ar".into(), sample_rate.to_string(), "-t".into(), num(g.seconds), "-movflags".into(), "+faststart".into(), output.to_string_lossy().into_owned()]);
    a
}

/// Where a render goes, film-relative: previews in `edit/previews/` (named by the edit's
/// revision, so an unchanged edit isn't rendered twice), finals as the next `out/timeline-N`.
pub fn output_for(film: &Path, t: &Timeline, quality: Quality, format: Format) -> Result<String, StudioError> {
    match quality {
        Quality::Preview => {
            // The edit, and each LUT file a clip uses as it is now: a LUT changed under the same
            // name makes a new preview.
            let mut key = super::to_bytes(t)?;
            for c in t.tracks.iter().flat_map(|tr| tr.items.iter()).filter_map(|i| if let Item::Clip(c) = i { Some(c) } else { None }) {
                if let Some(lut) = edits(&c.id, &c.effects).ok().and_then(|e| e.color.lut) {
                    let meta = std::fs::metadata(film.join(&lut)).ok();
                    let mtime = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                    key.extend(format!("\n{lut}|{}|{mtime}", meta.map(|m| m.len()).unwrap_or(0)).as_bytes());
                }
            }
            // Its bytes, as before 0.8.2 (revision_of now hashes what an edit says): preview names stay.
            let rev = super::digest(&key);
            Ok(format!("edit/previews/preview-{}.mp4", &rev[..16]))
        }
        Quality::Final => {
            let ext = format.extension();
            Ok((1..).map(|n| format!("out/timeline-{n}.{ext}")).find(|p| !film.join(p).exists()).expect("a free name"))
        }
    }
}

/// Render the edit. Calls `progress` with 0..=100; returns the output, film-relative.
pub fn render(ffmpeg: &Path, film: &Path, t: &Timeline, quality: Quality, format: Format, progress: impl FnMut(u8)) -> Result<String, StudioError> {
    render_on(ffmpeg, film, t, quality, format, false, progress)
}

/// `render`, saving a final on the graphics card when `gpu` (Use the graphics card) and the card
/// can keep the picture (`card_encoder`). Previews use the card whenever it works.
pub fn render_on(ffmpeg: &Path, film: &Path, t: &Timeline, quality: Quality, format: Format, gpu: bool, progress: impl FnMut(u8)) -> Result<String, StudioError> {
    let scratch = tempfile::tempdir().map_err(|e| StudioError::io("Making a scratch folder", &e))?;
    render_in(scratch.path(), ffmpeg, film, t, quality, format, gpu, progress)
}

/// `render_on`, with the graphs, sound, title text and LUT files written to `scratch`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_in(scratch: &Path, ffmpeg: &Path, film: &Path, t: &Timeline, quality: Quality, format: Format, gpu: bool, progress: impl FnMut(u8)) -> Result<String, StudioError> {
    render_windows(scratch, ffmpeg, film, t, quality, format, gpu, None, progress)
}

/// What each clip's 0.8.0 effects need before the render, as a Finish save prepares them
/// (`finish::prepare`): its LUT found in the film, its noise floor measured for Clean up, the
/// camera's motion measured for stabilizing (kept in `work/.stabilize`, so measured once).
/// By clip id; `progress` hears 0..=30 while it runs.
///
/// The motion is measured on the frames the clip's pieces read (`clip_input`): a stabilized
/// clip is read from its in point in every window (`from_in_point`), so its one measurement,
/// of the whole clip, is every piece's, frame for frame, however the windows cut it.
fn prepare_clips(ffmpeg: &Path, film: &Path, t: &Timeline, media: &HashMap<String, Media>, progress: &mut impl FnMut(u8)) -> Result<HashMap<String, Ready>, StudioError> {
    let rate = t.rate();
    let mut todo = Vec::new();
    for track in t.tracks.iter().filter(|tr| !tr.muted) {
        for item in &track.items {
            if let Item::Clip(c) = item
                && !c.muted
                && !is_image(&c.source)
            {
                let mut e = edits(&c.id, &c.effects)?;
                // Only a picture the render shows is stabilized: one on a video track, with video.
                let frames = rate.frames(c.at + c.duration()) - rate.frames(c.at);
                if track.kind != TrackKind::Video || frames < 1 || !media.get(&c.source).is_some_and(|m| m.video) {
                    e.motion.stabilize = 0.0;
                }
                if needs_prepare(&e) {
                    todo.push((c, e, frames));
                }
            }
        }
    }
    let n = todo.len() as u32;
    let mut probes: HashMap<String, finish::Probe> = HashMap::new();
    let mut ready = HashMap::new();
    for (i, (c, mut e, frames)) in todo.into_iter().enumerate() {
        let input = source_path(film, &c.source);
        if !probes.contains_key(&c.source) {
            let p = finish::probe(ffmpeg, &input).map_err(|_| missing(&c.id, &c.source))?;
            probes.insert(c.source.clone(), p);
        }
        e.start = Some(c.src_in);
        e.end = Some(c.out);
        // The whole clip as its first piece reads it: every piece's frames are the first of these.
        // A measurement runs alone; it decodes with a final's threads, so the preview and the
        // final share it (the threads are in its cache key).
        let (args, chain) = clip_input(film, media.get(&c.source), rate, c, 0, frames, true, false);
        let frames = finish::Frames::Input { args: &args, filter: &chain, seconds: rate.seconds(frames) * c.speed };
        finish::prepare_frames(ffmpeg, film, &input, &probes[&c.source], &mut e, frames, |pct| progress(((i as u32 * 100 + pct as u32) * 30 / (n * 100)) as u8)).map_err(|err| {
            StudioError::new("timeline", "A clip's effects couldn't be prepared", format!("Clip {}'s effects: {err}", c.id), "Fix that clip's effects, then try again.")
        })?;
        ready.insert(c.id.clone(), e.ready);
    }
    // Older measurements go only now, and never one this render is about to read.
    let used: Vec<PathBuf> = ready.values().filter_map(|r: &Ready| r.transforms.clone()).collect();
    finish::prune_motion(film, &used);
    Ok(ready)
}

/// What an ffmpeg that stopped said last.
fn last_said(said: &str) -> &str {
    said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail")
}

/// A window's ffmpeg and the read end of the pipe its frames come through; stopped if it is
/// dropped unfinished (a render that failed).
struct Window(std::process::Child, std::fs::File);

impl Window {
    fn start(ffmpeg: &Path, args: &[String]) -> anyhow::Result<Window> {
        let (frames, out) = frame_pipe().context("making a pipe for the picture")?;
        // The command, holding the pipe's write end, goes once ffmpeg has its own: the frames
        // end when ffmpeg does.
        let child = finish::command(ffmpeg).args(args).stdin(Stdio::null()).stdout(out).stderr(Stdio::piped()).spawn().context("ffmpeg could not be started")?;
        Ok(Window(child, frames))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// `render_in`, with the picture cut at the frames in `cuts` instead of where `windows` cuts it
/// (for tests: the app's renders go through `render_in`).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_cut(scratch: &Path, ffmpeg: &Path, film: &Path, t: &Timeline, quality: Quality, format: Format, cuts: Option<&[i64]>, progress: impl FnMut(u8)) -> Result<String, StudioError> {
    render_windows(scratch, ffmpeg, film, t, quality, format, false, cuts, progress)
}

#[cfg(test)]
thread_local! {
    /// Tests only: this thread's preview renders leave the stems out, as 0.9.1 made a preview,
    /// to time what the stems cost.
    pub(crate) static NO_STEMS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A preview render makes the stems (always, outside the tests).
fn stems_wanted() -> bool {
    #[cfg(test)]
    {
        if NO_STEMS.with(|c| c.get()) {
            return false;
        }
    }
    true
}

/// `render_in` (`gpu` as in `render_on`), cut at `cuts` when given (`render_cut`).
#[allow(clippy::too_many_arguments)]
fn render_windows(scratch: &Path, ffmpeg: &Path, film: &Path, t: &Timeline, quality: Quality, format: Format, gpu: bool, cuts: Option<&[i64]>, mut progress: impl FnMut(u8)) -> Result<String, StudioError> {
    validate(t)?;
    let rel = output_for(film, t, quality, format)?;
    let output = film.join(&rel);
    // With the stems (0.9.2), which every preview has.
    let preview = quality == Quality::Preview && stems_wanted();
    // A preview made before 0.9.2 has no stems: it is made again, once.
    if preview && output.is_file() && film.join(sound_for(&rel)).is_file() {
        progress(100);
        return Ok(rel);
    }
    let mut media = HashMap::new();
    if preview {
        // The preview's stems carry muted clips too (0.9.2): their files, where they are there.
        for track in t.tracks.iter().filter(|tr| tr.kind == TrackKind::Audio) {
            for item in &track.items {
                if let Item::Clip(c) = item
                    && (c.muted || track.muted)
                    && !media.contains_key(&c.source)
                    && !is_image(&c.source)
                    && let Some(m) = super::probe(ffmpeg, &source_path(film, &c.source))
                {
                    media.insert(c.source.clone(), m);
                }
            }
        }
    }
    for track in t.tracks.iter().filter(|tr| !tr.muted) {
        for item in &track.items {
            if let Item::Clip(c) = item
                && !c.muted
                && !media.contains_key(&c.source)
            {
                let path = source_path(film, &c.source);
                let m = if is_image(&c.source) && path.is_file() {
                    Some(Media { video: true, ..Default::default() })
                } else {
                    super::probe(ffmpeg, &path)
                };
                media.insert(c.source.clone(), m.ok_or_else(|| missing(&c.id, &c.source))?);
            }
            if let Item::Image(i) = item
                && !source_path(film, &i.source).is_file()
            {
                return Err(StudioError::new("timeline", "An image's file is missing", format!("Image {} shows {}, which isn't there.", i.id, i.source), "Put the file back, or take the image out of the edit."));
            }
        }
    }
    let spans = match cuts {
        Some(cuts) => {
            let total = t.rate().frames(t.duration());
            let mut at: Vec<i64> = cuts.iter().copied().filter(|c| *c > 0 && *c < total).collect();
            at.sort_unstable();
            at.dedup();
            at.insert(0, 0);
            at.push(total);
            at.windows(2).map(|w| (w[0], w[1])).collect()
        }
        None => windows(t, &media, quality, format),
    };
    // 0.8.0: each clip's LUT, noise floor and motion first, the first 30% of the progress when
    // any clip needs them.
    let ready = prepare_clips(ffmpeg, film, t, &media, &mut progress)?;
    let base: u32 = if ready.is_empty() { 0 } else { 30 };
    let fonts = Fonts::system();
    let sound = if preview { sound_with_stems(film, t, &media, scratch, &ready)? } else { sound_batches_ready(film, t, &media, scratch, &ready)? };
    let mut pictures = Vec::with_capacity(spans.len());
    for w in &spans {
        pictures.push(video_ready(film, t, quality, format, &media, &fonts, scratch, &ready, *w)?);
    }
    let write = |path: &Path, text: &str, what: &str| std::fs::write(path, text).map_err(|e| StudioError::io(what, &e));
    for g in &pictures {
        for (path, text) in &g.files {
            write(path, text, "Writing a title")?;
        }
    }
    let mut sound_scripts = Vec::with_capacity(sound.batches.len());
    for (k, batch) in sound.batches.iter().enumerate() {
        let script = scratch.join(format!("sound-{k}.txt"));
        write(&script, &batch.filter, "Writing the render's sound graph")?;
        sound_scripts.push(script);
    }
    let mut window_args = Vec::with_capacity(pictures.len());
    for (k, g) in pictures.iter().enumerate() {
        let script = scratch.join(format!("window-{k}.txt"));
        write(&script, &g.filter, "Writing the render's filter graph")?;
        window_args.push(window_arguments(g, &script));
    }
    let dir = output.parent().expect("an output folder");
    std::fs::create_dir_all(dir).map_err(|e| StudioError::io("Making the output folder", &e))?;
    if quality == Quality::Preview {
        // Earlier previews go (any the player still has open stay until next time).
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let part = dir.join(format!(".rendering-{}", output.file_name().unwrap().to_string_lossy()));
    // ffmpeg picks the muxer from the name, which still ends in its extension.
    let sound_file = scratch.join("sound.f32");
    let card = card_encoder(&pictures[0], quality, format, gpu).is_some_and(|enc| gpu::works(ffmpeg, enc));
    let seconds = pictures[0].seconds;
    let ffmpeg = ffmpeg.to_path_buf();
    let mut report = |pct: u8| progress((base + pct as u32 * (100 - base) / 100) as u8);
    let mut lufs = Vec::new();
    let stems = if preview { stem_files(t, &rel, &sound) } else { Vec::new() };
    let mut stems_job: Option<StemsJob> = None;
    let mut run = |card: bool| -> anyhow::Result<()> {
        let args = arguments_on(&pictures[0], quality, format, t.sample_rate, &sound_file, &part, card);
        let window_args = window_args.clone();
        // The first window starts with the sound, so its clips are open and decoding by the
        // time the encoder wants frames.
        let first = Window::start(&ffmpeg, &window_args[0])?;
        // A second go: the first one's stems stop before the sound pass writes theirs again.
        drop(stems_job.take());
        lufs = mix_sound(&ffmpeg, &sound, &sound_scripts, scratch, &sound_file)?;
        if preview {
            // The stems are encoded from here on, beside the picture, not after it.
            stems_job = Some(StemsJob::start(&ffmpeg, film, t.sample_rate, &stems, scratch));
        }
        // Then the encoder, and each window's frames into it, one window after another.
        let (frames, mut sink) = frame_pipe().context("making a pipe for the encoder")?;
        // As for a window: once the encoder has the read end, only it holds one, so a stopped
        // encoder fails the next write.
        let mut encoder = finish::command(&ffmpeg).args(&args).stdin(frames).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("ffmpeg could not be started")?;
        let mut err = encoder.stderr.take().context("no ffmpeg diagnostics")?;
        let tail = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        });
        let ff = ffmpeg.clone();
        let windows = std::thread::spawn(move || -> anyhow::Result<()> {
            let mut next = Some(first);
            let mut buf = vec![0u8; PIPE_BYTES as usize];
            for k in 0..window_args.len() {
                let mut w = next.take().expect("a started window");
                // The next window starts now: its clips open and decode while this one plays,
                // then it waits for its turn (its frames queued, so two windows' worth at most).
                if k + 1 < window_args.len() {
                    next = Some(Window::start(&ff, &window_args[k + 1])?);
                }
                let mut err = w.0.stderr.take().context("no ffmpeg diagnostics")?;
                let said = std::thread::spawn(move || {
                    let mut s = String::new();
                    let _ = err.read_to_string(&mut s);
                    s
                });
                loop {
                    match w.1.read(&mut buf) {
                        // A closed pipe reads as its end.
                        Ok(0) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
                        Ok(n) => sink.write_all(&buf[..n]).context("the encoder stopped taking frames")?,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e).context("reading a part of the picture"),
                    }
                }
                let said = said.join().unwrap_or_default();
                if !w.0.wait()?.success() {
                    bail!("ffmpeg stopped in part {} of {}: {}", k + 1, window_args.len(), last_said(&said));
                }
            }
            // The encoder's input closes here: it finishes.
            drop(sink);
            Ok(())
        });
        for line in BufReader::new(encoder.stdout.take().context("no ffmpeg progress")?).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")).and_then(|v| v.trim().parse::<f64>().ok()) {
                report(((us / 1e6 / seconds) * 100.0).clamp(0.0, 99.0) as u8);
            }
        }
        let status = encoder.wait()?;
        let said = tail.join().unwrap_or_default();
        let windows = windows.join().map_err(|_| anyhow::anyhow!("a render thread stopped"))?;
        if !status.success() {
            bail!("ffmpeg stopped: {}", last_said(&said));
        }
        windows
    };
    let mut done = run(card);
    if done.is_err() && card {
        // A render the graphics card couldn't make is made again on the processor, without a word.
        let _ = std::fs::remove_file(&part);
        done = run(false);
    }
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        // Its stems go with it (`StemsJob`'s drop).
        drop(stems_job);
        return Err(failed(e.to_string()));
    }
    std::fs::rename(&part, &output).map_err(|e| StudioError::io("Saving the render", &e))?;
    if preview {
        let mut clips = sound.clips.clone();
        for (c, l) in clips.iter_mut().zip(lufs) {
            c.lufs = l;
        }
        save_stems(film, t.sample_rate, &rel, scratch, stems, clips, stems_job);
    }
    progress(100);
    Ok(rel)
}

/// What the player needs to play an edit's preview with each clip's level live (0.9.2): the
/// stems beside the preview (`edit/previews/preview-<rev>.sound.json`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PreviewSound {
    pub sample_rate: u32,
    /// Each stem: its track's id and its file, film-relative. None when they couldn't be made:
    /// the player then plays the preview's own sound, as before.
    pub stems: Vec<Stem>,
    pub clips: Vec<StemClip>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Stem {
    pub track: String,
    pub file: String,
}

/// The preview's sound file (`PreviewSound`) for a preview, film-relative.
pub fn sound_for(preview: &str) -> String {
    format!("{}.sound.json", preview.strip_suffix(".mp4").unwrap_or(preview))
}

/// A preview's sound file, read: none for a preview made before 0.9.2, or one that can't be read.
/// Stems outside the preview's folder, or missing, are left out (the player then plays the
/// preview's own sound).
pub fn preview_sound(film: &Path, preview: &str) -> Option<PreviewSound> {
    let doc: PreviewSound = serde_json::from_slice(&std::fs::read(film.join(sound_for(preview))).ok()?).ok()?;
    let folder = Path::new(preview).parent()?;
    let fine = doc.stems.iter().all(|s| {
        let p = Path::new(&s.file);
        p.parent() == Some(folder) && p.components().all(|c| matches!(c, std::path::Component::Normal(_))) && film.join(p).is_file()
    });
    Some(if fine { doc } else { PreviewSound { stems: Vec::new(), clips: Vec::new(), ..doc } })
}

/// The preview's stems: each one's track and its file beside the preview, film-relative.
fn stem_files(t: &Timeline, rel: &str, sound: &Sound) -> Vec<Stem> {
    let base = rel.strip_suffix(".mp4").unwrap_or(rel);
    sound.lanes.iter().enumerate().map(|(k, tr)| Stem { track: t.tracks[*tr].id.clone(), file: format!("{base}-s{k}.m4a") }).collect()
}

/// The preview's stems being encoded from the sound pass's (`lane_file`) beside the preview, one
/// ffmpeg a stem, while the picture is made: encoded after it, one after another, they made a
/// preview take almost twice as long (measured: 150 s of five clips over music, 5.3 s to 9.9 s).
/// Dropped before `finish` says they were made (a render that failed, or is made again), its
/// ffmpegs are stopped and what they wrote is removed.
struct StemsJob {
    jobs: Vec<std::process::Child>,
    files: Vec<PathBuf>,
    made: bool,
}

impl StemsJob {
    fn start(ffmpeg: &Path, film: &Path, sample_rate: u32, stems: &[Stem], scratch: &Path) -> StemsJob {
        let mut job = StemsJob { jobs: Vec::new(), files: stems.iter().map(|s| film.join(&s.file)).collect(), made: false };
        for (k, file) in job.files.iter().enumerate() {
            let mut c = finish::command(ffmpeg);
            c.args(["-hide_banner", "-y", "-nostats", "-loglevel", "error", "-f", "f32le", "-sample_rate"]).arg(sample_rate.to_string()).args(["-ch_layout", "stereo", "-i"]).arg(lane_file(scratch, k));
            c.args(["-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"]).arg(file);
            match c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                Ok(child) => job.jobs.push(child),
                // One that can't start: none of them counts (`finish`).
                Err(_) => break,
            }
        }
        job
    }

    /// Waits for every stem: true when all of them were made.
    fn finish(mut self) -> bool {
        let mut made = self.jobs.len() == self.files.len();
        for c in &mut self.jobs {
            made &= c.wait().is_ok_and(|s| s.success());
        }
        self.made = made;
        made
    }
}

impl Drop for StemsJob {
    fn drop(&mut self) {
        for c in &mut self.jobs {
            if matches!(c.try_wait(), Ok(None)) {
                let _ = c.kill();
            }
            let _ = c.wait();
        }
        if !self.made {
            for f in &self.files {
                let _ = std::fs::remove_file(f);
            }
        }
    }
}

/// The preview's sound file, once its stems (`StemsJob`) are made. A stem that can't be made
/// leaves the preview as it was: its sound file then lists none.
fn save_stems(film: &Path, sample_rate: u32, rel: &str, scratch: &Path, stems: Vec<Stem>, clips: Vec<StemClip>, job: Option<StemsJob>) {
    let made = job.is_some_and(StemsJob::finish);
    for k in 0..stems.len() {
        let _ = std::fs::remove_file(lane_file(scratch, k));
    }
    let doc = if made { PreviewSound { sample_rate, stems, clips } } else { PreviewSound { sample_rate, stems: Vec::new(), clips: Vec::new() } };
    if let Ok(text) = serde_json::to_string(&doc) {
        let _ = std::fs::write(film.join(sound_for(rel)), text);
    }
}
