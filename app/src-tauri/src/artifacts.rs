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

/// A film file's path inside the film folder, refused when it isn't plainly inside it.
fn film_file(app: &tauri::AppHandle, path: &str, file: &str) -> Result<(std::path::PathBuf, std::path::PathBuf), StudioError> {
    let film = intake::film_dir(&library_root(app)?, path)?;
    let rel = std::path::Path::new(file);
    if file.is_empty() || rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(StudioError::refused("That file is not in this film."));
    }
    Ok((film.clone(), film.join(rel)))
}

fn ffmpeg_for(app: &tauri::AppHandle, film: &std::path::Path) -> Result<std::path::PathBuf, StudioError> {
    let kit = rw_studio::finishing::toolkit(&crate::studio::places(app), film);
    kit.tools
        .get("ffmpeg")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .ok_or_else(|| StudioError::refused("ffmpeg isn't set up yet. Tools > Set up the film tools installs it."))
}

/// The sound's level over a film file, one value per 50 ms (0 = -60 dBFS, 100 = 0 dBFS): the
/// Mixer's meter and the time strip's waveform (0.5.3).
#[tauri::command]
pub async fn harness_levels(app: tauri::AppHandle, path: String, file: String) -> Result<Vec<u8>, StudioError> {
    let (film, input) = film_file(&app, &path, &file)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    blocking(move || rw_studio::finish::levels(&ffmpeg, &input).map_err(failed)).await
}

/// Save the user's trim, look and sound for a film file as a new version beside it (0.5.3).
/// Reports progress as "film-finish" events; returns the new file's path inside the film.
#[tauri::command]
pub async fn harness_finish(app: tauri::AppHandle, path: String, file: String, edits: rw_studio::finish::Edits) -> Result<String, StudioError> {
    use tauri::Emitter;
    let (film, input) = film_file(&app, &path, &file)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    let emitter = app.clone();
    blocking(move || {
        let out = rw_studio::finish::render(&ffmpeg, &film, &input, &edits, |pct| {
            let _ = emitter.emit("film-finish", serde_json::json!({ "path": path, "file": file, "pct": pct }));
        })
        .map_err(|e| StudioError::new("finish", "The new version could not be saved", e.to_string(), "Check the settings and try again."))?;
        Ok(out.strip_prefix(&film).unwrap_or(&out).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
    })
    .await
}
