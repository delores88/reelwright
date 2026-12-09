use super::*;
use serde::Serialize;
use std::{collections::HashSet, io::ErrorKind};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecycleBatchPhase {
    Preflight,
    Apply,
}

/// Only fully acknowledged preceding changes appear in completed. If an error occurred
/// while applying an item, refresh the Library to reconcile that item with Windows.
#[derive(Debug, Serialize)]
pub struct RecycleBatchFailure {
    pub phase: RecycleBatchPhase,
    pub completed: Vec<String>,
    pub failed_selection_id: Option<String>,
    pub error: StudioError,
}

impl RecycleBatchFailure {
    fn preflight(id: Option<&str>, error: StudioError) -> Self {
        Self {
            phase: RecycleBatchPhase::Preflight,
            completed: Vec::new(),
            failed_selection_id: id.map(str::to_owned),
            error,
        }
    }
}

fn checked(index: &Library, c: &RecycleConfirmation) -> Result<Film> {
    let id = selected_id(&c.selection_id)?;
    let row = index.selected_film(&id, &c.path)?;
    ensure!(
        c.name == row.name,
        "the confirmed film name changed; refresh the Library"
    );
    Ok(row)
}

/// Test the same source access and existing coordinator locks as the write. Do not
/// create the ordinary stage lock files during preflight on never-opened films.
fn available(film: &Film) -> Result<()> {
    let dir = windows_mutations::directory(
        &film.path,
        FILE_READ_ATTRIBUTES.0 | FILE_LIST_DIRECTORY.0 | DELETE.0,
        3,
    )?;
    ensure!(
        windows_mutations::id_for_handle(&dir)? == film.id,
        "the confirmed film changed"
    );
    for name in [".rw-film.lock", ".rw-stage.lock"] {
        let path = film.path.join(name);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            result => {
                result?;
            }
        }
        let file = disk::project_regular(&path, false, false, true)?;
        file.try_lock().context("the film is in use")?;
    }
    Ok(())
}

// The failure says what was recycled before the batch stopped; it is made once per batch, so its
// size doesn't matter (boxing it would change the app's call for nothing).
#[allow(clippy::result_large_err)]
pub(super) fn execute(
    index: &mut Library,
    confirmations: &[RecycleConfirmation],
    mut apply: impl FnMut(&mut Library, Film) -> Result<FilmChange>,
) -> std::result::Result<Vec<FilmChange>, RecycleBatchFailure> {
    let fail =
        |id: Option<&str>, e: anyhow::Error| RecycleBatchFailure::preflight(id, studio_error(e));
    index.rebuild().map_err(|e| fail(None, e))?;
    let mut ids = HashSet::new();
    let mut rows = Vec::with_capacity(confirmations.len());
    for c in confirmations {
        let row = (|| {
            let row = checked(index, c)?;
            ensure!(
                ids.insert(row.id.clone()),
                "the same film was confirmed twice"
            );
            available(&row)?;
            Ok(row)
        })()
        .map_err(|e| fail(Some(&c.selection_id), e))?;
        rows.push(row);
    }
    // The scan may spell a parent as a DOS path while an external registration
    // spells its child with a verbatim prefix. Compare Windows folder identities.
    let mut checked_ancestors = HashSet::new();
    for row in &rows {
        for parent in row.path.ancestors().skip(1) {
            if !checked_ancestors.insert(parent.to_owned()) {
                break;
            }
            let id = windows_mutations::folder_id(parent).map_err(|e| fail(Some(&row.id), e))?;
            if ids.contains(&id) {
                return Err(fail(
                    Some(&row.id),
                    anyhow::anyhow!("the confirmed films contain one another"),
                ));
            }
        }
    }
    let mut changes: Vec<FilmChange> = Vec::with_capacity(rows.len());
    for (row, confirmation) in rows.into_iter().zip(confirmations) {
        // Another process can still move a film after preflight. The native operation
        // checks the captured identity again on the DELETE handle before staging.
        let result = checked(index, confirmation).and_then(|_| apply(index, row));
        match result {
            Ok(change) => changes.push(change),
            Err(e) => {
                return Err(RecycleBatchFailure {
                    phase: RecycleBatchPhase::Apply,
                    completed: changes.into_iter().map(|c| c.source_id).collect(),
                    failed_selection_id: Some(confirmation.selection_id.clone()),
                    error: studio_error(e),
                });
            }
        }
    }
    Ok(changes)
}

#[allow(clippy::result_large_err)]
pub fn library_recycle_batch_confirmed(
    root: &Path,
    confirmations: &[RecycleConfirmation],
) -> std::result::Result<Vec<FilmChange>, RecycleBatchFailure> {
    if confirmations.is_empty() {
        return Ok(Vec::new());
    }
    let mut index =
        crate::library::index_for(root).map_err(|e| RecycleBatchFailure::preflight(None, e))?;
    execute(&mut index, confirmations, |index, row| {
        apply_row(index, root, row, Edit::Recycle)
    })
}

/// What a batch that stopped while applying did: the films that went, the one
/// being moved, whose outcome is not confirmed (Windows or the Library's record
/// can fail after the move, so it may already be in the Recycle Bin), and the
/// films after it, never reached. `current` is that film's quoted name.
pub fn recycle_stopped_words(done: usize, total: usize, current: &str, detail: &str) -> String {
    let rest = match total.saturating_sub(done + 1) {
        0 => String::new(),
        1 => " The film after it was not touched.".to_owned(),
        n => format!(" The {n} films after it were not touched."),
    };
    format!(
        "{done} of {total} films went to the Recycle Bin. Reelwright could not confirm what happened to {current}: it may already be in the Recycle Bin, or still in the Library.{rest} {detail}"
    )
}

#[cfg(test)]
mod words {
    /// S10 review (P2): the film being moved when the batch stopped is unconfirmed, never "did not".
    #[test]
    fn a_stopped_recycle_batch_says_the_current_film_is_unconfirmed() {
        let said = super::recycle_stopped_words(2, 5, "\"Four Stops\"", "Windows stopped the move.");
        assert!(said.starts_with("2 of 5 films went to the Recycle Bin."), "{said}");
        assert!(said.contains("could not confirm what happened to \"Four Stops\": it may already be in the Recycle Bin, or still in the Library"), "{said}");
        assert!(said.contains("The 2 films after it were not touched.") && !said.contains("did not"), "{said}");
        assert!(!super::recycle_stopped_words(0, 1, "\"A\"", "x").contains("not touched"));
    }
}
