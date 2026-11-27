//! Library-checked native access to the project artifacts panel.
use crate::{
    harness::store,
    studio::{admitted, blocking, library_root},
    update_storage::work,
};
use rw_studio::{
    StudioError,
    artifacts::{self, Artifact, TextPreview},
    harness, intake,
};

fn failed(error: impl std::fmt::Display) -> StudioError {
    StudioError::new(
        "artifact",
        "The project artifact could not be read or changed",
        error.to_string(),
        "Refresh the film's files and try again.",
    )
}

#[tauri::command]
pub async fn harness_artifacts(
    app: tauri::AppHandle,
    path: String,
) -> Result<Vec<Artifact>, StudioError> {
    let library = library_root(&app)?;
    blocking(move || {
        let film = intake::film_dir(&library, &path)?;
        let journal = store(&app, &film)?;
        let baseline = harness::baseline(&journal, &film).map_err(failed)?;
        artifacts::list(&film, &baseline).map_err(failed)
    })
    .await
}

#[tauri::command]
pub async fn harness_flags(
    app: tauri::AppHandle,
    path: String,
    relative: String,
    pinned: Option<bool>,
    final_artifact: Option<bool>,
) -> Result<(), StudioError> {
    let library = library_root(&app)?;
    admitted(work::EDIT, move || {
        let film = intake::film_dir(&library, &path)?;
        artifacts::set_flags(&film, &relative, pinned, final_artifact).map_err(failed)
    })
    .await
}

#[tauri::command]
pub async fn harness_text(
    app: tauri::AppHandle,
    path: String,
    relative: String,
) -> Result<TextPreview, StudioError> {
    let library = library_root(&app)?;
    blocking(move || {
        let film = intake::film_dir(&library, &path)?;
        artifacts::text_preview(&film, &relative).map_err(failed)
    })
    .await
}

#[tauri::command]
pub async fn harness_reveal(
    app: tauri::AppHandle,
    path: String,
    relative: String,
) -> Result<(), StudioError> {
    let library = library_root(&app)?;
    blocking(move || {
        let film = intake::film_dir(&library, &path)?;
        artifacts::reveal(&film, &relative)
    })
    .await
}

/// A player link for one of the film's own files (an artifact the session made),
/// checked to sit inside the film folder, so any image, clip or track previews in the app.
#[tauri::command]
pub async fn harness_media(app: tauri::AppHandle, path: String, file: String) -> Result<rw_studio::media::MediaRef, StudioError> {
    let library = library_root(&app)?;
    blocking(move || {
        let film = intake::film_dir(&library, &path)?;
        let rel = std::path::Path::new(&file);
        if file.is_empty() || rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(StudioError::refused("That file is not in this film."));
        }
        rw_studio::media::reference(&film.join(rel)).ok_or_else(|| StudioError::refused("That file can't be previewed here."))
    })
    .await
}
