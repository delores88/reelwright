//! The optional second opinion on a film's script (rw_studio::opinion): the
//! other signed-in provider reads the brief and the script in a fresh session
//! and returns a verdict and findings. Off unless the user turns it on (the
//! window sends `enabled`, and only when both Claude and Codex are signed
//! in); one subscription is always enough to make a film without it.
//!
//! The commands follow the contract in docs/inbox/codex-second-opinion-commands-2559.md:
//! - `script_second_opinion_start({path, enabled})` -> the job (`id`, `provider`, `state`);
//! - `script_second_opinion_read({path, revision?})` -> `{job?, result?, stale}`;
//! - `script_second_opinion_stop({path, id})` -> whether it was stopped;
//! - `script_second_opinion_apply({path, revision, findingIndex})` -> the script, through
//!   the ordinary user edit (rw-core journals it as the user's, with the reviewer named).
//!
//! A running review holds an admission permit for its whole life (docs/UPDATER.md),
//! so no update installs under it; an Apply holds one like any other edit.
use crate::studio::{blocking, library_root};
use crate::update_storage::{ADMISSION, Permit, work};
use rw_studio::{StudioError, intake, opinion, script::ScriptReview};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};
use tauri::{Emitter, Manager};

type StudioResult<T> = Result<T, StudioError>;

/// One second-opinion job as the window sees it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct OpinionJob {
    pub id: String,
    /// The reviewer: the provider that did not write the script.
    pub provider: String,
    /// The writer whose script is read.
    pub writer: String,
    /// The script revision being read.
    pub revision: String,
    /// `running`, `done`, `stopped`, `needs_sign_in` or `failed`.
    pub state: &'static str,
    /// Plain words for `needs_sign_in` and `failed`.
    pub message: Option<String>,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
}

/// What `script_second_opinion_read` answers: the film's latest job in this
/// window (if any), the saved review for the revision asked (or the current
/// script, or the latest saved one), and whether the script changed since.
#[derive(Debug, Serialize)]
pub struct OpinionRead {
    pub job: Option<OpinionJob>,
    pub result: Option<opinion::Report>,
    pub stale: bool,
}

/// The event every change sends: the film (as the window named it) and the job.
#[derive(Clone, Serialize)]
struct OpinionEvent {
    film: String,
    job: OpinionJob,
}

struct Entry {
    job: OpinionJob,
    /// Present while the review thread runs (Stop acts on it).
    control: Option<Arc<opinion::Control>>,
}

/// The latest second opinion of each film, by its folder (lower case).
#[derive(Default)]
pub struct Opinions(Mutex<HashMap<String, Entry>>);

impl Opinions {
    /// How many reviews are still running (the updater refuses to install meanwhile).
    pub fn running(&self) -> usize {
        self.0.lock().map(|m| m.values().filter(|e| e.control.is_some()).count()).unwrap_or(usize::MAX)
    }
    fn job(&self, key: &str) -> Option<OpinionJob> {
        self.0.lock().ok().and_then(|m| m.get(key).map(|e| e.job.clone()))
    }
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
fn key(dir: &std::path::Path) -> String {
    dir.to_string_lossy().to_lowercase()
}
fn unavailable() -> StudioError {
    StudioError::new("local", "The review list is unavailable", "A background task stopped unexpectedly.", "Restart Reelwright.")
}
fn name(provider: &str) -> &str {
    match provider {
        "claude" => "Claude",
        "codex" => "Codex",
        other => other,
    }
}

/// How a finished review is shown: its state and, for a sign-in or a failure, plain words.
fn ended(outcome: &StudioResult<()>) -> (&'static str, Option<String>) {
    match outcome {
        Ok(()) => ("done", None),
        Err(e) if e.kind == "stopped" => ("stopped", None),
        Err(e) if e.kind == "needs_sign_in" => {
            // rw-studio names the provider in the title and the sign-in state in the detail.
            let why = match e.detail.as_str() {
                "expired" => "its sign-in has expired",
                "subscription_required" => "it needs a subscription that includes it",
                _ => "it is not signed in",
            };
            (
                "needs_sign_in",
                Some(format!("{} could not start: {why}. Sign in to {} and run the second opinion again, or review the script yourself.", name(&e.title), name(&e.title))),
            )
        }
        Err(e) => ("failed", Some(e.detail.clone())),
    }
}

/// Start a second opinion on the film's current script. Only `enabled: true`
/// starts one; the writer and the other provider are read from the film.
/// While one runs for this film, its job is returned and nothing new starts.
#[tauri::command]
pub async fn script_second_opinion_start(app: tauri::AppHandle, opinions: tauri::State<'_, Opinions>, path: String, enabled: bool) -> StudioResult<OpinionJob> {
    if !enabled {
        return Err(StudioError::refused("A second opinion is turned off. Turn it on where the writer is chosen, then ask again."));
    }
    let permit = ADMISSION.enter(work::OPINION)?;
    let root = library_root(&app)?;
    let asked = path.clone();
    let dir = blocking(move || intake::film_dir(&root, &asked)).await?;
    let film_key = key(&dir);
    if let Some(job) = opinions.0.lock().map_err(|_| unavailable())?.get(&film_key).filter(|e| e.control.is_some()).map(|e| e.job.clone()) {
        return Ok(job);
    }
    let prepared = dir.clone();
    let snapshot = blocking(move || opinion::prepare(&prepared, true)).await?;
    let job = OpinionJob {
        id: format!("opinion-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)),
        provider: snapshot.provider.clone(),
        writer: snapshot.writer.clone(),
        revision: snapshot.revision.clone(),
        state: "running",
        message: None,
        started_ms: now_ms(),
        finished_ms: None,
    };
    let control = Arc::new(opinion::Control::default());
    opinions
        .0
        .lock()
        .map_err(|_| unavailable())?
        .insert(film_key.clone(), Entry { job: job.clone(), control: Some(Arc::clone(&control)) });
    // Events name the film as the window does.
    let _ = app.emit("second-opinion", OpinionEvent { film: path.clone(), job: job.clone() });
    run_in_background(app, film_key, path, snapshot, control, job.id.clone(), permit);
    Ok(job)
}

fn run_in_background(app: tauri::AppHandle, film_key: String, film: String, snapshot: opinion::Snapshot, control: Arc<opinion::Control>, id: String, permit: Permit<'static>) {
    std::thread::spawn(move || {
        let outcome = opinion::run(&snapshot, &control);
        drop(snapshot);
        let (state, message) = ended(&outcome);
        let finished = {
            let opinions = app.state::<Opinions>();
            let Ok(mut map) = opinions.0.lock() else {
                drop(permit);
                return;
            };
            match map.get_mut(&film_key).filter(|e| e.job.id == id) {
                Some(entry) => {
                    // A Stop the user already saw stays a stop.
                    if entry.job.state != "stopped" {
                        entry.job.state = state;
                        entry.job.message = message;
                    }
                    entry.job.finished_ms = Some(now_ms());
                    entry.control = None;
                    Some(entry.job.clone())
                }
                None => None,
            }
        };
        // The review is over, however it ended: an update may install again.
        drop(permit);
        if let Some(job) = finished {
            let _ = app.emit("second-opinion", OpinionEvent { film, job });
        }
    });
}

/// The saved second opinion for `revision` (or for the current script, or the
/// latest saved), whether the script changed since, and this window's latest
/// job for the film.
#[tauri::command]
pub async fn script_second_opinion_read(app: tauri::AppHandle, opinions: tauri::State<'_, Opinions>, path: String, revision: Option<String>) -> StudioResult<OpinionRead> {
    let root = library_root(&app)?;
    let (dir, reviewed) = blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let reviewed = opinion::read(&dir, revision.as_deref())?;
        Ok((dir, reviewed))
    })
    .await?;
    Ok(OpinionRead { job: opinions.job(&key(&dir)), result: reviewed.result, stale: reviewed.stale })
}

/// Stop the film's running second opinion `id`. True when it was running and
/// is now stopped: no result from it can be saved afterwards.
#[tauri::command]
pub async fn script_second_opinion_stop(app: tauri::AppHandle, opinions: tauri::State<'_, Opinions>, path: String, id: String) -> StudioResult<bool> {
    let root = library_root(&app)?;
    let asked = path.clone();
    let dir = blocking(move || intake::film_dir(&root, &asked)).await?;
    let film_key = key(&dir);
    let stopped = {
        let mut map = opinions.0.lock().map_err(|_| unavailable())?;
        let Some(entry) = map.get_mut(&film_key).filter(|e| e.job.id == id) else { return Ok(false) };
        let Some(control) = entry.control.as_ref() else { return Ok(false) };
        if !control.stop() {
            return Ok(false);
        }
        entry.job.state = "stopped";
        entry.job.message = None;
        entry.job.clone()
    };
    let _ = app.emit("second-opinion", OpinionEvent { film: path, job: stopped });
    Ok(true)
}

/// Apply one finding's suggested line: the ordinary user edit of that line,
/// recorded as suggested by the reviewer and applied by the user (Undo takes
/// it back). Refused when the script changed since the review.
#[tauri::command]
pub async fn script_second_opinion_apply(app: tauri::AppHandle, path: String, revision: String, finding_index: usize) -> StudioResult<ScriptReview> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        opinion::apply(&dir, &revision, finding_index)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(kind: &'static str, title: &str, detail: &str) -> StudioResult<()> {
        Err(StudioError::new(kind, title, detail, "fix"))
    }

    #[test]
    fn a_finished_review_is_shown_by_its_state_with_plain_words() {
        assert_eq!(ended(&Ok(())), ("done", None));
        assert_eq!(ended(&err("stopped", "Review stopped", "The second opinion stopped.")).0, "stopped");
        let (state, words) = ended(&err("needs_sign_in", "codex", "expired"));
        assert_eq!(state, "needs_sign_in");
        let words = words.unwrap();
        assert!(words.starts_with("Codex could not start: its sign-in has expired") && words.contains("Sign in to Codex"), "{words}");
        let (state, words) = ended(&err("needs_sign_in", "claude", "not_signed_in"));
        assert_eq!(state, "needs_sign_in");
        assert!(words.unwrap().contains("Claude could not start: it is not signed in"));
        let (state, words) = ended(&err("review", "Script review unavailable", "The selected script has changed."));
        assert_eq!(state, "failed");
        assert_eq!(words.as_deref(), Some("The selected script has changed."));
    }

    #[test]
    fn running_counts_only_reviews_whose_thread_is_alive() {
        let opinions = Opinions::default();
        let job = |id: &str, state| OpinionJob { id: id.into(), provider: "codex".into(), writer: "claude".into(), revision: "a".repeat(64), state, message: None, started_ms: 1, finished_ms: None };
        opinions.0.lock().unwrap().insert("c:\\films\\a".into(), Entry { job: job("opinion-1", "running"), control: Some(Arc::new(opinion::Control::default())) });
        opinions.0.lock().unwrap().insert("c:\\films\\b".into(), Entry { job: job("opinion-2", "done"), control: None });
        assert_eq!(opinions.running(), 1);
        // A stopped review whose thread has not ended yet still counts: its provider turn may still be closing.
        {
            let mut map = opinions.0.lock().unwrap();
            let entry = map.get_mut("c:\\films\\a").unwrap();
            assert!(entry.control.as_ref().unwrap().stop());
            entry.job.state = "stopped";
        }
        assert_eq!(opinions.running(), 1);
        assert_eq!(opinions.job("c:\\films\\a").unwrap().state, "stopped");
        assert_eq!(opinions.job("c:\\films\\c"), None);
    }
}
