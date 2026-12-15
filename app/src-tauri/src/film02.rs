//! 0.2's film choices (rw_studio::film02): the film's shape, its captions, and
//! post drafts per destination. Each command checks the film path with
//! `intake::film_dir` and does its work on a blocking worker; changes take an
//! admission permit, so no update installs part-way through one.

use crate::studio::{admitted, blocking, library_root, places};
use crate::update_storage::work;
use rw_studio::{
    StudioError,
    film02::{self, FilmLook},
    intake, tools,
};
use std::collections::BTreeMap;

type StudioResult<T> = Result<T, StudioError>;

/// The film's shape (its aspect ratio and output size) and its captions choice, with any subtitle files.
#[tauri::command]
pub async fn film_look(app: tauri::AppHandle, path: String) -> StudioResult<FilmLook> {
    let root = library_root(&app)?;
    blocking(move || Ok(film02::look(&intake::film_dir(&root, &path)?))).await
}

/// Choose the film's shape for its next render: 16:9, 9:16, 1:1 or 4:5 (`rw film format`).
#[tauri::command]
pub async fn film_format_set(app: tauri::AppHandle, path: String, aspect_ratio: String) -> StudioResult<FilmLook> {
    let root = library_root(&app)?;
    let places = places(&app);
    admitted(work::EDIT, move || {
        let dir = intake::film_dir(&root, &path)?;
        film02::set_format(&tools::resolve(&places)?.rw, &dir, &aspect_ratio)
    })
    .await
}

/// Choose the film's captions: off, export (subtitle files), burn-in or both. The next make uses it.
#[tauri::command]
pub async fn film_captions_set(app: tauri::AppHandle, path: String, captions: String) -> StudioResult<FilmLook> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || film02::set_captions(&intake::film_dir(&root, &path)?, &captions)).await
}

/// Change the film's own values in film.json (0.9.0): `captions` and `ai_sets_new_clips` by their
/// names there, and the list of the values the user set by hand (`add`, `drop`).
#[tauri::command]
pub async fn film_settings_set(app: tauri::AppHandle, path: String, changes: serde_json::Map<String, serde_json::Value>, add: Vec<String>, drop: Vec<String>) -> StudioResult<FilmLook> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || film02::set_film(&intake::film_dir(&root, &path)?, &changes, &add, &drop)).await
}

/// The user's review of a film (0.9.2, the Review screen): `approved`, or `changes` with a note.
/// Kept in the film's film.json, listed as set by hand, and added to its `approval_log`.
#[tauri::command]
pub async fn film_approval_set(app: tauri::AppHandle, path: String, approval: String, note: String) -> StudioResult<FilmLook> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || film02::set_approval(&intake::film_dir(&root, &path)?, &approval, &note)).await
}

/// Draft the chosen parts of a post for each chosen destination (`rw film post-text`).
/// Nothing is posted: the drafts fill the Publish dock's boxes for the user to edit and review.
#[tauri::command]
pub async fn film_post_text(app: tauri::AppHandle, path: String, destinations: BTreeMap<String, Vec<String>>) -> StudioResult<serde_json::Value> {
    let root = library_root(&app)?;
    let places = places(&app);
    admitted(work::WRITER, move || {
        let dir = intake::film_dir(&root, &path)?;
        film02::post_text(&tools::resolve(&places)?, &dir, &destinations)
    })
    .await
}
