//! The Finish dock's settings file for the clip in the player (rw_studio::finish_file;
//! docs/SETTINGS.md, "Finish"), and the watcher that tells the dock when someone else (the film's
//! chat) wrote it: `finish-changed`, with what the app kept of the values the user set by hand.
use crate::studio::{blocking, library_root};
use rw_studio::{StudioError, finish_file, intake};
use serde_json::{Map, Value};
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tauri::{Emitter, Manager};

/// How often the open clip's settings are looked at.
const EVERY: Duration = Duration::from_millis(500);

/// The clip the Finish dock has open: (the Library's path for the film, its folder, the clip).
#[derive(Default)]
pub struct FinishWatch {
    open: Mutex<Option<(String, PathBuf, String)>>,
}

impl FinishWatch {
    fn set(&self, open: Option<(String, PathBuf, String)>) {
        *self.open.lock().unwrap_or_else(|p| p.into_inner()) = open;
    }
    fn get(&self) -> Option<(String, PathBuf, String)> {
        self.open.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Look at the open clip's settings twice a second; tell the dock when someone else changed them.
pub fn watch(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("finish-watch".into()).spawn(move || {
        loop {
            std::thread::sleep(EVERY);
            if let Some((path, film, clip)) = app.state::<FinishWatch>().get() {
                notice(&app, &path, &film, &clip);
            }
        }
    });
}

fn notice(app: &tauri::AppHandle, path: &str, film: &std::path::Path, clip: &str) {
    if let Some(s) = finish_file::outside_change(film, clip) {
        let _ = app.emit("finish-changed", serde_json::json!({ "path": path, "clip": clip, "state": s }));
    }
}

/// A clip's settings (none while it has no file); its file is watched from now on.
#[tauri::command]
pub async fn finish_settings_get(app: tauri::AppHandle, path: String, clip: String) -> Result<finish_file::State, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    finish_file::path_of(&film, &clip)?;
    app.state::<FinishWatch>().set(Some((path, film.clone(), clip.clone())));
    blocking(move || finish_file::load(&film, &clip)).await
}

/// Change a clip's settings by dotted path, with paths put on (`add`) or taken off (`drop`) the list
/// of those set by hand; the file as it then is comes back.
#[tauri::command]
pub async fn finish_settings_set(app: tauri::AppHandle, path: String, clip: String, changes: Map<String, Value>, add: Vec<String>, drop: Vec<String>, whole: Option<bool>) -> Result<finish_file::State, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || finish_file::set(&film, &clip, &changes, &add, &drop, whole.unwrap_or(false))).await
}

/// The chat removed the clip's settings file: write the last good settings the app saw back as it.
#[tauri::command]
pub async fn finish_settings_put_back(app: tauri::AppHandle, path: String, clip: String) -> Result<finish_file::State, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || finish_file::put_back(&film, &clip)).await
}

/// The user leaves the clip's settings removed: they aren't offered back again.
#[tauri::command]
pub async fn finish_settings_let_go(app: tauri::AppHandle, path: String, clip: String) -> Result<(), StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || finish_file::let_go(&film, &clip)).await
}

/// The player left the clip: its file isn't watched any more.
#[tauri::command]
pub fn finish_settings_close(app: tauri::AppHandle) {
    app.state::<FinishWatch>().set(None);
}
