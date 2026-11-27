//! Rebuildable local catalog of Reelwright project and film folders.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub mod design;
#[allow(dead_code)]
#[path = "../../rw-components/src/disk.rs"]
mod disk;
mod move_journal;
mod recycle_journal;
mod scan;
#[doc(hidden)]
pub use scan::{FILM_MARKERS, is_film, metadata as read_metadata};
pub mod windows_ops;

#[derive(Clone, Debug, Serialize)]
pub struct RestoreConflict {
    pub selection_id: String,
    pub original: PathBuf,
    pub restored: PathBuf,
    pub reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub projects: usize,
    pub films: usize,
    pub unavailable: Vec<PathBuf>,
    pub restore_conflicts: Vec<RestoreConflict>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Project {
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub color_tag: Option<String>,
    pub brand_kit: Option<Value>,
    pub archived: bool,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Asset {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub modified: i64,
    pub label: Option<String>,
    pub description: Option<String>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Film {
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub status: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub scenes: usize,
    #[serde(default)]
    pub edited_ms: u64,
    pub needs_you: bool,
    pub archived: bool,
    pub duration_seconds: Option<f64>,
    pub edited: i64,
    pub rendered_on: Option<String>,
    pub bytes: u64,
    pub poster: Option<String>,
    pub assets: Vec<Asset>,
    pub published: Vec<Value>,
    pub tags: Vec<String>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub query: Option<String>,
    pub project: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub view: Option<String>,
    pub sort: Option<String>,
    pub descending: bool,
}
#[derive(Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    recycles: BTreeMap<String, recycle_journal::RecycleRecord>,
    #[serde(default)]
    external: BTreeMap<String, PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    moves: BTreeMap<String, move_journal::MoveRecord>,
    #[serde(default)]
    last_opened: BTreeMap<String, i64>,
}
pub struct Library {
    db: Connection,
    root: PathBuf,
    settings_path: PathBuf,
    _root: disk::ProjectDir,
    _state: disk::Dir,
    _lock: File,
}
fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    serde_json::to_writer_pretty(&mut f, value)?;
    writeln!(f)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}

fn library_state_path(id: &str) -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?)
            .join("DeloresStudio/Reelwright/library")
            .join(id),
    )
}

/// One guard serializes scans, folder changes and published design definitions.
fn lock_library_state(state: &Path) -> Result<(disk::Dir, File)> {
    let state = disk::Dir::root(state, true)?.for_publish()?;
    let lock = disk::regular(&state.path().join("library.lock"), true, false, true)?;
    lock.lock()?;
    Ok((state, lock))
}

impl Library {
    pub fn for_root(root: &Path) -> Result<Self> {
        let folder = disk::ProjectDir::root(root, true)?;
        let id = windows_ops::folder_id(folder.path())?;
        let state = library_state_path(&id)?;
        Self::open_pinned(folder, &state)
    }
    pub fn open(root: &Path, state: &Path) -> Result<Self> {
        Self::open_pinned(disk::ProjectDir::root(root, true)?, state)
    }
    // Keep the same root used to derive its registry key through recovery and scanning.
    fn open_pinned(root: disk::ProjectDir, state: &Path) -> Result<Self> {
        let (state, lock) = lock_library_state(state)?;
        let path = state.path().join("index.sqlite3");
        let _db_file = disk::regular(&path, true, false, true)?;
        let db = Connection::open(&path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS films(id TEXT PRIMARY KEY, data TEXT NOT NULL, last_opened INTEGER);
            CREATE INDEX IF NOT EXISTS films_project ON films(json_extract(data,'$.project_id'));
            CREATE INDEX IF NOT EXISTS films_edited ON films(json_extract(data,'$.edited'));")?;
        let mut index = Self {
            db,
            root: root.path().to_owned(),
            settings_path: state.path().join("library.json"),
            _root: root,
            _state: state,
            _lock: lock,
        };
        index.recover_recycles()?;
        index.recover_moves()?;
        Ok(index)
    }
    fn settings(&self) -> Result<Settings> {
        let v = scan::metadata(&self.settings_path)?;
        Ok(if v.is_null() {
            Settings::default()
        } else {
            serde_json::from_value(v)?
        })
    }
    pub fn add_folder(&mut self, path: &Path) -> Result<Value> {
        let _pin = disk::ProjectDir::root(path, false)?;
        let path = fs::canonicalize(path)?;
        ensure!(
            scan::is_film(&path) || path.join("project.json").is_file(),
            "select a Reelwright film or project folder"
        );
        let mut s = self.settings()?;
        s.external.insert(windows_ops::folder_id(&path)?, path);
        atomic_json(&self.settings_path, &s)?;
        self.rebuild()
    }
    pub fn rebuild(&mut self) -> Result<Value> {
        Ok(serde_json::to_value(self.scan_report()?)?)
    }
    pub fn scan_report(&mut self) -> Result<ScanReport> {
        self.recover_recycles()?;
        self.recover_moves()?;
        self.rebuild_index()
    }
    pub(crate) fn rebuild_index(&mut self) -> Result<ScanReport> {
        let mut settings = self.settings()?;
        let mut sources = scan::folders(&self.root)?;
        let mut unavailable = Vec::new();
        for (id, path) in &mut settings.external {
            if let Some(found) = windows_ops::resolve_saved(path, id)? {
                *path = found.clone();
                sources.push(found);
            } else {
                unavailable.push(path.clone());
            }
        }
        let mut seen = HashSet::new();
        let mut projects = BTreeMap::new();
        let mut films = BTreeMap::new();
        for path in sources {
            if !seen.insert(windows_ops::folder_id(&path)?) {
                continue;
            }
            if scan::is_film(&path) {
                let film = scan::film(&path, None)?;
                films.entry(film.id.clone()).or_insert(film);
            } else {
                let p = scan::project(&path)?;
                for child in scan::folders(&path)? {
                    if !scan::is_film(&child) {
                        continue;
                    }
                    let film = scan::film(&child, Some(&p))?;
                    films.insert(film.id.clone(), film);
                }
                projects.insert(p.id.clone(), p);
            }
        }
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM films", [])?;
        tx.execute("DELETE FROM projects", [])?;
        for p in projects.values() {
            tx.execute(
                "INSERT INTO projects VALUES(?1,?2)",
                params![p.id, serde_json::to_string(p)?],
            )?;
        }
        for film in films.values() {
            tx.execute(
                "INSERT INTO films VALUES(?1,?2,?3)",
                params![
                    film.id,
                    serde_json::to_string(film)?,
                    settings.last_opened.get(&film.id)
                ],
            )?;
        }
        tx.commit()?;
        atomic_json(&self.settings_path, &settings)?;
        Ok(ScanReport {
            projects: projects.len(),
            films: films.len(),
            unavailable,
            restore_conflicts: self.restore_conflicts()?,
        })
    }
    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.db.prepare(
            "SELECT data FROM projects ORDER BY json_extract(data,'$.name') COLLATE NOCASE,id",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn films(&self, f: &Filter) -> Result<Vec<Film>> {
        let view = f.view.as_deref().unwrap_or("all");
        ensure!(
            matches!(view, "all" | "recent" | "needs_you" | "archived"),
            "unknown Library view"
        );
        let column =
            match f
                .sort
                .as_deref()
                .unwrap_or(if view == "recent" { "recent" } else { "name" })
            {
                "name" => "json_extract(data,'$.name') COLLATE NOCASE",
                "project" => "json_extract(data,'$.project_name') COLLATE NOCASE",
                "duration" => "json_extract(data,'$.duration_seconds')",
                "status" => "json_extract(data,'$.status') COLLATE NOCASE",
                "edited" => "json_extract(data,'$.edited')",
                "rendered_on" => "json_extract(data,'$.rendered_on') COLLATE NOCASE",
                "size" => "json_extract(data,'$.bytes')",
                "recent" => "last_opened",
                _ => bail!("unknown sort column"),
            };
        let order = if f.descending || (f.sort.is_none() && view == "recent") {
            "DESC"
        } else {
            "ASC"
        };
        let sql=format!("SELECT data FROM films WHERE
            json_extract(data,'$.archived')=(?1='archived') AND (?1!='needs_you' OR json_extract(data,'$.needs_you'))
            AND (?1!='recent' OR last_opened IS NOT NULL)
            AND (?2 IS NULL OR instr(lower(json_extract(data,'$.name')||' '||coalesce(json_extract(data,'$.project_name'),'')),lower(?2))>0)
            AND (?3 IS NULL OR json_extract(data,'$.project_id')=?3)
            AND (?4 IS NULL OR json_extract(data,'$.status')=?4 COLLATE NOCASE)
            AND (?5 IS NULL OR EXISTS(SELECT 1 FROM json_each(films.data,'$.tags') WHERE value=?5 COLLATE NOCASE))
            AND (?6 IS NULL OR json_extract(data,'$.edited')>=?6)
            AND (?7 IS NULL OR json_extract(data,'$.edited')<=?7) ORDER BY {column} {order}, id");
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt.query_map(
            params![view, f.query, f.project, f.status, f.tag, f.after, f.before],
            |r| r.get::<_, String>(0),
        )?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    /// Resolve the exact object at the path shown when a user selected a film.
    /// The eventual mutation also rechecks this identity on its own Windows handle.
    pub fn selected_film(&self, id: &str, observed: &Path) -> Result<Film> {
        ensure!(
            observed.is_absolute(),
            "the selected film needs its displayed absolute path"
        );
        let row = self
            .details(id)
            .context("selected film is no longer in the Library")?;
        let dir =
            disk::ProjectDir::root(observed, false).context("the selected film path changed")?;
        ensure!(
            row.id == id
                && windows_ops::folder_id(dir.path())? == id
                && fs::canonicalize(dir.path())? == fs::canonicalize(&row.path)?
                && is_film(dir.path()),
            "the selected film changed; refresh the Library"
        );
        Ok(row)
    }

    pub fn details(&self, id: &str) -> Result<Film> {
        let data: String = self
            .db
            .query_row("SELECT data FROM films WHERE id=?1", [id], |r| r.get(0))
            .context("film is missing from the index")?;
        Ok(serde_json::from_str(&data)?)
    }
    /// Keep the root identity pinned while rw-studio publishes a child rename.
    /// Normal catalog reads do not need a write-sharing handle or an anchor.
    pub fn pin_for_folder_updates(&mut self) -> Result<()> {
        self._root = self._root.clone().for_publish()?;
        Ok(())
    }
    /// Reconcile an already-completed move or recycle with the local index settings.
    pub fn record_folder_change(&mut self, old_id: &str, new_path: Option<&Path>) -> Result<()> {
        let mut settings = self.settings()?;
        // A cross-volume journal binds the exact replacement identity; a later
        // pathname lookup must never transfer ownership to a different folder.
        if settings.moves.contains_key(old_id) {
            return Ok(());
        }
        let _pin = if let Some(path) = new_path {
            let held = disk::ProjectDir::root(path, false)?;
            ensure!(
                windows_ops::folder_id(held.path())? == old_id,
                "the updated film changed before its registration could be saved"
            );
            if let Some(registered) = settings.external.get_mut(old_id) {
                *registered = path.to_owned();
            }
            // A same-volume move keeps both the identity and its existing recent time.
            Some(held)
        } else {
            settings.external.remove(old_id);
            settings.last_opened.remove(old_id);
            None
        };
        atomic_json(&self.settings_path, &settings)
    }
    /// Record a Studio open. A folder that has just been added may need its first scan.
    pub fn opened_folder(&mut self, path: &Path) -> Result<()> {
        let id = windows_ops::folder_id(path)?;
        let contains = |db: &Connection| -> rusqlite::Result<bool> {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM films WHERE id=?1)",
                [&id],
                |r| r.get(0),
            )
        };
        if !contains(&self.db)? {
            self.rebuild()?;
            if !contains(&self.db)? {
                return Ok(());
            }
        }
        self.touch(&id)?;
        Ok(())
    }
    pub fn touch(&mut self, id: &str) -> Result<Film> {
        let film = self.details(id)?;
        let mut s = self.settings()?;
        let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        s.last_opened.insert(id.into(), now);
        atomic_json(&self.settings_path, &s)?;
        self.db.execute(
            "UPDATE films SET last_opened=?1 WHERE id=?2",
            params![now, id],
        )?;
        Ok(film)
    }
}

#[cfg(test)]
mod root_selection_tests {
    use super::*;

    #[test]
    fn the_registry_opens_on_the_same_pinned_library_root_used_to_choose_its_key() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Library");
        let moved = temp.path().join("Moved by Explorer");
        let held = disk::ProjectDir::root(&root, true)?;
        let id = windows_ops::folder_id(held.path())?;
        let state = temp.path().join("registries").join(&id);
        assert!(fs::rename(&root, &moved).is_err());
        let index = Library::open_pinned(held, &state)?;
        assert_eq!(windows_ops::folder_id(index._root.path())?, id);
        assert!(fs::rename(&root, &moved).is_err());
        drop(index);
        fs::rename(&root, &moved)?;
        assert_eq!(windows_ops::folder_id(&moved)?, id);
        Ok(())
    }
}
