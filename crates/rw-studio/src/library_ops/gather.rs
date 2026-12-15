//! Every film in a project (0.9.2). A film kept at the top of the Library, outside every project
//! (made by an older version with "No project", or put there in Explorer), is moved into a project
//! with the Library's own Move ([`library_move_selected`]): one folder rename on the same disk,
//! checked by the folder's identity and refused while the film is in use. Nothing is copied, so
//! the film keeps its identity, its recent time, its chats and every asset inside its folder.
//!
//! Each film goes into a project named after itself. A Short made from a film goes where that film
//! is (film.json's `short.source_film_id`, written by Make a Short). A film that can't be moved stays
//! where it is, and the result says why.
use super::{library_move_selected, windows_mutations as win};
use crate::{Result as StudioResult, StudioError, library};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use studio_library::Filter;
use windows::Win32::Storage::FileSystem::{DELETE, FILE_READ_ATTRIBUTES};

/// What [`library_gather`] did: the films it moved, and the ones that stayed where they were.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Gathered {
    pub moved: Vec<GatheredFilm>,
    pub kept: Vec<KeptFilm>,
}

/// A film moved into a project: its folder before and after, and the project's folder name.
#[derive(Debug, Clone, Serialize)]
pub struct GatheredFilm {
    /// The folder's identity, the same before and after (the Library's selection_id).
    pub selection_id: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub project: String,
}

/// A film that stayed outside every project, and why, in words for the user.
#[derive(Debug, Clone, Serialize)]
pub struct KeptFilm {
    pub name: String,
    pub path: String,
    pub why: String,
}

/// Move every film at the top of the Library into a project. Cheap when there is none: one look
/// at the Library folder's own entries, without the index. Films registered from elsewhere on the
/// computer stay where the user keeps them.
pub fn library_gather(root: &Path) -> StudioResult<Gathered> {
    let mut out = Gathered::default();
    if !root.is_dir() || !film_on_top(root) {
        return Ok(out);
    }
    let strays = strays(root)?;
    // Films first, then Shorts, so a Short finds the project its film went to.
    let (shorts, films): (Vec<_>, Vec<_>) = strays.into_iter().partition(|f| short_source(&f.path).is_some());
    for f in films.iter().chain(shorts.iter()) {
        let to_source = short_source(&f.path).and_then(|id| project_of(root, &id));
        let moved = match to_source {
            Some((project_id, project_dir)) => moved_into(root, &f.id, &f.path, &project_dir).map(|to| (to, project_folder(&project_dir, &project_id))),
            None => into_own_project(root, &f.id, &f.path),
        };
        match moved {
            Ok((to, project)) => out.moved.push(GatheredFilm { selection_id: f.id.clone(), name: f.name.clone(), from: library::display(&f.path), to: library::display(&to), project }),
            Err(e) => out.kept.push(KeptFilm { name: f.name.clone(), path: library::display(&f.path), why: plain_why(e.detail) }),
        }
    }
    // Each new folder as the Library's scan will name it, so what the app keeps by path follows.
    if !out.moved.is_empty()
        && let Ok(mut index) = library::index_for(root)
        && index.rebuild().is_ok()
    {
        for m in &mut out.moved {
            if let Ok(row) = index.details(&m.selection_id) {
                m.to = library::display(&row.path);
            }
        }
    }
    Ok(out)
}

/// Why a film stayed, in words for the user. Windows refuses a folder's move while a file in it is
/// open without leave to delete (a video player, FFmpeg, Explorer's preview) or a process works in
/// it (a chat); the Library's own words for that name the stand-in project folder and an error code.
fn plain_why(detail: String) -> String {
    let refused = ["Access is denied", "being used by another process", "0x80070005", "0x80070020"];
    if refused.iter().any(|r| detail.contains(r)) {
        "A file in it is open in another program, or a chat is working in it, so Windows won't move its folder. Close that first.".to_owned()
    } else {
        detail
    }
}

/// Move one film the user selected (its row's identity and shown path) into a project named after
/// it (Library > Move to project > A new project named after it). Returns the film's new folder.
pub fn library_move_into_own_project(root: &Path, selection_id: &str, path: &Path) -> StudioResult<PathBuf> {
    let (to, _) = into_own_project(root, selection_id, path)?;
    // As the Library's scan names it, so what the app keeps by path follows.
    let scanned = library::index_for(root).ok().and_then(|mut index| {
        index.rebuild().ok()?;
        index.details(&selection_id.trim_start_matches('@').to_ascii_lowercase()).ok().map(|row| row.path)
    });
    Ok(scanned.unwrap_or(to))
}

/// Whether any folder directly in the Library is a film.
fn film_on_top(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        !e.file_name().to_string_lossy().starts_with('.') && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) && ours(&path)
    })
}

/// A film this app made or worked in: a film by the Library's own test (one of its marker files)
/// that also holds the app's own `.reelwright` folder, a real folder and not a link (the app makes
/// it when it makes a film, copies one in, or a chat first works in one). The Library can be any
/// folder the user picks (Documents, say): a folder there that only happens to hold a `state.json`
/// or a `brief.md` is listed as before, and is never moved.
fn ours(dir: &Path) -> bool {
    studio_library::is_film(dir) && fs::symlink_metadata(dir.join(".reelwright")).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// The films the index finds directly in the Library folder, archived ones too.
fn strays(root: &Path) -> StudioResult<Vec<studio_library::Film>> {
    let mut index = library::index_for(root)?;
    index.rebuild().map_err(super::studio_error)?;
    let top = fs::canonicalize(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    let mut out = Vec::new();
    for view in ["all", "archived"] {
        let filter = Filter { view: Some(view.into()), ..Filter::default() };
        for f in index.films(&filter).map_err(super::studio_error)? {
            let on_top = f.path.parent().and_then(|p| fs::canonicalize(p).ok()).is_some_and(|p| p == top);
            if f.project_id.is_none() && on_top && ours(&f.path) && !out.iter().any(|o: &studio_library::Film| o.id == f.id) {
                out.push(f);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

/// The film a Short was made from (Make a Short writes its folder identity in film.json).
fn short_source(film: &Path) -> Option<String> {
    let meta = studio_library::read_metadata(&film.join("film.json")).ok()?;
    meta["short"]["source_film_id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned)
}

/// The project a film is in now (its identity and folder), if it is in one.
fn project_of(root: &Path, film_id: &str) -> Option<(String, PathBuf)> {
    let mut index = library::index_for(root).ok()?;
    index.rebuild().ok()?;
    let project = index.details(film_id).ok()?.project_id?;
    index.projects().ok()?.into_iter().find(|p| p.id == project).map(|p| (p.id, p.path))
}

fn project_folder(dir: &Path, fallback: &str) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| fallback.to_owned())
}

/// Move a film into the project folder `project` with the Library's Move. Returns its new folder.
fn moved_into(root: &Path, film_id: &str, film: &Path, project: &Path) -> StudioResult<PathBuf> {
    let project_id = win::folder_id(project).map_err(|_| StudioError::refused("Could not identify the project for the film."))?;
    let change = library_move_selected(root, film_id, film, Some((&project_id, project)))?;
    change.film.map(|f| f.path).ok_or_else(|| StudioError::refused("The film moved, but the Library could not find it after. Refresh the Library."))
}

/// Move a film into a project named after it: the project that shows that name when there is one
/// (whatever its folder is called: Rename keeps the folder), else a new one. When the film's own
/// folder has that name (a film at the top of the Library), the new
/// project is made beside it under another name, the film moves in, and the project then takes the
/// name the film's folder left free. A project this made is taken away again, empty, when the move
/// fails. Returns the film's new folder and the project's folder name.
fn into_own_project(root: &Path, film_id: &str, film: &Path) -> StudioResult<(PathBuf, String)> {
    let name = film.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| StudioError::refused("That film has no folder name."))?;
    // A film's folder may be longer than a project's name can be (Rename allows 180 characters, Explorer more):
    // its project takes the first 100 characters.
    let want = library::plain_name(&name).or_else(|_| {
        let short: String = name.chars().take(100).collect();
        library::plain_name(short.trim_end_matches([' ', '.']))
    })?;
    let own = fs::canonicalize(film).ok();
    // A new project in the folder `folder`, shown as `shown`, with the film moved in.
    let made = |folder: String, shown: &str| -> StudioResult<(PathBuf, String)> {
        library::new_project_named(root, &folder, shown)?;
        let dir = root.join(&folder);
        match moved_into(root, film_id, film, &dir) {
            Ok(to) => Ok((to, folder)),
            Err(e) => {
                library::remove_empty_project(&dir);
                Err(e)
            }
        }
    };
    for n in 1..=100 {
        let shown = if n == 1 { want.clone() } else { library::plain_name(&format!("{want} {n}"))? };
        // The project that shows this name, whatever its folder is called (Rename keeps the folder),
        // unless it holds a folder of the film's name already.
        if let Some(folder) = library::project_showing(root, &shown, None) {
            let dir = root.join(&folder);
            if fs::symlink_metadata(dir.join(&name)).is_err() {
                return moved_into(root, film_id, film, &dir).map(|to| (to, folder));
            }
            continue;
        }
        let dir = root.join(&shown);
        if own.is_some() && fs::canonicalize(&dir).ok() == own {
            return beside(root, film_id, film, &want);
        }
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return made(shown.clone(), &shown),
            // A project renamed away from this name: no project shows it now, so a new one does, in the next free folder.
            Ok(meta) if library::is_project_folder(&dir, &meta) => return made(library::free_folder(root, &shown)?, &shown),
            Ok(_) => continue,
            Err(e) => return Err(StudioError::io(&format!("Looking at \"{shown}\" in the Library"), &e)),
        }
    }
    Err(StudioError::refused(format!("There are too many folders called \"{want}\" in the Library already.")))
}

/// The film at the top of the Library whose folder has the project's name: a project shown as
/// `want` is made under a free name beside it, the film moves in, then the project's folder is
/// renamed to `want`. If that rename can't be done the project keeps the other folder name and
/// still shows as `want`; nothing is lost either way.
fn beside(root: &Path, film_id: &str, film: &Path, want: &str) -> StudioResult<(PathBuf, String)> {
    let temp = (1..=100)
        .map(|n| if n == 1 { format!("{want} (project)") } else { format!("{want} (project {n})") })
        .find(|t| library::plain_name(t).is_ok() && fs::symlink_metadata(root.join(t)).is_err())
        .ok_or_else(|| StudioError::refused(format!("There are too many folders called \"{want} (project)\" in the Library already.")))?;
    library::new_project_named(root, &temp, want)?;
    let made = root.join(&temp);
    let inside = match moved_into(root, film_id, film, &made) {
        Ok(to) => to,
        Err(e) => {
            library::remove_empty_project(&made);
            return Err(e);
        }
    };
    let named = root.join(want);
    match rename_free(&made, &named) {
        Ok(()) => Ok((named.join(inside.file_name().unwrap_or_default()), want.to_owned())),
        Err(_) => Ok((inside, temp)),
    }
}

/// Rename a folder by its handle, never over anything already there.
fn rename_free(from: &Path, to: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(fs::symlink_metadata(to).is_err(), "something has that name now");
    let handle = win::directory(from, FILE_READ_ATTRIBUTES.0 | DELETE.0, 3)?;
    win::rename_dir(&handle, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Result, ensure};
    use std::process::Command;

    /// (volume, file index, links) of a file: the same numbers after a move mean nothing was copied.
    fn file_id(p: &Path) -> (u32, u64, u32) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let f = fs::File::open(p).unwrap();
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: f is live and i is writable.
        assert_ne!(unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) }, 0);
        (i.dwVolumeSerialNumber, (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow), i.nNumberOfLinks)
    }

    /// Every file under `dir`, relative, with its bytes (not the empty lock files a move leaves).
    fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if !e.file_name().to_string_lossy().starts_with(".rw-") {
                    out.push((p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// The host keeps its index under LOCALAPPDATA (studio_library::Library::for_root). Each test
    /// runs again as its own process with LOCALAPPDATA in a scratch folder, so no test touches the
    /// real index and no other Rust test thread sees the change.
    fn isolated(name: &str) -> Result<bool> {
        if std::env::var_os("RW_GATHER_FIXTURE").is_some() {
            return Ok(false);
        }
        use std::os::windows::process::CommandExt;
        let appdata = tempfile::tempdir()?;
        let out = Command::new(std::env::current_exe()?)
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env("LOCALAPPDATA", appdata.path())
            .env("RW_GATHER_FIXTURE", "1")
            .creation_flags(0x0800_0000)
            .output()?;
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        ensure!(out.status.success() && said.contains("1 passed"), "{said}");
        Ok(true)
    }

    fn film(dir: &Path, brief: &str) -> Result<()> {
        fs::create_dir_all(dir.join("assets"))?;
        fs::create_dir_all(dir.join("edit"))?;
        // As the app makes a film (rw_core::creative_files::prepare): its own folder inside.
        fs::create_dir_all(dir.join(".reelwright").join("creative"))?;
        fs::write(dir.join("brief.md"), brief)?;
        fs::write(dir.join("assets/take.mp4"), b"the user's footage")?;
        fs::write(dir.join("edit/timeline.json"), br#"{"items":[{"source":"assets/take.mp4"}]}"#)?;
        Ok(())
    }

    /// A Library from before 0.9.2: two films at the top (one archived, one with a Short made from
    /// it), a film already in a project, and a film kept elsewhere and registered. The move puts each
    /// top film into a project named after itself (the Short with its film), keeps every folder's
    /// identity and recent time, moves every asset without copying it, leaves the project film and
    /// the registered one alone, and a second run has nothing to do.
    #[test]
    fn films_on_top_move_into_projects_named_after_them() -> Result<()> {
        if isolated("library_ops::gather::tests::films_on_top_move_into_projects_named_after_them")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let launch = root.join("Launch video");
        let notes = root.join("Store notes");
        let short = root.join("Launch video Short");
        let kept = root.join("Retail").join("Shelf");
        let elsewhere = scratch.path().join("Kept elsewhere");
        film(&launch, "A launch film.")?;
        film(&notes, "Notes for the stores.")?;
        fs::write(notes.join("film.json"), r#"{"archived":true}"#)?;
        film(&kept, "Already in a project.")?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail"}"#)?;
        film(&elsewhere, "Registered from elsewhere.")?;
        let launch_id = win::folder_id(&launch)?;
        film(&short, "A launch film.\n\nMake this film a 60-second vertical Short.")?;
        fs::write(short.join("film.json"), format!(r#"{{"short":{{"source_film_id":"{launch_id}"}}}}"#))?;
        let (notes_id, short_id, kept_id) = (win::folder_id(&notes)?, win::folder_id(&short)?, win::folder_id(&kept)?);
        let before = file_id(&launch.join("assets/take.mp4"));
        let files = tree(&launch);
        {
            let mut index = library::index_for(&root)?;
            index.add_folder(&elsewhere)?;
            index.touch(&launch_id)?;
        }
        let recents = library::library_recents(&root)?;
        ensure!(recents.len() == 1 && recents[0].id == launch_id);

        let done = library_gather(&root)?;
        ensure!(done.kept.is_empty(), "kept: {:?}", done.kept);
        let mut moved: Vec<_> = done.moved.iter().map(|m| (m.name.as_str(), m.project.as_str())).collect();
        moved.sort();
        assert_eq!(moved, vec![("Launch video", "Launch video"), ("Launch video Short", "Launch video"), ("Store notes", "Store notes")]);

        let lib = library::scan(&root)?;
        let by = |id: &str| lib.films.iter().find(|f| f.selection_id.eq_ignore_ascii_case(id)).cloned().unwrap();
        let (l, s, n, k) = (by(&launch_id), by(&short_id), by(&notes_id), by(&kept_id));
        assert_eq!((l.project.as_deref(), s.project.as_deref(), n.project.as_deref(), k.project.as_deref()), (Some("Launch video"), Some("Launch video"), Some("Store notes"), Some("Retail")));
        assert!(n.archived, "the archived film stays archived");
        assert_eq!(fs::canonicalize(&l.path)?, fs::canonicalize(root.join("Launch video").join("Launch video"))?);
        assert_eq!(fs::canonicalize(&s.path)?, fs::canonicalize(root.join("Launch video").join("Launch video Short"))?);
        // The project shows the film's name, and its folder took that name once the film was inside.
        let p = lib.projects.iter().find(|p| p.id == "Launch video").unwrap();
        assert_eq!(p.name, "Launch video");
        ensure!(!root.join("Launch video (project)").exists(), "the project kept its stand-in name");
        // Every asset moved with its film, the same file (not a copy), and the edit still names it.
        let moved_dir = root.join("Launch video").join("Launch video");
        assert_eq!(tree(&moved_dir), files);
        assert_eq!(file_id(&moved_dir.join("assets/take.mp4")), before, "the footage is the same file, not a copy");
        // Recents follow the folder's identity.
        let recents = library::library_recents(&root)?;
        ensure!(recents.len() == 1 && recents[0].id == launch_id, "recent films after the move: {:?}", recents.iter().map(|f| &f.name).collect::<Vec<_>>());
        // The registered film stays where the user keeps it, and the project film where it was.
        ensure!(elsewhere.join("brief.md").is_file() && kept.join("brief.md").is_file());
        // Nothing is left at the top, and a second run has nothing to do.
        ensure!(lib.films.iter().filter(|f| f.project.is_none()).all(|f| f.name == "Kept elsewhere"));
        let again = library_gather(&root)?;
        ensure!(again.moved.is_empty() && again.kept.is_empty());
        Ok(())
    }

    /// A film in use (its stage lock held, as a make holds it) can't be moved: it stays where it is,
    /// whole, the result says why in plain words, and the project made for it is taken away again.
    /// Once it is free, the next run moves it.
    #[test]
    fn a_film_in_use_stays_where_it_is() -> Result<()> {
        if isolated("library_ops::gather::tests::a_film_in_use_stays_where_it_is")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let busy = root.join("Busy film");
        let free = root.join("Free film");
        film(&busy, "Being made.")?;
        film(&free, "Not being made.")?;
        let files = tree(&busy);
        let id = win::folder_id(&busy)?;
        let lock = fs::File::options().read(true).write(true).create(true).truncate(false).open(busy.join(".rw-stage.lock"))?;
        lock.lock()?;

        let done = library_gather(&root)?;
        assert_eq!(done.moved.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["Free film"]);
        assert_eq!(done.kept.len(), 1);
        let k = &done.kept[0];
        assert_eq!(k.name, "Busy film");
        ensure!(k.why.contains("in use"), "the reason: {}", k.why);
        // It stays, whole, with the same identity; no project was left behind for it.
        assert_eq!(win::folder_id(&busy)?, id);
        assert_eq!(tree(&busy), files);
        let left: Vec<_> = fs::read_dir(&root)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && n != "!directory-anchor").collect();
        let mut left = left;
        left.sort();
        assert_eq!(left, vec!["Busy film", "Free film"], "the folders at the top of the Library");
        ensure!(root.join("Free film").join("Free film").join("brief.md").is_file());

        drop(lock);
        let again = library_gather(&root)?;
        assert_eq!(again.moved.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["Busy film"]);
        ensure!(root.join("Busy film").join("Busy film").join("assets/take.mp4").is_file());
        Ok(())
    }

    /// A project of the film's name already there is used; a plain file of that name, or a project
    /// holding a film of that name already, is passed over for the next free name. Moving a film
    /// already in a project into one named after it works too (Library > Move to project).
    #[test]
    fn a_name_already_taken() -> Result<()> {
        if isolated("library_ops::gather::tests::a_name_already_taken")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        fs::create_dir_all(root.join("Retail"))?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail"}"#)?;
        film(&root.join("Retail").join("Shelf"), "In Retail.")?;
        film(&root.join("Counter").join("Counter"), "Its own project already.")?;
        fs::write(root.join("Counter").join("project.json"), r#"{"name":"Counter"}"#)?;
        fs::write(root.join("Aisle"), b"a plain file called Aisle")?;
        film(&root.join("Retail").join("Aisle"), "In Retail too.")?;
        film(&root.join("Retail").join("Counter"), "Another Counter.")?;
        let lib = library::scan(&root)?;
        let row = |name: &str| lib.films.iter().find(|f| f.name == name && f.project.as_deref() == Some("Retail")).cloned().unwrap();
        let shelf = row("Shelf");
        let to = library_move_into_own_project(&root, &shelf.selection_id, Path::new(&shelf.path))?;
        assert_eq!(fs::canonicalize(&to)?, fs::canonicalize(root.join("Shelf").join("Shelf"))?);
        let aisle = row("Aisle");
        let to = library_move_into_own_project(&root, &aisle.selection_id, Path::new(&aisle.path))?;
        assert_eq!(fs::canonicalize(&to)?, fs::canonicalize(root.join("Aisle 2").join("Aisle"))?);
        assert_eq!(fs::read(root.join("Aisle"))?, b"a plain file called Aisle");
        let counter = row("Counter");
        let to = library_move_into_own_project(&root, &counter.selection_id, Path::new(&counter.path))?;
        assert_eq!(fs::canonicalize(&to)?, fs::canonicalize(root.join("Counter 2").join("Counter"))?);
        assert_eq!(fs::read_to_string(root.join("Counter").join("Counter").join("brief.md"))?, "Its own project already.");
        assert_eq!(fs::read_to_string(to.join("brief.md"))?, "Another Counter.");
        Ok(())
    }

    /// The folders at the top of the Library (not the Library's own hidden ones).
    fn top(root: &Path) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && n != "!directory-anchor").collect();
        v.sort();
        v
    }

    /// A film the player or FFmpeg is reading (a file in it open without leave to delete, as a
    /// video player opens it), or one a chat's process is working in (its current folder): Windows
    /// refuses the folder's move, so the film stays where it is, whole, with no project left behind,
    /// and the next start moves it once it is free.
    #[test]
    fn a_film_with_a_file_open_or_a_process_in_it_stays_whole() -> Result<()> {
        if isolated("library_ops::gather::tests::a_film_with_a_file_open_or_a_process_in_it_stays_whole")? {
            return Ok(());
        }
        use std::os::windows::fs::OpenOptionsExt;
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let playing = root.join("Playing film");
        let chatting = root.join("Chatting film");
        film(&playing, "Its footage is in the player.")?;
        film(&chatting, "A chat works in it.")?;
        fs::create_dir_all(chatting.join("work"))?;
        let (files_p, files_c) = (tree(&playing), tree(&chatting));
        // FILE_SHARE_READ only.
        let reader = fs::OpenOptions::new().read(true).share_mode(1).open(playing.join("assets/take.mp4"))?;
        let mut process = Command::new("ping").args(["-n", "30", "127.0.0.1"]).current_dir(chatting.join("work")).stdout(std::process::Stdio::null()).spawn()?;
        std::thread::sleep(std::time::Duration::from_millis(500));

        let done = library_gather(&root);
        let _ = process.kill();
        let _ = process.wait();
        let done = done?;
        let mut kept: Vec<_> = done.kept.iter().map(|k| k.name.as_str()).collect();
        kept.sort();
        ensure!(done.moved.is_empty(), "moved while in use: {:?}", done.moved);
        assert_eq!(kept, vec!["Chatting film", "Playing film"]);
        for k in &done.kept {
            ensure!(k.why.contains("open in another program") && !k.why.contains("(project)") && !k.why.contains("0x8007"), "the reason is for the user: {}", k.why);
        }
        assert_eq!(top(&root), vec!["Chatting film", "Playing film"], "no project left behind");
        assert_eq!(tree(&playing), files_p);
        assert_eq!(tree(&chatting), files_c);

        drop(reader);
        let again = library_gather(&root)?;
        ensure!(again.kept.is_empty(), "kept once free: {:?}", again.kept);
        assert_eq!(again.moved.len(), 2);
        assert_eq!(top(&root), vec!["Chatting film", "Playing film"]);
        assert_eq!(tree(&root.join("Playing film").join("Playing film")), files_p);
        assert_eq!(tree(&root.join("Chatting film").join("Chatting film")), files_c);
        Ok(())
    }

    /// A film kept where it is (in use) at several starts in a row: each start leaves the Library
    /// exactly as it was, with no "(project)" or "2" folders piling up, and says the same each time.
    #[test]
    fn starts_while_a_film_is_in_use_add_nothing() -> Result<()> {
        if isolated("library_ops::gather::tests::starts_while_a_film_is_in_use_add_nothing")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let busy = root.join("Busy film");
        film(&busy, "Being made.")?;
        fs::create_dir_all(root.join("Retail"))?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail"}"#)?;
        film(&root.join("Retail").join("Shelf"), "In Retail.")?;
        let lock = fs::File::options().read(true).write(true).create(true).truncate(false).open(busy.join(".rw-stage.lock"))?;
        lock.lock()?;
        let before = top(&root);
        for start in 1..=3 {
            let done = library_gather(&root)?;
            ensure!(done.moved.is_empty() && done.kept.len() == 1, "start {start}: {done:?}");
            assert_eq!(top(&root), before, "start {start}");
        }
        drop(lock);
        let done = library_gather(&root)?;
        assert_eq!(done.moved.len(), 1);
        assert_eq!(top(&root), vec!["Busy film", "Retail"]);
        let again = library_gather(&root)?;
        ensure!(again.moved.is_empty() && again.kept.is_empty());
        assert_eq!(top(&root), vec!["Busy film", "Retail"]);
        Ok(())
    }

    /// Long paths: a film whose deepest file is near Windows' 260-character limit before the move
    /// (past it after, one folder deeper) moves whole and its files still read; a film whose name is
    /// longer than a project's can be (140 characters) moves into a project named with its first 100,
    /// its new folder past 260 characters. (As first built, that film stayed at the top at every
    /// start: "cannot be a folder name: it is longer than 120 characters", then, with the name cut,
    /// "The filename or extension is too long".)
    #[test]
    fn films_with_long_paths_move_whole() -> Result<()> {
        if isolated("library_ops::gather::tests::films_with_long_paths_move_whole")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let deep = root.join("Deep film");
        film(&deep, "Deep assets.")?;
        let base = deep.join("assets");
        let room = 256usize.saturating_sub(base.as_os_str().len() + 1 + "take-near-the-limit.mp4".len() + 1);
        let mut dir = base.clone();
        let mut left = room;
        while left > 0 {
            let n = left.min(40);
            let part = "d".repeat(n.saturating_sub(1).max(1));
            dir = dir.join(&part);
            left = left.saturating_sub(part.len() + 1);
        }
        fs::create_dir_all(&dir)?;
        let deepest = dir.join("take-near-the-limit.mp4");
        fs::write(&deepest, b"deep footage")?;
        ensure!(deepest.as_os_str().len() < 260 && deepest.as_os_str().len() > 251, "deepest file: {} characters", deepest.as_os_str().len());
        let rel = deepest.strip_prefix(&deep)?.to_path_buf();
        let long_name = "L".repeat(140);
        let long = root.join(&long_name);
        film(&long, "A long name.")?;
        let (files_deep, files_long) = (tree(&deep), tree(&long));

        let done = library_gather(&root)?;
        let moved_deep = root.join("Deep film").join("Deep film");
        ensure!(done.moved.iter().any(|m| m.name == "Deep film"), "the deep film: {done:?}");
        let after = moved_deep.join(&rel);
        ensure!(after.as_os_str().len() > 260, "{} characters after the move", after.as_os_str().len());
        assert_eq!(fs::read(&after)?, b"deep footage");
        assert_eq!(tree(&moved_deep), files_deep);
        // Its project takes the first 100 characters of its name (a project's name is at most 120).
        let project = "L".repeat(100);
        let moved_long = root.join(&project).join(&long_name);
        ensure!(done.moved.iter().any(|m| m.name == long_name && m.project == project), "the long-named film: {done:?}");
        ensure!(moved_long.as_os_str().len() > 260, "{} characters", moved_long.as_os_str().len());
        assert_eq!(tree(&moved_long), files_long);
        assert_eq!(top(&root), vec!["Deep film".to_owned(), project], "the projects at the top of the Library");
        Ok(())
    }

    /// A Short an older version left at the top whose film is already in a project joins that
    /// project; a Short whose film is gone goes into a project named after itself.
    #[test]
    fn a_short_joins_its_films_project_or_its_own() -> Result<()> {
        if isolated("library_ops::gather::tests::a_short_joins_its_films_project_or_its_own")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        let shelf = root.join("Retail").join("Shelf");
        film(&shelf, "In Retail.")?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail"}"#)?;
        let shelf_id = win::folder_id(&shelf)?;
        let short = root.join("Shelf Short");
        film(&short, "Shelf, as a Short.")?;
        fs::write(short.join("film.json"), format!(r#"{{"short":{{"source_film_id":"{shelf_id}"}}}}"#))?;
        let orphan = root.join("Orphan Short");
        film(&orphan, "Its film was deleted.")?;
        fs::write(orphan.join("film.json"), r#"{"short":{"source_film_id":"0-0-gone"}}"#)?;
        let done = library_gather(&root)?;
        ensure!(done.kept.is_empty(), "{done:?}");
        let mut moved: Vec<_> = done.moved.iter().map(|m| (m.name.as_str(), m.project.as_str())).collect();
        moved.sort();
        assert_eq!(moved, vec![("Orphan Short", "Orphan Short"), ("Shelf Short", "Retail")]);
        ensure!(root.join("Retail").join("Shelf Short").join("brief.md").is_file());
        ensure!(root.join("Orphan Short").join("Orphan Short").join("brief.md").is_file());
        Ok(())
    }

    /// A Library at a place the user chose on another drive (Settings > Library location, such as
    /// D:\Films; its index stays under LOCALAPPDATA on C:), named with another case and a
    /// trailing backslash: the films at its top move into projects inside it, and a film registered
    /// from elsewhere stays where it is. Needs RW_LIBRARY_TEST_SECOND_VOLUME, a scratch folder on
    /// another NTFS volume; skipped without it.
    #[test]
    fn a_library_chosen_on_another_drive() -> Result<()> {
        let Some(other) = std::env::var_os("RW_LIBRARY_TEST_SECOND_VOLUME") else { return Ok(()) };
        if isolated("library_ops::gather::tests::a_library_chosen_on_another_drive")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir_in(PathBuf::from(other))?;
        let real = scratch.path().join("Reelwright");
        film(&real.join("Loose"), "At the top.")?;
        let elsewhere = scratch.path().join("Kept elsewhere");
        film(&elsewhere, "Registered from elsewhere.")?;
        let root = PathBuf::from(format!("{}\\", real.to_string_lossy().to_uppercase()));
        library::index_for(&root)?.add_folder(&elsewhere)?;
        let done = library_gather(&root)?;
        ensure!(done.kept.is_empty() && done.moved.len() == 1, "{done:?}");
        ensure!(real.join("Loose").join("Loose").join("brief.md").is_file(), "moved inside the Library itself");
        ensure!(elsewhere.join("brief.md").is_file() && !real.join("Kept elsewhere").exists());
        let lib = library::scan(&root)?;
        ensure!(lib.films.iter().any(|f| f.name == "Loose" && f.project.as_deref() == Some("Loose")), "{:?}", lib.films.iter().map(|f| (&f.name, &f.project)).collect::<Vec<_>>());
        let again = library_gather(&root)?;
        ensure!(again.moved.is_empty() && again.kept.is_empty());
        Ok(())
    }

    /// Duplicate, Make a Short and Add existing folder with no project named (a film kept elsewhere
    /// and registered, which is in none) each land in a project named after the new film, never at
    /// the top of the Library; the Short knows the film it was made from.
    #[test]
    fn copies_with_no_project_land_in_a_project() -> Result<()> {
        if isolated("library_ops::gather::tests::copies_with_no_project_land_in_a_project")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        fs::create_dir_all(&root)?;
        let elsewhere = scratch.path().join("Kept elsewhere");
        film(&elsewhere, "Registered from elsewhere.")?;
        let id = win::folder_id(&elsewhere)?;
        library::index_for(&root)?.add_folder(&elsewhere)?;
        let copy = super::super::library_duplicate(&root, &id, None, "Kept copy")?.film.unwrap();
        assert_eq!(fs::canonicalize(&copy.path)?, fs::canonicalize(root.join("Kept copy").join("Kept copy"))?);
        let short = super::super::library_make_short(&root, &id, None, "Kept Short")?.film.unwrap();
        assert_eq!(fs::canonicalize(&short.path)?, fs::canonicalize(root.join("Kept Short").join("Kept Short"))?);
        let meta = studio_library::read_metadata(&short.path.join("film.json"))?;
        assert_eq!(meta["short"]["source_film_id"].as_str(), Some(id.as_str()));
        let added = crate::intake::add_folder(&root, &elsewhere, None)?;
        assert_eq!(fs::canonicalize(&added.path)?, fs::canonicalize(root.join("Kept elsewhere").join("Kept elsewhere"))?);
        ensure!(root.join("Kept elsewhere").join("project.json").is_file());
        let lib = library::scan(&root)?;
        let loose: Vec<_> = lib.films.iter().filter(|f| f.project.is_none()).map(|f| f.name.clone()).collect();
        assert_eq!(loose, vec!["Kept elsewhere".to_owned()], "only the registered original is outside a project");
        let again = library_gather(&root)?;
        ensure!(again.moved.is_empty() && again.kept.is_empty(), "{again:?}");
        Ok(())
    }

    /// Every folder and file under `dir` with its kind, size and modified time.
    fn stamps(dir: &Path) -> Vec<(String, bool, u64, std::time::SystemTime)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let m = fs::symlink_metadata(&p).unwrap();
                out.push((p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), m.is_dir(), if m.is_dir() { 0 } else { m.len() }, m.modified().unwrap()));
                if m.is_dir() {
                    stack.push(p);
                }
            }
        }
        out.sort();
        out
    }

    /// The Library can be any folder the user picks (Documents, say). A folder at its top that only
    /// looks like a film (it holds a `state.json`, `brief.md`, `script.json` or `film.json` of the
    /// user's own, with none of the app's own folder inside) is not this app's film: it stays where
    /// it is at every start, untouched, with no project made for it and nothing said about it. A
    /// film the app made, beside them, moves.
    #[test]
    fn a_folder_that_only_looks_like_a_film_stays_put() -> Result<()> {
        if isolated("library_ops::gather::tests::a_folder_that_only_looks_like_a_film_stays_put")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Documents");
        for (folder, marker, text) in [("Web app", "state.json", r#"{"count":1}"#), ("Client brief", "brief.md", "A brief for a brochure."), ("Screenplay", "script.json", "[]"), ("Home movies", "film.json", r#"{"reel":8}"#)] {
            fs::create_dir_all(root.join(folder).join("src"))?;
            fs::write(root.join(folder).join(marker), text)?;
            fs::write(root.join(folder).join("src").join("notes.txt"), "the user's own")?;
        }
        // A look-alike whose `.reelwright` is a plain file, not the app's folder.
        fs::create_dir_all(root.join("Odd one"))?;
        fs::write(root.join("Odd one").join("brief.md"), "x")?;
        fs::write(root.join("Odd one").join(".reelwright"), "a file of that name")?;
        let alike = ["Client brief", "Home movies", "Odd one", "Screenplay", "Web app"];
        let before: Vec<_> = alike.iter().map(|f| (win::folder_id(&root.join(f)).unwrap(), stamps(&root.join(f)))).collect();

        // With only look-alikes there, a start does nothing at all.
        let done = library_gather(&root)?;
        ensure!(done.moved.is_empty() && done.kept.is_empty(), "look-alikes only: {done:?}");
        assert_eq!(top(&root), alike.iter().map(|s| s.to_string()).collect::<Vec<_>>());

        // With a film the app made beside them, only that film moves.
        film(&root.join("Real film"), "Made by the app.")?;
        for start in 1..=2 {
            let done = library_gather(&root)?;
            ensure!(done.kept.is_empty(), "start {start}: {done:?}");
            assert_eq!(done.moved.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), if start == 1 { vec!["Real film"] } else { vec![] }, "start {start}");
            let mut want: Vec<String> = alike.iter().map(|s| s.to_string()).collect();
            want.insert(3, "Real film".into());
            assert_eq!(top(&root), want, "start {start}: the top of the folder");
            let after: Vec<_> = alike.iter().map(|f| (win::folder_id(&root.join(f)).unwrap(), stamps(&root.join(f)))).collect();
            assert_eq!(after, before, "start {start}: the look-alike folders are untouched");
        }
        ensure!(root.join("Real film").join("Real film").join("brief.md").is_file());
        Ok(())
    }

    /// A Library that already keeps its films in projects (project folders each holding film
    /// folders, with and without a project.json, an archived film, an empty project, a loose file
    /// at the top): every start leaves it exactly as it is. Nothing moves, nothing is made, and no
    /// folder's or file's modified time changes.
    #[test]
    fn a_library_of_projects_is_left_exactly_as_it_is() -> Result<()> {
        if isolated("library_ops::gather::tests::a_library_of_projects_is_left_exactly_as_it_is")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        film(&root.join("Retail").join("Shelf"), "In Retail.")?;
        film(&root.join("Retail").join("Counter"), "In Retail too.")?;
        fs::write(root.join("Retail").join("Counter").join("film.json"), r#"{"archived":true}"#)?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail stores","color":"c3","archived":false}"#)?;
        // A project made in Explorer: no project.json.
        film(&root.join("Planning").join("Week in review"), "In Planning.")?;
        film(&root.join("Planning").join("Week in review Short"), "A Short.")?;
        fs::create_dir_all(root.join("Empty project"))?;
        fs::write(root.join("Empty project").join("project.json"), r#"{"name":"Empty project"}"#)?;
        // A project named as one of its films, and a plain file at the top.
        film(&root.join("Launch").join("Launch"), "Its own project.")?;
        fs::write(root.join("notes.txt"), "the user's notes")?;
        let ids: Vec<_> = ["Retail", "Retail/Shelf", "Retail/Counter", "Planning", "Planning/Week in review", "Launch", "Launch/Launch", "Empty project"].iter().map(|f| win::folder_id(&root.join(f)).unwrap()).collect();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let before = stamps(&root);
        for start in 1..=3 {
            let done = library_gather(&root)?;
            ensure!(done.moved.is_empty() && done.kept.is_empty(), "start {start}: {done:?}");
            assert_eq!(stamps(&root), before, "start {start}: nothing in the Library changed");
        }
        let after: Vec<_> = ["Retail", "Retail/Shelf", "Retail/Counter", "Planning", "Planning/Week in review", "Launch", "Launch/Launch", "Empty project"].iter().map(|f| win::folder_id(&root.join(f)).unwrap()).collect();
        assert_eq!(after, ids, "every folder is the same folder");
        // The Library's own read after the start's move finds every film in its project, and changes
        // none of the user's files either.
        let lib = library::scan(&root)?;
        ensure!(lib.films.len() == 5 && lib.films.iter().all(|f| f.project.is_some()), "{:?}", lib.films.iter().map(|f| (&f.name, &f.project)).collect::<Vec<_>>());
        let own = |name: &str| name.rsplit('/').next().is_some_and(|n| n.starts_with(".rw-") || n == "!directory-anchor");
        let left: Vec<_> = stamps(&root).into_iter().filter(|s| !own(&s.0)).collect();
        let was: Vec<_> = before.iter().filter(|s| !own(&s.0)).cloned().collect();
        let changed: Vec<_> = left.iter().filter(|s| !was.contains(s)).map(|s| s.0.clone()).chain(was.iter().filter(|s| !left.contains(s)).map(|s| format!("was: {}", s.0))).collect();
        ensure!(changed.is_empty(), "the Library's read changed: {changed:?}");
        Ok(())
    }

    /// From review: Rename keeps a project's folder, so "a project named after the film" is the one
    /// that shows the film's name. A film at the top called as a renamed project now shows goes into
    /// that project at the start (as first built, a second project showing the same name was made);
    /// a film called as the folder the renamed project kept gets a new project that shows its name,
    /// in the next free folder (as first built it went into the renamed project).
    #[test]
    fn a_renamed_project_is_the_one_that_shows_the_name() -> Result<()> {
        if isolated("library_ops::gather::tests::a_renamed_project_is_the_one_that_shows_the_name")? {
            return Ok(());
        }
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("Library");
        // "Spring campaign" renamed to "Summer campaign" (its folder stays), holding a film called "Spring campaign".
        film(&root.join("Spring campaign").join("Teaser"), "In the renamed project.")?;
        fs::write(root.join("Spring campaign").join("project.json"), r#"{"name":"Summer campaign","color":"c3","archived":false}"#)?;
        film(&root.join("Retail").join("Spring campaign"), "A film called as the folder the renamed project kept.")?;
        fs::write(root.join("Retail").join("project.json"), r#"{"name":"Retail"}"#)?;
        film(&root.join("Summer campaign"), "At the top, called as the renamed project shows.")?;

        let done = library_gather(&root)?;
        ensure!(done.kept.is_empty(), "kept: {:?}", done.kept);
        assert_eq!(done.moved.iter().map(|m| (m.name.as_str(), m.project.as_str())).collect::<Vec<_>>(), vec![("Summer campaign", "Spring campaign")]);
        assert_eq!(fs::read_to_string(root.join("Spring campaign").join("Summer campaign").join("brief.md"))?, "At the top, called as the renamed project shows.");
        assert_eq!(top(&root), vec!["Retail", "Spring campaign"], "no second project showing \"Summer campaign\"");

        let lib = library::scan(&root)?;
        let row = lib.films.iter().find(|f| f.name == "Spring campaign" && f.project.as_deref() == Some("Retail")).cloned().unwrap();
        let to = library_move_into_own_project(&root, &row.selection_id, Path::new(&row.path))?;
        assert_eq!(fs::canonicalize(&to)?, fs::canonicalize(root.join("Spring campaign 2").join("Spring campaign"))?);
        let lib = library::scan(&root)?;
        let mut shown: Vec<_> = lib.projects.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
        shown.sort();
        assert_eq!(shown, vec![("Retail", "Retail"), ("Spring campaign", "Summer campaign"), ("Spring campaign 2", "Spring campaign")]);
        ensure!(root.join("Spring campaign").join("Teaser").join("brief.md").is_file() && !root.join("Spring campaign").join("Spring campaign").exists());
        Ok(())
    }
}
