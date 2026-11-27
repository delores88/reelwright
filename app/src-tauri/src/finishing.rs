//! Native boundaries for finishing the selected output from a creative session.
use crate::{
    studio::{admitted, blocking, library_root, places},
    update_storage::{ADMISSION, work},
};
use rw_studio::{
    StudioError,
    finishing::{self, Finished, Toolkit},
    intake, tools,
};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub async fn harness_tools(app: tauri::AppHandle, path: String) -> Result<Toolkit, StudioError> {
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        Ok(finishing::toolkit(
            &places,
            &intake::film_dir(&root, &path)?,
        ))
    })
    .await
}

#[tauri::command]
pub async fn harness_export(
    app: tauri::AppHandle,
    path: String,
    relative: String,
    shape: Option<String>,
) -> Result<Option<Finished>, StudioError> {
    let root = library_root(&app)?;
    let places = places(&app);
    let dialog = app.dialog().clone();
    blocking(move || {
        let film = intake::film_dir(&root, &path)?;
        let title = finishing::suggested_name(&relative, shape.as_deref())?;
        let Some(chosen) = dialog
            .file()
            .set_title("Export selected output")
            .set_file_name(title)
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let target = chosen
            .into_path()
            .map_err(|_| StudioError::refused("Choose a file on this computer."))?;
        let _permit = ADMISSION.enter(work::EXPORT)?;
        let ffmpeg = tools::find(&places, "ffmpeg").ok();
        finishing::export(
            &film,
            &relative,
            &target,
            shape.as_deref(),
            ffmpeg.as_deref(),
        )
        .map(Some)
    })
    .await
}

#[tauri::command]
pub async fn harness_prepare_publish(
    app: tauri::AppHandle,
    path: String,
    relative: String,
    shape: Option<String>,
) -> Result<Finished, StudioError> {
    let root = library_root(&app)?;
    let places = places(&app);
    admitted(work::EXPORT, move || {
        let film = intake::film_dir(&root, &path)?;
        let ffmpeg = tools::find(&places, "ffmpeg").ok();
        finishing::prepare_publish(&film, &relative, shape.as_deref(), ffmpeg.as_deref())
    })
    .await
}

/// An explicit click opens the official download page. The harness never installs the optional tool itself.
#[tauri::command]
pub async fn harness_blender_download() -> Result<(), StudioError> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
    blocking(|| {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| r"C:\Windows".into());
        Command::new(system.join("System32/rundll32.exe"))
            .args(["url.dll,FileProtocolHandler", finishing::BLENDER_DOWNLOAD])
            .creation_flags(0x08000000)
            .spawn()
            .map(|_| ())
            .map_err(|e| StudioError::io("Opening Blender's download page", &e))
    })
    .await
}
