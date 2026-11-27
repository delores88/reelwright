//! The Director chat: one conversation per film, over the session layer in
//! `rw_studio::director` (crates/rw-agents; spikes/director/RESULT.md).
//!
//! A send runs on a blocking worker; its progress events (`director_started`,
//! and `NeedsAnswer` when the provider asks) reach the window as
//! `director-event`, naming the film. History is read when a film opens; the
//! status bar reads usage.
//!
//! The Director edits the film through its typed tools on the same journal as
//! the user (S10, spikes/s10-director-edits). Each send carries the window's
//! Auto or Manual mode (`director_send_with_mode`), and a switch while it runs
//! reaches the running turn (`director_mode`); in Manual, for a pinned
//! take and for every scene removal the session stops with a confirmation
//! question (`source: film_edit_confirmation`, with its `target`) that only
//! the user's click answers. The engine rechecks the film's revision before it
//! applies a confirmed edit.
//!
//! Each send also carries the Library the Library screen shows (0.3), so the
//! Director can reach saved looks and brands; only the host names it, and
//! with no Library folder there is none.

use crate::studio::{blocking, library_root, settings_file};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{
    StudioError,
    director::{self, DirectorMode, Turn},
    intake, location,
};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use tauri::Emitter;

type StudioResult<T> = Result<T, StudioError>;

/// A session-layer failure as a card: fixed words for the cases the interface knows.
fn card(e: anyhow::Error) -> StudioError {
    let m = format!("{e:#}");
    let l = m.to_ascii_lowercase();
    if l.contains("draft_revision displayed in the proposal review") {
        StudioError::new("refused", "Open the draft again", "This request did not carry the draft as the review showed it.", "Open Script review again, then click Ask for changes.")
    } else if l.contains("another director message is running") {
        StudioError::new("busy", "The Director is still answering", "One message at a time runs for a film.", "Wait for the answer, or press Stop.")
    } else if l.contains("choose one of the offered answers") {
        StudioError::new("refused", "Pick one of the choices", "This question takes one of its listed answers.", "Click one of the choices on the card.")
    } else if l.contains("a different answer was already given") {
        StudioError::new("refused", "This question already has an answer", "A different answer was given first.", "Carry on in the chat.")
    } else if l.contains("no longer running") || l.contains("not awaiting an answer") || l.contains("unknown director question") {
        StudioError::new("refused", "That message is no longer running", "It finished or was stopped.", "Send it again if you still need it.")
    } else if l.contains("unsupported attachment type") {
        StudioError::new("refused", "One of the files cannot be sent", "The session takes documents (PDF, Word, text, Markdown, CSV), images (PNG, JPEG, WebP, GIF), audio and video.", "Remove that file from the composer and send again.")
    } else if l.contains("too many attachments") || l.contains("exceeds") {
        StudioError::new("refused", "Too many or too large files", "A message takes up to 16 files.", "Send fewer files at a time.")
    } else if l.contains("not found") && (l.contains("codex") || l.contains("claude")) || l.contains("must name an installed executable") {
        StudioError::new("engine", "The AI is not installed on this computer", m.chars().take(300).collect::<String>(), "Install Claude Code (or Codex) and sign in, or choose the other one in the composer. Settings > Claude Code shows what is missing.")
    } else {
        StudioError::new("engine", "The Director could not answer", m.chars().take(400).collect::<String>(), "Try again. If it keeps happening, start a fresh conversation.")
    }
}

fn film_dir(app: &tauri::AppHandle, path: &str) -> StudioResult<PathBuf> {
    intake::film_dir(&library_root(app)?, path)
}

/// The film's conversation, oldest first. A turn left running by a closed app reads `interrupted`.
#[tauri::command]
pub async fn director_history(app: tauri::AppHandle, path: String) -> StudioResult<Vec<Turn>> {
    let dir = film_dir(&app, &path)?;
    blocking(move || director::director_history(&dir).map_err(card)).await
}

#[derive(Clone, Serialize)]
struct Event {
    film: String,
    event: Value,
}

/// One Director message on the chosen provider, model, effort and behavior,
/// with the composer's files. Returns the finished turn (done, needs_sign_in,
/// provider_limit, failed or stopped); a question arrives first as a `director-event`.
///
/// `draft_revision` (0.3.1): while a first draft waits for review, the window
/// sends the revision its review displays, and the turn goes through
/// `director_send_for_draft`, which may change only that proposal. A
/// successful turn's `revise_pending_draft` edit names the new revision; the
/// window reads the review again and approves that one.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn director_send(
    app: tauri::AppHandle,
    path: String,
    request_id: String,
    provider: String,
    text: String,
    model: Option<String>,
    effort: Option<String>,
    behavior: Option<String>,
    attachments: Vec<String>,
    mode: Option<String>,
    draft_revision: Option<String>,
) -> StudioResult<Turn> {
    let _permit = ADMISSION.enter(work::DIRECTOR)?;
    // The window's Auto or Manual mode, captured when the turn is admitted.
    let args = director::send_args(request_id, provider, text, model, effort, behavior, attachments, mode.as_deref(), draft_revision)?;
    let dir = film_dir(&app, &path)?;
    let library = location::director_library(settings_file(&app).as_deref());
    let film = path.clone();
    blocking(move || {
        let emit = |event: Value| {
            let _ = app.emit("director-event", Event { film: film.clone(), event });
        };
        match &args.draft_revision {
            Some(revision) => director::director_send_for_draft(&dir, args.send, args.mode, library.as_deref(), revision, emit),
            None => director::director_send_with_library(&dir, args.send, args.mode, library.as_deref(), emit),
        }
        .map_err(card)
    })
    .await
}

#[tauri::command]
pub async fn director_stop(app: tauri::AppHandle, path: String, request_id: String) -> StudioResult<Turn> {
    let dir = film_dir(&app, &path)?;
    blocking(move || director::director_stop(&dir, &request_id).map_err(card)).await
}

/// The window's Auto/Manual switch while a Director message runs: the running
/// turn reads its mode again before each edit, so the switch governs every
/// edit it still makes. Refused once the turn has ended.
#[tauri::command]
pub async fn director_mode(app: tauri::AppHandle, path: String, request_id: String, mode: String) -> StudioResult<Turn> {
    let mode = match mode.as_str() {
        "manual" => DirectorMode::Manual,
        "auto" => DirectorMode::Auto,
        _ => return Err(StudioError::new("refused", "That mode is not known", "The Director runs in Auto or Manual.", "Choose Auto or Manual.")),
    };
    let dir = film_dir(&app, &path)?;
    blocking(move || director::director_set_mode(&dir, &request_id, mode).map_err(card)).await
}

#[tauri::command]
pub async fn director_answer(app: tauri::AppHandle, path: String, request_id: String, question_id: String, answer: String) -> StudioResult<Turn> {
    let _permit = ADMISSION.enter(work::DIRECTOR)?;
    let dir = film_dir(&app, &path)?;
    blocking(move || director::director_answer(&dir, &request_id, &question_id, &answer).map_err(card)).await
}

/// Provider-reported tokens for the film's finished Director turns, per provider,
/// with turns that reported none counted separately.
#[tauri::command]
pub async fn director_usage(app: tauri::AppHandle, path: String) -> StudioResult<Value> {
    let dir = film_dir(&app, &path)?;
    blocking(move || director::session_usage(&dir).map_err(card)).await
}
