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
    use tauri::Emitter;
    let library = library_root(&app)?;
    blocking(move || {
        let film = intake::film_dir(&library, &path)?;
        let rel = std::path::Path::new(&file);
        if file.is_empty() || rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(StudioError::refused("That file is not in this film."));
        }
        let original = film.join(rel);
        // Footage and masters the player can't open (ProRes, DNxHR, 10-bit or 4:2:2 H.264, MXF...)
        // play from a preview copy (rw_studio::playable); everything else reads the original.
        let ffmpeg = ffmpeg_for(&app, &film).ok();
        let mut made = false;
        let shown = rw_studio::playable::for_player(ffmpeg.as_deref(), &film, &original, |p| {
            made = true;
            let _ = app.emit("preview-making", serde_json::json!({ "file": file, "codec": p.vcodec, "pix_fmt": p.pix_fmt }));
        })
        .map_err(|e| StudioError::refused(e.to_string()))?;
        if made {
            let _ = app.emit("preview-ready", serde_json::json!({ "file": file }));
        }
        let mut found = rw_studio::media::reference(&shown).ok_or_else(|| StudioError::refused("That file can't be previewed here."))?;
        found.log = rw_studio::logfootage::detect(&original);
        Ok(found)
    })
    .await
}

/// The integrated loudness (LUFS) of one of the film's files, so the player can play Finish's
/// loudness target live (0.9.2); none for a file without sound.
#[tauri::command]
pub async fn harness_loudness(app: tauri::AppHandle, path: String, file: String) -> Result<Option<f64>, StudioError> {
    let (film, original) = film_file(&app, &path, &file)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    blocking(move || rw_studio::effects::audio::loudness_of_file(&ffmpeg, &original).map_err(|e| StudioError::refused(e.to_string()))).await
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
        .ok_or_else(rw_studio::tools::ffmpeg_not_set_up)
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


/// The waveform, RGB parade, vectorscope and histogram for the frame of a film file at `at`
/// seconds, with the Look as it would be saved (0.8.0), at `size` device pixels (a default size
/// when the app sends none).
#[tauri::command]
pub async fn harness_scopes(app: tauri::AppHandle, path: String, file: String, at: f64, edits: rw_studio::finish::Edits, size: Option<rw_studio::effects::scopes::Size>) -> Result<rw_studio::effects::scopes::Scopes, StudioError> {
    let (film, input) = film_file(&app, &path, &file)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    let size = size.unwrap_or_default();
    blocking(move || rw_studio::finish::scopes(&ffmpeg, &film, &input, at, &edits, size).map_err(|e| StudioError::new("scopes", "The scopes could not be read", e.to_string(), "Move the playhead and try again."))).await
}

/// Whether Save can encode on this PC's graphics card (0.8.0): NVIDIA NVENC through the film's ffmpeg.
#[tauri::command]
pub async fn harness_gpu(app: tauri::AppHandle, path: String) -> Result<bool, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let Ok(ffmpeg) = ffmpeg_for(&app, &film) else { return Ok(false) };
    blocking(move || Ok(rw_studio::effects::gpu::works(&ffmpeg, "h264_nvenc"))).await
}

/// The stems the film's edit timeline would give (0.8.0), or none when it has no timeline.
#[tauri::command]
pub async fn film_stems_plan(app: tauri::AppHandle, path: String) -> Result<Option<rw_studio::effects::stems::Plan>, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || Ok(rw_studio::effects::stems::timeline(&film).ok().and_then(|t| rw_studio::effects::stems::plan(&t).ok()).filter(|p| !p.stems.is_empty()))).await
}

/// Write the film's stems (dialogue, music, effects) into out/stems (0.8.0); their paths in the
/// film. Says which stem it's on as "film-stems" events.
#[tauri::command]
pub async fn film_stems(app: tauri::AppHandle, path: String) -> Result<Vec<String>, StudioError> {
    use tauri::Emitter;
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    admitted(work::EDIT, move || {
        rw_studio::effects::stems::export(&ffmpeg, &film, |name| {
            let _ = app.emit("film-stems", serde_json::json!({ "path": path, "stem": name }));
        })
        .map_err(|e| StudioError::new("stems", "The stems could not be written", e.to_string(), "Check the edit's audio tracks and try again."))
    })
    .await
}

/// The film's Blender, or why there is none (editable shots need it).
fn blender_for(app: &tauri::AppHandle, film: &std::path::Path) -> Result<std::path::PathBuf, StudioError> {
    let kit = rw_studio::finishing::toolkit(&crate::studio::places(app), film);
    kit.tools.get("blender").map(std::path::PathBuf::from).filter(|p| p.is_file()).ok_or_else(|| {
        StudioError::new(
            "blender",
            "Editable shots need Blender",
            "Blender isn't installed on this PC, or Reelwright can't find it.".to_string(),
            "Install Blender (free) from blender.org, then open the film again.",
        )
    })
}
fn shot_error(e: anyhow::Error) -> StudioError {
    StudioError::new("shot", "The shot could not be changed", e.to_string(), "Check the shot and try again.")
}

/// The film's editable shots (shots/*.blend), newest first (0.5.4).
#[tauri::command]
pub async fn shots_list(app: tauri::AppHandle, path: String) -> Result<Vec<rw_studio::shots::ShotFile>, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || Ok(rw_studio::shots::list(&film))).await
}

/// A shot's objects, properties and keyframes.
#[tauri::command]
pub async fn shot_inspect(app: tauri::AppHandle, path: String, shot: String) -> Result<serde_json::Value, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let blender = blender_for(&app, &film)?;
    blocking(move || rw_studio::shots::inspect(&blender, &film, &shot).map_err(shot_error)).await
}

/// Apply Effect Controls edits to a shot (the scene before is kept for Undo).
#[tauri::command]
pub async fn shot_apply(app: tauri::AppHandle, path: String, shot: String, edits: serde_json::Value) -> Result<serde_json::Value, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let blender = blender_for(&app, &film)?;
    blocking(move || rw_studio::shots::apply(&blender, &film, &shot, &edits).map_err(shot_error)).await
}

/// Put a shot back as it was before its last edit.
#[tauri::command]
pub async fn shot_undo(app: tauri::AppHandle, path: String, shot: String) -> Result<usize, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || rw_studio::shots::undo(&film, &shot).map_err(shot_error)).await
}

/// Render a shot: a quick preview, or the final render as a new version. Progress as "shot-progress".
#[tauri::command]
pub async fn shot_render(app: tauri::AppHandle, path: String, shot: String, quick: bool) -> Result<String, StudioError> {
    use tauri::Emitter;
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let blender = blender_for(&app, &film)?;
    let ffmpeg = ffmpeg_for(&app, &film)?;
    let emitter = app.clone();
    blocking(move || {
        rw_studio::shots::render(&blender, &ffmpeg, &film, &shot, quick, |pct| {
            let _ = emitter.emit("shot-progress", serde_json::json!({ "path": path, "shot": shot, "pct": pct }));
        })
        .map_err(shot_error)
    })
    .await
}

/// A request to a shot's live Blender viewer: frame, boxes, path, move, edits, inspect, save (0.5.4).
#[tauri::command]
pub async fn shot_live(app: tauri::AppHandle, path: String, shot: String, req: serde_json::Value) -> Result<serde_json::Value, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    let blender = blender_for(&app, &film)?;
    let kit = rw_studio::finishing::toolkit(&crate::studio::places(&app), &film);
    blocking(move || rw_studio::shotlive::request(&blender, &film, &shot, &kit.env, req).map_err(shot_error)).await
}

/// Close a shot's live viewer.
#[tauri::command]
pub async fn shot_live_close(app: tauri::AppHandle, path: String, shot: String) -> Result<(), StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || {
        rw_studio::shotlive::close(&film, &shot);
        Ok(())
    })
    .await
}
