//! Per-GPU slot locks with a VRAM budget.
//!
//! The pattern is the build PC's render script (the author's earlier explainer tooling, October
//! 2026): a slot is an entry on this computer's disk, a heartbeat keeps it
//! fresh, and a slot nobody has touched for five minutes is stale and can be
//! taken. That script counted three slots for one GPU; here each slot also
//! reserves VRAM, and a job is admitted only when the GPU's budget has room:
//!
//! ```text
//! others + held + needed  <=  total - reserve
//! ```
//!
//! `held` is what Reelwright's own running jobs reserved. `others` is what
//! everyone else uses on that GPU. `nvidia-smi` only reports one total, which
//! includes Reelwright's own jobs once they have allocated, so `others` is
//! the larger of two estimates: what was in use when the first slot was
//! taken, and what is in use now minus what Reelwright reserved.

use crate::{
    error::{BridgeError, ErrorKind, Result},
    profile::{atomic_bytes, validate_id},
    protocol::{GpuInfo, now, valid_job_id},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// A slot not refreshed for this long belongs to a holder that is gone.
pub const STALE_AFTER_SECS: u64 = 300;
const HEARTBEAT: Duration = Duration::from_secs(30);

/// One held slot, as saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldSlot {
    pub job: String,
    pub vram_mb: u32,
    /// VRAM others were using when this slot's first neighbour was admitted.
    pub others_mb: u32,
    pub acquired_at: u64,
    pub heartbeat_at: u64,
    pub pid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// The GPU already runs as many of Reelwright's jobs as allowed.
    SlotsFull { max: u32 },
    /// Not enough VRAM inside the budget.
    NoRoom { free_mb: u32, needed_mb: u32 },
}

/// The pure admission rule. `gpu` is a fresh `nvidia-smi` reading; `held`
/// holds only fresh slots. Returns the `others` estimate to save with the
/// new slot.
pub fn admit(
    gpu: &GpuInfo,
    held: &[HeldSlot],
    needed_mb: u32,
    reserve_mb: u32,
    max_slots: u32,
) -> std::result::Result<u32, Denied> {
    if held.len() as u32 >= max_slots {
        return Err(Denied::SlotsFull { max: max_slots });
    }
    let held_mb: u32 = held.iter().map(|slot| slot.vram_mb).sum();
    let baseline = held.iter().map(|slot| slot.others_mb).max();
    let now_others = gpu.vram_used_mb.saturating_sub(held_mb);
    let others = baseline.map_or(gpu.vram_used_mb, |b| b.max(now_others));
    let budget = gpu.vram_total_mb.saturating_sub(reserve_mb);
    let free = budget.saturating_sub(others).saturating_sub(held_mb);
    if needed_mb > free {
        return Err(Denied::NoRoom {
            free_mb: free,
            needed_mb,
        });
    }
    Ok(others)
}

pub fn explain_denied(name: &str, gpu: &GpuInfo, denied: Denied) -> BridgeError {
    match denied {
        Denied::SlotsFull { max } => BridgeError::new(
            ErrorKind::GpuBusy,
            format!("{name} is already running Reelwright jobs"),
            format!("{} on {name} is running {max} of your jobs, which is the most Reelwright starts on one card at a time.", gpu.name),
            "Wait for one to finish, then start this one.",
        ),
        Denied::NoRoom { free_mb, needed_mb } => BridgeError::new(
            ErrorKind::GpuBusy,
            format!("{name}'s graphics card is busy right now"),
            format!(
                "This job needs about {:.1} GB of graphics memory, and {} on {name} has {:.1} GB to spare after what is already in use and what Reelwright keeps free for whoever is sitting at it.",
                needed_mb as f64 / 1024.0,
                gpu.name,
                free_mb as f64 / 1024.0
            ),
            format!("Close graphics-heavy apps on {name}, or wait for its current work to finish."),
        ),
    }
}

/// Slot files for every helper, under this computer's state folder.
#[derive(Clone, Debug)]
pub struct SlotStore {
    root: PathBuf,
}

/// A held slot. Dropping it releases the slot.
#[derive(Debug)]
pub struct SlotGuard {
    file: PathBuf,
    alive: Arc<AtomicBool>,
}
impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        let _ = fs::remove_file(&self.file);
    }
}

impl SlotStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.join("slots"),
        }
    }
    fn gpu_dir(&self, helper_id: &str, gpu_index: u32) -> Result<PathBuf> {
        validate_id(helper_id)?;
        let dir = self.root.join(helper_id).join(format!("gpu{gpu_index}"));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
    fn lock(&self, dir: &Path) -> Result<fs::File> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(dir.join("slots.lock"))?;
        fs2::FileExt::lock_exclusive(&lock)?;
        Ok(lock)
    }
    /// Fresh slots in `dir`; stale and unreadable ones are removed.
    fn fresh(dir: &Path, at: u64) -> Vec<HeldSlot> {
        let mut held = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let slot = fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<HeldSlot>(&bytes).ok())
                .filter(|slot| at.saturating_sub(slot.heartbeat_at) <= STALE_AFTER_SECS);
            match slot {
                Some(slot) => held.push(slot),
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        held
    }
    /// The slots Reelwright holds on one GPU right now.
    pub fn held(&self, helper_id: &str, gpu_index: u32) -> Result<Vec<HeldSlot>> {
        let dir = self.gpu_dir(helper_id, gpu_index)?;
        let _lock = self.lock(&dir)?;
        Ok(Self::fresh(&dir, now()))
    }
    /// Take a slot for `job` on `gpu`, or say why not. `gpu` must be a
    /// reading taken just now, so the helper is checked before every job.
    pub fn try_acquire(
        &self,
        helper_id: &str,
        gpu: &GpuInfo,
        job: &str,
        needed_mb: u32,
        reserve_mb: u32,
        max_slots: u32,
    ) -> Result<std::result::Result<SlotGuard, Denied>> {
        if !valid_job_id(job) {
            return Err(BridgeError::local("A job was given an unusable name."));
        }
        let dir = self.gpu_dir(helper_id, gpu.index)?;
        let _lock = self.lock(&dir)?;
        let at = now();
        let held = Self::fresh(&dir, at);
        let others_mb = match admit(gpu, &held, needed_mb, reserve_mb, max_slots) {
            Ok(others) => others,
            Err(denied) => return Ok(Err(denied)),
        };
        let file = dir.join(format!("{job}.json"));
        let mut slot = HeldSlot {
            job: job.to_owned(),
            vram_mb: needed_mb,
            others_mb,
            acquired_at: at,
            heartbeat_at: at,
            pid: std::process::id(),
        };
        atomic_bytes(&file, &serde_json::to_vec(&slot)?)?;
        let alive = Arc::new(AtomicBool::new(true));
        let (beat_alive, beat_file) = (alive.clone(), file.clone());
        thread::spawn(move || {
            let mut slept = Duration::ZERO;
            while beat_alive.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(250));
                slept += Duration::from_millis(250);
                if slept >= HEARTBEAT && beat_alive.load(Ordering::Acquire) {
                    slept = Duration::ZERO;
                    slot.heartbeat_at = now();
                    if let Ok(bytes) = serde_json::to_vec(&slot) {
                        let _ = atomic_bytes(&beat_file, &bytes);
                    }
                }
            }
        });
        Ok(Ok(SlotGuard { file, alive }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(total: u32, used: u32) -> GpuInfo {
        GpuInfo {
            index: 0,
            vendor: "nvidia".into(),
            name: "NVIDIA GeForce RTX 4090".into(),
            vram_total_mb: total,
            vram_used_mb: used,
            driver: "610.88".into(),
            utilization_pct: Some(2),
            temperature_c: None,
        }
    }
    fn slot(vram: u32, others: u32) -> HeldSlot {
        HeldSlot {
            job: "j".into(),
            vram_mb: vram,
            others_mb: others,
            acquired_at: 0,
            heartbeat_at: 0,
            pid: 1,
        }
    }
    const GB: u32 = 1024;

    #[test]
    fn admission_keeps_others_plus_held_plus_needed_inside_the_budget() {
        // RenderPC as measured: 24,564 MB total, 3,739 MB in use by others.
        let render_pc = gpu(24564, 3739);
        assert_eq!(admit(&render_pc, &[], 2 * GB, 2 * GB, 2), Ok(3739));
        // Exactly the room left: 24564 - 2048 - 3739 = 18777.
        assert_eq!(admit(&render_pc, &[], 18777, 2 * GB, 2), Ok(3739));
        assert_eq!(
            admit(&render_pc, &[], 18778, 2 * GB, 2),
            Err(Denied::NoRoom { free_mb: 18777, needed_mb: 18778 })
        );
        // A second job, started before the first has allocated anything
        // (the reading still shows 3,739): the first job's reservation counts.
        let first = [slot(8 * GB, 3739)];
        assert_eq!(admit(&render_pc, &first, 8 * GB, 2 * GB, 2), Ok(3739));
        assert_eq!(
            admit(&render_pc, &first, 12 * GB, 2 * GB, 2),
            Err(Denied::NoRoom { free_mb: 18777 - 8 * GB, needed_mb: 12 * GB })
        );
        // The same second job after the first has allocated its 8 GB: the
        // reading rose to 11,931, and the answer does not change, because
        // Reelwright's own usage is not counted twice.
        let ramped = gpu(24564, 3739 + 8 * GB);
        assert_eq!(admit(&ramped, &first, 8 * GB, 2 * GB, 2), Ok(3739));
        // Someone starts a game on the helper (others grow to 12 GB) while
        // the first job runs: the live reading wins over the old baseline.
        let busier = gpu(24564, 12 * GB + 8 * GB);
        assert_eq!(
            admit(&busier, &first, 8 * GB, 2 * GB, 2),
            Err(Denied::NoRoom { free_mb: 24564 - 2 * GB - 12 * GB - 8 * GB, needed_mb: 8 * GB })
        );
        // Slot count is its own limit, whatever the memory.
        let two = [slot(GB, 0), slot(GB, 0)];
        assert_eq!(admit(&gpu(24564, 0), &two, GB, 2 * GB, 2), Err(Denied::SlotsFull { max: 2 }));
        assert!(admit(&gpu(24564, 0), &two, GB, 2 * GB, 3).is_ok());
        // A card smaller than the reserve has no room at all.
        assert_eq!(
            admit(&gpu(1024, 0), &[], 1, 2 * GB, 2),
            Err(Denied::NoRoom { free_mb: 0, needed_mb: 1 })
        );
    }

    #[test]
    fn slots_are_taken_released_counted_and_reclaimed_when_stale() {
        let state = tempfile::tempdir().unwrap();
        let store = SlotStore::new(state.path());
        let card = gpu(24564, 3739);
        let first = store.try_acquire("renderpc", &card, "job-a", 8 * GB, 2 * GB, 2).unwrap().unwrap();
        let held = store.held("renderpc", 0).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!((held[0].job.as_str(), held[0].vram_mb, held[0].others_mb), ("job-a", 8 * GB, 3739));
        assert_eq!(held[0].pid, std::process::id());
        // The budget is shared with the first job.
        let denied = store.try_acquire("renderpc", &card, "job-b", 12 * GB, 2 * GB, 2).unwrap().unwrap_err();
        assert!(matches!(denied, Denied::NoRoom { .. }));
        let second = store.try_acquire("renderpc", &card, "job-b", 8 * GB, 2 * GB, 2).unwrap().unwrap();
        let full = store.try_acquire("renderpc", &card, "job-c", GB, 2 * GB, 2).unwrap().unwrap_err();
        assert_eq!(full, Denied::SlotsFull { max: 2 });
        // Another helper, and another GPU on this one, have their own slots.
        let mut other_gpu = card.clone();
        other_gpu.index = 1;
        assert!(store.try_acquire("renderpc", &other_gpu, "job-d", GB, 2 * GB, 2).unwrap().is_ok());
        assert!(store.try_acquire("den-pc", &card, "job-e", GB, 2 * GB, 2).unwrap().is_ok());
        // Dropping a guard frees its slot at once.
        drop(first);
        assert_eq!(store.held("renderpc", 0).unwrap().len(), 1);
        drop(second);
        assert!(store.held("renderpc", 0).unwrap().is_empty());

        // A holder that died leaves its file; after five minutes without a
        // heartbeat it no longer counts and is cleaned away.
        let dir = state.path().join("slots/renderpc/gpu0");
        let mut dead = slot(20 * GB, 0);
        dead.heartbeat_at = now() - STALE_AFTER_SECS - 1;
        fs::write(dir.join("dead.json"), serde_json::to_vec(&dead).unwrap()).unwrap();
        fs::write(dir.join("garbage.json"), b"not json").unwrap();
        let mut recent = slot(GB, 0);
        recent.heartbeat_at = now() - 10;
        fs::write(dir.join("recent.json"), serde_json::to_vec(&recent).unwrap()).unwrap();
        assert_eq!(store.held("renderpc", 0).unwrap().len(), 1);
        assert!(!dir.join("dead.json").exists() && !dir.join("garbage.json").exists());
        assert!(dir.join("recent.json").exists());

        // Ids are plain, so a slot file can never be written elsewhere.
        assert!(store.try_acquire("renderpc", &card, "../x", GB, GB, 2).is_err());
        assert!(store.try_acquire("../x", &card, "job", GB, GB, 2).is_err());
    }

    #[test]
    fn a_denied_job_gets_numbers_a_person_can_use() {
        let card = gpu(24564, 20000);
        let denied = admit(&card, &[], 8 * GB, 2 * GB, 2).unwrap_err();
        let shown = explain_denied("RenderPC", &card, denied);
        assert_eq!(shown.kind, ErrorKind::GpuBusy);
        assert!(shown.detail.contains("8.0 GB") && shown.detail.contains("2.5 GB"), "{}", shown.detail);
    }
}
