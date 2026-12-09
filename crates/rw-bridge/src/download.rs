//! Bringing a job's files home without trusting the helper's word.
//!
//! A receipt lists output files by name, size and SHA-256. Fetching them:
//!
//! 1. **Check the receipt before writing anything.** Every name must be safe
//!    to create on Windows (`protocol::safe_file_name`: plain, no device
//!    name, no trailing dot), no two names may differ only by case, and the
//!    count, each size and the total must be inside the limits. An unsafe or
//!    oversized receipt starts no transfer and creates nothing.
//! 2. **Walk down from a trusted root.** The destination is given as a
//!    folder the app owns plus plain names below it. Each step must be an
//!    ordinary folder: a link or junction anywhere on the way refuses the
//!    fetch, so nothing can redirect the files somewhere else. The folder
//!    that will hold the results folder is then opened and **held open**
//!    until the fetch is over, which stops it, and every folder above it,
//!    from being renamed or replaced meanwhile; the walk is checked once
//!    more with it held.
//! 3. **Stage.** Each file is pulled into a staging folder that this attempt
//!    creates exclusively beside the results folder. The transfer is given
//!    the receipt's size as a hard byte limit. Before that folder exists the
//!    attempt holds a live lock in the index (`<attempt>.live`, released by
//!    Windows if the process dies) and has written its index record, so a
//!    hard stop mid-transfer is found and cleared at the next start, and a
//!    fetch still running is never touched by another's recovery.
//! 4. **Verify.** Size, then SHA-256 read in a stream.
//! 5. **Publish as one unit, recoverably.** Only after every file verified,
//!    and only if no stop was asked for (checked last under the lock), the
//!    results folder is replaced by the staging folder. Windows has no
//!    atomic swap of two folders, so the replacement is journaled:
//!    - publications are serialized by a lock the operating system holds
//!      (`.publish.lock` in the app's own data folder);
//!    - an index record (`.publish-index/<attempt>` in that folder) names
//!      the place, so recovery finds it at any depth;
//!    - a journal (`.<results>.publish`) names the attempt and every file of
//!      the new set with its size and SHA-256, written durably and never
//!      larger than the reader reads (`MAX_JOURNAL_BYTES`);
//!    - the old folder is moved aside, the new one moved in;
//!    - the index record is marked done, the journal removed, the old folder
//!      deleted, and only then the index record.
//!
//!    If the process stops anywhere in between, recovery (`recover_all`,
//!    when the bridge is first opened, and before every publication to the
//!    same place) settles it. With the expected folder missing, the old one
//!    is put back. With the expected folder holding **exactly** the
//!    journal's set, names, sizes and digests, the old one is a leftover and
//!    is deleted. Anything else is a conflict: both are kept, the journal
//!    stays, and it is reported. A journal that can't be read is never
//!    deleted or guessed at: it is kept, reported, and nothing is published
//!    over it (`keep_earlier` is the owner's way out: it moves the earlier
//!    set where the owner can see it, and deletes nothing).
//!    Once the journal is gone, an old folder is deleted only on the index
//!    record's "done"; without it, the old folder is put back if the results
//!    folder is missing, and otherwise kept and reported. Only Windows'
//!    "not found" counts as missing: a journal, folder or index entry that
//!    can't be examined is kept and reported. The results folder is
//!    therefore always one complete set, the previous one or the new one,
//!    and the previous one is only deleted once the new one is positively
//!    identified.
//!
//! The staging folder is removed on every path.

use crate::{
    error::{BridgeError, ErrorKind, Result},
    protocol::{Inventory, OutputFile, Receipt, safe_file_name},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: crate::protocol::MAX_OUTPUTS,
            max_file_bytes: 4 * 1024 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024 * 1024,
        }
    }
}

fn refused(name: &str, detail: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results can't be copied back"),
        detail,
        "Start the job again. If it keeps happening, repair the worker.",
    )
}
fn damaged(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("A file from {name} arrived damaged"),
        "A copied file doesn't match what the helper recorded, so nothing was saved and the files you already had are unchanged.",
        "Fetch the results again.",
    )
}
fn in_use(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results couldn't replace the ones you have"),
        "A file in the results folder is open in another program, so the folder was left exactly as it was.",
        "Close the program that has a result open, then fetch the results again.",
    )
}
fn restore_pending(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results couldn't be put in place"),
        "The new results couldn't be moved into the results folder, and your earlier results couldn't be moved back yet. They are safe in a hidden folder beside it, and Reelwright puts them back the next time results are fetched there or Reelwright starts.",
        "Close any program using the results folder, then fetch the results again.",
    )
}
fn conflict(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results folder holds something Reelwright didn't put there"),
        "An earlier copy into this results folder was cut off, and the folder now holds files that are not the set Reelwright was copying. Nothing was replaced or deleted: those files stay where they are, and your earlier results are kept in a hidden folder beside them.",
        "Move the files you want to keep out of the results folder, then fetch the results again.",
    )
}
fn unreadable_journal(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results folder has an unfinished copy Reelwright can't read"),
        "Reelwright keeps a note while it replaces a results folder. The note for this folder can't be read, so nothing was replaced or deleted. Your earlier results may be in a hidden folder beside it, and they are kept.",
        "Choose Keep earlier results: Reelwright puts your earlier results back in place, or beside this folder where you can see them, sets the note aside and deletes nothing. Then fetch the results again.",
    )
}
fn inaccessible(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results folder can't be checked"),
        "Windows wouldn't let Reelwright look at the results folder, the note beside it or a folder above it (access was denied), so nothing was replaced or deleted.",
        "Check that your account can open that folder, then fetch the results again.",
    )
}
fn earlier_stays(detail: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        "Earlier results couldn't be moved",
        format!("{detail} Nothing was deleted, and the earlier results are where they were."),
        "Close any program using that folder, then try again.",
    )
}
/// The copy was stopped as asked. Shared with `transfer.rs`.
pub fn stopped(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Cancelled,
        "The copy was stopped",
        format!("Reelwright stopped copying the results from {name}, as asked. Nothing was saved, and results you already had are unchanged."),
        "Fetch the results again when you want them.",
    )
}

/// The most a publication journal Reelwright writes can hold. The largest
/// set `Limits::default` admits (2,000 files, each name up to 128 plain
/// characters, each with a 20-digit size and a SHA-256) serializes to well
/// under a quarter of this. The writer refuses anything over the bound, so a
/// journal Reelwright wrote is always read whole.
pub const MAX_JOURNAL_BYTES: u64 = 2 * 1024 * 1024;
/// An index record holds only the place: up to `MAX_PARTS` plain names.
const MAX_INDEX_BYTES: u64 = 64 * 1024;
/// The deepest results folder `fetch_verified` accepts, in names below the
/// trusted root. Every one of them is reachable from the index.
pub const MAX_PARTS: usize = 32;
const JOURNAL_VERSION: u32 = 2;
/// One record per publication in progress or awaiting clean-up, in the
/// trusted root: how startup finds a results folder at any depth.
const INDEX_DIR: &str = ".publish-index";
const PUBLISH_LOCK: &str = ".publish.lock";
/// In the index: the once-only search for first-format journals went
/// everywhere (`migrate_first_format`).
const FIRST_FORMAT_SCANNED: &str = "first-format-scanned";
/// The most folders that search lists before it gives up and reports it.
const MAX_SCANNED_FOLDERS: usize = 200_000;
/// In the trusted root, beside the index: a request that the search for
/// unfinished-copy notes run again even though its mark says it went
/// everywhere. Written when Keep earlier results needs that search to find a
/// folder again and can't remove the mark (`search_again`).
const SEARCH_AGAIN: &str = ".publish-search-again";

/// One file of the set being published.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Published {
    name: String,
    size: u64,
    sha256: String,
}

/// The record of a replacement in progress, written durably before its
/// first rename and removed once the swap is settled (the new set in place,
/// or the previous one back).
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Journal {
    /// 2 for this format. A journal without it is the third pass's (1).
    #[serde(default = "first_format")]
    v: u32,
    /// The attempt: it names the staging and set-aside folders.
    unique: String,
    /// There was a results folder to move aside.
    had_old: bool,
    /// Format 1: names and sizes only. Never enough to identify a set, so a
    /// format-1 journal never lets recovery discard the previous set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<(String, u64)>,
    /// Format 2: every file of the set being published, with its SHA-256.
    #[serde(default)]
    set: Vec<Published>,
}
fn first_format() -> u32 {
    1
}
impl Journal {
    /// Only what Reelwright writes is followed: an attempt id that names
    /// nothing but its own folders, and a set of safe names and digests.
    fn well_formed(&self) -> bool {
        attempt_id(&self.unique)
            && (self.v == 1 || self.v == JOURNAL_VERSION)
            && self
                .set
                .iter()
                .all(|f| safe_file_name(&f.name) && f.sha256.len() == 64 && f.sha256.bytes().all(|c| c.is_ascii_hexdigit()))
    }
}

/// What the index holds for one attempt: where it publishes, and whether its
/// swap is proven done.
#[derive(Serialize, Deserialize)]
struct IndexRecord {
    parts: Vec<String>,
    /// The new set went into the results folder. Written durably before the
    /// journal is removed, and the only evidence on which the earlier set
    /// beside it is ever deleted once the journal is gone. Absent (false) in
    /// a record written before this existed.
    #[serde(default)]
    done: bool,
    /// The owner chose Keep earlier results for this attempt's earlier set
    /// (`keep_earlier`). Written and read back before that set is moved, and
    /// from then on nothing deletes it: recovery only ever puts it back or
    /// into view. When this record can't take it, a marker beside the set
    /// does (`keep_marker`), with the same effect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep: bool,
}

/// Why a results folder is not settled yet. Each one keeps what it is
/// about; nothing in it is deleted until it is settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pending {
    /// The journal of an unfinished replacement can't be read. It is kept,
    /// and nothing is published there until it is dealt with
    /// (`keep_earlier`).
    UnreadableJournal,
    /// The results folder is missing and the previous set could not be
    /// moved back yet (something in it is open).
    RestoreBlocked,
    /// The results folder holds something that is not, file for file and
    /// digest for digest, the set being published. Both are kept.
    Conflict,
    /// The replacement is done, and the previous set waiting beside the
    /// results folder could not be deleted yet. Retried on every start and
    /// every publication there.
    CleanupPending,
    /// An index record can't be read, or its place can't be reached through
    /// ordinary folders. It is kept.
    UnreadableIndex,
    /// Something recovery must look at (a journal, the results folder, the
    /// earlier set beside it, a folder above them, an index record) can't be
    /// examined: access is denied, or Windows answered with another error
    /// than "not found". It is never taken as missing; everything is kept.
    Inaccessible,
    /// An earlier set Reelwright moved aside is kept beside the results
    /// folder, because nothing proves the replacement that moved it finished
    /// (its journal is gone and its index record doesn't say done).
    /// `keep_earlier` puts it where the owner can see it.
    EarlierKept,
    /// Recovery couldn't run here: the data folder, its publication lock or
    /// its index can't be opened or listed.
    RecoveryUnavailable,
}
/// One results folder that recovery could not settle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unresolved {
    pub pending: Pending,
    /// The results folder, when known (for `RecoveryUnavailable`, the folder
    /// or lock that couldn't be opened).
    pub folder: Option<PathBuf>,
    /// The hidden folder that holds the previous set, when there is one.
    pub earlier: Option<PathBuf>,
}
/// An earlier set the owner chose to keep, moved into view by recovery:
/// where it was, and where it is now, so a screen that named the hidden
/// folder can name the visible one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Shown {
    /// The results folder it belongs beside.
    pub folder: PathBuf,
    /// The hidden folder it was in (`.<name>.old-<attempt>`), as a report or
    /// Keep earlier results named it.
    pub earlier: PathBuf,
    /// The visible sibling reserved for the earlier set, including any
    /// longer suffix needed when the first name was already taken.
    pub now_at: PathBuf,
}
/// What one recovery pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Recovery {
    /// Replacements and clean-ups settled now.
    pub settled: usize,
    /// What is still waiting, each kept as it is.
    pub unresolved: Vec<Unresolved>,
    /// Earlier sets the owner chose to keep that this pass moved into view.
    pub shown: Vec<Shown>,
}
impl Recovery {
    /// One line per kind, folder and earlier set: each earlier set waiting
    /// at a folder has its own line, so the owner's choice on a line names
    /// that set and no other (`keep_earlier`). A line that names no earlier
    /// set adds nothing to one that does, and takes the first it is given.
    fn note(&mut self, outcome: Outcome) {
        self.settled += usize::from(outcome.settled);
        self.shown.extend(outcome.shown);
        if let Some(pending) = outcome.pending {
            self.add(pending);
        }
    }
    fn add(&mut self, pending: Unresolved) {
        let same = |known: &Unresolved| known.pending == pending.pending && known.folder == pending.folder;
        if pending.earlier.is_none() && self.unresolved.iter().any(same) {
            return;
        }
        if self.unresolved.iter().any(|known| same(known) && known.earlier == pending.earlier) {
            return;
        }
        match self.unresolved.iter_mut().find(|known| same(known) && known.earlier.is_none()) {
            Some(known) => known.earlier = pending.earlier,
            None => self.unresolved.push(pending),
        }
    }
    fn waiting(&mut self, pending: Pending, folder: Option<PathBuf>) {
        self.note(Outcome {
            settled: false,
            pending: Some(Unresolved {
                pending,
                folder,
                earlier: None,
            }),
            shown: Vec::new(),
        });
    }
    fn merge(&mut self, other: Recovery) {
        self.settled += other.settled;
        self.shown.extend(other.shown);
        for pending in other.unresolved {
            self.add(pending);
        }
    }
}
#[derive(Default)]
struct Outcome {
    settled: bool,
    pending: Option<Unresolved>,
    /// Sets the owner chose to keep that were moved into view meanwhile.
    shown: Vec<Shown>,
}

/// One results folder: the trusted root, the names below it, and the
/// folder that holds it (`parent`, reached through ordinary folders).
struct Place<'a> {
    root: &'a Path,
    parts: Vec<String>,
    parent: PathBuf,
    leaf: String,
}
impl Place<'_> {
    fn dest(&self) -> PathBuf {
        self.parent.join(&self.leaf)
    }
    fn journal(&self) -> PathBuf {
        self.parent.join(format!(".{}.publish", self.leaf))
    }
    fn staged(&self, unique: &str) -> PathBuf {
        self.parent.join(staging_name(&self.leaf, unique))
    }
    fn aside(&self, unique: &str) -> PathBuf {
        self.parent.join(aside_name(&self.leaf, unique))
    }
    fn unresolved(&self, pending: Pending, earlier: Option<PathBuf>) -> Unresolved {
        Unresolved {
            pending,
            folder: Some(self.dest()),
            earlier,
        }
    }
    fn waiting(&self, pending: Pending, earlier: Option<PathBuf>) -> Outcome {
        Outcome {
            settled: false,
            pending: Some(self.unresolved(pending, earlier)),
            shown: Vec::new(),
        }
    }
    /// The record of attempt `unique`'s kept set, now at `now_at`.
    fn shown(&self, unique: &str, now_at: PathBuf) -> Shown {
        Shown {
            folder: self.dest(),
            earlier: self.aside(unique),
            now_at,
        }
    }
}
fn staging_name(leaf: &str, unique: &str) -> String {
    format!(".{leaf}.staging-{unique}")
}
fn aside_name(leaf: &str, unique: &str) -> String {
    format!(".{leaf}.old-{unique}")
}
fn attempt_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
/// Whether something is at `path`. `Ok(false)` only when Windows says it is
/// not there; any other failure to look (access denied, a sharing violation,
/// a disk error) is an error, never "absent".
fn present(path: &Path) -> std::io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
/// `path`, unless it is confirmed not to be there: what a report names as
/// kept.
fn kept(path: PathBuf) -> Option<PathBuf> {
    (!matches!(present(&path), Ok(false))).then_some(path)
}
fn same_parts(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// Serialize every publication below the trusted `root`, as a lock the
/// operating system holds (released if the process dies). Held around
/// recovery and the renames.
fn lock_publications(root: &Path) -> std::io::Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(root.join(PUBLISH_LOCK))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    Ok(lock)
}

/// A file of ours, read whole up to `max` bytes. Anything else, or anything
/// larger, is an error: the caller keeps the file and reports it.
fn read_bounded(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_reparse(path) {
        return Err(std::io::Error::other("not an ordinary file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::other("larger than any Reelwright writes"));
    }
    Ok(bytes)
}
/// Write `bytes` to `path` durably: a temporary file beside it, flushed to
/// disk, then renamed into place (replacing what was there).
fn write_durably(path: &Path, temporary: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut out = fs::OpenOptions::new().write(true).create_new(true).open(temporary)?;
    let written = out.write_all(bytes).and_then(|_| out.sync_all());
    drop(out);
    written.and_then(|_| fs::rename(temporary, path)).inspect_err(|_| {
        let _ = fs::remove_file(temporary);
    })
}

enum Found<T> {
    /// Confirmed not there.
    Missing,
    /// There, and not something Reelwright wrote, or can't be read whole.
    Unreadable,
    /// Couldn't even look (access denied or another error than "not found").
    Blocked,
    Read(T),
}
fn read_journal(place: &Place) -> Found<Journal> {
    let path = place.journal();
    match present(&path) {
        Ok(false) => return Found::Missing,
        Err(_) => return Found::Blocked,
        Ok(true) => {}
    }
    match read_bounded(&path, MAX_JOURNAL_BYTES).ok().and_then(|bytes| serde_json::from_slice::<Journal>(&bytes).ok()) {
        Some(journal) if journal.well_formed() => Found::Read(journal),
        _ => Found::Unreadable,
    }
}

fn index_dir(root: &Path) -> PathBuf {
    root.join(INDEX_DIR)
}
fn ensure_index_dir(root: &Path) -> std::io::Result<PathBuf> {
    let dir = index_dir(root);
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !ordinary_dir(&dir) {
        return Err(std::io::Error::other("the index is not an ordinary folder"));
    }
    Ok(dir)
}
/// Record (or update) attempt `unique`'s index record: its place, and
/// whether its swap is done. Written before its staging folder exists, and
/// removed only once its staging and set-aside folders are gone.
fn write_index(root: &Path, unique: &str, parts: &[String], done: bool) -> std::io::Result<()> {
    // The owner's keep mark survives every later write, and a record that
    // can't be read is never written over: it may hold that mark.
    let keep = match read_index(root, unique) {
        Found::Missing => false,
        Found::Read(record) => record.keep,
        Found::Unreadable | Found::Blocked => return Err(std::io::Error::other("the index record can't be read")),
    };
    put_index(
        root,
        unique,
        &IndexRecord {
            parts: parts.to_vec(),
            done,
            keep,
        },
    )
}
fn put_index(root: &Path, unique: &str, record: &IndexRecord) -> std::io::Result<()> {
    let dir = ensure_index_dir(root)?;
    let bytes = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    let temporary = dir.join(format!(".{unique}.tmp"));
    // Only this attempt writes its own record: a temporary left by a write
    // of its own that was cut off is its to clear.
    let _ = fs::remove_file(&temporary);
    write_durably(&dir.join(unique), &temporary, &bytes)
}
fn read_index(root: &Path, unique: &str) -> Found<IndexRecord> {
    let path = index_dir(root).join(unique);
    match present(&path) {
        Ok(false) => return Found::Missing,
        Err(_) => return Found::Blocked,
        Ok(true) => {}
    }
    match read_bounded(&path, MAX_INDEX_BYTES).ok().and_then(|bytes| serde_json::from_slice::<IndexRecord>(&bytes).ok()) {
        Some(record) if !record.parts.is_empty() && record.parts.len() <= MAX_PARTS && record.parts.iter().all(|p| safe_file_name(p)) => Found::Read(record),
        _ => Found::Unreadable,
    }
}
fn remove_index(root: &Path, unique: &str) {
    let _ = fs::remove_file(index_dir(root).join(unique));
}

/// A fetch in progress holds its own lock file in the index for its whole
/// life (`<attempt>.live`). Windows releases it if the process dies, so
/// recovery can tell a fetch still writing its staging folder (left alone)
/// from one a hard stop cut off (cleared).
struct Live {
    file: Option<fs::File>,
    path: PathBuf,
}
impl Drop for Live {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}
fn live_path(root: &Path, unique: &str) -> PathBuf {
    index_dir(root).join(format!("{unique}.live"))
}
fn go_live(root: &Path, unique: &str) -> std::io::Result<Live> {
    ensure_index_dir(root)?;
    let path = live_path(root, unique);
    let file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    let live = Live { file: Some(file), path };
    fs2::FileExt::try_lock_exclusive(live.file.as_ref().expect("just opened"))?;
    Ok(live)
}
/// Whether attempt `unique` is a fetch still running in some process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    /// Its process holds its live lock: left alone, and not reported.
    Running,
    /// No process holds it (or there is none): what it left can be settled.
    Ended,
    /// Its live lock can't be opened or probed (access denied, held open by
    /// another program): it is left alone, and **reported**, never skipped
    /// silently, so an interrupted fetch can't hide behind it.
    Unknown,
}
fn liveness(root: &Path, unique: &str) -> Liveness {
    match fs::OpenOptions::new().read(true).write(true).open(live_path(root, unique)) {
        Ok(file) => match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Liveness::Ended,
            Err(error) if error.raw_os_error().is_some() && error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Liveness::Running,
            Err(_) => Liveness::Unknown,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Liveness::Ended,
        Err(_) => Liveness::Unknown,
    }
}

enum Located<'a> {
    /// A folder on the way is confirmed not there: nothing can be left there.
    Gone,
    /// A folder on the way is not an ordinary folder.
    Linked,
    /// A folder on the way can't be examined.
    Blocked(PathBuf),
    At(Place<'a>),
}
/// The place `parts` names below `root`, reached through ordinary folders
/// only, creating nothing.
fn locate<'a>(root: &'a Path, parts: &[String], inspect: &impl Fn(&Path) -> std::io::Result<fs::Metadata>) -> Located<'a> {
    let Some((leaf, above)) = parts.split_last() else {
        return Located::Linked;
    };
    let mut parent = root.to_path_buf();
    for part in above {
        parent.push(part);
        match inspect(&parent) {
            Ok(meta) if meta.is_dir() && !reparse_metadata(&meta) => {}
            Ok(_) => return Located::Linked,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Located::Gone,
            Err(_) => return Located::Blocked(parent),
        }
    }
    Located::At(Place {
        root,
        parts: parts.to_vec(),
        parent,
        leaf: leaf.clone(),
    })
}

/// Rename attempt `unique`'s earlier set to a visible folder beside the
/// results folder, `<name>-earlier-<first 8 of the id>` (or the whole id if
/// that name is taken). Returns where it is now. Nothing is deleted.
fn make_visible(place: &Place, unique: &str) -> std::io::Result<PathBuf> {
    for name in [format!("{}-earlier-{}", place.leaf, &unique[..8]), format!("{}-earlier-{unique}", place.leaf)] {
        let visible = place.parent.join(name);
        if present(&visible)? {
            continue;
        }
        fs::rename(place.aside(unique), &visible)?;
        return Ok(visible);
    }
    Err(std::io::Error::other("both visible names are taken"))
}
/// The owner's choice to keep attempt `unique`'s earlier set, recorded beside
/// that set (`.<name>.keep-<attempt>`) when its index record couldn't take
/// it: the index record can't be read, or written, at that moment. Every
/// path that could delete the set honours it (`owner_keeps`).
fn keep_marker(place: &Place, unique: &str) -> PathBuf {
    place.parent.join(format!(".{}.keep-{unique}", place.leaf))
}
/// Choices to keep that this process could neither record nor carry out
/// (`keep_earlier` answered with `unrecorded`): nothing in this process
/// deletes those sets. This is this process's memory only: another process
/// using the same data folder, or this one after a restart, doesn't know
/// it, which is why that answer is an error that says so and asks the owner
/// to copy the set first.
static UNRECORDED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
fn unrecorded() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    UNRECORDED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// Whether the owner chose to keep attempt `unique`'s earlier set, by any
/// record of that choice: its index record (`recorded`), the marker beside
/// the set, or a choice this process couldn't record. Err when the marker
/// can't be examined (it may say so).
fn owner_keeps(place: &Place, unique: &str, recorded: bool) -> std::result::Result<bool, Pending> {
    if recorded || unrecorded().contains(unique) {
        return Ok(true);
    }
    present(&keep_marker(place, unique)).map_err(|_| Pending::Inaccessible)
}
/// The owner's choice is carried out (the set is out of its hidden folder):
/// its marker and in-process record go.
fn keep_done(place: &Place, unique: &str) {
    let _ = fs::remove_file(keep_marker(place, unique));
    unrecorded().remove(unique);
}
/// At a folder whose unfinished-copy note can't be read (so nothing there
/// is settled), carry out the owner's choices to keep: every hidden earlier
/// set beside it that its index record or its marker says the owner chose to
/// keep is moved into view (`<name>-earlier-<id>`), never deleted and never
/// put in the results folder. One that can't be moved yet stays hidden, and
/// its attempt is indexed (kept) if it has no record, so recovery finds it
/// from then on even after the note is set aside. Each set moved is added to
/// `shown`, with where it is now.
fn show_kept(place: &Place, shown: &mut Vec<Shown>) {
    let prefix = format!(".{}.old-", place.leaf);
    let Ok(entries) = fs::read_dir(&place.parent) else { return };
    let attempts: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|file| file.strip_prefix(&prefix).map(str::to_owned))
        .filter(|unique| attempt_id(unique))
        .collect();
    for unique in attempts {
        if !ordinary_dir(&place.aside(&unique)) || kept_by_owner(place, &unique) != Ok(true) || liveness(place.root, &unique) != Liveness::Ended {
            continue;
        }
        if let Ok(now_at) = make_visible(place, &unique) {
            keep_done(place, &unique);
            shown.push(place.shown(&unique, now_at));
        } else if matches!(read_index(place.root, &unique), Found::Missing) {
            let _ = put_index(
                place.root,
                &unique,
                &IndexRecord {
                    parts: place.parts.clone(),
                    done: false,
                    keep: true,
                },
            );
        }
    }
}

/// Whether the owner chose to keep attempt `unique`'s earlier set. Err when
/// its index record or its marker can't be read (either may say so).
fn kept_by_owner(place: &Place, unique: &str) -> std::result::Result<bool, Pending> {
    let recorded = match read_index(place.root, unique) {
        Found::Missing => false,
        Found::Read(record) => record.keep,
        Found::Unreadable => return Err(Pending::UnreadableIndex),
        Found::Blocked => return Err(Pending::Inaccessible),
    };
    owner_keeps(place, unique, recorded)
}

/// The results folder holds exactly the journal's set: the same names, each
/// an ordinary file of the recorded size and SHA-256, and nothing else. A
/// format-1 journal (names and sizes only) never identifies anything.
fn identified(dest: &Path, journal: &Journal) -> bool {
    if journal.v < JOURNAL_VERSION {
        return false;
    }
    let Ok(entries) = fs::read_dir(dest) else { return false };
    let mut count = 0;
    for entry in entries {
        if entry.is_err() {
            return false;
        }
        count += 1;
    }
    if count != journal.set.len() {
        return false;
    }
    journal.set.iter().all(|file| {
        let path = dest.join(&file.name);
        fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
            && !is_reparse(&path)
            && sha256_of(&path, file.size).ok().flatten().is_some_and(|hash| hash.eq_ignore_ascii_case(&file.sha256))
    })
}

/// Settle the swap the journal at `place` records, if there is one. Returns
/// the attempt whose leftovers remain to be cleaned up (the journal itself
/// is gone by then, and its index record says done), or what keeps it
/// unsettled (the journal is kept).
///
/// - Nothing set aside: the swap never started, or was already put right.
/// - The previous set aside and the results folder missing: stopped between
///   the renames; the previous set goes back.
/// - The previous set aside and the results folder holding exactly the
///   journal's set (names, sizes and SHA-256 digests): the new set is in
///   place, and the previous set is now only a leftover.
/// - Anything else under the results folder's name, or anything that can't
///   be examined: both are kept, and so is the journal.
fn resolve_swap(place: &Place, shown: &mut Vec<Shown>) -> std::result::Result<Option<String>, Unresolved> {
    let journal = match read_journal(place) {
        Found::Missing => return Ok(None),
        Found::Unreadable => {
            show_kept(place, shown);
            return Err(place.unresolved(Pending::UnreadableJournal, None));
        }
        Found::Blocked => return Err(place.unresolved(Pending::Inaccessible, None)),
        Found::Read(journal) => journal,
    };
    let aside = place.aside(&journal.unique);
    let dest = place.dest();
    match present(&aside) {
        Ok(false) => {}
        Err(_) => return Err(place.unresolved(Pending::Inaccessible, Some(aside))),
        Ok(true) => {
            if !ordinary_dir(&aside) {
                return Err(place.unresolved(Pending::Conflict, Some(aside)));
            }
            match present(&dest) {
                Ok(false) => {
                    // If the choice is uncertain, keep the original locator
                    // and retry. A chosen set needs its own visible location:
                    // the very fetch running recovery may replace dest next.
                    let chosen = kept_by_owner(place, &journal.unique)
                        .map_err(|pending| place.unresolved(pending, Some(aside.clone())))?;
                    if chosen {
                        let visible = make_visible(place, &journal.unique)
                            .map_err(|_| place.unresolved(Pending::EarlierKept, Some(aside.clone())))?;
                        shown.push(place.shown(&journal.unique, visible));
                    } else if fs::rename(&aside, &dest).is_err() {
                        return Err(place.unresolved(Pending::RestoreBlocked, Some(aside)));
                    }
                }
                Err(_) => return Err(place.unresolved(Pending::Inaccessible, Some(aside))),
                Ok(true) => {
                    if !(ordinary_dir(&dest) && identified(&dest, &journal)) {
                        return Err(place.unresolved(Pending::Conflict, Some(aside)));
                    }
                }
            }
        }
    }
    // Settled. That is recorded in the index first (done), so the clean-up
    // that follows rests on evidence that outlives the journal.
    if write_index(place.root, &journal.unique, &place.parts, true).is_err() {
        return Err(place.unresolved(Pending::CleanupPending, kept(aside)));
    }
    // The journal is also how recovery finds this folder at all. It goes
    // only once every other hidden set here has an index record recovery
    // can read (one kept only by its marker, from a time this note couldn't
    // be read, gets one now): otherwise that set would be left with nothing
    // leading back to it. Until then the journal stays, and this attempt's
    // record (done) leads recovery back to try again.
    if let Err(unlisted) = index_hidden(place) {
        let dest = place.dest();
        return Err(place.unresolved(Pending::EarlierKept, unlisted.into_iter().find(|set| *set != dest)));
    }
    if fs::remove_file(place.journal()).is_err() {
        return Err(place.unresolved(Pending::CleanupPending, kept(aside)));
    }
    Ok(Some(journal.unique))
}

/// Delete what an attempt whose swap is proven done left beside the results
/// folder (its staging and set-aside folders), then its index record. Only
/// ordinary folders of exactly those names are deleted; anything else there,
/// or anything that can't be examined, is kept and reported.
fn clean_up(place: &Place, unique: &str, shown: &mut Vec<Shown>) -> std::result::Result<(), Unresolved> {
    let aside = place.aside(unique);
    // An earlier set the owner chose to keep is moved into view, never
    // deleted; so is one whose record can't be read to find out.
    let keep = kept_by_owner(place, unique).map_err(|pending| place.unresolved(pending, kept(aside.clone())))?;
    let mut left = None;
    for (dir, staging) in [(place.staged(unique), true), (aside.clone(), false)] {
        match present(&dir) {
            Ok(false) => {}
            Err(_) => left = left.or(Some(Pending::Inaccessible)),
            Ok(true) if !staging && keep => match ordinary_dir(&dir).then(|| make_visible(place, unique).ok()).flatten() {
                Some(now_at) => {
                    keep_done(place, unique);
                    shown.push(place.shown(unique, now_at));
                }
                None => left = left.or(Some(Pending::EarlierKept)),
            },
            Ok(true) => {
                if !ordinary_dir(&dir) || fs::remove_dir_all(&dir).is_err() {
                    left = left.or(Some(Pending::CleanupPending));
                }
            }
        }
    }
    if let Some(pending) = left {
        return Err(place.unresolved(pending, kept(aside)));
    }
    keep_done(place, unique);
    remove_index(place.root, unique);
    Ok(())
}

/// Settle the journal at `place`, then clean up after it.
fn settle_place(place: &Place) -> Outcome {
    let mut shown = Vec::new();
    match resolve_swap(place, &mut shown) {
        Ok(None) => Outcome {
            shown,
            ..Outcome::default()
        },
        Err(pending) => Outcome {
            settled: false,
            pending: Some(pending),
            shown,
        },
        Ok(Some(unique)) => {
            let pending = clean_up(place, &unique, &mut shown).err();
            Outcome {
                settled: true,
                pending,
                shown,
            }
        }
    }
}

/// What attempt `unique` left at `place` when no swap of its own is open
/// there: its staging folder and, perhaps, the earlier set it moved aside.
///
/// - Staging is never the only copy of anything published (it is what was
///   being fetched): it goes.
/// - The earlier set is deleted only when the index record proves the swap
///   finished (`done`). Without that proof (the journal was lost or deleted
///   by hand, or the record is from before `done` existed) it is never
///   deleted: if the results folder is confirmed missing and no other swap is
///   open there, it is put back; otherwise it is kept beside the results
///   folder and reported (`EarlierKept`).
/// - Anything that can't be examined is kept and reported.
///
/// The index record goes only when nothing is left.
fn leftovers(place: &Place, unique: &str, done: bool, keep: bool, no_journal: bool) -> Outcome {
    let staged = place.staged(unique);
    let aside = place.aside(unique);
    let dest = place.dest();
    let mut pending = None;
    match present(&staged) {
        Ok(false) => {}
        Err(_) => pending = Some(Pending::Inaccessible),
        Ok(true) => {
            if !ordinary_dir(&staged) || fs::remove_dir_all(&staged).is_err() {
                pending = Some(Pending::CleanupPending);
            }
        }
    }
    // The owner's choice, however it was recorded. One that can't be read
    // keeps the set as it is.
    let keep = owner_keeps(place, unique, keep);
    let mut shown = Vec::new();
    let earlier = match present(&aside) {
        Ok(false) => None,
        Err(_) => Some(Pending::Inaccessible),
        Ok(true) if !ordinary_dir(&aside) => Some(Pending::Conflict),
        Ok(true) if keep.is_err() => Some(Pending::Inaccessible),
        // The owner's copy stays beside the replaceable results folder.
        Ok(true) if keep == Ok(true) => {
            match make_visible(place, unique) {
                Ok(now_at) => {
                    shown.push(place.shown(unique, now_at));
                    None
                }
                Err(_) => Some(Pending::EarlierKept),
            }
        }
        Ok(true) if done => fs::remove_dir_all(&aside).err().map(|_| Pending::CleanupPending),
        Ok(true) => match present(&dest) {
            Ok(false) if no_journal => fs::rename(&aside, &dest).err().map(|_| Pending::RestoreBlocked),
            Err(_) => Some(Pending::Inaccessible),
            _ => Some(Pending::EarlierKept),
        },
    };
    match pending.or(earlier) {
        Some(pending) => Outcome {
            shown,
            ..place.waiting(pending, kept(aside))
        },
        None => {
            keep_done(place, unique);
            remove_index(place.root, unique);
            Outcome {
                settled: true,
                pending: None,
                shown,
            }
        }
    }
}

/// Settle everything attempt `unique` left at `place`: its own swap first,
/// if its journal is there, then its leftovers. `done` and `keep` are what
/// its index record says.
fn settle_attempt(place: &Place, unique: &str, done: bool, keep: bool) -> Outcome {
    match read_journal(place) {
        Found::Read(journal) if journal.unique == unique => settle_place(place),
        // An unreadable journal there may be this attempt's: keep it all
        // (an earlier set the owner chose to keep goes into view).
        Found::Unreadable => {
            let mut shown = Vec::new();
            show_kept(place, &mut shown);
            Outcome {
                shown,
                ..place.waiting(Pending::UnreadableJournal, kept(place.aside(unique)))
            }
        }
        Found::Blocked => place.waiting(Pending::Inaccessible, kept(place.aside(unique))),
        Found::Missing => leftovers(place, unique, done, keep, true),
        // Another attempt's swap is open there: settled on its own record.
        Found::Read(_) => leftovers(place, unique, done, keep, false),
    }
}

/// Work through the index: every attempt that may have left something to
/// settle, at any depth below `root`, except fetches still running. With
/// `only`, just the attempts at that place. The caller holds
/// `lock_publications`. A record, folder or listing that can't be read is
/// reported, never taken as settled.
fn recover_indexed(root: &Path, only: Option<&[String]>, inspect: impl Fn(&Path) -> std::io::Result<fs::Metadata>) -> Recovery {
    let mut report = Recovery::default();
    let dir = index_dir(root);
    match present(&dir) {
        Ok(false) => return report,
        Err(_) => {
            report.waiting(Pending::RecoveryUnavailable, Some(dir));
            return report;
        }
        Ok(true) => {}
    }
    let Some(names) = ordinary_dir(&dir)
        .then(|| fs::read_dir(&dir).ok())
        .flatten()
        .and_then(|entries| entries.map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<std::io::Result<Vec<String>>>().ok())
    else {
        report.waiting(Pending::RecoveryUnavailable, Some(dir));
        return report;
    };
    for name in names {
        // A record cut off while it was written, or the lock file of a fetch
        // that has ended: cleared once that fetch is gone.
        if let Some(unique) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")) {
            if attempt_id(unique) && liveness(root, unique) == Liveness::Ended {
                let _ = fs::remove_file(dir.join(&name));
            }
            continue;
        }
        if let Some(unique) = name.strip_suffix(".live") {
            if attempt_id(unique) && liveness(root, unique) == Liveness::Ended && matches!(present(&dir.join(unique)), Ok(false)) {
                let _ = fs::remove_file(dir.join(&name));
            }
            continue;
        }
        if !attempt_id(&name) {
            continue;
        }
        match liveness(root, &name) {
            Liveness::Ended => {}
            // A fetch still copying: its own to finish.
            Liveness::Running => continue,
            // Nobody can say whether it is still copying: left as it is,
            // and listed, so an interrupted fetch never hides behind a lock
            // file that can't be examined.
            Liveness::Unknown => {
                let folder = match read_index(root, &name) {
                    Found::Read(record) if only.is_none_or(|only| same_parts(only, &record.parts)) => {
                        Some(record.parts.iter().fold(root.to_path_buf(), |path, part| path.join(part)))
                    }
                    Found::Read(_) => continue,
                    _ => Some(live_path(root, &name)),
                };
                report.waiting(Pending::Inaccessible, folder);
                continue;
            }
        }
        let record = match read_index(root, &name) {
            // Finished meanwhile.
            Found::Missing => continue,
            Found::Read(record) => record,
            Found::Unreadable => {
                report.waiting(Pending::UnreadableIndex, None);
                continue;
            }
            Found::Blocked => {
                report.waiting(Pending::Inaccessible, Some(dir.join(&name)));
                continue;
            }
        };
        if only.is_some_and(|only| !same_parts(only, &record.parts)) {
            continue;
        }
        match locate(root, &record.parts, &inspect) {
            Located::Gone => {
                // The folder that held everything is confirmed gone: so is all of it.
                remove_index(root, &name);
                report.settled += 1;
            }
            Located::Linked => report.waiting(Pending::UnreadableIndex, Some(record.parts.iter().fold(root.to_path_buf(), |path, part| path.join(part)))),
            Located::Blocked(at) => report.waiting(Pending::Inaccessible, Some(at)),
            Located::At(place) => report.note(settle_attempt(&place, &name, record.done, record.keep)),
        }
        if matches!(present(&dir.join(&name)), Ok(false)) {
            let _ = fs::remove_file(live_path(root, &name));
        }
    }
    report
}

/// The first half of a replacement: the journal, then the old set moved
/// aside (the attempt's index record exists already). Returns whether there
/// was an old set. On an error nothing has changed but files of this
/// attempt's own, which are settled when the fetch ends.
fn begin_replacement(name: &str, place: &Place, unique: &str, set: Vec<Published>) -> Result<bool> {
    let dest = place.dest();
    let had_old = present(&dest).map_err(|_| inaccessible(name))?;
    let bytes = serde_json::to_vec(&Journal {
        v: JOURNAL_VERSION,
        unique: unique.to_owned(),
        had_old,
        files: Vec::new(),
        set,
    })?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        // Never written: a journal the reader could not read whole.
        return Err(refused(name, "The job left more files than Reelwright can keep track of, so none were copied."));
    }
    let temporary = place.parent.join(format!(".{}.journal-{unique}", place.leaf));
    write_durably(&place.journal(), &temporary, &bytes)?;
    if had_old && fs::rename(&dest, place.aside(unique)).is_err() {
        // Nothing has changed: the old set is whole and in place.
        let _ = fs::remove_file(place.journal());
        return Err(in_use(name));
    }
    Ok(had_old)
}
/// The second half: the new set moved in, recorded as done, the journal
/// removed, then the old set deleted, its index record going last. A
/// failure to move the new set in puts the old one back; if that fails too,
/// the journal is kept for recovery and the failure reported. An old set
/// that can't be deleted yet keeps its index record, so it is retried, never
/// stranded.
fn finish_replacement(name: &str, place: &Place, unique: &str, had_old: bool) -> Result<()> {
    let dest = place.dest();
    if let Err(error) = fs::rename(place.staged(unique), &dest) {
        if had_old && fs::rename(place.aside(unique), &dest).is_err() {
            return Err(restore_pending(name));
        }
        // Back as it was. The staging folder and the index record are
        // settled when the fetch ends.
        let _ = fs::remove_file(place.journal());
        return Err(error.into());
    }
    // The new set is in place: the swap is done, and recorded as done before
    // the journal goes. (If either step fails, recovery identifies the new
    // set by its digests.)
    if write_index(place.root, unique, &place.parts, true).is_ok() && fs::remove_file(place.journal()).is_ok() {
        let _ = clean_up(place, unique, &mut Vec::new());
    }
    Ok(())
}

/// Settle every replacement a stopped process left half done below `root`:
/// every place in the index, at any depth (fetches still running are left
/// alone), and, once, journals of the first format, written before the
/// index existed, anywhere a fetch could have put them. What can't be
/// settled is kept as it is and listed, and so is anything that kept
/// recovery from looking (the folder, its lock, its index).
pub fn recover_all(root: &Path) -> Recovery {
    let mut report = Recovery::default();
    match present(root) {
        Ok(false) => return report,
        Err(_) => {
            report.waiting(Pending::RecoveryUnavailable, Some(root.to_path_buf()));
            return report;
        }
        Ok(true) => {}
    }
    if !ordinary_dir(root) {
        report.waiting(Pending::RecoveryUnavailable, Some(root.to_path_buf()));
        return report;
    }
    let Ok(_publishing) = lock_publications(root) else {
        report.waiting(Pending::RecoveryUnavailable, Some(root.join(PUBLISH_LOCK)));
        return report;
    };
    // Kept sets a fetch's own recovery moved into view since the last report.
    report.shown.extend(take_shown(root));
    report.merge(recover_indexed(root, None, |p| fs::symlink_metadata(p)));
    migrate_first_format(root, &mut report);
    report
}

/// Kept sets that recovery moved into view while a fetch was publishing (or
/// ending), which no report has said yet: held for this run of the app and
/// handed to the next `recover_all` for the same data folder. The screen that
/// shows Keep receipts lives for the same run.
static SHOWN_SINCE: std::sync::Mutex<Vec<(PathBuf, Shown)>> = std::sync::Mutex::new(Vec::new());
fn remember_shown(root: &Path, shown: Vec<Shown>) {
    if !shown.is_empty() {
        SHOWN_SINCE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend(shown.into_iter().map(|s| (root.to_path_buf(), s)));
    }
}
fn take_shown(root: &Path) -> Vec<Shown> {
    let mut held = SHOWN_SINCE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (mine, others): (Vec<_>, Vec<_>) = held.drain(..).partition(|(at, _)| at == root);
    *held = others;
    mine.into_iter().map(|(_, s)| s).collect()
}

/// The once-only search for first-format journals (written before the
/// index existed, so the index can't lead to them): every ordinary, plainly
/// named folder below `root`, down to the deepest place a fetch accepts. A
/// marker in the index records that the search went through everywhere;
/// until then (a folder that couldn't be listed, or more folders than
/// `MAX_SCANNED_FOLDERS`) it runs again at the next start, and what stopped
/// it is reported.
fn migrate_first_format(root: &Path, report: &mut Recovery) {
    let marker = index_dir(root).join(FIRST_FORMAT_SCANNED);
    // Keep earlier results may have asked for the search to run again when
    // it couldn't remove the mark (`search_again`); a request that can't be
    // examined counts as made.
    let asked = !matches!(present(&root.join(SEARCH_AGAIN)), Ok(false));
    if matches!(present(&marker), Ok(true)) && !asked {
        return;
    }
    // (A place some index record names is not skipped for that alone: the
    // record may be another fetch's, still running and so passed over by the
    // indexed recovery, while the note here is the only thing leading back to
    // a set hidden beside it. Only a readable note whose own attempt the
    // index already leads to, at this place, was dealt with there.)
    let mut complete = true;
    let mut queue = std::collections::VecDeque::from([Vec::<String>::new()]);
    let mut listed = 0usize;
    while let Some(above) = queue.pop_front() {
        listed += 1;
        if listed > MAX_SCANNED_FOLDERS {
            complete = false;
            report.waiting(Pending::RecoveryUnavailable, Some(root.to_path_buf()));
            break;
        }
        let parent = above.iter().fold(root.to_path_buf(), |path, part| path.join(part));
        let Ok(entries) = fs::read_dir(&parent) else {
            complete = false;
            report.waiting(Pending::Inaccessible, Some(parent));
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                complete = false;
                report.waiting(Pending::Inaccessible, Some(parent.clone()));
                break;
            };
            let Ok(name) = entry.file_name().into_string() else { continue };
            if let Some(leaf) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".publish")) {
                let mut parts = above.clone();
                parts.push(leaf.to_owned());
                if safe_file_name(leaf) && above.len() < MAX_PARTS {
                    let place = Place {
                        root,
                        parts,
                        parent: parent.clone(),
                        leaf: leaf.to_owned(),
                    };
                    // Indexed from now on, so it is found again at every
                    // start until it is settled; one whose attempt can't be
                    // read keeps this search running at each start instead
                    // (and its request to search again is never cleared).
                    let led_there = match read_journal(&place) {
                        Found::Read(journal) => match read_index(root, &journal.unique) {
                            Found::Missing => {
                                complete &= write_index(root, &journal.unique, &place.parts, false).is_ok();
                                false
                            }
                            Found::Read(record) => same_parts(&record.parts, &place.parts),
                            _ => false,
                        },
                        _ => {
                            complete = false;
                            false
                        }
                    };
                    if !led_there {
                        report.note(settle_place(&place));
                    }
                }
                continue;
            }
            // Down only through folders a fetch could have named: plain
            // names (Reelwright's own hidden folders hold no journals). An
            // entry whose kind can't be read is not taken as "not a folder":
            // the search is not complete, says so, and runs again.
            let Ok(kind) = entry.file_type() else {
                complete = false;
                report.waiting(Pending::Inaccessible, Some(entry.path()));
                continue;
            };
            let folder = kind.is_dir() && !is_reparse(&entry.path());
            if folder && safe_file_name(&name) && above.len() + 1 < MAX_PARTS {
                let mut below = above.clone();
                below.push(name);
                queue.push_back(below);
            }
        }
    }
    if complete && ensure_index_dir(root).is_ok() && (matches!(present(&marker), Ok(true)) || fs::write(&marker, b"1").is_ok()) && asked {
        let _ = fs::remove_file(root.join(SEARCH_AGAIN));
    }
}

/// Make the next recovery search for unfinished-copy notes again
/// (`migrate_first_format`): the mark that the search went everywhere is
/// removed, or, when it can't be, a request to search anyway is written in
/// the trusted root (`SEARCH_AGAIN`). False when neither holds, so the
/// caller can say that nothing will find those sets again by itself.
fn search_again(root: &Path) -> bool {
    let mark = index_dir(root).join(FIRST_FORMAT_SCANNED);
    let _ = fs::remove_file(&mark);
    if matches!(present(&mark), Ok(false)) {
        return true;
    }
    let request = root.join(SEARCH_AGAIN);
    if ordinary_file(&request) {
        return true;
    }
    let temporary = root.join(format!("{SEARCH_AGAIN}.tmp"));
    let _ = fs::remove_file(&temporary);
    write_durably(&request, &temporary, b"search again\n").is_ok() && ordinary_file(&request)
}

/// Give every hidden earlier set beside `place`'s results folder an index
/// record recovery can read and that leads to this folder, so it is found
/// without the unfinished-copy note there: one that has none gets one now,
/// written durably (not done; kept if the owner's marker says so, or if that
/// can't be read), and it is read back. Every path that retires that note
/// (Keep earlier results, and recovery settling a readable note) calls this
/// first and keeps the note while it fails. Err names the sets that still
/// have none (or whose record names another place), or the results folder
/// when the folder holding them can't be listed.
fn index_hidden(place: &Place) -> std::result::Result<(), Vec<PathBuf>> {
    let prefix = format!(".{}.old-", place.leaf);
    let Ok(entries) = fs::read_dir(&place.parent).and_then(|entries| entries.collect::<std::io::Result<Vec<_>>>()) else {
        return Err(vec![place.dest()]);
    };
    let mut unlisted = Vec::new();
    for unique in entries
        .into_iter()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|file| file.strip_prefix(&prefix).map(str::to_owned))
        .filter(|unique| attempt_id(unique))
    {
        let listed = match read_index(place.root, &unique) {
            // Only a record that leads here counts: one naming another place
            // would never bring recovery back to this set.
            Found::Read(record) => same_parts(&record.parts, &place.parts),
            Found::Missing => {
                let record = IndexRecord {
                    parts: place.parts.clone(),
                    done: false,
                    keep: owner_keeps(place, &unique, false).unwrap_or(true),
                };
                put_index(place.root, &unique, &record).is_ok() && matches!(read_index(place.root, &unique), Found::Read(_))
            }
            Found::Unreadable | Found::Blocked => false,
        };
        if !listed {
            unlisted.push(place.aside(&unique));
        }
    }
    if unlisted.is_empty() { Ok(()) } else { Err(unlisted) }
}

/// What Keep earlier results did. Nothing in it was deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Kept {
    /// Visible siblings containing the earlier sets (`<name>-earlier-<id>`).
    /// Each path is checked after the move.
    pub now_at: Vec<PathBuf>,
    /// Earlier sets that couldn't be moved yet (something in them is open).
    /// Each is still in its hidden folder, and the owner's choice to keep it
    /// was **recorded and read back** first (in its index record, or in the
    /// marker beside it), so no recovery, now or after a restart, deletes
    /// it; the next recovery that can moves it into view. A set whose choice
    /// couldn't be recorded is never listed here: the call fails instead
    /// (`unrecorded`).
    pub still_hidden: Vec<PathBuf>,
    /// The unreadable note, set aside under this name: kept, never read.
    pub note_set_aside: Option<PathBuf>,
    /// The unreadable note stays in place: it couldn't be set aside, or a
    /// set still hidden there is recorded only by its marker and the note is
    /// how recovery finds it again. Nothing is published into this folder
    /// until it is set aside (Keep earlier results again, once the earlier
    /// results are in view).
    pub note_stays: Option<PathBuf>,
    /// Hidden earlier sets at this folder (this call's or any other) that
    /// only the note can lead recovery to, and for which Reelwright could
    /// neither write an index record nor arrange for the search for notes to
    /// run again: nothing deletes them, but nothing will list them again by
    /// itself either. Shown so the owner can open the folder and copy them.
    pub unlisted: Vec<PathBuf>,
}

fn earlier_gone(folder: &Path) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        "Those earlier results aren't beside the folder any more",
        format!(
            "Reelwright looked for the earlier results you chose beside {} and they are not there. The copy they belonged to was settled meanwhile: they were put back in the results folder, or a set Reelwright verified file by file replaced them. Nothing was moved or deleted now. If you chose Keep earlier results before, they are in a folder named {}-earlier-… beside it.",
            folder.display(),
            folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
        ),
        "Open the results folder to see what is there, then choose Check again.",
    )
}

/// Keep earlier results couldn't record the owner's choice for these sets
/// and couldn't move them either. They are where they were; nothing in this
/// process deletes them, but nothing on disk says to keep them, so another
/// process, or a later start, may.
fn unrecorded_keep(sets: &[PathBuf], kept: &Kept) -> BridgeError {
    let list = |paths: &[PathBuf]| paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; ");
    let mut detail = format!(
        "Reelwright couldn't save your choice to keep these earlier results, and couldn't move them where you can see them: {}. Windows refused both (a program may have a file in them open, or the folder may not let Reelwright write). They are still where they were, hidden beside the results folder. Only this open copy of Reelwright knows to keep them: nothing on disk records your choice, so after Reelwright is closed, or if another copy of Reelwright uses the same data folder, they may be treated as replaced results and deleted once Windows lets go of them.",
        list(sets)
    );
    if !kept.now_at.is_empty() {
        detail.push_str(&format!(" These were kept and are now at: {}.", list(&kept.now_at)));
    }
    if !kept.still_hidden.is_empty() {
        detail.push_str(&format!(" These are recorded as yours to keep and will be moved into view later: {}.", list(&kept.still_hidden)));
    }
    BridgeError::new(
        ErrorKind::Transfer,
        "Your choice to keep earlier results wasn't saved",
        detail,
        "First copy the hidden folder named above somewhere safe. Then, with Reelwright still open, close any program using that folder and choose Keep earlier results again.",
    )
}

/// How the owner's choice to keep a set was recorded (`record_keep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recorded {
    /// In its index record, read back: recovery finds it from the index.
    Index,
    /// In the marker beside the set, read back. Every deleting path honours
    /// it, but recovery only finds the set through its index record or the
    /// unfinished-copy note at that folder (`show_kept`): while the attempt
    /// has no index record, that note is its only locator and is kept
    /// (`index_hidden`).
    Marker,
    /// Neither could be written.
    Not,
}
/// Record the owner's choice to keep attempt `unique`'s earlier set, before
/// the set is moved, and **read it back**: only a record that every deleting
/// path honours counts. First in its index record; when that can't be read,
/// written or read back, in a marker beside the set (`keep_marker`).
fn record_keep(place: &Place, unique: &str) -> Recorded {
    let record = match read_index(place.root, unique) {
        Found::Read(mut record) => {
            record.keep = true;
            Some(record)
        }
        Found::Missing => Some(IndexRecord {
            parts: place.parts.clone(),
            done: false,
            keep: true,
        }),
        Found::Unreadable | Found::Blocked => None,
    };
    let in_index = record.is_some_and(|record| put_index(place.root, unique, &record).is_ok());
    if in_index && matches!(read_index(place.root, unique), Found::Read(record) if record.keep) {
        return Recorded::Index;
    }
    let marker = keep_marker(place, unique);
    let temporary = place.parent.join(format!(".{}.keep-{unique}.tmp", place.leaf));
    // Only this choice writes this temporary: one left by a write of its
    // own that was cut off is its to clear.
    let _ = fs::remove_file(&temporary);
    if write_durably(&marker, &temporary, b"kept by the owner\n").is_ok() && matches!(present(&marker), Ok(true)) && ordinary_file(&marker) {
        Recorded::Marker
    } else {
        Recorded::Not
    }
}
fn ordinary_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) && !is_reparse(path)
}
/// Whether `unique`'s earlier set is one recovery deletes on its own once it
/// can: its index record, read whole, says its swap is done and nobody chose
/// to keep it. Keep earlier results without a chosen set leaves those alone
/// (they are the replaced results of a finished publication, not the set a
/// card was about).
fn replaced_set(place: &Place, unique: &str) -> bool {
    matches!(read_index(place.root, unique), Found::Read(record) if record.done && !record.keep) && kept_by_owner(place, unique) == Ok(false)
}

/// The owner's way out at a results folder recovery can't settle on its own
/// (an unreadable journal, or earlier results kept beside it). A
/// preservation path of its own, under the publication lock: it never runs
/// ordinary recovery, which could find the newer set verified and delete
/// the earlier one the owner is asking to keep.
///
/// 1. **The choice is bound first.** `earlier` is the hidden folder the
///    report named (`Unresolved::earlier`): that attempt's set, and only
///    it, is kept; if it was settled meanwhile the call is refused. Without
///    it, every earlier set beside `folder` that recovery can't settle on
///    its own is (a replaced set awaiting deletion after a finished
///    publication is not: a card that named no set wasn't about it). Each
///    choice is **recorded and read back** before anything moves: in the
///    set's index record, or, when that can't be done, in a marker beside
///    it. Every path that deletes an earlier set honours both.
/// 2. **Then each set is moved where the owner can see it**, into its own
///    `<name>-earlier-<id>` folder beside the replaceable results. A set that
///    can't be moved now stays hidden and is listed in `still_hidden`, but
///    only if its choice was recorded.
/// 3. **Only then the note.** One that can't be read is renamed out of the
///    way (`.<name>.publish-kept-<id>`), kept, never followed. A readable
///    one whose set was just moved has nothing left to settle and goes; any
///    other is left for recovery.
/// 4. The staging folders and index records of the sets that moved go
///    (staging is only ever a copy being fetched), unless that fetch may
///    still be running.
///
/// Returns where each set is now, and what couldn't be done yet. A set
/// whose choice couldn't be recorded **and** that couldn't be moved makes
/// the call fail with `unrecorded_keep`, naming it and whatever did move:
/// nothing is reported as kept that a recovery could still delete. That
/// set stays exempt from deletion for the rest of this process, and an
/// unreadable note at that folder is left in place (it stops recovery from
/// settling anything there). Any other error means nothing was changed.
pub fn keep_earlier(root: &Path, folder: &Path, earlier: Option<&Path>) -> Result<Kept> {
    let unusable = || BridgeError::invalid("That isn't a results folder Reelwright manages.", "Choose it again from the list of folders to check.");
    let parts: Vec<String> = folder
        .strip_prefix(root)
        .map_err(|_| unusable())?
        .components()
        .map(|part| part.as_os_str().to_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(unusable)?;
    if parts.is_empty() || parts.len() > MAX_PARTS || !parts.iter().all(|p| safe_file_name(p)) {
        return Err(unusable());
    }
    let leaf = &parts[parts.len() - 1];
    // The set the owner chose, by its attempt: the hidden folder beside
    // `folder` that the report named, and nothing else.
    let chosen = match earlier {
        None => None,
        Some(path) => {
            let unique = (path.parent() == folder.parent())
                .then(|| path.file_name().and_then(|name| name.to_str()))
                .flatten()
                .and_then(|name| name.strip_prefix(&format!(".{leaf}.old-")))
                .filter(|unique| attempt_id(unique))
                .ok_or_else(unusable)?;
            Some(unique.to_owned())
        }
    };
    let blocked = || earlier_stays("Windows wouldn't let Reelwright look at that results folder, the note beside it or a folder above it.");
    let _publishing = lock_publications(root).map_err(|_| blocked())?;
    let place = match locate(root, &parts, &|p| fs::symlink_metadata(p)) {
        Located::At(place) => place,
        Located::Gone if chosen.is_some() => return Err(earlier_gone(folder)),
        Located::Gone => return Ok(Kept::default()),
        Located::Linked => return Err(unusable()),
        Located::Blocked(_) => return Err(blocked()),
    };
    let attempts: Vec<String> = match chosen {
        Some(unique) => match present(&place.aside(&unique)) {
            Ok(true) if ordinary_dir(&place.aside(&unique)) => vec![unique],
            Ok(true) => return Err(unusable()),
            Ok(false) => return Err(earlier_gone(folder)),
            Err(_) => return Err(blocked()),
        },
        None => {
            let prefix = format!(".{}.old-", place.leaf);
            let mut found: Vec<String> = fs::read_dir(&place.parent)
                .and_then(|entries| entries.collect::<std::io::Result<Vec<_>>>())
                .map_err(|_| blocked())?
                .into_iter()
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter_map(|file| file.strip_prefix(&prefix).map(str::to_owned))
                .filter(|unique| attempt_id(unique) && ordinary_dir(&place.aside(unique)) && !replaced_set(&place, unique))
                .collect();
            found.sort();
            found
        }
    };
    // 1. Bound first, and read back: from here nothing deletes a set whose
    // choice is recorded.
    let recorded: Vec<Recorded> = attempts.iter().map(|unique| record_keep(&place, unique)).collect();
    // 2. Moved where the owner can see them, before anything else.
    let mut kept = Kept::default();
    let mut moved = Vec::new();
    let mut unsaved = Vec::new();
    for (unique, recorded) in attempts.iter().zip(recorded) {
        match make_visible(&place, unique) {
            Ok(now_at) if ordinary_dir(&now_at) && matches!(present(&place.aside(unique)), Ok(false)) => {
                kept.now_at.push(now_at);
                moved.push(unique.clone());
                keep_done(&place, unique);
            }
            _ if recorded != Recorded::Not => kept.still_hidden.push(place.aside(unique)),
            // Neither recorded nor moved: exempt from deletion in this
            // process, and reported as not kept.
            _ => {
                unrecorded().insert(unique.clone());
                unsaved.push(place.aside(unique));
            }
        }
    }
    // 3. Only then the note.
    let mut note_kept_for = None;
    match read_journal(&place) {
        Found::Missing | Found::Blocked => {}
        Found::Read(journal) => {
            if moved.contains(&journal.unique) {
                // Nothing of its swap is set aside any more. But a note that
                // was unreadable for a while may be the only thing leading
                // recovery to another set still hidden here (kept only by its
                // marker then): it goes only once every such set has an index
                // record recovery can read. Otherwise it stays, its attempt's
                // record stays with it, and the search for notes is asked to
                // run again.
                match index_hidden(&place) {
                    Ok(()) => {
                        let _ = fs::remove_file(place.journal());
                    }
                    Err(unlisted) => {
                        kept.note_stays = Some(place.journal());
                        note_kept_for = Some(journal.unique.clone());
                        if !search_again(root) {
                            kept.unlisted = unlisted;
                        }
                    }
                }
            }
        }
        // A choice that couldn't be recorded: an unreadable note stays where
        // it is, because while it is there recovery settles nothing here.
        Found::Unreadable if !unsaved.is_empty() => {}
        // The note is this folder's locator: the search for notes finds the
        // folder through it, and with it every hidden set here that no index
        // record names (this call's, kept only by its marker, or another set
        // a card never named). It is set aside only once every set still
        // hidden here has an index record recovery can read (made now for
        // those without one). Otherwise it stays, and the search is made to
        // run again at the next recovery; if even that can't be arranged,
        // those sets are named as ones nothing will list again by itself.
        Found::Unreadable => match index_hidden(&place) {
            Ok(()) => {
                let kept_as = place.parent.join(format!(".{}.publish-kept-{}", place.leaf, uuid::Uuid::new_v4().simple()));
                match fs::rename(place.journal(), &kept_as) {
                    Ok(()) => kept.note_set_aside = Some(kept_as),
                    Err(_) => kept.note_stays = Some(place.journal()),
                }
            }
            Err(unlisted) => {
                kept.note_stays = Some(place.journal());
                if !search_again(root) {
                    kept.unlisted = unlisted;
                }
            }
        },
    }
    // 4. What the moved sets' attempts left that is only ever a copy (not the
    //    record of an attempt whose note had to stay: it leads back here).
    for unique in &moved {
        if liveness(root, unique) != Liveness::Ended || note_kept_for.as_ref() == Some(unique) {
            continue;
        }
        let staged = place.staged(unique);
        if ordinary_dir(&staged) {
            let _ = fs::remove_dir_all(&staged);
        }
        if matches!(present(&staged), Ok(false)) {
            remove_index(root, unique);
            let _ = fs::remove_file(live_path(root, unique));
        }
    }
    if !unsaved.is_empty() {
        return Err(unrecorded_keep(&unsaved, &kept));
    }
    Ok(kept)
}

/// A link, junction or other reparse point.
pub fn is_reparse(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| reparse_metadata(&meta))
}
fn reparse_metadata(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
fn ordinary_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !reparse_metadata(&meta))
}

/// Step 0: the receipt's file list, only when the worker proved it is
/// everything the job left (`Inventory::Complete`). Anything else is refused
/// before a byte is copied, so a partial list can never replace a whole
/// earlier set.
pub fn whole_list<'a>(name: &str, receipt: &'a Receipt) -> Result<&'a [OutputFile]> {
    let (detail, fix) = match receipt.inventory {
        Inventory::Complete => return Ok(&receipt.outputs),
        Inventory::TooMany => (
            format!("The job left more than 2,000 files on {name}, more than Reelwright copies back from one job, so none were copied."),
            "Split the work so each job leaves at most 2,000 files, and start it as a new job.".to_owned(),
        ),
        Inventory::Unreadable | Inventory::Unlistable => (
            format!("The worker on {name} couldn't read every file the job left (one was in use, or the folder couldn't be listed), so none were copied: part of a set never replaces a whole one."),
            format!("Start it as a new job. If it happens again, check what else on {name} opens the job's files."),
        ),
        Inventory::Unproven => (
            format!("This job's result was recorded by an older worker on {name} that didn't check it had listed every file, so none were copied."),
            "Repair the worker, then start it as a new job.".to_owned(),
        ),
    };
    Err(BridgeError::new(
        ErrorKind::Transfer,
        format!("{name}'s results can't be copied back"),
        format!("{detail} The results already on this computer are unchanged."),
        fix,
    ))
}

/// Step 1: is this receipt's file list one Reelwright will write at all?
pub fn check_outputs(name: &str, outputs: &[OutputFile], limits: &Limits) -> Result<()> {
    if outputs.len() > limits.max_files {
        return Err(refused(name, "The job left more files than Reelwright accepts, so none were copied."));
    }
    let mut seen = BTreeSet::new();
    let mut total: u64 = 0;
    for output in outputs {
        let hex = output.sha256.len() == 64 && output.sha256.bytes().all(|c| c.is_ascii_hexdigit());
        if !safe_file_name(&output.name) || !hex || !seen.insert(output.name.to_ascii_lowercase()) {
            return Err(refused(name, "The job's file list has names Reelwright won't create on this computer, so none were copied."));
        }
        total = total.saturating_add(output.size);
        if output.size > limits.max_file_bytes || total > limits.max_total_bytes {
            return Err(refused(name, "The job's files are larger than Reelwright accepts, so none were copied."));
        }
    }
    Ok(())
}

fn sha256_of(path: &Path, expected_size: u64) -> std::io::Result<Option<String>> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != expected_size {
        return Ok(None);
    }
    let mut hash = Sha256::new();
    // One byte more than expected is enough to notice a file that grew.
    let copied = std::io::copy(&mut Read::by_ref(&mut file).take(expected_size + 1), &mut hash)?;
    Ok((copied == expected_size).then(|| format!("{:x}", hash.finalize())))
}

/// Open a folder and keep it open. While the handle lives, Windows will not
/// let that folder, or any folder above it, be renamed, deleted or replaced.
fn hold(dir: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS opens a folder; sharing read and write
        // but not delete is what pins it in place.
        options.custom_flags(0x0200_0000).share_mode(0x1 | 0x2);
    }
    options.open(dir)
}

/// Step 2: the folder `root/relative[..last]`, reached through ordinary
/// folders only, created where missing.
fn walk(root: &Path, parts: &[&str]) -> Option<PathBuf> {
    if !ordinary_dir(root) {
        return None;
    }
    let mut dir = root.to_path_buf();
    for part in parts {
        dir.push(part);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
        if !ordinary_dir(&dir) {
            return None;
        }
    }
    Some(dir)
}

/// One fetch's claim on its place, from before its staging folder exists to
/// its end: a live lock (so recovery leaves it alone while it runs) and an
/// index record (so a hard stop mid-transfer is found and cleared at the
/// next start). When the fetch ends without finishing its swap, however it
/// ends, what it left is settled exactly as recovery would settle it.
struct Attempt<'a> {
    root: &'a Path,
    parts: Vec<String>,
    parent: PathBuf,
    leaf: String,
    unique: String,
    live: Option<Live>,
    /// It wrote its journal: from then on a journal at its place may be its
    /// own. Before, any journal there is another attempt's.
    journaled: bool,
    /// The swap finished (whatever is left beside it is recorded as done).
    over: bool,
}
impl<'a> Attempt<'a> {
    fn place(&self) -> Place<'a> {
        Place {
            root: self.root,
            parts: self.parts.clone(),
            parent: self.parent.clone(),
            leaf: self.leaf.clone(),
        }
    }
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.over
            && let Ok(_publishing) = lock_publications(self.root)
        {
            let (done, keep) = match read_index(self.root, &self.unique) {
                Found::Read(record) => (record.done, record.keep),
                _ => (false, false),
            };
            let place = self.place();
            // Before its journal, it set nothing aside: only its own copy
            // and record are left, whatever else is at the place.
            let outcome = if self.journaled { settle_attempt(&place, &self.unique, done, keep) } else { leftovers(&place, &self.unique, done, keep, false) };
            remember_shown(self.root, outcome.shown);
        }
        drop(self.live.take());
    }
}

/// Fetch `outputs` into `root/relative…`, replacing that results folder as a
/// unit. `root` is a folder the app owns; `relative` is one or more plain
/// names below it (at most `MAX_PARTS`), the last being the results folder
/// itself. `pull(file_name, staging_folder, byte_limit)` must write
/// `staging_folder/file_name` and never more than `byte_limit` bytes. A
/// `stop` that is set before the first rename ends the fetch with the
/// results already there unchanged; it is checked last under the
/// publication lock. Returns the results folder and its files, in receipt
/// order.
pub fn fetch_verified(
    name: &str,
    outputs: &[OutputFile],
    root: &Path,
    relative: &[&str],
    limits: &Limits,
    stop: Option<&AtomicBool>,
    pull: &mut dyn FnMut(&str, &Path, u64) -> Result<()>,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    check_outputs(name, outputs, limits)?;
    let linked = || refused(name, "The place the results should go isn't an ordinary folder all the way down (a link or junction is in the way), so nothing was copied.");
    let Some((leaf, above)) = relative.split_last() else {
        return Err(linked());
    };
    if relative.len() > MAX_PARTS || relative.iter().any(|part| !safe_file_name(part)) {
        return Err(linked());
    }
    let stopped_now = || stop.is_some_and(|stop| stop.load(Ordering::Acquire));
    let parent = walk(root, above).ok_or_else(linked)?;
    // Pinned from here to the end: with this handle open, neither this
    // folder nor any folder above it can be swapped for a link.
    let _held = hold(&parent).map_err(|_| linked())?;
    if walk(root, above).as_deref() != Some(parent.as_path()) {
        return Err(linked());
    }
    let dest = parent.join(leaf);
    let ordinary_or_absent = |dest: &Path| match present(dest) {
        Ok(false) => Ok(()),
        Ok(true) if ordinary_dir(dest) => Ok(()),
        Ok(true) => Err(linked()),
        Err(_) => Err(inaccessible(name)),
    };
    ordinary_or_absent(&dest)?;
    let unique = uuid::Uuid::new_v4().simple().to_string();
    // Claimed before anything is written beside the results folder: live,
    // then indexed, so a stop at any later point is found and settled.
    let mut attempt = Attempt {
        root,
        parts: relative.iter().map(|part| (*part).to_owned()).collect(),
        parent: parent.clone(),
        leaf: (*leaf).to_owned(),
        unique: unique.clone(),
        live: Some(go_live(root, &unique)?),
        journaled: false,
        over: false,
    };
    write_index(root, &unique, &attempt.parts, false)?;
    // Exclusive: `create_dir` fails if the name exists, so this folder and
    // everything in it belong to this attempt alone.
    let staging = parent.join(staging_name(leaf, &unique));
    fs::create_dir(&staging)?;
    for output in outputs {
        pull(&output.name, &staging, output.size)?;
        let staged = staging.join(&output.name);
        let ordinary = fs::symlink_metadata(&staged).is_ok_and(|m| m.is_file()) && !is_reparse(&staged);
        if !ordinary {
            return Err(damaged(name));
        }
        match sha256_of(&staged, output.size) {
            Ok(Some(hash)) if hash == output.sha256.to_ascii_lowercase() => {}
            _ => return Err(damaged(name)),
        }
    }
    // The staging folder must hold exactly the verified files, no more.
    if fs::read_dir(&staging)?.count() != outputs.len() {
        return Err(damaged(name));
    }
    if stopped_now() {
        return Err(stopped(name));
    }
    // Every file verified. Publish the folder as one unit: one publication
    // at a time, an earlier interrupted one at this place settled first.
    let _publishing = lock_publications(root)?;
    let place = attempt.place();
    let settled = settle_place(&place);
    // Leftovers of earlier attempts here are retried too; they never block.
    // (This attempt is live, so they leave it alone.) Kept sets either of
    // them moved into view are remembered for the next recovery report, so
    // a screen still naming their hidden folders learns where they are.
    remember_shown(root, settled.shown.clone());
    remember_shown(root, recover_indexed(root, Some(&place.parts), |p| fs::symlink_metadata(p)).shown);
    match present(&place.journal()) {
        Ok(false) => {}
        // An earlier replacement here is not settled: nothing is published
        // over it, and it is kept as it is.
        Ok(true) => {
            return Err(match settled.pending.map(|p| p.pending) {
                Some(Pending::UnreadableJournal) => unreadable_journal(name),
                Some(Pending::Conflict) => conflict(name),
                Some(Pending::Inaccessible) => inaccessible(name),
                _ => restore_pending(name),
            });
        }
        Err(_) => return Err(inaccessible(name)),
    }
    // A stop that came while the files were checked, or while this waited
    // for another publication, is honoured here, under the lock and before
    // the first rename: the results already there stay as they are.
    if stopped_now() {
        return Err(stopped(name));
    }
    ordinary_or_absent(&dest)?;
    let set = outputs
        .iter()
        .map(|output| Published {
            name: output.name.clone(),
            size: output.size,
            sha256: output.sha256.to_ascii_lowercase(),
        })
        .collect();
    attempt.journaled = true;
    let had_old = begin_replacement(name, &place, &unique, set)?;
    finish_replacement(name, &place, &unique, had_old)?;
    attempt.over = true;
    Ok((dest.clone(), outputs.iter().map(|output| dest.join(&output.name)).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn output(name: &str, bytes: &[u8]) -> OutputFile {
        OutputFile {
            name: name.into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        }
    }
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
    const WHERE: &[&str] = &["renders", "job-1"];

    #[test]
    fn verified_files_are_published_and_staging_leaves_no_trace() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("renders").join("job-1");
        let outputs = [output("frame_0001.jpg", b"first"), output("frame_0002.jpg", b"second")];
        let mut limits_seen = Vec::new();
        let (folder, published) = fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut |file, staging, limit| {
            assert_eq!(staging.parent(), dest.parent(), "staged beside the results folder");
            assert!(!dest.join(file).exists(), "nothing is at its final name during transfer");
            limits_seen.push(limit);
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"first"[..] } else { &b"second"[..] }).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(limits_seen, [5, 6], "each transfer is limited to the receipt's size");
        assert_eq!(folder, dest);
        assert_eq!(published, [dest.join("frame_0001.jpg"), dest.join("frame_0002.jpg")]);
        assert_eq!(fs::read(&published[1]).unwrap(), b"second");
        assert_eq!(names(&dest), ["frame_0001.jpg", "frame_0002.jpg"]);
        assert_eq!(names(&dir.path().join("renders")), ["job-1"], "no staging or set-aside folder is left");
    }

    #[test]
    fn a_failed_or_mismatched_download_never_destroys_an_existing_good_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("renders").join("job-1");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("frame_0001.jpg"), b"GOOD FRAME ONE").unwrap();
        fs::write(dest.join("frame_0002.jpg"), b"GOOD FRAME TWO").unwrap();
        let outputs = [output("frame_0001.jpg", b"new one"), output("frame_0002.jpg", b"new two")];
        type Pull = Box<dyn FnMut(&str, &Path, u64) -> Result<()>>;
        let good: fn() -> Pull = || {
            Box::new(|file, staging, _| {
                fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"new one"[..] } else { &b"new two"[..] }).unwrap();
                Ok(())
            })
        };
        let cases: Vec<(&str, Pull)> = vec![
            (
                "wrong bytes of the right size",
                Box::new(|file, staging, _| {
                    fs::write(staging.join(file), if file == "frame_0002.jpg" { &b"NEW TWO"[..] } else { &b"new one"[..] }).unwrap();
                    Ok(())
                }),
            ),
            (
                "a short file (interrupted)",
                Box::new(|file, staging, _| {
                    fs::write(staging.join(file), b"new").unwrap();
                    Ok(())
                }),
            ),
            (
                "a longer file than the receipt says",
                Box::new(|file, staging, _| {
                    fs::write(staging.join(file), b"new one and then some more").unwrap();
                    Ok(())
                }),
            ),
            (
                "the transfer itself failing on the second file",
                Box::new(|file, staging, _| {
                    if file == "frame_0002.jpg" {
                        return Err(BridgeError::local("link lost"));
                    }
                    fs::write(staging.join(file), b"new one").unwrap();
                    Ok(())
                }),
            ),
            ("nothing written at all", Box::new(|_, _, _| Ok(()))),
        ];
        let unchanged = |what: &str| {
            assert_eq!(fs::read(dest.join("frame_0001.jpg")).unwrap(), b"GOOD FRAME ONE", "{what}");
            assert_eq!(fs::read(dest.join("frame_0002.jpg")).unwrap(), b"GOOD FRAME TWO", "{what}");
            assert_eq!(names(&dest), ["frame_0001.jpg", "frame_0002.jpg"], "{what}");
            assert_eq!(names(&dir.path().join("renders")), ["job-1"], "{what}: no staging or set-aside folder is left");
        };
        for (what, mut pull) in cases {
            let error = fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut *pull).unwrap_err();
            assert!(matches!(error.kind, ErrorKind::Transfer | ErrorKind::Local), "{what}");
            unchanged(what);
        }
        // Every new file verified, but one of the old results is open in
        // another program. The folder is not half replaced: it stays the
        // old set, whole.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let open_elsewhere = fs::OpenOptions::new().read(true).share_mode(0x1).open(dest.join("frame_0002.jpg")).unwrap();
            let error = fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut *good()).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Transfer);
            assert!(error.detail.contains("left exactly as it was"));
            unchanged("an old result is open elsewhere");
            drop(open_elsewhere);
        }
        // A fully verified fetch replaces the folder as one unit.
        fs::write(dest.join("leftover.txt"), b"from an older run").unwrap();
        fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut *good()).unwrap();
        assert_eq!(fs::read(dest.join("frame_0001.jpg")).unwrap(), b"new one");
        assert_eq!(names(&dest), ["frame_0001.jpg", "frame_0002.jpg"], "the folder is exactly the verified set");
        assert_eq!(names(&dir.path().join("renders")), ["job-1"]);
    }

    /// The place `WHERE` names below `root`, as `fetch_verified` builds it.
    fn place(root: &Path) -> Place<'_> {
        Place {
            root,
            parts: WHERE.iter().map(|p| (*p).to_owned()).collect(),
            parent: root.join("renders"),
            leaf: "job-1".into(),
        }
    }
    /// Write `files` into `dir` and return them as a journal's set.
    fn write_set(dir: &Path, files: &[(String, Vec<u8>)]) -> Vec<Published> {
        fs::create_dir_all(dir).unwrap();
        files
            .iter()
            .map(|(name, bytes)| {
                fs::write(dir.join(name), bytes).unwrap();
                Published {
                    name: name.clone(),
                    size: bytes.len() as u64,
                    sha256: format!("{:x}", Sha256::digest(bytes)),
                }
            })
            .collect()
    }
    fn two(one: &[u8], two: &[u8]) -> Vec<(String, Vec<u8>)> {
        vec![("frame_0001.jpg".into(), one.to_vec()), ("frame_0002.jpg".into(), two.to_vec())]
    }
    /// A results folder with the previous set, and a verified staging folder
    /// with the new one, as `fetch_verified` has them just before publishing.
    /// Returns the new set as the journal records it.
    fn ready_to_publish(root: &Path, unique: &str, previous: &[(String, Vec<u8>)], new: &[(String, Vec<u8>)]) -> Vec<Published> {
        let at = place(root);
        write_set(&at.dest(), previous);
        write_set(&at.staged(unique), new)
    }
    fn holds(dir: &Path, one: &[u8], two: &[u8]) -> bool {
        names(dir) == ["frame_0001.jpg", "frame_0002.jpg"]
            && fs::read(dir.join("frame_0001.jpg")).unwrap() == one
            && fs::read(dir.join("frame_0002.jpg")).unwrap() == two
    }
    fn holds_all(dir: &Path, files: &[(String, Vec<u8>)]) -> bool {
        let mut expected: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        expected.sort();
        names(dir) == expected && files.iter().all(|(name, bytes)| fs::read(dir.join(name)).unwrap() == *bytes)
    }
    /// No attempt is recorded in the index (the once-only search's marker
    /// aside).
    fn index_is_empty(root: &Path) -> bool {
        !index_dir(root).exists()
            || fs::read_dir(index_dir(root)).unwrap().all(|e| e.unwrap().file_name().to_string_lossy() == FIRST_FORMAT_SCANNED)
    }
    /// The first half of a publication as `fetch_verified` makes it: the
    /// index record (written before staging), then `begin_replacement`.
    fn begin(at: &Place, unique: &str, set: Vec<Published>) -> Result<bool> {
        write_index(at.root, unique, &at.parts, false)?;
        begin_replacement("Box", at, unique, set)
    }
    /// A set of `count` frames whose names are the longest a receipt may
    /// carry (128 plain characters), tagged so two sets differ.
    fn frames(count: usize, tag: &str) -> Vec<(String, Vec<u8>)> {
        (0..count).map(|n| (format!("{n:0>124}.jpg"), format!("{tag} frame {n}").into_bytes())).collect()
    }

    #[test]
    fn the_largest_legal_journal_is_read_whole_and_a_larger_one_is_never_written() {
        // 2,000 files (the default limit), each with a 128-character name, a
        // 20-digit size and a digest: the largest set a receipt can carry.
        let journal = Journal {
            v: JOURNAL_VERSION,
            unique: "0123456789abcdef0123456789abcdef".into(),
            had_old: true,
            files: Vec::new(),
            set: (0..Limits::default().max_files)
                .map(|n| Published {
                    name: format!("{n:0>128}"),
                    size: u64::MAX,
                    sha256: "ab".repeat(32),
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&journal).unwrap();
        assert!(bytes.len() > 400_000 && (bytes.len() as u64) < MAX_JOURNAL_BYTES / 4, "{}", bytes.len());
        let dir = tempfile::tempdir().unwrap();
        let at = place(dir.path());
        fs::create_dir_all(&at.parent).unwrap();
        fs::write(at.journal(), &bytes).unwrap();
        assert!(matches!(read_journal(&at), Found::Read(read) if read == journal), "read back whole and equal");
        // A set the reader could not read whole is refused before anything
        // is written or moved.
        let unique = "fedcba9876543210fedcba9876543210";
        fs::remove_file(at.journal()).unwrap();
        write_set(&at.dest(), &two(b"PREVIOUS ONE", b"PREVIOUS TWO"));
        let huge: Vec<Published> = (0..10_000).map(|n| Published { name: format!("{n:0>128}"), size: 1, sha256: "cd".repeat(32) }).collect();
        let error = begin_replacement("Box", &at, unique, huge).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Transfer);
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
    }

    #[test]
    fn a_two_thousand_frame_replacement_stopped_between_its_renames_is_put_right_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let unique = "0123456789abcdef0123456789abcdef";
        let previous = frames(2000, "previous");
        let new = frames(2000, "new");
        let set = ready_to_publish(dir.path(), unique, &previous, &new);
        let at = place(dir.path());
        // The process stops right after the previous set was moved aside and
        // before the new one was moved in.
        assert!(begin(&at, unique, set.clone()).unwrap());
        assert!(!at.dest().exists(), "this is the window the journal covers");
        let journal_bytes = fs::metadata(at.journal()).unwrap().len();
        assert!(journal_bytes > 200_000, "far past the old 4,096-byte reader: {journal_bytes}");
        // On the next start, the previous set is put back, whole, and nothing
        // is left beside it or in the index.
        let report = recover_all(dir.path());
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds_all(&at.dest(), &previous));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
        assert_eq!(recover_all(dir.path()), Recovery::default(), "settled once");

        // Stopped after the new set went in and before the journal went: the
        // new set is identified file by file, by digest, so the previous one
        // is cleared.
        fs::remove_dir_all(at.dest()).unwrap();
        let set = ready_to_publish(dir.path(), unique, &previous, &new);
        assert!(begin(&at, unique, set).unwrap());
        fs::rename(at.staged(unique), at.dest()).unwrap();
        let report = recover_all(dir.path());
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds_all(&at.dest(), &new));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
    }

    #[test]
    fn a_replacement_stopped_between_its_renames_is_put_right_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let unique = "0123456789abcdef0123456789abcdef";
        let at = place(dir.path());
        let previous = two(b"PREVIOUS ONE", b"PREVIOUS TWO");
        let new = two(b"new one", b"new two");
        // A first fetch (nothing to replace) stopped in between: nothing to
        // put back, and its staging is cleared.
        let set = write_set(&at.staged(unique), &new);
        assert!(!begin(&at, unique, set).unwrap());
        assert_eq!(recover_all(dir.path()).settled, 1);
        assert!(names(&at.parent).is_empty());
        assert!(index_is_empty(dir.path()));

        // A later fetch into the same place settles first, then publishes.
        let set = ready_to_publish(dir.path(), unique, &previous, &new);
        assert!(begin(&at, unique, set).unwrap());
        fs::remove_dir_all(at.staged(unique)).unwrap();
        let outputs = [output("frame_0001.jpg", b"third one"), output("frame_0002.jpg", b"third two")];
        fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"third one"[..] } else { &b"third two"[..] }).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(holds(&at.dest(), b"third one", b"third two"));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
    }

    #[test]
    fn a_results_folder_that_only_matches_by_name_and_size_never_costs_the_previous_set() {
        let dir = tempfile::tempdir().unwrap();
        let unique = "00112233445566778899aabbccddeeff";
        let at = place(dir.path());
        let set = ready_to_publish(dir.path(), unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        // Something else takes the results folder's name with the very same
        // names and sizes, one frame's bytes different (damage, or a stranger).
        fs::remove_dir_all(at.staged(unique)).unwrap();
        write_set(&at.dest(), &two(b"new one", b"NEW TWO"));
        let journal = fs::read(at.journal()).unwrap();
        let report = recover_all(dir.path());
        let aside = at.aside(unique);
        assert_eq!(report.settled, 0);
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::Conflict, folder: Some(at.dest()), earlier: Some(aside.clone()) }]);
        // Both are kept, as they were, and so is the journal.
        assert!(holds(&aside, b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert!(holds(&at.dest(), b"new one", b"NEW TWO"));
        assert_eq!(fs::read(at.journal()).unwrap(), journal);
        // A fetch into that place publishes nothing over it and says why.
        let outputs = [output("frame_0001.jpg", b"third one"), output("frame_0002.jpg", b"third two")];
        let mut pull = |file: &str, staging: &Path, _: u64| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"third one"[..] } else { &b"third two"[..] }).unwrap();
            Ok(())
        };
        let error = fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut pull).unwrap_err();
        assert!(error.title.contains("something Reelwright didn't put there"), "{error:?}");
        assert!(holds(&aside, b"PREVIOUS ONE", b"PREVIOUS TWO") && holds(&at.dest(), b"new one", b"NEW TWO"));
        // Once the owner moves the stranger's folder out, the previous set
        // goes back, and fetching works again.
        fs::rename(at.dest(), dir.path().join("moved-out")).unwrap();
        assert_eq!(recover_all(dir.path()).settled, 1);
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut pull).unwrap();
        assert!(holds(&at.dest(), b"third one", b"third two"));
        assert_eq!(names(&at.parent), ["job-1"]);

        // A journal from the earlier format (names and sizes only) can't
        // identify anything: the previous set is put back when the folder is
        // missing, and kept beside a same-named, same-sized folder.
        let legacy = "ffeeddccbbaa99887766554433221100";
        // Such a journal exists only from before this version, on a computer
        // whose once-only search for them hasn't run yet.
        fs::remove_file(index_dir(dir.path()).join(FIRST_FORMAT_SCANNED)).unwrap();
        fs::rename(at.dest(), at.aside(legacy)).unwrap();
        let v1 = format!("{{\"unique\":\"{legacy}\",\"had_old\":true,\"files\":[[\"frame_0001.jpg\",9],[\"frame_0002.jpg\",9]]}}");
        fs::write(at.journal(), &v1).unwrap();
        write_set(&at.dest(), &two(b"third one", b"third two"));
        let report = recover_all(dir.path());
        assert_eq!(report.unresolved.iter().map(|u| u.pending).collect::<Vec<_>>(), [Pending::Conflict]);
        assert!(holds(&at.aside(legacy), b"third one", b"third two"), "kept, not discarded on a name-and-size match");
        fs::remove_dir_all(at.dest()).unwrap();
        assert_eq!(recover_all(dir.path()).settled, 1);
        assert!(holds(&at.dest(), b"third one", b"third two"));
        assert_eq!(names(&at.parent), ["job-1"]);
    }

    #[test]
    fn a_journal_that_cannot_be_read_is_kept_reported_and_never_published_over() {
        let dir = tempfile::tempdir().unwrap();
        let unique = "fedcba9876543210fedcba9876543210";
        let at = place(dir.path());
        let set = ready_to_publish(dir.path(), unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::remove_dir_all(at.staged(unique)).unwrap();
        let whole = fs::read(at.journal()).unwrap();
        let aside = at.aside(unique);
        let outputs = [output("frame_0001.jpg", b"x")];
        for (what, bytes) in [
            ("cut short", whole[..whole.len() / 2].to_vec()),
            ("not JSON", b"\x00\x01 not a journal".to_vec()),
            ("an attempt id that names a path", b"{\"v\":2,\"unique\":\"..\\\\..\\\\x\",\"had_old\":true,\"set\":[]}".to_vec()),
            ("larger than any Reelwright writes", vec![b' '; MAX_JOURNAL_BYTES as usize + 1]),
        ] {
            fs::write(at.journal(), &bytes).unwrap();
            let report = recover_all(dir.path());
            assert_eq!(report.settled, 0, "{what}");
            assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableJournal, folder: Some(at.dest()), earlier: Some(aside.clone()) }], "{what}");
            assert_eq!(fs::read(at.journal()).unwrap(), bytes, "{what}: the journal is kept as it is");
            assert!(holds(&aside, b"PREVIOUS ONE", b"PREVIOUS TWO"), "{what}: the previous set is kept");
            assert!(!at.dest().exists(), "{what}");
            let error = fetch_verified("Box", &outputs, dir.path(), WHERE, &Limits::default(), None, &mut |file, staging, _| {
                fs::write(staging.join(file), b"x").unwrap();
                Ok(())
            })
            .unwrap_err();
            assert!(error.title.contains("can't read"), "{what}: {error:?}");
            assert!(!at.dest().exists() && fs::read(at.journal()).unwrap() == bytes, "{what}: nothing was published over it");
        }
        // Put right by hand (the journal restored), the next start finishes it.
        fs::write(at.journal(), &whole).unwrap();
        assert_eq!(recover_all(dir.path()).settled, 1);
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
    }

    #[test]
    fn startup_finds_a_replacement_at_any_depth_and_keeps_what_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let unique = "abcdefabcdefabcdefabcdefabcdef01";
        let deep: &[&str] = &["projects", "film-1", "renders", "shot-04", "take-2"];
        let at = Place {
            root: dir.path(),
            parts: deep.iter().map(|p| (*p).to_owned()).collect(),
            parent: deep[..4].iter().fold(dir.path().to_path_buf(), |p, part| p.join(part)),
            leaf: "take-2".into(),
        };
        write_set(&at.dest(), &two(b"PREVIOUS ONE", b"PREVIOUS TWO"));
        let set = write_set(&at.staged(unique), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        assert!(!at.dest().exists());
        // Five folders down, far below what a scan of the root would reach.
        let report = recover_all(dir.path());
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert_eq!(names(&at.parent), ["take-2"]);
        assert!(index_is_empty(dir.path()));
        // An index record that can't be read is kept and reported, never
        // guessed at or deleted.
        fs::write(index_dir(dir.path()).join("0123456789abcdef0123456789abcdef"), b"{not an index record").unwrap();
        let report = recover_all(dir.path());
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableIndex, folder: None, earlier: None }]);
        assert!(index_dir(dir.path()).join("0123456789abcdef0123456789abcdef").exists());
        // A place too deep for the index is refused before anything is made.
        let too_deep: Vec<String> = (0..=MAX_PARTS).map(|n| format!("d{n}")).collect();
        let too_deep: Vec<&str> = too_deep.iter().map(String::as_str).collect();
        assert!(fetch_verified("Box", &[], dir.path(), &too_deep, &Limits::default(), None, &mut |_, _, _| Ok(())).is_err());
        assert!(!dir.path().join("d0").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_previous_set_that_cannot_be_deleted_yet_is_retried_never_stranded() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let unique = "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f";
        let at = place(dir.path());
        let set = ready_to_publish(dir.path(), unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        // A scanner opens a file of the previous set after it was moved aside.
        let aside = at.aside(unique);
        let scanner = fs::OpenOptions::new().read(true).share_mode(0x1).open(aside.join("frame_0002.jpg")).unwrap();
        finish_replacement("Box", &at, unique, true).unwrap();
        assert!(holds(&at.dest(), b"new one", b"new two"), "the new set is in place");
        assert!(!at.journal().exists(), "the swap is done");
        assert!(aside.exists(), "the previous set could not all be deleted yet");
        assert!(index_dir(dir.path()).join(unique).exists(), "its index record stays as the evidence");
        let report = recover_all(dir.path());
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::CleanupPending, folder: Some(at.dest()), earlier: Some(aside.clone()) }]);
        drop(scanner);
        // The next start (or the next fetch there) finishes the clean-up.
        assert_eq!(recover_all(dir.path()), Recovery { settled: 1, ..Recovery::default() });
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(dir.path()));
        assert!(holds(&at.dest(), b"new one", b"new two"));
    }

    #[test]
    fn a_stop_that_arrives_while_waiting_to_publish_leaves_the_previous_results() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = [output("frame_0001.jpg", b"PREVIOUS ONE"), output("frame_0002.jpg", b"PREVIOUS TWO")];
        fetch_verified("Box", &first, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"PREVIOUS ONE"[..] } else { &b"PREVIOUS TWO"[..] }).unwrap();
            Ok(())
        })
        .unwrap();
        let dest = root.join("renders").join("job-1");
        let second = [output("frame_0001.jpg", b"new one"), output("frame_0002.jpg", b"new two")];
        // Another publication holds the lock. This fetch finishes every
        // transfer, then waits for the lock; the stop comes meanwhile.
        let other_publisher = lock_publications(root).unwrap();
        let stop = AtomicBool::new(false);
        let (pulled, all_pulled) = std::sync::mpsc::channel();
        let outcome = std::thread::scope(|scope| {
            let fetching = scope.spawn(|| {
                fetch_verified("Box", &second, root, WHERE, &Limits::default(), Some(&stop), &mut |file, staging, _| {
                    fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"new one"[..] } else { &b"new two"[..] }).unwrap();
                    if file == "frame_0002.jpg" {
                        pulled.send(()).unwrap();
                    }
                    Ok(())
                })
            });
            all_pulled.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(400));
            stop.store(true, Ordering::Release);
            drop(other_publisher);
            fetching.join().unwrap()
        });
        let error = outcome.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Cancelled, "{error:?}");
        assert!(holds(&dest, b"PREVIOUS ONE", b"PREVIOUS TWO"), "the previous results stay in place");
        assert_eq!(names(&root.join("renders")), ["job-1"], "no staging, set-aside or journal left");
        assert!(index_is_empty(root));
        // A stop set before the fetch reaches the lock is honoured too.
        let error = fetch_verified("Box", &second, root, WHERE, &Limits::default(), Some(&stop), &mut |file, staging, _| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"new one"[..] } else { &b"new two"[..] }).unwrap();
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Cancelled);
        assert!(holds(&dest, b"PREVIOUS ONE", b"PREVIOUS TWO"));
    }

    #[test]
    fn publications_into_one_place_take_turns_and_leave_one_whole_set() {
        let dir = tempfile::tempdir().unwrap();
        let sets: Vec<[Vec<u8>; 2]> = (0..4).map(|n| [format!("set {n} one").into_bytes(), format!("set {n} two").into_bytes()]).collect();
        std::thread::scope(|scope| {
            for set in &sets {
                let root = dir.path();
                scope.spawn(move || {
                    let outputs = [output("frame_0001.jpg", &set[0]), output("frame_0002.jpg", &set[1])];
                    // An old result can be open for a moment while another
                    // publication runs; every call either publishes or
                    // reports it, and never leaves a mixture.
                    let _ = fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
                        fs::write(staging.join(file), if file == "frame_0001.jpg" { &set[0] } else { &set[1] }).unwrap();
                        Ok(())
                    });
                });
            }
        });
        let dest = dir.path().join("renders").join("job-1");
        assert!(sets.iter().any(|set| holds(&dest, &set[0], &set[1])), "one whole set, never a mixture");
        assert_eq!(names(&dir.path().join("renders")), ["job-1"], "no staging, set-aside or journal left");
    }

    #[test]
    fn an_unsafe_or_oversized_receipt_starts_no_transfer_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let small = Limits {
            max_files: 3,
            max_file_bytes: 100,
            max_total_bytes: 150,
        };
        let sized = |name: &str, size: u64| OutputFile {
            name: name.into(),
            size,
            sha256: "ab".repeat(32),
        };
        let receipts: Vec<(&str, Vec<OutputFile>)> = vec![
            ("a device name", vec![sized("NUL", 1)]),
            ("a device name with an extension", vec![sized("con.jpg", 1)]),
            ("a trailing dot", vec![sized("frame.jpg.", 1)]),
            ("a path", vec![sized("..\\..\\evil.exe", 1)]),
            ("a drive", vec![sized("C:evil", 1)]),
            ("names that differ only by case", vec![sized("Frame.jpg", 1), sized("frame.JPG", 1)]),
            ("one file over the limit", vec![sized("big.bin", 101)]),
            ("a total over the limit", vec![sized("a.bin", 80), sized("b.bin", 80)]),
            ("a size that overflows", vec![sized("a.bin", 1), sized("b.bin", u64::MAX)]),
            ("too many files", vec![sized("a", 1), sized("b", 1), sized("c", 1), sized("d", 1)]),
            ("a hash that is not a hash", vec![OutputFile { name: "a.bin".into(), size: 1, sha256: "zz".into() }]),
        ];
        for (what, outputs) in receipts {
            let pulls = Cell::new(0);
            let error = fetch_verified("Box", &outputs, dir.path(), WHERE, &small, None, &mut |_, _, _| {
                pulls.set(pulls.get() + 1);
                Ok(())
            })
            .unwrap_err();
            assert_eq!(error.kind, ErrorKind::Transfer, "{what}");
            assert_eq!(pulls.get(), 0, "{what}: no transfer starts");
            assert!(fs::read_dir(dir.path()).unwrap().next().is_none(), "{what}: not even a folder is created");
        }
        // The place to put them is checked as strictly as the names.
        for bad in [&["renders", "..", "x"][..], &["renders", "NUL"], &["a b"], &[]] {
            assert!(fetch_verified("Box", &[], dir.path(), bad, &small, None, &mut |_, _, _| Ok(())).is_err(), "{bad:?}");
        }
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn a_destination_that_is_not_an_ordinary_place_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outputs = [output("frame_0001.jpg", b"x")];
        let pulls = Cell::new(0);
        let mut pull = |file: &str, staging: &Path, _: u64| {
            pulls.set(pulls.get() + 1);
            fs::write(staging.join(file), b"x").unwrap();
            Ok(())
        };
        let link = |from: &Path, to: &Path| {
            #[cfg(windows)]
            let made = std::process::Command::new("cmd.exe").args(["/d", "/c", "mklink", "/J"]).arg(from).arg(to).output().is_ok_and(|o| o.status.success());
            #[cfg(not(windows))]
            let made = std::os::unix::fs::symlink(to, from).is_ok();
            made
        };
        // A junction in a parent of the results folder, pointing outside.
        if link(&root.join("renders"), &outside) {
            assert!(fetch_verified("Box", &outputs, &root, WHERE, &Limits::default(), None, &mut pull).is_err());
            assert!(fs::read_dir(&outside).unwrap().next().is_none(), "nothing was written through the junction");
            fs::remove_dir(root.join("renders")).unwrap();
        }
        // The results folder itself a junction, or a file.
        fs::create_dir_all(root.join("renders")).unwrap();
        if link(&root.join("renders").join("job-1"), &outside) {
            assert!(fetch_verified("Box", &outputs, &root, WHERE, &Limits::default(), None, &mut pull).is_err());
            assert!(fs::read_dir(&outside).unwrap().next().is_none());
            fs::remove_dir(root.join("renders").join("job-1")).unwrap();
        }
        fs::write(root.join("renders").join("job-1"), b"a file with the folder's name").unwrap();
        assert!(fetch_verified("Box", &outputs, &root, WHERE, &Limits::default(), None, &mut pull).is_err());
        fs::remove_file(root.join("renders").join("job-1")).unwrap();
        // The trusted root itself a junction.
        let linked_root = dir.path().join("linked-root");
        if link(&linked_root, &outside) {
            assert!(fetch_verified("Box", &outputs, &linked_root, WHERE, &Limits::default(), None, &mut pull).is_err());
            assert!(fs::read_dir(&outside).unwrap().next().is_none());
        }
        assert_eq!(pulls.get(), 0, "no transfer started for any of them");
        // With an ordinary path the same fetch goes through.
        assert!(fetch_verified("Box", &outputs, &root, WHERE, &Limits::default(), None, &mut pull).is_ok());
        assert_eq!(pulls.get(), 1);
        // While a fetch holds the folder, the folder above the results
        // cannot be swapped for a link.
        #[cfg(windows)]
        {
            let held = hold(&root.join("renders")).unwrap();
            assert!(fs::rename(root.join("renders"), root.join("renders-moved")).is_err());
            assert!(fs::rename(&root, dir.path().join("data-moved")).is_err());
            drop(held);
        }
    }

    #[test]
    fn the_owners_old_manual_step_after_an_unreadable_journal_never_costs_the_only_whole_set() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        // Stopped between the renames: the results folder is missing, and the
        // previous set, set aside, is the only whole copy. Then the journal
        // is damaged.
        let unique = "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a";
        let set = ready_to_publish(root, unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::write(at.journal(), b"\x00 damaged").unwrap();
        let report = recover_all(root);
        assert_eq!(report.unresolved.iter().map(|u| u.pending).collect::<Vec<_>>(), [Pending::UnreadableJournal]);
        // The step the fifth pass's card told the owner to take: delete the
        // note. The earlier set is not cleaned away as a leftover: nothing
        // proves the swap finished, and the results folder is missing, so it
        // is put back.
        fs::remove_file(at.journal()).unwrap();
        let report = recover_all(root);
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"), "the only whole set is back in place");
        assert_eq!(names(&at.parent), ["job-1"], "only the copy being fetched was cleared");
        assert!(index_is_empty(root));

        // Stopped after the new set went in, before the swap was recorded as
        // done, the journal then damaged and deleted by hand: two whole sets,
        // and nothing says which one is wanted. Both are kept and reported.
        let unique = "0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b";
        let set = write_set(&at.staged(unique), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::rename(at.staged(unique), at.dest()).unwrap();
        fs::remove_file(at.journal()).unwrap();
        let aside = at.aside(unique);
        let report = recover_all(root);
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::EarlierKept, folder: Some(at.dest()), earlier: Some(aside.clone()) }]);
        assert_eq!(recover_all(root).unresolved, report.unresolved, "kept, at every start, until the owner acts");
        assert!(holds(&aside, b"PREVIOUS ONE", b"PREVIOUS TWO") && holds(&at.dest(), b"new one", b"new two"));
        // The owner's action keeps both, the earlier one now where it can be
        // seen, and deletes nothing.
        let now_at = keep_earlier(root, &at.dest(), Some(&aside)).unwrap().now_at;
        assert_eq!(now_at, [at.parent.join(format!("job-1-earlier-{}", &unique[..8]))]);
        assert!(holds(&now_at[0], b"PREVIOUS ONE", b"PREVIOUS TWO") && holds(&at.dest(), b"new one", b"new two"));
        assert_eq!(recover_all(root), Recovery::default());
        assert!(index_is_empty(root));
        fs::remove_dir_all(&now_at[0]).unwrap();

        // The journal unreadable and still there, the results folder missing:
        // the action shows the earlier set beside it and sets the note
        // aside, kept, unread.
        let unique = "0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c";
        let set = write_set(&at.staged(unique), &two(b"third one", b"third two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::write(at.journal(), b"{\"v\":2,\"unique\":").unwrap();
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        let visible = at.parent.join(format!("job-1-earlier-{}", &unique[..8]));
        assert_eq!(kept.now_at, std::slice::from_ref(&visible));
        assert!(kept.still_hidden.is_empty() && kept.note_stays.is_none());
        assert!(holds(&visible, b"new one", b"new two"), "the set that was in place before");
        let kept_notes: Vec<String> = names(&at.parent).into_iter().filter(|n| n.starts_with(".job-1.publish-kept-")).collect();
        assert_eq!(kept_notes.len(), 1);
        assert_eq!(fs::read(at.parent.join(&kept_notes[0])).unwrap(), b"{\"v\":2,\"unique\":");
        assert_eq!(kept.note_set_aside, Some(at.parent.join(&kept_notes[0])));
        assert!(!at.journal().exists() && !at.staged(unique).exists());
        assert_eq!(recover_all(root), Recovery::default());
        assert!(index_is_empty(root));
        // A folder that isn't below the root, or isn't plainly named, is refused.
        assert!(keep_earlier(root, &dir.path().join("..").join("elsewhere"), None).is_err());
        assert!(keep_earlier(root, &root.join("renders").join("a b"), None).is_err());
        // An earlier folder that isn't a hidden set beside that results
        // folder is refused before anything is looked at.
        for wrong in [at.parent.join("job-1-earlier-x"), root.join(format!(".job-1.old-{unique}")), at.parent.join(".job-1.old-not-an-id")] {
            assert!(keep_earlier(root, &at.dest(), Some(&wrong)).is_err(), "{wrong:?}");
        }
        // Fetching there works again.
        let outputs = [output("frame_0001.jpg", b"fourth")];
        fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), b"fourth").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(names(&at.dest()), ["frame_0001.jpg"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_journal_or_folder_windows_wont_let_reelwright_examine_is_never_taken_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let outputs = [output("frame_0001.jpg", b"x")];
        let mut pull = |file: &str, staging: &Path, _: u64| {
            fs::write(staging.join(file), b"x").unwrap();
            Ok(())
        };
        // Stopped between the renames, then another reader holds the journal exclusively.
        let unique = "1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d";
        let set = ready_to_publish(root, unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        let aside = at.aside(unique);
        {
            let _reader = held_exclusively(&at.journal());
            let report = recover_all(root);
            assert_eq!(report.settled, 0, "{report:?}");
            let kinds: Vec<Pending> = report.unresolved.iter().map(|u| u.pending).collect();
            assert!(kinds == [Pending::UnreadableJournal] || kinds == [Pending::Inaccessible], "{report:?}");
            assert!(holds(&aside, b"PREVIOUS ONE", b"PREVIOUS TWO"), "the previous set is kept");
            assert!(index_dir(root).join(unique).exists(), "and its index record");
            assert!(fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut pull).is_err(), "nothing is published over it");
            assert!(!at.dest().exists());
        }
        let report = recover_all(root);
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds(&at.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert!(index_is_empty(root));

        // Some Windows access tokens can look up known descendants even when their
        // parent cannot be listed. Supply the exact failed metadata operation
        // at that parent. The real index, journal, rename and retry stay on disk.
        let deep = Place {
            root,
            parts: ["projects", "film-1", "shot-04", "take-2"].iter().map(|p| (*p).to_owned()).collect(),
            parent: root.join("projects").join("film-1").join("shot-04"),
            leaf: "take-2".into(),
        };
        let unique = "2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e";
        write_set(&deep.dest(), &two(b"PREVIOUS ONE", b"PREVIOUS TWO"));
        let set = write_set(&deep.staged(unique), &two(b"new one", b"new two"));
        assert!(begin(&deep, unique, set).unwrap());
        {
            let denied = root.join("projects");
            let _publishing = lock_publications(root).unwrap();
            let report = recover_indexed(root, None, |path| {
                if path == denied {
                    Err(std::io::ErrorKind::PermissionDenied.into())
                } else {
                    fs::symlink_metadata(path)
                }
            });
            assert_eq!(report.settled, 0, "{report:?}");
            assert_eq!(report.unresolved, [Unresolved { pending: Pending::Inaccessible, folder: Some(denied), earlier: None }]);
            assert!(index_dir(root).join(unique).is_file(), "the index record is kept");
            assert!(deep.journal().is_file() && holds(&deep.aside(unique), b"PREVIOUS ONE", b"PREVIOUS TWO"));
            assert!(!deep.dest().exists());
        }
        let report = recover_all(root);
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds(&deep.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"), "the previous set went back once it could be seen");
        assert_eq!(names(&deep.parent), ["take-2"]);
        assert!(index_is_empty(root));
    }

    #[test]
    fn a_copy_cut_off_mid_transfer_is_cleared_and_one_still_running_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        fs::create_dir_all(&at.parent).unwrap();
        // What a hard stop mid-transfer leaves: the index record, part of a
        // file in staging, and the lock file of a process that is gone.
        let unique = "3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f";
        write_index(root, unique, &at.parts, false).unwrap();
        fs::create_dir_all(at.staged(unique)).unwrap();
        fs::write(at.staged(unique).join("video.mp4"), b"the first half of a large vid").unwrap();
        fs::write(live_path(root, unique), b"").unwrap();
        let report = recover_all(root);
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(names(&at.parent).is_empty(), "the partial copy is gone");
        assert!(index_is_empty(root));
        // A fetch still running (its process holds its lock): left alone and
        // not reported; cleared once its process is gone.
        let unique = "4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a";
        let live = go_live(root, unique).unwrap();
        write_index(root, unique, &at.parts, false).unwrap();
        fs::create_dir_all(at.staged(unique)).unwrap();
        fs::write(at.staged(unique).join("video.mp4"), b"still arriving").unwrap();
        assert_eq!(recover_all(root), Recovery::default());
        assert_eq!(fs::read(at.staged(unique).join("video.mp4")).unwrap(), b"still arriving");
        drop(live);
        assert_eq!(recover_all(root).settled, 1);
        assert!(names(&at.parent).is_empty());

        // Two fetches into one place at once: one finishes while the other is
        // still copying. The one still copying is never disturbed, and then
        // publishes its own whole set.
        let slow = [output("frame_0001.jpg", b"slow one"), output("frame_0002.jpg", b"slow two")];
        let quick = [output("frame_0001.jpg", b"quick")];
        let (halfway, half) = std::sync::mpsc::channel();
        let (go_on, resume) = std::sync::mpsc::channel::<()>();
        let resume = std::sync::Mutex::new(resume);
        std::thread::scope(|scope| {
            let slow_fetch = scope.spawn(|| {
                fetch_verified("Box", &slow, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
                    if file == "frame_0002.jpg" {
                        halfway.send(()).unwrap();
                        resume.lock().unwrap().recv().unwrap();
                        fs::write(staging.join(file), b"slow two").unwrap();
                    } else {
                        fs::write(staging.join(file), b"slow one").unwrap();
                    }
                    Ok(())
                })
            });
            half.recv().unwrap();
            fetch_verified("Box", &quick, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
                fs::write(staging.join(file), b"quick").unwrap();
                Ok(())
            })
            .unwrap();
            assert_eq!(names(&at.dest()), ["frame_0001.jpg"], "the quick one published");
            assert!(names(&at.parent).iter().any(|n| n.starts_with(".job-1.staging-")), "the slow one's copy is untouched");
            assert_eq!(recover_all(root), Recovery::default(), "a startup pass leaves it alone too");
            go_on.send(()).unwrap();
            slow_fetch.join().unwrap().unwrap();
        });
        assert!(holds(&at.dest(), b"slow one", b"slow two"));
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(root));
        // A fetch that fails mid-transfer clears its own copy and record.
        let error = fetch_verified("Box", &slow, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), b"part").unwrap();
            Err(BridgeError::new(ErrorKind::Transfer, "lost", "the link dropped", "again"))
        })
        .unwrap_err();
        assert_eq!(error.title, "lost");
        assert_eq!(names(&at.parent), ["job-1"]);
        assert!(index_is_empty(root));
        assert!(holds(&at.dest(), b"slow one", b"slow two"));
    }

    #[test]
    fn recovery_that_cannot_look_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // The publication lock can't be opened.
        fs::create_dir(root.join(PUBLISH_LOCK)).unwrap();
        assert_eq!(
            recover_all(root).unresolved,
            [Unresolved { pending: Pending::RecoveryUnavailable, folder: Some(root.join(PUBLISH_LOCK)), earlier: None }]
        );
        fs::remove_dir(root.join(PUBLISH_LOCK)).unwrap();
        // The index isn't a folder that can be listed.
        fs::write(index_dir(root), b"not a folder").unwrap();
        let report = recover_all(root);
        assert!(report.unresolved.contains(&Unresolved { pending: Pending::RecoveryUnavailable, folder: Some(index_dir(root)), earlier: None }), "{report:?}");
        fs::remove_file(index_dir(root)).unwrap();
        assert_eq!(recover_all(root), Recovery::default());
        // The data folder itself not there: nothing to do, nothing to say.
        assert_eq!(recover_all(&root.join("never-made")), Recovery::default());
    }

    #[test]
    fn a_first_format_journal_far_down_is_found_once_and_indexed_until_it_is_settled() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let deep = Place {
            root,
            parts: ["a", "b", "c", "job-1"].iter().map(|p| (*p).to_owned()).collect(),
            parent: root.join("a").join("b").join("c"),
            leaf: "job-1".into(),
        };
        // Left by the third pass (no index then), three folders down, beside a
        // results folder that isn't the set it was publishing.
        let legacy = "ffeeddccbbaa99887766554433221100";
        write_set(&deep.aside(legacy), &two(b"PREVIOUS ONE", b"PREVIOUS TWO"));
        write_set(&deep.dest(), &two(b"someone", b"else"));
        let v1 = format!("{{\"unique\":\"{legacy}\",\"had_old\":true,\"files\":[[\"frame_0001.jpg\",7],[\"frame_0002.jpg\",4]]}}");
        fs::write(deep.journal(), &v1).unwrap();
        let report = recover_all(root);
        assert_eq!(report.unresolved.iter().map(|u| u.pending).collect::<Vec<_>>(), [Pending::Conflict]);
        assert!(index_dir(root).join(legacy).exists(), "indexed now");
        assert!(index_dir(root).join(FIRST_FORMAT_SCANNED).exists(), "the search went everywhere and won't run again");
        // Once the stranger's folder is moved out, the index leads straight back
        // to it and the previous set goes back.
        fs::rename(deep.dest(), root.join("moved-out")).unwrap();
        let report = recover_all(root);
        assert_eq!((report.settled, report.unresolved.len()), (1, 0), "{report:?}");
        assert!(holds(&deep.dest(), b"PREVIOUS ONE", b"PREVIOUS TWO"));
        assert_eq!(names(&deep.parent), ["job-1"]);
        assert!(index_is_empty(root));
    }

    /// Hold `path` open with no sharing at all: Windows answers every other
    /// open with a sharing violation until this is dropped (an antivirus
    /// scan or a backup program does the same).
    #[cfg(windows)]
    fn held_exclusively(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    /// The builder's ninth review (P1): Keep naming one set decided whether
    /// the unreadable note could go from that set alone. A second hidden set
    /// at the folder, kept only by its marker (no index record), lost its
    /// only locator when a later Keep named the first: the note was set aside
    /// and nothing led recovery to the folder again. And the mark that the
    /// search for notes went everywhere was removed without checking. Now the
    /// note goes only once every set still hidden there has an index record
    /// recovery can read; while one can't, the note stays and the search is
    /// made to run again (the mark removed, or, while the mark is held, a
    /// request beside the index), and when neither can be saved the set is
    /// named. With the chat's ninth review (P2): recovery says where a kept
    /// set went, so a screen can stop naming its hidden folder.
    #[cfg(windows)]
    #[test]
    fn keeping_one_set_never_takes_away_the_only_locator_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let (marked, named) = ("8a8a8a8a8a8a8a8a8a8a8a8a8a8a8a8a", "8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b");
        write_set(&at.aside(marked), &two(b"MARKED ONE", b"MARKED TWO"));
        write_set(&at.aside(named), &two(b"NAMED ONE", b"NAMED TWO"));
        write_set(&at.dest(), &two(b"new one", b"new two"));
        fs::write(at.journal(), b"\x00 not a note anyone can read").unwrap();
        // The named set's attempt is indexed, so the index leads startup to
        // the folder and the search for notes completes and marks it.
        write_index(root, named, &at.parts, false).unwrap();
        let report = recover_all(root);
        assert!(report.unresolved.iter().any(|u| u.pending == Pending::UnreadableJournal), "{report:?}");
        let mark = index_dir(root).join(FIRST_FORMAT_SCANNED);
        // (Eleventh pass: the search no longer skips a folder because an
        // index record names it, so an unreadable note keeps it running and
        // it never marks itself done here. The mark is put back as a search
        // that went everywhere before this note turned unreadable left it.)
        assert!(!mark.exists(), "an unreadable note keeps the search running");
        fs::write(&mark, b"1").unwrap();
        let frame_open = held_exclusively(&at.aside(marked).join("frame_0001.jpg"));

        // 1. Keep the marked set, with the index taking no new record (so
        //    the choice goes in the marker beside it) and the mark held open:
        //    the note stays, and since the mark can't be removed a request
        //    to search again is saved beside the index.
        let kept = {
            let _index_full = crate::test_acl::Denied::writing(&index_dir(root));
            let _mark_held = held_exclusively(&mark);
            keep_earlier(root, &at.dest(), Some(&at.aside(marked))).unwrap()
        };
        assert_eq!(kept.still_hidden, [at.aside(marked)]);
        assert!(keep_marker(&at, marked).is_file() && matches!(read_index(root, marked), Found::Missing));
        assert_eq!((kept.note_stays.as_deref(), kept.unlisted.as_slice()), (Some(at.journal().as_path()), &[][..]));
        assert!(mark.is_file() && root.join(SEARCH_AGAIN).is_file(), "the search will run again");

        // 2. The reviewer's case: Keep naming the other set, the marked one
        //    still unmovable and the index still refusing. That set moves into
        //    view; before, the note was then set aside. It stays now.
        let kept = {
            let _index_full = crate::test_acl::Denied::writing(&index_dir(root));
            keep_earlier(root, &at.dest(), Some(&at.aside(named))).unwrap()
        };
        let visible_named = at.parent.join(format!("job-1-earlier-{}", &named[..8]));
        assert_eq!(kept.now_at, std::slice::from_ref(&visible_named));
        assert_eq!(kept.note_stays.as_deref(), Some(at.journal().as_path()), "{kept:?}");
        assert!(kept.note_set_aside.is_none() && at.journal().is_file());
        assert!(matches!(read_index(root, named), Found::Missing), "the moved set's record went");

        // 3. Let go. Nothing in the index leads to the folder any more; the
        //    search runs again, finds the note, and carries out the marked
        //    choice. The report says where that set is now.
        drop(frame_open);
        let report = recover_all(root);
        let visible_marked = at.parent.join(format!("job-1-earlier-{}", &marked[..8]));
        assert!(holds(&visible_marked, b"MARKED ONE", b"MARKED TWO"), "the saved bytes are in view");
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: at.aside(marked), now_at: visible_marked.clone() }]);
        assert!(holds(&visible_named, b"NAMED ONE", b"NAMED TWO") && holds(&at.dest(), b"new one", b"new two"));

        // 4. When even the request can't be saved (the mark held, the root
        //    refusing new files) and the index refuses the set's record, the
        //    set is named as one nothing will list again by itself. Nothing
        //    about it is deleted or moved.
        let third = "8c8c8c8c8c8c8c8c8c8c8c8c8c8c8c8c";
        write_set(&at.aside(third), &two(b"THIRD ONE", b"THIRD TWO"));
        let _ = fs::remove_file(root.join(SEARCH_AGAIN));
        fs::write(&mark, b"1").unwrap();
        let kept = {
            let _frame = held_exclusively(&at.aside(third).join("frame_0001.jpg"));
            let _index_full = crate::test_acl::Denied::writing(&index_dir(root));
            let _root_full = crate::test_acl::Denied::writing(root);
            let _mark_held = held_exclusively(&mark);
            keep_earlier(root, &at.dest(), Some(&at.aside(third))).unwrap()
        };
        assert_eq!((kept.still_hidden.as_slice(), kept.unlisted.as_slice()), (std::slice::from_ref(&at.aside(third)), std::slice::from_ref(&at.aside(third))));
        assert!(kept.note_stays.is_some() && holds(&at.aside(third), b"THIRD ONE", b"THIRD TWO"));
        // Once the index takes records again, Keep indexes it and the note may go.
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        assert!(kept.unlisted.is_empty() && kept.note_set_aside.is_some(), "{kept:?}");
        assert!(holds(&at.parent.join(format!("job-1-earlier-{}", &third[..8])), b"THIRD ONE", b"THIRD TWO"));
    }

    #[cfg(windows)]
    #[test]
    fn keep_earlier_results_keeps_the_chosen_set_even_when_the_note_turned_readable_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        // Stopped after the new set went in and before the swap was recorded
        // as done: the results folder holds exactly the new set, the earlier
        // set is beside it, and the note still says which.
        let unique = "5c5c5c5c5c5c5c5c5c5c5c5c5c5c5c5c";
        let set = ready_to_publish(root, unique, &two(b"PREVIOUS ONE", b"PREVIOUS TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::rename(at.staged(unique), at.dest()).unwrap();
        let aside = at.aside(unique);
        // At startup another program has the note open: it can't be read, so
        // recovery keeps everything and the owner is shown the card.
        let report = {
            let _scanner = held_exclusively(&at.journal());
            recover_all(root)
        };
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableJournal, folder: Some(at.dest()), earlier: Some(aside.clone()) }]);
        // The scan ends before the owner chooses, so the note is readable
        // again. Before this pass the keep action ran ordinary recovery
        // first: the new set verified, the swap counted as done, and the
        // earlier set the owner asked to keep was deleted; the action then
        // answered with an empty list.
        let kept = keep_earlier(root, &at.dest(), Some(&aside)).unwrap();
        let visible = at.parent.join(format!("job-1-earlier-{}", &unique[..8]));
        assert_eq!(kept, Kept { now_at: vec![visible.clone()], ..Kept::default() });
        assert!(holds(&visible, b"PREVIOUS ONE", b"PREVIOUS TWO"), "the earlier bytes are where the answer says");
        assert!(holds(&at.dest(), b"new one", b"new two"), "and the newer set is untouched");
        assert!(!at.journal().exists(), "nothing of that swap is left to settle");
        assert_eq!(recover_all(root), Recovery::default());
        assert!(index_is_empty(root));
        assert!(holds(&visible, b"PREVIOUS ONE", b"PREVIOUS TWO"), "and recovery leaves it alone");
    }

    #[cfg(windows)]
    #[test]
    fn keep_earlier_results_reports_what_it_moved_and_what_it_could_not_and_nothing_ever_deletes_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        write_set(&at.dest(), &two(b"CURRENT ONE", b"CURRENT TWO"));
        // Two earlier sets beside the results folder, left by two attempts
        // whose journals are gone. The second one's record even says its
        // swap finished, which on its own would let recovery delete it.
        let first = "6a6a6a6a6a6a6a6a6a6a6a6a6a6a6a6a";
        let second = "6b6b6b6b6b6b6b6b6b6b6b6b6b6b6b6b";
        write_set(&at.aside(first), &two(b"FIRST ONE", b"FIRST TWO"));
        write_set(&at.aside(second), &two(b"SECOND ONE", b"SECOND TWO"));
        write_index(root, first, &at.parts, false).unwrap();
        write_index(root, second, &at.parts, false).unwrap();
        // A program has a file of the second set open: that folder can't be
        // moved now.
        let open_elsewhere = held_exclusively(&at.aside(second).join("frame_0001.jpg"));
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        let first_visible = at.parent.join(format!("job-1-earlier-{}", &first[..8]));
        // Before this pass the first move was made and then the second
        // failure discarded it from the answer.
        assert_eq!(kept.now_at, std::slice::from_ref(&first_visible), "the set that moved, and where");
        assert_eq!(kept.still_hidden, [at.aside(second)], "the set that couldn't, and where it still is");
        assert!(holds(&first_visible, b"FIRST ONE", b"FIRST TWO"));
        // The one left hidden is the owner's now: its swap's "done" no longer
        // lets anything delete it. Recovery keeps it and says so.
        write_index(root, second, &at.parts, true).unwrap();
        let report = recover_all(root);
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::EarlierKept, folder: Some(at.dest()), earlier: Some(at.aside(second)) }]);
        assert_eq!(names(&at.aside(second)), ["frame_0001.jpg", "frame_0002.jpg"], "kept, hidden, whole");
        // Once the file is closed, the next recovery finishes the owner's
        // choice: into view, never deleted.
        drop(open_elsewhere);
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &second[..8]));
        // (The tenth pass: where it went is reported, for the screen.)
        assert_eq!((report.settled, report.unresolved.as_slice()), (1, &[][..]));
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: at.aside(second), now_at: visible.clone() }]);
        assert!(holds(&visible, b"SECOND ONE", b"SECOND TWO"));
        assert!(holds(&at.dest(), b"CURRENT ONE", b"CURRENT TWO"));
        assert!(index_is_empty(root));
        // Asked again for a set that is no longer hidden there: refused, and
        // nothing changes.
        assert!(keep_earlier(root, &at.dest(), Some(&at.aside(first))).is_err());
        assert!(holds(&first_visible, b"FIRST ONE", b"FIRST TWO"));
    }

    /// The eighth pass's regression (both seventh reviews): stopped after the
    /// new set went in; at startup the note can't be read, so the owner gets
    /// the card. When they choose Keep, the index record is held by another
    /// program and a file of the earlier set is open, so Keep can neither
    /// write the record nor move the set. Before, the failed mark was
    /// ignored and the set answered as kept (`still_hidden`); once both were
    /// let go the next start verified the new set, wrote "done" over a
    /// record that never said "kept", and deleted the earlier set.
    #[cfg(windows)]
    #[test]
    fn keep_earlier_results_never_answers_kept_for_a_set_a_later_recovery_could_delete() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let unique = "8a8a8a8a8a8a8a8a8a8a8a8a8a8a8a8a";
        let set = ready_to_publish(root, unique, &two(b"ORIGINAL ONE", b"ORIGINAL TWO"), &two(b"new one", b"new two"));
        assert!(begin(&at, unique, set).unwrap());
        fs::rename(at.staged(unique), at.dest()).unwrap();
        let aside = at.aside(unique);
        let report = {
            let _scanner = held_exclusively(&at.journal());
            recover_all(root)
        };
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableJournal, folder: Some(at.dest()), earlier: Some(aside.clone()) }]);
        // The owner chooses Keep with a frame open and the index record held.
        let frame_open = held_exclusively(&aside.join("frame_0001.jpg"));
        let kept = {
            let _index_held = held_exclusively(&index_dir(root).join(unique));
            keep_earlier(root, &at.dest(), Some(&aside)).unwrap()
        };
        // It is answered as kept only because the choice was recorded and
        // read back: beside the set, since the index record couldn't take it.
        assert_eq!(kept, Kept { still_hidden: vec![aside.clone()], ..Kept::default() });
        assert!(keep_marker(&at, unique).is_file());
        assert!(!unrecorded().contains(unique), "on disk, not only in this process");
        assert!(matches!(read_index(root, unique), Found::Read(record) if !record.keep), "the record never took it");
        // Both let go. The next start verifies the new set and records the
        // swap as done, and still keeps the earlier set: into view, whole.
        drop(frame_open);
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &unique[..8]));
        assert_eq!((report.settled, report.unresolved.as_slice()), (1, &[][..]));
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: aside.clone(), now_at: visible.clone() }], "where it went is reported");
        assert!(holds(&visible, b"ORIGINAL ONE", b"ORIGINAL TWO"), "the original earlier set is recoverable");
        assert!(holds(&at.dest(), b"new one", b"new two"));
        assert!(!keep_marker(&at, unique).exists() && !at.journal().exists() && index_is_empty(root));
        assert_eq!(recover_all(root), Recovery::default());

        // A choice recorded in the index record survives in the same way
        // when only the move fails (the seventh pass's case).
        let other = "8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b";
        write_set(&at.aside(other), &two(b"OTHER ONE", b"OTHER TWO"));
        write_index(root, other, &at.parts, true).unwrap();
        let frame_open = held_exclusively(&at.aside(other).join("frame_0002.jpg"));
        assert_eq!(keep_earlier(root, &at.dest(), Some(&at.aside(other))).unwrap().still_hidden, [at.aside(other)]);
        assert!(matches!(read_index(root, other), Found::Read(record) if record.keep) && !keep_marker(&at, other).exists());
        drop(frame_open);
        assert_eq!(recover_all(root).settled, 1);
        assert!(holds(&at.parent.join(format!("job-1-earlier-{}", &other[..8])), b"OTHER ONE", b"OTHER TWO"));
    }

    /// When the choice can be neither recorded (index record held, the
    /// results' parent folder refusing new files) nor carried out (the set
    /// can't be moved), Keep fails with an explicit card instead of a
    /// success, names the set, changes nothing about it, and no recovery in
    /// this process deletes it; once Windows lets go, recovery in this
    /// process carries the choice out.
    #[cfg(windows)]
    #[test]
    fn a_keep_that_can_be_neither_recorded_nor_carried_out_is_an_error_and_disables_deletion_of_that_set() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        write_set(&at.dest(), &two(b"CURRENT ONE", b"CURRENT TWO"));
        let unique = "8c8c8c8c8c8c8c8c8c8c8c8c8c8c8c8c";
        write_set(&at.aside(unique), &two(b"ORIGINAL ONE", b"ORIGINAL TWO"));
        write_index(root, unique, &at.parts, true).unwrap();
        let aside = at.aside(unique);
        let record_before = fs::read(index_dir(root).join(unique)).unwrap();
        let error = {
            let _frame_open = held_exclusively(&aside.join("frame_0001.jpg"));
            let _index_held = held_exclusively(&index_dir(root).join(unique));
            let _no_new_files = crate::test_acl::Denied::writing(&at.parent);
            keep_earlier(root, &at.dest(), Some(&aside)).unwrap_err()
        };
        assert_eq!(error.title, "Your choice to keep earlier results wasn't saved", "{error:?}");
        assert!(error.detail.contains(&aside.display().to_string()), "{error:?}");
        assert!(holds(&aside, b"ORIGINAL ONE", b"ORIGINAL TWO"), "where it was, whole");
        assert!(!keep_marker(&at, unique).exists());
        assert_eq!(fs::read(index_dir(root).join(unique)).unwrap(), record_before);
        // The record says done and not kept, the set can be moved now, and
        // still nothing in this process deletes it: the owner's choice is
        // carried out instead.
        assert!(unrecorded().contains(unique));
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &unique[..8]));
        assert_eq!((report.settled, report.unresolved.as_slice()), (1, &[][..]));
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: aside.clone(), now_at: visible.clone() }], "where it went is reported");
        assert!(holds(&visible, b"ORIGINAL ONE", b"ORIGINAL TWO"));
        assert!(!unrecorded().contains(unique) && index_is_empty(root));
    }

    /// Both eighth reviews (the RTX Bridge chat's second finding, the
    /// builder's second P1): an interrupted publication from before the
    /// index, whose note can't be read, is found at startup only through that
    /// note. With the index taking no new record and a file of the earlier
    /// set open, Keep could record the choice only in the marker beside the
    /// set and couldn't move it, then set the note aside: no later recovery
    /// could find the set again. Now the note stays as its locator, and the
    /// next start moves the saved bytes into view.
    #[cfg(windows)]
    #[test]
    fn a_set_kept_only_by_its_marker_stays_findable_and_is_in_view_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let legacy = "8d8d8d8d8d8d8d8d8d8d8d8d8d8d8d8d";
        write_set(&at.aside(legacy), &two(b"ORIGINAL ONE", b"ORIGINAL TWO"));
        write_set(&at.dest(), &two(b"new one", b"new two"));
        fs::write(at.journal(), b"\x00 not a note anyone can read").unwrap();
        // Startup: found through its note alone, and kept as it is.
        let report = recover_all(root);
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableJournal, folder: Some(at.dest()), earlier: None }]);
        assert!(matches!(read_index(root, legacy), Found::Missing), "no index entry for it");
        // (The index folder is there, as it is once anything was fetched.)
        fs::create_dir_all(index_dir(root)).unwrap();
        // Keep, with the index refusing new records and a frame open.
        let kept = {
            let _frame_open = held_exclusively(&at.aside(legacy).join("frame_0001.jpg"));
            let _index_full = crate::test_acl::Denied::writing(&index_dir(root));
            keep_earlier(root, &at.dest(), None).unwrap()
        };
        assert_eq!(kept.still_hidden, [at.aside(legacy)]);
        assert!(keep_marker(&at, legacy).is_file() && matches!(read_index(root, legacy), Found::Missing), "recorded only beside the set");
        // Before this pass the note was set aside here, and with it the only
        // way back to the set.
        assert_eq!((kept.note_stays.as_deref(), kept.note_set_aside.as_deref()), (Some(at.journal().as_path()), None));
        assert!(at.journal().is_file());
        // Both let go. The next start finds the folder by its note and
        // carries the owner's choice out: the saved bytes are in view.
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &legacy[..8]));
        assert!(holds(&visible, b"ORIGINAL ONE", b"ORIGINAL TWO"), "the saved bytes are in view");
        assert!(!at.aside(legacy).exists() && !keep_marker(&at, legacy).exists());
        assert!(holds(&at.dest(), b"new one", b"new two"), "the newer set is untouched");
        // The note itself still waits for the owner, who can now set it aside.
        assert_eq!(report.unresolved, [Unresolved { pending: Pending::UnreadableJournal, folder: Some(at.dest()), earlier: None }]);
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        assert!(kept.now_at.is_empty() && kept.still_hidden.is_empty() && kept.note_set_aside.is_some() && kept.note_stays.is_none(), "{kept:?}");
        assert_eq!(recover_all(root), Recovery::default());
        assert!(holds(&visible, b"ORIGINAL ONE", b"ORIGINAL TWO"));

        // The same with a set that can't be moved at the next start either:
        // it stays hidden, and from then on its index record finds it, so
        // the note may go and the set still comes into view later.
        let other = "8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e8e";
        write_set(&at.aside(other), &two(b"OTHER ONE", b"OTHER TWO"));
        fs::write(at.journal(), b"\x00 unreadable again").unwrap();
        let frame_open = held_exclusively(&at.aside(other).join("frame_0002.jpg"));
        {
            let _index_full = crate::test_acl::Denied::writing(&index_dir(root));
            assert_eq!(keep_earlier(root, &at.dest(), None).unwrap().note_stays, Some(at.journal()));
        }
        // (The search for notes went everywhere before: it runs again.)
        assert!(!index_dir(root).join(FIRST_FORMAT_SCANNED).exists());
        recover_all(root);
        assert!(matches!(read_index(root, other), Found::Read(record) if record.keep), "indexed as kept");
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        assert_eq!((kept.still_hidden.as_slice(), kept.note_stays.as_deref()), (std::slice::from_ref(&at.aside(other)), None), "indexed, so the note may go");
        assert!(kept.note_set_aside.is_some());
        drop(frame_open);
        recover_all(root);
        assert!(holds(&at.parent.join(format!("job-1-earlier-{}", &other[..8])), b"OTHER ONE", b"OTHER TWO"));
        assert!(index_is_empty(root));
    }

    /// Two earlier sets at one destination are two report lines, each naming
    /// its own set; Keep on one acts on that one only; the same line again
    /// is refused with nothing changed; and Keep with no set named leaves a
    /// replaced set from a finished publication alone.
    #[cfg(windows)]
    #[test]
    fn each_earlier_set_is_its_own_line_and_keep_acts_only_on_the_set_its_line_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        write_set(&at.dest(), &two(b"CURRENT ONE", b"CURRENT TWO"));
        let first = "9a9a9a9a9a9a9a9a9a9a9a9a9a9a9a9a";
        let second = "9b9b9b9b9b9b9b9b9b9b9b9b9b9b9b9b";
        for (unique, tag) in [(first, "FIRST"), (second, "SECOND")] {
            write_set(&at.aside(unique), &two(format!("{tag} ONE").as_bytes(), format!("{tag} TWO").as_bytes()));
            write_index(root, unique, &at.parts, false).unwrap();
        }
        let report = recover_all(root);
        assert_eq!(
            report.unresolved,
            [
                Unresolved { pending: Pending::EarlierKept, folder: Some(at.dest()), earlier: Some(at.aside(first)) },
                Unresolved { pending: Pending::EarlierKept, folder: Some(at.dest()), earlier: Some(at.aside(second)) },
            ]
        );
        // Keep on the second line: only the second set moves.
        let kept = keep_earlier(root, &at.dest(), Some(&at.aside(second))).unwrap();
        assert_eq!(kept.now_at, [at.parent.join(format!("job-1-earlier-{}", &second[..8]))]);
        assert!(holds(&at.aside(first), b"FIRST ONE", b"FIRST TWO"), "the other line's set is untouched");
        // The same line again (a stale card): refused, nothing changes.
        let before = names(&at.parent);
        assert!(keep_earlier(root, &at.dest(), Some(&at.aside(second))).unwrap_err().title.contains("aren't beside the folder"));
        assert_eq!(names(&at.parent), before);
        // A later finished publication left its replaced set waiting (a file
        // in it is open). Keep with no set named keeps the first line's set
        // and leaves the replaced one to its clean-up.
        let replaced = "9c9c9c9c9c9c9c9c9c9c9c9c9c9c9c9c";
        write_set(&at.aside(replaced), &two(b"REPLACED ONE", b"REPLACED TWO"));
        write_index(root, replaced, &at.parts, true).unwrap();
        let kept = keep_earlier(root, &at.dest(), None).unwrap();
        assert_eq!(kept.now_at, [at.parent.join(format!("job-1-earlier-{}", &first[..8]))]);
        assert!(matches!(read_index(root, replaced), Found::Read(record) if record.done && !record.keep));
        assert_eq!(recover_all(root), Recovery { settled: 1, ..Recovery::default() });
        assert!(!at.aside(replaced).exists(), "cleaned up as any finished publication's replaced set");
        assert!(holds(&at.dest(), b"CURRENT ONE", b"CURRENT TWO"));
    }

    #[cfg(windows)]
    #[test]
    fn a_fetch_whose_live_lock_cannot_be_examined_is_kept_and_reported_never_skipped_silently() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        fs::create_dir_all(&at.parent).unwrap();
        // A hard stop mid-transfer: the index record, part of a file in
        // staging, and the fetch's lock file, which another program now
        // holds open.
        let unique = "7d7d7d7d7d7d7d7d7d7d7d7d7d7d7d7d";
        write_index(root, unique, &at.parts, false).unwrap();
        fs::create_dir_all(at.staged(unique)).unwrap();
        fs::write(at.staged(unique).join("video.mp4"), b"the first half").unwrap();
        fs::write(live_path(root, unique), b"").unwrap();
        {
            let _scanner = held_exclusively(&live_path(root, unique));
            assert_eq!(liveness(root, unique), Liveness::Unknown);
            let report = recover_all(root);
            // Before this pass: an empty report, as if a fetch were running.
            assert_eq!(report.unresolved, [Unresolved { pending: Pending::Inaccessible, folder: Some(at.dest()), earlier: None }]);
            assert!(at.staged(unique).join("video.mp4").exists(), "kept as it is");
            assert!(index_dir(root).join(unique).exists());
        }
        // Once it can be examined, the interrupted copy is cleared.
        assert_eq!(liveness(root, unique), Liveness::Ended);
        assert_eq!(recover_all(root), Recovery { settled: 1, ..Recovery::default() });
        assert!(names(&at.parent).is_empty());
        assert!(index_is_empty(root));
        // A fetch that really is running is still left alone and unreported.
        let live = go_live(root, unique).unwrap();
        assert_eq!(liveness(root, unique), Liveness::Running);
        drop(live);
    }

    /// A folder whose unfinished-copy note (attempt B's, valid) was
    /// unreadable for a while: B's earlier set hidden beside it with B's
    /// index record, and another set (A) hidden there that Keep could record
    /// only by its marker then, so nothing in the index names it.
    fn a_note_that_was_unreadable_for_a_while<'r>(root: &'r Path, a: &str, b: &str) -> Place<'r> {
        let at = place(root);
        write_set(&at.aside(a), &two(b"A ONE", b"A TWO"));
        write_set(&at.aside(b), &two(b"B EARLIER ONE", b"B EARLIER TWO"));
        let set = write_set(&at.dest(), &two(b"B NEW ONE", b"B NEW TWO"));
        let journal = serde_json::to_vec(&Journal { v: JOURNAL_VERSION, unique: b.into(), had_old: true, files: Vec::new(), set }).unwrap();
        fs::write(at.journal(), journal).unwrap();
        write_index(root, b, &at.parts, false).unwrap();
        fs::write(keep_marker(&at, a), b"kept by the owner\n").unwrap();
        assert!(matches!(read_index(root, a), Found::Missing));
        at
    }

    /// The builder's tenth review (P1): the note at a folder was unreadable
    /// for a while (A's choice to keep went only into its marker then), and
    /// then readable again. Keep for B, or startup, removed it after dealing
    /// with B alone; A then had no index record and no note leading back to
    /// it. Now a note goes only once every set still hidden there has an
    /// index record recovery can read; until then it stays, and B's record
    /// leads recovery back. Startup first, then Keep.
    #[cfg(windows)]
    #[test]
    fn a_note_readable_again_goes_only_once_every_set_hidden_beside_it_is_indexed() {
        let (a, b) = ("9a9a9a9a9a9a9a9a9a9a9a9a9a9a9a9a", "9b9b9b9b9b9b9b9b9b9b9b9b9b9b9b9b");
        // 1. Startup: B's swap is settled (its new set is in place), and A
        //    gets its index record before the note goes. While A's record
        //    can't be written (something else is at its name in the index),
        //    the note stays and A is reported; nothing is deleted.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = a_note_that_was_unreadable_for_a_while(root, a, b);
        fs::create_dir(index_dir(root).join(a)).unwrap();
        let report = recover_all(root);
        assert!(at.journal().is_file(), "the note stays while A has no readable record");
        assert!(report.unresolved.iter().any(|u| u.pending == Pending::EarlierKept && u.earlier.as_deref() == Some(at.aside(a).as_path())), "{report:?}");
        assert!(holds(&at.aside(a), b"A ONE", b"A TWO") && holds(&at.dest(), b"B NEW ONE", b"B NEW TWO"));
        fs::remove_dir(index_dir(root).join(a)).unwrap();
        // Once it can be: A indexed (kept, by its marker), then the note goes,
        // and B's replaced set is cleaned up as usual.
        recover_all(root);
        assert!(!at.journal().exists());
        assert!(matches!(read_index(root, a), Found::Read(record) if record.keep && same_parts(&record.parts, &at.parts)));
        // (Before: the note went after B alone, and nothing led back to A.)
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &a[..8]));
        assert!(holds(&visible, b"A ONE", b"A TWO"), "{report:?}");
        assert!(report.shown.iter().any(|s| s.earlier == at.aside(a) && s.now_at == visible));
        assert!(holds(&at.dest(), b"B NEW ONE", b"B NEW TWO") && !at.aside(b).exists());

        // 2. Keep for B, with A's record not writable: B moves into view, the
        //    note stays (before: removed), and so does B's record.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = a_note_that_was_unreadable_for_a_while(root, a, b);
        fs::create_dir(index_dir(root).join(a)).unwrap();
        let kept = keep_earlier(root, &at.dest(), Some(&at.aside(b))).unwrap();
        let visible_b = at.parent.join(format!("job-1-earlier-{}", &b[..8]));
        assert_eq!(kept.now_at, std::slice::from_ref(&visible_b));
        assert_eq!(kept.note_stays.as_deref(), Some(at.journal().as_path()), "{kept:?}");
        assert!(at.journal().is_file() && matches!(read_index(root, b), Found::Read(_)));
        assert!(holds(&at.aside(a), b"A ONE", b"A TWO"));
        // Once A's record can be written, recovery comes back through B's
        // record, indexes A, retires the note, and then shows A.
        fs::remove_dir(index_dir(root).join(a)).unwrap();
        recover_all(root);
        assert!(!at.journal().exists() && matches!(read_index(root, a), Found::Read(record) if record.keep));
        let report = recover_all(root);
        let visible_a = at.parent.join(format!("job-1-earlier-{}", &a[..8]));
        assert!(holds(&visible_a, b"A ONE", b"A TWO") && holds(&visible_b, b"B EARLIER ONE", b"B EARLIER TWO"), "{report:?}");
        assert!(holds(&at.dest(), b"B NEW ONE", b"B NEW TWO"));
    }

    #[cfg(windows)]
    #[test]
    fn a_kept_render_survives_fetch_to_the_same_destination() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let k = "12121212121212121212121212121212";
        let set = ready_to_publish(root, k, &two(b"kept one", b"kept two"), &two(b"unfinished one", b"unfinished two"));
        assert!(begin(&at, k, set).unwrap());
        {
            let _reader = held_exclusively(&at.aside(k).join("frame_0001.jpg"));
            let choice = keep_earlier(root, &at.dest(), Some(&at.aside(k))).unwrap();
            assert_eq!(choice.still_hidden, [at.aside(k)]);
        }
        let outputs = [output("frame_0001.jpg", b"next one"), output("frame_0002.jpg", b"next two")];
        let (published, _) = fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { b"next one" } else { b"next two" })?;
            Ok(())
        }).unwrap();
        let report = recover_all(root);
        assert_eq!(report.shown.len(), 1, "{report:?}");
        let shown = &report.shown[0];
        assert_eq!(shown.earlier, at.aside(k));
        assert_ne!(shown.now_at, published, "the Keep receipt must lead to the earlier bytes after a later fetch");
        assert!(holds(&shown.now_at, b"kept one", b"kept two"));
        assert!(holds(&published, b"next one", b"next two"));
    }

    #[cfg(windows)]
    #[test]
    fn a_blocked_keep_decision_preserves_the_hidden_locator_until_retry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let k = "24242424242424242424242424242424";
        let set = ready_to_publish(root, k, &two(b"kept one", b"kept two"), &two(b"unfinished one", b"unfinished two"));
        assert!(begin(&at, k, set).unwrap());
        let aside = at.aside(k);
        {
            let _busy_index = held_exclusively(&index_dir(root).join(k));
            let _reader = held_exclusively(&aside.join("frame_0001.jpg"));
            let choice = keep_earlier(root, &at.dest(), Some(&aside)).unwrap();
            assert_eq!(choice.still_hidden, std::slice::from_ref(&aside));
            assert!(keep_marker(&at, k).is_file(), "the fallback mark kept the choice while the index was busy");
            drop(_reader);
            let outcome = settle_place(&at);
            assert!(outcome.pending.is_some());
            assert!(aside.is_dir() && !at.dest().exists() && at.journal().is_file(), "leave the original locator intact until Keep evidence can be read");
            assert!(outcome.shown.is_empty());
        }
        let report = recover_all(root);
        assert_eq!(report.shown.len(), 1, "{report:?}");
        assert_eq!(report.shown[0].earlier, aside);
        assert!(holds(&report.shown[0].now_at, b"kept one", b"kept two"));
        assert!(recover_all(root).shown.is_empty());
    }

    /// Both tenth reviews (P2): recovery with a readable note put a set the
    /// owner chose to keep back into the results folder without saying so,
    /// so the screen kept naming its hidden folder. It now says where it went,
    /// also when what follows has to wait (here another set beside it can't
    /// be indexed yet, so the note stays).
    #[cfg(windows)]
    #[test]
    fn a_kept_set_recovery_puts_back_is_reported_where_it_went() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let (k, x) = ("5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e", "5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f");
        // Stopped between the renames: the earlier set aside, the results
        // folder missing; the owner chose to keep that set. Another hidden
        // set beside it whose record can't be written yet.
        let set = write_set(&at.staged(k), &two(b"never published", b"either"));
        fs::remove_dir_all(at.staged(k)).unwrap();
        write_set(&at.aside(k), &two(b"KEPT ONE", b"KEPT TWO"));
        let journal = serde_json::to_vec(&Journal { v: JOURNAL_VERSION, unique: k.into(), had_old: true, files: Vec::new(), set }).unwrap();
        fs::write(at.journal(), journal).unwrap();
        put_index(root, k, &IndexRecord { parts: at.parts.clone(), done: false, keep: true }).unwrap();
        write_set(&at.aside(x), &two(b"X ONE", b"X TWO"));
        fs::create_dir(index_dir(root).join(x)).unwrap();
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &k[..8]));
        assert!(holds(&visible, b"KEPT ONE", b"KEPT TWO"));
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: at.aside(k), now_at: visible }], "{report:?}");
        assert!(at.journal().is_file(), "what follows waits");
    }

    /// Both tenth reviews (P2): a fetch settles what earlier attempts left at
    /// its place before it publishes, and threw away where kept sets went.
    /// The next recovery report now says it.
    #[test]
    fn where_a_fetch_moved_a_kept_set_is_in_the_next_report() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        // An earlier attempt's set the owner chose to keep, still hidden (a
        // file in it was open at the last check), beside the results.
        let k = "6a6a6a6a6a6a6a6a6a6a6a6a6a6a6a6a";
        write_set(&at.aside(k), &two(b"KEPT ONE", b"KEPT TWO"));
        write_set(&at.dest(), &two(b"current one", b"current two"));
        put_index(root, k, &IndexRecord { parts: at.parts.clone(), done: true, keep: true }).unwrap();
        let outputs = [output("frame_0001.jpg", b"new one"), output("frame_0002.jpg", b"new two")];
        fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut |file, staging, _| {
            fs::write(staging.join(file), if file == "frame_0001.jpg" { &b"new one"[..] } else { &b"new two"[..] }).unwrap();
            Ok(())
        })
        .unwrap();
        let visible = at.parent.join(format!("job-1-earlier-{}", &k[..8]));
        assert!(holds(&visible, b"KEPT ONE", b"KEPT TWO") && holds(&at.dest(), b"new one", b"new two"));
        // (Before: the fetch's own recovery moved it and nobody was told.)
        let report = recover_all(root);
        assert_eq!(report.shown, [Shown { folder: at.dest(), earlier: at.aside(k), now_at: visible }]);
        assert!(recover_all(root).shown.is_empty(), "said once");
    }

    /// The RTX Bridge chat's tenth review (5): the search for notes skipped a
    /// whole folder when any index record named it. Another fetch to that
    /// folder, still running (so passed over by the indexed recovery), made
    /// the search skip the unreadable note there, call itself complete and
    /// clear its request; once that fetch was cancelled, nothing led back to
    /// a set hidden beside the note. Now the search looks at the note anyway.
    /// Cancel the overlapping fetch before it publishes, let go of the old
    /// set, check again: the set is in view.
    #[cfg(windows)]
    #[test]
    fn a_running_fetch_to_the_same_folder_never_hides_a_note_from_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = place(root);
        let a = "7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a";
        write_set(&at.aside(a), &two(b"A ONE", b"A TWO"));
        write_set(&at.dest(), &two(b"current one", b"current two"));
        fs::write(at.journal(), b"\x00 not a note anyone can read").unwrap();
        fs::write(keep_marker(&at, a), b"kept by the owner\n").unwrap();
        // The search hasn't run since (its mark is gone, as Keep leaves it).
        assert!(!index_dir(root).join(FIRST_FORMAT_SCANNED).exists());
        let frame = held_exclusively(&at.aside(a).join("frame_0001.jpg"));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let fetch = scope.spawn(move || {
                let outputs = [output("frame_0001.jpg", b"never")];
                fetch_verified("Box", &outputs, root, WHERE, &Limits::default(), None, &mut |_, _, _| {
                    started_tx.send(()).unwrap();
                    cancel_rx.recv().unwrap();
                    Err(stopped("Box"))
                })
            });
            // The other fetch is copying: its record names this folder and
            // its lock says it is running. Check again meanwhile.
            started_rx.recv().unwrap();
            let report = recover_all(root);
            assert!(report.unresolved.iter().any(|u| u.pending == Pending::UnreadableJournal && u.folder.as_deref() == Some(at.dest().as_path())), "{report:?}");
            assert!(!index_dir(root).join(FIRST_FORMAT_SCANNED).exists(), "an unreadable note keeps the search running");
            // Cancelled before it publishes.
            cancel_tx.send(()).unwrap();
            assert!(fetch.join().unwrap().is_err());
        });
        drop(frame);
        let report = recover_all(root);
        let visible = at.parent.join(format!("job-1-earlier-{}", &a[..8]));
        assert!(holds(&visible, b"A ONE", b"A TWO"), "{report:?}");
        assert!(report.shown.iter().any(|s| s.earlier == at.aside(a) && s.now_at == visible));
        assert!(holds(&at.dest(), b"current one", b"current two"));
    }
}
