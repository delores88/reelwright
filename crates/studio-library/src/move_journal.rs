//! A cross-volume move creates a new Windows directory identity. Capture the
//! original user association before publishing that copy, and keep it until
//! both the durable settings and the rebuildable index reflect the outcome.
use crate::{Library, atomic_json, disk, scan, windows_ops as win};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct MoveRecord {
    source: PathBuf,
    source_parent_id: String,
    target: PathBuf,
    target_parent_id: String,
    target_id: String,
    registered: bool,
    recent: Option<i64>,
}

enum Entry {
    Original,
    Absent,
    Other,
    Unavailable,
}

/// Distinguish a missing entry in the same parent from an unavailable volume
/// or a different object now occupying its name. Pin ancestors before probing.
fn entry(path: &Path, parent_id: &str, expected: &str) -> Entry {
    let Some(parent) = path.parent() else {
        return Entry::Unavailable;
    };
    let Ok(_pin) = disk::ProjectDir::root(parent, false) else {
        return Entry::Unavailable;
    };
    if win::folder_id(parent).ok().as_deref() != Some(parent_id) {
        return Entry::Unavailable;
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Entry::Absent,
        Err(_) => Entry::Unavailable,
        Ok(_) => match win::folder_id(path) {
            Ok(id) if id == expected => Entry::Original,
            Ok(_) => Entry::Other,
            Err(_) => Entry::Unavailable,
        },
    }
}

impl Library {
    #[doc(hidden)]
    pub fn pending_move_target_id(&self, id: &str) -> Result<Option<String>> {
        Ok(self.settings()?.moves.get(id).map(|r| r.target_id.clone()))
    }

    #[doc(hidden)]
    pub fn check_move_available(&self, id: &str) -> Result<()> {
        if let Some(r) = self.settings()?.moves.get(id) {
            bail!(
                "the interrupted move kept both folders. Confirm the copy at {} before recycling the original, or move the copy aside to retry",
                r.target.display()
            );
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn plan_move(&self, id: &str, source: &Path, target_id: &str, target: &Path) -> Result<()> {
        let mut settings = self.settings()?;
        anyhow::ensure!(
            !settings.moves.contains_key(id),
            "an interrupted move already exists for this film"
        );
        let record = MoveRecord {
            source: source.to_owned(),
            target: target.to_owned(),
            target_id: target_id.to_owned(),
            source_parent_id: win::folder_id(
                source.parent().context("missing move source parent")?,
            )?,
            target_parent_id: win::folder_id(
                target.parent().context("missing move target parent")?,
            )?,
            registered: settings.external.contains_key(id),
            recent: settings.last_opened.get(id).copied(),
        };
        settings.moves.insert(id.into(), record);
        atomic_json(&self.settings_path, &settings)
    }

    pub(crate) fn recover_moves(&mut self) -> Result<()> {
        let mut settings = self.settings()?;
        let mut complete = Vec::new();
        let mut targets = Vec::new();
        for (id, record) in settings.moves.clone() {
            let source = entry(&record.source, &record.source_parent_id, &id);
            let target = entry(&record.target, &record.target_parent_id, &record.target_id);
            match (source, target) {
                // Pre-publication interruption, or the user moved the preserved
                // copy aside. The verified old folder remains authoritative.
                (Entry::Original, Entry::Absent | Entry::Other) => complete.push(id),
                (Entry::Absent | Entry::Other, Entry::Original) => {
                    if !scan::is_film(&record.target)
                        || settings.recycles.get(&id).is_some_and(|r| !r.bin_verified)
                    {
                        continue;
                    }
                    // A rename outside the Library and an in-progress Bin
                    // stage do not grant permission to transfer ownership.
                    if win::resolve_saved(&record.source, &id)?.is_some() {
                        continue;
                    }
                    let target_pin = disk::ProjectDir::root(&record.target, false)?;
                    if win::folder_id(&record.target)? != record.target_id {
                        continue;
                    }
                    settings.external.remove(&id);
                    let recent = settings.last_opened.remove(&id).max(record.recent);
                    if record.registered {
                        settings
                            .external
                            .insert(record.target_id.clone(), record.target.clone());
                    }
                    if let Some(time) = recent {
                        let saved = settings
                            .last_opened
                            .entry(record.target_id.clone())
                            .or_insert(time);
                        *saved = (*saved).max(time);
                    }
                    if let Some(recycle) = settings.recycles.get_mut(&id) {
                        recycle.relinquish_association();
                    }
                    targets.push((record.target_id, target_pin));
                    complete.push(id);
                }
                // Both originals, an unavailable volume, or an unconfirmed
                // replacement: keep the intent. Recovery never removes either folder.
                _ => (),
            }
        }
        if complete.is_empty() {
            return Ok(());
        }
        atomic_json(&self.settings_path, &settings)?;
        self.rebuild_index()?;
        // Pin each published directory across both commits, and only retire an
        // intent after the verified identity can be read back from SQLite.
        for (target_id, _pin) in &targets {
            self.details(target_id)?;
        }
        let mut saved = self.settings()?;
        for id in complete {
            saved.moves.remove(&id);
        }
        atomic_json(&self.settings_path, &saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Filter;

    #[test]
    fn interrupted_move_preserves_external_and_recent_through_sqlite_failure() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let library = sandbox.path().join("Library");
        let state = sandbox.path().join("state");
        let original = tempfile::Builder::new()
            .prefix("external-")
            .tempdir_in(sandbox.path())?;
        let source = original.path().canonicalize()?;
        fs::write(source.join("brief.md"), "A move fixture.")?;
        let mut index = Library::open(&library, &state)?;
        index.add_folder(&source)?;
        let id = win::folder_id(&source)?;
        index.touch(&id)?;
        let original_time = index.settings()?.last_opened[&id];

        let stage = tempfile::Builder::new()
            .prefix(".rw-copy-")
            .tempdir_in(&library)?;
        fs::copy(source.join("brief.md"), stage.path().join("brief.md"))?;
        let replacement = win::folder_id(stage.path())?;
        let target = library.canonicalize()?.join("Cut");
        index.plan_move(&id, &source, &replacement, &target)?;
        drop(index);
        let index = Library::open(&library, &state)?;
        assert!(index.settings()?.moves.is_empty());
        assert_eq!(index.settings()?.external.get(&id), Some(&source));
        println!(
            "PASS interrupted before publication retained original registration and recent time"
        );

        index.plan_move(&id, &source, &replacement, &target)?;
        drop(index);
        fs::rename(stage.path(), &target).context("publish disposable copy")?;
        let _ = stage.keep();
        let mut index = Library::open(&library, &state)?;
        index.rebuild()?;
        assert!(index.settings()?.moves.contains_key(&id));
        assert_eq!(index.settings()?.external.get(&id), Some(&source));
        assert!(index.details(&id).is_ok() && index.details(&replacement).is_ok());
        assert_eq!(
            fs::read(target.join("brief.md"))?,
            fs::read(source.join("brief.md"))?
        );
        println!(
            "PASS interruption after publication kept both identities; original still owns external registration"
        );

        // Only this test's disposable source is retired. A different folder
        // occupies the target while the move journal is reopened.
        drop(index);
        original.close().context("retire disposable original")?;
        let kept = library.join(".preserved");
        fs::rename(&target, &kept)?;
        fs::create_dir(&target)?;
        fs::write(target.join("brief.md"), "Independent replacement")?;
        let other_id = win::folder_id(&target)?;
        let mut index = Library::open(&library, &state)?;
        index.rebuild()?;
        assert!(index.settings()?.moves.contains_key(&id));
        assert!(!index.settings()?.external.contains_key(&other_id));
        assert!(!index.settings()?.last_opened.contains_key(&other_id));
        println!(
            "PASS different folder at published name did not inherit the external grant or recent time"
        );

        index.db.execute_batch("CREATE TRIGGER fixture_fail_move BEFORE INSERT ON films BEGIN SELECT RAISE(ABORT,'fixture index failure'); END;")?;
        let settings_path = index.settings_path.clone();
        drop(index);
        fs::rename(&target, library.join("Independent")).context("move replacement aside")?;
        fs::rename(&kept, &target).context("restore copied film to the target name")?;
        let error = Library::open(&library, &state)
            .err()
            .context("expected injected SQLite failure")?;
        assert!(format!("{error:#}").contains("fixture index failure"));
        let pending: crate::Settings = serde_json::from_reader(fs::File::open(settings_path)?)?;
        assert!(pending.moves.contains_key(&id));
        assert_eq!(pending.external.get(&replacement), Some(&target));
        assert_eq!(pending.last_opened.get(&replacement), Some(&original_time));
        crate::Connection::open(state.join("index.sqlite3"))?
            .execute_batch("DROP TRIGGER fixture_fail_move")?;
        let mut index = Library::open(&library, &state)?;
        for _ in 0..2 {
            index.rebuild()?;
            let committed = index.settings()?;
            assert!(committed.moves.is_empty() && !committed.external.contains_key(&id));
            assert_eq!(committed.external.get(&replacement), Some(&target));
            assert_eq!(
                committed.last_opened.get(&replacement),
                Some(&original_time)
            );
            assert!(index.details(&id).is_err());
            assert!(
                index
                    .films(&Filter {
                        view: Some("recent".into()),
                        ..Default::default()
                    })?
                    .iter()
                    .any(|f| f.id == replacement)
            );
        }
        println!(
            "PASS SQLite failure after settings transfer retained intent; reopen and repeated rebuild restored one external association and original recent time"
        );
        Ok(())
    }
}
