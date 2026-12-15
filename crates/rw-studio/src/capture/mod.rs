//! Video takes from a camera and the screen (0.9.0), like OBS Studio's recording.
//!
//! The window captures: the camera and microphone with `getUserMedia`, the screen or one window
//! with `getDisplayMedia` (WebView2's own picker), and the webview's `MediaRecorder` writes them
//! as fragmented MP4 (H.264 and AAC; Matroska or WebM where MP4 isn't offered) in pieces of about
//! a second. Each piece comes here ([`Takes::piece`]): it is added to the take's part file and fed
//! to an ffmpeg that makes the finished file as the take goes, with a constant frame rate, H.264
//! and AAC. At Stop ([`Takes::end`]) ffmpeg is told the take is over and finishes in about a
//! second; if that ffmpeg failed on the way, the part file is made into the MP4 then instead.
//!
//! A finished take is `assets/recordings/<camera|screen>-<when>.mp4` in the film: in the film's
//! media with its poster and transcript, and never copied twice. Mic-only clips stay rw-record's,
//! in `recordings/`. The part files are in `recordings/.takes/`, each with its settings beside it,
//! until the take is finished or cancelled. A take the app never finished (it closed or crashed
//! while the take recorded) is offered back the next time the film opens ([`Takes::cut_off`]) and
//! made into its MP4 as Stop would have ([`Takes::recover`]).
//!
//! [`place`] puts finished takes on the film's edit at the playhead, each on a new pair of
//! tracks; a camera recorded with the screen sits in a corner over it, in a box it can be moved
//! and resized from (`x`, `y`, `w`, `h` on the clip, docs/TIMELINE.md).

pub mod control;
pub mod place;
pub mod privacy;

pub use place::{Placed, place};

use crate::{
    StudioError,
    timeline::{self, Media, Rate},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, StudioError>;

/// Where finished takes go, from the film folder.
pub const TAKES_DIR: &str = "assets/recordings";
/// Where a take's part files are while it records, from the film folder.
pub const PARTS_DIR: &str = "recordings/.takes";
/// The most a take may hold of pieces ffmpeg hasn't read yet. Past it the live ffmpeg is let go
/// and Stop makes the file from the part file instead, so a slow computer never runs out of memory.
pub const BACKLOG_LIMIT: usize = 256 << 20;
/// The most one piece may be.
pub const PIECE_LIMIT: usize = 64 << 20;
/// How long Stop waits for a live ffmpeg that has stopped reading what it was sent.
pub const STALL: Duration = Duration::from_secs(30);

/// What a take records.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The camera, with the microphone.
    Camera,
    /// The whole screen or one window, with the computer's sound, the microphone, or both mixed.
    Screen,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::Camera => "camera",
            Source::Screen => "screen",
        }
    }
}

/// A take as the window starts it.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct Begin {
    pub source: Source,
    /// The recorder's type, as `MediaRecorder` reports it: `video/mp4;codecs=...`,
    /// `video/x-matroska;...` or `video/webm;...`.
    pub mime: String,
    /// The picture's size and rate when the take starts.
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// When the take started, in the window's words for a file name: `2026-12-09-140512`.
    pub stamp: String,
    /// What its sound is: `"mic"`, `"system"` (the computer's sound), `"both"` (mixed) or `"none"`.
    #[serde(default = "no_sound")]
    pub sound: String,
}

fn no_sound() -> String {
    "none".into()
}

/// A finished take.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Saved {
    pub source: Source,
    /// From the film folder, forward slashes: `assets/recordings/camera-2026-12-09-140512.mp4`.
    pub file: String,
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio: bool,
    pub bytes: u64,
    /// What its sound is, as [`Begin::sound`] said.
    pub sound: String,
    /// True when the live ffmpeg couldn't finish the file and it was made from the part file at Stop.
    pub remade: bool,
}

fn failed(title: &str, detail: impl Into<String>) -> StudioError {
    StudioError::new("capture", title, detail, "Record again. Takes you already saved are kept.")
}
fn io(what: &str) -> impl Fn(std::io::Error) -> StudioError + '_ {
    move |e| StudioError::io(what, &e)
}

/// ffmpeg's name for the recorder's container.
pub fn input_format(mime: &str) -> &'static str {
    if mime.trim().to_ascii_lowercase().starts_with("video/mp4") { "mp4" } else { "matroska" }
}

/// The frame rate a take is made at: the picture's own rate when it is a usual one (within half a
/// frame of 24, 25, 30, 50 or 60, or the NTSC 23.976, 29.97 and 59.94), else 30.
pub fn take_rate(fps: f64) -> Rate {
    const USUAL: [f64; 8] = [24.0, 25.0, 30.0, 50.0, 60.0, 24000.0 / 1001.0, 30000.0 / 1001.0, 60000.0 / 1001.0];
    if !fps.is_finite() {
        return Rate::of(30.0);
    }
    // Exact usual rates first, then the nearest within half a frame.
    let near = USUAL.iter().copied().find(|r| (r - fps).abs() < 0.01).or_else(|| USUAL[..5].iter().copied().find(|r| (r - fps).abs() <= 0.5));
    Rate::of(near.unwrap_or(30.0))
}

/// A picture size H.264 in 4:2:0 takes: even, at least 16, at most 8192 a side.
pub fn even_size(w: u32, h: u32) -> (u32, u32) {
    let fix = |v: u32| (v.clamp(16, 8192)) & !1;
    (fix(w), fix(h))
}

/// The ffmpeg that makes a take's MP4: from `input` (`pipe:0` while recording, or the part
/// file), at a constant `rate`, `size` (the picture fitted in, padded black if the window's size
/// changed), H.264 high profile 4:2:0 in TV range and BT.709, AAC 48 kHz, with both streams
/// starting at 0 (a picture that starts late holds its first frame; sound that starts late is
/// led by silence), and the index at the front.
pub fn conform_args(format: &str, input: &Path, rate: Rate, size: (u32, u32), out: &Path) -> Vec<OsString> {
    let (w, h) = size;
    let fps = format!("{}/{}", rate.num, rate.den);
    let gop = ((rate.num as f64 / rate.den as f64) * 2.0).round().max(1.0) as u32;
    let vf = format!(
        "fps={fps}:start_time=0,scale={w}:{h}:force_original_aspect_ratio=decrease:out_range=tv:out_color_matrix=bt709,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p"
    );
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |s: &str| a.push(s.into());
    for s in ["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-f", format, "-i"] {
        push(s);
    }
    a.push(input.as_os_str().to_owned());
    let mut more = |s: &str| a.push(s.into());
    for s in ["-map", "0:v:0", "-map", "0:a:0?", "-vf", &vf, "-fps_mode", "cfr", "-r", &fps] {
        more(s);
    }
    // libx264 on the CPU (about 80% of one core at 1080p30 in the spike). NVENC on a GPU that has it
    // is a follow-up, not in 0.9.0.
    for s in ["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-profile:v", "high", "-pix_fmt", "yuv420p", "-g", &gop.to_string()] {
        more(s);
    }
    for s in ["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"] {
        more(s);
    }
    for s in ["-af", "aresample=async=1:first_pts=0", "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-movflags", "+faststart", "-f", "mp4"] {
        more(s);
    }
    a.push(out.as_os_str().to_owned());
    a
}

/// The live ffmpeg of a take, and what feeds it.
struct Live {
    feed: Option<mpsc::Sender<Vec<u8>>>,
    child: Child,
    writer: Option<std::thread::JoinHandle<()>>,
    /// Bytes sent and not yet written to ffmpeg.
    backlog: Arc<AtomicUsize>,
    /// Set when writing to ffmpeg failed (it stopped reading, or ended).
    broken: Arc<AtomicBool>,
}

impl Live {
    fn stop(mut self) {
        self.feed.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
    }
}

/// One take recording now.
struct Take {
    id: String,
    film: PathBuf,
    begin: Begin,
    rate: Rate,
    size: (u32, u32),
    part_path: PathBuf,
    /// The pieces as they came; closed (None) before the file is removed or read again at Stop.
    part: Option<File>,
    /// The live ffmpeg's output, until it is moved into place.
    made: PathBuf,
    live: Option<Live>,
    bytes: u64,
    started: Instant,
    ffmpeg: PathBuf,
}

/// The takes recording now, by id, and the cut-off takes being recovered.
#[derive(Default)]
pub struct Takes {
    takes: Mutex<HashMap<String, Arc<Mutex<Take>>>>,
    next: AtomicUsize,
    recovering: Mutex<HashSet<String>>,
}

fn stamp_ok(stamp: &str) -> bool {
    !stamp.is_empty() && stamp.len() <= 32 && stamp.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// A take's source and stamp from its id, `take-<stamp>-<camera|screen>-<n>`; None for any other name.
fn parse_id(id: &str) -> Option<(Source, &str)> {
    let (rest, n) = id.strip_prefix("take-")?.rsplit_once('-')?;
    let (stamp, word) = rest.rsplit_once('-')?;
    let source = match word {
        "camera" => Source::Camera,
        "screen" => Source::Screen,
        _ => return None,
    };
    (stamp_ok(stamp) && !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit())).then_some((source, stamp))
}

/// A take's file in `recordings/.takes`: `part` (the pieces as they came), `json` (its [`Begin`]),
/// `mp4` (the live ffmpeg's), `recovered.mp4` (made by Recover), `kept` (a part file Reelwright
/// couldn't make into a video, and said where it is).
fn take_file(film: &Path, id: &str, ext: &str) -> PathBuf {
    film.join(PARTS_DIR).join(format!("{id}.{ext}"))
}

/// Remove a take's files in `recordings/.takes`, and the folder once nothing else is in it.
fn clear(film: &Path, id: &str) {
    for ext in ["part", "json", "mp4", "recovered.mp4"] {
        let _ = std::fs::remove_file(take_file(film, id, ext));
    }
    let _ = std::fs::remove_dir(film.join(PARTS_DIR));
}

/// True while some program has the file open: a take recording in this app, or in another copy of it.
fn in_use(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Shared with no one: refused while anyone else has the file open.
        matches!(OpenOptions::new().read(true).share_mode(0).open(path), Err(e) if e.raw_os_error() == Some(32))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// A take the app never finished: it closed or crashed while the take recorded, and the take's
/// part file is still in `recordings/.takes`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CutOff {
    /// For [`Takes::recover`].
    pub id: String,
    pub source: Source,
    /// When it started: `2026-12-09-140512`.
    pub stamp: String,
    /// How much was recorded.
    pub bytes: u64,
}

/// A take's file as it is now, for its card (the film's chat may have trimmed, replaced or removed it).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Look {
    pub file: String,
    pub exists: bool,
    pub bytes: u64,
    pub seconds: f64,
}

/// Look at a take's file again: only files in `assets/recordings/` are looked at.
pub fn look(film: &Path, ffmpeg: &Path, file: &str) -> Option<Look> {
    let name = file.strip_prefix(TAKES_DIR)?.strip_prefix('/')?;
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
        return None;
    }
    let path = film.join(TAKES_DIR).join(name);
    let Ok(meta) = std::fs::metadata(&path) else { return Some(Look { file: file.into(), exists: false, bytes: 0, seconds: 0.0 }) };
    let seconds = timeline::probe(ffmpeg, &path).map(|m| m.seconds).unwrap_or(0.0);
    Some(Look { file: file.into(), exists: true, bytes: meta.len(), seconds })
}

/// A take's file name in `assets/recordings/` that no file has yet: `camera-<stamp>.mp4`, then
/// `camera-<stamp>-2.mp4` and on.
pub fn free_name(film: &Path, source: Source, stamp: &str) -> String {
    let dir = film.join(TAKES_DIR);
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{}-{stamp}.mp4", source.word()) } else { format!("{}-{stamp}-{n}.mp4", source.word()) };
        if !dir.join(&name).exists() {
            return name;
        }
        n += 1;
    }
}

impl Takes {
    /// Start a take in `film`: its part file, and the ffmpeg that makes its MP4 as it goes.
    pub fn begin(&self, film: &Path, ffmpeg: &Path, begin: Begin) -> Result<String> {
        if !stamp_ok(&begin.stamp) {
            return Err(failed("The take could not start", "Its time stamp is not one Reelwright writes."));
        }
        if !matches!(begin.sound.as_str(), "mic" | "system" | "both" | "none") {
            return Err(failed("The take could not start", "Its sound is not one Reelwright knows."));
        }
        if !(begin.fps.is_finite() && begin.fps > 0.0) || begin.width == 0 || begin.height == 0 {
            return Err(failed("The take could not start", "The picture has no size or frame rate yet."));
        }
        std::fs::create_dir_all(film.join(PARTS_DIR)).map_err(io("Making the recordings folder"))?;
        let settings = serde_json::to_vec(&begin).map_err(|e| failed("The take could not start", e.to_string()))?;
        // A name no take in the film has: a cut-off take's files stay until it is recovered. The
        // name is claimed by making the take's settings file, which only one program can make
        // (create_new): two copies of the app starting a take in the same second each get a name
        // of their own. 0.9.0 looked for the files, then wrote them, so the copy that lost the race
        // to the part file removed the files of the one that won, its part file with them.
        let (id, mut claim) = loop {
            let n = self.next.fetch_add(1, Ordering::Relaxed) + 1;
            let id = format!("take-{}-{}-{n}", begin.stamp, begin.source.word());
            if ["part", "kept"].iter().any(|ext| take_file(film, &id, ext).exists()) {
                continue;
            }
            match OpenOptions::new().create_new(true).write(true).open(take_file(film, &id, "json")) {
                Ok(f) => break (id, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(StudioError::io("Starting the take's file", &e)),
            }
        };
        let part_path = take_file(film, &id, "part");
        let made = take_file(film, &id, "mp4");
        // Only what this take made goes if it can't start: never another take's files.
        let unclaim = || {
            let _ = std::fs::remove_file(take_file(film, &id, "json"));
            let _ = std::fs::remove_dir(film.join(PARTS_DIR));
        };
        // The take's settings first, so a take cut off by a crash can still be made into its video.
        if let Err(e) = claim.write_all(&settings).and_then(|()| claim.sync_all()) {
            drop(claim);
            unclaim();
            return Err(StudioError::io("Starting the take's file", &e));
        }
        drop(claim);
        let part = match OpenOptions::new().create_new(true).write(true).open(&part_path) {
            Ok(f) => f,
            Err(e) => {
                unclaim();
                return Err(StudioError::io("Starting the take's file", &e));
            }
        };
        let rate = take_rate(begin.fps);
        let size = even_size(begin.width, begin.height);
        let live = start_live(ffmpeg, input_format(&begin.mime), rate, size, &made).ok();
        let take = Take { id: id.clone(), film: film.to_path_buf(), begin, rate, size, part_path, part: Some(part), made, live, bytes: 0, started: Instant::now(), ffmpeg: ffmpeg.to_path_buf() };
        self.takes.lock().unwrap_or_else(|p| p.into_inner()).insert(id.clone(), Arc::new(Mutex::new(take)));
        Ok(id)
    }

    fn get(&self, id: &str) -> Result<Arc<Mutex<Take>>> {
        self.takes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| failed("That take has ended", "No take with that name is recording now."))
    }

    /// How many takes are recording (an update waits for them).
    pub fn running(&self) -> usize {
        self.takes.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// The next piece the recorder wrote: kept in the part file, and fed to the live ffmpeg.
    pub fn piece(&self, id: &str, bytes: &[u8]) -> Result<()> {
        if bytes.len() > PIECE_LIMIT {
            return Err(failed("The take stopped", "A piece of the recording was larger than Reelwright takes."));
        }
        let take = self.get(id)?;
        let mut t = take.lock().unwrap_or_else(|p| p.into_inner());
        let Some(part) = t.part.as_mut() else { return Err(failed("That take has ended", "No take with that name is recording now.")) };
        part.write_all(bytes).map_err(io("Saving the take"))?;
        t.bytes += bytes.len() as u64;
        let mut drop_live = false;
        if let Some(live) = t.live.as_mut() {
            let behind = live.backlog.load(Ordering::Acquire);
            if live.broken.load(Ordering::Acquire) || behind + bytes.len() > BACKLOG_LIMIT {
                drop_live = true;
            } else if let Some(feed) = &live.feed {
                live.backlog.fetch_add(bytes.len(), Ordering::AcqRel);
                if feed.send(bytes.to_vec()).is_err() {
                    drop_live = true;
                }
            }
        }
        if drop_live && let Some(live) = t.live.take() {
            live.stop();
            let _ = std::fs::remove_file(&t.made);
        }
        Ok(())
    }

    /// Stop the take and keep it: the finished MP4 in `assets/recordings/`.
    pub fn end(&self, id: &str) -> Result<Saved> {
        let take = self.takes.lock().unwrap_or_else(|p| p.into_inner()).remove(id).ok_or_else(|| failed("That take has ended", "No take with that name is recording now."))?;
        let mut t = take.lock().unwrap_or_else(|p| p.into_inner());
        // Held open until Stop is done with the take (shared, so ffmpeg still reads it): while it
        // is, the take is never offered as cut off, here or in another copy of the app (in_use).
        // Closed before its files are removed: Windows keeps a file that is still open (and its
        // folder) after it is removed.
        let mut held = t.part.take();
        if let Some(part) = held.as_mut() {
            part.flush().map_err(io("Saving the take"))?;
            let _ = part.sync_all();
        }
        if t.bytes == 0 {
            if let Some(live) = t.live.take() {
                live.stop();
            }
            drop(held);
            clear(&t.film, &t.id);
            return Err(failed("Nothing was recorded", "The recorder sent no picture before Stop."));
        }
        // The live ffmpeg first: told the take is over, it finishes the file. It gets as long as
        // the take was, and at least a minute, for all of it.
        let mut remade = true;
        if let Some(live) = t.live.take()
            && finish_live(live, t.started.elapsed().max(Duration::from_secs(60)), STALL)
            && good(&t.ffmpeg, &t.made)
        {
            remade = false;
        }
        if remade {
            let _ = std::fs::remove_file(&t.made);
            if let Some(said) = rebuild(&t.ffmpeg, &t.begin.mime, &t.part_path, t.rate, t.size, &t.made)? {
                return Err(not_made(&t.film, &t.id, &said, "The take could not be made into a video", "What was recorded couldn't be read as a video", "Record again. If it happens again, send a report from Help."));
            }
        }
        let saved = keep(&t.film, &t.ffmpeg, &t.begin, t.rate, t.size, &t.made, remade)?;
        drop(held);
        clear(&t.film, &t.id);
        Ok(saved)
    }

    /// The takes in `film` the app never finished (it closed or crashed while they recorded):
    /// each one's part file is still in `recordings/.takes`. A take recording now, in this app or
    /// another copy of it, isn't one, nor a take whose file couldn't be made into a video before
    /// (the user was told where it is).
    pub fn cut_off(&self, film: &Path) -> Vec<CutOff> {
        let running: HashSet<String> = self.takes.lock().unwrap_or_else(|p| p.into_inner()).keys().cloned().collect();
        let mut out: Vec<CutOff> = std::fs::read_dir(film.join(PARTS_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name.strip_suffix(".part")?;
                let (source, stamp) = parse_id(id)?;
                let bytes = e.metadata().ok()?.len();
                if running.contains(id) || take_file(film, id, "kept").exists() || in_use(&e.path()) {
                    return None;
                }
                // An empty part file nobody has open is a take cut off before its first piece:
                // nothing in it to recover, so its files go (0.9.0 left them for good). A take
                // starting now holds its part file open, here or in another copy of the app.
                if bytes == 0 {
                    clear(film, id);
                    return None;
                }
                Some(CutOff { id: id.to_owned(), source, stamp: stamp.to_owned(), bytes })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Make a cut-off take into the MP4 Stop would have made, from its part file, in
    /// `assets/recordings`. If ffmpeg can't read the part file, what the live ffmpeg finished when
    /// the app closed under it is kept instead; if neither can be, the part file stays where it is,
    /// the answer says where, and it isn't offered again.
    pub fn recover(&self, film: &Path, ffmpeg: &Path, id: &str) -> Result<Saved> {
        let Some((source, stamp)) = parse_id(id) else { return Err(StudioError::refused("That is not a recording Reelwright keeps.")) };
        let part = take_file(film, id, "part");
        let busy = || StudioError::new("capture", "That take is still recording", "Stop it first: Stop keeps it in Assets > recordings.", "Nothing to recover.");
        if self.takes.lock().unwrap_or_else(|p| p.into_inner()).contains_key(id) || in_use(&part) {
            return Err(busy());
        }
        if !self.recovering.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_owned()) {
            return Err(StudioError::new("capture", "That recording is being recovered", "Reelwright is already making it into a video.", "Wait for it to finish."));
        }
        let result = self.recover_now(film, ffmpeg, id, source, stamp, &part);
        self.recovering.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        result
    }

    fn recover_now(&self, film: &Path, ffmpeg: &Path, id: &str, source: Source, stamp: &str, part: &Path) -> Result<Saved> {
        const TITLE: &str = "The cut-off recording could not be made into a video";
        const FIX: &str = "Copy it somewhere else if you want to keep it. Reelwright won't ask about it again.";
        if !part.is_file() {
            return Err(StudioError::new("capture", "That recording is gone", "Its file is no longer in the film's recordings\\.takes folder.", "Nothing to recover."));
        }
        // Its settings as the take started, or else what ffmpeg reads in the part file.
        let begin = std::fs::read(take_file(film, id, "json")).ok().and_then(|b| serde_json::from_slice::<Begin>(&b).ok()).filter(|b| b.source == source && b.stamp == stamp).or_else(|| guess(ffmpeg, part, source, stamp));
        let Some(begin) = begin.filter(|b| b.width > 0 && b.height > 0 && b.fps.is_finite() && b.fps > 0.0) else {
            return Err(not_made(film, id, "", TITLE, "There's no picture in it", FIX));
        };
        let (rate, size) = (take_rate(begin.fps), even_size(begin.width, begin.height));
        let made = take_file(film, id, "recovered.mp4");
        let _ = std::fs::remove_file(&made);
        let made = match rebuild(ffmpeg, &begin.mime, part, rate, size, &made)? {
            None => made,
            Some(said) => {
                let live = take_file(film, id, "mp4");
                if !good(ffmpeg, &live) {
                    return Err(not_made(film, id, &said, TITLE, "It couldn't be read as a video", FIX));
                }
                live
            }
        };
        let saved = keep(film, ffmpeg, &begin, rate, size, &made, true)?;
        clear(film, id);
        Ok(saved)
    }

    /// Stop the take and keep nothing of it.
    pub fn cancel(&self, id: &str) -> Result<()> {
        let Some(take) = self.takes.lock().unwrap_or_else(|p| p.into_inner()).remove(id) else { return Ok(()) };
        let mut t = take.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(live) = t.live.take() {
            live.stop();
        }
        t.part = None;
        clear(&t.film, &t.id);
        Ok(())
    }
}

/// Make a take's MP4 at `out` from its part file, as Stop does when the live ffmpeg couldn't
/// finish it: None once ffmpeg made a file it can read, else ffmpeg's first words (and nothing at `out`).
fn rebuild(ffmpeg: &Path, mime: &str, part: &Path, rate: Rate, size: (u32, u32), out: &Path) -> Result<Option<String>> {
    let args = conform_args(input_format(mime), part, rate, size, out);
    let run = crate::finish::command(ffmpeg).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|_| crate::tools::ffmpeg_not_set_up())?;
    if run.status.success() && good(ffmpeg, out) {
        return Ok(None);
    }
    let _ = std::fs::remove_file(out);
    Ok(Some(String::from_utf8_lossy(&run.stderr).lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(160).collect()))
}

/// The error for a part file that couldn't be made into a video: it says where the recording is
/// kept, in plain words (0.9.0 named ffmpeg and showed its own error line; `said`, ffmpeg's words,
/// goes to the error's log line only), and the part file is marked so it isn't offered back as a
/// cut-off take.
fn not_made(film: &Path, id: &str, said: &str, title: &str, what: &str, fix: &str) -> StudioError {
    let _ = std::fs::write(take_file(film, id, "kept"), b"");
    let _ = std::fs::remove_file(take_file(film, id, "recovered.mp4"));
    if !said.is_empty() {
        eprintln!("capture: {id} could not be made into a video: {said}");
    }
    let part = format!("{}\\{id}.part", PARTS_DIR.replace('/', "\\"));
    StudioError::new("capture", title, format!("{what}. The recording is kept as {part} in the film folder."), fix)
}

/// What a part file with no settings beside it was, from ffmpeg's look at it.
fn guess(ffmpeg: &Path, part: &Path, source: Source, stamp: &str) -> Option<Begin> {
    let m = timeline::probe(ffmpeg, part)?;
    let mut head = [0u8; 8];
    let mp4 = std::io::Read::read_exact(&mut File::open(part).ok()?, &mut head).is_ok() && &head[4..8] == b"ftyp";
    let sound = match (m.audio, source) {
        (false, _) => "none",
        (true, Source::Camera) => "mic",
        (true, Source::Screen) => "system",
    };
    Some(Begin { source, mime: if mp4 { "video/mp4" } else { "video/x-matroska" }.into(), width: m.width, height: m.height, fps: m.fps.unwrap_or(30.0), stamp: stamp.into(), sound: sound.into() })
}

/// Move a made take into `assets/recordings` under a name no file has, and say what it is.
fn keep(film: &Path, ffmpeg: &Path, begin: &Begin, rate: Rate, size: (u32, u32), made: &Path, remade: bool) -> Result<Saved> {
    let dir = film.join(TAKES_DIR);
    std::fs::create_dir_all(&dir).map_err(io("Making the recordings folder"))?;
    let name = free_name(film, begin.source, &begin.stamp);
    let dest = dir.join(&name);
    std::fs::rename(made, &dest).map_err(io("Keeping the take"))?;
    let m = timeline::probe(ffmpeg, &dest).unwrap_or_default();
    let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    Ok(Saved {
        source: begin.source,
        file: format!("{TAKES_DIR}/{name}"),
        seconds: m.seconds,
        width: if m.width > 0 { m.width } else { size.0 },
        height: if m.height > 0 { m.height } else { size.1 },
        fps: m.fps.unwrap_or_else(|| rate.label()),
        audio: m.audio,
        bytes,
        sound: begin.sound.clone(),
        remade,
    })
}

/// Start the ffmpeg that makes the take's MP4 from the pieces as they come, with a thread that
/// writes them to it, so a piece never waits on ffmpeg.
fn start_live(ffmpeg: &Path, format: &str, rate: Rate, size: (u32, u32), out: &Path) -> std::io::Result<Live> {
    let args = conform_args(format, Path::new("pipe:0"), rate, size, out);
    // Its words aren't needed: a live file that fails its check is made again from the part file at Stop.
    let child = crate::finish::command(ffmpeg).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    feed(child)
}

/// The thread that writes the pieces to `child`'s input as they come.
fn feed(mut child: Child) -> std::io::Result<Live> {
    let mut stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
    let (feed, pieces) = mpsc::channel::<Vec<u8>>();
    let backlog = Arc::new(AtomicUsize::new(0));
    let broken = Arc::new(AtomicBool::new(false));
    let (b, k) = (Arc::clone(&backlog), Arc::clone(&broken));
    let writer = std::thread::Builder::new().name("take-ffmpeg-feed".into()).spawn(move || {
        for piece in pieces {
            let n = piece.len();
            if !k.load(Ordering::Acquire) && stdin.write_all(&piece).is_err() {
                k.store(true, Ordering::Release);
            }
            b.fetch_sub(n, Ordering::AcqRel);
        }
        // Dropping stdin tells ffmpeg the take is over.
        drop(stdin);
    })?;
    Ok(Live { feed: Some(feed), child, writer: Some(writer), backlog, broken })
}

/// Tell the live ffmpeg the take is over and wait for it to finish the file: true when it did.
/// It may still be reading what it was sent (up to [`BACKLOG_LIMIT`] when it fell behind); all of
/// it, reading and finishing, must be done within `limit`, and it must keep reading (some of what
/// it was sent read at least every `stall`). Otherwise it is stopped, and Stop makes the file from
/// the part file instead.
fn finish_live(mut live: Live, limit: Duration, stall: Duration) -> bool {
    let deadline = Instant::now() + limit;
    live.feed.take();
    let mut writer = live.writer.take();
    let (mut left, mut moved) = (live.backlog.load(Ordering::Acquire), Instant::now());
    while writer.as_ref().is_some_and(|w| !w.is_finished()) {
        let now = Instant::now();
        let behind = live.backlog.load(Ordering::Acquire);
        if behind != left {
            (left, moved) = (behind, now);
        }
        if now >= deadline || now.duration_since(moved) >= stall {
            // Stopped, ffmpeg's end of the pipe closes: the write waiting on it fails, and the writer
            // skips what is left. It is not waited for past a few seconds more.
            let _ = live.child.kill();
            let _ = live.child.wait();
            let gone = Instant::now() + Duration::from_secs(5);
            while writer.as_ref().is_some_and(|w| !w.is_finished()) && Instant::now() < gone {
                std::thread::sleep(Duration::from_millis(20));
            }
            if let Some(w) = writer.take().filter(|w| w.is_finished()) {
                let _ = w.join();
            }
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(w) = writer.take() {
        let _ = w.join();
    }
    loop {
        match live.child.try_wait() {
            Ok(Some(status)) => return status.success() && !live.broken.load(Ordering::Acquire),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = live.child.kill();
                let _ = live.child.wait();
                return false;
            }
        }
    }
}

/// A made take ffmpeg can read, with a picture and a length.
fn good(ffmpeg: &Path, made: &Path) -> bool {
    made.is_file() && timeline::probe(ffmpeg, made).is_some_and(|m: Media| m.video && m.seconds > 0.0)
}

#[cfg(test)]
mod tests;
