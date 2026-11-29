//! Slice 4's commands: the first-launch "Get the film engine" screen, the
//! hardware check, Recorder capture (rw-record) and Accounts and publishing
//! (rw-publish), each over its module in `rw-studio`.
//!
//! Like `studio.rs`, every command does its work on a blocking worker thread
//! and checks any film path the interface sends with `intake::film_dir`.

use crate::studio::{admitted, blocking, library_root, places};
use crate::update_storage::{ADMISSION, work};
use rw_studio::{
    StudioError, engine_setup, hardware, intake, notes,
    publish::{self, AccountView, Card, Desk, Export, Outcome, PlatformRow, Request},
    recorder::{self, ClipView, Command, Device, Input, LabelChoice, Recorder, RouteTo},
};
use serde::Serialize;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tauri::{Emitter, Manager};

type StudioResult<T> = Result<T, StudioError>;

/* ------------------------------------------------------------ first launch */

/// The download's cancel flag, one attempt at a time.
#[derive(Default)]
pub struct Setup(std::sync::Mutex<Option<Arc<AtomicBool>>>);
impl Setup {
    /// True while a download or install runs (the updater refuses to install meanwhile).
    pub fn running(&self) -> bool {
        self.0.lock().map(|r| r.is_some()).unwrap_or(true)
    }
}

/// What the film engine still needs: the first-launch screen opens when it is not ready.
#[tauri::command]
pub async fn engine_setup_status(app: tauri::AppHandle) -> StudioResult<engine_setup::Status> {
    let places = places(&app);
    blocking(move || Ok(engine_setup::status(&places))).await
}

/// Download what is missing. Progress arrives as `engine-setup` events; the
/// answer is the status afterwards. TODO(engine): the rw-components API.
#[tauri::command]
pub async fn engine_setup_start(app: tauri::AppHandle, setup: tauri::State<'_, Setup>) -> StudioResult<engine_setup::Status> {
    let _permit = ADMISSION.enter(work::COMPONENTS)?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut running = setup.0.lock().map_err(|_| StudioError::new("setup", "The download is unavailable", "Its state could not be read.", "Restart Reelwright."))?;
        if running.is_some() {
            return Err(StudioError::new("setup", "Already downloading", "The film engine is already being fetched.", "Wait for it, or press Cancel."));
        }
        *running = Some(Arc::clone(&cancel));
    }
    let places = places(&app);
    let emitter = app.clone();
    let result = blocking(move || engine_setup::download(&places, &cancel, |p| { let _ = emitter.emit("engine-setup", p); })).await;
    if let Ok(mut running) = app.state::<Setup>().0.lock() {
        *running = None;
    }
    result
}

#[tauri::command]
pub async fn engine_setup_cancel(setup: tauri::State<'_, Setup>) -> StudioResult<bool> {
    let running = setup.0.lock().map_err(|_| StudioError::new("setup", "The download is unavailable", "Its state could not be read.", "Restart Reelwright."))?;
    Ok(running.as_ref().map(|c| c.store(true, Ordering::Release)).is_some())
}

/* ------------------------------------------------------------ hardware */

/// This computer's hardware verdict in plain words (rw-hardware).
#[tauri::command]
pub async fn hardware_check(app: tauri::AppHandle) -> StudioResult<hardware::Verdict> {
    let volume = app.path().app_local_data_dir().ok().filter(|p| p.exists()).or_else(|| std::env::var_os("LOCALAPPDATA").map(Into::into)).unwrap_or_else(|| "C:\\".into());
    blocking(move || hardware::check(&volume, rw_hardware_setup_bytes())).await
}
/// The first-launch set: its downloads, kept in the cache, plus the installed
/// copies (rw_studio::engine_setup, S10 review; was a 5 GiB estimate).
fn rw_hardware_setup_bytes() -> u64 {
    engine_setup::FIRST_LAUNCH_SPACE
}

/* ------------------------------------------------------------ Recorder */

/// The one capture that may run. `RW_RECORD_FIXTURE=1` (a developer's
/// headless run) records from rw-studio's scripted input instead of a device.
#[derive(Default)]
pub struct Recording(pub Arc<Recorder>);

#[tauri::command]
pub async fn record_devices() -> StudioResult<Vec<Device>> {
    blocking(recorder::devices).await
}

/// Start recording a clip into the film's recordings folder. The microphone
/// opens now, on the user's Record action, and closes at Stop, Cancel or the limit.
#[tauri::command]
pub async fn record_start(app: tauri::AppHandle, recording: tauri::State<'_, Recording>, path: String, label: LabelChoice, device: Option<String>) -> StudioResult<String> {
    // Held until the capture ends (saved, cancelled, stalled or failed).
    let permit = Arc::new(std::sync::Mutex::new(Some(ADMISSION.enter(work::RECORDER)?)));
    let root = library_root(&app)?;
    let rec = Arc::clone(&recording.0);
    let emitter = app.clone();
    blocking(move || {
        let film = intake::film_dir(&root, &path)?;
        let input = if std::env::var_os("RW_RECORD_FIXTURE").is_some() { Input::Fixture(recorder::Fixture::default()) } else { Input::Microphone(device) };
        rec.start(&film, label, input, move |e| {
            let ended = !matches!(e, recorder::Event::Recording { .. });
            let _ = emitter.emit("record-event", e);
            if ended {
                if let Ok(mut held) = permit.lock() {
                    held.take();
                }
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn record_control(recording: tauri::State<'_, Recording>, session: String, command: Command) -> StudioResult<()> {
    recording.0.control(&session, command)
}

#[tauri::command]
pub async fn record_clips(app: tauri::AppHandle, path: String) -> StudioResult<Vec<ClipView>> {
    let root = library_root(&app)?;
    blocking(move || recorder::list(&intake::film_dir(&root, &path)?)).await
}

#[tauri::command]
pub async fn record_trim(app: tauri::AppHandle, path: String, id: String, start_ms: u64, end_ms: u64) -> StudioResult<ClipView> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || recorder::trim(&intake::film_dir(&root, &path)?, &id, start_ms, end_ms)).await
}

#[tauri::command]
pub async fn record_label(app: tauri::AppHandle, path: String, id: String, label: LabelChoice, description: String) -> StudioResult<ClipView> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || recorder::label(&intake::film_dir(&root, &path)?, &id, label, &description)).await
}

/// What routing a clip did, for the interface to act on.
#[derive(Serialize)]
pub struct Routed {
    /// rw-record's hand-off (file, label, word range, ...).
    pub handoff: Value,
    /// For a note: the film's notes after the clip was pinned.
    pub notes: Option<Vec<notes::Note>>,
}

/// Hand a clip on by its label. A note is pinned at its time on the film's
/// notes now; chat, pronunciation and sound hand-offs go back to the interface.
#[tauri::command]
pub async fn record_route(app: tauri::AppHandle, path: String, id: String, to: RouteTo) -> StudioResult<Routed> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || {
        let film = intake::film_dir(&root, &path)?;
        let handoff = recorder::route(&film, &id, to)?;
        let notes = match to {
            RouteTo::Note => {
                let at = handoff["route"]["position_ms"].as_u64().unwrap_or(0) as f64 / 1000.0;
                let seconds = handoff["duration_ms"].as_u64().unwrap_or(0) as f64 / 1000.0;
                let text = format!("Voice note ({seconds:.1} s): recordings\\{id}.wav. Not transcribed yet.");
                Some(notes::add(&root, &path, at, &text)?)
            }
            _ => None,
        };
        Ok(Routed { handoff, notes })
    })
    .await
}

/* ------------------------------------------------------------ Accounts and publishing */

/// The publishing desk (rw-publish's host, opened on first use) and the
/// cancel flag of a sign-in that is waiting for its reply.
#[derive(Default)]
pub struct Publishing {
    pub desk: Arc<Desk>,
    pub connecting: std::sync::Mutex<Option<Arc<AtomicBool>>>,
}

/// YouTube's row in a copy without the desktop registration Google needs.
pub const YOUTUBE_WAITS: &str = "Direct posting opens once Google approves Reelwright. Until then, Reelwright prepares the video and text and opens YouTube's upload page.";

/// A platform as Accounts and the Publish dock show it: rw-studio's row, with
/// the route this copy of Reelwright can really take. A platform whose official
/// sign-in this copy cannot complete is a guided export (`awaiting`), so no
/// Connect is offered that would fail.
#[derive(Serialize)]
pub struct PlatformChoice {
    #[serde(flatten)]
    pub(crate) row: PlatformRow,
    /// Direct posting waits for the platform to approve Reelwright; until then, guided export.
    pub(crate) awaiting: bool,
}

/// Whether this copy carries the YouTube desktop registration that Google's
/// token endpoint requires (the private build's Credential Manager slot or
/// embedded resource). rw-publish answers with a bool only; nothing is read out.
fn youtube_registration_present() -> bool {
    publish::youtube_registration_present()
}

/// The rows as this copy can serve them: an official sign-in that cannot be
/// completed here (no compiled client, or for YouTube no desktop registration)
/// becomes a guided export with words that say why.
pub fn choices(rows: Vec<PlatformRow>, youtube_registered: bool) -> Vec<PlatformChoice> {
    rows.into_iter()
        .map(|mut row| {
            let direct = row.route == "api" && row.registered && (row.platform != publish::Platform::Youtube || youtube_registered);
            let awaiting = row.route == "api" && !direct;
            if awaiting {
                row.route = "manual";
                row.registered = false;
                row.note = match row.platform {
                    publish::Platform::Youtube => YOUTUBE_WAITS,
                    publish::Platform::Linkedin => "LinkedIn uses guided export. Prepare the video and text here, then upload them on LinkedIn's posting page.",
                    _ => "Direct posting is not available in this copy of Reelwright. Reelwright prepares the video and text and opens the platform's own page.",
                };
            }
            PlatformChoice { row, awaiting }
        })
        .collect()
}
pub(crate) fn available() -> Vec<PlatformChoice> {
    choices(publish::platforms(), youtube_registration_present())
}

#[tauri::command]
pub async fn publish_platforms() -> StudioResult<Vec<PlatformChoice>> {
    Ok(available())
}

#[tauri::command]
pub async fn publish_accounts(publishing: tauri::State<'_, Publishing>) -> StudioResult<Vec<AccountView>> {
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.accounts()).await
}

/// Connect: the platform's own sign-in page opens in the system browser on
/// this click, and the answer is the connected account.
#[tauri::command]
pub async fn publish_connect(app: tauri::AppHandle, publishing: tauri::State<'_, Publishing>, platform: publish::Platform) -> StudioResult<AccountView> {
    // A sign-in this copy cannot complete never opens the browser.
    if let Some(waiting) = available().into_iter().find(|c| c.row.platform == platform && c.awaiting) {
        return Err(StudioError::new("not_registered", format!("{} cannot be connected in this copy of Reelwright", waiting.row.name), waiting.row.note, "Use Export: Reelwright prepares the video and the text, and you post it on the platform's own page. Nothing was opened."));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut c) = publishing.connecting.lock() {
        if let Some(old) = c.replace(Arc::clone(&cancel)) {
            old.store(true, Ordering::Release);
        }
    }
    let desk = Arc::clone(&publishing.desk);
    let result = blocking(move || desk.connect(platform, publish::open_in_browser, &cancel)).await;
    if let Ok(mut c) = app.state::<Publishing>().connecting.lock() {
        *c = None;
    }
    result
}

#[tauri::command]
pub async fn publish_connect_cancel(publishing: tauri::State<'_, Publishing>) -> StudioResult<()> {
    if let Ok(c) = publishing.connecting.lock() {
        if let Some(c) = c.as_ref() {
            c.store(true, Ordering::Release);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn publish_disconnect(publishing: tauri::State<'_, Publishing>, platform: publish::Platform, account: String) -> StudioResult<()> {
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.disconnect(platform, &account)).await
}

/// The review card for one destination. Nothing is sent.
#[tauri::command]
pub async fn publish_review(app: tauri::AppHandle, publishing: tauri::State<'_, Publishing>, path: String, request: Request) -> StudioResult<Card> {
    let root = library_root(&app)?;
    let desk = Arc::clone(&publishing.desk);
    if !matches!(request.platform, publish::Platform::Linkedin | publish::Platform::Instagram) {
        return blocking(move || desk.review(&intake::film_dir(&root, &path)?, &request)).await;
    }
    let places = places(&app);
    admitted(work::EXPORT, move || {
        let film = intake::film_dir(&root, &path)?;
        desk.review(&film, &prepare_platform_request(&film, &places, request)?)
    }).await
}

/// LinkedIn and Instagram post their own prepared variant of the film.
fn prepare_platform_request(film: &std::path::Path, places: &rw_studio::tools::Places, mut request: Request) -> StudioResult<Request> {
    let ffmpeg = rw_studio::tools::find(places, "ffmpeg").ok();
    request.video = match request.platform {
        publish::Platform::Instagram => rw_studio::finishing::prepare_instagram(film, &request.video, ffmpeg.as_deref())?,
        _ => rw_studio::finishing::prepare_linkedin(film, &request.video, ffmpeg.as_deref())?,
    }.video;
    Ok(request)
}

/// The user's Publish click on the card `review_id`.
#[tauri::command]
pub async fn publish_click(publishing: tauri::State<'_, Publishing>, review_id: String, platform: publish::Platform, account: String) -> StudioResult<Outcome> {
    let _permit = ADMISSION.enter(work::PUBLISH)?;
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.publish(&review_id, platform, &account)).await
}

#[tauri::command]
pub async fn publish_recover(publishing: tauri::State<'_, Publishing>, intent: String, platform: publish::Platform, account: String) -> StudioResult<Outcome> {
    let _permit = ADMISSION.enter(work::PUBLISH)?;
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.recover(&intent, platform, &account)).await
}

/// The user looked at the destination after an uncertain upload. Admitted and
/// held by its worker until the record is written: rw-publish changes the
/// vault's seal before its database commit, so an install must never close
/// the app in between (Codex re-review of 5d25940, P2). Nothing is sent.
#[tauri::command]
pub async fn publish_reconcile(publishing: tauri::State<'_, Publishing>, intent: String, platform: publish::Platform, account: String, present: bool) -> StudioResult<Outcome> {
    let desk = Arc::clone(&publishing.desk);
    admitted(work::PUBLISH_RECORD, move || desk.reconcile(&intent, platform, &account, present)).await
}

/// Read the publishing records again for one upload whose end is not known.
#[tauri::command]
pub async fn publish_status(publishing: tauri::State<'_, Publishing>, intent: String, platform: publish::Platform, account: String) -> StudioResult<Outcome> {
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.status(&intent, platform, &account)).await
}

/// Uploads the publishing records still hold open (also after a restart).
#[tauri::command]
pub async fn publish_pending(publishing: tauri::State<'_, Publishing>) -> StudioResult<Vec<publish::Pending>> {
    let desk = Arc::clone(&publishing.desk);
    blocking(move || desk.pending()).await
}

/// Guided manual export: the film and its text side by side in the film's folder.
/// Admitted like a job and held until the export's worker finishes: rw-publish
/// writes the video before its caption, so an install must never close the app
/// in between (Codex review of d79eaca, P1).
#[tauri::command]
pub async fn publish_export(app: tauri::AppHandle, path: String, request: Request) -> StudioResult<Export> {
    let root = library_root(&app)?;
    let places = places(&app);
    admitted(work::EXPORT, move || {
        let film = intake::film_dir(&root, &path)?;
        let request = if matches!(request.platform, publish::Platform::Linkedin | publish::Platform::Instagram) {
            prepare_platform_request(&film, &places, request)?
        } else { request };
        publish::export(&film, &request)
    }).await
}

/// What a destination requires (no network).
#[tauri::command]
pub async fn publish_requirements(app: tauri::AppHandle, path: String, request: Request) -> StudioResult<Value> {
    let root = library_root(&app)?;
    blocking(move || publish::requirements(&intake::film_dir(&root, &path)?, &request)).await
}

/// Open a platform's own upload page in the system browser, on the user's click.
#[tauri::command]
pub async fn publish_open(url: String) -> StudioResult<()> {
    blocking(move || publish::open_in_browser(&url)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(platform: publish::Platform, name: &'static str, route: &'static str, registered: bool) -> PlatformRow {
        PlatformRow { platform, name, route, registered, note: "Uploads through the official API.", composer: platform.composer() }
    }

    /// The public installer has YouTube's public client id compiled in but not
    /// the desktop registration Google's token endpoint requires: YouTube is a
    /// guided export with words that say why, and Connect is never offered.
    /// The private build (registration present) keeps Connect.
    #[test]
    fn youtube_without_the_desktop_registration_is_a_guided_export_until_google_approves() {
        let rows = || {
            vec![
                row(publish::Platform::Youtube, "YouTube", "api", true),
                row(publish::Platform::Linkedin, "LinkedIn", "api", false),
                row(publish::Platform::Tiktok, "TikTok", "manual", false),
            ]
        };
        let public = choices(rows(), false);
        let youtube = serde_json::to_value(&public[0]).unwrap();
        assert_eq!(youtube["platform"], "youtube");
        assert_eq!(youtube["route"], "manual");
        assert_eq!(youtube["registered"], false);
        assert_eq!(youtube["awaiting"], true);
        assert_eq!(youtube["note"], YOUTUBE_WAITS);
        assert_eq!(youtube["composer"], "https://studio.youtube.com/");
        // LinkedIn has no client in this release: the same, in its own words.
        let linkedin = serde_json::to_value(&public[1]).unwrap();
        assert_eq!((linkedin["route"].as_str(), linkedin["awaiting"].as_bool()), (Some("manual"), Some(true)));
        assert!(linkedin["note"].as_str().unwrap().starts_with("LinkedIn uses guided export."));
        // Export-only platforms are as they were.
        let tiktok = serde_json::to_value(&public[2]).unwrap();
        assert_eq!((tiktok["route"].as_str(), tiktok["awaiting"].as_bool()), (Some("manual"), Some(false)));
        assert_eq!(tiktok["note"], "Uploads through the official API.");

        let private = choices(rows(), true);
        let youtube = serde_json::to_value(&private[0]).unwrap();
        assert_eq!((youtube["route"].as_str(), youtube["registered"].as_bool(), youtube["awaiting"].as_bool()), (Some("api"), Some(true), Some(false)));
        // A copy built without the public client id cannot connect YouTube either, registration or not.
        let unbuilt = choices(vec![row(publish::Platform::Youtube, "YouTube", "api", false)], true);
        assert!(unbuilt[0].awaiting && unbuilt[0].row.route == "manual");
    }

    /// The test program carries no embedded registration, as the public build doesn't.
    #[test]
    fn a_build_without_the_private_resource_reports_no_youtube_registration() {
        assert!(!youtube_registration_present());
    }
}
