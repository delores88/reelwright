//! Pronunciation by example (docs/VOICE.md section 2): the engine half.
//!
//! * [`audio`]    reads the user's clip (WAV directly, m4a/mp3 through ffmpeg) and trims silence.
//! * [`features`] MFCC + delta features, cepstral-mean normalized, in pure Rust.
//! * [`dtw`]      dynamic time warping with a per-step normalized cost.
//! * [`rank`]     voices candidates with the real narrator (`rw-voice script`, one batched child
//!                process) and ranks them against the reference.
//! * [`dict`]     the brand kit's pronunciation dictionary and the script-stage text rewrite.
//!
//! TODO(engine): find the word inside a multi-word memo with whisper.cpp word timings. Tonight
//! the caller passes trim start/end seconds instead (see `rank::RankRequest`).

pub mod audio;
pub mod dict;
pub mod dtw;
pub mod features;
pub mod rank;
