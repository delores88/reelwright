//! The Library: projects and films as plain folders (BRIEF item 6).
//!
//! ```text
//! Documents\Reelwright\            the root; created when missing
//!   <Project>\                     a project: any folder that is not itself a film
//!     project.json                 optional: {"name", "color", "archived"}
//!     <Film>\                      a film: one project folder of docs/SLICE.md
//!   <Film>\                        a film in no project: a top-level folder with a film marker,
//!                                  left by an older version or Explorer; moved into a project
//!                                  at the next start (library_ops::gather)
//! ```
//!
//! A top-level folder is a film when it holds one of [`FILM_MARKERS`];
//! otherwise it is a project and each marked child folder is a film. Since 0.9.2 the app
//! makes every film inside a project. The SQLite index is
//! rebuilt from the folders, including explicitly registered external films.
//!
//! [`inside`] accepts folders under the Library root and indexed, explicitly
//! registered external films. [`plain_name`] validates new folder names.

pub use crate::library_ops::{
    FilmChange, library_archive, library_duplicate, library_make_short, library_make_short_cut, library_move,
    library_recents, library_recycle, library_recycle_confirmed, library_prepare_recycle, RecycleConfirmation,
    library_rename, library_restore, library_search, library_move_selected, library_rename_selected,
    library_archive_selected, library_restore_selected, library_recycle_empty_project, library_gather, library_move_into_own_project, Gathered, GatheredFilm, KeptFilm, library_recycle_batch_confirmed, library_recycle_batch_confirmed_each, RecycleBatchFailure, RecycleBatchPhase, recycle_kept_words, recycle_not_closed_words, recycle_stopped_words,
};
pub use studio_library::Filter as SearchFilter;

use crate::{Result, StudioError};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Files that make a top-level folder a film rather than a project.
pub use studio_library::FILM_MARKERS;
/// JSON files read for display are small; anything larger is ignored.
const JSON_LIMIT: u64 = 4 * 1024 * 1024;
/// A size walk stops counting after this many entries, so a huge folder cannot stall the scan.
const WALK_LIMIT: usize = 200_000;

#[derive(Debug, Clone, Serialize)]
pub struct Library {
    /// The root folder, as Explorer shows it.
    pub root: String,
    /// True when this scan created the root because it was missing.
    pub created: bool,
    pub projects: Vec<Project>,
    /// Every film, most recently edited first.
    pub films: Vec<Film>,
    /// Films put back from the Recycle Bin that the Library could not return
    /// to their place: their old folder name is now taken, or the move back
    /// failed. Each is kept beside it, under the name shown here, until a
    /// refresh can move it.
    pub restore_conflicts: Vec<RestoreConflict>,
}

/// A film Explorer restored from the Recycle Bin that is not back in its place
/// yet (studio_library's `restore_conflicts`). Nothing is replaced.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RestoreConflict {
    pub selection_id: String,
    /// The film's folder name.
    pub name: String,
    /// Where it was, and where the other folder now is.
    pub original: String,
    /// Where the restored film is kept for now.
    pub restored: String,
    /// `original_name_occupied`: another folder has its old name.
    /// `not_moved_back`: its old name is free, but moving it back failed.
    pub reason: String,
}

impl From<studio_library::RestoreConflict> for RestoreConflict {
    fn from(row: studio_library::RestoreConflict) -> Self {
        Self {
            selection_id: row.selection_id,
            name: row.original.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            original: display(&row.original),
            restored: display(&row.restored),
            reason: row.reason.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    /// The folder name; stable while the folder is not renamed.
    pub id: String,
    /// Captured Windows directory identity for a selected Move destination.
    pub selection_id: String,
    pub name: String,
    /// One of the six reel colours, `c1` to `c6`, when project.json names one.
    pub color: Option<String>,
    pub archived: bool,
    pub path: String,
}

/// How far a film has got, read from which files exist (docs/SLICE.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No script yet.
    Writing,
    /// `script.json` exists.
    Script,
    /// `voice/timeline.json` exists.
    Voiced,
    /// At least one scene video in `render/`.
    Rendered,
    /// `out/film.mp4` exists.
    Made,
}

#[derive(Debug, Clone, Serialize)]
pub struct Film {
    /// `<Project>/<Film>` or `<Film>`, with forward slashes.
    pub id: String,
    /// Native volume and folder identity captured at selection time.
    pub selection_id: String,
    pub name: String,
    /// The project's id, or none for a film kept at the top level.
    pub project: Option<String>,
    pub path: String,
    pub status: Status,
    /// The narrated length, once the film is voiced.
    pub seconds: Option<f64>,
    pub scenes: u32,
    /// Last change to the folder or anything directly in it, in Unix milliseconds.
    pub edited_ms: u64,
    /// Archived by the Library's Archive (the film's own flag; its project may be archived too).
    #[serde(default)]
    pub archived: bool,
    /// The film waits on the user (a review stop or a question), as the index reads it.
    #[serde(default)]
    pub needs_you: bool,
    /// Personal feed links from this film's confirmed LinkedIn publication receipts.
    pub linkedin_posts: Vec<String>,
    /// Permalinks from this film's confirmed Instagram publication receipts.
    pub instagram_posts: Vec<String>,
    /// The film's shape, as film.json says it (`16:9` unless it says otherwise).
    pub aspect_ratio: String,
    /// The film's review (0.9.2): `approved`, `changes`, or none (film.json `approval`).
    pub approval: Option<String>,
    /// What needs changing, with `changes` (film.json `approval_note`).
    pub approval_note: Option<String>,
    /// When the film was reviewed, in milliseconds since 1970 (film.json `approval_log`): a preview
    /// made after it is one the review didn't see.
    pub approval_ms: Option<u64>,
    /// A Short made from another film: that film's `selection_id` (film.json `short.source_film_id`).
    pub short_of: Option<String>,
    /// Clips and pictures on the video tracks of the film's edit (`edit/timeline.json`); none when
    /// the film has no edit. The Library's card says "Edit" for a film cut by hand, not "Writing".
    pub edit_clips: Option<u32>,
    /// Videos Export video made from the film's edit: the `timeline-N` files in its `out` folder.
    /// A chat-made film's own clips are in `out` too, and are not counted.
    pub exports: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Media {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Sizes {
    /// `render/`, `out/` and `exports/`.
    pub renders: u64,
    pub voice: u64,
    pub recordings: u64,
    pub other: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FilmDetails {
    pub path: String,
    /// Finished films in `out/`.
    pub cuts: Vec<Media>,
    /// Other versions in `exports/`.
    pub exports: Vec<Media>,
    /// Clips in `recordings/`.
    pub recordings: Vec<Media>,
    pub size: Sizes,
}

/// Create the root when it is missing. Returns true when it was created.
pub fn ensure_root(root: &Path) -> Result<bool> {
    if root.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(root).map_err(|e| StudioError::io("Creating the Library folder", &e))?;
    Ok(true)
}

/// Read every project and film under the root.
pub fn scan(root: &Path) -> Result<Library> {
    let created = ensure_root(root)?;
    let mut index = index_for(root)?;
    scan_index(root, created, &mut index)
}

pub(crate) fn scan_index(root: &Path, created: bool, index: &mut studio_library::Library) -> Result<Library> {
    let report = index
        .scan_report()
        .map_err(|_| StudioError::refused("Could not refresh the local film index."))?;
    let source = index
        .projects()
        .map_err(|_| StudioError::refused("Could not read indexed projects."))?;
    let canonical_root =
        fs::canonicalize(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    let ids: std::collections::BTreeMap<_, _> = source
        .iter()
        .map(|p| (p.id.clone(), legacy_id(&canonical_root, &p.path, &p.id)))
        .collect();
    let projects = source
        .into_iter()
        .map(|p| Project {
            id: ids[&p.id].clone(),
            selection_id: p.id,
            name: p.name,
            color: p.color_tag,
            archived: p.archived,
            path: display(&p.path),
        })
        .collect();
    let mut films = Vec::new();
    for view in ["all", "archived"] {
        let filter = studio_library::Filter {
            view: Some(view.into()),
            ..Default::default()
        };
        for f in index
            .films(&filter)
            .map_err(|_| StudioError::refused("Could not read indexed films."))?
        {
            let (edit_clips, exports) = edit_state(&f.path);
            let status = match f.phase.as_str() {
                "made" => Status::Made,
                "rendered" => Status::Rendered,
                "voiced" => Status::Voiced,
                "script" => Status::Script,
                _ => Status::Writing,
            };
            let (aspect_ratio, approval, approval_note, approval_ms, short_of) = own_values(&f.path);
            films.push(Film {
                aspect_ratio,
                approval,
                approval_note,
                approval_ms,
                short_of,
                id: legacy_id(&canonical_root, &f.path, &f.id),
                selection_id: f.id,
                project: f.project_id.as_ref().and_then(|id| ids.get(id)).cloned(),
                name: f.name,
                path: display(&f.path),
                status,
                seconds: f.duration_seconds,
                scenes: f.scenes.try_into().unwrap_or(u32::MAX),
                edited_ms: f.edited_ms,
                archived: f.archived,
                needs_you: f.needs_you,
                linkedin_posts: f.published.iter()
                    .filter(|r| r["platform"] == "linkedin")
                    .filter_map(|r| rw_publish::linkedin_post_url(r["post_id"].as_str()?))
                    .collect(),
                instagram_posts: f.published.iter()
                    .filter(|r| r["platform"] == "instagram")
                    .filter_map(|r| rw_publish::instagram_post_url(r["url"].as_str()?))
                    .collect(),
                edit_clips,
                exports,
            });
        }
    }
    films.sort_by(|a, b| {
        b.edited_ms
            .cmp(&a.edited_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(Library {
        root: display(root),
        created,
        projects,
        films,
        restore_conflicts: report.restore_conflicts.into_iter().map(Into::into).collect(),
    })
}

/// Native index for advanced queries, registered folders and folder operations.
pub fn index_for(root: &Path) -> Result<studio_library::Library> {
    studio_library::Library::for_root(root)
        .map_err(|_| StudioError::refused("Could not open the local film index."))
}
fn legacy_id(root: &Path, dir: &Path, native_id: &str) -> String {
    fs::canonicalize(dir)
        .ok()
        .and_then(|p| {
            p.strip_prefix(root)
                .ok()
                .map(|v| v.to_string_lossy().replace('\\', "/"))
        })
        .unwrap_or_else(|| format!("@{native_id}"))
}

/// Cuts, exports, recordings and size on disk for one film.
pub fn details(root: &Path, film: &str) -> Result<FilmDetails> {
    let dir = inside(root, Path::new(film))?;
    let mut size = Sizes::default();
    for entry in fs::read_dir(&dir).map_err(|e| StudioError::io("Reading the film's folder", &e))?.flatten() {
        let path = entry.path();
        let bytes = walk_size(&path);
        match file_name(&path).to_ascii_lowercase().as_str() {
            "render" | "out" | "exports" => size.renders += bytes,
            "voice" => size.voice += bytes,
            "recordings" => size.recordings += bytes,
            _ => size.other += bytes,
        }
    }
    size.total = size.renders + size.voice + size.recordings + size.other;
    // The subtitle files a captioned make writes beside the film (out\captions.srt and .vtt).
    let mut exports = media(&dir.join("exports"), &["mp4", "mov", "mkv"]);
    exports.extend(media(&dir.join("out"), &["srt", "vtt"]).into_iter().filter(|m| m.name == "captions").map(|mut m| {
        m.name = if m.path.to_ascii_lowercase().ends_with(".vtt") { "Subtitles (VTT)" } else { "Subtitles (SRT)" }.into();
        m
    }));
    Ok(FilmDetails {
        path: display(&dir),
        cuts: media(&dir.join("out"), &["mp4", "mov", "mkv"]),
        exports,
        recordings: media(&dir.join("recordings"), &["wav"]),
        size,
    })
}

/// Make a new, empty film folder with a `brief.md` in a project: `project`, or with none, a
/// project named after the film.
pub fn new_film(root: &Path, project: Option<&str>, name: &str) -> Result<Film> {
    new_film_with_brief(root, project, name, None)
}

/// Make a new film folder whose `brief.md` holds what the film is for, in `project`, or with
/// none, in a project named after the film (made when the Library has none by that name).
pub fn new_film_with_brief(root: &Path, project: Option<&str>, name: &str, brief: Option<&str>) -> Result<Film> {
    new_film_into(root, project, None, name, brief)
}

/// Make a new film in a project (0.9.2: every film is in one). `project` is an existing
/// project; without it the film goes into the project called `new_project`, or, with neither,
/// into one named after the film. That project is made when the Library has none by that name,
/// and taken away again, empty, when the film can't be made.
pub fn new_film_into(root: &Path, project: Option<&str>, new_project: Option<&str>, name: &str, brief: Option<&str>) -> Result<Film> {
    let name = plain_name(name)?;
    let (project, made) = match project.filter(|p| !p.trim().is_empty()) {
        Some(project) => (plain_name(project)?, false),
        None => ensure_project(root, new_project.filter(|p| !p.trim().is_empty()).unwrap_or(&name))?,
    };
    let film = make_film(root, &project, &name, brief);
    if film.is_err() && made {
        remove_empty_project(&root.join(&project));
    }
    film
}

/// The project called `name`: the one that shows that name (a renamed project keeps its folder, so
/// the folder may be called something else), made when the Library has none (with its
/// `project.json`). When a film or a file already has that name at the top of the Library, the
/// next free `name 2`, `name 3`... When the folder of that name is a project that now shows
/// another name, the new project still shows `name`, in the next free folder. Returns the
/// project's folder name and whether this call made it.
pub fn ensure_project(root: &Path, name: &str) -> Result<(String, bool)> {
    let base = plain_name(name)?;
    ensure_root(root)?;
    for n in 1..=100 {
        let shown = if n == 1 { base.clone() } else { plain_name(&format!("{base} {n}"))? };
        if let Some(folder) = project_showing(root, &shown, None) {
            return Ok((folder, false));
        }
        let dir = root.join(&shown);
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match new_project_named(root, &shown, &shown) {
                Ok(_) => return Ok((shown, true)),
                // Made by someone else a moment ago: look at it again.
                Err(_) if dir.exists() => continue,
                Err(e) => return Err(e),
            },
            // A project renamed away from this name: no project shows it now.
            Ok(meta) if is_project_folder(&dir, &meta) => {
                let folder = free_folder(root, &shown)?;
                new_project_named(root, &folder, &shown)?;
                return Ok((folder, true));
            }
            Ok(_) => continue,
            Err(e) => return Err(StudioError::io(&format!("Looking at \"{shown}\" in the Library"), &e)),
        }
    }
    Err(StudioError::refused(format!("There are too many folders called \"{base}\" in the Library already.")))
}

/// The name a project shows: its `project.json`'s name, else its folder's (as the Library lists it).
fn shown_name(dir: &Path) -> String {
    fs::read(dir.join("project.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["name"].as_str().map(|n| n.trim().to_owned()))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| file_name(dir))
}

/// The folder name of the project at the top of the Library that shows `name`, in any letter case
/// (not the project in the folder `but`). With more than one, the one whose folder has the name.
pub(crate) fn project_showing(root: &Path, name: &str, but: Option<&Path>) -> Option<String> {
    let want = name.trim().to_lowercase();
    let but = but.map(|b| file_name(b).to_lowercase());
    let mut found: Vec<String> = fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let folder = file_name(&dir);
            let listed = but.as_deref() != Some(folder.to_lowercase().as_str()) && fs::symlink_metadata(&dir).is_ok_and(|m| is_project_folder(&dir, &m));
            (listed && shown_name(&dir).to_lowercase() == want).then_some(folder)
        })
        .collect();
    found.sort_by_key(|f| (f.to_lowercase() != want, f.to_lowercase()));
    found.into_iter().next()
}

/// A folder name nothing at the top of the Library has yet, for a project shown as `name` whose
/// own name is taken by a folder: `name 2`, `name 3`...
pub(crate) fn free_folder(root: &Path, name: &str) -> Result<String> {
    for n in 2..=100 {
        let folder = plain_name(&format!("{name} {n}"))?;
        if matches!(fs::symlink_metadata(root.join(&folder)), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(folder);
        }
    }
    Err(StudioError::refused(format!("There are too many folders called \"{name}\" in the Library already.")))
}

/// A plain folder at the top of the Library that is not a film (studio_library reads it as a project).
pub(crate) fn is_project_folder(dir: &Path, meta: &fs::Metadata) -> bool {
    meta.is_dir() && !meta.file_type().is_symlink() && !is_film(dir) && !file_name(dir).starts_with('.')
}

/// Take away a project this app made a moment ago, only while it holds nothing but its own
/// `project.json` and the empty anchor a move into it leaves (`remove_dir` never removes contents).
pub(crate) fn remove_empty_project(dir: &Path) {
    const OWN: [&str; 2] = ["project.json", "!directory-anchor"];
    let only_ours = fs::read_dir(dir).is_ok_and(|entries| entries.flatten().all(|e| OWN.iter().any(|n| e.file_name().eq_ignore_ascii_case(n))));
    if only_ours {
        for name in OWN {
            let _ = fs::remove_file(dir.join(name));
        }
        let _ = fs::remove_dir(dir);
    }
}

fn make_film(root: &Path, project: &str, name: &str, brief: Option<&str>) -> Result<Film> {
    let name = name.to_owned();
    ensure_root(root)?;
    let lib = crate::pin::dir(root).map_err(|e| StudioError::io("Opening the Library", &e))?;
    let (parent, id, project_id) = {
        let project = plain_name(project)?;
        let parent = crate::pin::child_dir(&lib, project.as_ref()).map_err(|e| StudioError::io("Opening the project", &e))?;
        if is_film(parent.path()) {
            return Err(StudioError::refused(format!("There is no project called \"{project}\".")));
        }
        (parent, format!("{project}/{name}"), Some(project))
    };
    let dir = parent.path().join(&name);
    fs::create_dir(&dir).map_err(|e| StudioError::io(&format!("Making the folder for \"{name}\""), &e))?;
    let held = crate::pin::child_dir(&parent,name.as_ref()).map_err(|e| StudioError::io("Opening the new film", &e))?;
    let text = match brief.map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) => format!("{b}\n"),
        None => format!("# {name}\n"),
    };
    let setup = || {
        use std::io::Write;
        let mut file=fs::File::create_new(held.path().join("brief.md")).map_err(|e| StudioError::io("Creating the film brief",&e))?;
        file.write_all(text.as_bytes()).map_err(|e| StudioError::io("Writing the film brief",&e))?;
        prepare_creative_folder(held.path())
    };
    if let Err(error)=setup() {
        drop(held);
        let _ = fs::remove_dir_all(&dir);
        return Err(error);
    }
    let selection_id = studio_library::windows_ops::folder_id(&dir)
        .map_err(|_| StudioError::refused("Could not identify the new film."))?;
    Ok(read_film(&dir, id, selection_id, project_id))
}

pub(crate) fn prepare_creative_folder(dir: &Path) -> Result<()> {
    rw_core::creative_files::prepare(dir)
        .map_err(|e| StudioError::refused(format!("Could not prepare assets, work and output in this film: {e}")))
}

/// Make a new project with its `project.json`. A name another project already shows is refused:
/// two projects never show the same name. Its folder has the name too, unless that folder is a
/// project renamed to something else (Rename keeps the folder): then the next free folder.
pub fn new_project(root: &Path, name: &str, color: Option<&str>) -> Result<Project> {
    let name = plain_name(name)?;
    ensure_root(root)?;
    if project_showing(root, &name, None).is_some() {
        return Err(name_taken(&name));
    }
    let dir = root.join(&name);
    let renamed_away = fs::symlink_metadata(&dir).is_ok_and(|m| is_project_folder(&dir, &m));
    let folder = if renamed_away { free_folder(root, &name)? } else { name.clone() };
    make_project(root, &folder, &name, color)
}

/// What Rename project and New project… say for a name another project already shows.
fn name_taken(name: &str) -> StudioError {
    StudioError::refused(format!("Another project is already called \"{name}\". Choose another name."))
}

/// The project folder `folder` with its `project.json`, shown as `name`. Never over anything there.
fn make_project(root: &Path, folder: &str, name: &str, color: Option<&str>) -> Result<Project> {
    let folder = plain_name(folder)?;
    let color = color.filter(|c| matches!(*c, "c1" | "c2" | "c3" | "c4" | "c5" | "c6"));
    ensure_root(root)?;
    let dir = root.join(&folder);
    fs::create_dir(&dir).map_err(|e| StudioError::io(&format!("Making the project \"{folder}\""), &e))?;
    let meta = serde_json::json!({ "name": name, "color": color, "archived": false });
    if let Err(e) = fs::write(dir.join("project.json"), serde_json::to_vec_pretty(&meta).unwrap_or_default()) {
        remove_empty_project(&dir);
        return Err(StudioError::io(&format!("Saving the project's name for \"{name}\""), &e));
    }
    let selection_id = studio_library::windows_ops::folder_id(&dir)
        .map_err(|e| StudioError::refused(format!("Could not identify the new project: {e}")))?;
    Ok(Project { id: folder, selection_id, name: name.to_owned(), color: color.map(str::to_owned), archived: false, path: display(&dir) })
}

/// The project folder `id` at the top of the Library, checked to be the folder the Library showed
/// (`selection_id`, its Windows identity) and a project, not a film.
pub(crate) fn project_dir(root: &Path, id: &str, selection_id: &str) -> Result<PathBuf> {
    let folder = plain_name(id)?;
    let dir = root.join(&folder);
    let gone = || StudioError::refused(format!("The project \"{folder}\" changed. Refresh the Library."));
    let meta = fs::symlink_metadata(&dir).map_err(|_| gone())?;
    if !is_project_folder(&dir, &meta) {
        return Err(gone());
    }
    if studio_library::windows_ops::folder_id(&dir).ok().as_deref() != Some(selection_id) {
        return Err(gone());
    }
    Ok(dir)
}

/// Rename a project (0.9.2): the name the app shows, kept in its `project.json`. Its folder keeps
/// its name, so its films, their chats and what the window keeps by a film's path stay as they are.
pub fn rename_project(root: &Path, id: &str, selection_id: &str, name: &str) -> Result<String> {
    let name = plain_name(name)?;
    let dir = project_dir(root, id, selection_id)?;
    if project_showing(root, &name, Some(&dir)).is_some() {
        return Err(name_taken(&name));
    }
    let file = dir.join("project.json");
    let mut meta = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object).unwrap_or_else(|| serde_json::json!({})),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => return Err(StudioError::io(&format!("Renaming the project to \"{name}\""), &e)),
    };
    meta["name"] = Value::String(name.clone());
    fs::write(&file, serde_json::to_vec_pretty(&meta).unwrap_or_default()).map_err(|e| StudioError::io(&format!("Renaming the project to \"{name}\""), &e))?;
    Ok(name)
}

/// What a project holds besides its own `project.json` and the empty anchor a move leaves: the
/// films in it, and anything else (files or folders put there in Explorer).
pub fn project_contents(dir: &Path) -> Result<(Vec<String>, Vec<String>)> {
    const OWN: [&str; 2] = ["project.json", "!directory-anchor"];
    let entries = fs::read_dir(dir).map_err(|e| StudioError::io("Reading the project's folder", &e))?;
    let (mut films, mut other) = (Vec::new(), Vec::new());
    for e in entries {
        let e = e.map_err(|e| StudioError::io("Reading the project's folder", &e))?;
        let name = e.file_name().to_string_lossy().into_owned();
        // Only the app's own files: a folder of that name (it may hold anything) counts as something else.
        if OWN.iter().any(|n| name.eq_ignore_ascii_case(n)) && fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file()) {
            continue;
        }
        if is_film(&e.path()) { films.push(name) } else { other.push(name) }
    }
    films.sort();
    other.sort();
    Ok((films, other))
}

/// A project the app makes for a film (0.9.2): folder `folder`, shown as `name`, in one of the
/// six reel colours picked from the name, so the same name always gets the same colour.
pub(crate) fn new_project_named(root: &Path, folder: &str, name: &str) -> Result<Project> {
    let colors = ["c1", "c2", "c3", "c4", "c5", "c6"];
    let color = colors[name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize)) % colors.len()];
    make_project(root, folder, name, Some(color))
}

/// Resolve a path the interface sent (absolute, or relative to the root) and
/// accept a folder inside the root or an indexed external film with a matching native identity.
pub fn inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let root =
        fs::canonicalize(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    let registered = |id: &str| -> Result<PathBuf> {
        let f = index_for(&root)?
            .details(id)
            .map_err(|_| StudioError::refused("Unknown registered film."))?;
        if studio_library::windows_ops::folder_id(&f.path)
            .ok()
            .as_deref()
            != Some(id)
        {
            return Err(StudioError::refused("The film moved. Refresh the Library."));
        }
        Ok(f.path)
    };
    if let Some(id) = path
        .to_str()
        .and_then(|s| s.strip_prefix('@'))
        .filter(|s| s.len() == 49 && !s.contains(['/', '\\']))
    {
        return registered(id);
    }
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let real = fs::canonicalize(&joined)
        .map_err(|_| StudioError::refused("That folder is not in the Library any more."))?;
    if real == root || !real.is_dir() {
        return Err(StudioError::refused("Choose a film from the Library."));
    }
    if !real.starts_with(&root) {
        if !path.is_absolute() {
            return Err(StudioError::refused(
                "Choose a registered film from the Library.",
            ));
        }
        let id = studio_library::windows_ops::folder_id(path)
            .map_err(|_| StudioError::refused("Unknown film folder."))?;
        return registered(&id);
    }
    Ok(real)
}

/// One plain folder name: no separators, no characters Windows refuses, no
/// device names, not `.` or `..`.
pub fn plain_name(name: &str) -> Result<String> {
    let name = name.trim();
    let bad = |why: &str| StudioError::refused(format!("\"{name}\" cannot be a folder name: {why}."));
    if name.is_empty() {
        return Err(bad("it is empty"));
    }
    if name.chars().count() > 120 {
        return Err(bad("it is longer than 120 characters"));
    }
    if name == "." || name == ".." || name.ends_with('.') {
        return Err(bad("it ends with a dot"));
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')) {
        return Err(bad("it has one of < > : \" / \\ | ? *"));
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if device {
        return Err(bad("Windows keeps that name for a device"));
    }
    Ok(name.to_owned())
}

fn is_film(dir: &Path) -> bool {
    studio_library::is_film(dir)
}

/// The film's own values the Library shows (0.9.2), from its film.json: its shape, its review and
/// note, and the film a Short was made from.
fn own_values(dir: &Path) -> (String, Option<String>, Option<String>, Option<u64>, Option<String>) {
    let meta = crate::film02::metadata(dir);
    let (approval, note) = crate::film02::approval_of(&meta);
    (
        crate::film02::format_of(&meta).aspect_ratio.to_owned(),
        (!approval.is_empty()).then_some(approval),
        (!note.is_empty()).then_some(note),
        Some(crate::film02::approval_ms_of(&meta)).filter(|ms| *ms > 0),
        meta.pointer("/short/source_film_id").and_then(Value::as_str).map(str::to_owned),
    )
}

fn read_film(dir: &Path, id: String, selection_id: String, project: Option<String>) -> Film {
    let script = read_json(&dir.join("script.json"));
    let timeline = read_json(&dir.join("voice").join("timeline.json"));
    let has_video = |sub: &str| {
        fs::read_dir(dir.join(sub))
            .map(|entries| entries.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4"))))
            .unwrap_or(false)
    };
    let status = if dir.join("out").join("film.mp4").is_file() {
        Status::Made
    } else if has_video("render") {
        Status::Rendered
    } else if timeline.is_some() {
        Status::Voiced
    } else if script.is_some() {
        Status::Script
    } else {
        Status::Writing
    };
    let scenes = script.as_ref().and_then(|s| s.get("scenes")).and_then(Value::as_array).map_or(0, |a| a.len() as u32);
    let seconds = timeline.as_ref().and_then(|t| t.get("duration")).and_then(Value::as_f64).filter(|s| s.is_finite() && *s >= 0.0);
    let mut edited_ms = modified_ms(dir);
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            edited_ms = edited_ms.max(modified_ms(&entry.path()));
        }
    }
    let (aspect_ratio, approval, approval_note, approval_ms, short_of) = own_values(dir);
    let (edit_clips, exports) = edit_state(dir);
    Film { id, selection_id, name: file_name(dir), project, path: display(dir), status, seconds, scenes, edited_ms, archived: false, needs_you: false, linkedin_posts: Vec::new(), instagram_posts: Vec::new(), aspect_ratio, approval, approval_note, approval_ms, short_of, edit_clips, exports }
}

/// Videos Export video writes into a film's `out` folder, named `timeline-N` (timeline/render.rs
/// `output_for`). Everything else there is the chat's own (timeline/mod.rs `chat_clips`).
const EXPORT_EXT: &[&str] = &["mp4", "mov"];
const EXPORT_NAME: &str = "timeline-";

/// A film's edit, as its Library card tells it: how many clips and pictures are on the video tracks
/// of `edit/timeline.json` (none when the film has no edit, or the file can't be read), and how many
/// videos Export video made from it (`out/timeline-N`). Titles and sound are not counted as clips.
fn edit_state(dir: &Path) -> (Option<u32>, u32) {
    let clips = read_json(&dir.join("edit").join("timeline.json")).filter(Value::is_object).map(|t| {
        let tracks = t.get("tracks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        tracks
            .iter()
            .filter(|track| track.get("kind").and_then(Value::as_str) == Some("video"))
            .flat_map(|track| track.get("items").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default())
            .filter(|item| matches!(item.get("kind").and_then(Value::as_str), Some("clip" | "image")))
            .count() as u32
    });
    let exports = fs::read_dir(dir.join("out")).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(EXPORT_NAME)))
            .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXPORT_EXT.iter().any(|e| x.eq_ignore_ascii_case(e))))
            .count() as u32
    });
    (clips, exports)
}

/// The films a Library search finds (name and project name), as the folders
/// `scan` lists them, best first. `view` is `all`, `recent`, `needs_you` or `archived`.
pub fn search_paths(root: &Path, query: Option<&str>, view: Option<&str>) -> Result<Vec<String>> {
    let filter = SearchFilter { query: query.map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned), view: view.map(str::to_owned), ..SearchFilter::default() };
    Ok(library_search(root, &filter)?.iter().map(|f| display(&f.path)).collect())
}

/// The films opened most recently in the Studio, newest first (library_recents).
pub fn recent_paths(root: &Path) -> Result<Vec<String>> {
    Ok(library_recents(root)?.iter().map(|f| display(&f.path)).collect())
}

/// Folders directly inside `dir`, skipping hidden ones (`.git`, `.rw-cache`).
fn media(dir: &Path, extensions: &[&str]) -> Vec<Media> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Media> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| extensions.iter().any(|e| x.eq_ignore_ascii_case(e))))
        .map(|p| Media {
            name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            bytes: fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
            modified_ms: modified_ms(&p),
            path: display(&p),
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.modified_ms));
    out
}

fn walk_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut seen = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(next) = stack.pop() {
        seen += 1;
        if seen > WALK_LIMIT {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&next) else { continue };
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&next) {
                stack.extend(entries.flatten().map(|e| e.path()));
            }
        } else if meta.is_file() {
            total += meta.len();
        }
    }
    total
}

fn read_json(path: &Path) -> Option<Value> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > JSON_LIMIT {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path as Explorer shows it: without the `\\?\` prefix `canonicalize` adds.
pub fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.9.2: a project is renamed by the name shown (its folder, films and colour stay), and Delete
    /// sends only an empty project to the Recycle Bin: one holding a film or anything else is kept,
    /// and the answer says what it holds. A stale row (another folder's identity) is refused.
    #[test]
    fn a_project_is_renamed_and_only_an_empty_one_deleted() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("Library");
        let full = new_project(&root, "Spring campaign", Some("c3")).unwrap();
        new_film_into(&root, Some("Spring campaign"), None, "Teaser", None).unwrap();
        assert_eq!(rename_project(&root, &full.id, &full.selection_id, "  Summer campaign ").unwrap(), "Summer campaign");
        let shown = scan(&root).unwrap();
        let p = shown.projects.iter().find(|p| p.id == "Spring campaign").unwrap();
        assert_eq!((p.name.as_str(), p.color.as_deref()), ("Summer campaign", Some("c3")));
        assert!(root.join("Spring campaign").join("Teaser").join("brief.md").is_file(), "the films stay where they were");
        assert!(rename_project(&root, &full.id, &full.selection_id, "a/b").is_err());
        assert!(rename_project(&root, &full.id, "not-this-folder", "Other").is_err(), "a stale row is refused");
        assert!(rename_project(&root, "Spring campaign/Teaser", &full.selection_id, "X").is_err(), "a film is not a project");
        let err = library_recycle_empty_project(&root, &full.id, &full.selection_id).unwrap_err();
        assert!(format!("{err:?}").contains("still holds 1 film"), "{err:?}");
        assert!(root.join("Spring campaign").join("Teaser").is_dir(), "nothing was deleted");
        let odd = new_project(&root, "rw-test odd project", None).unwrap();
        fs::write(root.join("rw-test odd project").join("notes.txt"), "kept").unwrap();
        assert!(library_recycle_empty_project(&root, &odd.id, &odd.selection_id).is_err());
        assert!(root.join("rw-test odd project").join("notes.txt").is_file());
        let empty = new_project(&root, "rw-test empty project", None).unwrap();
        assert!(library_recycle_empty_project(&root, &empty.id, "not-this-folder").is_err());
        assert!(root.join("rw-test empty project").is_dir());
        library_recycle_empty_project(&root, &empty.id, &empty.selection_id).unwrap();
        assert!(!root.join("rw-test empty project").exists(), "the empty project went to the Recycle Bin");
    }

    /// 0.9.2, from review: what Delete project and Rename project do with the cases the first test
    /// leaves out. Delete refuses a project holding a hidden file, an empty folder, a film folder
    /// just made, or a folder called project.json or !directory-anchor (as first built, those two
    /// went to the Recycle Bin with the files in them); a film, a hidden folder, `..`, an absolute
    /// path and a junction out of the Library are not projects. Rename refuses names Windows would
    /// refuse and a name another project shows (as first built, two projects could show one name).
    /// Every problem is gathered and reported at the end, so one run shows them all.
    #[test]
    fn review_probes_for_delete_and_rename_project() {
        use std::os::windows::fs::OpenOptionsExt;
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("Library");
        let problems: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let refused = |what: &str, r: Result<()>, still: &Path| {
            if r.is_ok() {
                problems.borrow_mut().push(format!("DELETED: {what}"));
            } else if !still.exists() {
                problems.borrow_mut().push(format!("REFUSED BUT GONE: {what}"));
            }
        };
        // A hidden file, a hidden+system file, an empty folder, a folder called project.json holding a
        // file, and a folder called !directory-anchor holding a file.
        let hidden = new_project(&root, "Holds a hidden file", None).unwrap();
        fs::OpenOptions::new().write(true).create(true).attributes(0x2).open(root.join(&hidden.id).join("secret.txt")).unwrap();
        refused("a project holding a hidden file", library_recycle_empty_project(&root, &hidden.id, &hidden.selection_id), &root.join(&hidden.id).join("secret.txt"));
        let system = new_project(&root, "Holds a system file", None).unwrap();
        fs::OpenOptions::new().write(true).create(true).attributes(0x2 | 0x4).open(root.join(&system.id).join("desktop.ini")).unwrap();
        refused("a project holding a hidden system file", library_recycle_empty_project(&root, &system.id, &system.selection_id), &root.join(&system.id).join("desktop.ini"));
        let folder = new_project(&root, "Holds an empty folder", None).unwrap();
        fs::create_dir(root.join(&folder.id).join("assets")).unwrap();
        refused("a project holding an empty folder", library_recycle_empty_project(&root, &folder.id, &folder.selection_id), &root.join(&folder.id).join("assets"));
        fs::create_dir_all(root.join("Json is a folder").join("project.json")).unwrap();
        fs::write(root.join("Json is a folder").join("project.json").join("take.mp4"), b"footage").unwrap();
        let id = studio_library::windows_ops::folder_id(&root.join("Json is a folder")).unwrap();
        refused("a project whose project.json is a folder holding a file", library_recycle_empty_project(&root, "Json is a folder", &id), &root.join("Json is a folder").join("project.json").join("take.mp4"));
        fs::create_dir_all(root.join("Anchor is a folder").join("!directory-anchor")).unwrap();
        fs::write(root.join("Anchor is a folder").join("!directory-anchor").join("take.mp4"), b"footage").unwrap();
        let id = studio_library::windows_ops::folder_id(&root.join("Anchor is a folder")).unwrap();
        refused("a project whose !directory-anchor is a folder holding a file", library_recycle_empty_project(&root, "Anchor is a folder", &id), &root.join("Anchor is a folder").join("!directory-anchor").join("take.mp4"));
        // A film being made at that moment: its folder is there, its brief.md not yet written.
        let making = new_project(&root, "A film is being made", None).unwrap();
        fs::create_dir(root.join(&making.id).join("New film")).unwrap();
        refused("a project where a film's folder was just made", library_recycle_empty_project(&root, &making.id, &making.selection_id), &root.join(&making.id).join("New film"));
        // A film at the top of the Library is not a project.
        fs::create_dir_all(root.join("Top film").join("assets")).unwrap();
        fs::write(root.join("Top film").join("brief.md"), "x").unwrap();
        let id = studio_library::windows_ops::folder_id(&root.join("Top film")).unwrap();
        refused("a film at the top of the Library", library_recycle_empty_project(&root, "Top film", &id), &root.join("Top film").join("brief.md"));
        // Paths out of the Library: .., a path with .., an absolute path, and a junction to a folder outside.
        let outside = scratch.path().join("Outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("project.json"), r#"{"name":"Outside"}"#).unwrap();
        let out_id = studio_library::windows_ops::folder_id(&outside).unwrap();
        let lib_id = studio_library::windows_ops::folder_id(&root).unwrap();
        let top_id = studio_library::windows_ops::folder_id(scratch.path()).unwrap();
        for (id, sel) in [("..", top_id.as_str()), (".", lib_id.as_str()), ("..\\Outside", out_id.as_str()), ("../Outside", out_id.as_str()), ("Holds a hidden file\\..\\..\\Outside", out_id.as_str()), (outside.to_str().unwrap(), out_id.as_str()), ("", lib_id.as_str())] {
            refused(&format!("id {id:?}"), library_recycle_empty_project(&root, id, sel), &outside.join("project.json"));
        }
        let link = root.join("Linked");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&outside).output().unwrap();
        assert!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
        refused("a junction in the Library to an empty project outside it (the outside folder's identity)", library_recycle_empty_project(&root, "Linked", &out_id), &outside.join("project.json"));
        if let Ok(link_id) = studio_library::windows_ops::folder_id(&link) {
            refused("a junction in the Library to an empty project outside it (the junction's identity)", library_recycle_empty_project(&root, "Linked", &link_id), &outside.join("project.json"));
            if !link.exists() {
                problems.borrow_mut().push("the junction itself was removed".into());
            }
        }
        if rename_project(&root, "Linked", &out_id, "Renamed through a link").is_ok() || fs::read_to_string(outside.join("project.json")).unwrap().contains("Renamed") {
            problems.borrow_mut().push("RENAME wrote project.json through a junction, outside the Library".into());
        }
        // A hidden project folder (.name) is not listed, so it is not deleted.
        fs::create_dir_all(root.join(".kept")).unwrap();
        let id = studio_library::windows_ops::folder_id(&root.join(".kept")).unwrap();
        refused("a folder the Library does not list (.kept)", library_recycle_empty_project(&root, ".kept", &id), &root.join(".kept"));

        // Rename.
        let a = new_project(&root, "Alpha", Some("c4")).unwrap();
        let b = new_project(&root, "Beta", None).unwrap();
        fs::write(root.join("Alpha").join("project.json"), r#"{"name":"Alpha","color":"c4","archived":false,"client":"kept by hand"}"#).unwrap();
        for bad in ["", "   ", ".", "..", "Name.", "a\\b", "a/b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "CON", "nul", "NUL.txt", "COM1", "LPT9", "tab\there", "line\nbreak"] {
            if let Ok(got) = rename_project(&root, &a.id, &a.selection_id, bad) {
                problems.borrow_mut().push(format!("RENAME accepted {bad:?} as {got:?}"));
            }
        }
        let long = "n".repeat(200);
        if rename_project(&root, &a.id, &a.selection_id, &long).is_ok() {
            problems.borrow_mut().push("RENAME accepted a 200-character name".into());
        }
        match rename_project(&root, &a.id, &a.selection_id, "Trailing spaces   ") {
            Ok(got) if got == "Trailing spaces" => {}
            other => problems.borrow_mut().push(format!("RENAME with trailing spaces: {other:?}")),
        }
        let kept: Value = serde_json::from_slice(&fs::read(root.join("Alpha").join("project.json")).unwrap()).unwrap();
        if kept["color"] != "c4" || kept["client"] != "kept by hand" || kept["archived"] != false {
            problems.borrow_mut().push(format!("RENAME dropped what project.json held: {kept}"));
        }
        // To a name another project shows, and to another project's folder name.
        if rename_project(&root, &a.id, &a.selection_id, "Beta").is_ok() || rename_project(&root, &a.id, &a.selection_id, " bETA ").is_ok() {
            problems.borrow_mut().push("RENAME to the name another project shows was accepted: two projects now show \"Beta\"".into());
        }
        // Its own name in another case is a rename like any other; a name another project took by Rename is taken too.
        if rename_project(&root, &b.id, &b.selection_id, "beta ").ok().as_deref() != Some("beta") {
            problems.borrow_mut().push("RENAME to its own name in another case was refused".into());
        }
        if rename_project(&root, &b.id, &b.selection_id, "trailing SPACES").is_ok() {
            problems.borrow_mut().push("RENAME to a name another project was renamed to was accepted".into());
        }
        // Folders the app holds nothing for must still be there.
        for keep in ["Holds a hidden file", "Holds a system file", "Holds an empty folder", "Json is a folder", "Anchor is a folder", "A film is being made", "Top film", "Linked", ".kept", "Alpha", "Beta"] {
            if !root.join(keep).exists() {
                problems.borrow_mut().push(format!("GONE: {keep}"));
            }
        }
        assert!(outside.join("project.json").is_file(), "the folder outside the Library was touched");
        let problems = problems.into_inner();
        assert!(problems.is_empty(), "\nREVIEW PROBLEMS:\n  {}\n", problems.join("\n  "));
    }

    /// 0.9.2, from review: Rename keeps a project's folder, so a project is found by the name it
    /// shows, not by its folder. After "Spring campaign" is renamed to "Summer campaign": New
    /// project… refuses "Summer campaign" (as first built it made a second project showing that
    /// name); New film with that project name typed, or a new film of that name with no project
    /// chosen, goes into the renamed project (as first built: into a second one); and the name it
    /// left, "Spring campaign", makes a new project that shows it, in the next free folder (as
    /// first built the film went into the renamed project, and New project… failed on the folder).
    /// Rename frees the old name for another project too. No two projects ever show one name.
    #[test]
    fn a_renamed_project_is_found_by_the_name_it_shows() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("Library");
        // Each folder at the top of the Library with the name its project.json holds (else its own), read from disk.
        let name_of = |dir: &Path| fs::read(dir.join("project.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["name"].as_str().map(str::to_owned)).unwrap_or_else(|| file_name(dir));
        let shown = |root: &Path| {
            let mut names: Vec<(String, String)> = fs::read_dir(root).unwrap().flatten().filter(|e| e.path().is_dir() && !file_name(&e.path()).starts_with('.')).map(|e| (file_name(&e.path()), name_of(&e.path()))).collect();
            names.sort();
            names
        };
        let spring = new_project(&root, "Spring campaign", Some("c3")).unwrap();
        assert_eq!((spring.id.as_str(), spring.name.as_str()), ("Spring campaign", "Spring campaign"));
        new_film_into(&root, Some("Spring campaign"), None, "Teaser", None).unwrap();
        rename_project(&root, &spring.id, &spring.selection_id, "Summer campaign").unwrap();

        // New project… with the name the renamed project shows, in any letter case: refused, nothing made.
        for name in ["Summer campaign", " summer CAMPAIGN "] {
            let err = new_project(&root, name, None).map(|p| p.path).unwrap_err();
            assert!(format!("{err:?}").contains("Another project is already called"), "{name:?}: {err:?}");
        }
        assert_eq!(shown(&root), vec![("Spring campaign".to_owned(), "Summer campaign".to_owned())]);

        // New film with that project name typed, and a film of that name with no project chosen: the renamed project.
        assert_eq!(ensure_project(&root, "summer campaign").unwrap(), ("Spring campaign".to_owned(), false));
        let typed = new_film_into(&root, None, Some("Summer campaign"), "Second teaser", None).unwrap();
        assert_eq!((typed.project.as_deref(), typed.id.as_str()), (Some("Spring campaign"), "Spring campaign/Second teaser"));
        let own = new_film(&root, None, "Summer campaign").unwrap();
        assert_eq!(own.project.as_deref(), Some("Spring campaign"));
        assert!(root.join("Spring campaign").join("Summer campaign").join("brief.md").is_file());
        assert_eq!(shown(&root), vec![("Spring campaign".to_owned(), "Summer campaign".to_owned())], "no second project was made");

        // The name it left: no project shows "Spring campaign" now, so a film for it gets a new project
        // showing that name, beside the folder the renamed project kept, and that project is used again.
        let left = new_film_into(&root, None, Some("Spring campaign"), "Opening", None).unwrap();
        assert_eq!((left.project.as_deref(), left.id.as_str()), (Some("Spring campaign 2"), "Spring campaign 2/Opening"));
        assert!(!root.join("Spring campaign").join("Opening").exists(), "the film went into the renamed project");
        assert_eq!(ensure_project(&root, "Spring campaign").unwrap(), ("Spring campaign 2".to_owned(), false));
        assert!(new_project(&root, "Spring campaign", None).is_err(), "a second project showing \"Spring campaign\"");
        assert_eq!(shown(&root), vec![("Spring campaign".to_owned(), "Summer campaign".to_owned()), ("Spring campaign 2".to_owned(), "Spring campaign".to_owned())]);

        // New project… with a name only a folder has (its project shows another name): made, shown by that name.
        let fall = new_project(&root, "Fall", Some("c1")).unwrap();
        rename_project(&root, &fall.id, &fall.selection_id, "Autumn").unwrap();
        let again = new_project(&root, "Fall", Some("c5")).unwrap();
        assert_eq!((again.id.as_str(), again.name.as_str(), again.color.as_deref()), ("Fall 2", "Fall", Some("c5")));
        assert_eq!(name_of(&root.join("Fall 2")), "Fall");
        // Rename to a name only another project's folder has is a free name too; to a name one shows, refused.
        let winter = new_project(&root, "Winter", None).unwrap();
        assert!(rename_project(&root, &winter.id, &winter.selection_id, "autumn").is_err());
        assert!(rename_project(&root, &winter.id, &winter.selection_id, "Fall").is_err());
        rename_project(&root, &again.id, &again.selection_id, "Harvest").unwrap();
        assert_eq!(rename_project(&root, &winter.id, &winter.selection_id, "Fall").unwrap(), "Fall");
        // A film or a file with the name at the top of the Library is refused as before, and nothing is made over it.
        fs::write(root.join("Notes"), b"a plain file").unwrap();
        assert!(new_project(&root, "Notes", None).is_err());
        assert_eq!(fs::read(root.join("Notes")).unwrap(), b"a plain file");

        let all = shown(&root);
        let mut names: Vec<String> = all.iter().filter(|(folder, _)| root.join(folder).join("project.json").is_file()).map(|(_, name)| name.to_lowercase()).collect();
        names.sort();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "two projects show one name: {all:?}");
    }

    /// 0.9.2: New film never makes a film outside a project. With none chosen it goes into a project
    /// named after it (made once, then used again), or into the new project the user named; a film at
    /// the top of the Library with that name passes the project to the next free name; and when the
    /// film can't be made, the project made for it is taken away again.
    #[test]
    fn a_new_film_is_always_in_a_project() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("Library");
        let own = new_film(&root, None, "Launch video").unwrap();
        assert_eq!((own.project.as_deref(), own.id.as_str()), (Some("Launch video"), "Launch video/Launch video"));
        assert!(root.join("Launch video").join("project.json").is_file() && root.join("Launch video").join("Launch video").join("brief.md").is_file());
        let named = new_film_into(&root, None, Some("Spring campaign"), "Teaser", Some("A teaser.")).unwrap();
        assert_eq!(named.project.as_deref(), Some("Spring campaign"));
        let again = new_film_into(&root, None, Some("Spring campaign"), "Second teaser", None).unwrap();
        assert_eq!(again.project.as_deref(), Some("Spring campaign"), "the project of that name is used again");
        let picked = new_film_into(&root, Some("Spring campaign"), Some("ignored"), "Third teaser", None).unwrap();
        assert_eq!(picked.project.as_deref(), Some("Spring campaign"));
        assert!(!root.join("ignored").exists());
        // A film left at the top by an older version has the name: the project is "Old film 2".
        fs::create_dir_all(root.join("Old film")).unwrap();
        fs::write(root.join("Old film").join("brief.md"), "# Old film
").unwrap();
        let beside = new_film(&root, None, "Old film").unwrap();
        assert_eq!(beside.project.as_deref(), Some("Old film 2"));
        // A film name Windows refuses, or a film of that name already in the project: refused, with
        // no project left behind.
        let before: Vec<_> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(new_film_into(&root, None, Some("Fresh"), "CON", None).is_err());
        assert!(new_film_into(&root, Some("Spring campaign"), None, "Teaser", None).is_err());
        let after: Vec<_> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(before, after, "no project left behind");
        assert!(ensure_project(&root, "Spring campaign").unwrap() == ("Spring campaign".to_owned(), false));
        // The clean-up takes away only a project holding nothing but its own files.
        let (fresh, made) = ensure_project(&root, "Fresh").unwrap();
        assert!(made);
        fs::write(root.join(&fresh).join("!directory-anchor"), b"").unwrap();
        remove_empty_project(&root.join(&fresh));
        assert!(!root.join("Fresh").exists());
        remove_empty_project(&root.join("Spring campaign"));
        assert!(root.join("Spring campaign").join("Teaser").join("brief.md").is_file(), "a project with films stays");
    }

    /// A film cut on the Edit timeline has no script: the Library reads its edit and its exports, so
    /// its card can say "Edit, 3 clips, exported" where it said "Writing, 0 scenes".
    #[test]
    fn an_edit_film_reports_its_clips_and_exports() {
        let tmp = tempfile::tempdir().unwrap();
        let film = tmp.path().join("Counter Walkthrough");
        fs::create_dir_all(film.join("edit")).unwrap();
        // No edit and no out folder yet: nothing to report.
        assert_eq!(edit_state(&film), (None, 0));
        let timeline = serde_json::json!({
            "version": 1, "fps": 30, "width": 1920, "height": 1080,
            "tracks": [
                { "id": "V1", "kind": "video", "items": [
                    { "kind": "clip", "id": "c1", "source": "assets/a.mp4" },
                    { "kind": "clip", "id": "c2", "source": "assets/b.mp4" },
                    { "kind": "title", "id": "t1", "text": "Hello" },
                    { "kind": "image", "id": "c3", "source": "assets/c.png" }
                ] },
                { "id": "A1", "kind": "audio", "items": [
                    { "kind": "clip", "id": "c4", "source": "assets/a.mp4" },
                    { "kind": "clip", "id": "c5", "source": "assets/b.mp4" }
                ] }
            ]
        });
        fs::write(film.join("edit").join("timeline.json"), timeline.to_string()).unwrap();
        // Two clips and a picture on the video track; the title and the sound are not clips.
        assert_eq!(edit_state(&film), (Some(3), 0));
        fs::create_dir_all(film.join("out")).unwrap();
        fs::write(film.join("out").join("timeline-1.mp4"), b"x").unwrap();
        fs::write(film.join("out").join("timeline-2.MOV"), b"x").unwrap();
        fs::write(film.join("out").join("timeline-1.otio"), b"x").unwrap();
        assert_eq!(edit_state(&film), (Some(3), 2));
        // The one-film read (a new or renamed film) says the same, and the status stays "writing":
        // there is still no script. The card's words are the interface's.
        let read = read_film(&film, "Counter Walkthrough".into(), "id".into(), None);
        assert_eq!((read.status, read.scenes, read.edit_clips, read.exports), (Status::Writing, 0, Some(3), 2));
        let json = serde_json::to_value(&read).unwrap();
        assert_eq!((json["edit_clips"].as_u64(), json["exports"].as_u64()), (Some(3), Some(2)));
        // An empty edit is still an edit; a file that isn't an edit is not.
        fs::write(film.join("edit").join("timeline.json"), r#"{"version":1,"tracks":[{"id":"V1","kind":"video","items":[]}]}"#).unwrap();
        assert_eq!(edit_state(&film).0, Some(0));
        fs::write(film.join("edit").join("timeline.json"), "not json").unwrap();
        assert_eq!(edit_state(&film).0, None);
    }

    /// A chat-made film keeps the chat's own clips in `out`, and an edit cut from them is not an
    /// export: only what Export video wrote (`out/timeline-N`) says "exported" on the card.
    #[test]
    fn a_chat_films_own_clips_are_not_exports() {
        let tmp = tempfile::tempdir().unwrap();
        let film = tmp.path().join("Shelf Reset Basics");
        fs::create_dir_all(film.join("edit")).unwrap();
        fs::create_dir_all(film.join("out").join("timeline-old.mp4")).unwrap();
        fs::write(film.join("out").join("scene-1.mp4"), b"x").unwrap();
        fs::write(film.join("out").join("scene-2.mp4"), b"x").unwrap();
        fs::write(film.join("out").join("film.mov"), b"x").unwrap();
        let timeline = serde_json::json!({
            "version": 1, "fps": 30, "width": 1920, "height": 1080,
            "tracks": [ { "id": "V1", "kind": "video", "items": [
                { "kind": "clip", "id": "c1", "source": "out/scene-1.mp4" },
                { "kind": "clip", "id": "c2", "source": "out/scene-2.mp4" }
            ] } ]
        });
        fs::write(film.join("edit").join("timeline.json"), timeline.to_string()).unwrap();
        // Export video was never run: the chat's clips, a folder and other files don't count.
        assert_eq!(edit_state(&film), (Some(2), 0));
        fs::write(film.join("out").join("timeline-1.json"), b"x").unwrap();
        assert_eq!(edit_state(&film), (Some(2), 0));
        // Export video ran once: one export, whatever else the folder holds.
        fs::write(film.join("out").join("timeline-1.mp4"), b"x").unwrap();
        assert_eq!(edit_state(&film), (Some(2), 1));
    }

    /// The index refresh's report shape (studio_library::Library::rebuild) becomes the Library's list.
    #[test]
    fn restore_conflicts_come_from_the_refresh_report() {
        let row = studio_library::RestoreConflict {
            selection_id: "96822c6a822c5153-bd428d00000008000000000000000000".into(),
            original: PathBuf::from(r"\\?\C:\Lib\Retail\Shelf"),
            restored: PathBuf::from(r"\\?\C:\Lib\Retail\.rw-recycle-gK7rcy\Shelf"),
            reason: "original_name_occupied",
        };
        let list = vec![RestoreConflict::from(row)];
        assert_eq!(list, vec![RestoreConflict {
            selection_id: "96822c6a822c5153-bd428d00000008000000000000000000".into(),
            name: "Shelf".into(),
            original: r"C:\Lib\Retail\Shelf".into(),
            restored: r"C:\Lib\Retail\.rw-recycle-gK7rcy\Shelf".into(),
            reason: "original_name_occupied".into(),
        }]);
    }
}
