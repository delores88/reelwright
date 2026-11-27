//! Film jobs: `rw film make` started from the app, watched, and stopped.
//!
//! The app keeps the list (the Jobs dock and status bar read it when they
//! mount); every change goes to the window as a `film-job` event carrying
//! the whole [`JobView`]. A one-second tick moves finish times on and notices
//! a finished script before the engine reports it. The work itself is
//! `rw_studio::make`, which the headless harness
//! (`crates/rw-studio/examples/film_e2e.rs`) runs the same way.

use crate::studio::{blocking, library_root, places};
use crate::update_storage::{ADMISSION, Permit, work};
use rw_studio::{
    StudioError, intake,
    make::{self, JobView, Provider, Review, ReviewPolicies, Running, Stopped, Stopper, Writer},
    tools,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager};

type StudioResult<T> = Result<T, StudioError>;

/// How many finished jobs the list keeps.
const KEEP: usize = 30;

struct Entry {
    view: JobView,
    stopper: Option<Stopper>,
}

#[derive(Default)]
pub struct FilmJobs {
    list: Mutex<Vec<Entry>>,
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn unavailable() -> StudioError {
    StudioError::new("local", "The job list is unavailable", "A background task stopped unexpectedly.", "Restart Reelwright.")
}

impl FilmJobs {
    /// Every job in the list, newest first (Help > Send a report reads their states and logs).
    pub fn views(&self) -> Vec<JobView> {
        let mut views: Vec<JobView> = self.list.lock().map(|l| l.iter().map(|e| e.view.clone()).collect()).unwrap_or_default();
        views.sort_by(|a, b| b.started_ms.cmp(&a.started_ms));
        views
    }
    /// How many makes are running now (the updater refuses to install meanwhile).
    pub fn running(&self) -> usize {
        self.list.lock().map(|l| l.iter().filter(|e| e.view.state == "running").count()).unwrap_or(usize::MAX)
    }
    fn update(&self, view: &JobView) {
        if let Ok(mut list) = self.list.lock() {
            if let Some(e) = list.iter_mut().find(|e| e.view.id == view.id) {
                e.view = view.clone();
                if view.state != "running" {
                    e.stopper = None;
                }
            }
            // Keep running jobs and the newest finished ones.
            let finished = list.iter().filter(|e| e.view.state != "running").count();
            if finished > KEEP {
                let mut drop = finished - KEEP;
                list.retain(|e| {
                    if drop > 0 && e.view.state != "running" {
                        drop -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
        }
    }
}

/// Make a film: script (stopping for review when asked), then the storyboard,
/// voice, music and cut, each stopping, telling or skipping as the user's
/// review settings say (`reviews`; omitted steps keep the film's stored
/// choice). Returns at once; progress arrives as `film-job` events.
#[tauri::command]
pub async fn film_make(
    app: tauri::AppHandle,
    jobs: tauri::State<'_, FilmJobs>,
    path: String,
    provider: String,
    review: String,
    writer: Option<Writer>,
    reviews: Option<ReviewPolicies>,
    captions: Option<String>,
    resume: Option<String>,
    completed: Option<String>,
    retry_save: Option<bool>,
) -> StudioResult<JobView> {
    let permit = ADMISSION.enter(work::FILM)?;
    let provider = Provider::parse(&provider).ok_or_else(|| StudioError::refused(format!("\"{provider}\" is not Claude or Codex.")))?;
    let review = Review::parse(&review).ok_or_else(|| StudioError::refused(format!("\"{review}\" is not a review setting.")))?;
    let retry_save = retry_save.unwrap_or(false);
    if retry_save && completed.is_none() {
        return Err(StudioError::refused("Retry saving review requires the completed writer request."));
    }
    let (dir, tools) = film_and_tools(&app, path).await?;
    idle(&jobs, &dir)?;
    // The composer's model, effort, behavior and files for the writer, and the review stops.
    // The first writer gets the Library screen's folder for saved looks and brands, as the Director does.
    // `resume` (a usage-limit or sign-in card's Try again): exactly the paused request the card
    // names, with no writer choices, so rw-agents keeps the request's own options and time limit.
    // The quick check here refuses a card that is plainly stale; the request ID then goes to Make
    // as `--resume-request`, which checks it again at the locked stage admission.
    let mut writer = match (resume, completed) {
        (Some(_), Some(_)) => return Err(StudioError::refused("Choose one writer request to continue.")),
        (None, Some(id)) => {
            // Pass the finished request directly to the engine's locked handoff check.
            // Saving a new caption preference here would change the film before it is checked.
            Writer { continue_request: Some(id), retry_save, ..Writer::default() }
        }
        (Some(expected), None) => {
            let film = dir.clone();
            let id = expected.clone();
            blocking(move || make::check_resume(&film, &id, provider)).await?;
            // The Look dock's captions go with this run only; film.json keeps them once the engine
            // has admitted the request, so a stale card leaves the film as it was.
            let run = captions.as_deref().and_then(rw_studio::film02::Captions::parse);
            if captions.is_some() && run.is_none() {
                return Err(StudioError::refused("That captions choice is not offered."));
            }
            Writer { resume_request: Some(expected), captions: run, ..Writer::default() }
        }
        (None, None) => {
            // The Look dock's captions choice is the film's own (film.json); the make reads it from there.
            if let Some(captions) = captions.filter(|c| rw_studio::film02::stored_captions(&dir).id() != c) {
                let film = dir.clone();
                blocking(move || rw_studio::film02::set_captions(&film, &captions).map(|_| ())).await?;
            }
            writer.unwrap_or_default()
        }
    };
    writer.library = rw_studio::location::director_library(crate::studio::settings_file(&app).as_deref());
    let req = make::Request { film: dir, provider, review, writer };
    let reviews = reviews.unwrap_or_default();
    let id = format!("make-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let running = blocking(move || make::start_with_reviews(&tools, &req, id, &reviews)).await?;
    Ok(watch(app, &jobs, running, permit))
}

/// The sign-in card's Switch provider: the stopped writer request (its exact
/// `request_id`) moves to `provider`, which writes the script in a fresh
/// session. A job like a make: questions, a new sign-in and Stop work the same.
/// When it is done, the interface makes the film again to carry on.
#[tauri::command]
pub async fn writer_switch(app: tauri::AppHandle, jobs: tauri::State<'_, FilmJobs>, path: String, request_id: String, provider: String) -> StudioResult<JobView> {
    let permit = ADMISSION.enter(work::WRITER)?;
    let provider = Provider::parse(&provider).ok_or_else(|| StudioError::refused(format!("\"{provider}\" is not Claude or Codex.")))?;
    let (dir, tools) = film_and_tools(&app, path).await?;
    idle(&jobs, &dir)?;
    let req = make::Request { film: dir, provider, review: Review::Stop, writer: Writer::default() };
    let id = format!("switch-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let running = blocking(move || make::start_switch(&tools, &req, &request_id, id)).await?;
    Ok(watch(app, &jobs, running, permit))
}

/// The sign-in card's Cancel: close exactly the stopped writer request it shows
/// (`rw-agents cancel`). Nothing is sent to a provider.
#[tauri::command]
pub async fn writer_cancel(app: tauri::AppHandle, jobs: tauri::State<'_, FilmJobs>, path: String, request_id: String) -> StudioResult<serde_json::Value> {
    let _permit = ADMISSION.enter(work::WRITER)?;
    let (dir, tools) = film_and_tools(&app, path).await?;
    idle(&jobs, &dir)?;
    blocking(move || make::cancel_writer(&tools, &dir, &request_id)).await
}

async fn film_and_tools(app: &tauri::AppHandle, path: String) -> StudioResult<(std::path::PathBuf, tools::Tools)> {
    let root = library_root(app)?;
    let places = places(app);
    blocking(move || Ok((intake::film_dir(&root, &path)?, tools::resolve(&places)?))).await
}

/// One run at a time in a film's folder.
fn idle(jobs: &FilmJobs, dir: &std::path::Path) -> StudioResult<()> {
    let list = jobs.list.lock().map_err(|_| unavailable())?;
    if list.iter().any(|e| e.view.state == "running" && std::path::Path::new(&e.view.film) == dir) {
        return Err(StudioError::new("busy", "This film is already being made", "One run at a time works in a film's folder.", "Watch it in the Jobs dock, or stop it there first."));
    }
    Ok(())
}

/// Keep a started job in the list, tick its finish time once a second, and
/// send every change to the window as a `film-job` event. The job's admission
/// permit is held until the make ends, so no update installs under it.
fn watch(app: tauri::AppHandle, jobs: &FilmJobs, running: Running, permit: Permit<'static>) -> JobView {
    let view = running.view();
    if let Ok(mut list) = jobs.list.lock() {
        list.push(Entry { view: view.clone(), stopper: Some(running.stopper()) });
    }
    let _ = app.emit("film-job", &view);

    let done = Arc::new(AtomicBool::new(false));
    let tracker = running.tracker();
    {
        let (app, done) = (app.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_secs(1));
                if done.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut t) = tracker.lock() else { break };
                if t.view.state != "running" { break; }
                t.tick();
                app.state::<FilmJobs>().update(&t.view);
                let _ = app.emit("film-job", &t.view);
            }
        });
    }
    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<FilmJobs>();
        running.run(|view| {
            state.update(view);
            let _ = app2.emit("film-job", view);
        });
        done.store(true, Ordering::Release);
        drop(permit);
    });
    view
}

/// Stop a running make. Finished scenes are kept; the next make carries on.
/// Says what happened: `stopped`, or `already_finished` when the make had
/// ended first (it keeps its own result). A kill Windows refused is an error,
/// and the job keeps running and reporting.
#[tauri::command]
pub async fn film_stop(jobs: tauri::State<'_, FilmJobs>, id: String) -> StudioResult<Stopped> {
    let stopper = jobs.list.lock().map_err(|_| unavailable())?.iter().find(|e| e.view.id == id).and_then(|e| e.stopper.clone());
    match stopper {
        // The kill takes the process lock briefly; keep it off the interface thread.
        Some(s) => blocking(move || s.stop()).await,
        None => Ok(Stopped::AlreadyFinished),
    }
}

/// Running jobs first, then the finished ones, newest first.
#[tauri::command]
pub async fn jobs_list(jobs: tauri::State<'_, FilmJobs>) -> StudioResult<Vec<JobView>> {
    let list = jobs.list.lock().map_err(|_| unavailable())?;
    let mut views: Vec<JobView> = list.iter().map(|e| e.view.clone()).collect();
    views.sort_by(|a, b| (a.state != "running").cmp(&(b.state != "running")).then(b.started_ms.cmp(&a.started_ms)));
    Ok(views)
}

/// Answer the writer's open question (`rw-agents answer`). With the make
/// running, the waiting writer takes the answer and the job carries on; with
/// none, the writer finishes the script within this call, and the interface
/// makes the film again to go on. When that writer asks another question, it
/// comes back at once and the writer waits for it; what it says after that
/// arrives as `writer-answer` events (`{ film, row }` or `{ film, error }`).
#[tauri::command]
pub async fn question_answer(app: tauri::AppHandle, path: String, question_id: String, answer: String) -> StudioResult<serde_json::Value> {
    let permit = ADMISSION.enter(work::WRITER)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let film = path.clone();
        // The admission permit stays with a writer that is still waiting, until it ends.
        let later = move |result: StudioResult<serde_json::Value>| {
            let _held = &permit;
            let event = match result {
                Ok(row) => serde_json::json!({ "film": film, "row": row }),
                Err(error) => serde_json::json!({ "film": film, "error": error }),
            };
            let _ = app.emit("writer-answer", event);
        };
        make::answer_then(&tools::resolve(&places)?, &dir, &question_id, &answer, later)
    })
    .await
}
