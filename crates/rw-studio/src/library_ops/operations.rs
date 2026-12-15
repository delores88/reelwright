use super::{disk, windows_mutations as win};
use studio_library::{is_film, read_metadata};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES};

#[derive(Debug, Clone)]
pub(super) enum FilmAction {
    Rename {
        name: String,
    },
    Move {
        project: PathBuf,
    },
    Duplicate {
        project: PathBuf,
        name: String,
        short: bool,
    },
    Archive {
        archived: bool,
    },
    Recycle,
}

fn checked_name(name: &str) -> Result<&str> {
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    ensure!(
        !name.is_empty()
            && name.len() <= 180
            && !name.starts_with('.')
            && !name.ends_with(['.', ' '])
            && !name
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
            && !device,
        "invalid folder name"
    );
    Ok(name)
}
fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("missing film folder")?)?;
    serde_json::to_writer_pretty(file.as_file_mut(), value)?;
    writeln!(file)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn film_lock(path: &Path) -> Result<File> {
    let file = disk::project_regular(path, true, false, true)?;
    file.try_lock().context("the film is in use")?;
    Ok(file)
}
fn meta_object(dir: &Path) -> Result<Value> {
    let existing = read_metadata(&dir.join("film.json"))?;
    if existing.is_null() {
        return Ok(json!({}));
    }
    ensure!(existing.is_object(), "film.json must be an object");
    Ok(existing)
}
/// Copy a film's folder. `depth` is 0 for the film itself. The film's `.reelwright/originals/`
/// is left out: its files are second names of the originals in `assets/` (rw_core::originals),
/// and `rw_core::originals::relink_copy` gives the copy its own afterwards.
fn copy_tree(source: &disk::ProjectDir, target: &disk::ProjectDir, depth: u32) -> Result<()> {
    let in_film_state = depth == 1
        && source
            .path()
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(".reelwright"));
    for entry in fs::read_dir(source.path())? {
        let e = entry?;
        let name = e.file_name();
        let meta = fs::symlink_metadata(e.path())?;
        ensure!(
            disk::cloud::eligible(&e.path(), &meta)?,
            "cannot copy a reparse point: {}",
            e.path().display()
        );
        if ["!directory-anchor", ".rw-film.lock", ".rw-stage.lock"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(*s))
        {
            continue;
        }
        if in_film_state && name.eq_ignore_ascii_case("originals") && meta.is_dir() {
            continue;
        }
        let to = target.path().join(&name);
        if meta.is_dir() {
            let nested = source.sub(Path::new(&name), false)?;
            fs::create_dir(&to)?;
            let target_child = target.sub(Path::new(&name), false)?;
            copy_tree(&nested, &target_child, depth + 1)?;
        } else {
            let _original = disk::project_regular(&e.path(), false, false, false)?;
            win::copy_new(&e.path(), &to)?;
        }
    }
    Ok(())
}
fn destination(project: &Path, source_id: &str) -> Result<disk::ProjectDir> {
    let held = disk::ProjectDir::root(project, false)?.for_publish()?;
    for ancestor in held.path().ancestors() {
        let dir = win::directory(ancestor, FILE_READ_ATTRIBUTES.0, 7)?;
        ensure!(
            win::id_for_handle(&dir)? != source_id,
            "destination is inside the source film"
        );
    }
    Ok(held)
}
fn stage_copy(
    source: disk::ProjectDir,
    project: &disk::ProjectDir,
    target: &Path,
    short: bool,
    id: &str,
    before_publish: impl FnOnce(&str) -> Result<()>,
) -> Result<String> {
    ensure!(!target.try_exists()?, "destination already exists");
    let staging = tempfile::Builder::new()
        .prefix(".rw-copy-")
        .tempdir_in(project.path())?;
    let staged = project
        .sub(
            Path::new(staging.path().file_name().context("staging folder name")?),
            false,
        )?
        .for_publish()?;
    let staged_id = win::folder_id(staged.path())?;
    copy_tree(&source, &staged, 0)?;
    rw_core::originals::relink_copy(source.path(), staged.path());
    // A source ancestor may also be the chosen destination directory.
    // Release its read-only directory handles before publishing the copy.
    drop(source);
    if short {
        let mut meta = meta_object(staging.path())?;
        meta["aspect_ratio"] = json!("9:16");
        meta["short"] =
            json!({"source_film_id":id,"target_duration_seconds":60,"aspect_ratio":"9:16"});
        meta["archived"] = json!(false);
        atomic_json(&staging.path().join("film.json"), &meta)?;
        let brief = staging.path().join("brief.md");
        let mut output = disk::project_regular(&brief, true, false, false)?;
        output.seek(SeekFrom::End(0))?;
        writeln!(
            output,
            "\n\n{SHORT_BRIEF}"
        )?;
        output.sync_all()?;
    }
    drop(staged);
    let handle = win::directory(staging.path(), FILE_READ_ATTRIBUTES.0 | DELETE.0, 3)?;
    ensure!(
        win::id_for_handle(&handle)? == staged_id,
        "staged film changed"
    );
    before_publish(&staged_id)?;
    win::rename_dir(&handle, target)?;
    // We moved the staged directory by its verified handle. Disarm cleanup of
    // the old pathname so a later user-created folder there cannot be removed.
    let _ = staging.keep();
    Ok(staged_id)
}

/// The sentence a Short's brief gets when the copy is made (`stage_copy`).
const SHORT_BRIEF: &str = "Make this film a 60-second vertical Short with a 9:16 aspect ratio.";

/// After a Short was cut by hand (0.9.2, `timeline::short`): its film.json and brief say the
/// shape and the part of the source film it really has, not the 60-second 9:16 default.
/// `cut` is what the edit's `short` key holds; none when the film has no edit to cut.
pub(super) fn short_made(dir: &Path, plan: &crate::timeline::short::Plan, cut: Option<&Value>) -> Result<()> {
    let aspect = plan.aspect.trim();
    let mut meta = meta_object(dir)?;
    meta["aspect_ratio"] = json!(aspect);
    meta["short"]["aspect_ratio"] = json!(aspect);
    let sentence = match cut {
        Some(c) => {
            let (from, to) = (c["from"].as_f64().unwrap_or(0.0), c["to"].as_f64().unwrap_or(0.0));
            meta["short"]["target_duration_seconds"] = json!(((to - from) * 100.0).round() / 100.0);
            meta["short"]["from_seconds"] = json!(from);
            meta["short"]["to_seconds"] = json!(to);
            meta["short"]["crop"] = c["crop"].clone();
            format!("This film is a {aspect} Short: {from:.1} s to {to:.1} s of the source film's edit, every shot through one crop window (the `crop` on each clip in edit/timeline.json). Keep that one window for the whole Short.")
        }
        None => format!("Make this film a 60-second Short with a {aspect} aspect ratio."),
    };
    atomic_json(&dir.join("film.json"), &meta)?;
    let brief = dir.join("brief.md");
    let text = fs::read_to_string(&brief).unwrap_or_default();
    let text = if text.contains(SHORT_BRIEF) { text.replace(SHORT_BRIEF, &sentence) } else { format!("{}\n\n{sentence}\n", text.trim_end()) };
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(&brief)?;
    Ok(())
}

pub(super) struct PublishedFilm {
    pub path: PathBuf,
    pub id: String,
}

impl PublishedFilm {
    pub fn indexed(&self, index: &studio_library::Library) -> Result<studio_library::Film> {
        index.selected_film(&self.id, &self.path)
    }
}

#[cfg(test)]
pub(super) fn apply(film: &Path, expected_id: &str, action: FilmAction) -> Result<Option<PathBuf>> {
    let scratch = tempfile::tempdir()?;
    let mut index = studio_library::Library::open(&scratch.path().join("library"), &scratch.path().join("state"))?;
    Ok(apply_indexed(film, expected_id, action, &mut index)?.map(|film| film.path))
}

pub(super) fn apply_indexed(film: &Path, expected_id: &str, action: FilmAction, index: &mut studio_library::Library) -> Result<Option<PublishedFilm>> {
    let parent = film.parent().context("film needs a parent directory")?;
    let parent = disk::ProjectDir::root(parent, false)?;
    let name = film.file_name().context("film needs a folder name")?;
    let film = parent.path().join(name);
    let moving = matches!(&action, FilmAction::Rename { .. } | FilmAction::Move { .. });
    let recycle = matches!(&action, FilmAction::Recycle);
    let source = win::directory(
        &film,
        FILE_READ_ATTRIBUTES.0
            | FILE_LIST_DIRECTORY.0
            | if moving || recycle { DELETE.0 } else { 0 },
        3,
    )?;
    ensure!(
        win::id_for_handle(&source)? == expected_id,
        "the selected film changed"
    );
    // The verified film is an existing child of this parent. Keep both object
    // handles; ancestor directories remain nonempty and cannot be retargeted.
    // This also avoids adding an anchor file beside an externally kept film.
    let parent_path = parent.path().to_path_buf();
    let _parent_pin = win::directory(&parent_path, FILE_LIST_DIRECTORY.0, 3)?;
    drop(parent);
    let locks = (
        film_lock(&film.join(".rw-film.lock"))?,
        film_lock(&film.join(".rw-stage.lock"))?,
    );
    ensure!(is_film(&film), "selected folder is not a film");
    match action {
        FilmAction::Rename { name } => {
            let target = parent_path.join(checked_name(&name)?);
            if target != film {
                // NTFS refuses a directory rename while any descendant is
                // open. The DELETE handle still identifies the film and keeps
                // a new coordinator from pinning it during the rename.
                drop(locks);
                win::rename_dir(&source, &target)?;
            }
            Ok(Some(PublishedFilm { path: target, id: expected_id.to_owned() }))
        }
        FilmAction::Move { project } => {
            let dest = destination(&project, expected_id)?;
            let target = dest.path().join(name);
            if target == film {
                return Ok(Some(PublishedFilm { path: film, id: expected_id.to_owned() }));
            }
            let dest_handle = win::directory(dest.path(), FILE_READ_ATTRIBUTES.0, 7)?;
            let id = if win::id_for_handle(&dest_handle)?
                .split_once('-')
                .map(|v| v.0)
                == expected_id.split_once('-').map(|v| v.0)
            {
                drop(locks);
                win::rename_dir(&source, &target)?;
                expected_id.to_owned()
            } else {
                drop(source);
                let held = disk::ProjectDir::root(&film, false)?;
                ensure!(
                    win::folder_id(&film)? == expected_id,
                    "source moved before copy"
                );
                index.check_move_available(expected_id)?;
                let copied_id = stage_copy(held, &dest, &target, false, expected_id, |copied_id| {
                    index.plan_move(expected_id, &film, copied_id, &target)
                })?;
                let actual = win::directory(&film, FILE_READ_ATTRIBUTES.0 | FILE_LIST_DIRECTORY.0 | DELETE.0, 3)?;
                ensure!(win::id_for_handle(&actual)? == expected_id, "source moved after copy");
                drop(locks);
                // Publication is durable before the source can enter the Bin.
                // Keep both identities on refusal; never delete the published copy on an ambiguous error.
                win::recycle_confirmed(index, actual, &film, expected_id)
                    .with_context(|| format!("move interrupted after copying to {}; the Library will reconcile the recorded identities", target.display()))?;
                copied_id
            };
            Ok(Some(PublishedFilm { path: target, id }))
        }
        FilmAction::Duplicate {
            project,
            name,
            short,
        } => {
            let name = checked_name(&name)?;
            let dest = destination(&project, expected_id)?;
            let target = dest.path().join(name);
            let held = disk::ProjectDir::root(&film, false)?;
            let id = stage_copy(held, &dest, &target, short, expected_id, |_| Ok(()))?;
            Ok(Some(PublishedFilm { path: target, id }))
        }
        FilmAction::Archive { archived } => {
            let held = disk::ProjectDir::root(&film, false)?.for_publish()?;
            let mut meta = meta_object(held.path())?;
            meta["archived"] = json!(archived);
            atomic_json(&held.path().join("film.json"), &meta)?;
            Ok(Some(PublishedFilm { path: film, id: expected_id.to_owned() }))
        }
        FilmAction::Recycle => {
            drop(locks);
            win::recycle_confirmed(index, source, &film, expected_id)?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (volume, file index, links) of a name.
    fn file_id(p: &Path) -> (u32, u64, u32) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let f = File::open(p).unwrap();
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: f is live and i is writable.
        assert_ne!(unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) }, 0);
        (i.dwVolumeSerialNumber, (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow), i.nNumberOfLinks)
    }

    /// A duplicated film's originals are paired in the copy as in the source (rw_core::originals):
    /// the copy holds one file per original, not a second full copy, and nothing in it reads as
    /// replaced; an original the source keeps but no longer has stays with the source.
    #[test]
    fn a_duplicate_pairs_its_own_originals_without_copying_them_twice() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let film = scratch.path().join("Draft");
        let (assets, store) = (film.join("assets"), film.join(".reelwright/originals"));
        fs::create_dir_all(&assets)?;
        fs::create_dir_all(&store)?;
        fs::write(film.join("brief.md"), "fixture")?;
        fs::write(film.join(".reelwright/notes.txt"), "the film's own state")?;
        fs::write(assets.join("take.wav"), b"the user's take")?;
        fs::hard_link(assets.join("take.wav"), store.join("take.wav"))?;
        let mut ro = fs::metadata(assets.join("take.wav"))?.permissions();
        ro.set_readonly(true);
        fs::set_permissions(assets.join("take.wav"), ro)?;
        // Deleted outside the app: only its second name is left.
        fs::write(store.join("gone.wav"), b"deleted by a chat")?;
        let id = win::folder_id(&film)?;
        let copy = apply(&film, &id, FilmAction::Duplicate { project: scratch.path().to_owned(), name: "Copy".into(), short: false })?.unwrap();

        let (asset, kept) = (copy.join("assets/take.wav"), copy.join(".reelwright/originals/take.wav"));
        assert_eq!(fs::read(&asset)?, b"the user's take");
        assert!(fs::metadata(&asset)?.permissions().readonly(), "the copy's original is read-only too");
        let (a, k) = (file_id(&asset), file_id(&kept));
        assert_eq!((a.0, a.1), (k.0, k.1), "the copy's second name is its own original");
        assert_eq!(a.2, 2, "one file, two names: no second full copy");
        assert_ne!(file_id(&assets.join("take.wav")).1, a.1, "the copy is not linked to the source");
        assert_eq!(file_id(&assets.join("take.wav")).2, 2, "the source's pair is as it was");
        assert!(!copy.join(".reelwright/originals/gone.wav").exists());
        assert!(store.join("gone.wav").exists());
        assert_eq!(fs::read_to_string(copy.join(".reelwright/notes.txt"))?, "the film's own state");
        Ok(())
    }

    #[test]
    fn linked_media_is_refused_before_a_copy_is_published() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let film = scratch.path().join("Draft");
        let inert = scratch.path().join("Inert");
        fs::create_dir(&film)?;
        fs::create_dir(&inert)?;
        fs::write(film.join("brief.md"), "fixture")?;
        fs::write(inert.join("sentinel.txt"), "inert")?;
        let setup = std::process::Command::new("cmd.exe")
            .current_dir(scratch.path())
            .args(["/d", "/c", "mklink", "/j", "Draft\\media", "Inert"])
            .output()?;
        ensure!(
            setup.status.success(),
            "could not prepare the local junction fixture"
        );
        let id = win::folder_id(&film)?;
        let error = apply(
            &film,
            &id,
            FilmAction::Duplicate {
                project: scratch.path().to_owned(),
                name: "Copy".into(),
                short: false,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("reparse point"), "{error}");
        assert!(!scratch.path().join("Copy").exists());
        assert_eq!(fs::read(inert.join("sentinel.txt"))?, b"inert");
        Ok(())
    }
    #[test]
    fn film_operations_preserve_identity_and_original_material() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("Original");
        let destination = scratch.path().join("Series");
        fs::create_dir(&source)?;
        fs::create_dir(&destination)?;
        fs::write(source.join("brief.md"), "Film about libraries.\n")?;
        fs::write(source.join("film.json"), br#"{"custom":"keep"}"#)?;
        let id = win::folder_id(&source)?;
        let renamed = apply(
            &source,
            &id,
            FilmAction::Rename {
                name: "First Cut".into(),
            },
        )?
        .unwrap();
        assert_eq!(win::folder_id(&renamed)?, id);
        assert_eq!(
            win::resolve_saved(&source, &id)?.unwrap().canonicalize()?,
            renamed.canonicalize()?
        );
        let moved = apply(
            &renamed,
            &id,
            FilmAction::Move {
                project: destination.clone(),
            },
        )?
        .unwrap();
        assert_eq!(win::folder_id(&moved)?, id);
        let busy = film_lock(&moved.join(".rw-film.lock"))?;
        assert!(apply(&moved, &id, FilmAction::Archive { archived: true }).is_err());
        drop(busy);
        apply(&moved, &id, FilmAction::Archive { archived: true })?;
        let meta = meta_object(&moved)?;
        assert_eq!(meta["archived"], true);
        assert_eq!(meta["custom"], "keep");
        let make_short = || FilmAction::Duplicate {
            project: destination.clone(),
            name: "Short".into(),
            short: true,
        };
        let short = apply(&moved, &id, make_short())?.unwrap();
        assert!(apply(&moved, &id, make_short()).is_err());
        let short_id = win::folder_id(&short)?;
        assert_ne!(short_id, id);
        assert!(fs::read_to_string(short.join("brief.md"))?.contains("60-second"));
        assert_eq!(
            fs::read_to_string(moved.join("brief.md"))?,
            "Film about libraries.\n"
        );
        apply(&short.canonicalize()?, &short_id, FilmAction::Recycle)?;
        assert!(!short.exists());
        let recycled = win::moved_path(&short, &short_id)?
            .context("cannot locate recycled fixture by its file ID")?;
        assert!(
            recycled
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("$Recycle.Bin")),
            "{recycled:?}"
        );
        assert!(win::resolve_saved(&short, &short_id)?.is_none());
        Ok(())
    }
}
