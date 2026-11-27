//! The asset bin and the tool tray (0.3), over `rw_studio::assets`
//! (`rw assets index|add|remove`) and `rw_studio::tray` (standing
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

/// Scan the film's assets folder and return its index (each row with `poster_media`).
#[tauri::command]
pub async fn assets_index(app: tauri::AppHandle, path: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        assets::index(&tools::find(&places, "rw")?, ffmpeg(&places).as_deref(), &dir)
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
            last = Some(assets::add(&rw, ff.as_deref(), &dir, &file)?);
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
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let source = assets::staged_source(&inbox, std::path::Path::new(&staged))?;
        assets::add(&tools::find(&places, "rw")?, ffmpeg(&places).as_deref(), &dir, &source)
    })
    .await
}

/// Take one file out of the film's assets, checked against the id the bin showed.
#[tauri::command]
pub async fn assets_remove(app: tauri::AppHandle, path: String, file: String, expected_id: String) -> StudioResult<Value> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        assets::remove(&tools::find(&places, "rw")?, ffmpeg(&places).as_deref(), &dir, &file, &expected_id)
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
