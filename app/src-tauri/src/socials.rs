//! The Socials view's commands (docs/SOCIAL-SETUP.md §2) over
//! `rw_studio::socials`: each platform's guides and checklist. Accounts,
//! Connect and Disconnect stay the publishing commands in `slice4.rs`, so the
//! Socials view and Publish read one account store.
use crate::studio::blocking;
use rw_studio::{StudioError, socials};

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
