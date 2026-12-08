//! Edit by transcript (0.7.0, docs/TIMELINE.md section 6): a clip's words,
//! cutting words out of a clip on the edit timeline, and suggested cuts
//! (filler words, long pauses).
//!
//! - Words come from the asset index (`asset-index.json`, written by
//!   `rw_core::assets`): Windows' own speech recognizer on this PC gives each
//!   recognised word its start and end in the source audio
//!   (`RecognizedWordUnit` audio ranges), so the times here are the
//!   recognizer's, not interpolated. Nothing leaves the computer.
//! - A cut works on `edit/timeline.json` as plain JSON (`serde_json::Value`),
//!   so unknown keys survive: the clip and its linked partner become pieces
//!   that skip the removed source ranges, later items close the gap (ripple),
//!   and audio pieces get 10 ms fades at the joins so a cut never clicks.
//! - A save follows the contract: the revision is the SHA-256 of the file's
//!   bytes, a stale `base` is refused, and the previous file is copied to
//!   `edit/.versions/timeline-<n>.json` first.
use crate::{Result, StudioError};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// One recognised word: its text and its start and end in the source, in seconds.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Word {
    pub w: String,
    pub s: f64,
    pub e: f64,
}

/// A suggested cut in source seconds, with the words (or the pause) it removes.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub s: f64,
    pub e: f64,
    pub text: String,
}

/// What a cut did, for the panel's message.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Cut {
    /// Seconds taken out of the timeline.
    pub removed: f64,
    /// Pieces the clip became (0 when nothing of it is left).
    pub pieces: usize,
}

/// The fade at each join, in seconds (Finish's `fade_in`/`fade_out` names).
pub const JOIN_FADE: f64 = 0.01;
/// What a pause keeps either side when it is shortened.
pub const PAUSE_KEEP: f64 = 0.15;
/// The default for "Remove pauses longer than ...", in seconds.
pub const PAUSE_DEFAULT: f64 = 1.0;
/// Less than this left between two cuts, or between a cut and the clip's
/// end, is a blip, not a piece: it goes too.
pub const MIN_KEEP: f64 = 0.1;

const INDEX: &str = "asset-index.json";
const TIMELINE: &str = "edit/timeline.json";
const MAX_JSON: u64 = 64 * 1024 * 1024;
const MAX_RANGES: usize = 10_000;

fn transcript_error(title: &str, detail: impl Into<String>, fix: &str) -> StudioError {
    StudioError::new("transcript", title, detail, fix)
}

fn read_capped(path: &Path, what: &str) -> Result<Vec<u8>> {
    let meta = fs::metadata(path).map_err(|e| StudioError::io(what, &e))?;
    if meta.len() > MAX_JSON {
        return Err(transcript_error("That file is too large", format!("{what}: it is larger than 64 MB."), "Check the film folder in Explorer."));
    }
    fs::read(path).map_err(|e| StudioError::io(what, &e))
}

/// A film-relative path as the timeline writes it: forward slashes, no `..`, one line.
fn relative_ok(source: &str) -> bool {
    !source.is_empty()
        && source.len() <= 1024
        && !source.contains('\\')
        && !source.starts_with('/')
        && !source.contains(':')
        && !source.chars().any(char::is_control)
        && source.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/* ------------------------------------------------------------ words */

/// The asset index row for `source` (`assets/...`), as `rw_core::assets` wrote it.
fn index_row(film: &Path, source: &str) -> Result<Value> {
    if !relative_ok(source) {
        return Err(StudioError::refused("That clip is not a file in this film."));
    }
    let path = film.join(INDEX);
    if !path.is_file() {
        return Err(transcript_error(
            "This film has no asset index yet",
            "Words come from the footage dropped into the film's assets, once they are indexed.",
            "Open the Assets dock and refresh it, then try again.",
        ));
    }
    let index: Value = serde_json::from_slice(&read_capped(&path, "Reading the asset index")?)
        .map_err(|_| transcript_error("The asset index could not be read", "asset-index.json is not the index Reelwright writes.", "Open the Assets dock and refresh it."))?;
    index["assets"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["file"].as_str() == Some(source)))
        .cloned()
        .ok_or_else(|| {
            transcript_error(
                "This clip has no words to edit",
                "Words come from footage dropped into the film's assets, and this clip is not one of them.",
                "Drop the footage into the Assets dock, then use it on the timeline.",
            )
        })
}

/// A row's words in seconds. `no_speech` and `not_applicable` give none; a
/// transcript that could not be made is refused with what to do.
pub fn words_from_row(row: &Value) -> Result<Vec<Word>> {
    let t = &row["transcript"];
    match t["status"].as_str() {
        Some("ready" | "no_speech" | "not_applicable") => (),
        _ => {
            return Err(transcript_error(
                "This clip has no transcript yet",
                "Windows speech recognition did not finish on this clip.",
                "Add English (United States) speech in Windows Settings > Time & language > Speech, then refresh the Assets dock.",
            ));
        }
    }
    let mut out = Vec::new();
    for w in t["words"].as_array().into_iter().flatten() {
        let (Some(text), Some(s), Some(e)) = (w["text"].as_str(), w["start_ms"].as_u64(), w["end_ms"].as_u64()) else { continue };
        let text = text.trim();
        if text.is_empty() || e <= s {
            continue;
        }
        out.push(Word { w: text.to_owned(), s: s as f64 / 1000.0, e: e as f64 / 1000.0 });
    }
    out.sort_by(|a, b| a.s.total_cmp(&b.s));
    Ok(out)
}

/// `transcript_words`: `[{ w, s, e }]` for a clip's source, from the asset index.
pub fn words(film: &Path, source: &str) -> Result<Vec<Word>> {
    words_from_row(&index_row(film, source)?)
}

/// The source's frame rate as the asset index gives it (video only).
fn source_fps(film: &Path, source: &str) -> Option<f64> {
    index_row(film, source).ok()?["fps"].as_f64().filter(|f| f.is_finite() && *f > 0.0)
}

/* ------------------------------------------------------------ suggestions */

fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase()
}

/// Ends a clause: a pause of PAUSE_KEEP or more, or punctuation on the word.
fn breaks_after(words: &[Word], i: usize) -> bool {
    let w = &words[i];
    w.w.ends_with([',', '.', '?', '!', ';', ':']) || words.get(i + 1).is_none_or(|n| n.s - w.e >= PAUSE_KEEP)
}

/// Filler words, conservatively: um, uh, er, ah (and their drawn-out
/// spellings) as whole words; "you know" and "I mean" only when they stand
/// apart, with a pause or punctuation before and after ("Do you know the way"
/// is left alone).
pub fn suggest_fillers(words: &[Word]) -> Vec<Suggestion> {
    const SINGLE: [&str; 9] = ["um", "umm", "uh", "uhh", "uhm", "er", "erm", "ah", "ahh"];
    const PAIRS: [(&str, &str); 2] = [("you", "know"), ("i", "mean")];
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = plain(&words[i].w);
        if SINGLE.contains(&w.as_str()) {
            out.push(Suggestion { s: words[i].s, e: words[i].e, text: words[i].w.clone() });
            i += 1;
            continue;
        }
        if let Some(next) = words.get(i + 1)
            && PAIRS.contains(&(w.as_str(), plain(&next.w).as_str()))
            && (i == 0 || breaks_after(words, i - 1))
            && breaks_after(words, i + 1)
            && !words[i].w.ends_with([',', '.', '?', '!'])
        {
            out.push(Suggestion { s: words[i].s, e: next.e, text: format!("{} {}", words[i].w, next.w) });
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

/// Pauses between words longer than `threshold` seconds, shortened to keep
/// PAUSE_KEEP either side.
pub fn suggest_pauses(words: &[Word], threshold: f64) -> Vec<Suggestion> {
    let threshold = threshold.max(2.0 * PAUSE_KEEP);
    words
        .windows(2)
        .filter(|p| p[1].s - p[0].e > threshold)
        .map(|p| {
            let (s, e) = (p[0].e + PAUSE_KEEP, p[1].s - PAUSE_KEEP);
            Suggestion { s: round(s), e: round(e), text: format!("{:.1} s pause", p[1].s - p[0].e) }
        })
        .filter(|g| g.e - g.s > 0.05)
        .collect()
}

/// `transcript_suggest`: `"filler"` or `"silence"` (with `threshold`, seconds).
pub fn suggest(film: &Path, source: &str, kind: &str, threshold: Option<f64>) -> Result<Vec<Suggestion>> {
    let words = words(film, source)?;
    match kind {
        "filler" => Ok(suggest_fillers(&words)),
        "silence" => {
            let t = threshold.unwrap_or(PAUSE_DEFAULT);
            if !t.is_finite() || t <= 0.0 || t > 60.0 {
                return Err(StudioError::refused("Choose a pause length between 0.3 and 60 seconds."));
            }
            Ok(suggest_pauses(&words, t))
        }
        _ => Err(StudioError::refused("Reelwright can suggest filler words or pauses.")),
    }
}

/* ------------------------------------------------------------ the cut */

fn round(x: f64) -> f64 {
    let r = (x * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}

/// 29.97 means 30000/1001 (and the other NTSC rates likewise), as the contract says.
fn exact_rate(fps: f64) -> f64 {
    for (nominal, exact) in [(23.976, 24000.0 / 1001.0), (29.97, 30000.0 / 1001.0), (47.952, 48000.0 / 1001.0), (59.94, 60000.0 / 1001.0), (119.88, 120000.0 / 1001.0)] {
        if (fps - nominal).abs() < 0.005 {
            return exact;
        }
    }
    fps
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v[key].as_f64().filter(|x| x.is_finite())
}

/// Where an item ends on the timeline.
fn item_end(item: &Value) -> f64 {
    let at = num(item, "at").unwrap_or(0.0);
    if item["kind"] == "clip" {
        let speed = num(item, "speed").filter(|s| *s > 0.0).unwrap_or(1.0);
        at + (num(item, "out").unwrap_or(0.0) - num(item, "in").unwrap_or(0.0)).max(0.0) / speed
    } else {
        at + num(item, "duration").unwrap_or(0.0).max(0.0)
    }
}

fn find(tl: &Value, id: &str) -> Option<(usize, usize)> {
    tl["tracks"].as_array()?.iter().enumerate().find_map(|(t, track)| {
        track["items"].as_array()?.iter().position(|i| i["id"].as_str() == Some(id)).map(|i| (t, i))
    })
}

fn locked(tl: &Value, track: usize) -> bool {
    tl["tracks"][track]["locked"] == true
}

/// Timeline seconds removed before `x`.
fn shift(x: f64, cuts: &[(f64, f64)]) -> f64 {
    cuts.iter().map(|(a, b)| (x - a).clamp(0.0, b - a)).sum()
}

/// A clip being replaced: where it was, and its numbers.
struct Target {
    track: usize,
    id: String,
    item: Value,
    audio: bool,
    at: f64,
    inn: f64,
    out: f64,
    speed: f64,
    end: f64,
}

impl Target {
    fn read(tl: &Value, (track, index): (usize, usize)) -> Result<Self> {
        let item = tl["tracks"][track]["items"][index].clone();
        let bad = || transcript_error("This clip's times are not ones Reelwright can cut", "Its in, out, at or speed is missing or out of range.", "Undo the last change to the edit, then try again.");
        if item["kind"] != "clip" {
            return Err(transcript_error("Only clips have words", "Titles and pictures have no sound to cut.", "Select a clip on the timeline."));
        }
        let (at, inn, out) = (num(&item, "at").ok_or_else(bad)?, num(&item, "in").ok_or_else(bad)?, num(&item, "out").ok_or_else(bad)?);
        let speed = match item.get("speed") {
            None | Some(Value::Null) => 1.0,
            Some(s) => s.as_f64().filter(|s| s.is_finite() && *s > 0.0).ok_or_else(bad)?,
        };
        if out <= inn || inn < 0.0 || at < 0.0 {
            return Err(bad());
        }
        if locked(tl, track) {
            return Err(transcript_error("This clip's track is locked", "A locked track is not changed by a cut.", "Unlock the track in the Edit dock, then try again."));
        }
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let audio = tl["tracks"][track]["kind"] == "audio";
        Ok(Self { track, id, audio, at, inn, out, speed, end: at + (out - inn) / speed, item })
    }

    /// Source ranges as timeline stretches of this clip: clamped to it,
    /// snapped to the source's frames (`sf` a second), merged when less than
    /// MIN_KEEP (or a frame) would be left between them or at its ends.
    fn cuts(&self, remove: &[(f64, f64)], sf: f64) -> Vec<(f64, f64)> {
        let (inn, out) = (self.inn, self.out);
        let frame = 1.0 / sf;
        let min_keep = MIN_KEEP.max(frame) - 1e-6;
        let snap = |x: f64| ((x * sf).round() / sf).clamp(inn, out);
        let mut ranges: Vec<(f64, f64)> = remove.iter().map(|&(a, b)| (snap(a), snap(b))).filter(|(a, b)| b - a >= frame * 0.5).collect();
        ranges.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (a, b) in ranges {
            match merged.last_mut() {
                Some(last) if a - last.1 < min_keep => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        if let Some(first) = merged.first_mut()
            && first.0 - inn < min_keep
        {
            first.0 = inn;
        }
        if let Some(last) = merged.last_mut()
            && out - last.1 < min_keep
        {
            last.1 = out;
        }
        merged.iter().map(|(a, b)| (self.at + (a - inn) / self.speed, self.at + (b - inn) / self.speed)).collect()
    }

    /// The pieces of this clip that survive the timeline cuts, before ripple: `(x0, x1)`.
    fn keeps(&self, cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut from = self.at;
        for &(a, b) in cuts {
            if b <= from || a >= self.end {
                continue;
            }
            if a > from {
                out.push((from, a));
            }
            from = from.max(b);
        }
        if from < self.end {
            out.push((from, self.end));
        }
        // A piece shorter than a millisecond is rounding, not picture.
        out.retain(|(a, b)| b - a >= 1e-3);
        out
    }
}

/// The clip at `pos` and the pieces an earlier cut made of the same take
/// beside it: clips on its track from the same source at the same speed,
/// end to end, each later in the source than the one before (so a take
/// placed twice on purpose is not one run). In timeline order.
pub fn run(tl: &Value, (track, index): (usize, usize)) -> Vec<(usize, usize)> {
    let Some(items) = tl["tracks"][track]["items"].as_array() else { return vec![] };
    let me = &items[index];
    let speed = |i: &Value| num(i, "speed").unwrap_or(1.0);
    let mut order: Vec<usize> = (0..items.len())
        .filter(|&i| items[i]["kind"] == "clip" && items[i]["source"] == me["source"] && (speed(&items[i]) - speed(me)).abs() < 1e-9)
        .collect();
    order.sort_by(|&a, &b| num(&items[a], "at").unwrap_or(0.0).total_cmp(&num(&items[b], "at").unwrap_or(0.0)));
    let Some(k) = order.iter().position(|&i| i == index) else { return vec![(track, index)] };
    let joined = |a: usize, b: usize| {
        let (a, b) = (&items[a], &items[b]);
        (item_end(a) - num(b, "at").unwrap_or(f64::NAN)).abs() < 1e-3 && num(b, "in").unwrap_or(f64::NAN) >= num(a, "out").unwrap_or(f64::NAN) - 1e-6
    };
    let (mut lo, mut hi) = (k, k);
    while lo > 0 && joined(order[lo - 1], order[lo]) {
        lo -= 1;
    }
    while hi + 1 < order.len() && joined(order[hi], order[hi + 1]) {
        hi += 1;
    }
    order[lo..=hi].iter().map(|&i| (track, i)).collect()
}

/// A new piece's id: the clip's id with the next free `-<n>` (a piece of
/// `talk-2` is `talk-3`, not `talk-2-2`).
fn fresh_id(id: &str, taken: &mut std::collections::HashSet<String>) -> String {
    let base = match id.rsplit_once('-') {
        Some((stem, n)) if !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => id,
    };
    let mut k = 2;
    loop {
        let id = format!("{base}-{k}");
        if taken.insert(id.clone()) {
            return id;
        }
        k += 1;
    }
}

fn set_effect(item: &mut Value, key: &str, value: f64) {
    if !item["effects"].is_object() {
        item["effects"] = json!({});
    }
    item["effects"][key] = json!(value);
}

/// Cut source ranges `remove` (seconds, `[start, end]`) out of clip `item`
/// on `timeline` (contract format, version 1): out of the clip, the pieces
/// an earlier cut made of the same take beside it ([`run`]), and each one's
/// linked partner, in one change.
///
/// Ranges are clamped to each piece, snapped to the source's frames
/// (`source_fps`, else the timeline's), and merged when they overlap, touch
/// or leave less than MIN_KEEP (or a frame) between them. Each clip becomes
/// the pieces that skip them; a linked partner loses the same stretch of
/// timeline, so picture and sound stay in sync (and a split edit keeps its
/// overhang). Every later item on an unlocked track moves earlier by the time
/// removed before it, but never onto the item before it on its track;
/// markers move too. Audio pieces get JOIN_FADE fades at the joins; video
/// pieces lose any fade at a join. Nothing left of a clip removes it (and
/// its partner).
pub fn cut_timeline(tl: &mut Value, item: &str, remove: &[[f64; 2]], source_fps: Option<f64>) -> Result<Cut> {
    if tl["version"] != 1 || !tl["tracks"].is_array() {
        return Err(transcript_error("The edit is not one this Reelwright reads", "edit/timeline.json is not version 1 of the timeline format.", "Update Reelwright, then try again."));
    }
    if remove.is_empty() || remove.len() > MAX_RANGES {
        return Err(StudioError::refused("Select some words to cut."));
    }
    if remove.iter().flatten().any(|x| !x.is_finite()) {
        return Err(StudioError::refused("Those times are not numbers."));
    }
    let remove: Vec<(f64, f64)> = remove.iter().map(|&[a, b]| (a.min(b), a.max(b))).collect();
    let fps = exact_rate(num(tl, "fps").filter(|f| *f > 0.0).unwrap_or(30.0));
    let sf = exact_rate(source_fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(fps));
    let pos = find(tl, item).ok_or_else(|| {
        transcript_error("That clip is not on the timeline any more", "The edit changed since the words were shown.", "Select the clip again.")
    })?;
    // The run's clips, each followed by its linked partner on another track.
    let mut targets: Vec<Target> = Vec::new();
    let mut pairs: Vec<(usize, Option<usize>)> = Vec::new();
    let mut cuts: Vec<(f64, f64)> = Vec::new();
    for p in run(tl, pos) {
        let t = Target::read(tl, p)?;
        cuts.extend(t.cuts(&remove, sf));
        let partner = match t.item["link"].as_str().and_then(|l| find(tl, l)) {
            Some(q) if q.0 != t.track => Some(Target::read(tl, q)?),
            _ => None,
        };
        targets.push(t);
        let i = targets.len() - 1;
        pairs.push((i, partner.map(|q| {
            targets.push(q);
            i + 1
        })));
    }
    if cuts.is_empty() {
        return Err(transcript_error("Nothing to cut there", "The selected words are not inside this clip, or are shorter than a frame.", "Select words in this clip's transcript."));
    }
    cuts.sort_by(|x, y| x.0.total_cmp(&y.0));
    let removed: f64 = cuts.iter().map(|(a, b)| b - a).sum();

    let mut taken: std::collections::HashSet<String> = tl["tracks"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|t| t["items"].as_array().into_iter().flatten())
        .filter_map(|i| i["id"].as_str().map(str::to_owned))
        .collect();

    // Build each target's pieces.
    let mut built: Vec<Vec<Value>> = Vec::new();
    for t in &targets {
        let keeps = t.keeps(&cuts);
        let pieces = keeps
            .iter()
            .enumerate()
            .map(|(k, &(x0, x1))| {
                let mut p = t.item.clone();
                p["id"] = json!(if k == 0 { t.id.clone() } else { fresh_id(&t.id, &mut taken) });
                p["in"] = json!(round(t.inn + (x0 - t.at) * t.speed));
                p["out"] = json!(round(t.inn + (x1 - t.at) * t.speed));
                p["at"] = json!(round(x0 - shift(x0, &cuts)));
                if k > 0 {
                    p["transition_in"] = Value::Null;
                }
                let (join_in, join_out) = (x0 > t.at + 1e-9, x1 < t.end - 1e-9);
                if t.audio {
                    if join_in {
                        set_effect(&mut p, "fade_in", JOIN_FADE);
                    }
                    if join_out {
                        set_effect(&mut p, "fade_out", JOIN_FADE);
                    }
                } else {
                    for (join, key) in [(join_in, "fade_in"), (join_out, "fade_out")] {
                        if join && p["effects"].get(key).is_some() {
                            set_effect(&mut p, key, 0.0);
                        }
                    }
                }
                p
            })
            .collect::<Vec<_>>();
        built.push(pieces);
    }

    // Link each picture piece to the sound piece it overlaps most, one to one.
    for &(i, partner) in &pairs {
        let Some(j) = partner else { continue };
        let (lo, hi) = built.split_at_mut(j);
        let (a, b) = (&mut lo[i], &mut hi[0]);
        for p in a.iter_mut().chain(b.iter_mut()) {
            p["link"] = Value::Null;
        }
        let span = |p: &Value| (num(p, "at").unwrap_or(0.0), item_end(p));
        let mut used = vec![false; b.len()];
        for pa in a.iter_mut() {
            let (a0, a1) = span(pa);
            let best = b
                .iter()
                .enumerate()
                .filter(|(j, _)| !used[*j])
                .map(|(j, pb)| {
                    let (b0, b1) = span(pb);
                    (j, a1.min(b1) - a0.max(b0))
                })
                .filter(|(_, overlap)| *overlap > 1e-6)
                .max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((j, _)) = best {
                used[j] = true;
                pa["link"] = b[j]["id"].clone();
                b[j]["link"] = pa["id"].clone();
            }
        }
    }

    // Replace the clips with their pieces, then ripple every unlocked track.
    let replaced: Vec<(usize, String, f64, f64)> = targets.iter().map(|t| (t.track, t.id.clone(), t.at, t.end)).collect();
    let new_ids: std::collections::HashSet<String> = built.iter().flatten().filter_map(|p| p["id"].as_str().map(str::to_owned)).collect();
    let tracks = tl["tracks"].as_array_mut().expect("checked above");
    for (ti, track) in tracks.iter_mut().enumerate() {
        if track["locked"] == true {
            continue;
        }
        let Some(items) = track["items"].as_array_mut() else { continue };
        let mut next: Vec<Value> = Vec::with_capacity(items.len());
        for it in items.drain(..) {
            let id = it["id"].as_str().unwrap_or_default();
            if let Some(k) = replaced.iter().position(|(t, rid, ..)| *t == ti && rid == id) {
                next.extend(built[k].iter().cloned());
                continue;
            }
            let mut it = it;
            let at = num(&it, "at").unwrap_or(0.0);
            // An item overlapping a replaced clip's tail (its transition) moves with that clip's end.
            let x = replaced.iter().filter(|(t, _, a, e)| *t == ti && at > *a && at < *e).map(|(_, _, _, e)| *e).fold(at, f64::max);
            let moved = shift(x, &cuts);
            if moved > 0.0 {
                it["at"] = json!(round(at - moved));
            }
            next.push(it);
        }
        // Never onto the item before: keep a transition's overlap, no more.
        let mut order: Vec<usize> = (0..next.len()).collect();
        order.sort_by(|&a, &b| num(&next[a], "at").unwrap_or(0.0).total_cmp(&num(&next[b], "at").unwrap_or(0.0)));
        let mut prev_end: Option<f64> = None;
        for &i in &order {
            let it = &mut next[i];
            let at = num(it, "at").unwrap_or(0.0);
            let is_new = it["id"].as_str().is_some_and(|id| new_ids.contains(id));
            if let Some(pe) = prev_end
                && !is_new
            {
                let allowance = num(&it["transition_in"], "duration").unwrap_or(0.0).max(0.0);
                if at < pe - allowance - 1e-6 {
                    it["at"] = json!(round(pe - allowance));
                }
            }
            prev_end = Some(prev_end.map_or(item_end(it), |pe: f64| pe.max(item_end(it))));
        }
        *items = next;
    }
    if let Some(markers) = tl["markers"].as_array_mut() {
        for m in markers {
            if let Some(at) = num(m, "at") {
                m["at"] = json!(round(at - shift(at, &cuts)));
            }
        }
    }
    Ok(Cut { removed: round(removed), pieces: pairs.iter().map(|&(i, _)| built[i].len()).sum() })
}

/* ------------------------------------------------------------ the file */

/// The contract's revision: lowercase SHA-256 hex of the file's bytes.
pub fn revision(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// One read-modify-write of a timeline at a time in this process.
static SAVING: Mutex<()> = Mutex::new(());

/// The next `edit/.versions/timeline-<n>.json`: one past the highest there.
fn next_version(dir: &Path) -> PathBuf {
    let n = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_prefix("timeline-")?.strip_suffix(".json")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    dir.join(format!("timeline-{}.json", n + 1))
}

/// Save `timeline` over `edit/timeline.json`, which held `before` when it was
/// read: refused when it changed since; the old bytes go to `.versions` first.
fn save(film: &Path, before: &[u8], timeline: &Value) -> Result<String> {
    let path = film.join(TIMELINE);
    let edit = path.parent().expect("edit folder");
    let stale = || StudioError::new("refused", "The edit changed since you opened it", "The chat or another window saved the timeline first.", "The edit reloads; make the cut again.");
    if read_capped(&path, "Reading the edit")? != before {
        return Err(stale());
    }
    let versions = edit.join(".versions");
    fs::create_dir_all(&versions).map_err(|e| StudioError::io("Making the edit's versions folder", &e))?;
    let keep = next_version(&versions);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&keep)
        .and_then(|mut f| f.write_all(before).and_then(|()| f.sync_all()))
        .map_err(|e| StudioError::io("Keeping the previous edit", &e))?;
    let mut bytes = serde_json::to_vec_pretty(timeline).expect("a JSON value serialises");
    bytes.push(b'\n');
    let mut temp = tempfile::NamedTempFile::new_in(edit).map_err(|e| StudioError::io("Saving the edit", &e))?;
    temp.write_all(&bytes).and_then(|()| temp.as_file().sync_all()).map_err(|e| StudioError::io("Saving the edit", &e))?;
    temp.persist(&path).map_err(|e| StudioError::io("Saving the edit", &e.error))?;
    Ok(revision(&bytes))
}

/// `transcript_cut`: cut `remove` (source ranges) out of clip `item` on the
/// film's timeline and save it. With `base`, refused when the file is no
/// longer that revision. Returns `{ timeline, revision, removed, pieces }`.
pub fn cut(film: &Path, item: &str, remove: &[[f64; 2]], base: Option<&str>) -> Result<Value> {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let path = film.join(TIMELINE);
    if !path.is_file() {
        return Err(transcript_error("This film has no edit yet", "Cutting words changes the edit timeline, and the film does not have one.", "Open the Edit dock to start the edit, then try again."));
    }
    let before = read_capped(&path, "Reading the edit")?;
    if base.is_some_and(|b| b != revision(&before)) {
        return Err(StudioError::new("refused", "The edit changed since you opened it", "The chat or another window saved the timeline first.", "The edit reloads; make the cut again."));
    }
    let mut timeline: Value = serde_json::from_slice(&before).map_err(|_| {
        transcript_error("The edit could not be read", "edit/timeline.json is not valid JSON.", "Undo the last change to the edit, then try again.")
    })?;
    let fps = find(&timeline, item).and_then(|(t, i)| timeline["tracks"][t]["items"][i]["source"].as_str().map(str::to_owned)).and_then(|s| source_fps(film, &s));
    let done = cut_timeline(&mut timeline, item, remove, fps)?;
    let revision = save(film, &before, &timeline)?;
    Ok(json!({ "timeline": timeline, "revision": revision, "removed": done.removed, "pieces": done.pieces }))
}

#[cfg(test)]
mod tests;
