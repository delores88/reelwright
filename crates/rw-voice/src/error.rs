//! Failures a caller can act on. Every function in this crate returns `anyhow::Result`;
//! these are the cases worth telling a user about, reachable with `err.downcast_ref::<VoiceError>()`.

use std::fmt;

/// One generation attempt of one chunk.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub seed: u64,
    pub steps: usize,
    /// The model ended the audio by itself (it did not run into the step limit).
    pub stopped: bool,
    pub seconds: f64,
    /// Spoken length against the length expected at 156 words per minute.
    pub ratio: f64,
}

#[derive(Debug, Clone)]
pub enum VoiceError {
    /// The text is empty or only whitespace.
    EmptyText,
    /// The text has nothing to pronounce (punctuation only).
    NothingToSay { line: String },
    /// The text is in a script this narrator's text preparation does not handle.
    UnsupportedText { line: String, why: &'static str },
    /// A line cannot be voiced in one call and has no clause break that makes it fit.
    LineDoesNotFit { line: String, prompt_tokens: usize, steps_needed: usize, limit: usize },
    /// Every attempt at a chunk failed its checks. No audio is returned for the sentence.
    TakeFailed { sentence: String, chunk: usize, chunk_text: String, attempts: Vec<Attempt> },
    /// A token id that has no row in the model's embedding table.
    TokenOutOfRange { id: u32, rows: usize },
    /// `tokenizer.json` does not belong to this model.
    TokenizerMismatch(String),
    /// The sentence splitter did not account for every character of the narration.
    SplitLostText { narration: String },
    /// A second, different model was opened where only one is allowed, or the weights are not what the code expects.
    ModelMismatch(String),
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VoiceError::EmptyText => write!(f, "nothing to voice: the text is empty"),
            VoiceError::NothingToSay { line } => write!(f, "nothing to voice in this line (no letters or digits): {line:?}"),
            VoiceError::UnsupportedText { line, why } => write!(f, "this line cannot be voiced ({why}): {line:?}"),
            VoiceError::LineDoesNotFit { line, prompt_tokens, steps_needed, limit } => write!(
                f,
                "this line does not fit one voice call and has no clause break that makes it fit \
                 ({prompt_tokens} prompt tokens + {steps_needed} audio steps > {limit}): {line:?}"
            ),
            VoiceError::TakeFailed { sentence, chunk, chunk_text, attempts } => {
                write!(f, "no usable take for this sentence: {sentence:?}; part {} {chunk_text:?} failed {} attempts (", chunk + 1, attempts.len())?;
                for (i, a) in attempts.iter().enumerate() {
                    if i > 0 {
                        write!(f, "; ")?;
                    }
                    write!(f, "seed {}: {}, {:.2} s = {:.2}x the expected length", a.seed, if a.stopped { "stopped" } else { "ran into the step limit" }, a.seconds, a.ratio)?;
                }
                write!(f, ")")
            }
            VoiceError::TokenOutOfRange { id, rows } => write!(f, "token id {id} has no row in the embedding table ({rows} rows)"),
            VoiceError::TokenizerMismatch(why) => write!(f, "tokenizer.json does not match the model: {why}"),
            VoiceError::SplitLostText { narration } => write!(f, "the sentence splitter lost text from this narration: {narration:?}"),
            VoiceError::ModelMismatch(why) => write!(f, "model files are not what this engine expects: {why}"),
        }
    }
}

impl std::error::Error for VoiceError {}
