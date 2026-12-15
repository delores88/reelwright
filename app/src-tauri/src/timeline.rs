//! The edit timeline's commands (docs/TIMELINE.md section 3) and the watcher that tells the
//! Studio when someone else (the chat) wrote a film's `edit/timeline.json`.
use crate::{
    studio::{admitted, blocking, library_root, places},
    update_storage::work,
};
use rw_studio::{
    StudioError,
    finish::Format,
    intake,
    timeline::{
        self, Opened, Saved, Start, Timeline, Undone,
        interchange::{self, Kind},
        render::{self, Quality},
    },
    tools::Places,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{Emitter, Manager};

/// How many films' edits are watched at once (the most recently opened).
const WATCH_AT_MOST: usize = 16;
/// How often the watched edits are looked at.
const EVERY: Duration = Duration::from_millis(500);

/// The films whose edit the Studio has open, and one render at a time per film.
#[derive(Default)]
pub struct Timelines {
    /// (the Library's path for the film, its folder), oldest first.
    watched: Mutex<Vec<(String, PathBuf)>>,
    rendering: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl Timelines {
    fn watch(&self, path: &str, film: &Path) {
        let mut w = self.watched.lock().unwrap_or_else(|p| p.into_inner());
        w.retain(|(p, _)| p != path);
        w.push((path.to_owned(), film.to_path_buf()));
        if w.len() > WATCH_AT_MOST {
            w.remove(0);
        }
    }

    fn watched(&self) -> Vec<(String, PathBuf)> {
        self.watched.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Held while a film's edit renders: two renders of one film would share its output names.
    fn render_lock(&self, film: &Path) -> Arc<Mutex<()>> {
        self.rendering.lock().unwrap_or_else(|p| p.into_inner()).entry(film.to_path_buf()).or_default().clone()
    }
}

/// Look at every watched edit twice a second; tell the Studio when someone else changed one.
pub fn watch(app: tauri::AppHandle) {
    // The Studio's own writes to an edit are the user's changes in Reelwright: the film chat's
    // history takes them in as seen, so it never calls them a change outside the chat.
    let writer = app.clone();
    timeline::on_studio_write(move |film| {
        if let Ok(dir) = crate::harness::store(&writer, film) {
            rw_studio::harness::edit_written_by_studio(&dir, film);
        }
    });
    let _ = std::thread::Builder::new().name("timeline-watch".into()).spawn(move || {
        loop {
            std::thread::sleep(EVERY);
            for (path, film) in app.state::<Timelines>().watched() {
                notice(&app, &path, &film);
            }
        }
    });
}

/// Emit `timeline-changed` when the film's edit changed outside the app since it was last seen
/// (the edit before that change is kept as a version, so Undo takes it back), and
/// `rw-kept-by-hand` when that change touched values the user set by hand: those it changed
/// unasked are put back, those that couldn't go back without breaking the edit are named with why,
/// the paths it took off the lists (released) are named, and items holding some that it took away
/// are named (docs/TIMELINE.md section 2).
fn notice(app: &tauri::AppHandle, path: &str, film: &Path) {
    if let Some(o) = timeline::outside_change(film) {
        // Not the chat's (no message running) and not the Studio's: the film's chat history says
        // "Timeline changed outside the chat" with what changed (0.9.2), and the open chat shows it.
        if let Ok(dir) = crate::harness::store(app, film)
            && let Some(line) = rw_studio::harness::note_outside_edit(&dir, film)
        {
            let _ = app.emit("film-chat-note", serde_json::json!({ "path": path, "text": line }));
        }
        // not_kept: the edit before the change couldn't be kept as a version; the dock says so (0.8.2).
        let _ = app.emit("timeline-changed", serde_json::json!({ "path": path, "revision": o.revision, "not_kept": o.not_kept }));
        if !o.by_hand.is_empty() {
            let b = &o.by_hand;
            let _ = app.emit("rw-kept-by-hand", serde_json::json!({ "path": path, "kept": b.kept, "not_kept": b.not_kept, "released": b.released, "replaced": b.replaced }));
        }
    }
}

/// The film's folder; its edit is watched from now on, and a change not yet reported is reported
/// before the command reads or writes the edit.
pub(crate) fn opened(app: &tauri::AppHandle, path: &str) -> Result<PathBuf, StudioError> {
    let film = intake::film_dir(&library_root(app)?, path)?;
    app.state::<Timelines>().watch(path, &film);
    notice(app, path, &film);
    Ok(film)
}

fn ffmpeg_in(places: &Places, film: &Path) -> Option<PathBuf> {
    rw_studio::finishing::toolkit(places, film).tools.get("ffmpeg").map(PathBuf::from).filter(|p| p.is_file())
}

/// What ffmpeg says a source is, when the film tools are set up (lengths and sizes for a new edit
/// or an export; without them a new edit still starts, with what can be known from the files).
fn prober(ffmpeg: Option<PathBuf>) -> impl Fn(&Path) -> Option<timeline::Media> {
    move |p| ffmpeg.as_deref().and_then(|f| timeline::probe(f, p))
}

/// The film's edit and its revision (`timeline` null when the film has none yet). `shown`: the
/// caller saves the whole edit from this copy (the Edit view), so its docks now show every pin on
/// disk (`timeline::load_shown`); any other reader leaves it out.
#[tauri::command]
pub async fn timeline_get(app: tauri::AppHandle, path: String, shown: Option<bool>) -> Result<Opened, StudioError> {
    let film = opened(&app, &path)?;
    blocking(move || if shown == Some(true) { timeline::load_shown(&film) } else { timeline::load(&film) }).await
}

/// Save the edit over the revision it was opened at; refused when that is stale.
#[tauri::command]
pub async fn timeline_save(app: tauri::AppHandle, path: String, timeline: Timeline, base: String) -> Result<Saved, StudioError> {
    let film = opened(&app, &path)?;
    admitted(work::EDIT, move || timeline::save(&film, &timeline, &base)).await
}

/// What the film's chat recorded about a file it made from an original (`<file>.made.json`), so the
/// inspector can name the original and put the clip back on it; null for any other file.
#[tauri::command]
pub async fn timeline_made(app: tauri::AppHandle, path: String, source: String) -> Result<Option<timeline::made::Made>, StudioError> {
    let film = intake::film_dir(&library_root(&app)?, &path)?;
    blocking(move || Ok(timeline::made::made(&film, &source))).await
}

/// Start the edit from the chat's clips, the assets, or nothing (the edit before is kept as a version).
#[tauri::command]
pub async fn timeline_new(app: tauri::AppHandle, path: String, from: Start) -> Result<Opened, StudioError> {
    let film = opened(&app, &path)?;
    let places = places(&app);
    admitted(work::EDIT, move || {
        let probe = prober(ffmpeg_in(&places, &film));
        timeline::new(&film, from, probe)
    })
    .await
}

/// Render the saved edit: a preview for the player, or a final file in out/. Progress comes as
/// `timeline-progress { path, quality, pct }`; returns the output, film-relative.
#[tauri::command]
pub async fn timeline_render(app: tauri::AppHandle, path: String, quality: Quality, format: Option<Format>, gpu: Option<bool>) -> Result<String, StudioError> {
    let film = opened(&app, &path)?;
    let places = places(&app);
    let emitter = app.clone();
    let lock = app.state::<Timelines>().render_lock(&film);
    admitted(work::EXPORT, move || {
        let _one = lock.lock().unwrap_or_else(|p| p.into_inner());
        let ffmpeg = ffmpeg_in(&places, &film).ok_or_else(rw_studio::tools::ffmpeg_not_set_up)?;
        let t = timeline::load(&film)?
            .timeline
            .ok_or_else(|| StudioError::new("timeline", "There is no edit yet", "This film has no timeline to render.", "Start an edit first."))?;
        let q = match quality {
            Quality::Preview => "preview",
            Quality::Final => "final",
        };
        // A final goes on the graphics card only when asked (Use the graphics card); a preview
        // uses it whenever it works.
        render::render_on(&ffmpeg, &film, &t, quality, format.unwrap_or_default(), gpu.unwrap_or(false), |pct| {
            let _ = emitter.emit("timeline-progress", serde_json::json!({ "path": path, "quality": q, "pct": pct }));
        })
    })
    .await
}

/// The edit preview's stems (0.9.2): each audio clip's sound before its level, by track, beside
/// the preview, and what the player needs to play each clip's level live. None for a preview made
/// before them; no stems when they couldn't be made.
#[tauri::command]
pub async fn timeline_preview_sound(app: tauri::AppHandle, path: String, preview: String) -> Result<Option<PreviewSound>, StudioError> {
    let film = opened(&app, &path)?;
    blocking(move || {
        Ok(render::preview_sound(&film, &preview).map(|doc| {
            let stems: Option<Vec<PreviewStem>> = doc.stems.iter().map(|s| rw_studio::media::reference(&film.join(&s.file)).map(|media| PreviewStem { track: s.track.clone(), media })).collect();
            match stems {
                Some(stems) => PreviewSound { sample_rate: doc.sample_rate, stems, clips: doc.clips },
                None => PreviewSound { sample_rate: doc.sample_rate, stems: Vec::new(), clips: Vec::new() },
            }
        }))
    })
    .await
}

#[derive(serde::Serialize)]
pub struct PreviewSound {
    sample_rate: u32,
    stems: Vec<PreviewStem>,
    clips: Vec<render::StemClip>,
}

#[derive(serde::Serialize)]
pub struct PreviewStem {
    track: String,
    media: rw_studio::media::MediaRef,
}

/// Write the edit for another editor (OTIO, FCPXML, Premiere's XML or an EDL) into out/.
#[tauri::command]
pub async fn timeline_export(app: tauri::AppHandle, path: String, to: Kind) -> Result<String, StudioError> {
    let film = opened(&app, &path)?;
    let places = places(&app);
    admitted(work::EXPORT, move || {
        let probe = prober(ffmpeg_in(&places, &film));
        interchange::export(&film, to, probe)
    })
    .await
}

/// Make the edit from an .otio, .fcpxml, .xml or .edl in the film (the edit before is kept as a version).
#[tauri::command]
pub async fn timeline_import(app: tauri::AppHandle, path: String, file: String) -> Result<Opened, StudioError> {
    let film = opened(&app, &path)?;
    let places = places(&app);
    admitted(work::EDIT, move || {
        let probe = prober(ffmpeg_in(&places, &film));
        interchange::import(&film, &file, probe)
    })
    .await
}

/// Put the newest kept version of the edit back.
#[tauri::command]
pub async fn timeline_undo(app: tauri::AppHandle, path: String) -> Result<Undone, StudioError> {
    let film = opened(&app, &path)?;
    admitted(work::EDIT, move || timeline::undo(&film)).await
}
