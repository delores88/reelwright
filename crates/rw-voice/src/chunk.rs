//! Sentence splitting and chunk grouping, ported from scripts/tts_ming.py
//! (word_count, split_sentences, split_long_sentence, build_chunks).
//!
//! The films call it with max_words 60, min_words 6, sentence_max_words 60 on one
//! sentence at a time, so in practice every call yields one chunk; the full logic is
//! kept so a longer sentence splits exactly where the Python did.

use crate::error::VoiceError;
use regex::Regex;

const ABBREV: [&str; 25] = [
    "e.g.", "i.e.", "etc.", "vs.", "Mr.", "Mrs.", "Ms.", "Dr.", "St.", "No.", "approx.", "Inc.", "Ltd.", "Jan.", "Feb.",
    "Mar.", "Apr.", "Jun.", "Jul.", "Aug.", "Sep.", "Sept.", "Oct.", "Nov.", "Dec.",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    Paragraph,
    Sentence,
    Clause,
    End,
}

impl Boundary {
    pub fn pause_ms(self) -> u32 {
        match self {
            Boundary::Paragraph => 340,
            Boundary::Sentence => 260,
            Boundary::Clause => 190,
            Boundary::End => 0,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Boundary::Paragraph => "paragraph",
            Boundary::Sentence => "sentence",
            Boundary::Clause => "clause",
            Boundary::End => "end",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Chunk {
    pub text: String,
    pub boundary: Boundary,
}

pub fn word_count(text: &str) -> usize {
    let w = Regex::new(r"[A-Za-z0-9]+(?:['\-][A-Za-z0-9]+)*").unwrap();
    w.find_iter(text).count() + text.chars().filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c)).count()
}

fn placeholder(ab: &str, i: usize) -> String {
    ab.replace('.', &format!("\u{0}{i}\u{0}"))
}

pub fn split_sentences(paragraph: &str) -> Vec<String> {
    let mut protected = paragraph.to_string();
    for (i, ab) in ABBREV.iter().enumerate() {
        protected = protected.replace(ab, &placeholder(ab, i));
    }
    // Reference pattern: (?<=[.!?])[closing quotes or brackets]*\s+(?=[opening quote]?[A-Z0-9 or CJK]).
    // The reference drops the closers it matches at the break; here they are captured and stay
    // with the sentence they close, so no character of the text is lost.
    let re = fancy_regex::Regex::new(
        "(?<=[.!?\u{3002}\u{ff01}\u{ff1f}])([\"'\u{201d}\u{2019})\\]]*)\\s+(?=[\"'\u{201c}\u{2018}(\\[]?[A-Z0-9\u{4e00}-\u{9fff}])",
    )
    .unwrap();
    let mut parts = Vec::new();
    let mut last = 0;
    for c in re.captures_iter(&protected).flatten() {
        let (m, closers) = (c.get(0).unwrap(), c.get(1).unwrap());
        parts.push(protected[last..closers.end()].to_string());
        last = m.end();
    }
    parts.push(protected[last..].to_string());
    parts
        .into_iter()
        .map(|mut p| {
            for (i, ab) in ABBREV.iter().enumerate() {
                p = p.replace(&placeholder(ab, i), ab);
            }
            p.trim().to_string()
        })
        .filter(|p| !p.is_empty())
        .collect()
}

/// Split an over-long sentence at clause punctuation (never mid-word).
pub fn split_long_sentence(sentence: &str, max_words: usize) -> Vec<String> {
    if word_count(sentence) <= max_words {
        return vec![sentence.to_string()];
    }
    // re.split(r"(?<=[,;:—–])\s+", sentence)
    let re = fancy_regex::Regex::new("(?<=[,;:\u{2014}\u{2013}])\\s+").unwrap();
    let mut clauses = Vec::new();
    let mut last = 0;
    for m in re.find_iter(sentence).flatten() {
        clauses.push(&sentence[last..m.start()]);
        last = m.end();
    }
    clauses.push(&sentence[last..]);
    let mut pieces: Vec<String> = Vec::new();
    let mut cur = String::new();
    for cl in clauses {
        if word_count(cl) > max_words {
            // last resort: word windows
            if !cur.is_empty() {
                pieces.push(std::mem::take(&mut cur));
            }
            let words: Vec<&str> = cl.split_whitespace().collect();
            for w in words.chunks(max_words) {
                pieces.push(w.join(" "));
            }
            continue;
        }
        let cand = if cur.is_empty() { cl.to_string() } else { format!("{cur} {cl}").trim().to_string() };
        if word_count(&cand) <= max_words {
            cur = cand;
        } else {
            pieces.push(std::mem::take(&mut cur));
            cur = cl.to_string();
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    pieces
}

/// Group whole sentences into chunks of at most `max_words` words.
pub fn build_chunks(text: &str, max_words: usize, min_words: usize, sentence_max_words: usize) -> Vec<Chunk> {
    let para_re = Regex::new(r"\n\s*\n").unwrap();
    let ws = Regex::new(r"\s+").unwrap();
    let paragraphs: Vec<String> = para_re.split(text).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    let mut chunks = Vec::new();
    for (pi, para) in paragraphs.iter().enumerate() {
        let para = ws.replace_all(para, " ");
        let mut units: Vec<(String, Boundary)> = Vec::new();
        for s in split_sentences(&para) {
            let pieces = split_long_sentence(&s, max_words.max(sentence_max_words));
            let n = pieces.len();
            for (j, piece) in pieces.into_iter().enumerate() {
                units.push((piece, if j + 1 < n { Boundary::Clause } else { Boundary::Sentence }));
            }
        }
        let mut group: Vec<(String, Boundary)> = Vec::new();
        let mut gw = 0;
        let mut para_chunks: Vec<Vec<(String, Boundary)>> = Vec::new();
        for (utext, kind) in units {
            let w = word_count(&utext);
            if !group.is_empty() && (gw + w > max_words || group.last().unwrap().1 == Boundary::Clause) {
                para_chunks.push(std::mem::take(&mut group));
                gw = 0;
            }
            group.push((utext, kind));
            gw += w;
        }
        if !group.is_empty() {
            let merge = para_chunks.last().is_some_and(|last| {
                gw < min_words
                    && last.last().unwrap().1 != Boundary::Clause
                    && last.iter().map(|(t, _)| word_count(t)).sum::<usize>() + gw <= max_words + 6
            });
            if merge {
                para_chunks.last_mut().unwrap().extend(group);
            } else {
                para_chunks.push(group);
            }
        }
        let n = para_chunks.len();
        for (ci, g) in para_chunks.into_iter().enumerate() {
            let mut kind = g.last().unwrap().1;
            if ci + 1 == n {
                kind = if pi + 1 < paragraphs.len() { Boundary::Paragraph } else { Boundary::End };
            }
            chunks.push(Chunk { text: g.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join(" "), boundary: kind });
        }
    }
    chunks
}

/// Split a scene's narration into the sentences that are voiced one take each.
///
/// Cue markers `{name}` are removed and whitespace collapsed (as v3_takes.py does). A sentence
/// ends at `.`, `?` or `!` (with any closing quotes or brackets) followed by whitespace or the
/// end of the text. That is the film scripts' rule, `[^.?!]+[.?!]+(?:\s|$)`, with its holes
/// closed: a point inside a figure ("3.5") is not an end; an abbreviation from the list
/// tts_ming.py protects ("e.g.", "Dr.") or a run of initials ("U.S.", "J.") is not an end; and
/// text after the last end mark is kept as a final sentence. The result is checked: every
/// non-space character of the narration must be in exactly one sentence, or this is an error.
///
/// Returns the cleaned narration and its sentences.
pub fn split_script(narration: &str) -> anyhow::Result<(String, Vec<String>)> {
    let cue = Regex::new(r"\{[A-Za-z0-9_\-]+<?\}").unwrap();
    let ws = Regex::new(r"\s+").unwrap();
    let clean = ws.replace_all(&cue.replace_all(narration, ""), " ").trim().to_string();
    let chars: Vec<(usize, char)> = clean.char_indices().collect();
    let is_end = |c: char| matches!(c, '.' | '?' | '!' | '\u{3002}' | '\u{ff01}' | '\u{ff1f}');
    let is_closer = |c: char| matches!(c, '"' | '\'' | '\u{201d}' | '\u{2019}' | ')' | ']');
    let is_opener = |c: char| matches!(c, '"' | '\'' | '\u{201c}' | '\u{2018}' | '(' | '[');
    let mut sents: Vec<String> = Vec::new();
    let mut start = 0; // byte offset where the current sentence begins
    let mut i = 0;
    while i < chars.len() {
        if !is_end(chars[i].1) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && is_end(chars[j].1) {
            j += 1;
        }
        let marks_end = if j < chars.len() { chars[j].0 } else { clean.len() };
        while j < chars.len() && is_closer(chars[j].1) {
            j += 1;
        }
        let at_end = j == chars.len();
        if at_end || chars[j].1.is_whitespace() {
            let end_byte = if at_end { clean.len() } else { chars[j].0 };
            // the word that carries the end mark, e.g. "Dr." or "U.S."
            let word_start = clean[start..marks_end].rfind(char::is_whitespace).map_or(start, |w| start + w + 1);
            let word = clean[word_start..marks_end].trim_start_matches(is_opener);
            let initials = word.len() >= 2 && word.chars().enumerate().all(|(k, c)| if k % 2 == 0 { c.is_alphabetic() } else { c == '.' });
            if at_end || !(ABBREV.contains(&word) || initials) {
                let s = clean[start..end_byte].trim();
                if !s.is_empty() {
                    sents.push(s.to_string());
                }
                start = end_byte;
            }
        }
        i = j;
    }
    let tail = clean[start..].trim();
    if !tail.is_empty() {
        sents.push(tail.to_string()); // no end mark: still narration
    }
    let squeeze = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    if squeeze(&sents.concat()) != squeeze(&clean) {
        return Err(VoiceError::SplitLostText { narration: clean }.into());
    }
    Ok((clean, sents))
}
