//! Folder mutations that use one fresh Library index and a checked Windows folder identity.
#[allow(dead_code)]
#[path = "../../../rw-components/src/disk.rs"]
pub(crate) mod disk;
mod gather;
pub use gather::{Gathered, GatheredFilm, KeptFilm, library_gather, library_move_into_own_project};
mod operations;
mod recycle_batch;
pub use recycle_batch::{RecycleBatchFailure, RecycleBatchPhase, library_recycle_batch_confirmed, library_recycle_batch_confirmed_each, recycle_kept_words, recycle_not_closed_words, recycle_stopped_words};
mod windows_mutations;

use crate::{Result as StudioResult, StudioError};
use anyhow::{Context, Result, ensure};
use operations::FilmAction;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf, Prefix};
use studio_library::{Film, Filter, Library};

#[derive(Serialize)]
pub struct FilmChange {
    pub source_id: String,
    /// Current indexed film after the operation. Recycle has no current folder.
    pub film: Option<Film>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RecycleConfirmation {
    pub selection_id: String,
    pub path: PathBuf,
    pub name: String,
}

impl RecycleConfirmation {
    /// Whether this is the film the app knows by `selection` (a Library selection id, as the
    /// scan gave it). The app names the film it has open this way (0.8.2).
    pub fn is(&self, selection: &str) -> bool {
        selected_id(selection).is_ok_and(|id| id == self.selection_id)
    }
}

enum Edit<'a> {
    Copy {
        project: Option<&'a str>,
        name: &'a str,
        short: bool,
    },
    Move(Option<(&'a str, &'a Path)>),
    Rename(&'a str),
    Archive(bool),
    Recycle,
}
fn selected_id(selection: &str) -> Result<String> {
    let id = selection.strip_prefix('@').unwrap_or(selection);
    if id.len() == 49
        && id.as_bytes()[16] == b'-'
        && id
            .bytes()
            .enumerate()
            .all(|(n, c)| n == 16 || c.is_ascii_hexdigit())
    {
        return Ok(id.to_ascii_lowercase());
    }
    anyhow::bail!("A current Library selection ID is required")
}
fn object_id(root: &Path, selection: &str) -> Result<String> {
    if let Ok(id) = selected_id(selection) {
        return Ok(id);
    }
    ensure!(
        !selection.is_empty() && !selection.starts_with('@'),
        "invalid Library selection"
    );
    let path = Path::new(selection);
    ensure!(
        path.components().all(|part| match part {
            Component::Prefix(p) =>
                path.is_absolute() && matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
            Component::RootDir => path.is_absolute(),
            Component::ParentDir => false,
            Component::Normal(_) | Component::CurDir => true,
        }),
        "invalid Library selection"
    );
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        root.join(path)
    };
    studio_library::windows_ops::folder_id(&path)
}
fn target(
    index: &Library,
    root: &Path,
    project: Option<&str>,
    observed: Option<&Path>,
) -> Result<disk::ProjectDir> {
    let (path, expected) = if let Some(selection) = project {
        let id = if observed.is_some() {
            selected_id(selection)?
        } else {
            object_id(root, selection)?
        };
        let p = index
            .projects()?
            .into_iter()
            .find(|p| p.id == id)
            .context("unknown Library project")?;
        (p.path, p.id)
    } else {
        (
            root.to_owned(),
            studio_library::windows_ops::folder_id(root)?,
        )
    };
    // Retain the checked destination identity across the Windows operation.
    let shown = observed.unwrap_or(&path);
    ensure!(
        observed.is_none() || shown.is_absolute(),
        "the selected project needs its displayed absolute path"
    );
    let dir = disk::ProjectDir::root(shown, false)?;
    ensure!(
        studio_library::windows_ops::folder_id(dir.path())? == expected
            && std::fs::canonicalize(dir.path())? == std::fs::canonicalize(&path)?,
        "the destination project changed"
    );
    dir.for_publish()
}
fn apply_indexed(
    index: &mut Library,
    root: &Path,
    selection: &str,
    observed: Option<&Path>,
    edit: Edit<'_>,
) -> Result<FilmChange> {
    index.rebuild()?;
    let source = if let Some(path) = observed {
        index.selected_film(&selected_id(selection)?, path)?
    } else {
        ensure!(
            matches!(edit, Edit::Copy { .. }),
            "a film change requires both the selection ID and the path shown in the Library"
        );
        let id = object_id(root, selection)?;
        index.details(&id).context("unknown Library film")?
    };
    apply_row(index, root, source, edit)
}

fn apply_row(index: &mut Library, root: &Path, source: Film, edit: Edit<'_>) -> Result<FilmChange> {
    let id = source.id.clone();
    let moving = matches!(&edit, Edit::Move(_));
    let update_identity = matches!(edit, Edit::Move(_) | Edit::Rename(_) | Edit::Recycle);
    let destination = match &edit {
        Edit::Copy { project, .. } => Some(target(index, root, *project, None)?),
        Edit::Move(project) => Some(target(
            index,
            root,
            project.map(|p| p.0),
            project.map(|p| p.1),
        )?),
        _ => None,
    };
    index.pin_for_folder_updates()?;
    let action = match edit {
        Edit::Copy { name, short, .. } => FilmAction::Duplicate {
            project: destination.as_ref().unwrap().path().to_owned(),
            name: name.into(),
            short,
        },
        Edit::Move(_) => FilmAction::Move {
            project: destination.as_ref().unwrap().path().to_owned(),
        },
        Edit::Rename(name) => FilmAction::Rename { name: name.into() },
        Edit::Archive(archived) => FilmAction::Archive { archived },
        Edit::Recycle => FilmAction::Recycle,
    };
    let result = operations::apply_indexed(&source.path, &id, action, index)?;
    drop(destination);
    let moved_id = if moving {
        index.pending_move_target_id(&id)?
    } else {
        None
    };
    if let Some(expected) = moved_id {
        ensure!(
            result.as_ref().is_some_and(|film| film.id == expected),
            "folder updated; index refresh required"
        );
    }
    if update_identity {
        index
            .record_folder_change(&id, result.as_ref().map(|film| film.path.as_path()))
            .context("folder updated; index refresh required")?;
    }
    index
        .rebuild()
        .context("folder updated; index refresh required")?;
    let film = result
        .map(|film| film.indexed(index))
        .transpose()
        .context("folder updated; index refresh required")?;
    Ok(FilmChange {
        source_id: id,
        film,
    })
}
fn studio_error(err: anyhow::Error) -> StudioError {
    let detail = err.to_string();
    if detail == "folder updated; index refresh required" {
        return StudioError::refused(
            "The folder was updated. Refresh the Library before making another change.",
        );
    }
    if detail.contains("in use") {
        return StudioError::refused(
            "The film is in use. Finish the active stage before changing its folder.",
        );
    }
    if detail.contains("invalid folder name") {
        return StudioError::refused("Choose a plain Windows folder name.");
    }
    if let Some(io) = err.downcast_ref::<std::io::Error>() {
        return StudioError::io("Updating the Library folder", io);
    }
    StudioError::refused(format!(
        "The Library could not complete this change. {err:#}"
    ))
}
fn change(root: &Path, selection: &str, edit: Edit<'_>) -> StudioResult<FilmChange> {
    let mut index = super::library::index_for(root)?;
    apply_indexed(&mut index, root, selection, None, edit).map_err(studio_error)
}

pub fn library_duplicate(
    root: &Path,
    film: &str,
    project: Option<&str>,
    name: &str,
) -> StudioResult<FilmChange> {
    copy_into_project(root, film, project, name, false)
}
pub fn library_make_short(
    root: &Path,
    film: &str,
    project: Option<&str>,
    name: &str,
) -> StudioResult<FilmChange> {
    copy_into_project(root, film, project, name, true)
}
/// A copy goes into `project`, or with none (a film outside every project), into a project
/// named after the copy (0.9.2: every film is in a project), taken away again, empty, when
/// the copy can't be made.
fn copy_into_project(root: &Path, film: &str, project: Option<&str>, name: &str, short: bool) -> StudioResult<FilmChange> {
    if let Some(project) = project {
        return change(root, film, Edit::Copy { project: Some(project), name, short });
    }
    let (folder, made) = super::library::ensure_project(root, name)?;
    let copied = change(root, film, Edit::Copy { project: Some(&folder), name, short });
    if copied.is_err() && made {
        super::library::remove_empty_project(&root.join(&folder));
    }
    copied
}
/// Make a Short by hand (0.9.2): the copy `library_make_short` makes, its edit then cut to the
/// plan's part of the source film's edit in the plan's shape, every shot through the plan's one
/// crop window (`timeline::short`). A film with no edit gets the shape in its brief instead.
/// The plan is checked before anything is copied; the answer is the new film, with what its edit's
/// `short` key holds (none when there was no edit to cut).
pub fn library_make_short_cut(
    root: &Path,
    film: &str,
    project: Option<&str>,
    name: &str,
    plan: &crate::timeline::short::Plan,
) -> StudioResult<(FilmChange, Option<serde_json::Value>)> {
    crate::timeline::short::frame(&plan.aspect)?;
    // The part is tried on the source film's edit first, so a part with nothing in it leaves no copy behind.
    let source = (|| -> Result<Film> {
        let mut index = super::library::index_for(root)?;
        index.rebuild()?;
        index.details(&object_id(root, film)?)
    })()
    .map_err(studio_error)?;
    if let Ok(bytes) = std::fs::read(crate::timeline::file(&source.path)) {
        // Checked as a save checks it, so nothing the app would refuse to save gets as far as a copy.
        crate::timeline::validate(&crate::timeline::short::cut(&crate::timeline::parse(&bytes)?, plan)?)?;
    }
    let made = library_make_short(root, film, project, name)?;
    let Some(new) = &made.film else { return Ok((made, None)) };
    let cut = crate::timeline::short::apply(&new.path, plan)?;
    operations::short_made(&new.path, plan, cut.as_ref()).map_err(studio_error)?;
    Ok((made, cut))
}
fn change_selected(root: &Path, id: &str, path: &Path, edit: Edit<'_>) -> StudioResult<FilmChange> {
    let mut index = super::library::index_for(root)?;
    apply_indexed(&mut index, root, id, Some(path), edit).map_err(studio_error)
}

pub fn library_move_selected(
    root: &Path,
    selection_id: &str,
    path: &Path,
    project: Option<(&str, &Path)>,
) -> StudioResult<FilmChange> {
    change_selected(root, selection_id, path, Edit::Move(project))
}
pub fn library_rename_selected(
    root: &Path,
    selection_id: &str,
    path: &Path,
    name: &str,
) -> StudioResult<FilmChange> {
    change_selected(root, selection_id, path, Edit::Rename(name))
}
pub fn library_archive_selected(
    root: &Path,
    selection_id: &str,
    path: &Path,
) -> StudioResult<FilmChange> {
    change_selected(root, selection_id, path, Edit::Archive(true))
}
pub fn library_restore_selected(
    root: &Path,
    selection_id: &str,
    path: &Path,
) -> StudioResult<FilmChange> {
    change_selected(root, selection_id, path, Edit::Archive(false))
}

// Retain the old native signatures for older hosts. Neither a path alone nor a
// bare identity can prove which object was at the displayed path on selection.
fn selection_required() -> StudioResult<FilmChange> {
    Err(StudioError::refused(
        "Refresh the Library and send both the selected film ID and its displayed path.",
    ))
}
pub fn library_move(_root: &Path, _film: &str, _project: Option<&str>) -> StudioResult<FilmChange> {
    selection_required()
}
pub fn library_rename(_root: &Path, _film: &str, _name: &str) -> StudioResult<FilmChange> {
    selection_required()
}
pub fn library_archive(_root: &Path, _film: &str) -> StudioResult<FilmChange> {
    selection_required()
}
pub fn library_restore(_root: &Path, _film: &str) -> StudioResult<FilmChange> {
    selection_required()
}
pub fn library_prepare_recycle(
    root: &Path,
    selection_id: &str,
    path: &Path,
) -> StudioResult<RecycleConfirmation> {
    let id = selected_id(selection_id).map_err(studio_error)?;
    let mut index = super::library::index_for(root)?;
    index.rebuild().map_err(studio_error)?;
    let row = index.selected_film(&id, path).map_err(studio_error)?;
    Ok(RecycleConfirmation {
        selection_id: id,
        path: row.path,
        name: row.name,
    })
}
pub fn library_recycle_confirmed(
    root: &Path,
    confirmation: &RecycleConfirmation,
) -> StudioResult<FilmChange> {
    let never = std::sync::atomic::AtomicBool::new(false);
    let mut changes = library_recycle_batch_confirmed(root, std::slice::from_ref(confirmation), &never)
        .map_err(|failure| failure.error)?;
    Ok(changes.pop().expect("one confirmed item was recycled"))
}
pub fn library_recycle(_root: &Path, _film: &str) -> StudioResult<FilmChange> {
    Err(StudioError::refused(
        "Confirm the film shown in the Library before recycling it.",
    ))
}

/// Delete a project (0.9.2): its folder goes to the Windows Recycle Bin, only while it holds no
/// film and nothing else; otherwise nothing is deleted and the answer says what it holds.
pub fn library_recycle_empty_project(root: &Path, id: &str, selection_id: &str) -> StudioResult<()> {
    let dir = super::library::project_dir(root, id, selection_id)?;
    let (films, other) = super::library::project_contents(&dir)?;
    if !films.is_empty() {
        let n = films.len();
        return Err(StudioError::refused(format!(
            "\"{id}\" still holds {n} film{}. Move {} to another project or delete {} first; nothing was deleted.",
            if n == 1 { "" } else { "s" },
            if n == 1 { "it" } else { "them" },
            if n == 1 { "it" } else { "them" },
        )));
    }
    if !other.is_empty() {
        return Err(StudioError::refused(format!(
            "\"{id}\" holds other things put there in Explorer ({}). Nothing was deleted.",
            other.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        )));
    }
    windows_mutations::recycle_folder(&dir, selection_id).map_err(|e| StudioError::refused(format!("The project could not go to the Recycle Bin: {e}")))
}

pub fn library_search(root: &Path, filter: &Filter) -> StudioResult<Vec<Film>> {
    let mut index = super::library::index_for(root)?;
    index.rebuild().map_err(studio_error)?;
    let mut query = filter.clone();
    if let Some(project) = &filter.project {
        let id = object_id(root, project).map_err(studio_error)?;
        if !index
            .projects()
            .map_err(studio_error)?
            .iter()
            .any(|p| p.id == id)
        {
            return Err(StudioError::refused(
                "Choose a current project from the Library.",
            ));
        }
        query.project = Some(id);
    }
    index.films(&query).map_err(studio_error)
}
pub fn library_recents(root: &Path) -> StudioResult<Vec<Film>> {
    library_search(
        root,
        &Filter {
            view: Some("recent".into()),
            ..Filter::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    #[ignore = "requires RW_LIBRARY_TEST_SECOND_VOLUME on another local NTFS volume"]
    fn cross_volume_move_preserves_external_and_recent_after_reopen() -> Result<()> {
        let other = std::env::var_os("RW_LIBRARY_TEST_SECOND_VOLUME")
            .context("supply a disposable fixture parent on another local volume")?;
        let primary = tempfile::Builder::new()
            .prefix("rw-move-primary-")
            .tempdir()?;
        let second = tempfile::Builder::new()
            .prefix("rw-move-secondary-")
            .tempdir_in(other)?;
        let source = primary.path().join("Fixture film");
        let root = second.path().join("Library");
        let state = primary.path().join("state");
        fs::create_dir(&source)?;
        fs::write(source.join("brief.md"), "A cross-volume, disposable film.")?;
        fs::create_dir(&root)?;
        let old = studio_library::windows_ops::folder_id(&source)?;
        let root_id = studio_library::windows_ops::folder_id(&root)?;
        ensure!(
            old.split_once('-').unwrap().0 != root_id.split_once('-').unwrap().0,
            "test requires two volumes"
        );
        let mut index = Library::open(&root, &state)?;
        index.add_folder(&source)?;
        index.touch(&old)?;
        let read_settings = || -> Result<serde_json::Value> {
            Ok(serde_json::from_reader(fs::File::open(
                state.join("library.json"),
            )?)?)
        };
        let recent = read_settings()?["last_opened"][&old].clone();
        let moved = apply_indexed(&mut index, &root, &old, Some(&source), Edit::Move(None))?
            .film
            .context("missing moved film")?;
        ensure!(
            moved.id != old
                && moved.path.canonicalize()? == root.join("Fixture film").canonicalize()?
        );
        ensure!(
            !source.try_exists()?
                && fs::read_to_string(moved.path.join("brief.md"))?
                    == "A cross-volume, disposable film."
        );
        drop(index);
        let reopened = Library::open(&root, &state)?;
        let settings = read_settings()?;
        assert!(
            settings["moves"].is_null()
                && settings["external"].get(&old).is_none()
                && settings["last_opened"].get(&old).is_none()
        );
        assert_eq!(
            Path::new(settings["external"][&moved.id].as_str().unwrap()).canonicalize()?,
            moved.path.canonicalize()?
        );
        assert_eq!(settings["last_opened"][&moved.id], recent);
        assert!(reopened.details(&old).is_err() && reopened.details(&moved.id).is_ok());
        println!(
            "PASS native cross-volume move used two NTFS identities, retired only the original, and reopened with the original external registration and recent time on the destination"
        );
        Ok(())
    }

    /// Make a Short by hand (0.9.2): the Short is its own film in the source film's project, its
    /// edit the chosen part of the source's through one crop window; the source film is untouched,
    /// and a shape that isn't a Short's makes nothing.
    #[test]
    fn a_short_cut_by_hand_is_its_own_film_through_one_window() -> Result<()> {
        use crate::timeline::{self, Clip, Item, Timeline, short::Plan};
        use std::os::windows::process::CommandExt;
        if std::env::var_os("RW_LIBRARY_WRAPPER_FIXTURE").is_none() {
            let appdata = tempfile::tempdir()?;
            let out = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "library_ops::tests::a_short_cut_by_hand_is_its_own_film_through_one_window", "--nocapture"])
                .env("LOCALAPPDATA", appdata.path())
                .env("RW_LIBRARY_WRAPPER_FIXTURE", "1")
                .creation_flags(0x0800_0000)
                .output()?;
            ensure!(out.status.success(), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            ensure!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path();
        let project = root.join("Documentaries");
        let film = root.join("Opening");
        fs::create_dir(&project)?;
        fs::write(project.join("project.json"), "{}")?;
        fs::create_dir(&film)?;
        fs::write(film.join("brief.md"), "An interview, cut by hand.")?;
        let clip = |id: &str, source: &str, src_in: f64, out: f64, at: f64| Clip { id: id.into(), source: source.into(), src_in, out, at, speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Default::default(), extra: Default::default() };
        let mut t = Timeline::default();
        t.tracks[0].items = vec![Item::Clip(clip("a", "assets/a.mp4", 0.0, 10.0, 0.0)), Item::Clip(clip("b", "assets/b.mp4", 5.0, 15.0, 10.0))];
        t.tracks[1].items = vec![Item::Clip(clip("as", "assets/a.mp4", 0.0, 10.0, 0.0))];
        timeline::replace(&film, t.clone())?;
        crate::library::scan(root)?;
        let plan = Plan { aspect: "4:5".into(), across: 1.0, down: 0.5, from: 4.0, to: Some(14.0) };
        let (made, cut) = library_make_short_cut(root, "Opening", Some("Documentaries"), "Opening Short", &plan)?;
        let short = made.film.context("the Short is a film")?;
        assert!(short.path.ends_with("Documentaries/Opening Short") && short.path.is_dir(), "{}", short.path.display());
        assert_eq!(cut.as_ref().map(|c| c["crop"].clone()), Some(serde_json::json!({ "x": 0.55, "y": 0.0, "w": 0.45, "h": 1.0 })));
        let s = timeline::load(&short.path)?.timeline.context("the Short has an edit")?;
        assert_eq!((s.width, s.height), (1080, 1350));
        // The window, to a millionth: 0.55, 0, 0.45, 1 (Right: the last 864 of 1920 pixels), or none.
        let window = |c: &Clip| c.crop().map(|(x, y, w, h)| [x, y, w, h].map(|v| (v * 1e6).round() as i64));
        let got: Vec<_> = s.tracks.iter().flat_map(|k| k.items.iter()).filter_map(|i| if let Item::Clip(c) = i { Some((c.id.clone(), c.src_in, c.out, c.at, window(c))) } else { None }).collect();
        let right = Some([550_000, 0, 450_000, 1_000_000]);
        assert_eq!(got, [("a".to_owned(), 4.0, 10.0, 0.0, right), ("b".to_owned(), 5.0, 9.0, 6.0, right), ("as".to_owned(), 4.0, 10.0, 0.0, None)]);
        // Undo in the Short brings back the whole copy; the source film's edit never changed.
        assert!(timeline::can_undo(&short.path));
        assert_eq!(timeline::load(&film)?.timeline, Some(t));
        let meta: serde_json::Value = serde_json::from_slice(&fs::read(short.path.join("film.json"))?)?;
        assert_eq!((meta["aspect_ratio"].as_str(), meta["short"]["aspect_ratio"].as_str(), meta["short"]["target_duration_seconds"].as_f64()), (Some("4:5"), Some("4:5"), Some(10.0)));
        assert_eq!(meta["short"]["crop"]["x"], 0.55);
        let brief = fs::read_to_string(short.path.join("brief.md"))?;
        assert!(brief.starts_with("An interview, cut by hand.") && brief.contains("4:5 Short: 4.0 s to 14.0 s") && brief.contains("one crop window") && !brief.contains("60-second") && !brief.contains("9:16"), "{brief}");
        // A shape that isn't a Short's is refused before anything is copied.
        assert!(library_make_short_cut(root, "Opening", Some("Documentaries"), "Wide", &Plan { aspect: "16:9".into(), ..plan.clone() }).is_err());
        assert!(!project.join("Wide").exists());
        // So is a part past the end of the edit (20 s long): no half-made Short is left in the project.
        let late = library_make_short_cut(root, "Opening", Some("Documentaries"), "Late", &Plan { from: 500.0, to: None, ..plan.clone() });
        assert!(late.as_ref().is_err_and(|e| e.detail == "That part of the edit is empty."), "{:?}", late.err());
        assert!(!project.join("Late").exists());
        // What the dialog is told before it asks: the Short has an edit, 1080x1350 and 10 s long;
        // the source film's is 1920x1080 and 20 s.
        use crate::timeline::short::{Source, source};
        assert_eq!(source(&short.path)?, Source { edit: true, width: 1080, height: 1350, seconds: 10.0 });
        assert_eq!(source(&film)?, Source { edit: true, width: 1920, height: 1080, seconds: 20.0 });
        // A Short made from that Short (9:16, Left) stays inside the first one's window: 0.55 to 1.
        let (again, _) = library_make_short_cut(root, "Documentaries/Opening Short", Some("Documentaries"), "Opening Tall", &Plan { aspect: "9:16".into(), across: 0.0, down: 0.5, from: 0.0, to: None })?;
        let tall = timeline::load(&again.film.context("the second Short is a film")?.path)?.timeline.context("it has an edit")?;
        assert_eq!((tall.width, tall.height), (1080, 1920));
        let windows: Vec<_> = tall.tracks.iter().flat_map(|k| k.items.iter()).filter_map(|i| if let Item::Clip(c) = i { window(c) } else { None }).collect();
        assert_eq!(windows, [[550_000, 0, 316_406, 1_000_000]; 2], "inside the first Short's window");
        // A film with no edit: the copy's brief asks for the shape instead.
        let plain = root.join("Plain");
        fs::create_dir(&plain)?;
        fs::write(plain.join("brief.md"), "A film the chat writes.")?;
        assert_eq!(source(&plain)?, Source { edit: false, width: 0, height: 0, seconds: 0.0 });
        crate::library::scan(root)?;
        let (made, cut) = library_make_short_cut(root, "Plain", Some("Documentaries"), "Plain Short", &Plan { aspect: "1:1".into(), ..plan })?;
        assert!(cut.is_none());
        let brief = fs::read_to_string(made.film.context("a film")?.path.join("brief.md"))?;
        assert!(brief.contains("Make this film a 60-second Short with a 1:1 aspect ratio.") && !brief.contains("9:16"), "{brief}");
        Ok(())
    }

    #[test]
    fn public_operations_search_and_recents_share_one_index() -> Result<()> {
        use std::os::windows::process::CommandExt;
        // The host resolves its index under LOCALAPPDATA. A separate native process
        // isolates that setting without changing it on other Rust test threads.
        if std::env::var_os("RW_LIBRARY_WRAPPER_FIXTURE").is_none() {
            let appdata = tempfile::tempdir()?;
            let out = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "library_ops::tests::public_operations_search_and_recents_share_one_index",
                    "--nocapture",
                ])
                .env("LOCALAPPDATA", appdata.path())
                .env("RW_LIBRARY_WRAPPER_FIXTURE", "1")
                .creation_flags(0x0800_0000)
                .output()?;
            ensure!(
                out.status.success(),
                "{} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            ensure!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path();
        let project = root.join("Documentaries");
        let film = root.join("Opening");
        fs::create_dir(&project)?;
        fs::write(project.join("project.json"), "{}")?;
        fs::create_dir(&film)?;
        fs::write(
            film.join("brief.md"),
            "Short fixture for the public Library API.",
        )?;
        let id = windows_mutations::folder_id(&film)?;
        let pid = windows_mutations::folder_id(&project)?;
        let snapshot = crate::library::scan(root)?;
        let shown_project = snapshot
            .projects
            .iter()
            .find(|p| p.name == "Documentaries")
            .unwrap();
        assert_eq!(shown_project.selection_id, pid);
        let original_project = root.join("Original Documentaries");
        fs::rename(&project, &original_project)?;
        fs::create_dir(&project)?;
        fs::write(project.join("project.json"), "{}")?;
        assert!(
            library_move_selected(
                root,
                &id,
                &film,
                Some((&shown_project.selection_id, Path::new(&shown_project.path)))
            )
            .is_err()
        );
        assert!(
            library_move_selected(root, &id, &film, Some(("Documentaries", &project))).is_err()
        );
        assert!(
            film.is_dir()
                && !original_project.join("Opening").exists()
                && !project.join("Opening").exists()
        );
        fs::rename(&project, root.join("Replacement project"))?;
        fs::rename(&original_project, &project)?;
        let relocated = root.join("Original");
        fs::rename(&film, &relocated)?;
        fs::create_dir(&film)?;
        fs::write(film.join("brief.md"), "Replacement.")?;
        let replacement = windows_mutations::folder_id(&film)?;
        assert_ne!(replacement, id);
        for path in [&film, &relocated] {
            let stale_id = if path == &film { &id } else { &replacement };
            assert!(library_move_selected(root, stale_id, path, Some((&pid, &project))).is_err());
            assert!(library_rename_selected(root, stale_id, path, "Should stay").is_err());
            assert!(library_archive_selected(root, stale_id, path).is_err());
            assert!(library_restore_selected(root, stale_id, path).is_err());
        }
        for inactive in [id.as_str(), film.to_str().unwrap()] {
            assert!(library_move(root, inactive, Some(&pid)).is_err());
            assert!(library_rename(root, inactive, "Should stay").is_err());
            assert!(library_archive(root, inactive).is_err());
            assert!(library_restore(root, inactive).is_err());
        }
        assert!(!film.join("film.json").exists() && !relocated.join("film.json").exists());
        assert!(!project.join("Opening").exists() && !root.join("Should stay").exists());
        fs::rename(&film, root.join("Replacement"))?;
        fs::rename(&relocated, &film)?;
        crate::film::open(root, "Opening")?;
        let copied = library_duplicate(root, &id, Some(&pid), "Duplicate")?
            .film
            .unwrap();
        let short = library_make_short(root, "Opening", Some("Documentaries"), "Short")?
            .film
            .unwrap();
        assert_ne!(copied.id, short.id);
        assert!(fs::read_to_string(short.path.join("brief.md"))?.contains("60-second"));
        let found = library_search(
            root,
            &Filter {
                project: Some("Documentaries".into()),
                ..Default::default()
            },
        )?;
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|f| f.id == short.id));
        let moved = library_move_selected(root, &id, &film, Some((&pid, &project)))?
            .film
            .unwrap();
        assert_eq!(moved.id, id);
        let renamed = library_rename_selected(root, &id, &moved.path, "Final")?
            .film
            .unwrap();
        assert_eq!(renamed.name, "Final");
        assert!(
            library_archive_selected(root, &id, &renamed.path)?
                .film
                .unwrap()
                .archived
        );
        assert!(
            !library_restore_selected(root, &id, &renamed.path)?
                .film
                .unwrap()
                .archived
        );
        assert_eq!(
            library_recents(root)?
                .iter()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>(),
            vec![id.as_str()]
        );
        let confirmed_path = library_recents(root)?[0].path.clone();
        let confirmation = library_prepare_recycle(root, &id, &confirmed_path)?;
        assert!(
            library_recycle_confirmed(root, &confirmation)?
                .film
                .is_none()
        );
        assert!(library_recents(root)?.is_empty());
        Ok(())
    }
    #[test]
    fn indexed_changes_preserve_external_registration_and_recents() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let project = root.join("Campaign");
        let external = scratch.path().join("External film");
        let unregistered = scratch.path().join("Unregistered");
        fs::create_dir_all(&project)?;
        fs::create_dir(&external)?;
        fs::create_dir(&unregistered)?;
        fs::write(project.join("project.json"), br#"{"name":"Campaign"}"#)?;
        fs::write(
            external.join("brief.md"),
            "Temporary Library integration fixture",
        )?;
        let state = scratch.path().join("state");
        let mut index = Library::open(&root, &state)?;
        index.add_folder(&external)?;
        let id = windows_mutations::folder_id(&external)?;
        let pid = windows_mutations::folder_id(&project)?;
        index.touch(&id)?;
        for path in [
            r"\\server\share\folder",
            r"\rooted",
            r"C:relative",
            r"..\elsewhere",
        ] {
            assert_eq!(
                object_id(&root, path).unwrap_err().to_string(),
                "invalid Library selection"
            );
        }
        let bad = apply_indexed(
            &mut index,
            &root,
            &id,
            Some(&external),
            Edit::Move(Some((&pid, &unregistered))),
        );
        assert!(bad.is_err());
        assert!(external.exists());
        let moved = apply_indexed(
            &mut index,
            &root,
            &format!("@{id}"),
            Some(&external),
            Edit::Move(Some((&pid, &project))),
        )?
        .film
        .unwrap();
        assert_eq!(moved.id, id);
        let renamed = apply_indexed(
            &mut index,
            &root,
            &id,
            Some(&moved.path),
            Edit::Rename("Review cut"),
        )?
        .film
        .unwrap();
        assert_eq!(renamed.id, id);
        assert_eq!(
            renamed.path.canonicalize()?,
            project.join("Review cut").canonicalize()?
        );
        let archived = apply_indexed(
            &mut index,
            &root,
            &id,
            Some(&renamed.path),
            Edit::Archive(true),
        )?
        .film
        .unwrap();
        assert!(archived.archived);
        let restored = apply_indexed(
            &mut index,
            &root,
            &id,
            Some(&renamed.path),
            Edit::Archive(false),
        )?
        .film
        .unwrap();
        assert!(!restored.archived);
        let recent = Filter {
            view: Some("recent".into()),
            ..Default::default()
        };
        assert!(index.films(&recent)?.iter().any(|f| f.id == id));
        drop(index);
        let mut index = Library::open(&root, &state)?;
        index.rebuild()?;
        let saved: serde_json::Value =
            serde_json::from_reader(fs::File::open(state.join("library.json"))?)?;
        assert_eq!(
            Path::new(saved["external"][&id].as_str().unwrap()).canonicalize()?,
            renamed.path.canonicalize()?
        );
        assert!(saved["last_opened"][&id].as_i64().is_some());
        let copy = apply_indexed(
            &mut index,
            &root,
            &id,
            None,
            Edit::Copy {
                project: None,
                name: "Duplicate",
                short: false,
            },
        )?
        .film
        .unwrap();
        assert_ne!(copy.id, id);
        let selected_path = index.details(&id)?.path;
        let cleared = apply_indexed(&mut index, &root, &id, Some(&selected_path), Edit::Recycle)?;
        assert!(cleared.film.is_none());
        assert!(index.details(&id).is_err());
        assert!(index.films(&recent)?.iter().all(|f| f.id != id));
        let saved: serde_json::Value =
            serde_json::from_reader(fs::File::open(state.join("library.json"))?)?;
        assert!(saved["external"].get(&id).is_none() && saved["last_opened"].get(&id).is_none());
        Ok(())
    }
}

#[cfg(test)]
mod recycle_tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    /// (d) A film put back while another folder has its name stays where the Shell put it,
    /// readable, with a notice, and returns at the refresh after the name is free. The scratch
    /// folder has a user profile's kind of permissions (restore_tests).
    #[test]
    fn selection_marker_recycle_and_explorer_restore() -> Result<()> {
        let scratch = super::restore_tests::Scratch::new()?;
        let root = scratch.path().join("Library");
        let state = scratch.path().join("state");
        let project = root.join("Project");
        let original = project.join("Reelwright native restore fixture");
        fs::create_dir_all(&original)?;
        fs::write(project.join("project.json"), "{}")?;
        fs::write(original.join("film.json"), "{}")?;
        let notes = project.join("Notes");
        fs::create_dir(&notes)?;
        fs::write(notes.join("notes.txt"), "keep")?;
        let mut index = Library::open(&root, &state)?;
        index.add_folder(&original)?;
        let id = windows_mutations::folder_id(&original)?;
        index.touch(&id)?;
        let films = index.films(&Filter::default())?;
        ensure!(
            films.len() == 1 && films[0].id == id,
            "unmarked notes appeared as a film"
        );
        let saved = films[0].path.clone();
        let moved = project.join("Moved by Explorer");
        fs::rename(&original, &moved)?;
        fs::create_dir(&original)?;
        fs::write(
            original.join("brief.md"),
            "Independently created replacement",
        )?;
        let other = windows_mutations::folder_id(&original)?;
        ensure!(
            other != id
                && apply_indexed(&mut index, &root, &id, Some(&saved), Edit::Recycle).is_err()
        );
        ensure!(
            windows_mutations::folder_id(&original)? == other
                && windows_mutations::folder_id(&moved)? == id
        );
        let keep = project.join("Kept replacement");
        fs::rename(&original, &keep)?;
        fs::rename(&moved, &original)?;
        apply_indexed(&mut index, &root, &id, Some(&saved), Edit::Recycle)?;
        let bin = windows_mutations::moved_path(&saved, &id)?
            .context("selected identity missing from Bin")?;
        ensure!(studio_library::windows_ops::is_bin_payload(&bin));
        let registry: serde_json::Value =
            serde_json::from_slice(&fs::read(state.join("library.json"))?)?;
        let stage = PathBuf::from(
            registry["recycles"][&id]["stage"]
                .as_str()
                .context("missing staging record")?,
        );
        let staged = stage.join(original.file_name().unwrap());
        println!(
            "Native fixture {id}: selected Project/{}; Bin $Recycle.Bin/<user>/{}; Explorer Restore Project/{}/{}.",
            original.file_name().unwrap().to_string_lossy(),
            bin.file_name().unwrap().to_string_lossy(),
            stage.file_name().unwrap().to_string_lossy(),
            original.file_name().unwrap().to_string_lossy()
        );
        ensure!(registry["recycles"][&id]["bin_verified"] == true && !original.exists());
        fs::rename(&keep, &original)?;
        super::restore_tests::shell_restore(&bin)?;
        let start = Instant::now();
        while !staged.is_dir() && start.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(80));
        }
        ensure!(
            windows_mutations::folder_id(&staged)? == id,
            "Shell did not restore to the recorded staging name"
        );
        let library = crate::library::scan_index(&root, false, &mut index)?;
        ensure!(library.restore_conflicts.len() == 1);
        let conflict = &library.restore_conflicts[0];
        ensure!(
            fs::read_dir(&staged).is_ok() && fs::read_to_string(staged.join("film.json"))? == "{}",
            "the film kept beside its old name can't be read"
        );
        ensure!(
            conflict.reason == "original_name_occupied"
                && conflict.selection_id == id
                && conflict.name == "Reelwright native restore fixture"
                && Path::new(&conflict.original).canonicalize()? == original.canonicalize()?
                && Path::new(&conflict.restored).canonicalize()? == staged.canonicalize()?
        );
        let report = index.rebuild()?;
        ensure!(
            report["restore_conflicts"][0]["selection_id"] == id
                && report["restore_conflicts"][0]["reason"] == "original_name_occupied"
        );
        ensure!(
            windows_mutations::folder_id(&original)? == other
                && windows_mutations::folder_id(&staged)? == id
        );
        fs::rename(&original, &keep)?;
        drop(index);
        let mut reopened = Library::open(&root, &state)?;
        reopened.rebuild()?;
        ensure!(
            windows_mutations::folder_id(&original)? == id
                && windows_mutations::folder_id(&keep)? == other
        );
        ensure!(reopened.details(&id)?.id == id && !staged.exists() && !stage.exists());
        ensure!(fs::read_to_string(original.join("film.json"))? == "{}");
        let registry: serde_json::Value =
            serde_json::from_slice(&fs::read(state.join("library.json"))?)?;
        ensure!(
            registry["external"].get(&id).is_some() && registry["last_opened"].get(&id).is_some()
        );
        println!(
            "Only marked films indexed. Stale selection refused; replacement kept. Checked film ID in native Recycle Bin. Explorer restored to staging; conflict kept both folders; reopening returned the film to its original parent and recovered registration and recency."
        );
        Ok(())
    }
}

#[cfg(test)]
mod selection_tests;

#[cfg(test)]
mod restore_tests;
