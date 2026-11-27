//! Reelwright's narrator: Ming-3.0-tts-0.5B on the one path the films used (voice
//! UK_Charlotte through an anchor embedding, a fixed delivery instruction, cfg 2.0,
//! temperature 0, one sentence per call), in Rust on candle. No Python at run time.
//!
//! Use [`Narrator`]: open it with a weights folder and a voice, then `take` a sentence at a
//! seed, or `take_stored` to keep takes in a folder. [`chunk::split_script`] turns a scene's
//! narration into sentences, and [`join_scene`] joins a scene's takes with the film's gaps.

pub mod audio;
pub mod chunk;
pub mod cli;
pub mod dit;
pub mod error;
pub mod fast;
pub mod film;
pub mod model;
pub mod narrator;
pub mod nn;
pub mod philox;
pub mod qwen2;
pub mod take;
pub mod text;
pub mod vae;

pub use error::VoiceError;
pub use model::Backend;
pub use film::{FilmError, FilmOptions, voice_film};
pub use narrator::{DELIVERY, Narrator, Options, SceneAudio, StoredTake, Voice, join_scene, safe_name, write_scene};
pub use take::Take;
