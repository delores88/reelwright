//! Studio data the interface reads: a rebuildable SQLite library of plain film folders and provider catalogs.
//!
//! - [`library`]: `<Library>\<Project>\<Film>\` (the Library folder is [`location`]), with the SQLite index
//!   rebuilt by `studio-library` (docs `app/design/BRIEF.md` item 6);
//!   the folders stay the truth either way.
//! - [`film`]: a film folder's `script.json` and `voice/timeline.json`
//!   (docs/SLICE.md), as the Studio shows them.
//! - [`providers`]: the signed-in AI providers, their models and each
//!   model's own effort levels. One function, so the session layer in
//!   `crates/rw-agents` can replace it.
//! - [`tools`]: where the film engine's parts are (the one settings function).
//! - [`make`]: `rw film make` as a job with progress, a finish time and Stop.
//! - [`script`]: the script as the review area shows it, and the review gate.
//! - [`edit`]: rw-core edit commands: a line, approval, undo and redo.
//! - [`notes`]: notes pinned to the time strip.
//! - [`media`]: films, renders and poster frames for the player and Library.
//! - [`intake`]: a film's brief, and Add existing folder.
//! - [`location`]: where the Library lives (Videos\Reelwright, or the user's choice).
//! - [`review`]: the storyboard and audio review areas' data.
//! - [`pronounce`]: pronunciation by example from the audio review.
//! - [`attach`]: files attached in the composer, on their way to a session.
//! - [`assets`]: the film's own assets (0.3 `rw assets index|add|remove`), for the asset bin.
//! - [`tray`]: the tool tray's standing preferences, kept per Library.
//! - [`engine_setup`]: the first-launch "Get the film engine" step (what to download).
//! - [`hardware`]: this computer's hardware verdict in plain words (rw-hardware).
//! - [`recorder`]: Recorder capture, trim, labels and routes (rw-record).
//! - [`capture`]: video takes from a camera and the screen, made into MP4 as they go and placed on the edit.
//! - [`publish`]: accounts, review cards, the Publish click and reconcile (rw-publish).
//! - [`socials`]: the Socials view: the setup knowledge base, checklists, setup chats and their tools.
//! - [`transcript`]: edit by transcript (0.7.0): a clip's words, cutting them out of the edit, filler and pause suggestions.
//!
//! Errors are [`StudioError`]: fixed words for a card, never raw OS output.

pub mod artifacts;
pub mod assets;
pub mod attach;
/// Recording from a camera and the screen (0.9.0): takes, their live conform, placing them on the edit.
pub mod capture;
pub mod edit;
/// Pro post tools (0.8.0): color, sound and motion effects for Finish and the timeline.
pub mod effects;
pub mod engine_setup;
pub mod finishing;
pub mod hardware;
pub mod harness;
pub mod finish;
/// A clip's Finish settings in a file the film's chat can read and change (0.9.0).
pub mod finish_file;
pub mod replace;
pub mod timeline;
pub mod logfootage;
pub mod playable;
pub mod live;
pub mod shotlive;
pub mod shots;
pub mod phone;
pub mod publish;
pub mod socials;
pub mod setup_tools;
pub mod recorder;
pub mod film;
pub mod film02;
pub mod intake;
/// Per-film Director IPC entry points. Run a send on the host's blocking pool
/// and forward its JSON progress events to the active film's conversation.
pub mod draft;
pub mod director {
    pub use rw_agents::director::{
        Exchange, Mode as DirectorMode, Send, Turn, answer as director_answer, history as director_history,
        send as director_send, send_with_mode as director_send_with_mode, send_with_library as director_send_with_library,
        send_for_draft as director_send_for_draft,
        set_mode as director_set_mode, stop as director_stop,
        usage as session_usage,
    };
    /// The model, effort and behavior a Director message runs with.
    pub use rw_agents::film::SessionOptions;
    use crate::StudioError;
    use std::path::PathBuf;

    /// One Director message as the window asked for it: the session request,
    /// the window's mode, and, for Ask for changes on a pending first draft,
    /// the `draft_revision` the review displayed (0.3.1). With a revision the
    /// host sends through [`director_send_for_draft`]; without one, the normal send.
    #[derive(Debug)]
    pub struct SendArgs {
        pub send: Send,
        pub mode: DirectorMode,
        pub draft_revision: Option<String>,
    }

    /// Build a [`SendArgs`] from the window's IPC arguments. Auto passes no
    /// model or effort; the behavior is `proceed` only for Just do it; the
    /// draft revision must be the engine's 64-hex id, passed on unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn send_args(
        request_id: String,
        provider: String,
        text: String,
        model: Option<String>,
        effort: Option<String>,
        behavior: Option<String>,
        attachments: Vec<String>,
        mode: Option<&str>,
        draft_revision: Option<String>,
    ) -> Result<SendArgs, StudioError> {
        let mode = if mode == Some("manual") { DirectorMode::Manual } else { DirectorMode::Auto };
        let model = model.filter(|m| !m.is_empty() && m != "auto");
        let options = SessionOptions {
            // Auto picks the effort with the model: no effort without a chosen model.
            effort: model.as_ref().and(effort.filter(|e| !e.is_empty())),
            model,
            behavior: if matches!(behavior.as_deref(), Some("do" | "proceed")) { "proceed".into() } else { "ask_before_large_changes".into() },
        };
        if let Some(r) = &draft_revision
            && (r.len() != 64 || !r.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(StudioError::new(
                "refused",
                "Open the draft again",
                "This request did not carry the draft as the review showed it.",
                "Open Script review again, then click Ask for changes.",
            ));
        }
        let send = Send { request_id, provider, text, options, attachments: attachments.into_iter().map(PathBuf::from).collect() };
        Ok(SendArgs { send, mode, draft_revision })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ask_for_changes_carries_the_displayed_draft_revision() {
            let rev = "5f0c2d6e1a9b47c3880e2f4a6b1d3c5e7f9a0b2c4d6e8f1a3b5c7d9e0f2a4b6c".to_owned();
            let a = send_args("r1".into(), "codex".into(), "Retitle the opening".into(), Some("gpt-6.2-sol".into()), Some("high".into()), Some("do".into()), vec!["C:/f.txt".into()], Some("manual"), Some(rev.clone())).unwrap();
            assert_eq!(a.draft_revision.as_deref(), Some(rev.as_str()));
            assert_eq!(a.mode, DirectorMode::Manual);
            assert_eq!((a.send.options.model.as_deref(), a.send.options.effort.as_deref(), a.send.options.behavior.as_str()), (Some("gpt-6.2-sol"), Some("high"), "proceed"));
            assert_eq!(a.send.attachments, vec![PathBuf::from("C:/f.txt")]);
            // The normal send carries none; Auto drops the effort.
            let b = send_args("r2".into(), "claude".into(), "hi".into(), Some("auto".into()), Some("high".into()), None, vec![], None, None).unwrap();
            assert!(b.draft_revision.is_none() && b.send.options.model.is_none() && b.send.options.effort.is_none());
            assert_eq!((b.mode, b.send.options.behavior.as_str()), (DirectorMode::Auto, "ask_before_large_changes"));
            // Anything but the engine's 64-hex id is refused before a session starts.
            for bad in [String::new(), "abc".into(), "g".repeat(64), format!("{rev}0")] {
                let e = send_args("r3".into(), "codex".into(), "x".into(), None, None, None, vec![], None, Some(bad)).unwrap_err();
                assert_eq!((e.kind, e.title.as_str()), ("refused", "Open the draft again"));
            }
        }
    }
}
pub mod library;
pub mod location;
mod library_ops;
pub mod make;
pub mod media;
pub mod notes;
pub mod opinion;
mod pin;
pub mod pronounce;
pub mod providers;
pub mod review;
pub mod script;
pub mod sound;
pub mod tools;
pub mod transcript;
pub mod tray;
/// The film's view file: what the Scopes dock shows, which the film's chat can read and change (0.9.0).
pub mod view;

use serde::Serialize;

/// An error as the interface shows it: what happened, why, and what to do.
/// Same shape as `rw_bridge::error::BridgeError`, so one card shows both.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StudioError {
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    pub fix: String,
    /// What the program behind the error said, in its own words (ffmpeg's line, say): never in
    /// the card's sentences, only behind its "Show details". Empty for most errors, and then
    /// left out of the answer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub more: String,
}

impl StudioError {
    pub fn new(kind: &'static str, title: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { kind, title: title.into(), detail: detail.into(), fix: fix.into(), more: String::new() }
    }
    /// The same error with the program's own words kept for "Show details".
    pub fn with_more(mut self, more: impl Into<String>) -> Self {
        self.more = more.into();
        self
    }
    /// A file or folder on this computer could not be read or written.
    pub fn io(what: &str, error: &std::io::Error) -> Self {
        let detail = match error.kind() {
            std::io::ErrorKind::NotFound => format!("{what}: it is not there any more."),
            std::io::ErrorKind::PermissionDenied => format!("{what}: Windows did not allow it."),
            std::io::ErrorKind::AlreadyExists => format!("{what}: something with that name is already there."),
            _ => format!("{what}: the disk reported a problem."),
        };
        Self::new("io", "Reelwright could not use a folder", detail, "Check the folder in Explorer, then try again.")
    }
    /// A request named something outside the Library, or a name that is not a plain name.
    pub fn refused(detail: impl Into<String>) -> Self {
        Self::new("refused", "That is not in the Library", detail, "Pick a film from the Library and try again.")
    }
}

impl std::fmt::Display for StudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.title, self.detail)
    }
}

impl std::error::Error for StudioError {}

pub type Result<T> = std::result::Result<T, StudioError>;
