//! Recovery records live in the locally locked Library state. Explorer restores
//! to its recorded deletion directory; return that same identity to its former
//! parent, without replacing anything created since the user's confirmation.
use super::{Library, atomic_json, disk, windows_ops as win};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_LIST_DIRECTORY};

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
            let staged = r.stage.join(name);
            if win::folder_id(&r.stage).ok().as_deref() == Some(r.stage_id.as_str())
                && win::folder_id(&staged).ok().as_deref() == Some(id.as_str())
                && r.original.try_exists().unwrap_or(false)
                && win::folder_id(&r.original).ok().as_deref() != Some(id.as_str())
            {
                conflicts.push(super::RestoreConflict {
                    selection_id: id,
                    original: r.original,
                    restored: staged,
                    reason: "original_name_occupied",
                });
            }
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

    pub(crate) fn recover_recycles(&mut self) -> Result<()> {
        let mut s = self.settings()?;
        if s.recycles.is_empty() {
            return Ok(());
        }
        let mut changed = false;
        for (id, r) in s.recycles.clone() {
            let Some(parent) = r.original.parent() else {
                continue;
            };
            let Some(name) = r.original.file_name() else {
                continue;
            };
            if r.stage.parent() != Some(parent)
                || !r
                    .stage
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with(".rw-recycle-"))
            {
                continue;
            }
            let Ok(_ancestors) = disk::ProjectDir::root(parent.parent().unwrap_or(parent), false)
            else {
                continue;
            };
            let Ok(parent_pin) = win::directory(parent, FILE_LIST_DIRECTORY.0, 3) else {
                continue;
            };
            if win::id_for_handle(&parent_pin)?.as_str() != r.parent_id {
                continue;
            }
            // Before any ACL or pathname operation ensure that this is still
            // our private staging directory. Unavailable volumes are retryable.
            let Ok(stage) = win::stage_control(&r.stage) else {
                continue;
            };
            if win::id_for_handle(&stage)?.as_str() != r.stage_id {
                continue;
            }
            let child = r.stage.join(name);
            if win::folder_id(&r.original).ok().as_deref() == Some(id.as_str()) {
                // A pre-rename crash or a prior successful reconciliation.
            } else if let Ok(held) = win::directory(&child, FILE_LIST_DIRECTORY.0 | DELETE.0, 3) {
                if win::id_for_handle(&held)? != id {
                    continue;
                }
                win::set_stage_sealed(&stage, false)?;
                // SetFileInformationByHandle with ReplaceIfExists=false. A
                // replacement film keeps its name, and our restore stays staged.
                if win::rename_dir(&held, &r.original).is_err() {
                    continue;
                }
            } else {
                // Covers a crash after Shell moved the object but before the
                // staging ACL or local success record was restored.
                if !r.bin_verified
                    && win::moved_path(&r.original, &id)?.is_some_and(|p| win::is_bin_payload(&p))
                {
                    win::set_stage_sealed(&stage, false)?;
                    s.recycles.get_mut(&id).unwrap().bin_verified = true;
                    s.external.remove(&id);
                    s.last_opened.remove(&id);
                    changed = true;
                }
                continue;
            }
            if win::folder_id(&r.original).ok().as_deref() != Some(id.as_str()) {
                continue;
            }
            if r.registered {
                s.external.insert(id.clone(), r.original.clone());
            }
            if let Some(t) = r.recent {
                s.last_opened.insert(id.clone(), t);
            }
            s.recycles.remove(&id);
            changed = true;
            // Never recursively remove staging; a foreign child must survive.
            let _ = win::remove_empty_stage(&stage);
        }
        if changed {
            atomic_json(&self.settings_path, &s)?;
        }
        Ok(())
    }
}
