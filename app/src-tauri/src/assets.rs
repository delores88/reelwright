//! The asset bin and the tool tray (0.3), over `rw_studio::assets`
//! (`rw assets index|add|remove|restore|forget`) and `rw_studio::tray` (standing
//! preferences per Library). Films are checked by `intake::film_dir` before
//! anything runs. A picked file comes from the Windows picker opened here; a
//! dropped file only from its copy in the app's inbox (`attachment_stage`),
//! never from any other path the interface sends.
use crate::studio::{blocking, library_root, places, settings_file};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{StudioError, assets, attach, intake, tools, tray};
use serde_json::Value;

type StudioResult<T> = Result<T, StudioError>;

/// FFmpeg when it is installed: posters and media facts need it; the scan runs without it.
fn ffmpeg(places: &tools::Places) -> Option<std::path::PathBuf> {
    tools::find(places, "ffmpeg").ok()
}

/// Make the preview copies the film's video assets need in the background, right after they
/// are indexed (0.8.0), so a clip plays at once when it's first opened. Each finished copy is
/// announced as "preview-ready" with the file's path in the film.
fn warm_previews(app: &tauri::AppHandle, ffmpeg: Option<std::path::PathBuf>, film: &std::path::Path, index: &Value) {
    use tauri::Emitter;
    let Some(ffmpeg) = ffmpeg else { return };
    let files = rw_studio::playable::videos_in_index(film, index);
    let (app, root) = (app.clone(), film.to_path_buf());
    rw_studio::playable::warm(ffmpeg, film.to_path_buf(), files, move |f| {
        let file = f.strip_prefix(&root).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let _ = app.emit("preview-ready", serde_json::json!({ "file": file }));
    });
}

/// Tell the bin what the film engine is doing on this film (0.8.1): "assets-step" with the film's path as the
/// interface sent it, what the engine is doing in words, and the time limit it set for that step, if any.
fn steps(app: tauri::AppHandle, path: String) -> impl FnMut(&assets::Step) + Send + 'static {
    use tauri::Emitter;
    move |s| {
        let _ = app.emit("assets-step", serde_json::json!({ "path": path, "doing": s.doing, "limit_ms": s.limit_ms }));
    }
}

/// Scan the film's assets folder and return its index (each row with `poster_media`).
#[tauri::command]
pub async fn assets_index(app: tauri::AppHandle, path: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    let mut on_step = steps(app.clone(), path.clone());
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let ff = ffmpeg(&places);
        let index = assets::index(&tools::find(&places, "rw")?, ff.as_deref(), &dir, &mut on_step)?;
        warm_previews(&app, ff, &dir, &index);
        Ok(index)
    })
    .await
}

/// Choose files in the Windows picker and copy each into the film's assets.
/// The index after the last one; None when the picker is cancelled.
#[tauri::command]
pub async fn assets_add_pick(app: tauri::AppHandle, path: String) -> StudioResult<Option<Value>> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let root = library_root(&app)?;
    let places = places(&app);
    let dialog = app.dialog().clone();
    // The picker opens in the user's Pictures folder (0.3.2), not wherever the app was started from.
    let start = app.path().picture_dir().ok().filter(|d| d.is_dir());
    let mut on_step = steps(app.clone(), path.clone());
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let mut picker = dialog.file().set_title("Add photos, clips, audio, music, logos or fonts to the film");
        if let Some(start) = start {
            picker = picker.set_directory(start);
        }
        let Some(chosen) = picker.blocking_pick_files() else { return Ok(None) };
        // Admitted once the picker has closed, so an open picker never blocks an install.
        let _permit = ADMISSION.enter(work::EDIT)?;
        let rw = tools::find(&places, "rw")?;
        let ff = ffmpeg(&places);
        let mut last = None;
        for file in chosen.into_iter().take(64).filter_map(|f| f.into_path().ok()) {
            last = Some(assets::add(&rw, ff.as_deref(), &dir, &file, &mut on_step)?);
        }
        if let Some(index) = &last {
            warm_previews(&app, ff, &dir, index);
        }
        Ok(last)
    })
    .await
}

/// A file dropped on the tray, the chat or the bin, by its copy in the app's inbox.
#[tauri::command]
pub async fn assets_add_staged(app: tauri::AppHandle, path: String, staged: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    let inbox = attach::inbox().ok_or_else(|| StudioError::new("io", "Reelwright could not find its data folder", "Windows did not say where LOCALAPPDATA is.", "Restart Reelwright."))?;
    let mut on_step = steps(app.clone(), path.clone());
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let source = assets::staged_source(&inbox, std::path::Path::new(&staged))?;
        let ff = ffmpeg(&places);
        let index = assets::add_staged(&tools::find(&places, "rw")?, ff.as_deref(), &dir, &source, &mut on_step)?;
        warm_previews(&app, ff, &dir, &index);
        Ok(index)
    })
    .await
}

/// Take one file out of the film's assets, checked against the id the bin showed.
#[tauri::command]
pub async fn assets_remove(app: tauri::AppHandle, path: String, file: String, expected_id: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    let mut on_step = steps(app.clone(), path.clone());
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        assets::remove(&tools::find(&places, "rw")?, ffmpeg(&places).as_deref(), &dir, &file, &expected_id, &mut on_step)
    })
    .await
}

/// Put back an original the chat (or anything outside the app) deleted or replaced in the film's
/// assets, or let it go and free its space: `action` is "restore" or "forget" (rw_core::originals).
#[tauri::command]
pub async fn assets_original(app: tauri::AppHandle, path: String, file: String, action: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    let mut on_step = steps(app.clone(), path.clone());
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let ff = ffmpeg(&places);
        let index = assets::original(&tools::find(&places, "rw")?, ff.as_deref(), &dir, &action, &file, &mut on_step)?;
        if action == "restore" {
            warm_previews(&app, ff, &dir, &index);
        }
        Ok(index)
    })
    .await
}

/// The tray's standing preferences for this Library; with `preferences`, replace them first.
#[tauri::command]
pub async fn tray_preferences(app: tauri::AppHandle, preferences: Option<tray::Preferences>) -> StudioResult<tray::Preferences> {
    let root = library_root(&app)?;
    let file = settings_file(&app).and_then(|f| f.parent().map(|d| d.join("tray.json"))).ok_or_else(|| StudioError::new("io", "Reelwright could not find its settings folder", "Windows did not say where it is.", "Restart Reelwright."))?;
    blocking(move || match preferences {
        Some(p) => tray::save(&file, &root, &p),
        None => Ok(tray::load(&file, &root)),
    })
    .await
}
