//! Recovery records live in the locally locked Library state. Explorer restores
//! to its recorded deletion directory; return that same identity to its former
//! parent, without replacing anything created since the user's confirmation.
//!
//! A record stays until its film is back: there is no pruning by age. A refresh
//! checks each record by path and file identity only, never by listing the Bin.
//! What stops a film coming back is written to `recovery.log` in the Library's
//! state, and a film found but not moved back is shown in the Library.
use super::{Library, atomic_json, disk, windows_ops as win};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, READ_CONTROL,
};

/// The log keeps its newer half past this size.
const LOG_MAX: usize = 256 * 1024;

enum Outcome {
    /// The film is back under its own name: drop the record.
    Back,
    /// The Shell's move into the Bin is now confirmed (a crash came before the record said so).
    Verified,
    /// Still in the Recycle Bin, or not found: keep the record.
    Waiting,
}

/// The folder's identity, opened with only what a film the Shell left with an empty ACL still
/// allows: reading attributes, which comes from the list right on the folder it is in.
fn id_at(path: &Path) -> Option<String> {
    win::entry(path, FILE_READ_ATTRIBUTES.0, 7)
        .ok()
        .and_then(|f| win::id_for_handle(&f).ok())
}

/// The folder at `path`, held so that nothing can rename or delete it, if it is `id`.
fn hold(path: &Path, id: &str) -> Result<File> {
    let f = win::entry(path, READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0, 3)?;
    ensure!(
        win::id_for_handle(&f)? == id,
        "the folder at {} changed",
        path.display()
    );
    Ok(f)
}

fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

/// Nothing but the film is in the staging folder.
fn only(stage: &Path, name: &std::ffi::OsStr) -> bool {
    fs::read_dir(stage).is_ok_and(|entries| {
        entries
            .map(|e| e.map(|e| e.file_name()))
            .all(|n| n.is_ok_and(|n| n == name))
    })
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct RecycleRecord {
    original: PathBuf,
    parent_id: String,
    stage: PathBuf,
    stage_id: String,
    registered: bool,
    recent: Option<i64>,
    pub(crate) bin_verified: bool,
}
impl RecycleRecord {
    pub(crate) fn relinquish_association(&mut self) {
        self.registered = false;
        self.recent = None;
    }
}

impl Library {
    pub fn recycle_restore_conflicts(&self) -> Result<Vec<serde_json::Value>> {
        self.restore_conflicts()?
            .into_iter()
            .map(|r| Ok(serde_json::to_value(r)?))
            .collect()
    }
    pub(crate) fn restore_conflicts(&self) -> Result<Vec<super::RestoreConflict>> {
        let mut conflicts = Vec::new();
        for (id, r) in self.settings()?.recycles {
            let Some(name) = r.original.file_name() else {
                continue;
            };
            // The staging folder may be ours or one the Shell recreated at its path.
            let staged = r.stage.join(name);
            if id_at(&staged).as_deref() != Some(id.as_str()) {
                continue;
            }
            let reason = if r.original.try_exists().unwrap_or(false)
                && id_at(&r.original).as_deref() != Some(id.as_str())
            {
                "original_name_occupied"
            } else {
                "not_moved_back"
            };
            conflicts.push(super::RestoreConflict {
                selection_id: id,
                original: r.original,
                restored: staged,
                reason,
            });
        }
        Ok(conflicts)
    }
    #[doc(hidden)]
    pub fn plan_recycle(
        &self,
        id: &str,
        original: &Path,
        stage: &Path,
        stage_id: &str,
    ) -> Result<()> {
        let mut s = self.settings()?;
        // A restored film can be recycled again after its previous journal is reconciled.
        ensure!(
            !s.recycles.contains_key(id),
            "another recycle or restore is pending for this film"
        );
        let parent = original.parent().context("missing source parent")?;
        ensure!(
            stage.parent() == Some(parent),
            "recycle staging must be beside the film"
        );
        s.recycles.insert(
            id.into(),
            RecycleRecord {
                original: original.to_owned(),
                parent_id: win::folder_id(parent)?,
                stage: stage.to_owned(),
                stage_id: stage_id.to_owned(),
                registered: s.external.contains_key(id),
                recent: s.last_opened.get(id).copied(),
                bin_verified: false,
            },
        );
        atomic_json(&self.settings_path, &s)
    }

    #[doc(hidden)]
    pub fn mark_recycled(&self, id: &str) -> Result<()> {
        let mut s = self.settings()?;
        s.recycles
            .get_mut(id)
            .context("missing recycle recovery record")?
            .bin_verified = true;
        s.external.remove(id);
        s.last_opened.remove(id);
        atomic_json(&self.settings_path, &s)
    }

    /// Write why a film did not come back to `recovery.log` (newest last), and to stderr.
    fn note(&self, id: &str, reason: &anyhow::Error) {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let line = format!("{at} film {id}: {reason:#}\n");
        eprintln!("Library recovery: {}", line.trim_end());
        let path = self.settings_path.with_file_name("recovery.log");
        let mut log = fs::read(&path).unwrap_or_default();
        if log.len() > LOG_MAX {
            let cut = log.len() - LOG_MAX / 2;
            let cut = log[cut..].iter().position(|b| *b == b'\n').map_or(cut, |n| cut + n + 1);
            log.drain(..cut);
        }
        log.extend_from_slice(line.as_bytes());
        let _ = (|| -> Result<()> {
            let mut f = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
            f.write_all(&log)?;
            f.persist(&path)?;
            Ok(())
        })();
    }

    pub(crate) fn recover_recycles(&mut self) -> Result<()> {
        let mut s = self.settings()?;
        if s.recycles.is_empty() {
            return Ok(());
        }
        // A film comes back by a rename into the Library's folder, which needs write sharing on
        // the Library's own handle to it (else ERROR_SHARING_VIOLATION). A Library opened afresh,
        // as for every app command, holds the folder without it: hold it as a delete does.
        if let Err(e) = self.pin_for_folder_updates() {
            let e = e.context("the Library's folder can't be held for the move back");
            for id in s.recycles.keys() {
                self.note(id, &e);
            }
            return Ok(());
        }
        let mut changed = false;
        for (id, r) in s.recycles.clone() {
            match self.recover(&id, &r) {
                Ok(Outcome::Back) => {
                    if r.registered {
                        s.external.insert(id.clone(), r.original.clone());
                    }
                    if let Some(t) = r.recent {
                        s.last_opened.insert(id.clone(), t);
                    }
                    s.recycles.remove(&id);
                    changed = true;
                }
                Ok(Outcome::Verified) => {
                    s.recycles.get_mut(&id).unwrap().bin_verified = true;
                    s.external.remove(&id);
                    s.last_opened.remove(&id);
                    changed = true;
                }
                Ok(Outcome::Waiting) => {}
                Err(e) => self.note(&id, &e),
            }
        }
        if changed {
            atomic_json(&self.settings_path, &s)?;
        }
        Ok(())
    }

    /// Bring one deleted film back if the Shell has restored it: into its recorded staging
    /// folder (ours, or a plain one the Shell recreated at that path after we removed ours),
    /// then back under its own name, with the Library's permissions on it and everything in it.
    fn recover(&self, id: &str, r: &RecycleRecord) -> Result<Outcome> {
        let parent = r.original.parent().context("the record names no folder for the film")?;
        let name = r.original.file_name().context("the record names no film")?;
        ensure!(
            r.stage.parent() == Some(parent)
                && r.stage
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with(".rw-recycle-")),
            "the recorded staging folder is not beside the film"
        );
        let _ancestors = disk::ProjectDir::root(parent.parent().unwrap_or(parent), false)
            .context("the Library's folder can't be reached")?;
        let parent_pin = win::directory(parent, FILE_LIST_DIRECTORY.0, 3)
            .context("the film's folder can't be reached")?;
        ensure!(
            win::id_for_handle(&parent_pin)? == r.parent_id,
            "the film's folder was replaced"
        );
        if id_at(&r.original).as_deref() == Some(id) {
            // A crash before the film left, or after it came back.
            let _film = hold(&r.original, id)?;
            self.settle(id, &r.original)?;
            if let Ok(stage) = win::stage_control(&r.stage)
                && win::id_for_handle(&stage)? == r.stage_id
            {
                let _ = win::remove_empty_stage(&stage);
            }
            return Ok(Outcome::Back);
        }
        // Before any ACL or pathname operation, hold the staging folder: a plain directory
        // (directory() refuses links), which nothing can rename while we hold it.
        let stage = match win::stage_control(&r.stage) {
            Ok(stage) => stage,
            Err(e) if missing(&e) => return self.away(id, r, None),
            Err(e) => return Err(e.context("the staging folder can't be opened")),
        };
        let ours = win::id_for_handle(&stage)? == r.stage_id;
        let staged = r.stage.join(name);
        // No list right or SYNCHRONIZE: a film the Shell restored with an empty ACL grants none.
        let held = match win::entry(&staged, DELETE.0 | FILE_READ_ATTRIBUTES.0, 3) {
            Ok(held) => held,
            Err(e) if missing(&e) => return self.away(id, r, ours.then_some(&stage)),
            Err(e) => return Err(e.context("the restored film can't be opened")),
        };
        ensure!(
            win::id_for_handle(&held)? == id,
            "a different folder is in {} under the film's name; it is left alone",
            r.stage.display()
        );
        if ours {
            // A crash may have left it sealed.
            win::set_stage_sealed(&stage, false)?;
        }
        // SetFileInformationByHandle with ReplaceIfExists=false. A replacement film keeps its
        // name, and the restored one stays staged.
        let moved = win::rename_dir(&held, &r.original);
        drop(held);
        if let Err(e) = moved {
            let taken = r.original.try_exists().unwrap_or(false);
            // It stays where it is, but readable there.
            let unlocked = (|| -> Result<()> {
                if ours {
                    // Our staging folder offers nothing to inherit until it is handed back.
                    ensure!(
                        only(&r.stage, name),
                        "other things are in its staging folder, so its permissions are left as they are"
                    );
                    win::stage_inherits(&stage)?;
                }
                let _film = hold(&staged, id)?;
                win::reinherit_tree(&staged)?;
                Ok(())
            })();
            if let Err(more) = unlocked {
                self.note(id, &more.context("the film stays where the Shell put it, and is still locked"));
            }
            return Err(e.context(if taken {
                "its name is taken in its folder, so it stays in the staging folder"
            } else {
                "it could not be moved back"
            }));
        }
        let _film = hold(&r.original, id)?;
        // Never remove a staging folder recursively; anything else in it stays.
        let _ = win::remove_empty_stage(&stage);
        self.settle(id, &r.original)?;
        Ok(Outcome::Back)
    }

    /// Give a film back under its own name the Library's permissions again, which is what makes
    /// a film 0.8.2 locked readable. A film that already opens but whose permissions the user may
    /// not change (another account or an elevated tool made it) is back as it is, as in 0.8.2:
    /// keeping its record would block deleting it again and hide an added folder.
    fn settle(&self, id: &str, original: &Path) -> Result<()> {
        match win::reinherit_tree(original) {
            Ok(_) => Ok(()),
            Err(e) if fs::read_dir(original).is_ok() => {
                self.note(
                    id,
                    &e.context("the film is back; its permissions are left as they are"),
                );
                Ok(())
            }
            Err(e) => Err(e.context("the film is back, but its permissions could not be restored")),
        }
    }

    /// The film isn't back: it is in the Recycle Bin, or elsewhere. Confirms a Bin move a crash
    /// left unrecorded, and removes our staging folder once it is empty after a finished delete
    /// (0.8.2 kept one per delete; a Restore recreates the path).
    fn away(&self, id: &str, r: &RecycleRecord, ours: Option<&File>) -> Result<Outcome> {
        let verified = !r.bin_verified
            && win::moved_path(&r.original, id)?.is_some_and(|p| win::is_bin_payload(&p));
        if let Some(stage) = ours {
            if verified {
                // A crash came between the Shell's move and the unseal.
                win::set_stage_sealed(stage, false)?;
            }
            if r.bin_verified || verified {
                let _ = win::remove_empty_stage(stage);
            }
        }
        Ok(if verified {
            Outcome::Verified
        } else {
            Outcome::Waiting
        })
    }
}
