//! Where the Library lives (BRIEF item 6, changed 2026-11-24 23:05).
//!
//! The default is `Videos\Reelwright`: the Videos known folder
//! (`FOLDERID_Videos`) is local on most PCs, while Documents is often
//! redirected into OneDrive, which would upload multi-gigabyte renders.
//! Settings > Library location lets the user pick any folder, a OneDrive one
//! included; the choice is kept in the app's `settings.json`
//! (`{"library_root": "D:\\Films"}`), and every command resolves the root
//! through [`resolve`].
//!
//! The settings file is shared: the Library location (here), the window's
//! place and "Check for updates automatically" (the app's `window.rs` and
//! `updates.rs`) all live in it, possibly written by two Reelwright windows
//! at once. Every writer goes through [`edit_settings`] (one cross-process
//! lock, a read-modify-write of only the caller's own keys, an atomic
//! replace), and a file that exists but cannot be read is never overwritten
//! and never read as "no settings": a lost `library_root` would make every
//! film in a chosen Library vanish from view (Codex review of d79eaca, P2).

use crate::{Result, StudioError, library};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The settings key that holds the chosen Library folder.
pub const KEY: &str = "library_root";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Location {
    /// The Library folder in use.
    pub root: String,
    /// `Videos\Reelwright`, the default.
    pub default_root: String,
    /// True when the user picked the folder in Settings.
    pub chosen: bool,
    /// True when the folder is inside a OneDrive folder: renders there sync to OneDrive.
    pub onedrive: bool,
}

/// The Videos known folder, as Windows reports it (it may be moved by the user).
pub fn videos_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_Videos, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
        };
        // SAFETY: SHGetKnownFolderPath returns a CoTaskMem string that is freed here once copied.
        unsafe {
            if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KNOWN_FOLDER_FLAG(0), None) {
                let text = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
                if let Some(t) = text.filter(|t| !t.is_empty()) {
                    return Some(PathBuf::from(t));
                }
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Videos"))
}

/// `Videos\Reelwright`.
pub fn default_root() -> Result<PathBuf> {
    videos_dir().map(|v| v.join("Reelwright")).ok_or_else(|| {
        StudioError::new("io", "Reelwright could not find your Videos folder", "Windows did not say where the Videos folder is.", "Choose a Library folder in Settings > Library location.")
    })
}

/// The lock every settings writer holds, beside the settings file.
pub const SETTINGS_LOCK: &str = "settings.lock";
/// How long a writer waits for another writer's lock before giving up.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The settings file exists but could not be read, or is not settings.
fn unreadable(file: &Path) -> StudioError {
    StudioError::new(
        "io",
        "Reelwright could not read its settings file",
        format!("{} could not be read or is not valid settings, so Reelwright cannot tell which folder your Library is in. The file was left exactly as it is; nothing was saved over it.", file.display()),
        "Fix or remove that file, then try again. Removing it returns the Library location, the window's place and the update setting to their defaults.",
    )
}

/// The settings as a map: `None` when there is no file yet, an error when the
/// file exists but cannot be read or is not a JSON object. A read that fails
/// (another writer replacing the file at that moment) is tried again briefly.
pub fn read_settings(file: &Path) -> Result<Option<Map<String, Value>>> {
    let mut attempt = 0;
    let bytes = loop {
        match fs::read(file) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) if attempt < 5 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return Err(unreadable(file)),
        }
    };
    match serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(unreadable(file)),
    }
}

/// Change the settings file: `change` gets the current settings (empty when
/// there is no file yet) and changes only its own keys; every other key is
/// written back as it was. Writers are serialized by an exclusive lock on
/// [`SETTINGS_LOCK`] (a file lock, so across Reelwright windows too), the new
/// file replaces the old atomically, and a file that cannot be read is left
/// untouched (the change is refused).
pub fn edit_settings<T>(file: &Path, change: impl FnOnce(&mut Map<String, Value>) -> Result<T>) -> Result<T> {
    let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| unreadable(file))?;
    fs::create_dir_all(parent).map_err(|e| StudioError::io("Making the settings folder", &e))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(parent.join(SETTINGS_LOCK))
        .map_err(|e| StudioError::io("Opening the settings lock", &e))?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                return Err(StudioError::new(
                    "busy",
                    "Reelwright's settings are being saved elsewhere",
                    "Another Reelwright window kept its settings file busy, so nothing was saved.",
                    "Try again in a moment.",
                ));
            }
        }
    }
    let mut map = read_settings(file)?.unwrap_or_default();
    let answer = change(&mut map)?;
    let body = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|_| unreadable(file))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| StudioError::io("Saving the settings", &e))?;
    temporary
        .write_all(&body)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|e| StudioError::io("Saving the settings", &e))?;
    // The replace is atomic; a reader holding the old file open at that
    // moment can make it fail briefly, so it is tried again.
    let mut attempt = 0;
    loop {
        match temporary.persist(file) {
            Ok(_) => break,
            Err(e) if attempt < 10 => {
                attempt += 1;
                temporary = e.file;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(StudioError::io("Saving the settings", &e.error)),
        }
    }
    drop(lock);
    Ok(answer)
}

/// True when the folder sits inside a OneDrive folder (the personal or a work
/// OneDrive, as Windows names them in the environment, or any folder whose
/// name starts with "OneDrive").
pub fn in_onedrive(path: &Path) -> bool {
    let lower = |p: &Path| library::display(p).replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let here = lower(path);
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(root) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
            let root = lower(&root);
            if !root.is_empty() && (here == root || here.starts_with(&format!("{root}\\"))) {
                return true;
            }
        }
    }
    path.components().any(|c| c.as_os_str().to_string_lossy().to_lowercase().starts_with("onedrive"))
}

/// The Library folder to use, from the app's settings file (or the default
/// when there is no file or no choice in it). A settings file that cannot be
/// read is an error, never the default: showing the default Library instead
/// of a chosen one would make its films look gone.
pub fn resolve(settings: Option<&Path>) -> Result<Location> {
    let default = default_root()?;
    let map = match settings {
        Some(file) => read_settings(file)?,
        None => None,
    };
    let chosen = map
        .and_then(|m| m.get(KEY).and_then(Value::as_str).map(PathBuf::from))
        .filter(|p| p.is_absolute());
    let root = chosen.clone().unwrap_or_else(|| default.clone());
    Ok(Location { onedrive: in_onedrive(&root), root: library::display(&root), default_root: library::display(&default), chosen: chosen.is_some() })
}

/// The Library folder as a path, for the commands.
pub fn root(settings: Option<&Path>) -> Result<PathBuf> {
    resolve(settings).map(|l| PathBuf::from(l.root))
}

/// The Library the Director may reach for saved looks and brands: the folder
/// the Library screen shows, while it is there as a folder. None when the
/// settings cannot be read or the folder has not been made yet; the Director
/// then works without a library.
pub fn director_library(settings: Option<&Path>) -> Option<PathBuf> {
    root(settings).ok().filter(|p| p.is_dir())
}

/// Keep a new Library folder (or, with `None`, go back to the default). The
/// folder must be absolute and an existing folder or one that can be made;
/// other keys in the settings file are kept.
pub fn set(settings: &Path, folder: Option<&Path>) -> Result<Location> {
    let chosen = match folder {
        Some(dir) => {
            if !dir.is_absolute() {
                return Err(StudioError::refused("Choose a whole folder path, such as D:\\Films."));
            }
            if dir.exists() && !dir.is_dir() {
                return Err(StudioError::refused("That is a file, not a folder."));
            }
            fs::create_dir_all(dir).map_err(|e| StudioError::io("Making the Library folder", &e))?;
            let real = fs::canonicalize(dir).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
            Some(library::display(&real))
        }
        None => None,
    };
    edit_settings(settings, |map| {
        match chosen {
            Some(root) => map.insert(KEY.into(), Value::String(root)),
            None => map.remove(KEY),
        };
        Ok(())
    })?;
    resolve(Some(settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_videos_and_a_choice_is_kept_with_other_settings() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("rw-location-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let settings = base.join("settings.json");
        fs::write(&settings, r#"{"theme":"light"}"#).unwrap();
        let first = resolve(Some(&settings)).unwrap();
        assert!(!first.chosen);
        assert!(first.root.ends_with("\\Reelwright"), "{}", first.root);
        assert_eq!(first.root, first.default_root);
        assert!(!first.root.to_lowercase().contains("\\documents\\"), "the default is not Documents");
        let picked = base.join("Films");
        let now = set(&settings, Some(&picked)).unwrap();
        assert!(now.chosen && picked.is_dir());
        assert_eq!(PathBuf::from(&now.root), fs::canonicalize(&picked).map(|p| PathBuf::from(library::display(&p))).unwrap());
        let kept: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(kept["theme"], "light");
        assert!(set(&settings, Some(Path::new("relative\\folder"))).is_err());
        let back = set(&settings, None).unwrap();
        assert!(!back.chosen && back.root == back.default_root);
        assert!(in_onedrive(Path::new("C:\\Users\\X\\OneDrive - Contoso\\Films")));
        assert!(!in_onedrive(Path::new("D:\\Films\\Reelwright")));
        let _ = fs::remove_dir_all(base);
    }

    /// Codex review of d79eaca (P2): a settings file that cannot be read (not
    /// JSON, not an object) is never written over and never read as "no
    /// choice": the Library location is not silently lost.
    #[test]
    fn an_unreadable_settings_file_is_never_overwritten_or_read_as_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let picked = dir.path().join("Films");
        let cases: [&[u8]; 4] = [b"{\"library_root\": \"D:\\\\Fil", b"[1, 2]", b"\"text\"", b"\xff\xfe{}"];
        for broken in cases {
            fs::write(&settings, broken).unwrap();
            assert!(resolve(Some(&settings)).is_err(), "{broken:?} read as the default Library");
            assert!(set(&settings, Some(&picked)).is_err());
            assert!(set(&settings, None).is_err());
            assert!(edit_settings(&settings, |m| Ok(m.insert("window".into(), Value::Bool(true)))).is_err());
            assert_eq!(fs::read(&settings).unwrap(), broken, "the unreadable file was left exactly as it was");
        }
        // A file with a byte-order mark is read, and its other keys are kept.
        fs::write(&settings, b"\xef\xbb\xbf{\"theme\":\"light\"}").unwrap();
        let now = set(&settings, Some(&picked)).unwrap();
        assert!(now.chosen);
        let kept: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert_eq!(kept["theme"], "light");
        // No file yet: the default, and the first write makes one.
        let fresh = dir.path().join("fresh").join("settings.json");
        assert!(!resolve(Some(&fresh)).unwrap().chosen);
        assert!(set(&fresh, Some(&picked)).unwrap().chosen);
    }

    /// The Director's library is the Library screen's folder, and none while
    /// that folder is missing or the settings cannot be read.
    #[test]
    fn the_director_reaches_the_selected_library_folder_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let picked = dir.path().join("Films");
        set(&settings, Some(&picked)).unwrap();
        assert_eq!(director_library(Some(&settings)), Some(root(Some(&settings)).unwrap()));
        assert_eq!(director_library(Some(&settings)).unwrap(), PathBuf::from(resolve(Some(&settings)).unwrap().root));
        let gone = dir.path().join("Gone");
        fs::write(&settings, json_choice(&gone)).unwrap();
        assert_eq!(director_library(Some(&settings)), None);
        fs::write(&settings, b"[1, 2]").unwrap();
        assert_eq!(director_library(Some(&settings)), None);
    }
    fn json_choice(folder: &Path) -> String {
        serde_json::json!({ KEY: library::display(folder) }).to_string()
    }

    /// Writers are serialized by one lock and each keeps the others' keys:
    /// many writers at once (separate lock handles, as separate Reelwright
    /// windows have) lose nothing, and a writer waits while the lock is held.
    ///
    /// The lock isn't fair: a writer that has just let it go usually takes it
    /// again first, so the last writer can wait for most of the others' 160
    /// saves. On a busy PC that is longer than `LOCK_WAIT`, and its save is
    /// refused as busy. A refusal writes nothing, so the writer saves again;
    /// only a lost key fails this test, or a writer still refused after a
    /// minute.
    #[test]
    fn settings_writers_are_serialized_and_keep_each_others_keys() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let picked = dir.path().join("Films");
        set(&settings, Some(&picked)).unwrap();
        let writers: Vec<_> = (0..8)
            .map(|w| {
                let settings = settings.clone();
                std::thread::spawn(move || {
                    let until = Instant::now() + Duration::from_secs(60);
                    for i in 0..20 {
                        loop {
                            match edit_settings(&settings, |m| {
                                m.insert(format!("writer{w}"), Value::from(i));
                                Ok(())
                            }) {
                                Ok(()) => break,
                                Err(e) if e.kind == "busy" && Instant::now() < until => continue,
                                Err(e) => panic!("writer{w} could not save: {} ({})", e.title, e.detail),
                            }
                        }
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let map = read_settings(&settings).unwrap().unwrap();
        for w in 0..8 {
            assert_eq!(map[&format!("writer{w}")], 19, "writer{w}'s key was lost");
        }
        assert!(resolve(Some(&settings)).unwrap().chosen, "the Library location survived every other writer");

        // While another holds the lock, a writer waits and writes nothing.
        let held = fs::OpenOptions::new().read(true).write(true).open(dir.path().join(SETTINGS_LOCK)).unwrap();
        held.lock().unwrap();
        let before = fs::read(&settings).unwrap();
        let waiting = {
            let settings = settings.clone();
            std::thread::spawn(move || edit_settings(&settings, |m| Ok(m.insert("late".into(), Value::Bool(true)))))
        };
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(fs::read(&settings).unwrap(), before, "nothing was written while the lock was held");
        held.unlock().unwrap();
        waiting.join().unwrap().unwrap();
        assert_eq!(read_settings(&settings).unwrap().unwrap()["late"], true);
    }
}
