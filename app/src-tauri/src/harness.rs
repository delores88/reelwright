//! Existing Studio docks access the film session through this native boundary.
use crate::{
    studio::{blocking, library_root, places},
    update_storage::{ADMISSION, work},
};
use rw_studio::{
    StudioError, finishing,
    harness::{self, Request, State, Turn},
    intake, tools,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};

pub(super) fn card(e: anyhow::Error) -> StudioError {
    StudioError::new(
        "session",
        "Film session",
        e.to_string(),
        "Check the active film and try again.",
    )
}

pub(super) fn store(app: &tauri::AppHandle, film: &Path) -> Result<PathBuf, StudioError> {
    let root = app
        .path()
        .app_local_data_dir()
        .map_err(|_| StudioError::refused("Studio storage is unavailable."))?;
    Ok(root
        .join("film-sessions")
        .join(harness::film_id(film).map_err(card)?))
}

fn paths(app: &tauri::AppHandle, path: &str) -> Result<(PathBuf, PathBuf), StudioError> {
    let film = intake::film_dir(&library_root(app)?, path)?;
    let journal = store(app, &film)?;
    Ok((film, journal))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn harness_send(
    app: tauri::AppHandle,
    path: String,
    request_id: String,
    chat: Option<String>,
    provider: String,
    text: String,
    mode: String,
    model: Option<String>,
    effort: Option<String>,
    behavior: Option<String>,
    attachments: Option<Vec<String>>,
) -> Result<Turn, StudioError> {
    let _permit = ADMISSION.enter(work::DIRECTOR)?;
    let (film, dir) = paths(&app, &path)?;
    let places = places(&app);
    blocking(move || {
        let adapter = tools::find(&places, "agents")?;
        let kit = finishing::toolkit(&places, &film);
        let id = request_id.clone();
        let req = Request {
            request_id,
            chat: chat.unwrap_or_default(),
            provider,
            text,
            mode,
            model,
            effort,
            behavior,
            attachments: attachments
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        };
        harness::send(&dir, &film, &adapter, &kit, req, |event: Value| {
            let _ = app.emit(
                "film-harness",
                json!({"path":path,"request_id":id,"event":event}),
            );
        })
        .map_err(card)
    })
    .await
}

#[tauri::command]
pub async fn harness_state(app: tauri::AppHandle, path: String) -> Result<State, StudioError> {
    let (film, dir) = paths(&app, &path)?;
    blocking(move || {
        // Messages the film's chats had on the phone join them first (cheap when nothing changed).
        rw_studio::phone::sync(&dir, &film);
        // So does a change another program made to the edit while nobody watched (0.9.2).
        let _ = harness::note_outside_edit(&dir, &film);
        harness::state(&dir).map_err(card)
    })
    .await
}
#[tauri::command]
pub async fn harness_phone_start(app: tauri::AppHandle, path: String, chat: String, title: String) -> Result<Option<String>, StudioError> {
    let (film, dir) = paths(&app, &path)?;
    let places = places(&app);
    blocking(move || {
        let kit = finishing::toolkit(&places, &film);
        rw_studio::phone::start(&dir, &film, &chat, &title, &kit.env).map_err(card)
    })
    .await
}
#[tauri::command]
pub async fn harness_phone_stop(app: tauri::AppHandle, path: String, chat: String) -> Result<usize, StudioError> {
    let (film, dir) = paths(&app, &path)?;
    blocking(move || rw_studio::phone::stop(&dir, &film, &chat).map_err(card)).await
}
#[tauri::command]
pub async fn harness_phone_list(app: tauri::AppHandle, path: String) -> Result<Vec<rw_studio::live::LiveChat>, StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || Ok(rw_studio::phone::list(&dir))).await
}
#[tauri::command]
pub async fn harness_phone_trust(app: tauri::AppHandle, path: String) -> Result<(), StudioError> {
    let (film, _) = paths(&app, &path)?;
    let root = library_root(&app)?;
    blocking(move || rw_studio::phone::open_trust(&film, &root).map_err(card)).await
}
/// Delete a chat from a film for good (the user confirmed it).
#[tauri::command]
pub async fn harness_delete_chat(app: tauri::AppHandle, path: String, chat: String) -> Result<usize, StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || harness::delete_chat(&dir, &chat).map_err(card)).await
}
#[tauri::command]
pub async fn harness_rename(
    app: tauri::AppHandle,
    path: String,
    chat: String,
    name: String,
) -> Result<(), StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || harness::rename(&dir, &chat, &name).map_err(card)).await
}
#[tauri::command]
pub async fn harness_stop(
    app: tauri::AppHandle,
    path: String,
    request_id: String,
) -> Result<(), StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || harness::stop(&dir, &request_id).map_err(card)).await
}
#[tauri::command]
pub async fn harness_answer(
    app: tauri::AppHandle,
    path: String,
    request_id: String,
    approval_id: String,
    allow: bool,
) -> Result<(), StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || harness::answer(&dir, &request_id, &approval_id, allow).map_err(card)).await
}
/// The user's answer to a question Claude Code showed in a live chat: a choice (from 0), or none.
#[tauri::command]
pub async fn harness_live_answer(
    app: tauri::AppHandle,
    path: String,
    request_id: String,
    question: String,
    choice: Option<usize>,
) -> Result<(), StudioError> {
    let (_, dir) = paths(&app, &path)?;
    blocking(move || harness::answer_live(&dir, &request_id, &question, choice).map_err(card)).await
}
#[tauri::command]
pub async fn harness_files(
    app: tauri::AppHandle,
    path: String,
) -> Result<Vec<harness::Candidate>, StudioError> {
    let (film, _) = paths(&app, &path)?;
    blocking(move || harness::candidates(&film).map_err(card)).await
}
#[tauri::command]
pub async fn harness_versions(
    app: tauri::AppHandle,
    path: String,
) -> Result<Vec<harness::Version>, StudioError> {
    let (film, _) = paths(&app, &path)?;
    blocking(move || harness::versions(&film).map_err(card)).await
}
#[tauri::command]
pub async fn harness_restore(
    app: tauri::AppHandle,
    path: String,
    turn_id: String,
) -> Result<harness::Version, StudioError> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let (film, dir) = paths(&app, &path)?;
    blocking(move || harness::restore(&dir, &film, &turn_id).map_err(card)).await
}
