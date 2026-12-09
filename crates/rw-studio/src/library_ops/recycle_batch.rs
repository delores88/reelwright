use super::*;
use serde::Serialize;
use std::{
    collections::HashSet,
    io::ErrorKind,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecycleBatchPhase {
    Preflight,
    Apply,
    /// Stopped by the user between films (0.8.1): `completed` went to the Recycle Bin,
    /// no film was being moved, and every film after them was not touched.
    Stopped,
    /// The film whose turn it was couldn't be made ready to move (0.8.2: the app couldn't
    /// close it): `completed` went, and it and every film after it were not touched.
    NotReady,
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
// size doesn't matter (boxing it would change the app's call for nothing). The tests' way in: the
// app goes through execute_each.
#[cfg(test)]
#[allow(clippy::result_large_err)]
pub(super) fn execute(
    index: &mut Library,
    confirmations: &[RecycleConfirmation],
    stop: &AtomicBool,
    apply: impl FnMut(&mut Library, Film) -> Result<FilmChange>,
) -> std::result::Result<Vec<FilmChange>, RecycleBatchFailure> {
    execute_each(index, confirmations, stop, |_| Ok(()), apply)
}

/// As `execute`, with `ready` called for each film right before it moves: after every film is
/// checked and after the stop check, so never for a film the batch doesn't reach. The app closes
/// the film it has open there (0.8.2): that film stays open until its turn, and a delete stopped
/// or failed before it leaves it open. An error from `ready` ends the batch with that film and
/// the ones after it untouched.
#[allow(clippy::result_large_err)]
pub(super) fn execute_each(
    index: &mut Library,
    confirmations: &[RecycleConfirmation],
    stop: &AtomicBool,
    mut ready: impl FnMut(&RecycleConfirmation) -> StudioResult<()>,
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
        // A stop asked for before this film (while the ones before it moved, or before the
        // first): it and every film after it stay where they are. A film already being moved
        // finishes first, so what went is always whole films.
        if stop.load(Ordering::SeqCst) {
            return Err(stopped(changes));
        }
        if let Err(error) = ready(confirmation) {
            return Err(RecycleBatchFailure {
                phase: RecycleBatchPhase::NotReady,
                completed: changes.into_iter().map(|c| c.source_id).collect(),
                failed_selection_id: Some(confirmation.selection_id.clone()),
                error,
            });
        }
        // A stop asked for while this film was made ready (Keep the rest while the app closed
        // the film it had open): the film hasn't started to move, so it stays with the ones after it.
        if stop.load(Ordering::SeqCst) {
            return Err(stopped(changes));
        }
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
    // Checked before each film moves: set it (from any thread) and the batch ends after the
    // film being moved, as a `Stopped` failure naming the films that went.
    stop: &AtomicBool,
) -> std::result::Result<Vec<FilmChange>, RecycleBatchFailure> {
    library_recycle_batch_confirmed_each(root, confirmations, stop, |_| Ok(()))
}

/// As `library_recycle_batch_confirmed`, with `ready` called for each film right before it
/// moves (0.8.2): the app closes the film it has open when the batch reaches it. An error from
/// `ready` ends the batch as a `NotReady` failure: that film and the ones after it stay.
#[allow(clippy::result_large_err)]
pub fn library_recycle_batch_confirmed_each(
    root: &Path,
    confirmations: &[RecycleConfirmation],
    stop: &AtomicBool,
    ready: impl FnMut(&RecycleConfirmation) -> StudioResult<()>,
) -> std::result::Result<Vec<FilmChange>, RecycleBatchFailure> {
    if confirmations.is_empty() {
        return Ok(Vec::new());
    }
    let mut index =
        crate::library::index_for(root).map_err(|e| RecycleBatchFailure::preflight(None, e))?;
    execute_each(&mut index, confirmations, stop, ready, |index, row| {
        apply_row(index, root, row, Edit::Recycle)
    })
}

/// What a batch the user stopped did: the films that went, and that the rest stay.
pub fn recycle_kept_words(done: usize, total: usize) -> String {
    let rest = total.saturating_sub(done);
    match (done, rest) {
        (0, _) => "Nothing went to the Recycle Bin.".to_owned(),
        (_, 0) => format!("All {total} films went to the Recycle Bin."),
        (1, 1) => "1 of 2 films went to the Recycle Bin. The other one stays in the Library.".to_owned(),
        (_, 1) => format!("{done} of {total} films went to the Recycle Bin. The last one stays in the Library."),
        _ => format!("{done} of {total} films went to the Recycle Bin. The other {rest} stay in the Library."),
    }
}

/// A batch the user stopped: the films that went, and nothing about the ones that stay.
fn stopped(changes: Vec<FilmChange>) -> RecycleBatchFailure {
    RecycleBatchFailure {
        phase: RecycleBatchPhase::Stopped,
        completed: changes.into_iter().map(|c| c.source_id).collect(),
        failed_selection_id: None,
        error: StudioError::new("stopped", "Delete stopped", "", ""),
    }
}

/// What a batch says when the film open in the app couldn't be closed when the delete reached it
/// (NotReady): why first, then what went and what stays, then how to get those back and how to
/// finish the delete. `open` is that film's quoted name. Returns (detail, fix).
pub fn recycle_not_closed_words(done: usize, total: usize, open: &str) -> (String, String) {
    // "Didn't close in time": true too when the app closed it after the wait ended.
    let why = format!("Reelwright didn't close {open} in time to move it.");
    let rest = total.saturating_sub(done);
    let them = if rest <= 1 { "it" } else { "them" };
    let close = format!("{open} if it's still open (File > Close film), then delete {them} again.");
    if done == 0 {
        let stays = if total <= 1 { "It stays in the Library.".to_owned() } else { format!("Nothing went to the Recycle Bin: all {total} films stay in the Library.") };
        return (format!("{why} {stays}"), format!("Close {close}"));
    }
    let what = if rest <= 1 { "the last one" } else { "the rest" };
    (
        format!("{why} {}", recycle_kept_words(done, total)),
        format!("Films that went to the Recycle Bin can be put back until it is emptied. To delete {what}, close {close}"),
    )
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

    #[test]
    fn a_batch_the_user_stopped_says_what_went_and_that_the_rest_stay() {
        assert_eq!(super::recycle_kept_words(1, 4), "1 of 4 films went to the Recycle Bin. The other 3 stay in the Library.");
        assert_eq!(super::recycle_kept_words(3, 4), "3 of 4 films went to the Recycle Bin. The last one stays in the Library.");
        assert_eq!(super::recycle_kept_words(1, 2), "1 of 2 films went to the Recycle Bin. The other one stays in the Library.");
        assert_eq!(super::recycle_kept_words(0, 4), "Nothing went to the Recycle Bin.");
    }

    /// The film open in the app couldn't be closed in its turn: the words say why, what went, that
    /// the other films stay, how to put back the ones that went, and how to finish the delete.
    #[test]
    fn a_delete_stopped_at_the_open_film_says_why_and_what_stays() {
        let words = |done, total| super::recycle_not_closed_words(done, total, "\"Week in Review\"");
        let (detail, fix) = words(1, 3);
        assert_eq!(detail, "Reelwright didn't close \"Week in Review\" in time to move it. 1 of 3 films went to the Recycle Bin. The other 2 stay in the Library.");
        assert_eq!(fix, "Films that went to the Recycle Bin can be put back until it is emptied. To delete the rest, close \"Week in Review\" if it's still open (File > Close film), then delete them again.");
        let (detail, fix) = words(1, 2);
        assert_eq!(detail, "Reelwright didn't close \"Week in Review\" in time to move it. 1 of 2 films went to the Recycle Bin. The other one stays in the Library.");
        assert_eq!(fix, "Films that went to the Recycle Bin can be put back until it is emptied. To delete the last one, close \"Week in Review\" if it's still open (File > Close film), then delete it again.");
        let (detail, fix) = words(0, 3);
        assert_eq!(detail, "Reelwright didn't close \"Week in Review\" in time to move it. Nothing went to the Recycle Bin: all 3 films stay in the Library.");
        assert_eq!(fix, "Close \"Week in Review\" if it's still open (File > Close film), then delete them again.");
        let (detail, fix) = words(0, 1);
        assert_eq!(detail, "Reelwright didn't close \"Week in Review\" in time to move it. It stays in the Library.");
        assert_eq!(fix, "Close \"Week in Review\" if it's still open (File > Close film), then delete it again.");
    }
}
