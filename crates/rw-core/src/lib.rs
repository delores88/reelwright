//! Local, serialized film edits shared by the Windows host and the rw CLI.
#[doc(hidden)]
pub mod child;
#[path = "../../caption-track.rs"]
mod caption_track;
pub mod captions;
pub mod assets;
pub mod creative_files;
pub mod creative_artifacts;
pub mod design;
pub mod scenes;
pub mod timeline;
pub mod cut;
pub mod production;
pub mod draft;
pub mod presets;
#[doc(hidden)]
pub mod dirs;
#[doc(hidden)]
pub mod fingerprint;
#[doc(hidden)]
pub mod director;
#[doc(hidden)]
pub mod writer_tool;
mod history;
pub mod music;
pub mod originals;
mod scene_edits;
mod voice_edits;
#[doc(hidden)]
pub mod join;
pub mod mix;
pub mod post;
#[doc(hidden)]
pub mod project;
pub mod review;
pub mod format;
pub use history::{EditReport, HistoryView, active_script_edits, edit, history};
pub use voice_edits::{additional_take, TakeSynthesis};
