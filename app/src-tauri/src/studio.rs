//! Commands for the Studio, the Library and the composer, over `rw-studio`.
//!
//! Every command does its disk work on a blocking worker thread, so the
//! interface never waits on a slow folder. Paths sent back by the interface
//! are checked by `rw_studio::library::inside` (a film by
//! `rw_studio::intake::film_dir`, a media file by `rw_studio::media::media_file`)
//! before anything is read, written or run.
//!
//! Film jobs (`rw film make`) are in `jobs.rs`; the media protocol the
//! interim player reads is in `main.rs`.

use rw_studio::{
    StudioError, attach, edit,
    make::ReviewStage,
    film::{self, FilmView},
    intake,
    library::{self, Film, FilmDetails, Library, Project},
    location::{self, Location},
    media::{self, FilmMedia, MediaRef},
    notes::{self, Note},
    pronounce::{self, Ranking},
    providers::{self, Provider},
    review::{self, AudioReview, Board},
    script::{self, ScriptReview},
    tools::{self, Found, Places},
};
use crate::update_storage::{ADMISSION, work};
use std::path::PathBuf;
use tauri::Manager;

type StudioResult<T> = Result<T, StudioError>;

/// The app's settings file (`settings.json` in its settings folder), where the
/// Library location is kept.
pub(crate) fn settings_file(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("settings.json"))
}

/// The Library folder: `Videos\Reelwright` by default, or the folder chosen in
/// Settings > Library location (rw_studio::location). Every command resolves it here.
pub(crate) fn library_root(app: &tauri::AppHandle) -> StudioResult<PathBuf> {
    location::root(settings_file(app).as_deref())
}

/// Where the film engine's parts are looked for: the installer's resources,
/// beside the app, `engine.json` in the app's settings folder, and the
/// developer builds (rw_studio::tools).
pub(crate) fn places(app: &tauri::AppHandle) -> Places {
    // The running version (with its prerelease label) is what the signed component catalog is checked against.
    Places::from_env(app.path().resource_dir().ok(), app.path().app_config_dir().ok().map(|d| d.join("engine.json"))).with_app_version(app.package_info().version.to_string())
}

pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> StudioResult<T> + Send + 'static) -> StudioResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| StudioError::new("local", "Something went wrong on this computer", "A background task stopped unexpectedly.", "Try again."))?
}

/// File work in the Library or a film's folder: an admission permit first
/// (refused while an update is being handed to Windows setup, or when
/// admission cannot be checked), moved into the blocking worker and held
/// until that worker finishes. An install is refused while it is held, so
/// Windows setup never closes Reelwright part-way through a copy, a move, an
/// archive, a Recycle Bin batch or an export (Codex review of d79eaca, P1).
pub(crate) async fn admitted<T: Send + 'static>(label: &'static str, work: impl FnOnce() -> StudioResult<T> + Send + 'static) -> StudioResult<T> {
    let permit = ADMISSION.enter(label)?;
    blocking(move || {
        let _permit = permit;
        work()
    })
    .await
}

/// Every project and film in the Library. Creates the Library folder when it is missing.
#[tauri::command]
pub async fn library_scan(app: tauri::AppHandle) -> StudioResult<Library> {
    let root = library_root(&app)?;
    blocking(move || library::scan(&root)).await
}

/// Cuts, exports, recordings and size on disk for one film.
#[tauri::command]
pub async fn library_film_details(app: tauri::AppHandle, path: String) -> StudioResult<FilmDetails> {
    let root = library_root(&app)?;
    blocking(move || library::details(&root, &path)).await
}

/// A new film folder with its brief written into `brief.md` (an empty brief
/// gets the film's name as a heading), always in a project (0.9.2): `project`,
/// else the project called `new_project` (made when there is none), else one
/// named after the film.
#[tauri::command]
pub async fn library_new_film(app: tauri::AppHandle, project: Option<String>, new_project: Option<String>, name: String, brief: Option<String>) -> StudioResult<Film> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || library::new_film_into(&root, project.as_deref(), new_project.as_deref(), &name, brief.as_deref())).await
}

/// Films kept at the top of the Library, outside every project (made by an
/// older version, or put there in Explorer), each moved into a project with
/// the Library's own Move; the app asks at start, before it reads the Library.
/// Their Claude chats carry on in the new folders, as after Move to project.
#[tauri::command]
pub async fn library_gather(app: tauri::AppHandle) -> StudioResult<library::Gathered> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || {
        let done = library::library_gather(&root)?;
        for m in &done.moved {
            rw_studio::live::carry_sessions(std::path::Path::new(&m.from), std::path::Path::new(&m.to));
        }
        Ok(done)
    })
    .await
}

/// A new project folder with its project.json.
#[tauri::command]
pub async fn library_new_project(app: tauri::AppHandle, name: String, color: Option<String>) -> StudioResult<Project> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || library::new_project(&root, &name, color.as_deref())).await
}

/// Rename a project (0.9.2): the name the app shows; its folder and its films stay where they are.
/// `selection_id` is the project row's Windows identity, so a stale row is refused.
#[tauri::command]
pub async fn library_rename_project(app: tauri::AppHandle, id: String, selection_id: String, name: String) -> StudioResult<String> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || library::rename_project(&root, &id, &selection_id, &name)).await
}

/// Delete a project (0.9.2): to the Windows Recycle Bin, only while it holds no film and nothing
/// else; otherwise it is kept, and the answer says what it holds.
#[tauri::command]
pub async fn library_recycle_project(app: tauri::AppHandle, id: String, selection_id: String) -> StudioResult<()> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || library::library_recycle_empty_project(&root, &id, &selection_id)).await
}

/// Show a film's folder selected in Explorer. Only folders inside the Library.
#[tauri::command]
pub async fn library_reveal(app: tauri::AppHandle, path: String) -> StudioResult<()> {
    let root = library_root(&app)?;
    blocking(move || {
        let dir = library::inside(&root, std::path::Path::new(&path))?;
        let mut explorer = std::process::Command::new("explorer.exe");
        #[cfg(windows)]
        {
            // Explorer reads /select,"path" itself; the path is a checked Library folder.
            use std::os::windows::process::CommandExt;
            explorer.raw_arg(format!("/select,\"{}\"", library::display(&dir)));
        }
        explorer
            .spawn()
            .map(|_| ())
            .map_err(|e| StudioError::io("Opening Explorer", &e))
    })
    .await
}

/// "Add existing folder": the Windows folder picker, then the chosen film is
/// copied into the Library (into `project`, or the top level). The result
/// names anything left out (links, unreadable entries). None when the picker
/// was cancelled.
#[tauri::command]
pub async fn library_add_folder(app: tauri::AppHandle, project: Option<String>) -> StudioResult<Option<intake::Added>> {
    use tauri_plugin_dialog::DialogExt;
    let root = library_root(&app)?;
    let start = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let dialog = app.dialog().clone();
    blocking(move || {
        let mut picker = dialog.file().set_title("Add an existing film folder");
        if let Some(dir) = start {
            picker = picker.set_directory(dir);
        }
        let Some(chosen) = picker.blocking_pick_folder() else { return Ok(None) };
        let path = chosen.into_path().map_err(|_| StudioError::refused("That folder could not be opened."))?;
        // Admitted once the picker closes (an open picker never blocks an
        // install), and held by this worker until the copy ends.
        let _permit = ADMISSION.enter(work::LIBRARY)?;
        intake::add_folder(&root, &path, project.as_deref()).map(Some)
    })
    .await
}

/// Poster frames for films with renders, made on first ask and cached in
/// each film's `.reelwright` folder. A film without renders has none.
#[tauri::command]
pub async fn library_posters(app: tauri::AppHandle, paths: Vec<String>) -> StudioResult<Vec<(String, Option<MediaRef>)>> {
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let ffmpeg = tools::find(&places, "ffmpeg").ok();
        Ok(paths
            .into_iter()
            .take(500)
            .map(|p| {
                let poster = intake::film_dir(&root, &p).ok().and_then(|dir| match &ffmpeg {
                    Some(ff) => media::poster(&dir, ff).ok().flatten(),
                    None => media::film_media(&dir).poster,
                });
                (p, poster)
            })
            .collect())
    })
    .await
}

/// One film's scenes, from its script.json and voice/timeline.json.
#[tauri::command]
pub async fn film_open(app: tauri::AppHandle, path: String) -> StudioResult<FilmView> {
    let root = library_root(&app)?;
    blocking(move || film::open(&root, &path)).await
}

/// The finished film, each scene's render and the poster, for the player.
#[tauri::command]
pub async fn film_media(app: tauri::AppHandle, path: String) -> StudioResult<FilmMedia> {
    let root = library_root(&app)?;
    blocking(move || Ok(media::film_media(&intake::film_dir(&root, &path)?))).await
}

#[tauri::command]
pub async fn film_brief(app: tauri::AppHandle, path: String) -> StudioResult<String> {
    let root = library_root(&app)?;
    blocking(move || intake::brief(&root, &path)).await
}

#[tauri::command]
pub async fn film_brief_set(app: tauri::AppHandle, path: String, text: String) -> StudioResult<()> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || intake::set_brief(&root, &path, &text)).await
}

/// The script for the review area: scenes, lines, spoken lengths, changes, gate.
#[tauri::command]
pub async fn script_review(app: tauri::AppHandle, path: String) -> StudioResult<ScriptReview> {
    let root = library_root(&app)?;
    blocking(move || script::review_dir(&intake::film_dir(&root, &path)?)).await
}

/// Change one narration line (rw-core `set_sentence_text`), then the script again.
#[tauri::command]
pub async fn script_set_line(app: tauri::AppHandle, path: String, scene_id: String, sentence_id: String, text: String) -> StudioResult<ScriptReview> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let rw = tools::find(&places, "rw")?;
        edit::set_line(&rw, &dir, &scene_id, &sentence_id, &text)?;
        script::review_dir(&dir)
    })
    .await
}

/// Approve the script the user saw (rw-core `approve_stage` with the reviewed
/// revision: `reviewed` is the `reviewed_script_sha256` that came with the
/// displayed review, kept as it was; a stale one is refused under the film lock).
/// The interface then makes the film.
#[tauri::command]
pub async fn script_approve(app: tauri::AppHandle, path: String, reviewed: String) -> StudioResult<edit::Approved> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::approve_reviewed(&tools::resolve(&places)?, &dir, &reviewed)
    })
    .await
}

/// Approve a pending v2 first draft as the review showed it (rw-core
/// `approve_stage` with `draft_revision`, the review's `draft.revision` kept
/// as it came; a stale one is refused under the film lock). The interface
/// then makes the film.
#[tauri::command]
pub async fn script_approve_draft(app: tauri::AppHandle, path: String, revision: String) -> StudioResult<edit::Approved> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::approve_draft(&tools::find(&places, "rw")?, &dir, &revision)
    })
    .await
}

/// Archive an older review only when the engine still finds that exact review blocked.
#[tauri::command]
pub async fn script_archive_legacy(app: tauri::AppHandle, path: String, revision: String) -> StudioResult<()> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || edit::archive_legacy_review(&intake::film_dir(&root, &path)?, &revision)).await
}

/// Reopen an approved script for review (rw-core `unapprove_stage`).
#[tauri::command]
pub async fn script_unapprove(app: tauri::AppHandle, path: String) -> StudioResult<bool> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::unapprove(&tools::find(&places, "rw")?, &dir)
    })
    .await
}

/// Undo or redo the newest edit to the film, through rw-core's edit journal.
/// Returns what was done, or none when there was nothing to do.
#[tauri::command]
pub async fn film_undo(app: tauri::AppHandle, path: String, redo: bool) -> StudioResult<Option<String>> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let rw = tools::find(&places, "rw")?;
        if redo { edit::redo(&rw, &dir) } else { edit::undo(&rw, &dir) }
    })
    .await
}

/// What Undo and Redo would do now, for the Edit menu.
#[tauri::command]
pub async fn film_undo_state(app: tauri::AppHandle, path: String) -> StudioResult<edit::UndoState> {
    let root = library_root(&app)?;
    blocking(move || Ok(edit::undo_state(&intake::film_dir(&root, &path)?))).await
}

/* ------------------------------------------------------------ stage reviews and film edits */

fn stage_of(stage: &str) -> StudioResult<ReviewStage> {
    ReviewStage::parse(stage).ok_or_else(|| StudioError::refused(format!("\"{stage}\" is not a review step.")))
}

/// Reopen the storyboard, voice, music or cut review the film engine last
/// presented (`rw film review`): its revision and content exactly as reported.
#[tauri::command]
pub async fn stage_review(app: tauri::AppHandle, path: String, stage: String) -> StudioResult<edit::Presented> {
    let stage = stage_of(&stage)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::presented(&tools::find(&places, "rw")?, &dir, stage)
    })
    .await
}

/// Approve a step with the revision the engine reported for the review on
/// screen, unchanged (rw-core refuses a stale one). The interface then makes
/// the film again to go on.
#[tauri::command]
pub async fn stage_approve(app: tauri::AppHandle, path: String, stage: String, revision: String) -> StudioResult<edit::Approved> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let stage = stage_of(&stage)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::approve_stage(&tools::find(&places, "rw")?, &dir, stage, &revision)
    })
    .await
}

/// Add a scene with one narration line before `before` (or at the end). Returns its id.
#[tauri::command]
pub async fn scene_add(app: tauri::AppHandle, path: String, before: Option<String>, line: String) -> StudioResult<String> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::add_scene(&tools::find(&places, "rw")?, &dir, before.as_deref(), &line)
    })
    .await
}

/// Move a scene before `before` (or to the end); it keeps its id.
#[tauri::command]
pub async fn scene_move(app: tauri::AppHandle, path: String, scene: String, before: Option<String>) -> StudioResult<()> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::move_scene(&tools::find(&places, "rw")?, &dir, &scene, before.as_deref())
    })
    .await
}

/// Remove a scene; Edit > Undo puts it back.
#[tauri::command]
pub async fn scene_remove(app: tauri::AppHandle, path: String, scene: String) -> StudioResult<()> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::remove_scene(&tools::find(&places, "rw")?, &dir, &scene)
    })
    .await
}

/// Use another stored take for a line, as Voice review showed it.
#[tauri::command]
pub async fn take_pick(app: tauri::AppHandle, path: String, scene: String, sentence: String, written: String, seed: u64) -> StudioResult<()> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::take_pick(&tools::find(&places, "rw")?, &dir, &scene, &sentence, &written, seed)
    })
    .await
}

#[tauri::command]
pub async fn film_notes(app: tauri::AppHandle, path: String) -> StudioResult<Vec<Note>> {
    let root = library_root(&app)?;
    blocking(move || notes::list(&root, &path)).await
}

#[tauri::command]
pub async fn note_add(app: tauri::AppHandle, path: String, t: f64, text: String) -> StudioResult<Vec<Note>> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || notes::add(&root, &path, t, &text)).await
}

#[tauri::command]
pub async fn note_set(app: tauri::AppHandle, path: String, n: u32, state: String) -> StudioResult<Vec<Note>> {
    let root = library_root(&app)?;
    admitted(work::EDIT, move || notes::set_state(&root, &path, n, &state)).await
}

/// Where each part of the film engine was found, or that it is missing.
#[tauri::command]
pub async fn engine_check(app: tauri::AppHandle) -> StudioResult<Vec<Found>> {
    let places = places(&app);
    blocking(move || Ok(tools::report(&places))).await
}

/// The AI providers, their models and each model's effort levels, for the
/// composer, read through rw-agents (the session layer's catalogs).
#[tauri::command]
pub async fn providers_list(app: tauri::AppHandle) -> StudioResult<Vec<Provider>> {
    let home = app.path().home_dir().map_err(|_| {
        StudioError::new("io", "Reelwright could not find your profile folder", "Windows did not say where your profile folder is.", "Restart Reelwright.")
    })?;
    blocking(move || Ok(providers::list(&home))).await
}

/* ------------------------------------------------------------ Library location */

/// Where the Library is, whether the user chose it, and whether it syncs to OneDrive.
#[tauri::command]
pub async fn library_location(app: tauri::AppHandle) -> StudioResult<Location> {
    let file = settings_file(&app);
    blocking(move || location::resolve(file.as_deref())).await
}

/// Settings > Library location: the Windows folder picker, then that folder
/// becomes the Library (nothing is moved). `reset` goes back to Videos\Reelwright.
/// None when the picker was cancelled.
#[tauri::command]
pub async fn library_location_pick(app: tauri::AppHandle, reset: bool) -> StudioResult<Option<Location>> {
    use tauri_plugin_dialog::DialogExt;
    let file = settings_file(&app).ok_or_else(|| StudioError::new("io", "Reelwright could not find its settings folder", "Windows did not say where app settings go.", "Restart Reelwright."))?;
    if reset {
        return blocking(move || location::set(&file, None).map(Some)).await;
    }
    let start = location::resolve(Some(&file)).ok().map(|l| PathBuf::from(l.root)).filter(|p| p.is_dir()).or_else(location::videos_dir);
    let dialog = app.dialog().clone();
    blocking(move || {
        let mut picker = dialog.file().set_title("Choose the Library folder");
        if let Some(dir) = start {
            picker = picker.set_directory(dir);
        }
        let Some(chosen) = picker.blocking_pick_folder() else { return Ok(None) };
        let path = chosen.into_path().map_err(|_| StudioError::refused("That folder could not be opened."))?;
        location::set(&file, Some(&path)).map(Some)
    })
    .await
}

/* ------------------------------------------------------------ Library operations */

/// What a Library operation left: the film's folder now (none after a delete).
fn changed(c: library::FilmChange) -> Option<String> {
    c.film.map(|f| library::display(&f.path))
}

/// What the Make a Short dialog needs of a film before it asks (0.9.2): whether it has an edit to
/// cut by hand, and the edit's picture size and length (`rw_studio::timeline::short::Source`).
/// Only reads the edit's file.
#[tauri::command]
pub async fn library_short_source(app: tauri::AppHandle, path: String) -> StudioResult<rw_studio::timeline::short::Source> {
    let root = library_root(&app)?;
    blocking(move || rw_studio::timeline::short::source(&intake::film_dir(&root, &path)?)).await
}

/// Duplicate a film as a new film, or make a Short from it (`short`). `cut` (0.9.2) is the
/// Short's shape, its one crop window and its part of the edit, as the dialog or the chat chose
/// them (`rw_studio::timeline::short::Plan`); without it a Short is the 60-second 9:16 brief.
#[tauri::command]
pub async fn library_duplicate(app: tauri::AppHandle, path: String, project: Option<String>, name: String, short: bool, cut: Option<rw_studio::timeline::short::Plan>) -> StudioResult<Option<String>> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || {
        let project = project.filter(|p| !p.is_empty());
        let name = library::plain_name(&name)?;
        let c = match (short, &cut) {
            (true, Some(plan)) => library::library_make_short_cut(&root, &path, project.as_deref(), &name, plan)?.0,
            (true, None) => library::library_make_short(&root, &path, project.as_deref(), &name)?,
            _ => library::library_duplicate(&root, &path, project.as_deref(), &name)?,
        };
        Ok(changed(c))
    })
    .await
}

/// Rename the film the user selected: its row's `selection_id` and shown path.
#[tauri::command]
pub async fn library_rename(app: tauri::AppHandle, film: Selected, name: String) -> StudioResult<Option<String>> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || library::library_rename_selected(&root, &film.selection_id, std::path::Path::new(&film.path), &library::plain_name(&name)?).map(changed)).await
}

/// Move the selected films into the project row the user chose (its
/// `selection_id` and shown path), or, with none, each into a project named
/// after it (0.9.2: a film is never moved out of every project).
#[tauri::command]
pub async fn library_move(app: tauri::AppHandle, films: Vec<Selected>, project: Option<Selected>) -> StudioResult<Vec<Option<String>>> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || {
        let to = project.as_ref().map(|p| (p.selection_id.as_str(), std::path::Path::new(&p.path)));
        films
            .iter()
            .take(500)
            .map(|f| {
                let path = std::path::Path::new(&f.path);
                let moved = match to {
                    Some(to) => library::library_move_selected(&root, &f.selection_id, path, Some(to)).map(changed)?,
                    None => Some(library::display(&library::library_move_into_own_project(&root, &f.selection_id, path)?)),
                };
                // The film's Claude chats carry on in its new folder (Claude finds sessions by folder).
                if let Some(new) = &moved {
                    rw_studio::live::carry_sessions(std::path::Path::new(&library::display(std::path::Path::new(&f.path))), std::path::Path::new(new));
                }
                Ok(moved)
            })
            .collect()
    })
    .await
}

/// Archive (or restore) the selected films.
#[tauri::command]
pub async fn library_archive(app: tauri::AppHandle, films: Vec<Selected>, restore: bool) -> StudioResult<Vec<Option<String>>> {
    let root = library_root(&app)?;
    admitted(work::LIBRARY, move || {
        films
            .iter()
            .take(500)
            .map(|f| {
                let path = std::path::Path::new(&f.path);
                if restore { library::library_restore_selected(&root, &f.selection_id, path) } else { library::library_archive_selected(&root, &f.selection_id, path) }.map(changed)
            })
            .collect()
    })
    .await
}

/// Films the user selected for Delete: each row's `selection_id` (the native
/// folder identity the scan returned) and its path.
#[derive(serde::Deserialize)]
pub struct Selected {
    selection_id: String,
    path: String,
}

/// One film as the Delete confirmation names it: what the Library observed
/// at that folder when the user asked, not what the interface remembered.
#[derive(serde::Serialize)]
pub struct Named {
    name: String,
    path: String,
}

/// The confirmation the app shows: the films, and the token its affirmative
/// button sends back. Only `library_recycle_confirmed` with this token acts.
#[derive(serde::Serialize)]
pub struct RecycleAsk {
    token: String,
    films: Vec<Named>,
}

/// Delete confirmations prepared and not yet answered, by token, and the
/// batches moving films now, each with the stop it checks between films. The
/// confirmations stay here, so the click acts on exactly what was shown.
#[derive(Default)]
pub struct PendingRecycles(std::sync::Mutex<Recycles>);

#[derive(Default)]
pub struct Recycles {
    asked: Vec<(String, Vec<library::RecycleConfirmation>)>,
    running: Vec<(String, std::sync::Arc<Run>)>,
    /// Answered with Keep it before their batch began (the newest few).
    kept: Vec<String>,
}

/// A delete moving films now: the stop Keep the rest sets, checked before each film, and the
/// app's word that it closed the film it had open, which the batch waits for before moving
/// that film (0.8.2).
#[derive(Default)]
pub struct Run {
    stop: std::sync::atomic::AtomicBool,
    closed: std::sync::Mutex<bool>,
    told: std::sync::Condvar,
}

impl Run {
    /// The app closed the film it had open.
    fn close(&self) {
        if let Ok(mut closed) = self.closed.lock() {
            *closed = true;
            self.told.notify_all();
        }
    }
    /// Keep the rest: the batch stops before its next film, and a wait for the app's word ends now.
    fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Under the lock, so a wait about to start sees the stop or is woken by it.
        if let Ok(_closed) = self.closed.lock() {
            self.told.notify_all();
        }
    }
    /// Waits up to `limit` for the app to say it closed its film, or for Keep the rest. True once
    /// the app has said so.
    fn wait_closed(&self, limit: std::time::Duration) -> bool {
        let Ok(closed) = self.closed.lock() else { return false };
        self.told
            .wait_timeout_while(closed, limit, |closed| !*closed && !self.stop.load(std::sync::atomic::Ordering::SeqCst))
            .map(|(closed, _)| *closed)
            .unwrap_or(false)
    }
}

/// How long a delete waits for the app to close the film it has open, once the batch has
/// reached it. Closing takes the app a moment; a window that doesn't answer stops the delete.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

enum Begun {
    Run(Vec<library::RecycleConfirmation>, std::sync::Arc<Run>),
    /// Keep it reached the host before the affirmative button did: nothing moves.
    Kept,
}

impl Recycles {
    fn ask(&mut self, token: String, confirmations: Vec<library::RecycleConfirmation>) {
        self.asked.push((token, confirmations));
        // Only the newest few unanswered confirmations are kept.
        let excess = self.asked.len().saturating_sub(8);
        self.asked.drain(..excess);
    }
    /// The affirmative button: the confirmation is used up and its batch gets a stop.
    fn begin(&mut self, token: &str) -> Option<Begun> {
        if self.kept.iter().any(|t| t == token) {
            return Some(Begun::Kept);
        }
        let at = self.asked.iter().position(|(t, _)| t == token)?;
        let confirmations = self.asked.remove(at).1;
        let run = std::sync::Arc::new(Run::default());
        self.running.push((token.to_owned(), run.clone()));
        Some(Begun::Run(confirmations, run))
    }
    /// Keep it: a running batch is told to stop before its next film (0.8.1), though
    /// its token is used up; an unanswered confirmation is forgotten. Says whether a
    /// batch was running.
    fn keep(&mut self, token: &str) -> bool {
        if let Some((_, run)) = self.running.iter().find(|(t, _)| t == token) {
            run.stop();
            return true;
        }
        self.asked.retain(|(t, _)| t != token);
        self.kept.push(token.to_owned());
        let excess = self.kept.len().saturating_sub(8);
        self.kept.drain(..excess);
        false
    }
    fn finish(&mut self, token: &str) {
        self.running.retain(|(t, _)| t != token);
    }
    /// The app closed the film it had open, as the running delete asked. Says whether that
    /// delete was still running.
    fn closed(&mut self, token: &str) -> bool {
        let Some((_, run)) = self.running.iter().find(|(t, _)| t == token) else { return false };
        run.close();
        true
    }
}

static RECYCLE_ASKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn pending_lost() -> StudioError {
    StudioError::new("local", "The delete was not confirmed", "This confirmation was already answered, or it is from before Reelwright restarted.", "Select the films and press Delete again.")
}

/// Delete, step one (when the user asks): check each selected film's identity
/// at its path now (rw_studio's `library_prepare_recycle`) and return the names
/// for the app's confirmation. A film that changed since the scan is refused.
#[tauri::command]
pub async fn library_prepare_recycle(app: tauri::AppHandle, pending: tauri::State<'_, PendingRecycles>, films: Vec<Selected>) -> StudioResult<RecycleAsk> {
    let root = library_root(&app)?;
    if films.is_empty() || films.len() > 500 {
        return Err(StudioError::refused("Select between 1 and 500 films to delete."));
    }
    let confirmations = blocking(move || films.iter().map(|f| library::library_prepare_recycle(&root, &f.selection_id, std::path::Path::new(&f.path))).collect::<StudioResult<Vec<_>>>()).await?;
    let token = format!("recycle-{}-{}", std::process::id(), RECYCLE_ASKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let films = confirmations.iter().map(|c| Named { name: c.name.clone(), path: library::display(&c.path) }).collect();
    pending.0.lock().map_err(|_| pending_lost())?.ask(token.clone(), confirmations);
    Ok(RecycleAsk { token, films })
}

/// Delete, step two (the confirmation's affirmative button): recycle exactly
/// the films that confirmation named, in one batch
/// (`library_recycle_batch_confirmed`): every film is checked before the
/// first one moves, so a stale, duplicate or nested selection moves nothing.
/// A change Windows makes after that check stops the batch; the error says
/// how many films went to the Recycle Bin first, and that the one being moved
/// is not confirmed either way.
/// Keep it while the batch runs (`library_recycle_cancel`) stops it before
/// its next film: the error says how many went and that the rest stay.
/// `open` is the film the app has open, by its selection id, if it is one of
/// them (0.8.2): when the batch reaches it, the app is told to close it
/// (`library-recycle-closing`) and the batch waits for its word
/// (`library_recycle_closed`) before moving it. So a delete stopped or failed
/// before that film leaves it open.
/// Returns how many went. The token is used up either way.
#[tauri::command]
pub async fn library_recycle_confirmed(app: tauri::AppHandle, pending: tauri::State<'_, PendingRecycles>, token: String, open: Option<String>) -> StudioResult<u32> {
    // Admitted before the confirmation is used up: a refusal leaves it pending.
    let permit = ADMISSION.enter(work::LIBRARY)?;
    let root = library_root(&app)?;
    let begun = pending.0.lock().map_err(|_| pending_lost())?.begin(&token).ok_or_else(pending_lost)?;
    let (confirmations, run) = match begun {
        Begun::Run(confirmations, run) => (confirmations, run),
        Begun::Kept => return Err(StudioError::new("stopped", "Delete stopped", library::recycle_kept_words(0, 0), "")),
    };
    let asking = token.clone();
    let result = blocking(move || {
        use tauri::Emitter;
        // Held by this worker until the whole batch has moved or stopped.
        let _permit = permit;
        let total = confirmations.len();
        // The film open in the app goes in its turn: the app closes it only now, right before it moves.
        let ready = |c: &library::RecycleConfirmation| {
            if !open.as_deref().is_some_and(|open| c.is(open)) {
                return Ok(());
            }
            let _ = app.emit("library-recycle-closing", serde_json::json!({ "token": asking, "path": library::display(&c.path) }));
            // Keep the rest during the wait ends it too: the batch's own stop check then keeps the film.
            if run.wait_closed(CLOSE_WAIT) || run.stop.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                // The words the user sees are made below, where what went and what stays is known.
                Err(StudioError::new("stopped", "Delete stopped", format!("Reelwright didn't close \"{}\" in time to move it.", c.name), ""))
            }
        };
        match library::library_recycle_batch_confirmed_each(&root, &confirmations, &run.stop, ready) {
            Ok(changes) => Ok(changes.len() as u32),
            Err(failure) => {
                let e = failure.error;
                let named = |id: &Option<String>| id.as_ref().and_then(|id| confirmations.iter().find(|c| &c.selection_id == id)).map(|c| format!("\"{}\"", c.name)).unwrap_or_else(|| "one of them".into());
                Err(match failure.phase {
                    library::RecycleBatchPhase::Preflight => StudioError::new(e.kind, e.title, format!("Nothing was deleted: {} could not be checked. {}", named(&failure.failed_selection_id), e.detail), e.fix),
                    // Say what already happened before what stopped it. The film that was
                    // being moved may already be in the Recycle Bin: Windows or the Library's
                    // record can fail after the move (S10 review), so it is not confirmed either way.
                    library::RecycleBatchPhase::Apply => StudioError::new(
                        e.kind,
                        e.title,
                        library::recycle_stopped_words(failure.completed.len(), total, &named(&failure.failed_selection_id), &e.detail),
                        "Refresh the Library and look in the Recycle Bin to see where each film is now.",
                    ),
                    // Keep it, pressed while the films moved: whole films went, the rest stay.
                    library::RecycleBatchPhase::Stopped => StudioError::new(
                        "stopped",
                        "Delete stopped",
                        library::recycle_kept_words(failure.completed.len(), total),
                        if failure.completed.is_empty() { "" } else { "You can put them back from the Recycle Bin until it is emptied." },
                    ),
                    // The film open in the app didn't close in time: it and the films after it stay.
                    // Kind "stopped", though the user didn't stop it: the app then adds the fix to the
                    // notice, as for Keep the rest, and the fix here says how to finish the delete.
                    library::RecycleBatchPhase::NotReady => {
                        let (detail, fix) = library::recycle_not_closed_words(failure.completed.len(), total, &named(&failure.failed_selection_id));
                        StudioError::new(e.kind, e.title, detail, fix)
                    }
                })
            }
        }
    })
    .await;
    if let Ok(mut recycles) = pending.0.lock() {
        recycles.finish(&token);
    }
    result
}

/// Keep it. Before the affirmative button: the confirmation is forgotten and
/// nothing is deleted. While its batch runs (0.8.1): the batch stops before its
/// next film, and the film being moved finishes. Returns whether a batch was running.
#[tauri::command]
pub async fn library_recycle_cancel(pending: tauri::State<'_, PendingRecycles>, token: String) -> StudioResult<bool> {
    Ok(pending.0.lock().map(|mut recycles| recycles.keep(&token)).unwrap_or(false))
}

/// The app closed the film it had open, as a running delete asked when it reached
/// that film (`library-recycle-closing`, 0.8.2); the delete then moves it. Returns
/// whether that delete was still running.
#[tauri::command]
pub async fn library_recycle_closed(pending: tauri::State<'_, PendingRecycles>, token: String) -> StudioResult<bool> {
    Ok(pending.0.lock().map(|mut recycles| recycles.closed(&token)).unwrap_or(false))
}

/// Films matching a search (name or project name), as their folder paths, best first.
#[tauri::command]
pub async fn library_search(app: tauri::AppHandle, query: Option<String>, view: Option<String>) -> StudioResult<Vec<String>> {
    let root = library_root(&app)?;
    blocking(move || library::search_paths(&root, query.as_deref(), view.as_deref())).await
}

/// The films opened most recently in the Studio, newest first.
#[tauri::command]
pub async fn library_recents(app: tauri::AppHandle) -> StudioResult<Vec<String>> {
    let root = library_root(&app)?;
    blocking(move || library::recent_paths(&root)).await
}

/* ------------------------------------------------------------ review areas */

/// The storyboard: scene cards with poster frames, renders and narration.
#[tauri::command]
pub async fn film_board(app: tauri::AppHandle, path: String) -> StudioResult<Board> {
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let ffmpeg = tools::find(&places, "ffmpeg").ok();
        review::board(&dir, ffmpeg.as_deref())
    })
    .await
}

/// Every narration line with its takes, pace, level and the brand kit's dictionary.
#[tauri::command]
pub async fn audio_review(app: tauri::AppHandle, path: String) -> StudioResult<AudioReview> {
    let root = library_root(&app)?;
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        review::audio(&root, &dir)
    })
    .await
}

/// The suggestion each film is waiting on, by the film's folder: the engine's
/// own request id for it, kept here (never taken from the window) so Stop acts
/// on exactly that suggestion.
#[derive(Default, Clone)]
pub struct Suggesting(std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>);
impl Suggesting {
    /// How many suggestions are running now (the updater refuses to install meanwhile).
    pub fn running(&self) -> usize {
        self.0.lock().map(|m| m.len()).unwrap_or(usize::MAX)
    }
}

/// Spellings for a word said wrong, from the film's own writer session
/// (`rw-agents pronunciation`): one provider turn, run only when the user asks.
/// A film without its writer session gets none (no spellings are made up here).
/// The suggestion can be stopped with `pronounce_stop` once it has started;
/// a stopped one answers with status `cancelled` and no spellings.
#[tauri::command]
pub async fn pronounce_suggest(app: tauri::AppHandle, running: tauri::State<'_, Suggesting>, path: String, word: String) -> StudioResult<pronounce::Suggestions> {
    let _permit = ADMISSION.enter(work::SUGGEST)?;
    let root = library_root(&app)?;
    let places = places(&app);
    let running = running.inner().clone();
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let key = dir.to_string_lossy().to_lowercase();
        let result = pronounce::suggest_with_start(&tools::resolve(&places)?, &dir, &word, |id| {
            if let Ok(mut map) = running.0.lock() {
                map.insert(key.clone(), id.to_owned());
            }
        });
        // This suggestion is over, however it ended.
        if let Ok(mut map) = running.0.lock() {
            map.remove(&key);
        }
        result
    })
    .await
}

/// Stop the film's running pronunciation suggestion (`rw-agents cancel`). It
/// answers at once; the suggestion itself then ends as `cancelled`. Nothing
/// changes in the film. With no suggestion running there is nothing to stop.
#[tauri::command]
pub async fn pronounce_stop(app: tauri::AppHandle, running: tauri::State<'_, Suggesting>, path: String) -> StudioResult<bool> {
    let root = library_root(&app)?;
    let places = places(&app);
    let running = running.inner().clone();
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let key = dir.to_string_lossy().to_lowercase();
        let id = running.0.lock().ok().and_then(|map| map.get(&key).cloned());
        let Some(id) = id else { return Ok(false) };
        pronounce::stop(&tools::resolve(&places)?, &dir, &id).map(|()| true)
    })
    .await
}

/// Choose which brand kit dictionary the film uses (or none). Only the
/// project's or the shared brand kit's file can be chosen.
#[tauri::command]
pub async fn pronounce_select_dictionary(app: tauri::AppHandle, path: String, dictionary: Option<String>) -> StudioResult<()> {
    let _permit = ADMISSION.enter(work::EDIT)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        edit::select_dictionary(&tools::find(&places, "rw")?, &dir, &root, dictionary.as_deref())
    })
    .await
}

/// Clips in the film's recordings folder, newest first.
#[tauri::command]
pub async fn pronounce_clips(app: tauri::AppHandle, path: String) -> StudioResult<Vec<MediaRef>> {
    let root = library_root(&app)?;
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        Ok(pronounce::clips(&dir).iter().filter_map(|p| media::reference(p)).collect())
    })
    .await
}

/// "Choose a clip": the Windows file picker for an audio clip, copied into the
/// film's recordings folder (so it plays here and stays with the film). None when cancelled.
#[tauri::command]
pub async fn pronounce_clip_pick(app: tauri::AppHandle, path: String, word: String) -> StudioResult<Option<MediaRef>> {
    use tauri_plugin_dialog::DialogExt;
    let root = library_root(&app)?;
    let word = pronounce::check_word(&word)?;
    let dialog = app.dialog().clone();
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let picker = dialog.file().set_title(format!("A clip of how \"{word}\" should sound")).add_filter("Audio", &["wav", "m4a", "mp3", "aac", "flac", "ogg"]);
        let Some(chosen) = picker.blocking_pick_file() else { return Ok(None) };
        let src = chosen.into_path().map_err(|_| StudioError::refused("That file could not be opened."))?;
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("wav").to_ascii_lowercase();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let name = library::plain_name(&format!("{stamp} Pronunciation {word}.{ext}")).unwrap_or_else(|_| format!("{stamp} Pronunciation.{ext}"));
        let source = std::fs::File::open(&src).map_err(|e| StudioError::io("Opening the clip", &e))?;
        let to = import_clip(&dir.join("recordings"), &name, source)?;
        Ok(media::reference(&to))
    })
    .await
}

/// Copy a picked clip into a film's recordings folder (`rec`) as `name`.
/// Admitted once the picker has closed (an open picker never blocks an
/// install) and held by this worker until the clip is in place; the copy is
/// written to a temporary file in the same folder and renamed into place
/// only when complete, so an interruption never leaves a truncated clip
/// under its final name (Codex re-review of 5d25940, P2). An existing clip of
/// that name is never replaced.
pub(crate) fn import_clip(rec: &std::path::Path, name: &str, mut source: impl std::io::Read) -> StudioResult<PathBuf> {
    use std::io::Write;
    let _permit = ADMISSION.enter(work::CLIP)?;
    std::fs::create_dir_all(rec).map_err(|e| StudioError::io("Making the recordings folder", &e))?;
    // Not an audio name, so the recordings list never shows a part-copied clip.
    let mut part = tempfile::Builder::new()
        .prefix(".rw-clip-")
        .suffix(".partial")
        .tempfile_in(rec)
        .map_err(|e| StudioError::io("Copying the clip", &e))?;
    std::io::copy(&mut source, part.as_file_mut())
        .and_then(|_| part.as_file_mut().flush())
        .and_then(|_| part.as_file().sync_all())
        .map_err(|e| StudioError::io("Copying the clip", &e))?;
    let to = rec.join(name);
    part.persist_noclobber(&to).map_err(|e| StudioError::io("Copying the clip", &e.error))?;
    Ok(to)
}

/// Rank the spellings against the clip (rw-pronounce rank; about 8 s a spelling on the CPU).
#[tauri::command]
pub async fn pronounce_rank(app: tauri::AppHandle, path: String, word: String, clip: String, candidates: Vec<String>) -> StudioResult<Ranking> {
    let _permit = ADMISSION.enter(work::PRONOUNCE)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let clip = media::media_file(&root, std::path::Path::new(&clip))?;
        let tools = tools::resolve(&places)?;
        let exe = tools::pronounce(&places)?;
        pronounce::rank(&exe, &tools, &dir, &word, &clip, &candidates)
    })
    .await
}

/// Pick: save the spelling in the brand kit's dictionary with both clips.
#[tauri::command]
pub async fn pronounce_pick(app: tauri::AppHandle, path: String, written: String, spoken: String, reference: Option<String>, chosen: Option<String>) -> StudioResult<u64> {
    let _permit = ADMISSION.enter(work::PRONOUNCE)?;
    let root = library_root(&app)?;
    let places = places(&app);
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        let inside = |p: Option<String>| p.and_then(|p| media::media_file(&root, std::path::Path::new(&p)).ok());
        let exe = tools::pronounce(&places)?;
        pronounce::pick(&exe, &review::dictionary_path(&root, &dir), &written, &spoken, inside(reference).as_deref(), inside(chosen).as_deref())
    })
    .await
}

/* ------------------------------------------------------------ composer attachments */

/// The Windows file picker for attachments (several at once). Empty when cancelled.
#[tauri::command]
pub async fn attachments_pick(app: tauri::AppHandle) -> StudioResult<Vec<attach::Staged>> {
    use tauri_plugin_dialog::DialogExt;
    let dialog = app.dialog().clone();
    blocking(move || {
        let Some(chosen) = dialog.file().set_title("Attach files for the studio").blocking_pick_files() else { return Ok(Vec::new()) };
        chosen.into_iter().take(32).filter_map(|f| f.into_path().ok()).map(|p| attach::describe(&p)).collect()
    })
    .await
}

/// A dropped or pasted file, sent as raw bytes with its name in the
/// `x-rw-name` header (percent-encoded), kept in the app's inbox until sent.
#[tauri::command]
pub async fn attachment_stage(request: tauri::ipc::Request<'_>) -> StudioResult<attach::Staged> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(StudioError::refused("The file did not arrive."));
    };
    let name = request
        .headers()
        .get("x-rw-name")
        .and_then(|v| v.to_str().ok())
        .and_then(crate::percent_decode)
        .ok_or_else(|| StudioError::refused("The file has no name."))?;
    let bytes = bytes.clone();
    let inbox = attach::inbox().ok_or_else(|| StudioError::new("io", "Reelwright could not find its data folder", "Windows did not say where LOCALAPPDATA is.", "Restart Reelwright."))?;
    blocking(move || attach::stage(&inbox, &name, &bytes)).await
}

/// A limited Director message sent again (0.3.1): its files as the engine kept them in the
/// film's folder, checked against their content IDs and staged under their own names. A copy
/// that is gone or changed is refused, and nothing is sent.
#[tauri::command]
pub async fn attachments_restage(app: tauri::AppHandle, path: String, kept: Vec<attach::Kept>) -> StudioResult<Vec<attach::Staged>> {
    if kept.len() > 16 {
        return Err(StudioError::refused("A message takes up to 16 files."));
    }
    let root = library_root(&app)?;
    let inbox = attach::inbox().ok_or_else(|| StudioError::new("io", "Reelwright could not find its data folder", "Windows did not say where LOCALAPPDATA is.", "Restart Reelwright."))?;
    blocking(move || {
        let dir = intake::film_dir(&root, &path)?;
        attach::restage(&dir, &inbox, &kept)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_storage::{INSTALLING, UNCHECKED};
    use crate::update_testkit as kit;
    use std::sync::{
        Arc, mpsc,
        atomic::{AtomicBool, Ordering},
    };

    /// pp-recycle-stop (0.8.1): Keep it, pressed after the affirmative button has used up
    /// the token, still reaches the running batch: it sets the stop that batch checks
    /// between films. Keep it before the button forgets the confirmation, and a confirm
    /// that reaches the host after it moves nothing.
    #[test]
    fn keep_it_reaches_a_running_delete_after_its_token_is_used() {
        let mut recycles = Recycles::default();
        recycles.ask("a".into(), Vec::new());
        let Some(Begun::Run(_, run)) = recycles.begin("a") else { panic!("the confirmed delete did not begin") };
        assert!(recycles.asked.is_empty(), "the confirmation was not used up");
        assert!(!run.stop.load(Ordering::SeqCst));
        assert!(recycles.keep("a"), "Keep it did not find the running delete");
        assert!(run.stop.load(Ordering::SeqCst), "Keep it did not set the running batch's stop");
        assert!(recycles.begin("a").is_none(), "a used confirmation began a second batch");
        recycles.finish("a");
        assert!(!recycles.keep("a"), "a finished delete still counts as running");

        recycles.ask("b".into(), Vec::new());
        assert!(!recycles.keep("b"));
        assert!(recycles.asked.is_empty(), "Keep it left the confirmation pending");
        assert!(matches!(recycles.begin("b"), Some(Begun::Kept)), "a confirm after Keep it was not stopped");
    }

    /// tu-082-recycle-open-film (0.8.2): a running delete that reached the film open in the
    /// app waits for the app's word that it closed it. The word, from another thread (the
    /// library_recycle_closed command), ends the wait; without it the wait gives up at its
    /// limit. A word for a delete that isn't running finds nothing.
    #[test]
    fn a_running_delete_waits_for_the_app_to_close_its_film() {
        let recycles = std::sync::Mutex::new(Recycles::default());
        recycles.lock().unwrap().ask("a".into(), Vec::new());
        let Some(Begun::Run(_, run)) = recycles.lock().unwrap().begin("a") else { panic!("the confirmed delete did not begin") };
        let started = std::time::Instant::now();
        assert!(!run.wait_closed(std::time::Duration::from_millis(200)), "the wait ended with no word from the app");
        assert!(started.elapsed() >= std::time::Duration::from_millis(200));
        let waited = std::thread::scope(|s| {
            let waiting = s.spawn(|| {
                let started = std::time::Instant::now();
                (run.wait_closed(std::time::Duration::from_secs(10)), started.elapsed())
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(recycles.lock().unwrap().closed("a"), "the app's word didn't find the running delete");
            waiting.join().unwrap()
        });
        assert!(waited.0, "the app's word didn't end the wait");
        assert!(waited.1 < std::time::Duration::from_secs(5), "the wait went on {:?} after the word", waited.1);
        recycles.lock().unwrap().finish("a");
        assert!(!recycles.lock().unwrap().closed("a"), "a finished delete still took the word");
        assert!(!recycles.lock().unwrap().closed("never"));

        // Keep the rest while the delete waits for the app's word ends the wait at once, with no word.
        recycles.lock().unwrap().ask("b".into(), Vec::new());
        let Some(Begun::Run(_, run)) = recycles.lock().unwrap().begin("b") else { panic!("the second delete did not begin") };
        let waited = std::thread::scope(|s| {
            let waiting = s.spawn(|| {
                let started = std::time::Instant::now();
                (run.wait_closed(std::time::Duration::from_secs(10)), started.elapsed())
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(recycles.lock().unwrap().keep("b"), "Keep the rest didn't find the running delete");
            waiting.join().unwrap()
        });
        assert!(!waited.0, "Keep the rest was taken for the app's word");
        assert!(waited.1 < std::time::Duration::from_secs(5), "the wait went on {:?} after Keep the rest", waited.1);
        assert!(run.stop.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// Codex review of d79eaca (P1): Library file work takes a permit before it
    /// starts and its worker holds it until the work has finished. While an
    /// update holds admission the work is refused and never runs; while the
    /// work runs, an install is refused and names it; admission that cannot be
    /// checked refuses the work too.
    #[test]
    fn library_file_work_holds_admission_until_its_worker_finishes() {
        use tauri::async_runtime::block_on;
        let _serial = kit::serial();
        let dir = tempfile::tempdir().unwrap();
        kit::set_root(Some(dir.path().to_path_buf()));

        let hold = ADMISSION.close(Vec::new).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let refused = block_on(admitted(work::LIBRARY, move || {
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }));
        drop(hold);
        assert!(matches!(&refused, Err(e) if e.title == INSTALLING), "{:?}", refused.err().map(|e| e.title));
        assert!(!ran.load(Ordering::SeqCst), "refused work never ran");

        let (started, began) = mpsc::channel();
        let (finish, finished) = mpsc::channel::<()>();
        let job = std::thread::spawn(move || {
            block_on(admitted(work::LIBRARY, move || {
                started.send(()).unwrap();
                finished.recv().unwrap();
                Ok(7)
            }))
        });
        began.recv().unwrap();
        let refused = ADMISSION.close(Vec::new).err().unwrap();
        assert!(refused.contains(work::LIBRARY), "{refused}");
        finish.send(()).unwrap();
        assert_eq!(job.join().unwrap().unwrap(), 7);
        drop(ADMISSION.close(Vec::new).unwrap());

        kit::set_root(None);
        let unchecked = block_on(admitted(work::EXPORT, || Ok(())));
        assert!(matches!(&unchecked, Err(e) if e.title == UNCHECKED));
        kit::clear();
    }

    /// Codex re-review of 5d25940 (P2): a picked pronunciation clip is copied
    /// only under an admission permit taken after the picker has closed and
    /// held through the copy (an install is refused meanwhile, naming it),
    /// through a temporary file renamed into place when complete: refused
    /// work writes nothing, a copy that fails part-way leaves nothing under
    /// any clip name, and an existing clip is never replaced.
    #[test]
    fn a_picked_clip_is_admitted_and_never_left_truncated() {
        let _serial = kit::serial();
        let dir = tempfile::tempdir().unwrap();
        kit::set_root(Some(dir.path().join("updates")));
        std::fs::create_dir_all(dir.path().join("updates")).unwrap();
        let film = dir.path().join("Film");
        let rec = film.join("recordings");
        let listed = |rec: &std::path::Path| -> Vec<String> {
            std::fs::read_dir(rec).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
        };

        // Refused while an update holds admission: nothing is written.
        let hold = ADMISSION.close(Vec::new).unwrap();
        let refused = import_clip(&rec, "1 Pronunciation Worcestershire.wav", &b"RIFF"[..]);
        drop(hold);
        assert!(matches!(&refused, Err(e) if e.title == INSTALLING), "{:?}", refused.err().map(|e| e.title));
        assert!(listed(&rec).is_empty());

        // Admitted: the permit is held while the bytes are copied.
        struct Watched(std::io::Cursor<Vec<u8>>, Option<String>);
        impl std::io::Read for Watched {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.1.is_none() {
                    self.1 = Some(ADMISSION.close(Vec::new).err().unwrap_or_default());
                }
                self.0.read(buf)
            }
        }
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut watched = Watched(std::io::Cursor::new(bytes.clone()), None);
        let to = import_clip(&rec, "1 Pronunciation Worcestershire.wav", &mut watched).unwrap();
        assert!(watched.1.as_deref().unwrap().contains(work::CLIP), "an install during the copy names it: {:?}", watched.1);
        assert_eq!(std::fs::read(&to).unwrap(), bytes);
        assert_eq!(listed(&rec), ["1 Pronunciation Worcestershire.wav"], "no part-copied file is left");
        assert_eq!(pronounce::clips(&film), [to.clone()]);
        drop(ADMISSION.close(Vec::new).unwrap());

        // A copy that fails part-way leaves no clip, under its name or any other.
        struct Broken(usize);
        impl std::io::Read for Broken {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("the source went away"));
                }
                self.0 -= 1;
                buf[..4].copy_from_slice(b"RIFF");
                Ok(4)
            }
        }
        assert!(import_clip(&rec, "2 Pronunciation Worcestershire.wav", Broken(3)).is_err());
        assert_eq!(listed(&rec), ["1 Pronunciation Worcestershire.wav"]);
        // An existing clip of that name is never replaced.
        assert!(import_clip(&rec, "1 Pronunciation Worcestershire.wav", &b"other"[..]).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), bytes);
        assert_eq!(listed(&rec), ["1 Pronunciation Worcestershire.wav"]);

        // The command takes the permit only once the picker has returned (in import_clip).
        let studio = include_str!("studio.rs");
        let body = command(studio, "pronounce_clip_pick");
        let body = &body[..body.find("pub(crate) fn import_clip").unwrap()];
        assert!(body.find("blocking_pick_file").unwrap() < body.find("import_clip(").unwrap());
        assert!(!body.contains("std::fs::copy"), "no direct copy to the final path");
        kit::clear();
    }

    /// The body of command `name` in `source`, up to the next command.
    fn command<'a>(source: &'a str, name: &str) -> &'a str {
        let start = source.find(&format!("pub async fn {name}(")).unwrap_or_else(|| panic!("{name} exists"));
        let rest = &source[start..];
        let end = rest.find("#[tauri::command]").unwrap_or(rest.len());
        &rest[..end]
    }

    /// Every command that changes files in the Library or a film's folder on a
    /// worker thread is admitted (the review named batch Move, Archive, the
    /// Recycle Bin and manual export; the rest of the family is covered too).
    #[test]
    fn every_library_and_export_file_command_is_admitted() {
        let studio = include_str!("studio.rs");
        let slice4 = include_str!("slice4.rs");
        let admitted = |body: &str| body.contains("admitted(work::") || body.contains("ADMISSION.enter(work::");
        for name in [
            "library_new_film",
            "library_new_project",
            "library_rename_project",
            "library_recycle_project",
            "library_add_folder",
            "film_brief_set",
            "note_add",
            "note_set",
            "library_duplicate",
            "library_rename",
            "library_move",
            "library_gather",
            "library_archive",
            "library_recycle_confirmed",
        ] {
            assert!(admitted(command(studio, name)), "{name} is not admitted");
        }
        for name in ["publish_export", "record_trim", "record_label", "record_route", "publish_reconcile"] {
            assert!(admitted(command(slice4, name)), "{name} is not admitted");
        }
        // Codex re-review of 5d25940 (P2): publish reconcile's worker holds its
        // permit around the whole record change (the vault seal, then the commit).
        assert!(command(slice4, "publish_reconcile").contains("admitted(work::PUBLISH_RECORD, move || desk.reconcile("));
        // The Recycle Bin batch's worker holds the permit, taken before the confirmation is used up.
        let recycle = command(studio, "library_recycle_confirmed");
        assert!(recycle.find("ADMISSION.enter").unwrap() < recycle.find("pending.0.lock()").unwrap());
        assert!(recycle.contains("let _permit = permit;"));
    }
}
