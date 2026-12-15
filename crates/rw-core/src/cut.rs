//! Interview edits for the film's chat (0.9.2): `rw timeline …`.
//!
//! The chat cuts a talking-head interview into `edit/timeline.json` (docs/TIMELINE.md, the same
//! file and format the Studio edits) with these tools instead of writing every number by hand:
//!
//! - `sentences`: the source's words as numbered sentences with times, from the asset index's
//!   transcript or a words file (Whisper's JSON is read as it is);
//! - `cut`: keep ranges (seconds, sentence numbers or text) become clips on a video track and its
//!   linked audio track, each end snapped on the waveform to the speaker's own pause (transcript
//!   times are often 100-300 ms off), the sound joined with a short room-tone crossfade;
//! - `joins`: every join in the edit's sound, checked for dead air and for a word cut in half;
//! - `look`: a LUT, a log conversion or any look value set on chosen clips (never baked);
//! - `short`: a portrait (4:5 by default) edit of a range of the edit, every clip in the one
//!   fixed crop window, written beside the edit and, with `--render`, rendered to `out/shorts/`.
//!
//! The file is read and written as JSON (`serde_json::Value`), so keys this module doesn't know
//! stay as they are. The Studio notices the write, keeps the edit before it for Undo, and the
//! film's chat history records what changed.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Component, Path, PathBuf},
    process::Command,
};

/// Seconds per envelope frame.
pub const HOP: f64 = 0.01;
/// How far a cut may move to find the speaker's pause (transcript times are 100-300 ms off).
pub const SEARCH: f64 = 0.4;
/// Room kept before the first word of a passage.
pub const LEAD: f64 = 0.08;
/// Room kept after the last word of a passage (at least the crossfade, so it fades in silence).
pub const TAIL: f64 = 0.12;
/// The longest quiet a join may leave between two passages.
pub const DEAD_AIR: f64 = 0.35;
/// The shortest quiet that counts as a pause between words (shorter dips are inside a word).
pub const MIN_GAP: f64 = 0.06;
/// Frames of room-tone crossfade at each join by default (2-4 is right for speech).
pub const CROSSFADE_FRAMES: u32 = 3;

/* ------------------------------------------------------------ the waveform */

/// The loudness of a sound, 10 ms at a time, and what counts as speech in it.
#[derive(Clone, Debug)]
pub struct Envelope {
    /// dBFS of each 10 ms frame.
    pub db: Vec<f32>,
    /// The room's own level (the 10th percentile).
    pub floor: f32,
    /// Frames at or above this are speech.
    pub speech: f32,
}

/// Where a cut was asked for and where it went.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Snap {
    pub asked: f64,
    pub at: f64,
    /// "pause": into the speaker's pause; "quietest": no pause near, the quietest 10 ms.
    pub how: &'static str,
    /// Quiet on the far side of the cut (before an in point, after an out point), in seconds:
    /// how much room tone a crossfade can borrow without reaching a word.
    pub room: f64,
}

impl Envelope {
    pub fn from_samples(samples: &[f32], rate: u32) -> Envelope {
        let hop = ((rate as f64 * HOP).round() as usize).max(1);
        let db: Vec<f32> = samples
            .chunks(hop)
            .map(|c| {
                let rms = (c.iter().map(|s| (*s as f64) * (*s as f64)).sum::<f64>() / c.len() as f64).sqrt();
                (20.0 * (rms + 1e-9).log10()) as f32
            })
            .collect();
        let mut sorted = db.clone();
        sorted.sort_by(f32::total_cmp);
        let pct = |p: f64| sorted.get(((sorted.len().saturating_sub(1)) as f64 * p) as usize).copied().unwrap_or(-120.0);
        let (floor, loud) = (pct(0.10), pct(0.95));
        // Speech sits well above the room: a third of the way up, between 6 and 15 dB over it.
        let speech = floor + ((loud - floor) * 0.35).clamp(6.0, 15.0);
        Envelope { db, floor, speech }
    }

    /// A WAV file (any PCM or float format, its channels mixed).
    pub fn from_wav(path: &Path) -> Result<Envelope> {
        let mut r = hound::WavReader::open(path).with_context(|| format!("read the sound in {}", path.display()))?;
        let spec = r.spec();
        let ch = spec.channels.max(1) as usize;
        let raw: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<std::result::Result<_, _>>()?,
            hound::SampleFormat::Int => {
                let scale = (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
                r.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<std::result::Result<_, _>>()?
            }
        };
        let mono: Vec<f32> = raw.chunks(ch).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect();
        Ok(Envelope::from_samples(&mono, spec.sample_rate))
    }

    pub fn seconds(&self) -> f64 {
        self.db.len() as f64 * HOP
    }
    fn index(&self, t: f64) -> isize {
        (t / HOP).floor() as isize
    }
    fn quiet(&self, i: isize) -> bool {
        // Before the start and after the end there is nothing: quiet.
        i < 0 || i as usize >= self.db.len() || self.db[i as usize] < self.speech
    }
    /// Whether there is speech within 20 ms after `t` (`after`) or before it.
    pub fn speech_at(&self, t: f64, after: bool) -> bool {
        let i = self.index(t + 1e-9);
        let frames: [isize; 2] = if after { [i, i + 1] } else { [i - 1, i - 2] };
        frames.iter().any(|f| *f >= 0 && (*f as usize) < self.db.len() && !self.quiet(*f))
    }
    /// Quiet seconds running back from `t` to the last speech (at most `max`).
    pub fn quiet_before(&self, t: f64, max: f64) -> f64 {
        let mut i = self.index(t + 1e-9) - 1;
        let mut n = 0.0;
        while n < max && i >= 0 && self.quiet(i) {
            n += HOP;
            i -= 1;
        }
        n.min(max)
    }
    /// Quiet seconds running on from `t` to the next speech (at most `max`).
    pub fn quiet_after(&self, t: f64, max: f64) -> f64 {
        let mut i = self.index(t + 1e-9);
        let mut n = 0.0;
        while n < max && (i as usize) < self.db.len() && self.quiet(i) {
            n += HOP;
            i += 1;
        }
        n.min(max)
    }
    /// The pauses (start, end) in seconds that touch `from..to`, each at least MIN_GAP long.
    fn pauses(&self, from: f64, to: f64) -> Vec<(f64, f64)> {
        let min = (MIN_GAP / HOP).round() as isize;
        let (mut i, end) = (self.index(from).max(0), self.index(to).min(self.db.len() as isize));
        // Start at the beginning of a pause that is already running at `from`.
        while i > 0 && self.quiet(i) && self.quiet(i - 1) {
            i -= 1;
        }
        let mut out = Vec::new();
        while i < end {
            if !self.quiet(i) {
                i += 1;
                continue;
            }
            let s = i;
            while (i as usize) < self.db.len() && self.quiet(i) {
                i += 1;
            }
            if i - s >= min || s == 0 || i as usize >= self.db.len() {
                out.push((s as f64 * HOP, i as f64 * HOP));
            }
        }
        out
    }
    fn quietest(&self, from: f64, to: f64) -> f64 {
        let (a, b) = (self.index(from).max(0), self.index(to).min(self.db.len() as isize - 1));
        (a..=b.max(a)).min_by(|x, y| self.db[*x as usize].total_cmp(&self.db[*y as usize])).map(|i| i as f64 * HOP + HOP / 2.0).unwrap_or(from)
    }

    /// Where a passage should start near `t`: just before the speaker's next word after their
    /// pause (LEAD of room), so the cut has no dead air and no half word.
    pub fn snap_in(&self, t: f64) -> Snap {
        let t = t.clamp(0.0, self.seconds());
        let near = self.pauses(t - SEARCH - 1.0, t + SEARCH + 1.0);
        let pick = near
            .iter()
            .filter(|(s, e)| (*e - t).abs() <= SEARCH || (*s <= t && t <= *e))
            .min_by(|a, b| (a.1 - t).abs().total_cmp(&(b.1 - t).abs()));
        match pick {
            Some(&(s, e)) => {
                let at = (e - LEAD).max(s);
                Snap { asked: t, at: round(at), how: "pause", room: round(at - s) }
            }
            None => Snap { asked: t, at: round(self.quietest(t - SEARCH, t + SEARCH)), how: "quietest", room: 0.0 },
        }
    }

    /// Where a passage should end near `t`: just after the speaker's last word, as they pause
    /// (TAIL of room).
    pub fn snap_out(&self, t: f64) -> Snap {
        let t = t.clamp(0.0, self.seconds());
        let near = self.pauses(t - SEARCH - 1.0, t + SEARCH + 1.0);
        let pick = near
            .iter()
            .filter(|(s, e)| (*s - t).abs() <= SEARCH || (*s <= t && t <= *e))
            .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()));
        match pick {
            Some(&(s, e)) => {
                let at = (s + TAIL).min(e);
                Snap { asked: t, at: round(at), how: "pause", room: round(e - at) }
            }
            None => Snap { asked: t, at: round(self.quietest(t - SEARCH, t + SEARCH)), how: "quietest", room: 0.0 },
        }
    }
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/* ------------------------------------------------------------ the join check */

/// One join in the edit's sound and what is wrong with it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Join {
    /// Where the next clip's picture starts on the edit, in seconds.
    pub at: f64,
    pub from: String,
    pub to: String,
    /// Quiet between the last word before the join and the first after it, on the edit.
    pub dead_air: f64,
    /// Crossfade (overlap) at the join, in seconds.
    pub crossfade: f64,
    /// Plain words for each problem; empty when the join is clean.
    pub problems: Vec<String>,
}

/// Check one join: the clip before ends at `out` in its source (`before`), the next begins at
/// `in_` in its own (`after`), and they overlap `overlap` seconds on the edit.
pub fn check_join(before: &Envelope, out: f64, after: &Envelope, in_: f64, overlap: f64) -> (f64, Vec<String>) {
    let tail = before.quiet_before(out, 5.0);
    let lead = after.quiet_after(in_, 5.0);
    let dead = round((tail + lead - overlap).max(0.0));
    let mut problems = Vec::new();
    if before.speech_at(out, false) {
        problems.push("the clip before ends inside a word".to_owned());
    }
    if after.speech_at(in_, true) {
        problems.push("the next clip starts inside a word".to_owned());
    }
    if dead > DEAD_AIR {
        problems.push(format!("{dead:.2} s of dead air (keep it under {DEAD_AIR} s)"));
    }
    (dead, problems)
}

/* ------------------------------------------------------------ words and sentences */

/// One word of a transcript, in source seconds.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Word {
    pub w: String,
    pub s: f64,
    pub e: f64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Sentence {
    pub n: usize,
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(skip)]
    first: usize,
    #[serde(skip)]
    last: usize,
}

/// Words from JSON: the asset index's row (`transcript.words` with `start_ms`/`end_ms`), Whisper's
/// output (`segments[].words[]` with `word`, `start`, `end`), or a list of `{w|word|text, s|start, e|end}`.
pub fn words_from_json(v: &Value) -> Vec<Word> {
    let mut out = Vec::new();
    let mut take = |w: &Value| {
        let text = ["w", "word", "text"].iter().find_map(|k| w[*k].as_str()).unwrap_or("").trim().to_owned();
        let ms = |k: &str| w[k].as_f64().map(|v| v / 1000.0);
        let s = w["s"].as_f64().or(w["start"].as_f64()).or_else(|| ms("start_ms"));
        let e = w["e"].as_f64().or(w["end"].as_f64()).or_else(|| ms("end_ms"));
        if let (Some(s), Some(e)) = (s, e)
            && !text.is_empty()
            && e > s
        {
            out.push(Word { w: text, s, e });
        }
    };
    if let Some(list) = v.as_array() {
        list.iter().for_each(&mut take);
    } else if let Some(list) = v["transcript"]["words"].as_array().or(v["words"].as_array()) {
        list.iter().for_each(&mut take);
    } else if let Some(segs) = v["segments"].as_array() {
        segs.iter().flat_map(|s| s["words"].as_array().into_iter().flatten()).for_each(&mut take);
    }
    out.sort_by(|a, b| a.s.total_cmp(&b.s));
    out
}

fn plain(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').flat_map(char::to_lowercase).collect()
}

/// A pause in the sound this long or longer between two words ends a sentence, when the
/// transcript has no punctuation (Windows' recognizer writes none).
pub const SENTENCE_PAUSE: f64 = 0.45;

fn ends_sentence(w: &Word) -> bool {
    w.w.trim_end_matches(['"', '\'', ')', '”', '’']).ends_with(['.', '?', '!'])
}

/// Whether the transcript is punctuated: sentence ends at least once in 40 words (a recognizer
/// without punctuation still writes an abbreviation's dot now and then: "T.").
fn punctuated(words: &[Word]) -> bool {
    let n = words.iter().filter(|w| ends_sentence(w)).count();
    n >= 2 && n * 40 >= words.len()
}

/// The words as sentences: they end at . ? or ! when the transcript has punctuation, else at a
/// gap of 0.6 s or more between the words' times.
pub fn sentences(words: &[Word]) -> Vec<Sentence> {
    if punctuated(words) {
        return split(words, |i| ends_sentence(&words[i]));
    }
    split(words, |i| words.get(i + 1).is_none_or(|n| n.s - words[i].e >= 0.6))
}

/// The words as sentences, the sound telling where a transcript without punctuation pauses: a
/// recognizer often stretches a word over the pause after it, so the words' own times don't show
/// it. A pause of SENTENCE_PAUSE or more in the sound between the middles of two words ends one.
pub fn sentences_heard(words: &[Word], sound: Option<&Envelope>) -> Vec<Sentence> {
    let Some(env) = sound.filter(|_| !punctuated(words)) else { return sentences(words) };
    let mids: Vec<f64> = env.pauses(0.0, env.seconds()).into_iter().filter(|(s, e)| e - s >= SENTENCE_PAUSE).map(|(s, e)| (s + e) / 2.0).collect();
    let mid = |w: &Word| (w.s + w.e) / 2.0;
    split(words, |i| words.get(i + 1).is_none_or(|n| mids.iter().any(|m| *m > mid(&words[i]) && *m < mid(n))))
}

fn split(words: &[Word], ends: impl Fn(usize) -> bool) -> Vec<Sentence> {
    let mut out = Vec::new();
    let mut first = 0;
    for i in 0..words.len() {
        if ends(i) || i + 1 == words.len() {
            let text = words[first..=i].iter().map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
            out.push(Sentence { n: out.len() + 1, start: words[first].s, end: words[i].e, text, first, last: i });
            first = i + 1;
        }
    }
    out
}

/// A keep range, as the chat writes it: `12.5-40.2` (source seconds), `s3` or `s3-7` (sentence
/// numbers from `rw timeline sentences`), or `text:First words ... last words` (a whole sentence
/// works too). Returns source seconds as the transcript has them (before the snap).
pub fn keep_range(spec: &str, words: &[Word]) -> Result<(f64, f64, String)> {
    keep_range_in(spec, words, &sentences(words))
}

/// `keep_range` with the sentences as `rw timeline sentences` numbers them.
pub fn keep_range_in(spec: &str, words: &[Word], list: &[Sentence]) -> Result<(f64, f64, String)> {
    let spec = spec.trim();
    if let Some(text) = spec.strip_prefix("text:") {
        let (a, b) = match text.split_once("...").or_else(|| text.split_once('…')) {
            Some((a, b)) => (a, b),
            None => (text, ""),
        };
        let phrase = |s: &str| s.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect::<Vec<_>>();
        let (a, b) = (phrase(a), phrase(b));
        ensure!(!a.is_empty(), "\"{spec}\": give the words the passage starts with.");
        let norm: Vec<String> = words.iter().map(|w| plain(&w.w)).collect();
        let find = |p: &[String], from: usize| (from..norm.len()).find(|i| norm.get(*i..*i + p.len()).is_some_and(|s| s == p));
        let i = find(&a, 0).with_context(|| format!("No passage in the transcript starts with \"{}\". List them with `rw timeline sentences`.", a.join(" ")))?;
        let j = if b.is_empty() {
            i + a.len() - 1
        } else {
            find(&b, i).map(|j| j + b.len() - 1).with_context(|| format!("No \"{}\" after \"{}\" in the transcript.", b.join(" "), a.join(" ")))?
        };
        let text = words[i..=j].iter().map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
        return Ok((words[i].s, words[j].e, text));
    }
    if let Some(n) = spec.strip_prefix('s').or_else(|| spec.strip_prefix('S')).filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let (a, b) = n.split_once('-').unwrap_or((n, n));
        let (a, b): (usize, usize) = (a.trim().parse().context("A sentence number is a whole number.")?, b.trim().parse().context("A sentence number is a whole number.")?);
        ensure!(a >= 1 && a <= b && b <= list.len(), "Sentences run from 1 to {}; \"{spec}\" is not a range of them.", list.len());
        let (f, l) = (&list[a - 1], &list[b - 1]);
        let text = words[f.first..=l.last].iter().map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
        return Ok((f.start, l.end, text));
    }
    let (a, b) = spec.split_once('-').with_context(|| format!("\"{spec}\" is not a keep range: use 12.5-40.2, s3-7 or text:First words ... last words."))?;
    let (a, b): (f64, f64) = (a.trim().parse().context("A keep range's times are seconds.")?, b.trim().parse().context("A keep range's times are seconds.")?);
    ensure!(a.is_finite() && b.is_finite() && a >= 0.0 && b > a, "\"{spec}\": the end must come after the start.");
    let text = words.iter().filter(|w| w.s >= a - 0.05 && w.e <= b + 0.05).map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
    Ok((a, b, text))
}

/* ------------------------------------------------------------ the film */

/// A frame rate as a ratio (29.97 is 30000/1001), as the Studio reads the edit's `fps`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub num: u64,
    pub den: u64,
}
impl Rate {
    pub fn of(fps: f64) -> Rate {
        if !fps.is_finite() || fps <= 0.0 {
            return Rate { num: 30, den: 1 };
        }
        if (fps - fps.round()).abs() < 1e-6 {
            return Rate { num: fps.round() as u64, den: 1 };
        }
        let n = (fps * 1.001).round();
        if n >= 1.0 && (fps - n * 1000.0 / 1001.0).abs() < 0.006 {
            return Rate { num: n as u64 * 1000, den: 1001 };
        }
        Rate { num: (fps * 1000.0).round() as u64, den: 1000 }
    }
    pub fn frames(self, s: f64) -> i64 {
        (s * self.num as f64 / self.den as f64).round() as i64
    }
    pub fn seconds(self, f: i64) -> f64 {
        f as f64 * self.den as f64 / self.num as f64
    }
    fn floor(self, s: f64) -> i64 {
        (s * self.num as f64 / self.den as f64 + 1e-6).floor() as i64
    }
    fn ceil(self, s: f64) -> i64 {
        (s * self.num as f64 / self.den as f64 - 1e-6).ceil() as i64
    }
}

/// A source path in the film, as the edit writes it: forward slashes, inside the folder.
fn relative(source: &str) -> Result<String> {
    let s = source.replace('\\', "/");
    let p = Path::new(&s);
    ensure!(
        !s.trim().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_))),
        "\"{source}\" must be a file in the film, written from the film folder (assets/raw/A001.mp4)."
    );
    Ok(s)
}

/// The film: its folder, its edit, its sound read on demand.
pub struct Film {
    pub dir: PathBuf,
    ffmpeg: Option<PathBuf>,
    sounds: HashMap<String, Envelope>,
}

impl Film {
    pub fn open(dir: &Path, ffmpeg: Option<PathBuf>) -> Result<Film> {
        ensure!(dir.is_dir(), "{} is not a film folder.", dir.display());
        let ffmpeg = ffmpeg.or_else(|| std::env::var_os("RW_FFMPEG_EXE").map(PathBuf::from));
        Ok(Film { dir: dir.to_path_buf(), ffmpeg, sounds: HashMap::new() })
    }

    pub fn edit_path(&self) -> PathBuf {
        self.dir.join("edit").join("timeline.json")
    }

    /// The edit as JSON, or None when the film has none yet.
    pub fn edit(&self) -> Result<Option<Value>> {
        match std::fs::read(self.edit_path()) {
            Ok(b) => {
                let text = String::from_utf8(b).context("edit/timeline.json is not text")?;
                Ok(Some(serde_json::from_str(text.trim_start_matches('\u{feff}')).context("edit/timeline.json is not valid JSON")?))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("read edit/timeline.json"),
        }
    }

    /// Write the edit (whole, then swapped in, so the Studio never reads half of it).
    pub fn write_edit(&self, v: &Value) -> Result<()> {
        write_json(&self.edit_path(), v)
    }

    /// The asset index's row for a source.
    fn index_row(&self, source: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.dir.join("asset-index.json")).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        v["assets"].as_array()?.iter().find(|r| r["file"].as_str() == Some(source)).cloned()
    }

    /// The source's words: from `words_file` (any of `words_from_json`'s shapes), else from the
    /// asset index's transcript.
    pub fn words(&self, source: &str, words_file: Option<&Path>) -> Result<Vec<Word>> {
        if let Some(f) = words_file {
            let p = if f.is_absolute() { f.to_path_buf() } else { self.dir.join(f) };
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?)?;
            let w = words_from_json(&v);
            ensure!(!w.is_empty(), "{} has no timed words.", p.display());
            return Ok(w);
        }
        let row = self.index_row(source).with_context(|| format!("{source} has no words in the asset index. Index the assets (rw assets index .) or pass --words with a transcript (Whisper's JSON works)."))?;
        let w = words_from_json(&row);
        ensure!(!w.is_empty(), "{source} has no transcript words in the asset index yet. Pass --words with a transcript (Whisper's JSON works).");
        Ok(w)
    }

    /// The source's frame rate and picture size from the asset index, else ffmpeg.
    fn media(&self, source: &str) -> (Option<f64>, Option<(u32, u32)>) {
        if let Some(r) = self.index_row(source) {
            let size = r["width"].as_u64().zip(r["height"].as_u64()).map(|(w, h)| (w as u32, h as u32));
            if r["fps"].as_f64().is_some() || size.is_some() {
                return (r["fps"].as_f64(), size);
            }
        }
        let Some(ffmpeg) = &self.ffmpeg else { return (None, None) };
        let out = Command::new(ffmpeg).args(["-hide_banner", "-i"]).arg(self.dir.join(source)).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stderr).into_owned()).unwrap_or_default();
        let line = text.lines().find(|l| l.contains("Video:")).unwrap_or("");
        let fps = line.split(',').find_map(|p| p.trim().strip_suffix(" fps").and_then(|n| n.trim().parse::<f64>().ok()));
        let size = line.split([',', ' ']).find_map(|p| {
            let (w, h) = p.split_once('x')?;
            Some((w.parse::<u32>().ok().filter(|w| *w >= 16)?, h.parse::<u32>().ok().filter(|h| *h >= 16)?))
        });
        (fps, size)
    }

    /// The source's sound as an envelope: a WAV is read as it is; anything else is read through
    /// ffmpeg once (16 kHz mono, kept in work/.cut keyed on the file's size and time).
    pub fn sound(&mut self, source: &str) -> Result<&Envelope> {
        if !self.sounds.contains_key(source) {
            let path = self.dir.join(source);
            ensure!(path.is_file(), "{source} is not in the film.");
            let env = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) && hound::WavReader::open(&path).is_ok() {
                Envelope::from_wav(&path)?
            } else {
                let ffmpeg = self.ffmpeg.clone().context("Reading this file's sound needs ffmpeg: Reelwright sets RW_FFMPEG_EXE for the film's chat, or pass --ffmpeg.")?;
                let meta = std::fs::metadata(&path)?;
                let stamp = format!("{source}|{}|{:?}", meta.len(), meta.modified().ok());
                let key = sha2_hex(stamp.as_bytes());
                let cache = self.dir.join("work").join(".cut");
                std::fs::create_dir_all(&cache)?;
                let wav = cache.join(format!("{}.wav", &key[..16]));
                if !wav.is_file() {
                    let part = cache.join(format!("{}.part.wav", &key[..16]));
                    let out = Command::new(&ffmpeg)
                        .args(["-hide_banner", "-v", "error", "-y", "-i"])
                        .arg(&path)
                        .args(["-map", "0:a:0", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-f", "wav"])
                        .arg(&part)
                        .output()
                        .context("run ffmpeg")?;
                    ensure!(out.status.success(), "ffmpeg couldn't read the sound of {source}: {}", String::from_utf8_lossy(&out.stderr).trim());
                    std::fs::rename(&part, &wav)?;
                }
                Envelope::from_wav(&wav)?
            };
            self.sounds.insert(source.to_owned(), env);
        }
        Ok(&self.sounds[source])
    }
}

fn sha2_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn write_json(path: &Path, v: &Value) -> Result<()> {
    let dir = path.parent().context("no folder")?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut text = serde_json::to_string_pretty(v)?;
    text.push('\n');
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// A new, empty edit at this rate and size (docs/TIMELINE.md section 2).
fn new_edit(fps: f64, size: (u32, u32)) -> Value {
    json!({"version": 1, "fps": fps, "width": size.0, "height": size.1, "sample_rate": 48000, "tracks": [], "markers": []})
}

fn track<'a>(edit: &'a mut Value, id: &str, kind: &str) -> Result<&'a mut Vec<Value>> {
    let tracks = edit["tracks"].as_array_mut().context("The edit has no tracks list.")?;
    let at = match tracks.iter().position(|t| t["id"] == id) {
        Some(i) => {
            ensure!(tracks[i]["kind"] == kind, "Track {id} is not a {kind} track.");
            i
        }
        None => {
            tracks.push(json!({"id": id, "kind": kind, "name": if kind == "audio" { "Dialogue" } else { id }, "muted": false, "locked": false, "items": []}));
            tracks.len() - 1
        }
    };
    if !tracks[at]["items"].is_array() {
        tracks[at]["items"] = json!([]);
    }
    Ok(tracks[at]["items"].as_array_mut().expect("items"))
}

fn ids(edit: &Value) -> HashSet<String> {
    edit["tracks"].as_array().into_iter().flatten().flat_map(|t| t["items"].as_array().into_iter().flatten()).filter_map(|i| i["id"].as_str().map(str::to_owned)).collect()
}

fn item_end(i: &Value) -> f64 {
    let at = i["at"].as_f64().unwrap_or(0.0);
    if i["kind"] == "clip" {
        let speed = i["speed"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
        at + (i["out"].as_f64().unwrap_or(0.0) - i["in"].as_f64().unwrap_or(0.0)) / speed
    } else {
        at + i["duration"].as_f64().unwrap_or(0.0)
    }
}

fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/* ------------------------------------------------------------ cut */

pub struct CutPlan<'a> {
    pub source: &'a str,
    pub keep: &'a [String],
    pub words: Option<&'a Path>,
    pub video_track: &'a str,
    pub audio_track: &'a str,
    pub crossfade_frames: u32,
    /// Take every item off the two tracks first (a new cut), else add after what is there.
    pub replace: bool,
    /// Report what would be written, writing nothing.
    pub dry_run: bool,
}

/// Cut the source into the edit by keep ranges, each end snapped to the speaker's pauses.
pub fn cut(film: &mut Film, plan: &CutPlan) -> Result<Value> {
    let source = relative(plan.source)?;
    ensure!(!plan.keep.is_empty(), "Give at least one --keep range.");
    ensure!(plan.crossfade_frames <= 12, "A crossfade of more than 12 frames isn't a room-tone join.");
    let needs_words = plan.keep.iter().any(|k| !k.trim().starts_with(|c: char| c.is_ascii_digit()));
    let words = if needs_words { film.words(&source, plan.words)? } else { film.words(&source, plan.words).unwrap_or_default() };
    let mut edit = film.edit()?;
    let (fps, size) = film.media(&source);
    let fps = edit.as_ref().and_then(|e| e["fps"].as_f64()).or(fps).unwrap_or(30.0);
    let rate = Rate::of(fps);
    let edit = edit.get_or_insert_with(|| new_edit(fps, size.unwrap_or((1920, 1080))));
    if !edit["tracks"].is_array() {
        edit["tracks"] = json!([]);
    }
    let sound = film.sound(&source)?.clone();
    let heard = sentences_heard(&words, Some(&sound));
    let mut taken = ids(edit);
    if plan.replace {
        for id in [plan.video_track, plan.audio_track] {
            let kind = if id == plan.video_track { "video" } else { "audio" };
            let items = track(edit, id, kind)?;
            for i in items.iter() {
                if let Some(x) = i["id"].as_str() {
                    taken.remove(x);
                }
            }
            items.clear();
        }
    }
    let start = {
        let v = track(edit, plan.video_track, "video")?.iter().map(item_end).fold(0.0, f64::max);
        let a = track(edit, plan.audio_track, "audio")?.iter().map(item_end).fold(0.0, f64::max);
        rate.seconds(rate.ceil(v.max(a)))
    };
    let xf = rate.seconds(plan.crossfade_frames as i64);
    let mut t = start;
    let mut segments = Vec::new();
    let (mut videos, mut audios) = (Vec::new(), Vec::new());
    let mut n = 0;
    for spec in plan.keep {
        let (a, b, text) = keep_range_in(spec, &words, &heard)?;
        let (i, o) = (sound.snap_in(a), sound.snap_out(b));
        ensure!(o.at > i.at, "The passage \"{spec}\" is shorter than a pause once snapped; give a longer range.");
        // On the source's frame grid: the in point at or before the snap (more room, never a
        // word), the out point at or after it.
        let (fi, fo) = (rate.floor(i.at), rate.ceil(o.at).max(rate.floor(i.at) + 1));
        let (src_in, src_out) = (rate.seconds(fi), rate.seconds(fo));
        let len = src_out - src_in;
        // The sound starts early by the crossfade, into the pause before the first word: no
        // more room than the pause has, whole frames, and only where a clip is there to fade from.
        let pre = if t > 0.0 { rate.seconds(rate.floor(xf.min(i.room + (i.at - src_in)).min(src_in))) } else { 0.0 };
        loop {
            n += 1;
            if !taken.contains(&format!("cut{n}-v")) && !taken.contains(&format!("cut{n}-a")) {
                break;
            }
        }
        let (vid, aid) = (format!("cut{n}-v"), format!("cut{n}-a"));
        taken.insert(vid.clone());
        taken.insert(aid.clone());
        videos.push(json!({"id": vid, "kind": "clip", "source": source, "in": src_in, "out": src_out, "at": t, "speed": 1.0, "volume_db": 0.0, "muted": false, "link": aid, "transition_in": null, "effects": {}}));
        let tr = if pre > 0.0 { json!({"type": "dissolve", "duration": pre}) } else { Value::Null };
        audios.push(json!({"id": aid, "kind": "clip", "source": source, "in": src_in - pre, "out": src_out, "at": t - pre, "speed": 1.0, "volume_db": 0.0, "muted": false, "link": vid, "transition_in": tr, "effects": {}}));
        segments.push(json!({"keep": spec, "text": text, "asked": [round(a), round(b)], "kept": [round(src_in), round(src_out)],
            "in": {"moved_ms": ((src_in - a) * 1000.0).round(), "how": i.how}, "out": {"moved_ms": ((src_out - b) * 1000.0).round(), "how": o.how},
            "at": round(t), "crossfade_frames": rate.frames(pre)}));
        t += len;
    }
    // The joins this cut made (and the one onto what was there), checked on the waveform.
    let mut joins = Vec::new();
    let audio_now: Vec<Value> = track(edit, plan.audio_track, "audio")?.clone();
    let before = audio_now.iter().max_by(|a, b| item_end(a).total_cmp(&item_end(b))).cloned();
    let mut prev = before.filter(|p| (item_end(p) - start).abs() < 0.5 * rate.seconds(1));
    for a in &audios {
        if let Some(p) = &prev {
            let psrc = p["source"].as_str().unwrap_or("").to_owned();
            let pe = if psrc == source { sound.clone() } else { film.sound(&psrc)?.clone() };
            let overlap = (item_end(p) - a["at"].as_f64().unwrap_or(0.0)).max(0.0);
            let (dead, problems) = check_join(&pe, p["out"].as_f64().unwrap_or(0.0), &sound, a["in"].as_f64().unwrap_or(0.0), overlap);
            joins.push(Join { at: round(a["at"].as_f64().unwrap_or(0.0) + overlap), from: p["id"].as_str().unwrap_or("").into(), to: a["id"].as_str().unwrap_or("").into(), dead_air: dead, crossfade: round(overlap), problems });
        }
        prev = Some(a.clone());
    }
    track(edit, plan.video_track, "video")?.extend(videos);
    track(edit, plan.audio_track, "audio")?.extend(audios);
    let bad = joins.iter().filter(|j| !j.problems.is_empty()).count();
    let summary = format!(
        "Cut {} passage{} of {} into {}/{}: {} long from {}; {} join{} checked, {}.",
        segments.len(),
        if segments.len() == 1 { "" } else { "s" },
        source,
        plan.video_track,
        plan.audio_track,
        clock(t - start),
        clock(start),
        joins.len(),
        if joins.len() == 1 { "" } else { "s" },
        if bad == 0 { "all clean".to_owned() } else { format!("{bad} with problems") }
    );
    if !plan.dry_run {
        film.write_edit(edit)?;
    }
    Ok(json!({"ok": true, "summary": summary, "written": if plan.dry_run { Value::Null } else { json!("edit/timeline.json") },
        "segments": segments, "joins": joins, "length": round(t - start)}))
}

/* ------------------------------------------------------------ joins */

/// Check every join in the edit's sound (each audio track's clips that meet or overlap, and the
/// silent gaps between them).
pub fn joins(film: &mut Film) -> Result<Value> {
    let edit = film.edit()?.context("The film has no edit yet (edit/timeline.json).")?;
    let fps = edit["fps"].as_f64().unwrap_or(30.0);
    let frame = Rate::of(fps).seconds(1);
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for tr in edit["tracks"].as_array().into_iter().flatten().filter(|t| t["kind"] == "audio" && t["muted"] != true) {
        let mut clips: Vec<&Value> = tr["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "clip" && i["muted"] != true).collect();
        clips.sort_by(|a, b| a["at"].as_f64().unwrap_or(0.0).total_cmp(&b["at"].as_f64().unwrap_or(0.0)));
        for pair in clips.windows(2) {
            let (p, n) = (pair[0], pair[1]);
            let (pend, nat) = (item_end(p), n["at"].as_f64().unwrap_or(0.0));
            let (pid, nid) = (p["id"].as_str().unwrap_or("").to_owned(), n["id"].as_str().unwrap_or("").to_owned());
            if nat - pend > 0.5 * frame {
                let gap = round(nat - pend);
                let problems = if gap > DEAD_AIR { vec![format!("{gap:.2} s of nothing between the clips")] } else { vec![] };
                out.push(Join { at: round(nat), from: pid, to: nid, dead_air: gap, crossfade: 0.0, problems });
                continue;
            }
            let speed = |c: &Value| c["speed"].as_f64().unwrap_or(1.0);
            if (speed(p) - 1.0).abs() > 1e-6 || (speed(n) - 1.0).abs() > 1e-6 {
                skipped.push(format!("{pid} / {nid}: a clip plays at another speed"));
                continue;
            }
            let (ps, ns) = (p["source"].as_str().unwrap_or(""), n["source"].as_str().unwrap_or(""));
            let pe = match film.sound(ps) {
                Ok(e) => e.clone(),
                Err(e) => {
                    skipped.push(format!("{pid}: {e:#}"));
                    continue;
                }
            };
            let ne = match film.sound(ns) {
                Ok(e) => e.clone(),
                Err(e) => {
                    skipped.push(format!("{nid}: {e:#}"));
                    continue;
                }
            };
            let overlap = (pend - nat).max(0.0);
            let (dead, problems) = check_join(&pe, p["out"].as_f64().unwrap_or(0.0), &ne, n["in"].as_f64().unwrap_or(0.0), overlap);
            out.push(Join { at: round(nat + overlap), from: pid, to: nid, dead_air: dead, crossfade: round(overlap), problems });
        }
    }
    let bad = out.iter().filter(|j| !j.problems.is_empty()).count();
    let summary = if out.is_empty() { "No joins in the edit's sound.".to_owned() } else if bad == 0 { format!("{} joins, all clean.", out.len()) } else { format!("{} joins, {bad} with problems.", out.len()) };
    Ok(json!({"ok": true, "summary": summary, "clean": bad == 0, "joins": out, "skipped": skipped}))
}

/* ------------------------------------------------------------ look */

/// Set look values on video clips, or with nothing to set, read them. `items` are ids, or `all`,
/// or `source:<path>`. `set` holds dotted effect paths and their JSON values (`color.lut`, `log`,
/// `exposure`, ...; `null` clears one). Each clip keeps its own: a LUT set on one clip is no other
/// clip's. A value the user set by hand (its path in the clip's `set_by_hand`) is left and said,
/// and a clip where every value asked for is the user's is not counted as changed. Setting a
/// group (`color={"lut": ...}`) that holds one of the user's values, or a value inside a group
/// that is the user's, is left the same way: the clip keeps that group as it is.
pub fn look(film: &Film, items: &str, set: &[(String, Value)], dry_run: bool) -> Result<Value> {
    let mut edit = film.edit()?.context("The film has no edit yet (edit/timeline.json).")?;
    for (path, v) in set {
        // The LUT asked for, by its own path or inside the whole color group.
        let lut = match path.as_str() {
            "color.lut" => v.as_str(),
            "color" => v.get("lut").and_then(Value::as_str),
            _ => None,
        };
        if let Some(lut) = lut {
            let lut = relative(lut)?;
            ensure!(film.dir.join(&lut).is_file(), "The LUT {lut} is not in the film.");
            ensure!(lut.to_lowercase().ends_with(".cube"), "A LUT is a .cube file.");
            // As the render checks it (rw-studio's find_lut), so the chat hears now, not at the save.
            let text = std::fs::read_to_string(film.dir.join(&lut)).ok().with_context(|| format!("The LUT {lut} could not be read as text."))?;
            let size = text.lines().find_map(|l| l.trim().strip_prefix("LUT_3D_SIZE").and_then(|n| n.trim().parse::<u32>().ok()));
            ensure!(size.is_some_and(|n| (2..=256).contains(&n)), "{lut} is not a 3D .cube LUT (it has no LUT_3D_SIZE).");
        }
    }
    let wanted: Option<HashSet<&str>> = (items != "all" && !items.starts_with("source:")).then(|| items.split(',').map(str::trim).collect());
    let by_source = items.strip_prefix("source:").map(|s| s.replace('\\', "/"));
    let (mut matched, mut changed, mut kept, mut looks) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for tr in edit["tracks"].as_array_mut().into_iter().flatten().filter(|t| t["kind"] == "video") {
        for it in tr["items"].as_array_mut().into_iter().flatten().filter(|i| i["kind"] == "clip") {
            let id = it["id"].as_str().unwrap_or("").to_owned();
            let pick = match (&wanted, &by_source) {
                (Some(w), _) => w.contains(id.as_str()),
                (None, Some(s)) => it["source"].as_str() == Some(s.as_str()),
                _ => true,
            };
            if !pick {
                continue;
            }
            matched.push(id.clone());
            let by_hand: Vec<String> = it["effects"]["set_by_hand"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_owned)).collect();
            if set.is_empty() {
                // Reading: the clip's own look as it is in the edit, and which values are the user's.
                let mut effects = it["effects"].as_object().cloned().unwrap_or_default();
                effects.remove("set_by_hand");
                looks.push(json!({"id": id, "source": it["source"], "at": it["at"], "lut": effects.get("color").map(|c| c["lut"].clone()).unwrap_or(Value::Null), "log": effects.get("log").cloned().unwrap_or(Value::Null), "effects": effects, "set_by_hand": by_hand}));
                continue;
            }
            if !it["effects"].is_object() {
                it["effects"] = json!({});
            }
            let mut any = false;
            for (path, v) in set {
                if let Some(theirs) = users_value(&by_hand, path) {
                    kept.push(if theirs == path { format!("{id} {path}") } else { format!("{id} {path} (the user set {theirs})") });
                    continue;
                }
                let mut at = &mut it["effects"];
                let parts: Vec<&str> = path.split('.').collect();
                for p in &parts[..parts.len() - 1] {
                    if !at[*p].is_object() {
                        at[*p] = json!({});
                    }
                    at = &mut at[*p];
                }
                at[parts[parts.len() - 1]] = v.clone();
                any = true;
            }
            if any {
                changed.push(id);
            }
        }
    }
    if let Some(w) = &wanted {
        let missing: Vec<&&str> = w.iter().filter(|x| !matched.iter().any(|c| c == **x)).collect();
        ensure!(missing.is_empty(), "No video clip in the edit is called {:?}.", missing);
    }
    ensure!(!matched.is_empty(), "No video clip in the edit matched \"{items}\".");
    let clips = |n: usize| format!("{n} clip{}", if n == 1 { "" } else { "s" });
    if set.is_empty() {
        let with = looks.iter().filter(|l| l["lut"].is_string()).count();
        return Ok(json!({"ok": true, "summary": format!("{}: {with} with a LUT, {} without.", clips(looks.len()), looks.len() - with), "looks": looks}));
    }
    if !dry_run && !changed.is_empty() {
        film.write_edit(&edit)?;
    }
    let what = set.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ");
    let mut summary = if changed.is_empty() { format!("Nothing set: every value asked for ({what}) is one the user set by hand.") } else { format!("Set {what} on {}.", clips(changed.len())) };
    if !kept.is_empty() {
        summary.push_str(&format!(" Left as the user set by hand: {}.", kept.join(", ")));
    }
    Ok(json!({"ok": true, "summary": summary, "clips": changed, "left_as_set_by_hand": kept}))
}

/// The value the user set by hand that setting `path` would change: `path` itself, a value inside
/// it (`color` holds the user's `color.lut`), or the group it is in.
fn users_value<'a>(by_hand: &'a [String], path: &str) -> Option<&'a str> {
    let inside = |value: &str, group: &str| value.strip_prefix(group).is_some_and(|rest| rest.starts_with('.'));
    by_hand.iter().map(String::as_str).find(|&theirs| theirs == path || inside(theirs, path) || inside(path, theirs))
}

/* ------------------------------------------------------------ short */

pub struct ShortPlan<'a> {
    pub name: &'a str,
    pub from: f64,
    pub to: f64,
    /// "4:5", "9:16" or "1:1".
    pub aspect: &'a str,
    pub width: u32,
    /// Where the crop window's centre sits across the source, 0 (left edge) to 1 (right edge).
    pub center: f64,
    pub render: bool,
}

/// A portrait short of `from..to` of the edit: the clips in that range, every one in the one
/// crop window (`crop`: fractions of the source picture, docs/TIMELINE.md), on a portrait
/// canvas. Written as `edit/shorts/<name>.json` in the edit's format; `render` also makes
/// `out/shorts/<name>.mp4`.
pub fn short(film: &mut Film, plan: &ShortPlan) -> Result<Value> {
    ensure!(plan.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !plan.name.is_empty() && plan.name.len() <= 64, "A short's name is letters, digits, - and _.");
    ensure!(plan.to > plan.from && plan.from >= 0.0, "The short's range must end after it starts.");
    ensure!((0.0..=1.0).contains(&plan.center), "--center is 0 (the left edge) to 1 (the right edge).");
    let (aw, ah): (f64, f64) = match plan.aspect {
        "4:5" => (4.0, 5.0),
        "9:16" => (9.0, 16.0),
        "1:1" => (1.0, 1.0),
        _ => bail!("A short is 4:5, 9:16 or 1:1."),
    };
    ensure!((240..=4320).contains(&plan.width), "A short's width is 240 to 4320 pixels.");
    let edit = film.edit()?.context("The film has no edit yet (edit/timeline.json).")?;
    let (w, h) = (plan.width & !1, ((plan.width as f64 * ah / aw).round() as u32) & !1);
    let mut short = edit.clone();
    short["width"] = json!(w);
    short["height"] = json!(h);
    short["markers"] = json!([]);
    // One window for the whole short: the source's full height, as wide as the shape allows.
    let mut window: Option<Value> = None;
    let mut sources = Vec::new();
    for tr in short["tracks"].as_array_mut().into_iter().flatten() {
        let video = tr["kind"] == "video";
        let items = tr["items"].as_array().cloned().unwrap_or_default();
        let mut kept = Vec::new();
        for mut it in items {
            let (at, end) = (it["at"].as_f64().unwrap_or(0.0), item_end(&it));
            if end <= plan.from || at >= plan.to {
                continue;
            }
            match it["kind"].as_str() {
                Some("clip") => {
                    let speed = it["speed"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
                    let cut_front = (plan.from - at).max(0.0);
                    let cut_back = (end - plan.to).max(0.0);
                    it["in"] = json!(it["in"].as_f64().unwrap_or(0.0) + cut_front * speed);
                    it["out"] = json!(it["out"].as_f64().unwrap_or(0.0) - cut_back * speed);
                    it["at"] = json!(round(at + cut_front - plan.from));
                    if cut_front > 0.0 {
                        it["transition_in"] = Value::Null;
                    }
                    if video {
                        let src = it["source"].as_str().unwrap_or("").to_owned();
                        if window.is_none() {
                            let (_, size) = film.media(&src);
                            let (sw, sh) = size.context("The source's picture size is unknown: index the assets first (rw assets index .).")?;
                            let frac = ((sh as f64 * aw / ah) / sw as f64).min(1.0);
                            let x = (plan.center - frac / 2.0).clamp(0.0, 1.0 - frac);
                            let r4 = |v: f64| (v * 10_000.0).round() / 10_000.0;
                            window = Some(json!({"x": r4(x), "y": 0.0, "w": r4(frac), "h": 1.0}));
                        }
                        it["crop"] = window.clone().expect("window");
                        for k in ["x", "y", "w", "h"] {
                            it.as_object_mut().expect("clip").remove(k);
                        }
                        if !sources.contains(&src) {
                            sources.push(src);
                        }
                    }
                }
                Some("title") => {
                    let d = (end.min(plan.to) - at.max(plan.from)).max(0.1);
                    it["at"] = json!(round((at - plan.from).max(0.0)));
                    it["duration"] = json!(round(d));
                }
                // Pictures are placed in the wide frame's pixels: they don't carry over.
                _ => continue,
            }
            kept.push(it);
        }
        tr["items"] = Value::Array(kept);
    }
    let window = window.context("No video clip in the edit is in that range.")?;
    let rel = format!("edit/shorts/{}.json", plan.name);
    write_json(&film.dir.join(&rel), &short)?;
    let mut reply = json!({"ok": true, "written": rel, "crop": window, "size": [w, h], "length": round(plan.to - plan.from),
        "summary": format!("Short {} ({}, {}x{}): {} of the edit from {}, every clip in one crop window.", plan.name, plan.aspect, w, h, clock(plan.to - plan.from), clock(plan.from))});
    if plan.render {
        let (out, notes) = render_short(film, &short, plan.name)?;
        reply["rendered"] = json!(out);
        reply["render_notes"] = json!(notes);
    }
    Ok(reply)
}

/// The LUT files Reelwright converts log footage with (the Studio writes them into work/.luts
/// before each chat message).
fn log_lut(log: &str) -> Option<&'static str> {
    match log {
        "slog3_cine" => Some("work/.luts/slog3-sgamut3cine-to-rec709.cube"),
        "slog3" => Some("work/.luts/slog3-sgamut3-to-rec709.cube"),
        _ => None,
    }
}

/// Render a short edit with ffmpeg: each clip trimmed, cropped to its window, its log
/// conversion and LUT applied, the sound with its crossfades. Other look and sound values are
/// the Studio's render's: they are named in the notes, not applied here.
fn render_short(film: &Film, short: &Value, name: &str) -> Result<(String, Vec<String>)> {
    let ffmpeg = film.ffmpeg.clone().context("Rendering needs ffmpeg: Reelwright sets RW_FFMPEG_EXE for the film's chat, or pass --ffmpeg.")?;
    let rate = Rate::of(short["fps"].as_f64().unwrap_or(30.0));
    let (w, h) = (short["width"].as_u64().unwrap_or(1080), short["height"].as_u64().unwrap_or(1350));
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-v".into(), "error".into(), "-y".into()];
    let mut chains = Vec::new();
    let mut notes = Vec::new();
    let mut inputs = 0usize;
    let length = short["tracks"].as_array().into_iter().flatten().flat_map(|t| t["items"].as_array().into_iter().flatten()).map(item_end).fold(0.0, f64::max);
    chains.push(format!("color=c=black:s={w}x{h}:r={}/{}:d={}[base0]", rate.num, rate.den, round(length)));
    let mut base = "base0".to_owned();
    let mut sounds = Vec::new();
    for tr in short["tracks"].as_array().into_iter().flatten().filter(|t| t["muted"] != true) {
        for it in tr["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "clip" && i["muted"] != true) {
            let (src_in, src_out, at) = (it["in"].as_f64().unwrap_or(0.0), it["out"].as_f64().unwrap_or(0.0), it["at"].as_f64().unwrap_or(0.0));
            let speed = it["speed"].as_f64().unwrap_or(1.0);
            if (speed - 1.0).abs() > 1e-6 {
                notes.push(format!("{}: plays at {speed}x in the edit; this render plays it at 1x", it["id"].as_str().unwrap_or("")));
            }
            let src = relative(it["source"].as_str().unwrap_or(""))?;
            args.extend(["-ss".into(), format!("{src_in:.6}"), "-t".into(), format!("{:.6}", src_out - src_in), "-i".into(), src.clone()]);
            let k = inputs;
            inputs += 1;
            if tr["kind"] == "video" {
                let c = &it["crop"];
                let mut f = vec![format!("crop=w=iw*{}:h=ih*{}:x=iw*{}:y=ih*{}", c["w"].as_f64().unwrap_or(1.0), c["h"].as_f64().unwrap_or(1.0), c["x"].as_f64().unwrap_or(0.0), c["y"].as_f64().unwrap_or(0.0))];
                let fx = &it["effects"];
                if let Some(log) = fx["log"].as_str() {
                    match log_lut(log).filter(|p| film.dir.join(p).is_file()) {
                        Some(p) => f.push(format!("lut3d=file={p}:interp=tetrahedral")),
                        None => notes.push(format!("{}: its log conversion needs Reelwright's LUT in work/.luts (written before each chat message)", it["id"].as_str().unwrap_or(""))),
                    }
                }
                if let Some(lut) = fx["color"]["lut"].as_str() {
                    f.push(format!("lut3d=file={}:interp=tetrahedral", relative(lut)?));
                }
                let other: Vec<String> = fx.as_object().into_iter().flatten().filter(|(k, _)| !matches!(k.as_str(), "log" | "set_by_hand")).flat_map(|(k, v)| {
                    if k == "color" { v.as_object().into_iter().flatten().filter(|(c, _)| *c != "lut").map(|(c, _)| format!("color.{c}")).collect::<Vec<_>>() } else { vec![k.clone()] }
                }).collect();
                if !other.is_empty() {
                    notes.push(format!("{}: {} not applied here (Reelwright's own render applies it)", it["id"].as_str().unwrap_or(""), other.join(", ")));
                }
                f.push(format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1,fps={}/{},setpts=PTS-STARTPTS+{at:.6}/TB", rate.num, rate.den));
                chains.push(format!("[{k}:v]{}[v{k}]", f.join(",")));
                let next = format!("base{}", k + 1);
                chains.push(format!("[{base}][v{k}]overlay=eof_action=pass:enable='between(t,{at:.6},{:.6})'[{next}]", at + (src_out - src_in)));
                base = next;
            } else {
                let fin = it["transition_in"]["duration"].as_f64().unwrap_or(0.0);
                let mut f = vec!["aresample=48000".to_owned(), "aformat=channel_layouts=stereo".to_owned()];
                if fin > 0.0 {
                    f.push(format!("afade=t=in:st=0:d={fin:.4}"));
                }
                sounds.push((k, at, src_out - src_in, f));
            }
        }
    }
    // A clip's sound fades out over the next one's fade in (the crossfade).
    let mut ends: Vec<(f64, f64)> = sounds.iter().map(|(_, at, len, _)| (*at, *len)).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut mix = Vec::new();
    for (k, at, len, mut f) in sounds.clone() {
        if let Some((nat, _)) = ends.iter().find(|(nat, _)| *nat > at && *nat < at + len) {
            let d = at + len - nat;
            f.push(format!("afade=t=out:st={:.4}:d={d:.4}", len - d));
        }
        let ms = (at * 1000.0).round() as u64;
        f.push(format!("adelay={ms}:all=1"));
        chains.push(format!("[{k}:a]{}[a{k}]", f.join(",")));
        mix.push(format!("[a{k}]"));
    }
    let audio = !mix.is_empty();
    if audio {
        chains.push(format!("{}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,atrim=end={:.6}[aout]", mix.join(""), mix.len(), length));
    }
    let rel = format!("out/shorts/{name}.mp4");
    std::fs::create_dir_all(film.dir.join("out").join("shorts"))?;
    args.extend(["-filter_complex".into(), chains.join(";"), "-map".into(), format!("[{base}]")]);
    if audio {
        args.extend(["-map".into(), "[aout]".into(), "-c:a".into(), "aac".into(), "-b:a".into(), "256k".into()]);
    }
    args.extend(["-c:v", "libx264", "-preset", "medium", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart"].map(String::from));
    args.extend(["-t".into(), format!("{length:.6}"), rel.clone()]);
    let out = Command::new(&ffmpeg).args(&args).current_dir(&film.dir).output().context("run ffmpeg")?;
    ensure!(out.status.success(), "ffmpeg couldn't render the short: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok((rel, notes))
}

/* ------------------------------------------------------------ sentences */

pub fn list_sentences(film: &mut Film, source: &str, words: Option<&Path>) -> Result<Value> {
    let source = relative(source)?;
    let w = film.words(&source, words)?;
    // Without punctuation the sound says where the speaker pauses; without the sound, the words' times.
    let sound = film.sound(&source).ok().cloned();
    let s = sentences_heard(&w, sound.as_ref());
    Ok(json!({"ok": true, "source": source, "count": s.len(), "sentences": s}))
}

/// `key=value` for `--set`: the value is JSON when it parses as JSON, else a string.
pub fn setting(arg: &str) -> Result<(String, Value)> {
    let (k, v) = arg.split_once('=').context("--set takes path=value, like exposure=0.2 or color.lut=assets/Film.cube.")?;
    let k = k.trim();
    ensure!(!k.is_empty() && k.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')), "\"{k}\" is not a setting's path (SETTINGS.md lists them).");
    ensure!(k != "set_by_hand", "set_by_hand is the user's list; it isn't set here.");
    let v = serde_json::from_str(v.trim()).unwrap_or_else(|_| Value::String(v.trim().to_owned()));
    Ok((k.to_owned(), v))
}

#[cfg(test)]
mod tests;
