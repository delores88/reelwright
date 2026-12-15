//! The Library: projects and films as plain folders (BRIEF item 6).
//!
//! ```text
//! Documents\Reelwright\            the root; created when missing
//!   <Project>\                     a project: any folder that is not itself a film
//!     project.json                 optional: {"name", "color", "archived"}
//!     <Film>\                      a film: one project folder of docs/SLICE.md
//!   <Film>\                        a film in no project: a top-level folder with a film marker
//! ```
//!
//! A top-level folder is a film when it holds one of [`FILM_MARKERS`];
//! otherwise it is a project and each marked child folder is a film. The SQLite index is
//! rebuilt from the folders, including explicitly registered external films.
//!
//! [`inside`] accepts folders under the Library root and indexed, explicitly
//! registered external films. [`plain_name`] validates new folder names.

pub use crate::library_ops::{
    FilmChange, library_archive, library_duplicate, library_make_short, library_move,
    library_recents, library_recycle, library_recycle_confirmed, library_prepare_recycle, RecycleConfirmation,
    library_rename, library_restore, library_search, library_move_selected, library_rename_selected,
    library_archive_selected, library_restore_selected, library_recycle_batch_confirmed, library_recycle_batch_confirmed_each, RecycleBatchFailure, RecycleBatchPhase, recycle_kept_words, recycle_not_closed_words, recycle_stopped_words,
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
            films.push(Film {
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

/// Make a new, empty film folder with a `brief.md`, in a project or at the top level.
pub fn new_film(root: &Path, project: Option<&str>, name: &str) -> Result<Film> {
    new_film_with_brief(root, project, name, None)
}

/// Make a new film folder whose `brief.md` holds what the film is for.
pub fn new_film_with_brief(root: &Path, project: Option<&str>, name: &str, brief: Option<&str>) -> Result<Film> {
    let name = plain_name(name)?;
    ensure_root(root)?;
    let lib = crate::pin::dir(root).map_err(|e| StudioError::io("Opening the Library", &e))?;
    let (parent, id, project_id) = match project {
        Some(project) => {
            let project = plain_name(project)?;
            let parent = crate::pin::child_dir(&lib,project.as_ref())
                .map_err(|e| StudioError::io("Opening the project", &e))?;
            if is_film(parent.path()) {
                return Err(StudioError::refused(format!("There is no project called \"{project}\".")));
            }
            (parent, format!("{project}/{name}"), Some(project))
        }
        None => (lib, name.clone(), None),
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

/// Make a new project folder with its `project.json`.
pub fn new_project(root: &Path, name: &str, color: Option<&str>) -> Result<Project> {
    let folder = plain_name(name)?;
    let color = color.filter(|c| matches!(*c, "c1" | "c2" | "c3" | "c4" | "c5" | "c6"));
    ensure_root(root)?;
    let dir = root.join(&folder);
    fs::create_dir(&dir).map_err(|e| StudioError::io(&format!("Making the project \"{folder}\""), &e))?;
    let meta = serde_json::json!({ "name": folder, "color": color, "archived": false });
    fs::write(dir.join("project.json"), serde_json::to_vec_pretty(&meta).unwrap_or_default())
        .map_err(|e| StudioError::io(&format!("Writing project.json for \"{folder}\""), &e))?;
    let selection_id = studio_library::windows_ops::folder_id(&dir)
        .map_err(|e| StudioError::refused(format!("Could not identify the new project: {e}")))?;
    Ok(Project { id: folder.clone(), selection_id, name: folder, color: color.map(str::to_owned), archived: false, path: display(&dir) })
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
    let (edit_clips, exports) = edit_state(dir);
    Film { id, selection_id, name: file_name(dir), project, path: display(dir), status, seconds, scenes, edited_ms, archived: false, needs_you: false, linkedin_posts: Vec::new(), instagram_posts: Vec::new(), edit_clips, exports }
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
