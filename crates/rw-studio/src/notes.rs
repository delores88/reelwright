//! Notes pinned to a film's time strip (UX 4.3), kept with the film in
//! `notes.json` so they travel with its folder. rw-core has no notes yet;
//! when it does, this file is what it reads.

use crate::{Result, StudioError, library, script::read_json};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    /// 1, 2, 3 ... in the order notes were made; never reused.
    pub n: u32,
    /// Seconds into the film.
    pub t: f64,
    pub text: String,
    /// `open`, `act` (being fixed) or `fixed`.
    pub state: String,
    pub made_ms: u64,
}

fn file(film: &Path) -> std::path::PathBuf {
    film.join("notes.json")
}

pub fn list(root: &Path, film: &str) -> Result<Vec<Note>> {
    let dir = library::inside(root, Path::new(film))?;
    Ok(read(&dir))
}

fn read(dir: &Path) -> Vec<Note> {
    read_json(&file(dir)).and_then(|v| serde_json::from_value::<Vec<Note>>(v.get("notes").cloned().unwrap_or(v)).ok()).unwrap_or_default()
}

fn write(dir: &Path, notes: &[Note]) -> Result<()> {
    let tmp = dir.join("notes.json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(&serde_json::json!({ "notes": notes })).unwrap_or_default()).map_err(|e| StudioError::io("Saving the film's notes", &e))?;
    fs::rename(&tmp, file(dir)).map_err(|e| StudioError::io("Saving the film's notes", &e))
}

pub fn add(root: &Path, film: &str, t: f64, text: &str) -> Result<Vec<Note>> {
    let dir = library::inside(root, Path::new(film))?;
    let text = text.trim();
    if text.is_empty() {
        return Err(StudioError::new("notes", "A note needs some words", "There was nothing to pin.", "Type the note, then press Enter."));
    }
    let mut notes = read(&dir);
    let n = notes.iter().map(|x| x.n).max().unwrap_or(0) + 1;
    let made_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    notes.push(Note { n, t: if t.is_finite() { t.max(0.0) } else { 0.0 }, text: text.chars().take(1000).collect(), state: "open".into(), made_ms });
    notes.sort_by(|a, b| a.t.total_cmp(&b.t));
    write(&dir, &notes)?;
    Ok(notes)
}

pub fn set_state(root: &Path, film: &str, n: u32, state: &str) -> Result<Vec<Note>> {
    let dir = library::inside(root, Path::new(film))?;
    if !matches!(state, "open" | "act" | "fixed") {
        return Err(StudioError::refused(format!("\"{state}\" is not a note state.")));
    }
    let mut notes = read(&dir);
    if let Some(note) = notes.iter_mut().find(|x| x.n == n) {
        note.state = state.into();
    }
    write(&dir, &notes)?;
    Ok(notes)
}

pub fn remove(root: &Path, film: &str, n: u32) -> Result<Vec<Note>> {
    let dir = library::inside(root, Path::new(film))?;
    let mut notes = read(&dir);
    notes.retain(|x| x.n != n);
    write(&dir, &notes)?;
    Ok(notes)
}
