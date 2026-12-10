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
            Err(e) => out.kept.push(KeptFilm { name: f.name.clone(), path: library::display(&f.path), why: e.detail }),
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
        !e.file_name().to_string_lossy().starts_with('.') && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) && studio_library::is_film(&path)
    })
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
            if f.project_id.is_none() && on_top && !out.iter().any(|o: &studio_library::Film| o.id == f.id) {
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

/// Move a film into a project named after it: the project of that name when there is one, else a
/// new one. When the film's own folder has that name (a film at the top of the Library), the new
/// project is made beside it under another name, the film moves in, and the project then takes the
/// name the film's folder left free. A project this made is taken away again, empty, when the move
/// fails. Returns the film's new folder and the project's folder name.
fn into_own_project(root: &Path, film_id: &str, film: &Path) -> StudioResult<(PathBuf, String)> {
    let name = film.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| StudioError::refused("That film has no folder name."))?;
    let want = library::plain_name(&name)?;
    let own = fs::canonicalize(film).ok();
    for n in 1..=100 {
        let folder = if n == 1 { want.clone() } else { library::plain_name(&format!("{want} {n}"))? };
        let dir = root.join(&folder);
        if own.is_some() && fs::canonicalize(&dir).ok() == own {
            return beside(root, film_id, film, &want);
        }
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                library::new_project_named(root, &folder, &folder)?;
                return match moved_into(root, film_id, film, &dir) {
                    Ok(to) => Ok((to, folder)),
                    Err(e) => {
                        library::remove_empty_project(&dir);
                        Err(e)
                    }
                };
            }
            // A project of that name, unless it holds a folder of the film's name already.
            Ok(meta) if library::is_project_folder(&dir, &meta) && fs::symlink_metadata(dir.join(&name)).is_err() => {
                return moved_into(root, film_id, film, &dir).map(|to| (to, folder));
            }
            Ok(_) => continue,
            Err(e) => return Err(StudioError::io(&format!("Looking at \"{folder}\" in the Library"), &e)),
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
}
