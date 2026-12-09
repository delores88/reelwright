//! Recording from a camera and the screen (0.9.0) over `rw_studio::capture`: a take's start,
//! its pieces as the window's MediaRecorder writes them (raw bytes), Stop and Cancel, placing the
//! finished takes on the edit, Windows' privacy switches, the Recorder's settings file the film's
//! chat reads and writes (`edit/recorder.json`), a watcher that tells the window when the
//! chat changed that file or a recording's own files, and the takes a closed or crashed app cut
//! off, offered back when their film opens.
//!
//! The camera and microphone are opened by the window, on the user's Record or preview, or on the
//! chat's `"record": "start"`; the main window allows them for the app's own page only
//! (`window::allow_media`), so WebView2's own prompt never shows and can't be left on Block. Windows'
//! privacy switches still decide, and are only ever read.

use crate::studio::{blocking, library_root, places};
use crate::update_storage::{ADMISSION, Permit, work};
use rw_studio::{
    StudioError,
    capture::{
        Begin, CutOff, Placed, Saved, Takes, control,
        place::Corner,
        privacy::{self, Access, Device},
    },
    intake,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tauri::{Emitter, Manager};

type StudioResult<T> = Result<T, StudioError>;

/// The takes recording now, each with the admission permit it holds until it ends (an update
/// waits for them), and the films whose Recorder files are watched.
#[derive(Default)]
pub struct Capture {
    pub takes: Arc<Takes>,
    permits: Mutex<HashMap<String, Permit<'static>>>,
    watched: Mutex<Option<(String, PathBuf)>>,
}

impl Capture {
    /// True while a take records (an update waits).
    pub fn busy(&self) -> bool {
        self.takes.running() > 0
    }
}

fn ffmpeg_for(app: &tauri::AppHandle, film: &Path) -> StudioResult<PathBuf> {
    rw_studio::finishing::toolkit(&places(app), film).tools.get("ffmpeg").map(PathBuf::from).filter(|p| p.is_file()).ok_or_else(rw_studio::tools::ffmpeg_not_set_up)
}

/// Start a take in the film: the answer is its id, for its pieces, Stop and Cancel.
#[tauri::command]
pub async fn capture_begin(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, path: String, begin: Begin) -> StudioResult<String> {
    let permit = ADMISSION.enter(work::CAPTURE)?;
    let root = library_root(&app)?;
    let takes = Arc::clone(&capture.takes);
    let a = app.clone();
    let id = blocking(move || {
        let film = intake::film_dir(&root, &path)?;
        let ffmpeg = ffmpeg_for(&a, &film)?;
        takes.begin(&film, &ffmpeg, begin)
    })
    .await?;
    capture.permits.lock().unwrap_or_else(|p| p.into_inner()).insert(id.clone(), permit);
    Ok(id)
}

/// The next piece of a take, as raw bytes, with the take's id in the `x-rw-take` header.
#[tauri::command]
pub async fn capture_piece(request: tauri::ipc::Request<'_>, capture: tauri::State<'_, Capture>) -> StudioResult<()> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(StudioError::refused("The recording's piece did not arrive."));
    };
    let id = request.headers().get("x-rw-take").and_then(|v| v.to_str().ok()).map(str::to_owned).ok_or_else(|| StudioError::refused("The piece names no take."))?;
    let bytes = bytes.clone();
    let takes = Arc::clone(&capture.takes);
    blocking(move || takes.piece(&id, &bytes)).await
}

/// Stop a take and keep it in assets/recordings.
#[tauri::command]
pub async fn capture_end(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, take: String) -> StudioResult<Saved> {
    let takes = Arc::clone(&capture.takes);
    let id = take.clone();
    let result = blocking(move || takes.end(&id)).await;
    app.state::<Capture>().permits.lock().unwrap_or_else(|p| p.into_inner()).remove(&take);
    result
}

/// Stop a take and keep nothing of it.
#[tauri::command]
pub async fn capture_cancel(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, take: String) -> StudioResult<()> {
    let takes = Arc::clone(&capture.takes);
    let id = take.clone();
    let result = blocking(move || takes.cancel(&id)).await;
    app.state::<Capture>().permits.lock().unwrap_or_else(|p| p.into_inner()).remove(&take);
    result
}

/// The takes in the film the app never finished (it closed or crashed while they recorded), for
/// the window to offer back when the film opens.
#[tauri::command]
pub async fn capture_cut_off(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, path: String) -> StudioResult<Vec<CutOff>> {
    let root = library_root(&app)?;
    let takes = Arc::clone(&capture.takes);
    blocking(move || Ok(takes.cut_off(&intake::film_dir(&root, &path)?))).await
}

/// Make a cut-off take into its video in assets/recordings, as Stop would have.
#[tauri::command]
pub async fn capture_recover(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, path: String, take: String) -> StudioResult<Saved> {
    let root = library_root(&app)?;
    let takes = Arc::clone(&capture.takes);
    let a = app.clone();
    crate::studio::admitted(work::TAKE_RECOVER, move || {
        let film = intake::film_dir(&root, &path)?;
        let ffmpeg = ffmpeg_for(&a, &film)?;
        takes.recover(&film, &ffmpeg, &take)
    })
    .await
}

/// Put finished takes on the film's edit at `at` seconds, each on a new pair of tracks.
#[tauri::command]
pub async fn capture_place(app: tauri::AppHandle, path: String, at: f64, takes: Vec<Saved>, corner: Option<Corner>) -> StudioResult<Placed> {
    let film = crate::timeline::opened(&app, &path)?;
    crate::studio::admitted(work::EDIT, move || rw_studio::capture::place(&film, at, &takes, corner.unwrap_or_default())).await
}

/// A take's file as it is now, for its card (the chat may have trimmed, replaced or removed it).
#[tauri::command]
pub async fn capture_look(app: tauri::AppHandle, path: String, file: String) -> StudioResult<Option<rw_studio::capture::Look>> {
    let root = library_root(&app)?;
    let a = app.clone();
    blocking(move || {
        let film = intake::film_dir(&root, &path)?;
        let ffmpeg = ffmpeg_for(&a, &film).unwrap_or_default();
        Ok(rw_studio::capture::look(&film, &ffmpeg, &file))
    })
    .await
}

/// One device's switch, with the words for it when it is off.
#[derive(Serialize)]
pub struct Switch {
    access: Access,
    /// What happened, and what to do, when Windows keeps the device from Reelwright.
    said: Option<String>,
    fix: Option<String>,
}

#[derive(Serialize)]
pub struct PrivacyView {
    camera: Switch,
    microphone: Switch,
}

fn switch(device: Device, access: Access) -> Switch {
    let w = privacy::words(device, access);
    Switch { access, said: w.as_ref().map(|w| w.0.clone()), fix: w.map(|w| w.1) }
}

/// Windows' privacy switches for the camera and the microphone, as they are now (read only).
#[tauri::command]
pub async fn capture_privacy() -> StudioResult<PrivacyView> {
    blocking(|| {
        let p = privacy::now();
        Ok(PrivacyView { camera: switch(Device::Camera, p.camera), microphone: switch(Device::Microphone, p.microphone) })
    })
    .await
}

/// Open Windows' Settings page with the camera's or the microphone's switches, on the user's click.
#[tauri::command]
pub async fn capture_open_privacy(device: String) -> StudioResult<()> {
    let d = match device.as_str() {
        "camera" => Device::Camera,
        "microphone" => Device::Microphone,
        _ => return Err(StudioError::refused("Only the camera's and the microphone's settings open from here.")),
    };
    privacy::open_settings(d).map_err(|e| StudioError::io("Opening Windows Settings", &e))
}

/// The film's Recorder settings (edit/recorder.json), with a change the chat made noticed first.
#[tauri::command]
pub async fn capture_settings(app: tauri::AppHandle, path: String, settings: Option<Value>) -> StudioResult<Value> {
    let root = library_root(&app)?;
    let a = app.clone();
    let p = path.clone();
    blocking(move || {
        let film = intake::film_dir(&root, &p)?;
        notice_settings(&a, &p, &film);
        match settings {
            Some(s) => control::save(&film, &s),
            None => Ok(control::read(&film)),
        }
    })
    .await
}

/// Watch this film's Recorder files from now on (the one the window has open; `None` for none).
#[tauri::command]
pub async fn capture_watch(app: tauri::AppHandle, capture: tauri::State<'_, Capture>, path: Option<String>) -> StudioResult<()> {
    let watched = match path {
        Some(p) => {
            let film = intake::film_dir(&library_root(&app)?, &p)?;
            Some((p, film))
        }
        None => None,
    };
    *capture.watched.lock().unwrap_or_else(|p| p.into_inner()) = watched;
    Ok(())
}

fn notice_settings(app: &tauri::AppHandle, path: &str, film: &Path) {
    if let Some(m) = control::outside(film) {
        let _ = app.emit("recorder-changed", serde_json::json!({ "path": path, "settings": m.settings, "kept": m.kept, "released": m.released, "record": m.record }));
    }
}

/// The size and time of each file a watch covers.
type Stamps = HashMap<PathBuf, (u64, SystemTime)>;

fn stamps(dir: &Path, ext: &str) -> Stamps {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), (m.len(), m.modified().ok()?)))
        })
        .collect()
}

/// What changed between two looks: names (without the extension) added, changed or gone.
fn changed(before: &Stamps, now: &Stamps) -> Vec<String> {
    let mut out: Vec<String> = now.iter().filter(|(p, s)| before.get(*p) != Some(s)).chain(before.iter().filter(|(p, _)| !now.contains_key(*p))).filter_map(|(p, _)| p.file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
    out.sort();
    out.dedup();
    out
}

/// Look at the watched film twice a second: the Recorder's settings file (the chat's changes,
/// with the user's values put back), the mic clips' sidecars in recordings/ (a trim or label the
/// chat changed) and the takes in assets/recordings.
pub fn watch(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("capture-watch".into()).spawn(move || {
        let mut last: Option<(PathBuf, Stamps, Stamps)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let Some((path, film)) = app.state::<Capture>().watched.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
                last = None;
                continue;
            };
            notice_settings(&app, &path, &film);
            let clips = stamps(&film.join("recordings"), "json");
            let takes = stamps(&film.join(rw_studio::capture::TAKES_DIR), "mp4");
            if let Some((f, c0, t0)) = &last
                && f == &film
            {
                let (c, t) = (changed(c0, &clips), changed(t0, &takes));
                if !c.is_empty() || !t.is_empty() {
                    let _ = app.emit("recordings-changed", serde_json::json!({ "path": path, "clips": c, "takes": t }));
                }
            }
            last = Some((film, clips, takes));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_names_each_file_added_changed_or_gone_once() {
        let t = SystemTime::UNIX_EPOCH;
        let s = |v: &[(&str, u64)]| -> Stamps { v.iter().map(|(n, l)| (PathBuf::from(format!("r/{n}.json")), (*l, t))).collect() };
        assert!(changed(&s(&[("a", 1)]), &s(&[("a", 1)])).is_empty());
        assert_eq!(changed(&s(&[("a", 1), ("b", 1)]), &s(&[("a", 2), ("c", 1)])), ["a", "b", "c"]);
    }
}
