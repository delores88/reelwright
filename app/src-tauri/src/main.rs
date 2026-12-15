//! Reelwright's app shell. The Machines view's backend is the render-helper
//! bridge in `rw-bridge`; the Library, the Studio's film and the composer's
//! provider list come from `rw-studio` (see `studio.rs`).
//!
//! Every command runs the bridge on a blocking worker thread, so SSH never
//! stalls the interface. Errors cross to the interface as `BridgeError`
//! cards: fixed words, never SSH output.
//!
//! **What the window is trusted for.** The app's own window (the main
//! WebView, which loads only the packaged interface under a strict content
//! security policy) is trusted for one thing the backend cannot check: that
//! a person compared a helper's fingerprint before confirming it. Everything
//! that can be checked is checked here or in the bridge, whatever the window
//! says: the fingerprint is re-read from the helper and must equal the one
//! confirmed; a result is fetched only for a job this app sent, from this
//! app's own ledger; and job state is kept here, not in the window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod artifacts;
mod assets;
mod capture;
mod director;
mod film02;
mod finish_file;
mod finishing;
mod harness;
mod jobs;
mod onboarding;
mod opinion;
mod report;
mod slice4;
mod socials;
mod sound;
mod studio;
mod timeline;
mod transcript;
mod update_helper;
mod update_storage;
#[cfg(test)]
mod update_testkit;
mod update_verify;
mod view;
mod updates;
mod window;

use update_storage::{ADMISSION, work};

use base64::{Engine, engine::general_purpose::STANDARD};
use rw_bridge::{
    Bridge, HelperDraft, LiveStatus, Preview, RemovalReport, acceptance,
    board::{ActiveJob, CancelState, JobBoard, Phase, Snapshot},
    error::BridgeError,
    local::LocalMachine,
    probe::SignIn,
    profile::HelperProfile,
    protocol::{JobEvent, Receipt, now},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{Emitter, Manager};

type CommandResult<T> = Result<T, BridgeError>;

/// Whether the bridge has been opened in this process. The first
/// `Bridge::open` settles results folders a stopped process left half
/// published (it renames folders), so it is admitted like any other change:
/// no update installs under it, and it does not run while one installs.
static BRIDGE_OPENED: AtomicBool = AtomicBool::new(false);

fn open_bridge() -> CommandResult<Bridge> {
    if BRIDGE_OPENED.load(Ordering::Acquire) {
        return Bridge::open();
    }
    let _permit = ADMISSION.enter(work::RESULTS)?;
    let bridge = Bridge::open()?;
    BRIDGE_OPENED.store(true, Ordering::Release);
    Ok(bridge)
}

/// Run bridge work off the interface thread.
async fn blocking<T: Send + 'static>(work: impl FnOnce(Bridge) -> CommandResult<T> + Send + 'static) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(move || work(open_bridge()?))
        .await
        .map_err(|_| BridgeError::local("A background task stopped unexpectedly."))?
}

/// Bridge work that changes what is kept on disk (a helper's record, results
/// folders, a job's receipt): it takes an admission permit first, held until
/// the work ends, like every job (docs/UPDATER.md). Read-only status polling
/// (`helper_live`, `list_helpers`, `render_state`) does not.
async fn admitted<T: Send + 'static>(label: &'static str, work: impl FnOnce(Bridge) -> CommandResult<T> + Send + 'static) -> CommandResult<T> {
    let _permit = ADMISSION.enter(label)?;
    blocking(work).await
}

/// The worker program that ships with this copy of Reelwright: in the
/// installer's resources, or beside the app when run from a build folder.
fn worker_program(app: &tauri::AppHandle) -> CommandResult<PathBuf> {
    let name = "rw-worker.exe";
    let packaged = app.path().resource_dir().ok().map(|dir| dir.join("bin").join(name));
    let adjacent = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)));
    packaged
        .into_iter()
        .chain(adjacent)
        .find(|path| path.is_file())
        .ok_or_else(|| BridgeError::local("The worker program that ships with Reelwright is missing. Reinstall Reelwright."))
}

#[tauri::command]
async fn this_computer() -> CommandResult<LocalMachine> {
    blocking(|bridge| Ok(bridge.this_computer())).await
}

#[tauri::command]
async fn list_helpers() -> CommandResult<Vec<HelperProfile>> {
    blocking(|bridge| bridge.helpers()).await
}

/// Add a helper, step 1: read the identity it presents. Nothing is saved,
/// nothing is run on the helper, and no key file is looked at.
#[tauri::command]
async fn helper_preview(draft: HelperDraft) -> CommandResult<Preview> {
    blocking(move |bridge| bridge.preview(&draft)).await
}

/// Add a helper, step 2: trust it. The bridge observes the helper again and
/// saves nothing unless it still presents the fingerprint the owner
/// confirmed; this does not rely on what the interface allowed.
#[tauri::command]
async fn helper_trust(draft: HelperDraft, confirmed_fingerprint: String) -> CommandResult<HelperProfile> {
    admitted(work::HELPER, move |bridge| bridge.trust(&draft, &confirmed_fingerprint)).await
}

#[derive(Serialize)]
struct Tested {
    helper: HelperProfile,
    sign_in: SignIn,
}
#[tauri::command]
async fn helper_test(id: String) -> CommandResult<Tested> {
    admitted(work::HELPER_SAVE, move |bridge| {
        let (helper, sign_in) = bridge.test(&id)?;
        Ok(Tested { helper, sign_in })
    })
    .await
}

#[tauri::command]
async fn helper_detect_gpu(id: String) -> CommandResult<HelperProfile> {
    admitted(work::HELPER_SAVE, move |bridge| bridge.detect_gpu(&id)).await
}

/// Install the worker; also "Repair worker", which installs it again, for
/// the enrollment the owner saw on the card (`HelperProfile::enrollment`): if
/// the id names another enrollment by now, nothing is dialed or installed.
/// The bridge checks the helper's shell itself before any install step, and
/// saves that an install is under way before it sends anything.
#[tauri::command]
async fn helper_install_worker(app: tauri::AppHandle, id: String, enrollment: String) -> CommandResult<HelperProfile> {
    let _permit = ADMISSION.enter(work::HELPER)?;
    let program = worker_program(&app)?;
    blocking(move |bridge| bridge.install_worker(&id, &enrollment, &program)).await
}

/// What Remove worker did: the helper as saved now, and how the removal
/// ended (`worker.kept`: each folder on the helper, `%LOCALAPPDATA%\
/// Reelwright\kept-…` in the helper account's own local app data, holding
/// files someone had left in the worker program's place, kept whole;
/// `worker.leftover`: a file in use stayed; `worker.left_alone`: entries
/// whose names only look like a moved worker, left exactly as they are).
#[derive(Serialize)]
struct WorkerRemoved {
    helper: HelperProfile,
    worker: rw_bridge::worker::Removed,
}
/// Remove only the worker, for the enrollment the owner saw on the card
/// (`HelperProfile::enrollment`): if the id names another enrollment by now,
/// nothing is dialed or removed.
#[tauri::command]
async fn helper_remove_worker(id: String, enrollment: String) -> CommandResult<WorkerRemoved> {
    let _permit = ADMISSION.enter(work::HELPER)?;
    blocking(move |bridge| {
        let (helper, worker) = bridge.remove_worker(&id, &enrollment)?;
        Ok(WorkerRemoved { helper, worker })
    })
    .await
}

/// Remove a helper from this computer, in one call to the bridge, for the
/// enrollment the owner saw on its card (`HelperProfile::enrollment`): if the
/// id names another enrollment by now, nothing is removed. `remove_worker`
/// first takes the worker off the helper; if that fails the helper stays in
/// the list. The report says whether a file that was in use stayed behind on
/// the helper and how many of this computer's jobs were retired.
#[tauri::command]
async fn helper_forget(id: String, enrollment: String, remove_worker: bool) -> CommandResult<RemovalReport> {
    let _permit = ADMISSION.enter(work::HELPER)?;
    blocking(move |bridge| bridge.remove_helper_enrolled(&id, &enrollment, remove_worker)).await
}

/// What recovering results folders found when the bridge first opened in
/// this process: folders it could not settle are kept as they are and shown.
#[tauri::command]
async fn results_recovery() -> CommandResult<Option<rw_bridge::download::Recovery>> {
    blocking(|_bridge| Ok(Bridge::startup_recovery())).await
}

/// Open a results folder that recovery could not settle, in Explorer. Only a
/// folder inside the bridge's own data folder is opened.
#[tauri::command]
async fn results_open(folder: String) -> CommandResult<()> {
    blocking(move |bridge| {
        let refused = || BridgeError::local("That folder is not one of Reelwright's render results.");
        let root = std::fs::canonicalize(bridge.data_root()).map_err(|_| refused())?;
        let wanted = std::path::Path::new(&folder);
        // A folder still waiting may be missing; open the nearest folder that exists.
        let existing = wanted.ancestors().find(|p| p.is_dir()).ok_or_else(refused)?;
        let real = std::fs::canonicalize(existing).map_err(|_| refused())?;
        if !real.starts_with(&root) {
            return Err(refused());
        }
        let shown = real.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
        std::process::Command::new("explorer.exe").arg(shown).spawn().map(|_| ()).map_err(|_| BridgeError::local("Explorer could not be opened."))
    })
    .await
}

/// What Keep earlier results did, for the screen: paths as plain text, with
/// the `\?\` prefix off. Nothing in it was deleted.
#[derive(Debug, Serialize, PartialEq, Eq)]
struct KeptReport {
    /// Where each earlier set is now (checked after the move).
    now_at: Vec<String>,
    /// Sets that could not be moved yet because a file in them is open: kept
    /// and marked as the owner's, moved into view by the next recovery.
    still_hidden: Vec<String>,
    /// Where the unreadable note was set aside.
    note_set_aside: Option<String>,
    /// The note stays: it could not be set aside, or it is how recovery finds
    /// a set still hidden there. Keep earlier results again once that set is in view.
    note_stays: Option<String>,
    /// Hidden sets nothing will list again by itself (no index record, and the
    /// search for notes couldn't be asked to run again). Kept, never deleted.
    unlisted: Vec<String>,
}

fn kept_report(kept: &rw_bridge::download::Kept) -> KeptReport {
    let shown = |p: &std::path::PathBuf| p.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    KeptReport {
        now_at: kept.now_at.iter().map(shown).collect(),
        still_hidden: kept.still_hidden.iter().map(shown).collect(),
        note_set_aside: kept.note_set_aside.as_ref().map(shown),
        note_stays: kept.note_stays.as_ref().map(shown),
        unlisted: kept.unlisted.iter().map(shown).collect(),
    }
}

/// "Keep earlier results" at a results folder recovery reported and could not
/// settle (an unreadable journal, or an earlier set kept beside the folder).
/// The screen passes the report item's own folder and its own earlier folder,
/// never a path the owner typed; the bridge refuses any other. It keeps every
/// earlier set, puts it back if the folder is missing or makes it visible
/// beside it, and deletes nothing.
#[tauri::command]
async fn results_keep_earlier(folder: String, earlier: Option<String>) -> CommandResult<KeptReport> {
    admitted(work::RESULTS, move |bridge| {
        let earlier = earlier.as_deref().map(std::path::Path::new);
        let kept = bridge.keep_earlier_results(std::path::Path::new(&folder), earlier)?;
        Ok(kept_report(&kept))
    })
    .await
}

/// "Check again": settle what can be settled now, and report what still waits.
#[tauri::command]
async fn results_recover() -> CommandResult<rw_bridge::download::Recovery> {
    admitted(work::RESULTS, |bridge| Ok(bridge.recover_results())).await
}

#[tauri::command]
async fn helper_live(id: String) -> CommandResult<LiveStatus> {
    blocking(move |bridge| Ok(bridge.live(&id))).await
}

#[tauri::command]
async fn helper_set_blender(id: String, enrollment: String, path: Option<String>) -> CommandResult<HelperProfile> {
    admitted(work::HELPER_SAVE, move |bridge| bridge.set_blender_python_enrolled(&id, &enrollment, path)).await
}

/// The worker program this copy of Reelwright installs on helpers: its version
/// and protocol, for the Needs repair card (rw_bridge::protocol).
#[derive(Serialize)]
struct WorkerVersion {
    version: &'static str,
    protocol: u32,
}
#[tauri::command]
async fn worker_version() -> WorkerVersion {
    WorkerVersion { version: rw_bridge::protocol::WORKER_VERSION, protocol: rw_bridge::protocol::PROTOCOL }
}

/// Ask a helper how a job this app sent ended. The bridge refuses a job
/// that is not in this app's own ledger for that helper. The answer is kept
/// on the app's own record of the finished render (`RenderDone::reconciled`),
/// so it survives the screen leaving.
#[tauri::command]
async fn job_reconcile(jobs: tauri::State<'_, Jobs>, id: String, request_id: String) -> CommandResult<Receipt> {
    reconcile_into(&jobs, id, request_id).await
}
/// Check result: the receipt is reconciled and kept under an admission permit.
async fn reconcile_into(jobs: &Jobs, id: String, request_id: String) -> CommandResult<Receipt> {
    let (helper, request) = (id.clone(), request_id.clone());
    let receipt = admitted(work::RESULTS, move |bridge| bridge.reconcile(&helper, &request)).await?;
    if let Ok(mut board) = jobs.board.lock() {
        let kept = receipt.clone();
        board.amend_finished(&id, &request_id, |done| done.reconciled = Some(kept));
    }
    Ok(receipt)
}

// ---------------------------------------------------------------- test render

/// What the screen is told when a test render ends, one way or the other.
#[derive(Clone, Serialize)]
struct RenderDone {
    helper_id: String,
    request_id: String,
    /// Set when every check passed: ten frames home, rendered on a GPU.
    passed: Option<acceptance::Passed>,
    /// Frames that passed every check (decoded, the right size). This is the
    /// count to show; `frames` below is only what could be previewed.
    frames_verified: u32,
    frames: Vec<Frame>,
    /// Frames that were saved but are too large to show as thumbnails. A
    /// display matter only; a frame that failed to save fails the render.
    thumbnails_skipped: u32,
    /// Where the frames were saved on this computer.
    folder: Option<String>,
    /// Requested, confirmed by the helper's receipt, or unknown.
    cancel: CancelState,
    error: Option<BridgeError>,
    /// The helper's own record of how the job ended, once Check result asked.
    reconciled: Option<Receipt>,
}
#[derive(Clone, Serialize)]
struct Frame {
    name: String,
    /// A small JPEG as a data URL, for the thumbnail strip.
    data_url: String,
}
/// Progress for one job, always named by helper and request together.
#[derive(Clone, Serialize)]
struct RenderProgress {
    job: ActiveJob,
    /// A cleaned log line, when this update carries one.
    log: Option<String>,
}

/// The app's own record of running and finished test renders. The window
/// asks for it when a screen mounts; nothing about a job lives only there.
#[derive(Default)]
struct Jobs {
    board: Mutex<JobBoard<RenderDone>>,
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

fn frames_for_display(files: &[PathBuf]) -> (Vec<Frame>, u32) {
    let mut skipped = 0;
    let frames = files
        .iter()
        .filter(|path| path.extension().is_some_and(|e| e == "jpg"))
        .filter_map(|path| match std::fs::read(path) {
            Ok(bytes) if bytes.len() <= 512 * 1024 => Some(Frame {
                name: path.file_name()?.to_string_lossy().into_owned(),
                data_url: format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)),
            }),
            _ => {
                skipped += 1;
                None
            }
        })
        .collect();
    (frames, skipped)
}

/// The id of one test render: made once, when the owner starts it, and kept
/// for the job's progress, Check result, Cancel and fetching its frames.
/// Random (128 bits), so two computers, or two app starts in the same second,
/// never make the same id.
fn new_render_id() -> Result<String, BridgeError> {
    rw_bridge::protocol::unique_request_id("test-render").ok_or_else(|| BridgeError::local("A job id could not be made."))
}

/// Start the test render on a helper. Returns at once with the job's id;
/// progress arrives as `render-progress` and the result as `render-done`,
/// each naming the helper and the request. The same state can be read at
/// any time with `render_state`.
#[tauri::command]
async fn test_render_start(app: tauri::AppHandle, jobs: tauri::State<'_, Jobs>, id: String, enrollment: String) -> CommandResult<String> {
    // Held by the render itself until it ends, so no update installs under it.
    let permit = ADMISSION.enter(work::RENDER)?;
    let unavailable = || BridgeError::local("The job list is unavailable.");
    // A request id no other run of this app, on any computer, has used (rw_bridge::protocol); the job keeps it
    // for its whole life: progress, Check result, Cancel and fetching the frames.
    let request_id = new_render_id()?;
    let cancel = Arc::new(AtomicBool::new(false));
    jobs.cancels.lock().map_err(|_| unavailable())?.insert(request_id.clone(), cancel.clone());
    // The step count is the app's own: ten frames, whatever a helper says.
    jobs.board.lock().map_err(|_| unavailable())?.start(&id, &request_id, acceptance::FRAMES, now());
    let job_id = request_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Jobs>();
        let mut forward = |event: &JobEvent| {
            let Ok(mut board) = state.board.lock() else { return };
            let update = match event {
                JobEvent::Started { .. } => board.phase(&id, &job_id, Phase::Running).map(|job| (job, None)),
                JobEvent::Progress { progress, .. } => {
                    let seconds = progress.message.as_deref().and_then(|m| m.split(' ').next()).and_then(|s| s.parse::<f32>().ok());
                    // Frame 0 carries the device line; frames carry their time.
                    let message = if progress.frame == Some(0) { progress.message.as_deref() } else { None };
                    board.progress(&id, &job_id, progress.frame, message, seconds).map(|job| (job, None))
                }
                JobEvent::Log { line, .. } => board.progress(&id, &job_id, None, None, None).map(|job| (job, Some(line.clone()))),
                JobEvent::Finished { .. } => board.phase(&id, &job_id, Phase::Fetching).map(|job| (job, None)),
                JobEvent::Heartbeat { .. } | JobEvent::Error { .. } => None,
            };
            drop(board);
            if let Some((job, log)) = update {
                let _ = app.emit("render-progress", RenderProgress { job, log });
            }
        };
        // Results go below the app's own data folder, by plain names.
        let outcome = open_bridge().and_then(|bridge| {
            bridge
                .test_render_enrolled(&id, &enrollment, &job_id, &["renders", job_id.as_str()], &cancel, &mut forward)
                .map(|passed| (passed.clone(), passed.folder))
        });
        let cancel_requested = state.board.lock().map(|b| b.cancel_was_requested(&id, &job_id)).unwrap_or(false);
        let done = match outcome {
            Ok((passed, folder)) => {
                let (frames, thumbnails_skipped) = frames_for_display(&passed.files);
                RenderDone {
                    helper_id: id.clone(),
                    request_id: job_id.clone(),
                    frames_verified: passed.evidence.frames,
                    frames,
                    thumbnails_skipped,
                    folder: Some(folder.to_string_lossy().into_owned()),
                    cancel: CancelState::NotRequested,
                    passed: Some(passed),
                    error: None,
                    reconciled: None,
                }
            }
            Err(error) => RenderDone {
                helper_id: id.clone(),
                request_id: job_id.clone(),
                passed: None,
                frames_verified: 0,
                frames: Vec::new(),
                thumbnails_skipped: 0,
                folder: None,
                // Only the helper's receipt confirms a cancel. A cancel that
                // was sent and never confirmed is unknown, not done.
                cancel: match (cancel_requested, error.kind) {
                    (true, rw_bridge::error::ErrorKind::Cancelled) => CancelState::Confirmed,
                    (true, _) => CancelState::Unknown,
                    (false, _) => CancelState::NotRequested,
                },
                error: Some(error),
                reconciled: None,
            },
        };
        if let Ok(mut board) = state.board.lock() {
            board.finish(&id, &job_id, done.clone(), now());
        }
        if let Ok(mut cancels) = state.cancels.lock() {
            cancels.remove(&job_id);
        }
        drop(permit);
        let _ = app.emit("render-done", done);
    });
    Ok(request_id)
}

/// Where a helper's Blender set-up stands, for the Machines card.
#[derive(Clone, Serialize)]
struct BlenderProgress {
    helper_id: String,
    request_id: String,
    step: Option<u64>,
    total: Option<u64>,
    message: Option<String>,
}
/// A helper's Blender set-up ended: what was found or installed and the helper as saved, or why not.
#[derive(Clone, Serialize)]
struct BlenderDone {
    helper_id: String,
    request_id: String,
    /// "existing" (a Blender that was already there) or "installed".
    found: Option<String>,
    blender: Option<String>,
    version: Option<String>,
    helper: Option<HelperProfile>,
    error: Option<BridgeError>,
}

/// Find Blender on a helper, or install it there for the helper's user (rw_bridge::blender_install),
/// and save it as the helper's Blender. Returns the job's id at once; progress arrives as
/// `blender-progress` and the end as `blender-done`. Cancel with `blender_install_cancel`.
#[tauri::command]
async fn helper_install_blender(app: tauri::AppHandle, jobs: tauri::State<'_, Jobs>, id: String, enrollment: String) -> CommandResult<String> {
    let permit = ADMISSION.enter(work::BLENDER)?;
    let request_id = rw_bridge::protocol::unique_request_id("blender").ok_or_else(|| BridgeError::local("A job id could not be made."))?;
    let cancel = Arc::new(AtomicBool::new(false));
    jobs.cancels
        .lock()
        .map_err(|_| BridgeError::local("The job list is unavailable."))?
        .insert(request_id.clone(), cancel.clone());
    let job_id = request_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut forward = |event: &JobEvent| {
            let p = match event {
                JobEvent::Started { .. } => Some((Some(0), None, Some("Started on the helper".to_owned()))),
                JobEvent::Progress { progress, .. } => Some((progress.frame.map(u64::from), progress.total.map(u64::from), progress.message.clone())),
                _ => None,
            };
            if let Some((step, total, message)) = p {
                let _ = app.emit("blender-progress", BlenderProgress { helper_id: id.clone(), request_id: job_id.clone(), step, total, message });
            }
        };
        let outcome = open_bridge().and_then(|bridge| bridge.install_blender_enrolled(&id, &enrollment, &job_id, &cancel, &mut forward));
        let done = match outcome {
            Ok(i) => BlenderDone {
                helper_id: id.clone(),
                request_id: job_id.clone(),
                found: Some(i.found.found),
                blender: Some(i.found.blender),
                version: Some(i.found.version),
                helper: Some(i.helper),
                error: None,
            },
            Err(error) => BlenderDone { helper_id: id.clone(), request_id: job_id.clone(), found: None, blender: None, version: None, helper: None, error: Some(error) },
        };
        if let Ok(mut cancels) = app.state::<Jobs>().cancels.lock() {
            cancels.remove(&job_id);
        }
        drop(permit);
        let _ = app.emit("blender-done", done);
    });
    Ok(request_id)
}

/// Ask a helper's Blender set-up to stop (the helper confirms it in the result).
#[tauri::command]
async fn blender_install_cancel(jobs: tauri::State<'_, Jobs>, request_id: String) -> CommandResult<()> {
    let cancels = jobs.cancels.lock().map_err(|_| BridgeError::local("The job list is unavailable."))?;
    let Some(cancel) = cancels.get(&request_id) else {
        return Err(BridgeError::local("Setting up Blender isn't running any more, so there is nothing to cancel."));
    };
    cancel.store(true, Ordering::Release);
    Ok(())
}

/// Ask for a running test render to be cancelled. This records the request;
/// the job is not stopped until the helper's receipt says so. A job this app
/// holds no cancel handle for (it finished, or it is not this app's) is an
/// error and nothing is marked: the screen shows "Cancel requested" only
/// after this succeeds.
#[tauri::command]
async fn test_render_cancel(jobs: tauri::State<'_, Jobs>, request_id: String) -> CommandResult<()> {
    let unavailable = || BridgeError::local("The job list is unavailable.");
    let cancels = jobs.cancels.lock().map_err(|_| unavailable())?;
    let Some(cancel) = cancels.get(&request_id) else {
        return Err(BridgeError::local("That test render is not running any more, so there is nothing to cancel."));
    };
    cancel.store(true, Ordering::Release);
    drop(cancels);
    jobs.board.lock().map_err(|_| unavailable())?.cancel_requested(&request_id);
    Ok(())
}

/// What is running and what finished, for a screen that has just mounted.
#[tauri::command]
async fn render_state(jobs: tauri::State<'_, Jobs>) -> CommandResult<Snapshot<RenderDone>> {
    Ok(jobs
        .board
        .lock()
        .map_err(|_| BridgeError::local("The job list is unavailable."))?
        .snapshot())
}

/// The screen has shown a finished render and no longer needs it kept.
#[tauri::command]
async fn render_dismiss(jobs: tauri::State<'_, Jobs>, helper_id: String, request_id: String) -> CommandResult<()> {
    if let Ok(mut board) = jobs.board.lock() {
        board.dismiss(&helper_id, &request_id);
    }
    Ok(())
}

// ---------------------------------------------------------------- updates

/// The in-app updater (docs/UPDATER.md): check, authorize, poll, download,
/// install, status, and open (the approval page again). Only the main window
/// may call it. Mutating actions start in the background and return a
/// snapshot; the window reads `busy` and keeps asking for `status`.
#[tauri::command]
async fn update_action(app: tauri::AppHandle, window: tauri::Window, action: String) -> Result<serde_json::Value, String> {
    if window.label() != "main" {
        return Err("Updates are available only from Reelwright's main window.".into());
    }
    updates::action(&app, &action).await
}

/// Settings > Updates: "Check for updates automatically" (on by default).
/// With `enabled`, keeps the choice; always answers the setting now.
#[tauri::command]
async fn update_auto_check(app: tauri::AppHandle, window: tauri::Window, enabled: Option<bool>) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("Updates are available only from Reelwright's main window.".into());
    }
    let file = studio::settings_file(&app).ok_or("Reelwright could not find its settings folder.")?;
    match enabled {
        Some(on) => updates::set_auto_check(&file, on),
        None => Ok(updates::auto_check_enabled(Some(&file))),
    }
}

/// `%XX` escapes in a protocol path, as `convertFileSrc` writes them.
pub(crate) fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The `rwmedia` protocol: films, scene renders, posters and clips inside the
/// Library, by byte range, for the interim player (TODO(native-player): the
/// native player surface reads files itself and this protocol serves only
/// posters and clips) and the Library's poster frames.
///
/// GET answers at most `rw_studio::media::CHUNK` bytes; HEAD sends the same
/// headers without reading the file; an invalid or unsatisfiable range gets
/// 416 with `Content-Range: bytes */<size>`; other methods get 405.
fn media_response(app: &tauri::AppHandle, request: &tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::Method;
    let refuse = |status: u16| tauri::http::Response::builder().status(status).body(Vec::new()).unwrap_or_default();
    let head = request.method() == Method::HEAD;
    if !head && request.method() != Method::GET {
        return tauri::http::Response::builder().status(405).header("Allow", "GET, HEAD").body(Vec::new()).unwrap_or_default();
    }
    let Ok(root) = studio::library_root(app) else { return refuse(500) };
    let Some(path) = percent_decode(request.uri().path().trim_start_matches('/')) else { return refuse(400) };
    let range = request.headers().get("range").and_then(|v| v.to_str().ok());
    let path = std::path::Path::new(&path);
    let answer = if head { rw_studio::media::head(&root, path, range) } else { rw_studio::media::answer(&root, path, range) };
    match answer {
        Ok(a) => {
            let mut r = tauri::http::Response::builder()
                .status(a.status)
                .header("Content-Type", a.mime)
                .header("X-Content-Type-Options", "nosniff")
                .header("Content-Security-Policy", "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
                .header("Accept-Ranges", "bytes")
                .header("Content-Length", a.length.to_string())
                .header("Cache-Control", "no-cache");
            // The app's own page may read the frames and the sound (the live scopes): named back.
            if let Some(o) = rw_studio::media::allow_origin(request.headers().get("origin").and_then(|v| v.to_str().ok())) {
                r = r.header("Access-Control-Allow-Origin", o).header("Vary", "Origin");
            }
            if let Some((s, e)) = a.span {
                r = r.header("Content-Range", format!("bytes {s}-{e}/{}", a.total));
            } else if a.status == 416 {
                r = r.header("Content-Range", format!("bytes */{}", a.total));
            }
            r.body(a.body).unwrap_or_default()
        }
        Err(e) if e.kind == "refused" => refuse(403),
        Err(_) => refuse(404),
    }
}

/// The app's identifier (tauri.conf.json), which names its settings folder.
const IDENTIFIER: &str = "com.deloresai.reelwright";

/// Where the engine is looked for before the window exists, the same places
/// `studio::places` gives every command later: on Windows, Tauri's resource
/// folder is the folder `reelwright.exe` runs from, whose `bin\` holds the
/// five engine programs the installer carries; `engine.json` (a developer's
/// override) is in the app's settings folder, `%APPDATA%\<identifier>`.
fn startup_places(version: &str) -> rw_studio::tools::Places {
    let install = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let engine_json = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(IDENTIFIER).join("engine.json"));
    rw_studio::tools::Places::from_env(install, engine_json).with_app_version(version)
}

fn main() {
    // The staged update helper is this same program; it never opens a window.
    if update_helper::run_if_requested() {
        return;
    }
    // The composer's model list asks rw-agents.exe for each provider's
    // catalog (rw_studio::providers). Point it at the writer the engine uses,
    // before any thread starts.
    let context = tauri::generate_context!();
    let places = startup_places(&context.package_info().version.to_string());
    if std::env::var_os("RW_AGENTS_EXE").is_none() {
        if let Ok(agents) = rw_studio::tools::find(&places, "agents") {
            // SAFETY: set once at start-up, before the runtime spawns any thread.
            unsafe { std::env::set_var("RW_AGENTS_EXE", agents) };
        }
    }
    // The Director runs its provider sessions in this process (rw_studio::director):
    // name the Codex CLI and the session's engine tool (rw-agent-mcp.exe, beside rw-agents.exe).
    if std::env::var_os("RW_CODEX_EXE").is_none() {
        if let Some(codex) = rw_studio::tools::codex(&places) {
            // SAFETY: as above, before any thread.
            unsafe { std::env::set_var("RW_CODEX_EXE", codex) };
        }
    }
    if std::env::var_os("RW_AGENT_MCP_EXE").is_none() {
        let mcp = std::env::var_os("RW_AGENTS_EXE").map(|a| std::path::PathBuf::from(a).with_file_name("rw-agent-mcp.exe")).filter(|p| p.is_file());
        if let Some(mcp) = mcp {
            // SAFETY: as above, before any thread.
            unsafe { std::env::set_var("RW_AGENT_MCP_EXE", mcp) };
        }
    }
    // Dropped and pasted attachments older than a week leave the inbox.
    if let Some(inbox) = rw_studio::attach::inbox() {
        rw_studio::attach::tidy(&inbox);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("rwmedia", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || responder.respond(media_response(&app, &request)));
        })
        .manage(Jobs::default())
        .manage(jobs::FilmJobs::default())
        .manage(studio::PendingRecycles::default())
        .manage(studio::Suggesting::default())
        .manage(slice4::Setup::default())
        .manage(slice4::Recording::default())
        .manage(slice4::Publishing::default())
        .manage(socials::SetupWaits::default())
        .manage(updates::UpdateState::default())
        .manage(opinion::Opinions::default())
        .manage(report::Reports::default())
        .manage(timeline::Timelines::default())
        .manage(capture::Capture::default())
        .manage(view::ViewWatch::default())
        .manage(finish_file::FinishWatch::default())
        .manage(onboarding::Logins::default())
        .setup(|app| {
            update_helper::confirm_launch();
            // The window is made hidden (from tauri.conf.json, with the camera allowed for the app's
            // own page): placed where it was left (or proportional to the monitor), then shown.
            window::build(app.handle())?;
            window::open(app.handle());
            updates::background(app.handle().clone());
            timeline::watch(app.handle().clone());
            capture::watch(app.handle().clone());
            view::watch(app.handle().clone());
            finish_file::watch(app.handle().clone());
            Ok(())
        })
        .on_window_event(window::follow)
        .invoke_handler(tauri::generate_handler![
            capture::capture_begin,
            capture::capture_piece,
            capture::capture_end,
            capture::capture_cancel,
            capture::capture_cut_off,
            capture::capture_recover,
            capture::capture_place,
            capture::capture_look,
            capture::capture_privacy,
            capture::capture_open_privacy,
            capture::capture_settings,
            capture::capture_watch,
            harness::harness_send,
            harness::harness_state,
            harness::harness_rename,
            harness::harness_delete_chat,
            harness::harness_phone_start,
            harness::harness_phone_stop,
            harness::harness_phone_list,
            harness::harness_phone_trust,
            harness::harness_stop,
            harness::harness_answer,
            harness::harness_live_answer,
            harness::harness_files,
            harness::harness_versions,
            harness::harness_restore,
            finishing::harness_tools,
            finishing::harness_export,
            finishing::harness_prepare_publish,
            finishing::harness_blender_download,
            artifacts::harness_artifacts,
            artifacts::harness_flags,
            artifacts::harness_text,
            artifacts::harness_reveal,
            artifacts::harness_media,
            artifacts::harness_loudness,
            artifacts::harness_scopes,
            artifacts::harness_gpu,
            artifacts::film_stems_plan,
            artifacts::film_stems,
            artifacts::harness_levels,
            artifacts::harness_finish,
            artifacts::shots_list,
            artifacts::shot_inspect,
            artifacts::shot_apply,
            artifacts::shot_undo,
            artifacts::shot_render,
            artifacts::shot_live,
            artifacts::shot_live_close,
            timeline::timeline_get,
            view::film_view_get,
            view::film_view_set,
            timeline::timeline_save,
            timeline::timeline_new,
            timeline::timeline_render,
            timeline::timeline_preview_sound,
            timeline::timeline_export,
            timeline::timeline_import,
            timeline::timeline_undo,
            timeline::timeline_made,
            finish_file::finish_settings_get,
            finish_file::finish_settings_set,
            finish_file::finish_settings_close,
            finish_file::finish_settings_put_back,
            finish_file::finish_settings_let_go,
            this_computer,
            list_helpers,
            helper_preview,
            helper_trust,
            helper_test,
            helper_detect_gpu,
            helper_install_worker,
            helper_remove_worker,
            helper_forget,
            helper_live,
            helper_set_blender,
            worker_version,
            job_reconcile,
            results_recovery,
            results_open,
            results_recover,
            results_keep_earlier,
            test_render_start,
            test_render_cancel,
            helper_install_blender,
            blender_install_cancel,
            render_state,
            render_dismiss,
            studio::library_scan,
            studio::library_film_details,
            studio::library_new_film,
            studio::library_new_project,
            studio::library_rename_project,
            studio::library_recycle_project,
            studio::library_reveal,
            studio::library_add_folder,
            studio::library_posters,
            studio::film_open,
            studio::film_media,
            studio::film_brief,
            studio::film_brief_set,
            studio::script_review,
            studio::script_set_line,
            studio::script_approve,
            studio::script_approve_draft,
            studio::script_archive_legacy,
            studio::script_unapprove,
            opinion::script_second_opinion_start,
            opinion::script_second_opinion_read,
            opinion::script_second_opinion_stop,
            opinion::script_second_opinion_apply,
            studio::film_undo,
            studio::film_undo_state,
            studio::stage_review,
            studio::stage_approve,
            sound::music_search,
            sound::music_get,
            sound::music_import,
            sound::music_list,
            sound::film_mix,
            sound::film_mix_preview,
            sound::music_remove,
            sound::music_pixabay,
            sound::music_import_clip,
            assets::assets_index,
            assets::assets_add_pick,
            assets::assets_add_staged,
            assets::assets_remove,
            assets::assets_original,
            assets::tray_preferences,
            transcript::transcript_words,
            transcript::transcript_cut,
            transcript::transcript_suggest,
            studio::scene_add,
            studio::scene_move,
            studio::scene_remove,
            studio::take_pick,
            studio::film_notes,
            studio::note_add,
            studio::note_set,
            studio::engine_check,
            studio::providers_list,
            studio::library_location,
            studio::library_location_pick,
            studio::library_duplicate,
            studio::library_short_source,
            studio::library_rename,
            studio::library_move,
            studio::library_gather,
            studio::library_archive,
            studio::library_prepare_recycle,
            studio::library_recycle_confirmed,
            studio::library_recycle_cancel,
            studio::library_recycle_closed,
            studio::library_search,
            studio::library_recents,
            studio::film_board,
            studio::audio_review,
            studio::pronounce_suggest,
            studio::pronounce_stop,
            studio::pronounce_select_dictionary,
            studio::pronounce_clips,
            studio::pronounce_clip_pick,
            studio::pronounce_rank,
            studio::pronounce_pick,
            studio::attachments_pick,
            studio::attachment_stage,
            studio::attachments_restage,
            jobs::film_make,
            film02::film_look,
            film02::film_format_set,
            film02::film_captions_set,
            film02::film_settings_set,
            film02::film_approval_set,
            film02::film_post_text,
            jobs::film_stop,
            jobs::jobs_list,
            jobs::question_answer,
            jobs::writer_switch,
            jobs::writer_cancel,
            director::director_history,
            director::director_send,
            director::director_stop,
            director::director_mode,
            director::director_answer,
            director::director_usage,
            slice4::engine_setup_status,
            slice4::engine_setup_start,
            slice4::engine_setup_cancel,
            slice4::hardware_check,
            slice4::record_devices,
            slice4::record_start,
            slice4::record_control,
            slice4::record_clips,
            slice4::record_trim,
            slice4::record_label,
            slice4::record_route,
            slice4::publish_platforms,
            slice4::publish_accounts,
            slice4::publish_connect,
            slice4::publish_connect_cancel,
            slice4::publish_disconnect,
            slice4::publish_review,
            slice4::publish_click,
            slice4::publish_recover,
            slice4::publish_reconcile,
            slice4::publish_status,
            slice4::publish_pending,
            slice4::publish_export,
            slice4::publish_requirements,
            slice4::publish_open,
            socials::socials_guide,
            socials::socials_check,
            socials::socials_chats,
            socials::socials_chat_new,
            socials::socials_chat_rename,
            socials::socials_chat_archive,
            socials::socials_chat_state,
            socials::socials_chat_send,
            socials::socials_chat_stop,
            socials::socials_chat_answer,
            socials::socials_handoff_answer,
            socials::socials_secret_submit,
            socials::socials_secret_cancel,
            socials::socials_stored,
            socials::socials_stored_delete,
            update_action,
            update_auto_check,
            onboarding::ai_programs,
            onboarding::open_install_page,
            onboarding::ai_login_start,
            onboarding::ai_login_state,
            onboarding::ai_login_code,
            onboarding::ai_login_cancel,
            onboarding::ai_login_open_page,
            report::report_prepare,
            report::report_save,
            report::report_open_page,
            report::report_show_file,
            window::window_caption,
        ])
        .run(context)
        .expect("Reelwright could not start");
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_bridge::download::Kept;

    /// Two app starts at the very same clock reading make different ids, and a
    /// job keeps its one id for every later call that names it.
    #[test]
    fn two_app_starts_on_the_same_clock_make_different_render_ids() {
        let at = 1_764_000_000;
        let (mut first, mut second) = (Jobs::default(), Jobs::default());
        let (a, b) = (new_render_id().unwrap(), new_render_id().unwrap());
        assert_ne!(a, b);
        assert!(rw_bridge::protocol::valid_job_id(&a) && a.starts_with("test-render-"));
        first.board.get_mut().unwrap().start("renderpc", &a, acceptance::FRAMES, at);
        second.board.get_mut().unwrap().start("renderpc", &b, acceptance::FRAMES, at);
        // The same helper, the same second: each board knows only its own job.
        assert!(first.board.get_mut().unwrap().is_active("renderpc", &a) && !first.board.get_mut().unwrap().is_active("renderpc", &b));
        assert!(second.board.get_mut().unwrap().is_active("renderpc", &b) && !second.board.get_mut().unwrap().is_active("renderpc", &a));
        // The cancel handle is found by that same id, and by no other.
        let handle = Arc::new(AtomicBool::new(false));
        first.cancels.get_mut().unwrap().insert(a.clone(), handle);
        assert!(first.cancels.get_mut().unwrap().contains_key(&a) && !first.cancels.get_mut().unwrap().contains_key(&b));
    }

    fn refused_for_the_update<T>(result: CommandResult<T>) -> bool {
        matches!(result, Err(e) if e.title == update_storage::INSTALLING)
    }

    /// RTX Bridge review (docs/inbox/9a945c80-…): Keep earlier results, Check
    /// again and Check result rename folders or keep receipts, and saving a
    /// helper's record changes what is on disk. Each takes the admission lock
    /// first: while an update is being handed to Windows setup every one is
    /// refused before the bridge is even opened. So is the first open of the
    /// bridge in a process, which settles half-published results folders.
    #[test]
    fn state_changing_bridge_commands_take_the_admission_lock() {
        use tauri::async_runtime::block_on;
        let _serial = update_testkit::serial();
        let dir = tempfile::tempdir().unwrap();
        update_testkit::set_root(Some(dir.path().to_path_buf()));
        let hold = ADMISSION.close(Vec::new).unwrap();
        let draft: HelperDraft = serde_json::from_value(serde_json::json!({ "name": "RenderPC", "target": "renderpc" })).unwrap();
        let checks = [
            ("Keep earlier results", refused_for_the_update(block_on(results_keep_earlier(r"C:\Data\renders\job-1".into(), None)))),
            ("Check again", refused_for_the_update(block_on(results_recover()))),
            ("Check result", refused_for_the_update(block_on(reconcile_into(&Jobs::default(), "renderpc".into(), "test-render-1".into())))),
            ("Blender's path", refused_for_the_update(block_on(helper_set_blender("renderpc".into(), "enrollment-1".into(), None)))),
            ("Test", refused_for_the_update(block_on(helper_test("renderpc".into())))),
            ("Detect GPU", refused_for_the_update(block_on(helper_detect_gpu("renderpc".into())))),
            ("Trust a new helper", refused_for_the_update(block_on(helper_trust(draft, "SHA256:x".into())))),
            ("Remove worker", refused_for_the_update(block_on(helper_remove_worker("renderpc".into(), "enrollment-1".into())))),
            ("Remove helper", refused_for_the_update(block_on(helper_forget("renderpc".into(), "enrollment-1".into(), true)))),
        ];
        // Nothing in this process has opened the bridge: its first open (which settles results folders) waits too.
        let first_open = !BRIDGE_OPENED.load(Ordering::Acquire) && refused_for_the_update(block_on(list_helpers()));
        drop(hold);
        update_testkit::clear();
        for (what, ok) in checks {
            assert!(ok, "{what} ran while an update was being installed");
        }
        assert!(first_open, "the first bridge open ran while an update was being installed");
    }

    /// The other way round: while a Keep earlier results, a Check again or a
    /// Check result holds its permit, an install is refused and names it.
    #[test]
    fn an_install_names_results_work_that_is_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let admission = update_storage::Admission::at(dir.path());
        let keeping = admission.enter(work::RESULTS).unwrap();
        let refused = admission.close(Vec::new).err().unwrap();
        assert!(refused.contains("render results are being recovered, kept or checked"), "{refused}");
        drop(keeping);
        let saving = admission.enter(work::HELPER_SAVE).unwrap();
        assert!(admission.close(Vec::new).err().unwrap().contains("render helper's details are being saved"));
        drop(saving);
        drop(admission.close(Vec::new).unwrap());
    }

    #[test]
    fn keep_earlier_tells_where_the_sets_are_what_is_hidden_and_the_note() {
        let kept = Kept {
            now_at: vec![PathBuf::from(r"\\?\C:\Data\renders\job-1-earlier-ab")],
            still_hidden: vec![PathBuf::from(r"C:\Data\renders\.job-1.old-cd")],
            note_set_aside: Some(PathBuf::from(r"C:\Data\renders\.job-1.note-ef")),
            note_stays: None,
            unlisted: Vec::new(),
        };
        let report = kept_report(&kept);
        assert_eq!(report.now_at, [r"C:\Data\renders\job-1-earlier-ab"]);
        assert_eq!(report.still_hidden, [r"C:\Data\renders\.job-1.old-cd"]);
        assert_eq!(report.note_set_aside.as_deref(), Some(r"C:\Data\renders\.job-1.note-ef"));
        assert_eq!(report.note_stays, None);
        assert_eq!(serde_json::to_value(&report).unwrap()["still_hidden"][0], r"C:\Data\renders\.job-1.old-cd");
    }
}
