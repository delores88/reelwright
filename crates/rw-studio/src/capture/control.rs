//! The Recorder's settings as a file the film's chat reads and writes, `edit/recorder.json`
//! (docs/SETTINGS.md, "Recorder"): what to record, which camera and microphone, the computer's
//! sound, the whole screen or a window, the camera's corner over the screen, and `record` to
//! start, stop or cancel a take. The app writes what it knows beside them (`state`, the
//! `cameras` and `microphones` it can see, the `last` takes and what it `said`), and keeps a
//! value the user picked by hand (`set_by_hand`) the way it keeps the edit's: when the chat
//! changes one while its name is still listed, the user's value goes back.

use super::place::Corner;
use crate::StudioError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The file, from the film folder.
pub const FILE: &str = "edit/recorder.json";
pub const BY_HAND: &str = "set_by_hand";

/// The settings the chat and the user both set, in the file's order.
pub const SETTABLE: [&str; 6] = ["source", "camera", "microphone", "system_sound", "screen", "corner"];
/// What the app writes for the chat to read; a change the chat makes to these is put back.
pub const APP_ONLY: [&str; 5] = ["state", "cameras", "microphones", "last", "said"];

/// The file as the app writes it, every key with its default.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `"camera"`, `"screen"` or `"screen_camera"`.
    pub source: String,
    /// The camera's name as `cameras` lists it; `null` is the first camera.
    pub camera: Option<String>,
    /// The microphone's name as `microphones` lists it; `null` is Windows' default, `"none"` records no microphone.
    pub microphone: Option<String>,
    /// Also record the computer's own sound with the screen.
    pub system_sound: bool,
    /// What the picker opens on: `"screen"` (the whole screen) or `"window"`.
    pub screen: String,
    /// Where the camera sits over the screen.
    pub corner: Corner,
    /// The chat's request: `"start"`, `"stop"` or `"cancel"`; the app clears it once done.
    pub record: Option<String>,
    pub set_by_hand: Vec<String>,
    /// `"idle"`, `"previewing"`, `"recording"` or `"saving"`.
    pub state: String,
    pub cameras: Vec<String>,
    pub microphones: Vec<String>,
    /// The last takes, from the film folder.
    pub last: Vec<String>,
    /// What happened last, in the Recorder's words.
    pub said: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            source: "camera".into(),
            camera: None,
            microphone: None,
            system_sound: false,
            screen: "screen".into(),
            corner: Corner::Br,
            record: None,
            set_by_hand: Vec::new(),
            state: "idle".into(),
            cameras: Vec::new(),
            microphones: Vec::new(),
            last: Vec::new(),
            said: String::new(),
        }
    }
}

/// Whether `v` is a value the Recorder takes for `key`.
pub fn valid(key: &str, v: &Value) -> bool {
    match key {
        "source" => matches!(v.as_str(), Some("camera" | "screen" | "screen_camera")),
        "camera" => v.is_null() || v.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 200),
        "microphone" => v.is_null() || v.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 200),
        "system_sound" => v.is_boolean(),
        "screen" => matches!(v.as_str(), Some("screen" | "window")),
        "corner" => matches!(v.as_str(), Some("tl" | "tr" | "bl" | "br")),
        "record" => v.is_null() || matches!(v.as_str(), Some("start" | "stop" | "cancel")),
        _ => false,
    }
}

/// One value the app kept or let go when the chat wrote the file.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Change {
    pub key: String,
    /// The value now in the file.
    pub value: Value,
    /// Why, in words, when it was kept.
    pub why: String,
}

/// What came of a write by the chat.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Merged {
    pub settings: Value,
    /// The user's values put back (`set_by_hand` still listed them), and values the Recorder doesn't take.
    pub kept: Vec<Change>,
    /// Values the chat took off `set_by_hand`: its own from now on.
    pub released: Vec<Change>,
    /// The chat's request, if it made one.
    pub record: Option<String>,
}

fn list(v: &Value) -> Vec<String> {
    v.get(BY_HAND).and_then(Value::as_array).map(|l| l.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// The chat's write `theirs` against the last file the app knew, `mine`: the user's values it
/// changed while still listing them go back, values the Recorder doesn't take go back, what the
/// app writes goes back, and everything else is the chat's.
pub fn merge(mine: &Value, theirs: &Value) -> Merged {
    let mine_obj = mine.as_object().cloned().unwrap_or_default();
    let Some(theirs_obj) = theirs.as_object() else {
        return Merged { settings: Value::Object(mine_obj), kept: vec![Change { key: "recorder.json".into(), value: Value::Null, why: "The file was not a JSON object; the Recorder's settings were written back.".into() }], ..Merged::default() };
    };
    let mut out = theirs_obj.clone();
    let mut m = Merged::default();
    let hand = list(mine);
    let still = list(theirs);
    let default = serde_json::to_value(Settings::default()).unwrap_or(Value::Null);
    let before = |k: &str| mine_obj.get(k).cloned().or_else(|| default.get(k).cloned()).unwrap_or(Value::Null);
    for key in SETTABLE {
        let now = theirs_obj.get(key).cloned().unwrap_or_else(|| default.get(key).cloned().unwrap_or(Value::Null));
        let was = before(key);
        if now == was {
            continue;
        }
        if !valid(key, &now) {
            out.insert(key.into(), was.clone());
            m.kept.push(Change { key: key.into(), value: was, why: format!("{now} is not a {key} the Recorder takes.") });
        } else if hand.iter().any(|h| h == key) && still.iter().any(|h| h == key) {
            out.insert(key.into(), was.clone());
            m.kept.push(Change { key: key.into(), value: was, why: "The user set this by hand.".into() });
        }
    }
    for key in hand.iter().filter(|h| !still.contains(h)) {
        m.released.push(Change { key: key.clone(), value: out.get(key.as_str()).cloned().unwrap_or(Value::Null), why: String::new() });
    }
    for key in APP_ONLY {
        if theirs_obj.get(key) != mine_obj.get(key) {
            match mine_obj.get(key) {
                Some(v) => out.insert(key.into(), v.clone()),
                None => out.remove(key),
            };
        }
    }
    match theirs_obj.get("record") {
        Some(r) if valid("record", r) => m.record = r.as_str().map(str::to_owned),
        Some(r) => {
            m.kept.push(Change { key: "record".into(), value: Value::Null, why: format!("{r} is not a request the Recorder takes: start, stop or cancel.") });
            out.insert("record".into(), Value::Null);
        }
        None => {}
    }
    let mut keys: Vec<String> = out.get(BY_HAND).map(|_| list(&Value::Object(out.clone()))).unwrap_or_default();
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        out.remove(BY_HAND);
    } else {
        out.insert(BY_HAND.into(), json!(keys));
    }
    m.settings = Value::Object(out);
    m
}

/// The bytes of each film's file as the app last wrote or read it.
static SEEN: Mutex<Option<HashMap<PathBuf, Option<Vec<u8>>>>> = Mutex::new(None);

fn path(film: &Path) -> PathBuf {
    film.join(FILE)
}

fn read_bytes(film: &Path) -> Option<Vec<u8>> {
    std::fs::read(path(film)).ok()
}

/// The file as it is now (the defaults when there is none, or when it can't be read).
pub fn read(film: &Path) -> Value {
    read_bytes(film).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| serde_json::to_value(Settings::default()).unwrap_or(Value::Null))
}

/// Write the file whole (it is read again first if the chat wrote it since, through [`outside`]).
pub fn write(film: &Path, settings: &Value) -> Result<(), StudioError> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(|_| StudioError::new("capture", "The Recorder's settings could not be saved", "They could not be written as JSON.", "Try again."))?;
    let file = path(film);
    let dir = file.parent().expect("the file has a folder");
    std::fs::create_dir_all(dir).map_err(|e| StudioError::io("Saving the Recorder's settings", &e))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| StudioError::io("Saving the Recorder's settings", &e))?;
    std::io::Write::write_all(&mut tmp, &bytes).map_err(|e| StudioError::io("Saving the Recorder's settings", &e))?;
    tmp.persist(&file).map_err(|e| StudioError::io("Saving the Recorder's settings", &e.error))?;
    SEEN.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(film.to_path_buf(), Some(bytes));
    Ok(())
}

/// The app's own write: its keys and the settable ones from `settings`, over what is there.
pub fn save(film: &Path, settings: &Value) -> Result<Value, StudioError> {
    let mut now = read(film);
    let (Some(obj), Some(new)) = (now.as_object_mut(), settings.as_object()) else {
        return Err(StudioError::new("capture", "The Recorder's settings could not be saved", "They were not a JSON object.", "Try again."));
    };
    for key in SETTABLE.iter().chain(APP_ONLY.iter()).chain(["record", BY_HAND].iter()) {
        if let Some(v) = new.get(*key) {
            if SETTABLE.contains(key) && !valid(key, v) {
                continue;
            }
            obj.insert((*key).into(), v.clone());
        }
    }
    write(film, &now)?;
    Ok(now)
}

/// When someone else (the chat) wrote the file since the app last saw it: what came of it, with
/// the user's values put back in the file.
pub fn outside(film: &Path) -> Option<Merged> {
    let now = read_bytes(film);
    let mut guard = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let seen = guard.get_or_insert_with(HashMap::new);
    let Some(known) = seen.get(film).cloned() else {
        // The first look: what is there is where the app starts from.
        seen.insert(film.to_path_buf(), now);
        return None;
    };
    if known == now {
        return None;
    }
    seen.insert(film.to_path_buf(), now.clone());
    drop(guard);
    let mine: Value = known.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_else(|| serde_json::to_value(Settings::default()).unwrap_or(Value::Null));
    let theirs: Value = match now.as_deref().map(serde_json::from_slice::<Value>) {
        Some(Ok(v)) => v,
        // Removed or half-written: the app's settings go back.
        _ => Value::Null,
    };
    let merged = merge(&mine, &theirs);
    if merged.settings != theirs {
        let _ = write(film, &merged.settings);
    }
    Some(merged)
}

/// Forget what the app knew of a film's file (tests).
#[cfg(test)]
pub(crate) fn forget(film: &Path) {
    if let Some(m) = SEEN.lock().unwrap().as_mut() {
        m.remove(film);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mine() -> Value {
        json!({ "source": "camera", "camera": "USB camera", "microphone": null, "system_sound": false, "screen": "screen", "corner": "br",
                "record": null, "set_by_hand": ["camera"], "state": "idle", "cameras": ["USB camera", "Studio cam"], "microphones": ["Desk mic"], "last": [], "said": "" })
    }

    /// The chat changes the camera the user picked by hand, and the corner: the camera goes back
    /// (still listed), the corner is the chat's.
    #[test]
    fn the_users_pick_goes_back_and_the_rest_is_the_chats() {
        let mut theirs = mine();
        theirs["camera"] = json!("Studio cam");
        theirs["corner"] = json!("tl");
        let m = merge(&mine(), &theirs);
        assert_eq!(m.settings["camera"], "USB camera");
        assert_eq!(m.settings["corner"], "tl");
        assert_eq!(m.kept, vec![Change { key: "camera".into(), value: json!("USB camera"), why: "The user set this by hand.".into() }]);
        assert!(m.released.is_empty());
        assert_eq!(m.record, None);
    }

    /// Taking the name off set_by_hand makes the value the chat's (the user asked for it in the chat).
    #[test]
    fn a_value_taken_off_the_list_is_the_chats() {
        let mut theirs = mine();
        theirs["camera"] = json!("Studio cam");
        theirs["set_by_hand"] = json!([]);
        let m = merge(&mine(), &theirs);
        assert_eq!(m.settings["camera"], "Studio cam");
        assert!(m.kept.is_empty());
        assert_eq!(m.released[0].key, "camera");
        assert!(m.settings.get("set_by_hand").is_none(), "an empty list is left out");
    }

    /// Values the Recorder doesn't take, and the app's own keys, go back; a request is passed on.
    #[test]
    fn bad_values_and_the_apps_own_keys_go_back_and_a_request_is_passed_on() {
        let mut theirs = mine();
        theirs["source"] = json!("drone");
        theirs["state"] = json!("recording");
        theirs["cameras"] = json!(["made up"]);
        theirs["record"] = json!("start");
        theirs["system_sound"] = json!(true);
        let m = merge(&mine(), &theirs);
        assert_eq!(m.settings["source"], "camera");
        assert_eq!(m.settings["state"], "idle");
        assert_eq!(m.settings["cameras"], json!(["USB camera", "Studio cam"]));
        assert_eq!(m.settings["system_sound"], true);
        assert_eq!(m.record.as_deref(), Some("start"));
        assert_eq!(m.kept.len(), 1);
        assert!(m.kept[0].why.contains("is not a source the Recorder takes"), "{:?}", m.kept);
        let mut odd = mine();
        odd["record"] = json!("pause");
        let m = merge(&mine(), &odd);
        assert_eq!((m.record, m.settings["record"].clone()), (None, Value::Null));
    }

    /// The watcher's view: the app's own writes are not news; the chat's are, once, with the
    /// user's values put back in the file itself.
    #[test]
    fn a_write_by_the_chat_is_noticed_once_and_put_right_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        forget(film);
        assert!(outside(film).is_none(), "the first look is no change");
        save(film, &mine()).unwrap();
        assert!(outside(film).is_none(), "the app's own write was taken for the chat's");
        let mut theirs = read(film);
        theirs["camera"] = json!("Studio cam");
        theirs["record"] = json!("start");
        std::fs::write(film.join(FILE), serde_json::to_vec(&theirs).unwrap()).unwrap();
        let m = outside(film).expect("the chat's write");
        assert_eq!(m.record.as_deref(), Some("start"));
        assert_eq!(read(film)["camera"], "USB camera", "the user's camera is back in the file");
        assert!(outside(film).is_none(), "the put-back was taken for another change");
        // The file removed: the app's settings are written back.
        std::fs::remove_file(film.join(FILE)).unwrap();
        let m = outside(film).unwrap();
        assert_eq!(m.settings["camera"], "USB camera");
        assert_eq!(read(film)["camera"], "USB camera");
    }

    /// Every key the file has is in docs/SETTINGS.md's Recorder table, and every row there is a key.
    #[test]
    fn the_settings_reference_lists_every_recorder_key() {
        const DOC: &str = include_str!("../../../../docs/SETTINGS.md");
        let section = DOC.split("\n## ").find(|s| s.starts_with("Recorder")).expect("a Recorder section in SETTINGS.md");
        let rows: Vec<&str> = section.lines().filter_map(|l| l.strip_prefix("| `")?.split_once('`').map(|(p, _)| p)).collect();
        let keys: Vec<String> = serde_json::to_value(Settings::default()).unwrap().as_object().unwrap().keys().cloned().collect();
        let missing: Vec<&String> = keys.iter().filter(|k| !rows.contains(&k.as_str())).collect();
        assert!(missing.is_empty(), "recorder.json keys with no row in SETTINGS.md: {missing:?}");
        let unreal: Vec<&&str> = rows.iter().filter(|r| !keys.iter().any(|k| k == *r)).collect();
        assert!(unreal.is_empty(), "rows in SETTINGS.md's Recorder table that recorder.json has no key for: {unreal:?}");
        // The interface's controls are each a settable key (app/src/studio/capture-state.ts, CONTROLS).
        const UI: &str = include_str!("../../../../app/src/studio/capture-state.ts");
        let controls = UI.split("export const CONTROLS = [").nth(1).and_then(|s| s.split(']').next()).expect("CONTROLS in capture-state.ts");
        let ui: Vec<&str> = controls.split('"').skip(1).step_by(2).collect();
        assert_eq!(ui, SETTABLE, "the Recorder's controls and the file's settable keys differ");
    }
}
