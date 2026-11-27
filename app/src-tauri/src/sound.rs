//! Music and the mix, over `rw_studio::sound` (`rw music …`, `rw film mix`,
//! `rw film mix-preview`). Films are checked by `intake::film_dir` before
//! anything runs; an import's file comes from the Windows picker opened here,
//! never from a path the interface sends.
use crate::studio::{blocking, library_root, places};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{StudioError, intake, sound, tools};
use serde_json::Value;

type StudioResult<T> = Result<T, StudioError>;

/// Search Openverse for CC BY and CC0 music (nothing is downloaded).
#[tauri::command]
pub async fn music_search(app: tauri::AppHandle, query: String, limit: Option<u8>) -> StudioResult<Value> {
    let places = places(&app);
    blocking(move || sound::search(&tools::find(&places, "rw")?, &query, limit.unwrap_or(10))).await
}

/// Get one track from the search into the film, its license checked at the source.
#[tauri::command]
pub async fn music_get(app: tauri::AppHandle, path: String, id: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::get(&tools::find(&places, "rw")?, &dir, &id)
    })
    .await
}

/// Choose an audio file in the Windows picker and add it to the film with the
/// credit the form gives. None when the picker is cancelled.
#[tauri::command]
pub async fn music_import(app: tauri::AppHandle, path: String, rights: sound::Rights) -> StudioResult<Option<Value>> {
    use tauri_plugin_dialog::DialogExt;
    let root = library_root(&app)?;
    let places = places(&app);
    let dialog = app.dialog().clone();
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let picker = dialog.file().set_title(format!("The audio file for \"{}\"", rights.title.trim())).add_filter("Audio", &["mp3", "wav", "ogg", "flac", "m4a"]);
        let Some(chosen) = picker.blocking_pick_file() else { return Ok(None) };
        let file = chosen.into_path().map_err(|_| StudioError::refused("That file could not be opened."))?;
        // Admitted once the picker has closed, so an open picker never blocks an install.
        let _permit = ADMISSION.enter(work::EDIT)?;
        sound::import(&tools::find(&places, "rw")?, &dir, &file, &rights).map(Some)
    })
    .await
}

/// The film's music, each track with its credit.
#[tauri::command]
pub async fn music_list(app: tauri::AppHandle, path: String) -> StudioResult<Value> {
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::list(&tools::find(&places, "rw")?, &dir)
    })
    .await
}

/// Read the film's mix, or replace it with `settings` (Auto or Manual, its tracks).
#[tauri::command]
pub async fn film_mix(app: tauri::AppHandle, path: String, settings: Option<Value>) -> StudioResult<Value> {
    let _permit = if settings.is_some() { Some(ADMISSION.enter(work::EDIT)?) } else { None };
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::mix(&tools::find(&places, "rw")?, &dir, settings.as_ref())
    })
    .await
}

/// The mix as the film will play it, audio only, with the music review's revision.
#[tauri::command]
pub async fn film_mix_preview(app: tauri::AppHandle, path: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::mix_preview(&tools::find(&places, "rw")?, &tools::find(&places, "ffmpeg")?, &dir)
    })
    .await
}

/// Take a track out of the film (`rw music remove`): out of the mix and the
/// catalog, its file deleted unless another film uses it.
#[tauri::command]
pub async fn music_remove(app: tauri::AppHandle, path: String, asset_id: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::remove(&tools::find(&places, "rw")?, &dir, &asset_id)
    })
    .await
}

/// Fetch one Pixabay track with the user's own Claude or Codex session
/// (`rw music pixabay`). The call lasts as long as the user takes in the
/// engine's own dialogs and the session's browser window.
#[tauri::command]
pub async fn music_pixabay(app: tauri::AppHandle, path: String, ask: sound::PixabayAsk) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        // The installed Claude or Codex programs go to rw as they do for a make (tools::resolve, make::provider_env).
        sound::pixabay(&tools::resolve(&places)?, &dir, &ask)
    })
    .await
}

/// Add one of the film's Recorder clips to its sound, as the user's own audio with its credit.
#[tauri::command]
pub async fn music_import_clip(app: tauri::AppHandle, path: String, clip_id: String, rights: sound::Rights) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        sound::import_clip(&tools::find(&places, "rw")?, &dir, &clip_id, &rights)
    })
    .await
}
