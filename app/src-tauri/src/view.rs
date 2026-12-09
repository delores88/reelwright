//! The film's view file (rw_studio::view; docs/SETTINGS.md, "The film's view"): what the Scopes
//! dock shows, and the watcher that tells the Studio when someone else (the film's chat) wrote it:
//! `view-changed`, with the view as written.
use crate::{
    studio::{admitted, blocking, library_root},
    update_storage::work,
};
use rw_studio::{StudioError, intake, view};
use serde_json::Value;
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tauri::{Emitter, Manager};

/// How often the open film's view is looked at.
const EVERY: Duration = Duration::from_millis(500);

/// The film open in the Studio: (the Library's path for it, its folder).
#[derive(Default)]
pub struct ViewWatch {
    open: Mutex<Option<(String, PathBuf)>>,
}

impl ViewWatch {
    fn set(&self, open: Option<(String, PathBuf)>) {
        *self.open.lock().unwrap_or_else(|p| p.into_inner()) = open;
    }
    fn get(&self) -> Option<(String, PathBuf)> {
        self.open.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Look at the open film's view twice a second; tell the Studio when someone else changed it.
pub fn watch(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("view-watch".into()).spawn(move || {
        loop {
            std::thread::sleep(EVERY);
            if let Some((path, film)) = app.state::<ViewWatch>().get()
                && let Some(v) = view::outside_change(&film)
            {
                let _ = app.emit("view-changed", serde_json::json!({ "path": path, "view": v }));
            }
        }
    });
}

/// The film's view (null without a file); the film's file is watched from now on.
#[tauri::command]
pub async fn film_view_get(app: tauri::AppHandle, path: String) -> Result<Option<Value>, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    app.state::<ViewWatch>().set(Some((path, film.clone())));
    blocking(move || Ok(view::load(&film))).await
}

/// Save the view the user set into the film's file; refused while a change the chat wrote is
/// waiting to be shown.
#[tauri::command]
pub async fn film_view_set(app: tauri::AppHandle, path: String, view: Value) -> Result<(), StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    admitted(work::EDIT, move || view::save(&film, &view)).await
}
