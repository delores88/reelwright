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
/// How far a cut may move to keep a whole stretch of speech with its word: a breath that runs
/// into a passage's first word stays with it rather than the word being dropped.
pub const OWN_REACH: f64 = 0.8;
/// A stretch of speech this much on both sides of a cut (by the transcript) has the cut inside it.
const STRADDLE: f64 = 0.03;
/// Overlaps with the words on each side of a cut that differ by less than this are even.
const EVEN: f64 = 0.02;
/// How near the transcript's own boundary a dip must be to take the cut: the transcript is
/// trusted to point at a dip only when it points right at it (a dip after a short first word,
/// 100 ms on, is not the boundary).
const DIP_REACH: f64 = 0.05;
/// A kept passage shorter than this is said in the cut's answer: it reads as a jump cut.
pub const MIN_PASSAGE: f64 = 3.0;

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
    /// The quiet the cut sits in (its start and end): a cut moved onto a frame stays inside it
    /// when a frame falls there. Both are `at` when there is no quiet ("quietest").
    #[serde(skip)]
    pub lo: f64,
    #[serde(skip)]
    pub hi: f64,
}

/// What the transcript has on each side of a cut, in its own times (often 100-300 ms off): the
/// end of the last word before the cut and the start of the first word after it. The cut goes
/// into the pause between the speech that belongs to each, so no word of the passage is lost
/// to a nearer pause (the one after a short first word, or after a breath).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Around {
    pub before: Option<f64>,
    pub after: Option<f64>,
}

/// A stretch of speech between two pauses, with the pause on each side when it is in reach.
struct Island {
    x: f64,
    y: f64,
    before: Option<(f64, f64)>,
    after: Option<(f64, f64)>,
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

    /// The stretches of speech in `from..to`, each between two pauses.
    fn islands(&self, from: f64, to: f64) -> Vec<Island> {
        let (from, to) = (from.max(0.0), to.min(self.seconds()));
        let mut out = Vec::new();
        let (mut x, mut prev) = (from, None);
        for p in self.pauses(from, to) {
            if p.0 > x + 1e-9 {
                out.push(Island { x, y: p.0, before: prev, after: Some(p) });
            }
            prev = Some(p);
            x = x.max(p.1);
        }
        if x < to - 1e-9 {
            out.push(Island { x, y: to, before: prev, after: None });
        }
        out
    }

    /// The longest dip (quiet of 20 ms or more, shorter than a pause) in `from..to`.
    fn dip(&self, from: f64, to: f64) -> Option<(f64, f64)> {
        let (a, b) = (self.index(from).max(0), self.index(to).min(self.db.len() as isize));
        let mut best: Option<(isize, isize)> = None;
        let mut i = a;
        while i < b {
            if !self.quiet(i) {
                i += 1;
                continue;
            }
            let s = i;
            while i < b && self.quiet(i) {
                i += 1;
            }
            if i - s >= 2 && best.is_none_or(|(bs, be)| i - s > be - bs) {
                best = Some((s, i));
            }
        }
        best.map(|(s, e)| (s as f64 * HOP, e as f64 * HOP))
    }

    /// The quiet a cut near `t` belongs in: the pause between the speech that is the words
    /// before the cut and the speech that is the words after it. Each stretch of speech goes to
    /// the side whose words (by the transcript) it overlaps more; one the transcript has no word
    /// on goes to the nearer side when that is within the transcript's error (SEARCH), and is
    /// otherwise not the passage's. `passage_after`: the passage is after the cut (an in point).
    /// "dip": the transcript has the words back to back (neither a gap nor an overlap of a
    /// pause's length) and the sound has no pause between them, only a dip. None: no such pause
    /// within reach.
    fn boundary(&self, t: f64, around: Around, passage_after: bool) -> Option<(f64, f64, &'static str)> {
        let isl = self.islands(t - SEARCH - 1.0, t + SEARCH + 1.0);
        if isl.is_empty() {
            return self.pauses(t - SEARCH, t + SEARCH).into_iter().find(|(s, e)| *s <= t && t <= *e).map(|(s, e)| (s, e, "pause"));
        }
        let (b, a) = (around.before, around.after);
        let mut after_cut = Vec::with_capacity(isl.len());
        for i in &isl {
            let ob = b.map_or(0.0, |b| (i.y.min(b) - i.x).max(0.0));
            let oa = a.map_or(0.0, |a| (i.y - i.x.max(a)).max(0.0));
            if ob >= STRADDLE
                && oa >= STRADDLE
                && let (Some(b), Some(a)) = (b, a)
                && (a - b).abs() < MIN_GAP
                && let Some((s, e)) = self.dip(i.x.max(b.min(a) - DIP_REACH), i.y.min(b.max(a) + DIP_REACH))
            {
                return Some((s, e, "dip"));
            }
            // As good as even (a transcript whose words overlap): the nearer side, then the passage's.
            after_cut.push(if oa > ob + EVEN {
                true
            } else if ob > oa + EVEN {
                false
            } else {
                let da = a.map_or(f64::INFINITY, |a| (a - i.y).max(0.0));
                let db = b.map_or(f64::INFINITY, |b| (i.x - b).max(0.0));
                if da.min(db) > SEARCH {
                    !passage_after
                } else if da < db {
                    true
                } else if db < da {
                    false
                } else {
                    passage_after
                }
            });
        }
        let last_before = after_cut.iter().rposition(|o| !*o);
        let first_after = (0..isl.len()).find(|k| after_cut[*k] && last_before.is_none_or(|l| *k > l));
        let pause = match (first_after, last_before) {
            (Some(k), _) => isl[k].before,
            (None, Some(l)) => isl[l].after,
            (None, None) => None,
        }?;
        let moved = if passage_after { (pause.1 - t).abs() } else { (pause.0 - t).abs() };
        (moved <= OWN_REACH || (pause.0 <= t && t <= pause.1)).then_some((pause.0, pause.1, "pause"))
    }

    /// The pause nearest `t` by its end (an in point) or its start (an out point), within SEARCH:
    /// what is left when the transcript's words don't place the cut.
    fn nearest(&self, t: f64, by_end: bool) -> Option<(f64, f64)> {
        let edge = |p: &(f64, f64)| if by_end { p.1 } else { p.0 };
        self.pauses(t - SEARCH - 1.0, t + SEARCH + 1.0)
            .into_iter()
            .filter(|p| (edge(p) - t).abs() <= SEARCH || (p.0 <= t && t <= p.1))
            .min_by(|x, y| (edge(x) - t).abs().total_cmp(&(edge(y) - t).abs()))
    }

    /// Where a passage should start near `t`: just before the speaker's next word after their
    /// pause (LEAD of room), so the cut has no dead air and no half word.
    pub fn snap_in(&self, t: f64) -> Snap {
        self.snap_in_by(t, Around { before: None, after: Some(t) })
    }

    /// `snap_in` with what the transcript has around the cut: the end of the word before the
    /// passage and the start of its first word.
    pub fn snap_in_by(&self, t: f64, around: Around) -> Snap {
        let t = t.clamp(0.0, self.seconds());
        let found = self.boundary(t, around, true).or_else(|| self.nearest(t, true).map(|(s, e)| (s, e, "pause")));
        match found {
            Some((s, e, how)) => {
                let at = (e - LEAD).max(s);
                Snap { asked: t, at: round(at), how, room: round(at - s), lo: s, hi: e }
            }
            None => {
                let at = round(self.quietest(t - SEARCH, t + SEARCH));
                Snap { asked: t, at, how: "quietest", room: 0.0, lo: at, hi: at }
            }
        }
    }

    /// Where a passage should end near `t`: just after the speaker's last word, as they pause
    /// (TAIL of room).
    pub fn snap_out(&self, t: f64) -> Snap {
        self.snap_out_by(t, Around { before: Some(t), after: None })
    }

    /// `snap_out` with what the transcript has around the cut: the end of the passage's last
    /// word and the start of the word after it.
    pub fn snap_out_by(&self, t: f64, around: Around) -> Snap {
        let t = t.clamp(0.0, self.seconds());
        let found = self.boundary(t, around, false).or_else(|| self.nearest(t, false).map(|(s, e)| (s, e, "pause")));
        match found {
            Some((s, e, how)) => {
                let at = (s + TAIL).min(e);
                Snap { asked: t, at: round(at), how, room: round(e - at), lo: s, hi: e }
            }
            None => {
                let at = round(self.quietest(t - SEARCH, t + SEARCH));
                Snap { asked: t, at, how: "quietest", room: 0.0, lo: at, hi: at }
            }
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

/// A keep range read against the transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct Keep {
    /// Source seconds as the transcript has them (before the snap).
    pub a: f64,
    pub b: f64,
    pub text: String,
    /// The passage's first and last word in the transcript, when it has words there.
    pub first: Option<usize>,
    pub last: Option<usize>,
    /// Plain words for anything the chat should know about how the range was read.
    pub notes: Vec<String>,
}

/// A keep range, as the chat writes it: `12.5-40.2` (source seconds), `s3` or `s3-7` (sentence
/// numbers from `rw timeline sentences`), or `text:First words ... last words` (a whole sentence
/// works too). Returns source seconds as the transcript has them (before the snap).
pub fn keep_range(spec: &str, words: &[Word]) -> Result<(f64, f64, String)> {
    keep_range_in(spec, words, &sentences(words))
}

/// `keep_range` with the sentences as `rw timeline sentences` numbers them.
pub fn keep_range_in(spec: &str, words: &[Word], list: &[Sentence]) -> Result<(f64, f64, String)> {
    keep_in(spec, words, list).map(|k| (k.a, k.b, k.text))
}

/// A keep range with its place in the transcript. Words that start more than one passage are
/// refused, with each place they come: the first match is often not the one meant.
pub fn keep_in(spec: &str, words: &[Word], list: &[Sentence]) -> Result<Keep> {
    let spec = spec.trim();
    let said = |i: usize, j: usize| words[i..=j].iter().map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
    if let Some(text) = spec.strip_prefix("text:") {
        let (a, b) = match text.split_once("...").or_else(|| text.split_once('…')) {
            Some((a, b)) => (a, b),
            None => (text, ""),
        };
        let phrase = |s: &str| s.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect::<Vec<_>>();
        let (a, b) = (phrase(a), phrase(b));
        ensure!(!a.is_empty(), "\"{spec}\": give the words the passage starts with.");
        let norm: Vec<String> = words.iter().map(|w| plain(&w.w)).collect();
        let all = |p: &[String], from: usize| (from..norm.len()).filter(|i| norm.get(*i..*i + p.len()).is_some_and(|s| s == p)).collect::<Vec<_>>();
        let places = |at: &[usize]| at.iter().take(6).map(|i| format!("{:.1} s", words[*i].s)).collect::<Vec<_>>().join(", ");
        let starts = all(&a, 0);
        ensure!(!starts.is_empty(), "No passage in the transcript starts with \"{}\". List them with `rw timeline sentences`.", a.join(" "));
        ensure!(
            starts.len() == 1,
            "\"{}\" comes {} times in the transcript (at {}{}), so it doesn't say which passage is meant. Give more of the passage's first words, or its sentence numbers from `rw timeline sentences` (s3-7), or its seconds.",
            a.join(" "),
            starts.len(),
            places(&starts),
            if starts.len() > 6 { ", ..." } else { "" }
        );
        let i = starts[0];
        let mut notes = Vec::new();
        let j = if b.is_empty() {
            i + a.len() - 1
        } else {
            let ends = all(&b, i);
            ensure!(!ends.is_empty(), "No \"{}\" after \"{}\" in the transcript.", b.join(" "), a.join(" "));
            if ends.len() > 1 {
                notes.push(format!(
                    "\"{}\" comes {} times after the passage's start (at {}): the passage ends at the first, {:.1} s. Give more of its last words if a later one is meant.",
                    b.join(" "),
                    ends.len(),
                    places(&ends),
                    words[ends[0] + b.len() - 1].e
                ));
            }
            ends[0] + b.len() - 1
        };
        return Ok(Keep { a: words[i].s, b: words[j].e, text: said(i, j), first: Some(i), last: Some(j), notes });
    }
    if let Some(n) = spec.strip_prefix('s').or_else(|| spec.strip_prefix('S')).filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let (a, b) = n.split_once('-').unwrap_or((n, n));
        let (a, b): (usize, usize) = (a.trim().parse().context("A sentence number is a whole number.")?, b.trim().parse().context("A sentence number is a whole number.")?);
        ensure!(a >= 1 && a <= b && b <= list.len(), "Sentences run from 1 to {}; \"{spec}\" is not a range of them.", list.len());
        let (f, l) = (&list[a - 1], &list[b - 1]);
        return Ok(Keep { a: f.start, b: l.end, text: said(f.first, l.last), first: Some(f.first), last: Some(l.last), notes: Vec::new() });
    }
    let (a, b) = spec.split_once('-').with_context(|| format!("\"{spec}\" is not a keep range: use 12.5-40.2, s3-7 or text:First words ... last words."))?;
    let (a, b): (f64, f64) = (a.trim().parse().context("A keep range's times are seconds.")?, b.trim().parse().context("A keep range's times are seconds.")?);
    ensure!(a.is_finite() && b.is_finite() && a >= 0.0 && b > a, "\"{spec}\": the end must come after the start.");
    let text = words.iter().filter(|w| w.s >= a - 0.05 && w.e <= b + 0.05).map(|w| w.w.as_str()).collect::<Vec<_>>().join(" ");
    // The words the range holds (by their middles), so the snap knows which speech is the passage's.
    let mid = |w: &Word| (w.s + w.e) / 2.0;
    let first = words.iter().position(|w| mid(w) >= a).filter(|i| mid(&words[*i]) <= b);
    let last = first.and_then(|_| words.iter().rposition(|w| mid(w) <= b));
    Ok(Keep { a, b, text, first, last, notes: Vec::new() })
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
            // A locked track is the user's: nothing is put on it or taken off it here.
            ensure!(
                tracks[i]["locked"] != true,
                "Track {id} is locked in the edit, so the cut didn't touch it. Unlock it in Reelwright's Timeline, or cut onto other tracks (--video-track, --audio-track)."
            );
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

/// The values the user set by hand on an item, as the edit lists them (`effects.set_by_hand`).
fn by_hand(item: &Value) -> Vec<String> {
    item["effects"]["set_by_hand"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_owned)).collect()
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

/// The frame a cut lands on: the one at or before an in point (more room, never the passage's
/// own word) or at or after an out point, but the next one in when that frame is outside the
/// quiet the cut sits in and the next is inside it (a short pause: the frame would land in the
/// word on the far side).
fn frame_in_quiet(rate: Rate, snap: &Snap, in_point: bool) -> i64 {
    const EPS: f64 = 1e-6;
    if in_point {
        let f = rate.floor(snap.at);
        if rate.seconds(f) < snap.lo - EPS && rate.seconds(f + 1) <= snap.hi + EPS { f + 1 } else { f }
    } else {
        let f = rate.ceil(snap.at);
        if rate.seconds(f) > snap.hi + EPS && rate.seconds(f - 1) >= snap.lo - EPS { f - 1 } else { f }
    }
}

/// What is wrong at a clip's own start (`in_`) and end (`out`) in its source's sound: a word cut
/// in half. Checked on every clip, joined to another or not.
pub fn check_ends(sound: &Envelope, in_: f64, out: f64) -> Vec<String> {
    let mut problems = Vec::new();
    if sound.speech_at(in_, true) {
        problems.push("starts inside a word".to_owned());
    }
    if sound.speech_at(out, false) {
        problems.push("ends inside a word".to_owned());
    }
    problems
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
    let mut warnings: Vec<String> = Vec::new();
    // Both tracks are looked at before either is changed: a locked one stops the cut whole.
    track(edit, plan.video_track, "video")?;
    track(edit, plan.audio_track, "audio")?;
    let mut removed = serde_json::Map::new();
    if plan.replace {
        let mut hand = Vec::new();
        for id in [plan.video_track, plan.audio_track] {
            let kind = if id == plan.video_track { "video" } else { "audio" };
            let items = track(edit, id, kind)?;
            let mut gone = Vec::new();
            for i in items.iter() {
                let x = i["id"].as_str().unwrap_or("").to_owned();
                taken.remove(&x);
                let set = by_hand(i);
                if !set.is_empty() {
                    hand.push(format!("{x} ({})", set.join(", ")));
                }
                gone.push(Value::String(x));
            }
            items.clear();
            removed.insert(id.to_owned(), Value::Array(gone));
        }
        if !hand.is_empty() {
            warnings.push(format!("--replace took off items with values the user set by hand: {}. Undo in Reelwright's Timeline brings them back.", hand.join("; ")));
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
    let mut problems: Vec<String> = Vec::new();
    let (mut videos, mut audios) = (Vec::new(), Vec::new());
    let mut asked: Vec<(f64, f64, String)> = Vec::new();
    let mut n = 0;
    for (k, spec) in plan.keep.iter().enumerate() {
        let keep = keep_in(spec, &words, &heard)?;
        let (a, b, text) = (keep.a, keep.b, keep.text.clone());
        warnings.extend(keep.notes.iter().map(|x| format!("passage {} ({spec}): {x}", k + 1)));
        // The recipe's rules, said when a cut departs from them (the user may have asked for it).
        if let Some((j, (_, _, other))) = asked.iter().enumerate().find(|(_, (pa, pb, _))| a < *pb - 0.01 && b > *pa + 0.01) {
            warnings.push(format!("passage {} ({spec}) overlaps passage {} ({other}): the words they share play twice.", k + 1, j + 1));
        } else if let Some((pa, _, other)) = asked.last().filter(|(pa, _, _)| a < *pa) {
            warnings.push(format!("passage {} ({spec}, from {a:.1} s) comes before passage {k} ({other}, from {pa:.1} s) in the recording: out of the speaker's own order.", k + 1));
        }
        asked.push((a, b, spec.clone()));
        // What the transcript has on each side of each cut: the snap keeps every word of the passage.
        let word_before = keep.first.and_then(|i| i.checked_sub(1)).map(|i| words[i].e);
        let word_after = keep.last.and_then(|i| words.get(i + 1)).map(|w| w.s);
        let i = sound.snap_in_by(a, Around { before: word_before, after: Some(keep.first.map_or(a, |i| words[i].s)) });
        let o = sound.snap_out_by(b, Around { before: Some(keep.last.map_or(b, |i| words[i].e)), after: word_after });
        ensure!(o.at > i.at, "The passage \"{spec}\" is shorter than a pause once snapped; give a longer range.");
        // On the source's frame grid, inside the pause the cut snapped to when a frame falls there.
        let fi = frame_in_quiet(rate, &i, true);
        let fo = frame_in_quiet(rate, &o, false).max(fi + 1);
        let (src_in, src_out) = (rate.seconds(fi), rate.seconds(fo));
        let len = src_out - src_in;
        // The sound starts early by the crossfade, into the pause before the first word: no
        // more room than the pause has, whole frames, and only where a clip is there to fade from.
        let pre = if t > 0.0 { rate.seconds(rate.floor(xf.min((src_in - i.lo).max(0.0)).min(src_in))) } else { 0.0 };
        loop {
            n += 1;
            if !taken.contains(&format!("cut{n}-v")) && !taken.contains(&format!("cut{n}-a")) {
                break;
            }
        }
        let (vid, aid) = (format!("cut{n}-v"), format!("cut{n}-a"));
        taken.insert(vid.clone());
        taken.insert(aid.clone());
        // Each clip's own start and end, whatever it joins: a word cut in half is a problem.
        let ends = check_ends(&sound, src_in - pre, src_out);
        problems.extend(ends.iter().map(|p| format!("{aid} ({spec}) {p}")));
        for (snap, end) in [(&i, "start"), (&o, "end")] {
            match snap.how {
                "dip" => warnings.push(format!("passage {} ({spec}): no pause at its {end}, only a dip of {:.0} ms between two words; the cut is tight. Keep the neighbouring sentence too, or listen to it.", k + 1, (snap.hi - snap.lo) * 1000.0)),
                "quietest" => warnings.push(format!("passage {} ({spec}): no pause within {SEARCH} s of its {end}; the cut is at the quietest moment there and may be inside a word. Listen to it.", k + 1)),
                _ if (snap.at - snap.asked).abs() > SEARCH + TAIL => warnings.push(format!("passage {} ({spec}): its {end} moved {:.0} ms to the nearest pause that keeps its words whole (a breath or another sound runs into the word there).", k + 1, (snap.at - snap.asked).abs() * 1000.0)),
                _ => {}
            }
        }
        // By the transcript's own times, a word of the passage the kept range misses whole, and
        // a word from outside it that the range holds whole.
        if let (Some(f), Some(l)) = (keep.first, keep.last) {
            let name = |w: &Word| format!("\"{}\" ({:.2}-{:.2} s)", w.w, w.s, w.e);
            let out: Vec<String> = words[f..=l].iter().filter(|w| w.e <= src_in + 0.01 || w.s >= src_out - 0.01).map(name).collect();
            if !out.is_empty() {
                warnings.push(format!("passage {} ({spec}): by the transcript's times the kept range {:.2}-{:.2} s leaves out {}. Listen to that end.", k + 1, src_in, src_out, out.join(", ")));
            }
            let extra: Vec<String> = words.iter().enumerate().filter(|(x, w)| (*x < f || *x > l) && w.s >= src_in - 0.01 && w.e <= src_out + 0.01).map(|(_, w)| name(w)).collect();
            if !extra.is_empty() {
                warnings.push(format!("passage {} ({spec}): by the transcript's times the kept range {:.2}-{:.2} s also takes in {} from outside the passage. Listen to that end.", k + 1, src_in, src_out, extra.join(", ")));
            }
        }
        if len < MIN_PASSAGE {
            warnings.push(format!("passage {} ({spec}) is {len:.1} s long: under {MIN_PASSAGE} s reads as a jump cut. Keep whole passages (long takes) unless the user asked for this.", k + 1));
        }
        videos.push(json!({"id": vid, "kind": "clip", "source": source, "in": src_in, "out": src_out, "at": t, "speed": 1.0, "volume_db": 0.0, "muted": false, "link": aid, "transition_in": null, "effects": {}}));
        let tr = if pre > 0.0 { json!({"type": "dissolve", "duration": pre}) } else { Value::Null };
        audios.push(json!({"id": aid, "kind": "clip", "source": source, "in": src_in - pre, "out": src_out, "at": t - pre, "speed": 1.0, "volume_db": 0.0, "muted": false, "link": vid, "transition_in": tr, "effects": {}}));
        segments.push(json!({"keep": spec, "clip": vid, "text": text, "asked": [round(a), round(b)], "kept": [round(src_in), round(src_out)],
            "in": {"moved_ms": ((src_in - a) * 1000.0).round(), "how": i.how}, "out": {"moved_ms": ((src_out - b) * 1000.0).round(), "how": o.how},
            "at": round(t), "crossfade_frames": rate.frames(pre), "problems": ends}));
        t += len;
    }
    // The joins this cut made (and the one onto what was there), checked on the waveform.
    let mut joins = Vec::new();
    let audio_now: Vec<Value> = track(edit, plan.audio_track, "audio")?.clone();
    let before = audio_now.iter().max_by(|a, b| item_end(a).total_cmp(&item_end(b))).cloned();
    let mut prev = before.filter(|p| (item_end(p) - start).abs() < 0.5 * rate.seconds(1));
    let mut prev_new = false;
    for a in &audios {
        if let Some(p) = &prev {
            let psrc = p["source"].as_str().unwrap_or("").to_owned();
            let pe = if psrc == source { sound.clone() } else { film.sound(&psrc)?.clone() };
            let overlap = (item_end(p) - a["at"].as_f64().unwrap_or(0.0)).max(0.0);
            let (dead, found) = check_join(&pe, p["out"].as_f64().unwrap_or(0.0), &sound, a["in"].as_f64().unwrap_or(0.0), overlap);
            // A half word on a clip this cut made is said above, as that clip's own end; dead air
            // is the join's, and so is the end of a clip that was already in the edit.
            let said_above = |x: &&String| x.contains("next clip starts") || (prev_new && x.contains("clip before ends"));
            problems.extend(found.iter().filter(|x| !said_above(x)).map(|x| format!("join {} / {}: {x}", p["id"].as_str().unwrap_or(""), a["id"].as_str().unwrap_or(""))));
            joins.push(Join { at: round(a["at"].as_f64().unwrap_or(0.0) + overlap), from: p["id"].as_str().unwrap_or("").into(), to: a["id"].as_str().unwrap_or("").into(), dead_air: dead, crossfade: round(overlap), problems: found });
        }
        prev = Some(a.clone());
        prev_new = true;
    }
    track(edit, plan.video_track, "video")?.extend(videos);
    track(edit, plan.audio_track, "audio")?.extend(audios);
    let took: usize = removed.values().map(|v| v.as_array().map_or(0, Vec::len)).sum();
    let summary = format!(
        "{}Cut {} passage{} of {} into {}/{}: {} long from {}; {} join{} and each clip's start and end checked, {}.{}",
        if took > 0 { format!("Took {took} item{} off {}/{} first. ", if took == 1 { "" } else { "s" }, plan.video_track, plan.audio_track) } else { String::new() },
        segments.len(),
        if segments.len() == 1 { "" } else { "s" },
        source,
        plan.video_track,
        plan.audio_track,
        clock(t - start),
        clock(start),
        joins.len(),
        if joins.len() == 1 { "" } else { "s" },
        if problems.is_empty() { "all clean".to_owned() } else { format!("{} problem{}: {}", problems.len(), if problems.len() == 1 { "" } else { "s" }, problems.join("; ")) },
        if warnings.is_empty() { String::new() } else { format!(" {} warning{} (read `warnings`).", warnings.len(), if warnings.len() == 1 { "" } else { "s" }) }
    );
    if !plan.dry_run {
        film.write_edit(edit)?;
    }
    Ok(json!({"ok": true, "summary": summary, "written": if plan.dry_run { Value::Null } else { json!("edit/timeline.json") },
        "segments": segments, "joins": joins, "length": round(t - start), "clean": problems.is_empty(), "problems": problems, "warnings": warnings, "removed": removed}))
}

/* ------------------------------------------------------------ joins */

/// One clip's own start or end, where no other clip meets it, and what is wrong there.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct OpenEnd {
    pub clip: String,
    /// "start" or "end".
    pub end: &'static str,
    /// Where it is on the edit, in seconds.
    pub at: f64,
    pub problems: Vec<String>,
}

/// Check every join in the edit's sound (each audio track's clips that meet or overlap, and the
/// silent gaps between them), and the start and end of footage sound that no clip meets: the
/// edit's first clip, its last, and a clip beside a gap (a clip linked to its picture; music and
/// sound effects are not speech and are left).
pub fn joins(film: &mut Film) -> Result<Value> {
    let edit = film.edit()?.context("The film has no edit yet (edit/timeline.json).")?;
    let fps = edit["fps"].as_f64().unwrap_or(30.0);
    let frame = Rate::of(fps).seconds(1);
    let mut out = Vec::new();
    let mut open = Vec::new();
    let mut checked_ends = 0;
    let mut skipped = Vec::new();
    for tr in edit["tracks"].as_array().into_iter().flatten().filter(|t| t["kind"] == "audio" && t["muted"] != true) {
        let mut clips: Vec<&Value> = tr["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "clip" && i["muted"] != true).collect();
        clips.sort_by(|a, b| a["at"].as_f64().unwrap_or(0.0).total_cmp(&b["at"].as_f64().unwrap_or(0.0)));
        let speed = |c: &Value| c["speed"].as_f64().unwrap_or(1.0);
        let meets = |p: &Value, n: &Value| n["at"].as_f64().unwrap_or(0.0) - item_end(p) <= 0.5 * frame;
        for (k, c) in clips.iter().enumerate() {
            let footage = c["link"].as_str().is_some_and(|l| !l.is_empty());
            let alone_before = k == 0 || !meets(clips[k - 1], c);
            let alone_after = k + 1 == clips.len() || !meets(c, clips[k + 1]);
            if !footage || !(alone_before || alone_after) {
                continue;
            }
            let id = c["id"].as_str().unwrap_or("").to_owned();
            if (speed(c) - 1.0).abs() > 1e-6 {
                skipped.push(format!("{id}: plays at another speed"));
                continue;
            }
            let env = match film.sound(c["source"].as_str().unwrap_or("")) {
                Ok(e) => e.clone(),
                Err(e) => {
                    skipped.push(format!("{id}: {e:#}"));
                    continue;
                }
            };
            let (in_, out_, at) = (c["in"].as_f64().unwrap_or(0.0), c["out"].as_f64().unwrap_or(0.0), c["at"].as_f64().unwrap_or(0.0));
            let found = check_ends(&env, in_, out_);
            for (alone, end, word, when) in [(alone_before, "start", "starts", at), (alone_after, "end", "ends", item_end(c))] {
                if alone {
                    checked_ends += 1;
                    let problems: Vec<String> = found.iter().filter(|p| p.starts_with(word)).map(|p| format!("the clip {p}")).collect();
                    if !problems.is_empty() {
                        open.push(OpenEnd { clip: id.clone(), end, at: round(when), problems });
                    }
                }
            }
        }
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
    let bad = out.iter().filter(|j| !j.problems.is_empty()).count() + open.len();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let what = format!("{} join{} and {checked_ends} clip start{} and end{} that nothing meets", out.len(), s(out.len()), s(checked_ends), s(checked_ends));
    let summary = if out.is_empty() && checked_ends == 0 {
        "No joins in the edit's sound.".to_owned()
    } else if bad == 0 {
        format!("{what}: all clean.")
    } else {
        format!("{what}: {bad} with problems.")
    };
    Ok(json!({"ok": true, "summary": summary, "clean": bad == 0, "joins": out, "ends": open, "skipped": skipped}))
}

/* ------------------------------------------------------------ look */

/// Set look values on video clips: `items` are ids, or `all`, or `source:<path>`. `set` holds
/// dotted effect paths and their JSON values (`color.lut`, `log`, `exposure`, ...). A value the
/// user set by hand (its path in the clip's `set_by_hand`) is left and said.
pub fn look(film: &Film, items: &str, set: &[(String, Value)], dry_run: bool) -> Result<Value> {
    ensure!(!set.is_empty(), "Say what to set: --lut, --log or --set path=value.");
    let mut edit = film.edit()?.context("The film has no edit yet (edit/timeline.json).")?;
    for (path, v) in set {
        if path == "color.lut"
            && let Some(lut) = v.as_str()
        {
            let lut = relative(lut)?;
            ensure!(film.dir.join(&lut).is_file(), "The LUT {lut} is not in the film.");
            ensure!(lut.to_lowercase().ends_with(".cube"), "A LUT is a .cube file.");
        }
    }
    let wanted: Option<HashSet<&str>> = (items != "all" && !items.starts_with("source:")).then(|| items.split(',').map(str::trim).collect());
    let by_source = items.strip_prefix("source:").map(|s| s.replace('\\', "/"));
    let (mut changed, mut kept) = (Vec::new(), Vec::new());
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
            if !it["effects"].is_object() {
                it["effects"] = json!({});
            }
            let by_hand: Vec<String> = it["effects"]["set_by_hand"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_owned)).collect();
            for (path, v) in set {
                if by_hand.iter().any(|p| p == path) {
                    kept.push(format!("{id} {path}"));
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
            }
            changed.push(id);
        }
    }
    if let Some(w) = &wanted {
        let missing: Vec<&&str> = w.iter().filter(|x| !changed.iter().any(|c| c == **x)).collect();
        ensure!(missing.is_empty(), "No video clip in the edit is called {:?}.", missing);
    }
    ensure!(!changed.is_empty(), "No video clip in the edit matched \"{items}\".");
    if !dry_run {
        film.write_edit(&edit)?;
    }
    let what = set.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ");
    Ok(json!({"ok": true, "summary": format!("Set {what} on {} clip{}.", changed.len(), if changed.len() == 1 { "" } else { "s" }), "clips": changed, "left_as_set_by_hand": kept}))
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
