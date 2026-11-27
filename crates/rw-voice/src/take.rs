//! One take of one sentence, the way the films made it: scripts/v3_takes.py calling
//! scripts/tts_ming.py with `--sentence-max-words 60 --max-words 60 --take-seed S`.
//!
//! chunks -> per chunk: seed S + chunk index (+1000 per retry), generate, trim, plausibility
//! check (stopped by itself, 0.45x..2.2x of 156 wpm) -> level-match chunks (only if several)
//! -> 50 ms lead-in, fades, pauses, 150 ms tail -> 48 kHz -> peak capped at 0.891.
//!
//! Three deliberate differences from the Python, all on inputs the films never had:
//! - a chunk whose every attempt fails its checks is an error naming the sentence; the Python
//!   kept the least bad attempt with a note in a sidecar, which could put a bad take in a film;
//! - empty text and text with nothing to pronounce are errors;
//! - the prompt length is checked against the model's 512-position limit before anything is
//!   generated; a line that does not fit is split at clause punctuation, or reported.

use crate::audio::{MODEL_SR, OUT_SR, active_rms_db, fade, resample_kaiser, trim_silence};
use crate::chunk::{Boundary, build_chunks, split_long_sentence, word_count};
use crate::error::{Attempt, VoiceError};
use crate::model::{LATENTS_PER_SECOND, MAX_CACHE_LEN, MIN_DECODE_STEPS, MingTts, Noise, Request};
use crate::text;
use anyhow::Result;
use candle_core::Tensor;
use tokenizers::Tokenizer;

pub const MAX_WORDS: usize = 60;
pub const MIN_WORDS: usize = 6;
pub const SENTENCE_MAX_WORDS: usize = 60;
pub const RETRIES: usize = 2;
pub const CFG: f64 = 2.0;
pub const MAX_DECODE_STEPS: usize = 1000;
/// tts_ming's expected pace: words / 2.6 seconds (156 wpm).
const WORDS_PER_SECOND: f64 = 2.6;
/// The fit check's second estimate of spoken length, for text with long words (names,
/// identifiers): 14 characters a second. The film's sentences of 11 words or more ran at
/// 13.7 to 20 characters a second.
const CHARS_PER_SECOND: f64 = 14.0;
/// Room kept on top of the longer of the two estimates when deciding whether a chunk fits.
/// In the reference film's 425 takes no sentence of 11 words or more needed over 1.03x, and
/// at 1.2x an ordinary sentence of the film's 60-word limit still fits whole, as it did there.
const STEP_RESERVE: f64 = 1.2;

/// One piece of a sentence that is voiced in one model call.
#[derive(Clone, Debug)]
pub struct PlannedChunk {
    pub text: String,
    pub normalized: String,
    pub boundary: Boundary,
    pub words: usize,
    pub prompt_tokens: usize,
    /// Audio steps reserved for it: the longer of words / 2.6 s and characters / 14 s, times 1.2,
    /// plus the 5-step minimum.
    pub steps_reserved: usize,
}

pub struct ChunkTake {
    pub text: String,
    pub normalized: String,
    pub boundary: Boundary,
    pub steps: usize,
    pub stopped: bool,
    /// Trimmed speech seconds at the model rate (tts_ming's `duration_s`).
    pub seconds: f64,
    pub ratio: f64,
    pub seed: u64,
    /// 0 for the first attempt.
    pub attempt: usize,
    pub gen_s: f64,
    /// The model's output for this chunk, 44.1 kHz, untrimmed.
    pub raw: Vec<f32>,
    wave: Vec<f32>,
}

pub struct Take {
    /// 48 kHz mono, as tts_ming writes it (before 24-bit quantization).
    pub wave48: Vec<f32>,
    pub chunks: Vec<ChunkTake>,
    pub speech_seconds: f64,
    pub limiter_gain: f64,
    pub gen_s: f64,
}

/// Where the starting noise of a take comes from.
pub enum NoiseSource {
    /// The film's rule: torch's CUDA stream for seed + chunk index (+1000 per retry).
    Seed(u64),
    /// Noise recorded from PyTorch (comparison runs; one chunk, one attempt).
    Replay(Tensor),
}

/// The locked narrator reads English. tts_ming.py switches the prompt for Chinese text, but its
/// Chinese punctuation step is not ported, so Chinese is refused instead of being prepared wrongly.
fn prompt_for(text_all: &str) -> Result<String> {
    if text_all.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)) {
        return Err(VoiceError::UnsupportedText { line: text_all.trim().to_string(), why: "Chinese text is not supported by this narrator" }.into());
    }
    Ok(text::tts_prompt(Some("English")))
}

struct Fit {
    normalized: String,
    words: usize,
    prompt_tokens: usize,
    steps_reserved: usize,
    fits: bool,
}

fn fit(tok: &Tokenizer, prompt: &str, style: &str, piece: &str) -> Result<Fit> {
    let normalized = text::prepare_text(piece);
    if !normalized.chars().any(char::is_alphanumeric) {
        return Err(VoiceError::NothingToSay { line: piece.to_string() }.into());
    }
    let (ids, _) = text::build_input_ids(tok, prompt, &normalized, 1, Some(style))?;
    let words = word_count(piece).max(1);
    let seconds = (words as f64 / WORDS_PER_SECOND).max(piece.trim().chars().count() as f64 / CHARS_PER_SECOND);
    let steps_reserved = (seconds * LATENTS_PER_SECOND * STEP_RESERVE).ceil() as usize + MIN_DECODE_STEPS;
    Ok(Fit { normalized, words, prompt_tokens: ids.len(), steps_reserved, fits: ids.len() + steps_reserved <= MAX_CACHE_LEN })
}

/// Decide the model calls for one sentence, without running the model.
///
/// Starts from tts_ming's chunking (one chunk for any sentence up to 60 words). A chunk whose
/// prompt plus reserved audio steps exceeds the 512-position limit is split again at clause
/// punctuation with a smaller word limit; if no such split fits, the line is reported.
pub fn plan_chunks(tok: &Tokenizer, style: &str, sentence: &str) -> Result<Vec<PlannedChunk>> {
    if sentence.trim().is_empty() {
        return Err(VoiceError::EmptyText.into());
    }
    let prompt = prompt_for(sentence)?;
    let chunks = build_chunks(sentence, MAX_WORDS, MIN_WORDS, SENTENCE_MAX_WORDS);
    if chunks.is_empty() {
        return Err(VoiceError::EmptyText.into());
    }
    let planned = |text: String, boundary: Boundary, f: Fit| PlannedChunk {
        text,
        normalized: f.normalized,
        boundary,
        words: f.words,
        prompt_tokens: f.prompt_tokens,
        steps_reserved: f.steps_reserved,
    };
    let mut out = Vec::new();
    for ch in chunks {
        let whole = fit(tok, &prompt, style, &ch.text)?;
        if whole.fits {
            out.push(planned(ch.text, ch.boundary, whole));
            continue;
        }
        let mut split: Option<Vec<(String, Fit)>> = None;
        for limit in [40, 30, 20, 12, 8] {
            let pieces = split_long_sentence(&ch.text, limit);
            // Only breaks at clause punctuation count; a break in the middle of a clause would be heard.
            let at_punctuation = pieces.len() > 1
                && pieces[..pieces.len() - 1].iter().all(|p| p.trim_end().ends_with([',', ';', ':', '\u{2014}', '\u{2013}']));
            if !at_punctuation {
                continue;
            }
            let fits: Vec<Fit> = pieces.iter().map(|p| fit(tok, &prompt, style, p)).collect::<Result<_>>()?;
            if fits.iter().all(|f| f.fits) {
                split = Some(pieces.into_iter().zip(fits).collect());
                break;
            }
        }
        let Some(pieces) = split else {
            return Err(VoiceError::LineDoesNotFit { line: ch.text, prompt_tokens: whole.prompt_tokens, steps_needed: whole.steps_reserved, limit: MAX_CACHE_LEN }.into());
        };
        let n = pieces.len();
        for (j, (text, f)) in pieces.into_iter().enumerate() {
            out.push(planned(text, if j + 1 < n { Boundary::Clause } else { ch.boundary }, f));
        }
    }
    Ok(out)
}

/// Everything tts_ming does to the trimmed chunks after generation.
fn finish(chunks: &mut [ChunkTake]) -> (Vec<f32>, f64) {
    let sr = MODEL_SR;
    // per-chunk level matching toward the median, at most +/-3 dB, only with several chunks
    let levels: Vec<Option<f64>> = chunks.iter().map(|c| active_rms_db(&c.wave, sr)).collect();
    let mut known: Vec<f64> = levels.iter().flatten().copied().collect();
    known.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if chunks.len() > 1 && !known.is_empty() {
        let median = known[known.len() / 2];
        for (c, lv) in chunks.iter_mut().zip(&levels) {
            if let Some(lv) = lv {
                let g = 10f64.powf((median - lv).clamp(-3.0, 3.0) / 20.0);
                for v in &mut c.wave {
                    *v = (*v as f64 * g) as f32;
                }
            }
        }
    }
    let mut full = vec![0f32; (sr as f64 * 0.05) as usize];
    let n = chunks.len();
    for (i, c) in chunks.iter().enumerate() {
        let mut w = c.wave.clone();
        fade(&mut w, sr);
        full.extend_from_slice(&w);
        if i + 1 < n {
            full.resize(full.len() + (sr as f64 * c.boundary.pause_ms() as f64 / 1000.0).round() as usize, 0.0);
        }
    }
    full.resize(full.len() + (sr as f64 * 0.15) as usize, 0.0);
    let mut full48 = resample_kaiser(&full, sr, OUT_SR);
    let peak = full48.iter().fold(0f32, |m, x| m.max(x.abs())) as f64;
    let mut gain = 1.0;
    if peak > 0.891 {
        gain = 0.891 / peak;
        for v in &mut full48 {
            *v = (*v as f64 * gain) as f32;
        }
    }
    (full48, gain)
}

/// Voice one sentence. Returns audio only when every chunk produced a take that stopped by
/// itself with a plausible length; otherwise an error that names the sentence.
pub fn render_take(m: &mut MingTts, speaker: &[f32], style: &str, sentence: &str, noise: &NoiseSource) -> Result<Take> {
    let t_all = std::time::Instant::now();
    let plan = plan_chunks(&m.tok, style, sentence)?;
    if matches!(noise, NoiseSource::Replay(_)) && plan.len() != 1 {
        return Err(anyhow::anyhow!("replayed noise needs a sentence that is one chunk; this one has {}", plan.len()));
    }
    let prompt = prompt_for(sentence)?;
    let mut rendered: Vec<ChunkTake> = Vec::new();
    for (ci, ch) in plan.iter().enumerate() {
        let expected = ch.words as f64 / WORDS_PER_SECOND;
        let tries = if matches!(noise, NoiseSource::Seed(_)) { RETRIES + 1 } else { 1 };
        let mut failed: Vec<Attempt> = Vec::new();
        let mut good: Option<ChunkTake> = None;
        for attempt in 0..tries {
            let (seed, mut source) = match noise {
                NoiseSource::Seed(s) => {
                    let seed = s + ci as u64 + 1000 * attempt as u64;
                    (seed, Noise::torch_cuda(seed))
                }
                NoiseSource::Replay(t) => (0, Noise::Replay(t.clone())),
            };
            let req = Request { prompt: prompt.clone(), text: ch.normalized.clone(), instruction: Some(style.to_string()), speaker, cfg: CFG, max_decode_steps: MAX_DECODE_STEPS };
            let t0 = std::time::Instant::now();
            let g = m.generate(&req, &mut source)?;
            let raw = m.vae.decode(&g.latents)?;
            let gen_s = t0.elapsed().as_secs_f64();
            let wave = trim_silence(&raw, MODEL_SR).to_vec();
            let seconds = wave.len() as f64 / MODEL_SR as f64;
            let ratio = seconds / expected;
            if g.stopped && (0.45..=2.2).contains(&ratio) {
                good = Some(ChunkTake {
                    text: ch.text.clone(), normalized: ch.normalized.clone(), boundary: ch.boundary, steps: g.stop_probs.len(),
                    stopped: true, seconds, ratio, seed, attempt, gen_s, raw, wave,
                });
                break;
            }
            failed.push(Attempt { seed, steps: g.stop_probs.len(), stopped: g.stopped, seconds, ratio });
        }
        match good {
            Some(c) => rendered.push(c),
            // No attempt passed: never hand back the least bad one as if it were a take.
            None => return Err(VoiceError::TakeFailed { sentence: sentence.trim().to_string(), chunk: ci, chunk_text: ch.text.clone(), attempts: failed }.into()),
        }
    }
    let speech_seconds = rendered.iter().map(|c| c.seconds).sum();
    let (wave48, limiter_gain) = finish(&mut rendered);
    Ok(Take { wave48, chunks: rendered, speech_seconds, limiter_gain, gen_s: t_all.elapsed().as_secs_f64() })
}
