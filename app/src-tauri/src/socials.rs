//! The Socials view's commands (docs/SOCIAL-SETUP.md §2) over
//! `rw_studio::socials`: each platform's guides and checklist. Accounts,
//! Connect and Disconnect stay the publishing commands in `slice4.rs`, so the
//! Socials view and Publish read one account store.
use crate::studio::{blocking, places};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{StudioError, harness, socials, tools};
use serde_json::{Value, json};
use tauri::Emitter;

type StudioResult<T> = Result<T, StudioError>;

pub(crate) fn card(e: anyhow::Error) -> StudioError {
    StudioError::new("socials", "Socials setup", e.to_string(), "Try again.")
}

/// One platform's guides (Do it myself, Why it works this way, the guided
/// checklist), read from the knowledge base now.
#[tauri::command]
pub async fn socials_guide(platform: String) -> StudioResult<socials::Guide> {
    blocking(move || socials::guide(&platform).map_err(card)).await
}

/// The user ticks a checklist step in the view.
#[tauri::command]
pub async fn socials_check(platform: String, step: String, state: String) -> StudioResult<String> {
    blocking(move || socials::set_check(&socials::root().map_err(card)?, &platform, &step, &state, "").map_err(card)).await
}

/* ------------------------------------------------------------ setup chats */

fn root() -> StudioResult<std::path::PathBuf> {
    socials::root().map_err(card)
}

/// The setup chats (Socials view only; Library, Studio and Navigator list film chats).
#[tauri::command]
pub async fn socials_chats() -> StudioResult<Vec<socials::SetupChat>> {
    blocking(move || Ok(socials::list(&root()?))).await
}

/// "Set up <platform>" (a chat briefed from that platform's playbook) or "Ask about setup" (no platform).
#[tauri::command]
pub async fn socials_chat_new(platform: Option<String>, provider: String) -> StudioResult<socials::SetupChat> {
    blocking(move || socials::create(&root()?, platform.as_deref(), &provider).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_rename(chat: String, name: String) -> StudioResult<()> {
    blocking(move || socials::rename(&root()?, &chat, &name).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_archive(chat: String, archived: bool) -> StudioResult<()> {
    blocking(move || socials::archive(&root()?, &chat, archived).map_err(card)).await
}

/// One setup chat's turns and the message running now (the film chats' record format).
#[tauri::command]
pub async fn socials_chat_state(chat: String) -> StudioResult<harness::State> {
    blocking(move || harness::state(&socials::journal(&root()?, &chat).map_err(card)?).map_err(card)).await
}

/// Send a message in a setup chat: the same native harness as film chats, in the setup workspace.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn socials_chat_send(
    app: tauri::AppHandle,
    chat: String,
    request_id: String,
    provider: String,
    text: String,
    mode: String,
    model: Option<String>,
    effort: Option<String>,
    attachments: Option<Vec<String>>,
) -> StudioResult<harness::Turn> {
    let _permit = ADMISSION.enter(work::DIRECTOR)?;
    let places = places(&app);
    blocking(move || {
        let adapter = tools::find(&places, "agents")?;
        let root = root()?;
        let id = request_id.clone();
        let req = harness::Request {
            request_id,
            chat: String::new(),
            provider,
            text,
            mode,
            model,
            effort,
            behavior: None,
            attachments: attachments.unwrap_or_default().into_iter().map(std::path::PathBuf::from).collect(),
        };
        let (emitter, key) = (app.clone(), chat.clone());
        socials::send(&root, &chat, &adapter, req, move |event: Value| {
            let _ = emitter.emit("setup-harness", json!({"chat": key, "request_id": id, "event": event}));
        })
        .map_err(card)
    })
    .await
}

#[tauri::command]
pub async fn socials_chat_stop(chat: String, request_id: String) -> StudioResult<()> {
    blocking(move || harness::stop(&socials::journal(&root()?, &chat).map_err(card)?, &request_id).map_err(card)).await
}

#[tauri::command]
pub async fn socials_chat_answer(chat: String, request_id: String, approval_id: String, allow: bool) -> StudioResult<()> {
    blocking(move || harness::answer(&socials::journal(&root()?, &chat).map_err(card)?, &request_id, &approval_id, allow).map_err(card)).await
}
