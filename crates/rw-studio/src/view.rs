//! The film's view file, `edit/view.json` (0.9.0, docs/SETTINGS.md "The film's view"): what the
//! Scopes dock shows, in a file the film's chat can read and change to open the dock and pick its
//! scopes. Reelwright writes it when the user changes the scopes while the film is open, and shows
//! what someone else (the chat) writes there. Their changes are told from Reelwright's own writes by
//! the file's size and time, as the Studio's other watchers do.
use crate::StudioError;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard},
    time::SystemTime,
};

type Result<T> = std::result::Result<T, StudioError>;

/// The file, from the film's folder.
pub const FILE: &str = "edit/view.json";
/// Far more than a view needs: a larger file isn't read.
const MOST: u64 = 64 * 1024;

/// Where the film's view file is.
pub fn path_of(film: &Path) -> PathBuf {
    film.join("edit").join("view.json")
}

/// A file as last seen: its size and time, or none when it wasn't there.
type Stamp = Option<(u64, SystemTime)>;

/// Each view file as Reelwright last read or wrote it.
static SEEN: LazyLock<Mutex<HashMap<PathBuf, Stamp>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn seen() -> MutexGuard<'static, HashMap<PathBuf, Stamp>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

fn stamp(file: &Path) -> Stamp {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// What a file holds, when it is a JSON object Reelwright can read. `Err` when it is there but
/// can't be read yet (half written, or not JSON), `Ok(None)` when it isn't there.
fn read(file: &Path) -> std::result::Result<Option<Value>, ()> {
    let Ok(m) = std::fs::metadata(file) else { return Ok(None) };
    if !m.is_file() || m.len() > MOST {
        return Err(());
    }
    let text = std::fs::read_to_string(file).map_err(|_| ())?;
    match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(v) if v.is_object() => Ok(Some(v)),
        _ => Err(()),
    }
}

/// The film's view as it is now (none without a readable file). From now on a change to the file
/// that Reelwright didn't make is reported by [`outside_change`].
pub fn load(film: &Path) -> Option<Value> {
    let file = path_of(film);
    let mut seen = seen();
    seen.insert(file.clone(), stamp(&file));
    read(&file).ok().flatten()
}

/// The view as someone else wrote it since Reelwright last read or wrote it, once. A file removed,
/// or one not readable as a JSON object, is no change; one being written is read once it is whole.
pub fn outside_change(film: &Path) -> Option<Value> {
    let file = path_of(film);
    let now = stamp(&file);
    let mut seen = seen();
    match seen.get(&file) {
        Some(was) if *was == now => return None,
        None => {
            seen.insert(file, now);
            return None;
        }
        Some(_) => {}
    }
    match read(&file) {
        Ok(v) => {
            seen.insert(file, now);
            v
        }
        // Not whole yet (or never will be): looked at again next time, until it changes.
        Err(()) => None,
    }
}

/// Write the view the user set (a JSON object) over the film's file. Refused, writing nothing, when
/// the file changed since Reelwright last read or wrote it: the chat's change is shown first.
pub fn save(film: &Path, view: &Value) -> Result<()> {
    if !view.is_object() {
        return Err(StudioError::new("local", "The view wasn't saved", "A view is a JSON object.", "Try again."));
    }
    let file = path_of(film);
    let mut seen = seen();
    if seen.get(&file).is_some_and(|was| *was != stamp(&file)) {
        return Err(StudioError::new("changed", "The view changed", "The film's chat changed the view just now; it is shown first.", "Change the scopes again if you want yours."));
    }
    let mut text = serde_json::to_string_pretty(view).expect("a JSON value writes");
    text.push('\n');
    if text.len() as u64 > MOST {
        return Err(StudioError::new("local", "The view wasn't saved", "The view is larger than a view can be.", "Try again."));
    }
    let dir = file.parent().expect("the view file has a folder");
    std::fs::create_dir_all(dir).map_err(|e| StudioError::io("Making the film's edit folder", &e))?;
    // Written whole beside it, then put in its place, so the chat never reads half of it.
    let tmp = dir.join(format!(".view.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| StudioError::io("Saving the film's view", &e))?;
    if let Err(e) = std::fs::rename(&tmp, &file) {
        let _ = std::fs::remove_file(&tmp);
        return Err(StudioError::io("Saving the film's view", &e));
    }
    seen.insert(file.clone(), stamp(&file));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn film() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_saved_view_reads_back_and_is_not_an_outside_change() {
        let f = film();
        assert_eq!(load(f.path()), None, "no file yet");
        let v = json!({"scopes": {"open": true, "count": 2, "panes": [{"kind": "waveform"}, {"kind": "vectorscope", "zoom": true}]}});
        save(f.path(), &v).unwrap();
        let text = std::fs::read_to_string(f.path().join(FILE)).unwrap();
        assert!(text.ends_with("}\n") && text.contains("\n  \"scopes\""), "written as pretty JSON: {text}");
        assert_eq!(outside_change(f.path()), None, "Reelwright's own write is not the chat's");
        assert_eq!(load(f.path()), Some(v));
        let left: Vec<_> = std::fs::read_dir(f.path().join("edit")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["view.json"], "no temporary file left behind");
    }

    #[test]
    fn the_chats_write_is_reported_once() {
        let f = film();
        save(f.path(), &json!({"scopes": {"count": 2}})).unwrap();
        std::fs::write(path_of(f.path()), r#"{"scopes": {"open": true, "count": 3, "panes": [{"kind": "histogram"}]}}"#).unwrap();
        assert_eq!(outside_change(f.path()), Some(json!({"scopes": {"open": true, "count": 3, "panes": [{"kind": "histogram"}]}})));
        assert_eq!(outside_change(f.path()), None, "reported once");
    }

    #[test]
    fn a_half_written_file_waits_until_it_is_whole() {
        let f = film();
        assert_eq!(load(f.path()), None);
        std::fs::create_dir_all(f.path().join("edit")).unwrap();
        std::fs::write(path_of(f.path()), r#"{"scopes": {"cou"#).unwrap();
        assert_eq!(outside_change(f.path()), None, "not JSON yet");
        std::fs::write(path_of(f.path()), r#"{"scopes": {"count": 1}}"#).unwrap();
        assert_eq!(outside_change(f.path()), Some(json!({"scopes": {"count": 1}})), "read once whole");
        std::fs::write(path_of(f.path()), "[1, 2, 3, 4, 5, 6]").unwrap();
        assert_eq!(outside_change(f.path()), None, "not an object: no view");
        std::fs::remove_file(path_of(f.path())).unwrap();
        assert_eq!(outside_change(f.path()), None, "removed: nothing to show");
    }

    #[test]
    fn saving_over_a_change_the_app_has_not_shown_is_refused() {
        let f = film();
        save(f.path(), &json!({"scopes": {"count": 2}})).unwrap();
        let chat = r#"{"scopes": {"count": 3, "note": "the chat's, longer than before"}}"#;
        std::fs::write(path_of(f.path()), chat).unwrap();
        let e = save(f.path(), &json!({"scopes": {"count": 1}})).unwrap_err();
        assert_eq!(e.kind, "changed");
        assert_eq!(std::fs::read_to_string(path_of(f.path())).unwrap(), chat, "the chat's change is kept");
        assert!(outside_change(f.path()).is_some(), "and shown");
        save(f.path(), &json!({"scopes": {"count": 1}})).expect("once shown, the user's change is saved");
    }

    #[test]
    fn a_file_too_large_or_not_an_object_is_not_read() {
        let f = film();
        std::fs::create_dir_all(f.path().join("edit")).unwrap();
        std::fs::write(path_of(f.path()), format!(r#"{{"scopes": {{"x": "{}"}}}}"#, "a".repeat(70 * 1024))).unwrap();
        assert_eq!(load(f.path()), None, "past 64 KB");
        assert!(save(f.path(), &json!(["not", "an", "object"])).is_err());
        assert!(save(f.path(), &json!({"x": "a".repeat(70 * 1024)})).is_err());
    }
}
