//! Two lock files on a helper that only the operating system holds.
//!
//! Both sit in `%LOCALAPPDATA%\Reelwright`, beside the worker folder, never
//! inside it, so the worker folder can be moved away as one unit while they
//! are held.
//!
//! - **`worker.gate`** is how removal closes admission and proves the worker
//!   idle. Every worker process opens it, shared, before it does anything,
//!   and keeps it open for its whole life (`enter`). Removal opens it
//!   exclusively (`remote::WORKER_REMOVE`). That open succeeds only when no
//!   worker process exists, and while removal holds it no worker can enter:
//!   one that starts then refuses its request with `codes::CLOSED` and
//!   touches nothing.
//! - **`worker.guard`** is the one install, repair or removal in progress.
//!   Its holder opens it exclusively and keeps it open for the whole
//!   operation (`remote::INSTALL_SESSION`, `remote::WORKER_REMOVE`).
//!
//! Windows releases a handle when the process that holds it ends, however
//! it ends. So there is no owner file, no age, no takeover and no stale
//! state to recover: ownership and the right to change things are the same
//! open handle, held by a live process, and nothing is decided from a path
//! and then acted on later.

use std::{fs, path::Path};

pub const GATE_FILE: &str = "worker.gate";
pub const GUARD_FILE: &str = "worker.guard";

#[cfg(windows)]
const SHARE_READ: u32 = 0x1;
#[cfg(windows)]
const SHARE_WRITE: u32 = 0x2;

/// An ordinary file where `path` names something, or nothing there at all.
fn ordinary_or_absent(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file() && !crate::download::is_reparse(path),
        Err(_) => true,
    }
}

/// Enter the gate as a worker process: open `reelwright_dir/worker.gate`
/// shared, creating it if needed. Keep the returned handle for the life of
/// the process. None while removal holds the gate, or when the gate is not
/// an ordinary file: the worker must then do nothing.
pub fn enter(reelwright_dir: &Path) -> Option<fs::File> {
    let gate = reelwright_dir.join(GATE_FILE);
    if !ordinary_or_absent(&gate) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Other workers may hold it at the same time; removal may not.
        options.share_mode(SHARE_READ | SHARE_WRITE);
    }
    options.open(gate).ok()
}

/// Hold a lock file exclusively, as removal holds the gate and the guard:
/// no other handle may be open, and none may open while this one lives.
/// None when anyone else has it open.
pub fn hold_exclusive(path: &Path) -> Option<fs::File> {
    if !ordinary_or_absent(path) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(path).ok()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn workers_share_the_gate_and_an_exclusive_holder_excludes_them_all() {
        let dir = tempfile::tempdir().unwrap();
        // Two workers at once: both get in.
        let first = enter(dir.path()).expect("first worker");
        let second = enter(dir.path()).expect("second worker");
        // Removal cannot close admission while either is alive.
        assert!(hold_exclusive(&dir.path().join(GATE_FILE)).is_none());
        drop(first);
        assert!(hold_exclusive(&dir.path().join(GATE_FILE)).is_none(), "one worker is still alive");
        drop(second);
        // With no worker alive, removal holds it, and no worker can enter.
        let removal = hold_exclusive(&dir.path().join(GATE_FILE)).expect("idle");
        assert!(enter(dir.path()).is_none(), "admission is closed while removal holds the gate");
        drop(removal);
        assert!(enter(dir.path()).is_some(), "and open again when it lets go");
        // A gate that is not an ordinary file is never used.
        let linked = tempfile::tempdir().unwrap();
        std::fs::create_dir(linked.path().join(GATE_FILE)).unwrap();
        assert!(enter(linked.path()).is_none());
        assert!(hold_exclusive(&linked.path().join(GATE_FILE)).is_none());
    }
}
