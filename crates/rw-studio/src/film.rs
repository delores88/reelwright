//! A film folder as the Studio shows it: its scenes from `script.json` and,
//! once voiced, their times from `voice/timeline.json` (docs/SLICE.md).
//!
//! Opening a film records its use in the local Library index. Every change to film contents is an edit command in `rw-core`
//! (ARCHITECTURE D17); the interface calls those, not this module.

use crate::{Result, library};
use serde::Serialize;
use serde_json::Value;
use std::{fs, path::Path};

const JSON_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct FilmView {
    pub path: String,
    /// The folder name: the film's name in the Library.
    pub name: String,
    /// `script.json`'s title, when there is a script.
    pub title: Option<String>,
    pub scenes: Vec<SceneView>,
    /// The narrated length, once voiced.
    pub seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneView {
    pub id: String,
    pub template: String,
    /// A short name for lists: the scene's title, heading or eyebrow, else its id.
    pub name: String,
    pub narration: Vec<String>,
    /// The scene's on-screen words: its text params, in order.
    pub on_screen: Vec<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

/// Read one film folder inside the Library root.
pub fn open(root: &Path, film: &str) -> Result<FilmView> {
    let dir = library::inside(root, Path::new(film))?;
    let script = read_json(&dir.join("script.json"));
    let timeline = read_json(&dir.join("voice").join("timeline.json"));
    let times = |id: &str| {
        timeline
            .as_ref()
            .and_then(|t| t.get("scenes"))
            .and_then(Value::as_array)
            .and_then(|scenes| scenes.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(id)))
            .map(|s| (s.get("start").and_then(Value::as_f64), s.get("end").and_then(Value::as_f64)))
            .unwrap_or((None, None))
    };
    let scenes = script
        .as_ref()
        .and_then(|s| s.get("scenes"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .enumerate()
                .map(|(i, scene)| {
                    let id = scene.get("id").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("s{:02}", i + 1));
                    let params = scene.get("params").and_then(Value::as_object);
                    let param = |key: &str| params.and_then(|p| p.get(key)).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
                    let name = param("title").or_else(|| param("heading")).or_else(|| param("eyebrow")).unwrap_or(&id).to_owned();
                    let on_screen = params
                        .map(|p| p.values().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).take(6).map(str::to_owned).collect())
                        .unwrap_or_default();
                    let narration = scene
                        .get("narration")
                        .and_then(Value::as_array)
                        .map(|lines| lines.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                        .unwrap_or_default();
                    let (start, end) = times(&id);
                    SceneView {
                        template: scene.get("template").and_then(Value::as_str).unwrap_or("").to_owned(),
                        id,
                        name,
                        narration,
                        on_screen,
                        start,
                        end,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    library::index_for(root)?.opened_folder(&dir)
        .map_err(|_| crate::StudioError::refused("Could not record the opened film in the Library."))?;
    Ok(FilmView {
        path: library::display(&dir),
        name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        title: script.as_ref().and_then(|s| s.get("title")).and_then(Value::as_str).map(str::to_owned),
        scenes,
        seconds: timeline.as_ref().and_then(|t| t.get("duration")).and_then(Value::as_f64),
    })
}

fn read_json(path: &Path) -> Option<Value> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > JSON_LIMIT {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
