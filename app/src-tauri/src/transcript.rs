//! Edit by transcript (0.7.0, docs/TIMELINE.md sections 3 and 6), over
//! `rw_studio::transcript`: a clip's words from the asset index, cutting
//! words out of the edit timeline, and filler and pause suggestions. Films
//! are checked by `intake::film_dir` before anything is read or written.
use crate::studio::{admitted, blocking, library_root};
use crate::update_storage::work;
use rw_studio::{StudioError, intake, transcript};
use serde_json::Value;

type StudioResult<T> = Result<T, StudioError>;

/// `[{ w, s, e }]`: the words of a clip's source (film-relative, `assets/...`).
#[tauri::command]
pub async fn transcript_words(app: tauri::AppHandle, path: String, source: String) -> StudioResult<Vec<transcript::Word>> {
    let root = library_root(&app)?;
    blocking(move || transcript::words(&intake::film_dir(&root, &path)?, &source)).await
}

/// Cut source ranges `remove` (`[[start, end], ...]`, seconds) out of timeline
/// clip `item` and its linked partner, close the gaps and save the edit.
/// With `base` (the revision the window showed), refused when the edit
/// changed since. Returns `{ timeline, revision, removed, pieces }`.
#[tauri::command]
pub async fn transcript_cut(app: tauri::AppHandle, path: String, item: String, remove: Vec<[f64; 2]>, base: Option<String>) -> StudioResult<Value> {
    // As the timeline commands: the edit is watched, and a chat change not yet reported is reported first.
    let film = crate::timeline::opened(&app, &path)?;
    admitted(work::EDIT, move || transcript::cut(&film, &item, &remove, base.as_deref())).await
}

/// Suggested cuts for a clip's source: `kind` is `"filler"` or `"silence"`
/// (pauses longer than `threshold` seconds, default 1).
#[tauri::command]
pub async fn transcript_suggest(app: tauri::AppHandle, path: String, source: String, kind: String, threshold: Option<f64>) -> StudioResult<Vec<transcript::Suggestion>> {
    let root = library_root(&app)?;
    blocking(move || transcript::suggest(&intake::film_dir(&root, &path)?, &source, &kind, threshold)).await
}
