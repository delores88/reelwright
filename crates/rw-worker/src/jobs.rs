//! Jobs on the helper: one folder, one receipt and one lock per request id.
//!
//! ```text
//! jobs/<id>/in/         files the app copied here before the run
//! jobs/<id>/out/        what the job leaves behind for the app to fetch
//! jobs/<id>/owner       who prepared it: the only owner that may run it
//! jobs/<id>/receipt.json   running -> finished, or interrupted
//! jobs/<id>/run.lock    held by the worker that is running the job
//! jobs/<id>/cancel      a stop asked for from another session, naming the
//!                       exact run it is for
//! jobs/.locks/<id>      the id's management lock (never inside the folder)
//! jobs/.retired/        folders a clean took out of service, being deleted
//! ```
//!
//! The run lock is what tells a job that is still running from one whose
//! worker is gone: Windows releases it when the worker's process ends,
//! however it ended. A receipt that still says "running" with nobody holding
//! the lock is an interrupted job. Its result is unknown and it is never run
//! again.
//!
//! **One management lock per id, outside the job's folder.** A folder can be
//! retired by a clean and made again by a later prepare under the same id,
//! so nothing inside it can order the steps that replace it. Every step that
//! reads a job's state and then changes it (prepare, a run's admission and
//! its last write, cancel, clean, result) holds `jobs/.locks/<id>`, which no
//! step ever deletes, for the whole of that check and change. A late or
//! repeated cancel or clean therefore acts on the folder it checked or on
//! nothing.
//!
//! **Only "not found" is absence.** A receipt, owner record or lock that
//! can't be read or probed (access denied, cut short, not JSON) is never
//! taken as missing: the step refuses with `storage` and the file is kept as
//! it is. A run starts only when Windows says the id has no receipt.

use crate::emit;
use rw_bridge::protocol::{
    Control, InputFile, Inventory, JobEvent, JobSpec, MAX_OUTPUTS, OutputFile, PROGRESS_PREFIX, Progress, Receipt,
    ReceiptState, Reply, RunningJob, WORKER_VERSION, codes, now, plain_name, receipt_matches, receipt_owned,
    request_digest, safe_file_name, valid_job_id, valid_owner,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_LOG_LINE: usize = 2000;
const HEARTBEAT: Duration = Duration::from_secs(5);
/// The largest receipt this worker reads. Every receipt it writes is far
/// smaller (`protocol::MAX_RECEIPT_LINE`).
const MAX_RECEIPT_BYTES: u64 = 1024 * 1024;
/// How long a step waits for another step on the same id to finish with its
/// management lock (those steps hold it for a check and a write, never for a
/// job's run or a long hash).
const MANAGE_WAIT: Duration = Duration::from_secs(30);
/// The folder of management locks, inside `jobs`. Its name can never be a
/// job id (`valid_job_id` wants a letter or digit first).
const LOCKS: &str = ".locks";
/// Where a clean moves a folder before deleting it.
const RETIRED: &str = ".retired";
/// The suffix of an id's retirement record in `LOCKS` (`<id>.cleaned`).
/// No id contains a dot, so it is never another id's lock.
const CLEANED: &str = ".cleaned";

fn error(code: &str) -> Reply {
    Reply::Error { code: code.into() }
}
fn job_dir(jobs: &Path, id: &str) -> Option<PathBuf> {
    valid_job_id(id).then(|| jobs.join(id))
}

/// What is stored under a job's name. Only Windows' "not found" is
/// `Missing`; anything there that can't be read whole and parsed is
/// `Unreadable` and is kept, byte for byte.
#[derive(Debug, PartialEq)]
enum Stored<T> {
    Missing,
    Unreadable,
    Read(T),
}
fn read_stored<T: serde::de::DeserializeOwned>(path: &Path, max: u64) -> Stored<T> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Stored::Missing,
        Err(_) => return Stored::Unreadable,
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => return Stored::Unreadable,
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    match fs::File::open(path).and_then(|file| file.take(max + 1).read_to_end(&mut bytes)) {
        Ok(_) if bytes.len() as u64 <= max => serde_json::from_slice(&bytes).map_or(Stored::Unreadable, Stored::Read),
        _ => Stored::Unreadable,
    }
}
fn read_receipt(dir: &Path) -> Stored<Receipt> {
    read_stored(&dir.join("receipt.json"), MAX_RECEIPT_BYTES)
}
/// The owner a job's folder was prepared for.
fn read_owner(dir: &Path) -> Stored<String> {
    read_stored(&dir.join("owner"), 1024)
}
fn write_durably(path: &Path, temporary: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut out = fs::File::create(temporary)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    fs::rename(temporary, path)
}
fn write_receipt(dir: &Path, receipt: &Receipt) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(receipt).map_err(std::io::Error::other)?;
    write_durably(&dir.join("receipt.json"), &dir.join("receipt.json.tmp"), &bytes)
}

/// What probing a job's run lock found.
enum Probe {
    /// Nobody holds it; this handle does now.
    Free(fs::File),
    /// A worker holds it: the job is running.
    Held,
    /// It couldn't be opened or probed: running or not can't be told.
    Unknown,
}
fn contended(error: &std::io::Error) -> bool {
    error.raw_os_error().is_some() && error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}
fn probe(dir: &Path) -> Probe {
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join("run.lock"))
    else {
        return Probe::Unknown;
    };
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Probe::Free(file),
        Err(error) if contended(&error) => Probe::Held,
        Err(_) => Probe::Unknown,
    }
}

/// Hold id `id`'s management lock (`jobs/.locks/<id>`), waiting up to
/// `MANAGE_WAIT` for a step on the same id to finish. The lock file is
/// never deleted, so every step on an id meets the same lock whatever has
/// happened to the job's folder. Err is the `storage` refusal (boxed: a
/// reply is large and this is the uncommon path).
fn manage(jobs: &Path, id: &str) -> Result<fs::File, Box<Reply>> {
    let dir = jobs.join(LOCKS);
    let ordinary = fs::create_dir_all(&dir).is_ok() && fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    let storage = || Box::new(error(codes::STORAGE));
    if !ordinary {
        return Err(storage());
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(id))
        .map_err(|_| storage())?;
    let began = Instant::now();
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(file),
            Err(failure) if contended(&failure) && began.elapsed() < MANAGE_WAIT => thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(storage()),
        }
    }
}

/// Clean's record that id `id` ran here and its folder was retired:
/// `jobs/.locks/<id>.cleaned`, written durably before the folder leaves the
/// namespace and never deleted (it goes with the worker). From then on the
/// id is never prepared or run again, so a Cancel or Clean that arrives late
/// for the run that was cleaned can never meet a new run of the same id,
/// owner and payload: there is none.
fn cleaned_mark(jobs: &Path, id: &str) -> PathBuf {
    jobs.join(LOCKS).join(format!("{id}{CLEANED}"))
}
/// Whether `id` was cleaned here. Err when that can't be told (`storage`).
fn was_cleaned(jobs: &Path, id: &str) -> Result<bool, ()> {
    match fs::symlink_metadata(cleaned_mark(jobs, id)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
    }
}

/// What a cancel writes, and what a run honours: the exact run it is for.
fn cancel_note(receipt: &Receipt) -> String {
    format!("{}\n{}\n{}\n{}", receipt.request_id, receipt.digest, receipt.owner, receipt.started_at)
}
/// A cancel for this run is waiting in `dir`.
fn cancel_asked(dir: &Path, receipt: &Receipt) -> bool {
    matches!(fs::symlink_metadata(dir.join("cancel")), Ok(meta) if meta.is_file() && meta.len() < 4096)
        && fs::read_to_string(dir.join("cancel")).is_ok_and(|note| note == cancel_note(receipt))
}

/// A pause point for tests between a step's checks and its change, where a
/// step without the management lock could be overtaken.
#[cfg(all(test, windows))]
fn checkpoint(step: &str) {
    tests::at_checkpoint(step);
}
#[cfg(not(all(test, windows)))]
fn checkpoint(_: &str) {}

/// Jobs whose worker is alive right now. Read only: a job whose run lock is
/// held is listed even when its receipt can't be read (then with no start
/// time), because the lock is the evidence that it runs.
pub fn running(jobs: &Path) -> Vec<RunningJob> {
    let mut found = Vec::new();
    for entry in fs::read_dir(jobs).into_iter().flatten().flatten() {
        let dir = entry.path();
        let Some(job) = dir.file_name().and_then(|n| n.to_str()).filter(|n| valid_job_id(n)) else {
            continue;
        };
        let started_at = match read_receipt(&dir) {
            Stored::Missing => continue,
            Stored::Read(receipt) if receipt.state != ReceiptState::Running => continue,
            Stored::Read(receipt) => receipt.started_at,
            Stored::Unreadable => 0,
        };
        if matches!(probe(&dir), Probe::Held) {
            found.push(RunningJob {
                job: job.to_owned(),
                started_at,
            });
        }
    }
    found.sort_by(|a, b| a.job.cmp(&b.job));
    found
}

/// Make a job's folders ready for its input files, for `owner`. A job that
/// already has a receipt (or a receipt that can't be read) is never
/// prepared again: its workspace is its record. A folder another owner
/// prepared and hasn't run is theirs: refused, and nothing in it changes, so
/// two computers that picked the same id never share one set of inputs. For
/// a job of this owner with no receipt, whatever an earlier attempt left in
/// `in` and `out` is cleared, so the job starts from exactly the files that
/// are sent now.
pub fn prepare(jobs: &Path, job: &str, owner: &str) -> Reply {
    let Some(dir) = job_dir(jobs, job) else {
        return error(codes::BAD_JOB_ID);
    };
    if owner.is_empty() || !valid_owner(owner) {
        return error(codes::BAD_REQUEST);
    }
    let _manage = match manage(jobs, job) {
        Ok(lock) => lock,
        Err(refused) => return *refused,
    };
    // An id that was cleaned here is never used again.
    match was_cleaned(jobs, job) {
        Ok(false) => {}
        Ok(true) => return error(codes::REQUEST_ID_REUSED),
        Err(()) => return error(codes::STORAGE),
    }
    if fs::create_dir_all(&dir).is_err() || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        return error(codes::STORAGE);
    }
    let _lock = match probe(&dir) {
        Probe::Free(lock) => lock,
        Probe::Held => return error(codes::ALREADY_RUNNING),
        Probe::Unknown => return error(codes::STORAGE),
    };
    match read_receipt(&dir) {
        Stored::Missing => {}
        Stored::Read(_) => return error(codes::REQUEST_ID_REUSED),
        Stored::Unreadable => return error(codes::STORAGE),
    }
    match read_owner(&dir) {
        Stored::Read(prepared) if prepared == owner => {}
        Stored::Read(_) => return error(codes::REQUEST_ID_REUSED),
        Stored::Unreadable => return error(codes::STORAGE),
        Stored::Missing => {
            let Ok(bytes) = serde_json::to_vec(owner) else { return error(codes::STORAGE) };
            if write_durably(&dir.join("owner"), &dir.join("owner.tmp"), &bytes).is_err() {
                return error(codes::STORAGE);
            }
        }
    }
    for folder in ["in", "out"] {
        let folder = dir.join(folder);
        let plain = !folder.exists() || fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if !plain {
            return error(codes::STORAGE);
        }
        if folder.exists() && fs::remove_dir_all(&folder).is_err() {
            return error(codes::STORAGE);
        }
        if fs::create_dir_all(&folder).is_err() {
            return error(codes::STORAGE);
        }
    }
    Reply::Done
}

fn sha256_file(path: &Path) -> Option<(u64, String)> {
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    let size = std::io::copy(&mut file, &mut hash).ok()?;
    Some((size, format!("{:x}", hash.finalize())))
}

/// Whether the job's `in` folder holds exactly the files the request names:
/// the same names, sizes and SHA-256, and nothing else.
fn inputs_match(dir: &Path, inputs: &[InputFile]) -> bool {
    let folder = dir.join("in");
    let mut present: Vec<String> = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    present.sort();
    let mut expected: Vec<String> = inputs.iter().map(|input| input.name.clone()).collect();
    expected.sort();
    if present != expected || inputs.iter().any(|input| !safe_file_name(&input.name)) {
        return false;
    }
    inputs.iter().all(|input| {
        let path = folder.join(&input.name);
        fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
            && sha256_file(&path).is_some_and(|(size, hash)| size == input.size && hash == input.sha256.to_ascii_lowercase())
    })
}

/// Ask the graphics driver whether process `pid` is on GPU `index`.
/// None when the driver could not be asked.
fn gpu_lists_process(index: u32, pid: u32) -> Option<bool> {
    let mut command = Command::new("nvidia-smi");
    command.args(["--query-compute-apps=pid", "--format=csv,noheader", "-i"]).arg(index.to_string());
    match rw_bridge::ssh::run_process(command, &[], Duration::from_secs(8)) {
        Ok(rw_bridge::ssh::Ran::Exited((Some(0), stdout, _))) => Some(
            String::from_utf8_lossy(&stdout)
                .lines()
                .any(|line| line.trim().parse::<u32>() == Ok(pid)),
        ),
        _ => None,
    }
}

/// Ask the job `request_id` to stop, for the request that started it: only
/// when its receipt is that exact request's (the same id, payload digest and
/// named owner) and a worker is running it right now. Checked and written
/// under the id's management lock, so the note lands in the folder of the
/// run that was checked, and it names that run (`cancel_note`): a run
/// honours only a note for itself. A job name alone, a job another computer
/// sent, one that already ended or one that never started is refused, and
/// nothing is written. A receipt or lock that can't be read is `storage`.
pub fn cancel(jobs: &Path, request_id: &str, digest: &str, owner: &str) -> Reply {
    let Some(dir) = job_dir(jobs, request_id) else {
        return error(codes::BAD_JOB_ID);
    };
    if !valid_owner(owner) {
        return error(codes::BAD_REQUEST);
    }
    let _manage = match manage(jobs, request_id) {
        Ok(lock) => lock,
        Err(refused) => return *refused,
    };
    let receipt = match read_receipt(&dir) {
        Stored::Missing => return error(codes::NOT_FOUND),
        Stored::Unreadable => return error(codes::STORAGE),
        Stored::Read(receipt) => receipt,
    };
    if !receipt_owned(&receipt, request_id, digest, owner) {
        return error(codes::REQUEST_ID_REUSED);
    }
    if receipt.state != ReceiptState::Running {
        return error(codes::NOT_RUNNING);
    }
    match probe(&dir) {
        // A "running" receipt nobody holds the lock for is an interrupted job.
        Probe::Free(free) => {
            drop(free);
            error(codes::NOT_RUNNING)
        }
        Probe::Unknown => error(codes::STORAGE),
        Probe::Held => {
            checkpoint("cancel");
            match write_durably(&dir.join("cancel"), &dir.join("cancel.tmp"), cancel_note(&receipt).as_bytes()) {
                Ok(()) => Reply::Done,
                Err(_) => error(codes::STORAGE),
            }
        }
    }
}

/// Delete the job `request_id`'s folder, for the request that ran it: only
/// when its receipt is that exact request's (id, digest and named owner),
/// says finished, and no worker holds the job. All of that is checked under
/// the id's management lock, and the folder is then **retired** under that
/// same lock: moved in one step out of the jobs namespace (`jobs/.retired`),
/// so the id is free and nothing later can find it under that name. Only
/// then, with the lock released, is the retired folder deleted. A folder
/// with no receipt (prepared, never run) is nobody's to claim, and an
/// interrupted job's folder is its only evidence: both are kept. A folder
/// that is already gone is fine. Anything that can't be read or probed is
/// `storage`, with nothing changed.
pub fn clean(jobs: &Path, request_id: &str, digest: &str, owner: &str) -> Reply {
    let Some(dir) = job_dir(jobs, request_id) else {
        return error(codes::BAD_JOB_ID);
    };
    if !valid_owner(owner) {
        return error(codes::BAD_REQUEST);
    }
    let manage_lock = match manage(jobs, request_id) {
        Ok(lock) => lock,
        Err(refused) => return *refused,
    };
    let meta = match fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Reply::Done,
        Err(_) => return error(codes::STORAGE),
    };
    // Only a real folder directly under jobs/ is ever removed.
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return error(codes::STORAGE);
    }
    let run_lock = match probe(&dir) {
        Probe::Free(lock) => lock,
        Probe::Held => return error(codes::ALREADY_RUNNING),
        Probe::Unknown => return error(codes::STORAGE),
    };
    let receipt = match read_receipt(&dir) {
        Stored::Missing => return error(codes::NOT_FOUND),
        Stored::Unreadable => return error(codes::STORAGE),
        Stored::Read(receipt) => receipt,
    };
    if !receipt_owned(&receipt, request_id, digest, owner) {
        return error(codes::REQUEST_ID_REUSED);
    }
    if receipt.state != ReceiptState::Finished {
        return error(codes::NOT_FINISHED);
    }
    checkpoint("clean");
    // Windows won't move a folder with a file open in it, this lock
    // included. No worker can take it meanwhile: a run takes this id's
    // management lock first, and it is held here.
    drop(run_lock);
    let retired = jobs.join(RETIRED);
    let _ = fs::create_dir(&retired);
    if !fs::symlink_metadata(&retired).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        return error(codes::STORAGE);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_of_service = retired.join(format!("{request_id}-{}-{stamp}", std::process::id()));
    // The id is retired for good before its folder leaves: written durably
    // under the lock, so no later prepare or run can reuse it.
    let mark = cleaned_mark(jobs, request_id);
    if write_durably(&mark, &jobs.join(LOCKS).join(format!("{request_id}{CLEANED}.tmp")), b"").is_err() {
        return error(codes::STORAGE);
    }
    if fs::rename(&dir, &out_of_service).is_err() {
        // Something in it is open: nothing moved, nothing deleted.
        return error(codes::STORAGE);
    }
    drop(manage_lock);
    // Out of service already; what can't be deleted now is retried by the
    // next clean.
    for leftover in fs::read_dir(&retired).into_iter().flatten().flatten() {
        let path = leftover.path();
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
            let _ = fs::remove_dir_all(&path);
        }
    }
    Reply::Done
}

/// The receipt of an earlier request. A "running" receipt nobody holds the
/// lock for becomes "interrupted" here, and stays that way. A receipt that
/// can't be read, or a lock that can't be probed, is `storage`, never "no
/// record": something is there.
pub fn result(jobs: &Path, request_id: &str) -> Reply {
    let Some(dir) = job_dir(jobs, request_id) else {
        return error(codes::BAD_JOB_ID);
    };
    let _manage = match manage(jobs, request_id) {
        Ok(lock) => lock,
        Err(refused) => return *refused,
    };
    let mut receipt = match read_receipt(&dir) {
        Stored::Missing => return error(codes::NOT_FOUND),
        Stored::Unreadable => return error(codes::STORAGE),
        Stored::Read(receipt) => receipt,
    };
    if receipt.state == ReceiptState::Running {
        match probe(&dir) {
            Probe::Held => {}
            Probe::Unknown => return error(codes::STORAGE),
            Probe::Free(_free) => {
                receipt.state = ReceiptState::Interrupted;
                let _ = write_receipt(&dir, &receipt);
            }
        }
    }
    Reply::Receipt { receipt }
}

/// Write one of a job's output files to stdout as raw bytes, and nothing
/// else. Only an ordinary file, plainly named, in that job's `out` folder,
/// no larger than the caller's limit. Anything else writes nothing and fails.
pub fn read(jobs: &Path, job: &str, name: &str, max_bytes: u64) -> i32 {
    let Some(dir) = job_dir(jobs, job) else { return 3 };
    if !safe_file_name(name) {
        return 3;
    }
    let path = dir.join("out").join(name);
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= max_bytes) {
        return 3;
    }
    let Ok(file) = fs::File::open(&path) else { return 3 };
    let mut out = std::io::stdout().lock();
    match std::io::copy(&mut file.take(max_bytes), &mut out).and_then(|_| out.flush()) {
        Ok(()) => 0,
        Err(_) => 3,
    }
}

/// The files a job left in `out`, with what the app needs to check them,
/// and how many entries are not offered back (folders, links, names
/// Reelwright won't create). All or nothing: an entry that can't be listed,
/// a file that can't be read to its end, or more than `MAX_OUTPUTS` files
/// is a typed failure with no list at all, never a shorter list.
fn outputs(out: &Path) -> Result<(Vec<OutputFile>, u32), Inventory> {
    let mut names = Vec::new();
    let mut skipped = 0u32;
    for entry in fs::read_dir(out).map_err(|_| Inventory::Unlistable)? {
        let entry = entry.map_err(|_| Inventory::Unlistable)?;
        let kind = entry.file_type().map_err(|_| Inventory::Unlistable)?;
        match entry.file_name().into_string() {
            Ok(name) if kind.is_file() && plain_name(&name) && safe_file_name(&name) => {
                names.push(name);
                if names.len() > MAX_OUTPUTS {
                    return Err(Inventory::TooMany);
                }
            }
            _ => skipped = skipped.saturating_add(1),
        }
    }
    names.sort();
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let (size, sha256) = sha256_file(&out.join(&name)).ok_or(Inventory::Unreadable)?;
        files.push(OutputFile { name, size, sha256 });
    }
    Ok((files, skipped))
}

/// One line of a job's output, at most `MAX_LOG_LINE` bytes of it. The rest
/// of a longer line is read and dropped, so a job cannot make the worker
/// buffer without bound.
fn next_line(reader: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_LOG_LINE as u64 + 1)
        .read_until(b'\n', &mut line)
        .ok()?;
    if read == 0 {
        return None;
    }
    if line.last() != Some(&b'\n') && line.len() > MAX_LOG_LINE {
        let mut rest = Vec::new();
        loop {
            rest.clear();
            match reader.by_ref().take(64 * 1024).read_until(b'\n', &mut rest) {
                Ok(0) | Err(_) => break,
                Ok(_) if rest.last() == Some(&b'\n') => break,
                Ok(_) => {}
            }
        }
        line.truncate(MAX_LOG_LINE);
    }
    Some(String::from_utf8_lossy(&line).trim_end().to_owned())
}

/// The job's whole process tree, so stopping the job stops what it started
/// and nothing else. If this worker dies, Windows ends the tree with it.
#[cfg(windows)]
mod tree {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        TerminateJobObject,
    };

    pub struct Tree(HANDLE);
    impl Tree {
        pub fn attach(child: &std::process::Child) -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if AssignProcessToJobObject(job, HANDLE(child.as_raw_handle() as _)).is_err() {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }
        pub fn kill(&self) {
            unsafe {
                let _ = TerminateJobObject(self.0, 1);
            }
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}
#[cfg(not(windows))]
mod tree {
    pub struct Tree;
    impl Tree {
        pub fn attach(_: &std::process::Child) -> Option<Self> {
            None
        }
        pub fn kill(&self) {}
    }
}

/// What can stop a running job from outside.
#[derive(Clone, Default)]
pub struct Signals {
    /// The app asked for a cancel on this session's stdin.
    pub cancel: Arc<AtomicBool>,
    /// The session that started the job is gone.
    pub session_gone: Arc<AtomicBool>,
}

fn expand(text: &str, dir: &Path) -> String {
    let path = |sub: &str| dir.join(sub).to_string_lossy().into_owned();
    text.replace("{in}", &path("in"))
        .replace("{out}", &path("out"))
        .replace("{job}", &dir.to_string_lossy())
}

/// `run`, wired to this process's stdin and stdout.
pub fn run(jobs: &Path, request_id: &str, digest: &str, owner: &str, spec: &JobSpec, inputs: &[InputFile], gpu_index: Option<u32>) -> i32 {
    let signals = Signals::default();
    let watcher = signals.clone();
    thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.lock().take(4096).read_line(&mut line) {
                Ok(0) | Err(_) => {
                    watcher.session_gone.store(true, Ordering::Release);
                    break;
                }
                Ok(_) => {
                    if let Ok(Control::Cancel) = serde_json::from_str(line.trim()) {
                        watcher.cancel.store(true, Ordering::Release);
                    }
                }
            }
        }
    });
    run_with(jobs, request_id, digest, owner, spec, inputs, gpu_index, &signals, &mut |event| emit(event))
}

/// Run one job. `sink` receives every event and returns false when the
/// session can no longer be written to. Returns the worker's exit code.
/// `owner` is recorded in the receipt: a later request under this id from
/// another owner is refused, and only this owner can cancel or clean it.
#[allow(clippy::too_many_arguments)]
pub fn run_with(
    jobs: &Path,
    request_id: &str,
    digest: &str,
    owner: &str,
    spec: &JobSpec,
    inputs: &[InputFile],
    gpu_index: Option<u32>,
    signals: &Signals,
    sink: &mut dyn FnMut(&JobEvent) -> bool,
) -> i32 {
    let mut refuse = |code: &str| {
        sink(&JobEvent::Error { code: code.into() });
        3
    };
    let Some(dir) = job_dir(jobs, request_id) else {
        return refuse(codes::BAD_JOB_ID);
    };
    if !valid_owner(owner) {
        return refuse(codes::BAD_REQUEST);
    }
    if request_digest(spec, inputs) != digest {
        return refuse(codes::DIGEST_MISMATCH);
    }
    // Admission, under the id's management lock: no prepare, clean or
    // cancel of this id can act between the checks below and the decision.
    let admitting = match manage(jobs, request_id) {
        Ok(lock) => lock,
        Err(_) => return refuse(codes::STORAGE),
    };
    // A cleaned id is never run again. (Its folder is normally gone; one a
    // clean couldn't move yet still answers with its receipt below.)
    let cleaned = match was_cleaned(jobs, request_id) {
        Ok(cleaned) => cleaned,
        Err(()) => return refuse(codes::STORAGE),
    };
    if cleaned && fs::symlink_metadata(&dir).is_err() {
        return refuse(codes::REQUEST_ID_REUSED);
    }
    if fs::create_dir_all(dir.join("in")).and_then(|_| fs::create_dir_all(dir.join("out"))).is_err() {
        return refuse(codes::STORAGE);
    }
    // Held for the whole run: the evidence, for every later step, that this
    // job is running.
    let _lock = match probe(&dir) {
        Probe::Free(lock) => lock,
        Probe::Held => return refuse(codes::ALREADY_RUNNING),
        Probe::Unknown => return refuse(codes::STORAGE),
    };
    match read_receipt(&dir) {
        Stored::Missing if cleaned => return refuse(codes::REQUEST_ID_REUSED),
        // Windows says there is no receipt: the id has not run here.
        Stored::Missing => {}
        // Something is there that can't be read: it may be the record of a
        // run. Nothing runs, and it is kept byte for byte.
        Stored::Unreadable => return refuse(codes::STORAGE),
        Stored::Read(mut earlier) => {
            // Another payload, or another owner's request, under this id.
            if !receipt_matches(&earlier, request_id, digest, owner) {
                return refuse(codes::REQUEST_ID_REUSED);
            }
            return match earlier.state {
                ReceiptState::Finished => {
                    // The same request again: the original result, not a second run.
                    sink(&JobEvent::Finished {
                        receipt: earlier,
                        replayed: true,
                    });
                    0
                }
                ReceiptState::Running | ReceiptState::Interrupted => {
                    // This worker holds the lock, so the one that started the
                    // job is gone and left no result.
                    earlier.state = ReceiptState::Interrupted;
                    let _ = write_receipt(&dir, &earlier);
                    refuse(codes::INTERRUPTED)
                }
            };
        }
    }
    // Only the owner the folder was prepared for runs in it: another
    // computer that picked the same id never runs on these inputs.
    match read_owner(&dir) {
        Stored::Read(prepared) if !owner.is_empty() && prepared == owner => {}
        Stored::Read(_) => return refuse(codes::REQUEST_ID_REUSED),
        Stored::Missing => return refuse(codes::INPUT_MISMATCH),
        Stored::Unreadable => return refuse(codes::STORAGE),
    }
    // Hashing the inputs can take a while: the management lock is let go
    // meanwhile. The run lock is kept, so no prepare can clear the folder,
    // and with no receipt nothing can clean or cancel it.
    drop(admitting);
    // The files in `in` must be exactly the ones the request was made for.
    // A scene swapped after the request was formed runs nothing.
    let plan = if spec.program == rw_bridge::protocol::render_plan::PROGRAM {
        match crate::render_plan::Admitted::open(&crate::worker_dir(), &dir, spec, inputs) {
            Ok(plan) => Some(plan),
            Err(code) => return refuse(code),
        }
    } else {
        if !inputs_match(&dir, inputs) {
            return refuse(codes::INPUT_MISMATCH);
        }
        if !Path::new(&spec.program).is_file() {
            return refuse(codes::PROGRAM_MISSING);
        }
        None
    };
    let starting = match manage(jobs, request_id) {
        Ok(lock) => lock,
        Err(_) => return refuse(codes::STORAGE),
    };
    if read_receipt(&dir) != Stored::Missing {
        return refuse(codes::STORAGE);
    }
    let mut receipt = Receipt {
        request_id: request_id.to_owned(),
        digest: digest.to_owned(),
        state: ReceiptState::Running,
        started_at: now(),
        exit_code: None,
        cancelled: false,
        timed_out: false,
        elapsed_s: 0.0,
        outputs: Vec::new(),
        gpu_index,
        gpu_process_seen: None,
        inventory: Inventory::Unproven,
        outputs_skipped: 0,
        owner: owner.to_owned(),
    };
    let _ = fs::remove_file(dir.join("cancel"));
    if write_receipt(&dir, &receipt).is_err() {
        return refuse(codes::STORAGE);
    }

    // The program is started directly with an argument array: no shell reads
    // any of this.
    let mut command = if let Some(plan) = &plan {
        plan.command()
    } else {
        let mut command = Command::new(&spec.program);
        command.args(spec.args.iter().map(|arg| expand(arg, &dir)))
            .current_dir(spec.cwd.as_ref().map(|cwd| PathBuf::from(expand(cwd, &dir))).unwrap_or_else(|| dir.clone()))
            .envs(spec.env.iter().map(|(key, value)| (key, expand(value, &dir))));
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = gpu_index {
        // CUDA shows the job one GPU: the one it was given a slot on (an
        // instruction CUDA and OptiX honour, not an operating-system limit;
        // the driver check below is separate evidence). PCI order
        // makes the number mean what `nvidia-smi` means by it.
        command
            .env("CUDA_DEVICE_ORDER", "PCI_BUS_ID")
            .env("CUDA_VISIBLE_DEVICES", index.to_string());
    }
    rw_bridge::ssh::quiet(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            // Nothing ran, so the id is not used up. Still under the
            // management lock: no cancel ever saw this "running" receipt.
            let _ = fs::remove_file(dir.join("receipt.json"));
            return refuse(codes::START_FAILED);
        }
    };
    // From here a cancel can find the run: started, and recorded as running.
    drop(starting);
    let tree = tree::Tree::attach(&child);
    let started = Instant::now();
    let mut session_ok = sink(&JobEvent::Started {
        request_id: request_id.to_owned(),
        pid: child.id(),
        worker: WORKER_VERSION.to_owned(),
    });

    let (lines, incoming) = mpsc::channel::<(&'static str, String)>();
    for (stream, pipe) in [
        ("stdout", child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>)),
        ("stderr", child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)),
    ] {
        let Some(pipe) = pipe else { continue };
        let lines = lines.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            while let Some(line) = next_line(&mut reader) {
                if lines.send((stream, line)).is_err() {
                    break;
                }
            }
        });
    }
    drop(lines);

    // While the job runs, ask the driver now and then whether the job's
    // process is on its GPU: evidence from outside the job itself.
    let sampling = Arc::new(AtomicBool::new(true));
    let seen = Arc::new(std::sync::Mutex::new(None::<bool>));
    if let Some(index) = gpu_index {
        let (sampling, seen, pid) = (sampling.clone(), seen.clone(), child.id());
        thread::spawn(move || {
            while sampling.load(Ordering::Acquire) {
                if let Some(listed) = gpu_lists_process(index, pid) {
                    let mut seen = seen.lock().unwrap();
                    *seen = Some(seen.unwrap_or(false) || listed);
                    if listed {
                        break;
                    }
                }
                for _ in 0..15 {
                    if !sampling.load(Ordering::Acquire) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }

    let mut stopped = false;
    let mut exited: Option<(Option<i32>, Instant)> = None;
    let mut pipes_closed = false;
    let mut last_event = Instant::now();
    loop {
        match incoming.recv_timeout(Duration::from_millis(150)) {
            Ok((stream, line)) => {
                let elapsed_s = started.elapsed().as_secs_f64();
                let event = match line
                    .strip_prefix(PROGRESS_PREFIX)
                    .and_then(|body| serde_json::from_str::<Progress>(body).ok())
                {
                    Some(progress) => JobEvent::Progress { progress, elapsed_s },
                    None => JobEvent::Log {
                        stream: stream.into(),
                        line,
                    },
                };
                session_ok &= sink(&event);
                last_event = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                pipes_closed = true;
                thread::sleep(Duration::from_millis(50));
            }
        }
        if !stopped && exited.is_none() {
            let asked = signals.cancel.load(Ordering::Acquire) || cancel_asked(&dir, &receipt);
            let gone = !session_ok || signals.session_gone.load(Ordering::Acquire);
            let late = spec.timeout_s.is_some_and(|limit| started.elapsed().as_secs() >= limit);
            if asked || gone || late {
                receipt.cancelled = asked || gone;
                receipt.timed_out = late && !receipt.cancelled;
                match &tree {
                    Some(tree) => tree.kill(),
                    None => {
                        let _ = child.kill();
                    }
                }
                stopped = true;
            }
        }
        if exited.is_none() {
            if let Ok(Some(status)) = child.try_wait() {
                exited = Some((status.code(), Instant::now()));
            }
        }
        // Once the program has ended, wait for its output to drain, but not
        // forever: something it started may still hold a pipe open.
        if let Some((_, at)) = exited {
            if pipes_closed || at.elapsed() > Duration::from_secs(2) {
                break;
            }
        }
        if last_event.elapsed() >= HEARTBEAT {
            session_ok &= sink(&JobEvent::Heartbeat {
                elapsed_s: started.elapsed().as_secs_f64(),
            });
            last_event = Instant::now();
        }
    }
    sampling.store(false, Ordering::Release);
    receipt.gpu_process_seen = *seen.lock().unwrap();
    receipt.state = ReceiptState::Finished;
    receipt.exit_code = exited.and_then(|(code, _)| code);
    receipt.elapsed_s = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    // The list is whole or absent, and the receipt says which.
    match outputs(&dir.join("out")) {
        Ok((files, skipped)) => {
            receipt.inventory = Inventory::Complete;
            receipt.outputs = files;
            receipt.outputs_skipped = skipped;
        }
        Err(why) => receipt.inventory = why,
    }
    // The last write, under the management lock, so no cancel can land a
    // note between "finished" and the note's removal. (If the lock can't be
    // had, the receipt is written anyway: this worker still holds the run
    // lock, and a note naming this run is harmless once it has ended.)
    let ending = manage(jobs, request_id);
    let _ = fs::remove_file(dir.join("cancel"));
    let saved = write_receipt(&dir, &receipt).is_ok();
    drop(ending);
    sink(&JobEvent::Finished {
        receipt,
        replayed: false,
    });
    if saved { 0 } else { 3 }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A step's name, and what to run on this thread when it gets there.
    type Hook = Option<(&'static str, Box<dyn FnOnce()>)>;
    thread_local! {
        /// Run on this thread when a step reaches `checkpoint` with this name.
        static AT: std::cell::RefCell<Hook> = const { std::cell::RefCell::new(None) };
    }
    pub(super) fn at_checkpoint(step: &str) {
        let hook = AT.with(|at| {
            let mut at = at.borrow_mut();
            match at.take() {
                Some((name, hook)) if name == step => Some(hook),
                other => {
                    *at = other;
                    None
                }
            }
        });
        if let Some(hook) = hook {
            hook();
        }
    }
    fn when(step: &'static str, hook: impl FnOnce() + 'static) {
        AT.with(|at| *at.borrow_mut() = Some((step, Box::new(hook))));
    }

    fn cmd() -> String {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        format!("{root}\\System32\\cmd.exe")
    }
    /// A job that runs `script` (a .cmd file placed in its `in` folder).
    fn job(jobs: &Path, id: &str, script: &str, timeout_s: Option<u64>) -> JobSpec {
        assert_eq!(prepare(jobs, id, OWNER), Reply::Done);
        fs::write(jobs.join(id).join("in").join("job.cmd"), script).unwrap();
        JobSpec {
            program: cmd(),
            args: vec!["/d".into(), "/c".into(), "{in}\\job.cmd".into()],
            cwd: None,
            env: BTreeMap::from([("RW_OUT".to_string(), "{out}".to_string())]),
            timeout_s,
        }
    }
    /// The manifest of what is in the job's `in` folder right now.
    fn manifest(jobs: &Path, id: &str) -> Vec<InputFile> {
        let mut inputs: Vec<InputFile> = fs::read_dir(jobs.join(id).join("in"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let (size, sha256) = sha256_file(&entry.path()).unwrap();
                InputFile {
                    name: entry.file_name().into_string().unwrap(),
                    size,
                    sha256,
                }
            })
            .collect();
        inputs.sort();
        inputs
    }
    fn go(jobs: &Path, id: &str, spec: &JobSpec, signals: &Signals) -> (i32, Vec<JobEvent>) {
        let inputs = manifest(jobs, id);
        go_with(jobs, id, spec, &inputs, signals)
    }
    /// The computer that sends the jobs in these tests, and another one.
    const OWNER: &str = "enrollment-a";
    const OTHER: &str = "enrollment-b";
    fn go_with(jobs: &Path, id: &str, spec: &JobSpec, inputs: &[InputFile], signals: &Signals) -> (i32, Vec<JobEvent>) {
        go_as(jobs, id, OWNER, spec, inputs, signals)
    }
    fn go_as(jobs: &Path, id: &str, owner: &str, spec: &JobSpec, inputs: &[InputFile], signals: &Signals) -> (i32, Vec<JobEvent>) {
        let mut events = Vec::new();
        let code = run_with(jobs, id, &request_digest(spec, inputs), owner, spec, inputs, None, signals, &mut |event| {
            events.push(event.clone());
            true
        });
        (code, events)
    }
    fn finished(events: &[JobEvent]) -> (Receipt, bool) {
        match events.last() {
            Some(JobEvent::Finished { receipt, replayed }) => (receipt.clone(), *replayed),
            other => panic!("expected a finished event, got {other:?}"),
        }
    }
    const SCRIPT: &str = "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":2}\r\necho plain line\r\necho warn 1>&2\r\necho RW_PROGRESS {\"frame\":2,\"total\":2}\r\necho ran>> \"%~dp0..\\count.txt\"\r\necho frame> \"%RW_OUT%\\frame_0001.txt\"\r\necho hidden> \"%RW_OUT%\\.hidden\"\r\nexit /b 3\r\n";

    #[test]
    fn a_job_streams_progress_and_leaves_a_receipt_with_its_outputs() {
        let jobs = tempfile::tempdir().unwrap();
        let spec = job(jobs.path(), "render-1", SCRIPT, None);
        let (code, events) = go(jobs.path(), "render-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        assert!(matches!(&events[0], JobEvent::Started { request_id, worker, .. } if request_id == "render-1" && worker == WORKER_VERSION));
        let frames: Vec<(Option<u32>, Option<u32>)> = events
            .iter()
            .filter_map(|e| match e {
                JobEvent::Progress { progress, .. } => Some((progress.frame, progress.total)),
                _ => None,
            })
            .collect();
        assert_eq!(frames, [(Some(1), Some(2)), (Some(2), Some(2))]);
        assert!(events.iter().any(|e| matches!(e, JobEvent::Log { stream, line } if stream == "stdout" && line == "plain line")));
        assert!(events.iter().any(|e| matches!(e, JobEvent::Log { stream, line } if stream == "stderr" && line.trim() == "warn")));
        let (receipt, replayed) = finished(&events);
        assert!(!replayed);
        // The program's own exit code is reported; it is not the worker's.
        assert_eq!((receipt.state, receipt.exit_code, receipt.cancelled, receipt.timed_out), (ReceiptState::Finished, Some(3), false, false));
        // Only plainly named files in `out` are offered back; the rest are
        // counted, and the list is whole.
        assert_eq!((receipt.inventory, receipt.outputs_skipped, receipt.owner.as_str()), (Inventory::Complete, 1, OWNER));
        assert_eq!(receipt.outputs.len(), 1);
        assert_eq!(receipt.outputs[0].name, "frame_0001.txt");
        let bytes = fs::read(jobs.path().join("render-1/out/frame_0001.txt")).unwrap();
        assert_eq!(receipt.outputs[0].size, bytes.len() as u64);
        assert_eq!(receipt.outputs[0].sha256, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(result(jobs.path(), "render-1"), Reply::Receipt { receipt: receipt.clone() });
        assert!(running(jobs.path()).is_empty());

        // The identical request again returns the original receipt and runs
        // nothing: the script's counter still has one line.
        let (code, events) = go(jobs.path(), "render-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        assert_eq!(events.len(), 1);
        let digest = receipt.digest.clone();
        assert_eq!(finished(&events), (receipt, true));
        assert_eq!(fs::read_to_string(jobs.path().join("render-1/count.txt")).unwrap().lines().count(), 1);

        // A different payload under the used id is refused, and so is a
        // digest that does not match its payload.
        let mut changed = spec.clone();
        changed.args.push("extra".into());
        let (code, events) = go(jobs.path(), "render-1", &changed, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::REQUEST_ID_REUSED.into() }]));
        let mut events = Vec::new();
        let code = run_with(jobs.path(), "render-2", "0000", OWNER, &spec, &[], None, &Signals::default(), &mut |e| {
            events.push(e.clone());
            true
        });
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::DIGEST_MISMATCH.into() }]));

        // Cleaning removes the folder; cleaning again is fine.
        assert_eq!(clean(jobs.path(), "render-1", &digest, OWNER), Reply::Done);
        assert!(!jobs.path().join("render-1").exists());
        assert_eq!(clean(jobs.path(), "render-1", &digest, OWNER), Reply::Done);
        assert_eq!(result(jobs.path(), "render-1"), error(codes::NOT_FOUND));
    }

    const WAIT: &str = "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":9}\r\nping -n 60 127.0.0.1 >nul\r\necho survived> \"%RW_OUT%\\survived.txt\"\r\n";

    #[test]
    fn a_cancel_a_lost_session_and_a_time_limit_each_stop_the_whole_job() {
        let jobs = tempfile::tempdir().unwrap();
        for (id, how) in [("stop-cancel", "cancel"), ("stop-file", "file"), ("stop-gone", "gone"), ("stop-late", "late")] {
            let spec = job(jobs.path(), id, WAIT, (how == "late").then_some(1));
            let signals = Signals::default();
            let flags = signals.clone();
            let dir = jobs.path().to_path_buf();
            let digest = request_digest(&spec, &manifest(jobs.path(), id));
            let trigger = thread::spawn(move || {
                thread::sleep(Duration::from_millis(700));
                match how {
                    "cancel" => flags.cancel.store(true, Ordering::Release),
                    "gone" => flags.session_gone.store(true, Ordering::Release),
                    "file" => assert_eq!(cancel(&dir, id, &digest, OWNER), Reply::Done),
                    _ => {}
                }
            });
            let began = Instant::now();
            let (code, events) = go(jobs.path(), id, &spec, &signals);
            trigger.join().unwrap();
            assert_eq!(code, 0, "{how}");
            assert!(began.elapsed() < Duration::from_secs(20), "{how}: the 60 s wait was cut short");
            let (receipt, _) = finished(&events);
            assert_eq!(receipt.state, ReceiptState::Finished, "{how}");
            assert_eq!((receipt.cancelled, receipt.timed_out), (how != "late", how == "late"), "{how}");
            // The tree was ended before the script's last line could run.
            assert!(receipt.outputs.is_empty(), "{how}: {:?}", receipt.outputs);
            assert!(!jobs.path().join(id).join("cancel").exists(), "{how}");
        }
    }

    #[test]
    fn a_job_whose_worker_vanished_is_interrupted_and_never_run_again() {
        let jobs = tempfile::tempdir().unwrap();
        let spec = job(jobs.path(), "lost-1", SCRIPT, None);
        // What a worker leaves when it is killed mid-run: a "running"
        // receipt and no lock holder.
        let left = Receipt {
            request_id: "lost-1".into(),
            digest: request_digest(&spec, &manifest(jobs.path(), "lost-1")),
            state: ReceiptState::Running,
            started_at: now(),
            exit_code: None,
            cancelled: false,
            timed_out: false,
            elapsed_s: 0.0,
            outputs: Vec::new(),
            gpu_index: None,
            gpu_process_seen: None,
            inventory: Inventory::Unproven,
            outputs_skipped: 0,
            owner: OWNER.into(),
        };
        write_receipt(&jobs.path().join("lost-1"), &left).unwrap();
        let (code, events) = go(jobs.path(), "lost-1", &spec, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::INTERRUPTED.into() }]));
        assert!(!jobs.path().join("lost-1/count.txt").exists(), "nothing ran");
        match result(jobs.path(), "lost-1") {
            Reply::Receipt { receipt } => assert_eq!(receipt.state, ReceiptState::Interrupted),
            other => panic!("{other:?}"),
        }
        // Asking again changes nothing and still runs nothing.
        let (code, _) = go(jobs.path(), "lost-1", &spec, &Signals::default());
        assert_eq!(code, 3);
        // It is not running, so there is nothing to cancel.
        assert_eq!(cancel(jobs.path(), "lost-1", &left.digest, OWNER), error(codes::NOT_RUNNING));
        assert!(!jobs.path().join("lost-1/cancel").exists());

        // While a worker does hold the lock, the job is running: it shows in
        // status, a second run is refused, and it cannot be cleaned away.
        let spec = job(jobs.path(), "live-1", SCRIPT, None);
        let mut running_receipt = left.clone();
        running_receipt.request_id = "live-1".into();
        running_receipt.digest = request_digest(&spec, &manifest(jobs.path(), "live-1"));
        write_receipt(&jobs.path().join("live-1"), &running_receipt).unwrap();
        let Probe::Free(held) = probe(&jobs.path().join("live-1")) else { panic!("free") };
        assert_eq!(running(jobs.path()).iter().map(|j| j.job.as_str()).collect::<Vec<_>>(), ["live-1"]);
        let (code, events) = go(jobs.path(), "live-1", &spec, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::ALREADY_RUNNING.into() }]));
        assert_eq!(clean(jobs.path(), "live-1", &running_receipt.digest, OWNER), error(codes::ALREADY_RUNNING));
        match result(jobs.path(), "live-1") {
            Reply::Receipt { receipt } => assert_eq!(receipt.state, ReceiptState::Running),
            other => panic!("{other:?}"),
        }
        drop(held);
    }

    #[test]
    fn a_scene_changed_after_the_request_was_made_runs_nothing() {
        let jobs = tempfile::tempdir().unwrap();
        let spec = job(jobs.path(), "swap-1", SCRIPT, None);
        let requested = manifest(jobs.path(), "swap-1");
        let script = jobs.path().join("swap-1/in/job.cmd");
        // The file is replaced by one of the same length after the request
        // (and its digest) was formed. The arguments are unchanged.
        let mut edited = fs::read(&script).unwrap();
        let last = edited.len() - 3;
        edited[last] = b'9';
        fs::write(&script, &edited).unwrap();
        let (code, events) = go_with(jobs.path(), "swap-1", &spec, &requested, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::INPUT_MISMATCH.into() }]));
        assert!(!jobs.path().join("swap-1/count.txt").exists(), "nothing ran");
        assert_eq!(result(jobs.path(), "swap-1"), error(codes::NOT_FOUND), "and the id is not used up");
        // An extra file beside the named inputs is a mismatch too, and so is
        // a missing one.
        fs::write(&script, SCRIPT).unwrap();
        fs::write(jobs.path().join("swap-1/in/extra.py"), "x").unwrap();
        let (code, _) = go_with(jobs.path(), "swap-1", &spec, &requested, &Signals::default());
        assert_eq!(code, 3);
        fs::remove_file(jobs.path().join("swap-1/in/extra.py")).unwrap();
        let (code, _) = go_with(jobs.path(), "swap-1", &spec, &[], &Signals::default());
        assert_eq!(code, 3, "a request that names no inputs does not match a folder that has one");
        // With the folder as the request names it, the job runs.
        let (code, events) = go_with(jobs.path(), "swap-1", &spec, &requested, &Signals::default());
        assert_eq!(code, 0);
        assert_eq!(finished(&events).0.exit_code, Some(3));

        // Once a job has a receipt, its workspace cannot be prepared again:
        // an earlier job's inputs and outputs are never overwritten.
        assert_eq!(prepare(jobs.path(), "swap-1", OWNER), error(codes::REQUEST_ID_REUSED));
        assert!(jobs.path().join("swap-1/out/frame_0001.txt").exists());
        // A job with no receipt is prepared clean: leftovers are cleared.
        assert_eq!(prepare(jobs.path(), "fresh-1", OWNER), Reply::Done);
        fs::write(jobs.path().join("fresh-1/in/stale.py"), "old").unwrap();
        fs::write(jobs.path().join("fresh-1/out/stale.jpg"), "old").unwrap();
        assert_eq!(prepare(jobs.path(), "fresh-1", OWNER), Reply::Done);
        assert!(fs::read_dir(jobs.path().join("fresh-1/in")).unwrap().next().is_none());
        assert!(fs::read_dir(jobs.path().join("fresh-1/out")).unwrap().next().is_none());
    }

    #[test]
    fn bad_ids_and_missing_programs_run_nothing() {
        let jobs = tempfile::tempdir().unwrap();
        for bad in ["", "..", "a/b", "a\\b", "C:x", "a b"] {
            assert_eq!(prepare(jobs.path(), bad, OWNER), error(codes::BAD_JOB_ID), "{bad}");
            assert_eq!(cancel(jobs.path(), bad, "d", OWNER), error(codes::BAD_JOB_ID), "{bad}");
            assert_eq!(clean(jobs.path(), bad, "d", OWNER), error(codes::BAD_JOB_ID), "{bad}");
            assert_eq!(result(jobs.path(), bad), error(codes::BAD_JOB_ID), "{bad}");
        }
        assert_eq!(cancel(jobs.path(), "never-made", "d", OWNER), error(codes::NOT_FOUND));
        let mut spec = job(jobs.path(), "no-program", SCRIPT, None);
        spec.program = "C:\\no\\such\\program.exe".into();
        let (code, events) = go(jobs.path(), "no-program", &spec, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::PROGRAM_MISSING.into() }]));
        // Nothing ran, so the id is still free for the corrected job.
        assert_eq!(result(jobs.path(), "no-program"), error(codes::NOT_FOUND));
        let spec = job(jobs.path(), "no-program", SCRIPT, None);
        let (code, events) = go(jobs.path(), "no-program", &spec, &Signals::default());
        assert_eq!(code, 0);
        assert_eq!(finished(&events).0.exit_code, Some(3));
        assert_eq!(expand("{in}\\a {out} {job}", Path::new("C:\\w\\jobs\\j")), "C:\\w\\jobs\\j\\in\\a C:\\w\\jobs\\j\\out C:\\w\\jobs\\j");
    }

    /// The receipt on disk, as `result` gives it.
    fn stored(jobs: &Path, id: &str) -> Receipt {
        match result(jobs, id) {
            Reply::Receipt { receipt } => receipt,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_whose_file_list_cannot_be_whole_ends_with_a_typed_failure_and_no_list() {
        let jobs = tempfile::tempdir().unwrap();
        // Exactly the most files a job may leave: all of them are listed.
        let most = format!("@echo off\r\nfor /L %%i in (1,1,{MAX_OUTPUTS}) do echo %%i> \"%RW_OUT%\\f%%i.txt\"\r\n");
        let spec = job(jobs.path(), "most-1", &most, None);
        let (code, events) = go(jobs.path(), "most-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        let (receipt, _) = finished(&events);
        assert_eq!((receipt.inventory, receipt.outputs.len()), (Inventory::Complete, MAX_OUTPUTS));
        // One more than that: no list at all, never the first 2,000.
        let over = format!("@echo off\r\nfor /L %%i in (1,1,{}) do echo %%i> \"%RW_OUT%\\f%%i.txt\"\r\n", MAX_OUTPUTS + 1);
        let spec = job(jobs.path(), "over-1", &over, None);
        let (code, events) = go(jobs.path(), "over-1", &spec, &Signals::default());
        assert_eq!(code, 0, "the job itself ran and ended");
        let (receipt, _) = finished(&events);
        assert_eq!((receipt.state, receipt.inventory), (ReceiptState::Finished, Inventory::TooMany));
        assert!(receipt.outputs.is_empty());
        assert_eq!(stored(jobs.path(), "over-1"), receipt, "the stored receipt says the same");
        assert_eq!(fs::read_dir(jobs.path().join("over-1/out")).unwrap().count(), MAX_OUTPUTS + 1, "the files themselves are kept on the helper");

        // A frame that can't be read when the job ends (a program still has
        // it open without sharing): no list, not a list without that frame.
        let script = "@echo off\r\necho one> \"%RW_OUT%\\frame_0001.jpg\"\r\necho two> \"%RW_OUT%\\frame_0002.jpg\"\r\nping -n 4 127.0.0.1 >nul\r\n";
        let spec = job(jobs.path(), "locked-1", script, None);
        let frame = jobs.path().join("locked-1/out/frame_0002.jpg");
        let (held, release) = std::sync::mpsc::channel::<()>();
        let holder = thread::spawn(move || {
            use std::os::windows::fs::OpenOptionsExt;
            let began = Instant::now();
            let file = loop {
                if let Ok(file) = fs::OpenOptions::new().read(true).share_mode(0).open(&frame) {
                    break file;
                }
                assert!(began.elapsed() < Duration::from_secs(20), "the frame was never written");
                thread::sleep(Duration::from_millis(20));
            };
            let _ = release.recv();
            drop(file);
        });
        let (code, events) = go(jobs.path(), "locked-1", &spec, &Signals::default());
        held.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(code, 0);
        let (receipt, _) = finished(&events);
        assert_eq!((receipt.inventory, receipt.outputs.len()), (Inventory::Unreadable, 0));
        assert_eq!(stored(jobs.path(), "locked-1").inventory, Inventory::Unreadable);

        // A job that removes its own results folder: it can't be listed.
        let spec = job(jobs.path(), "gone-1", "@echo off\r\necho x> \"%RW_OUT%\\a.txt\"\r\nrmdir /s /q \"%RW_OUT%\"\r\n", None);
        let (code, events) = go(jobs.path(), "gone-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        assert_eq!(finished(&events).0.inventory, Inventory::Unlistable);
        // The same request again is answered with that same receipt.
        let (_, events) = go(jobs.path(), "gone-1", &spec, &Signals::default());
        assert_eq!(finished(&events), (stored(jobs.path(), "gone-1"), true));
    }

    #[test]
    fn cancel_and_clean_act_only_for_the_exact_request_that_ran_and_clean_only_a_finished_one() {
        let jobs = tempfile::tempdir().unwrap();
        // Prepared and given its inputs, never run: nobody can claim it.
        let spec = job(jobs.path(), "shared-1", SCRIPT, None);
        let digest = request_digest(&spec, &manifest(jobs.path(), "shared-1"));
        assert_eq!(clean(jobs.path(), "shared-1", &digest, OWNER), error(codes::NOT_FOUND));
        assert_eq!(cancel(jobs.path(), "shared-1", &digest, OWNER), error(codes::NOT_FOUND));
        assert!(jobs.path().join("shared-1/in/job.cmd").exists(), "kept");
        // This computer runs it.
        let (code, _) = go(jobs.path(), "shared-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        let count = || fs::read_to_string(jobs.path().join("shared-1/count.txt")).unwrap().lines().count();
        assert_eq!(count(), 1);
        // Another computer that made the same id for the very same payload
        // is refused before anything runs, and gets nothing of this one's.
        let inputs = manifest(jobs.path(), "shared-1");
        let (code, events) = go_as(jobs.path(), "shared-1", OTHER, &spec, &inputs, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::REQUEST_ID_REUSED.into() }]));
        assert_eq!(count(), 1, "nothing ran");
        // Its cancel and clean are refused, and so is one with the right
        // owner and another payload, or a bad owner word.
        let before = fs::read(jobs.path().join("shared-1/receipt.json")).unwrap();
        for (what, digest_given, owner) in [("another owner", digest.as_str(), OTHER), ("another payload", "e3b0", OWNER), ("no owner", digest.as_str(), "")] {
            assert_eq!(clean(jobs.path(), "shared-1", digest_given, owner), error(codes::REQUEST_ID_REUSED), "{what}");
            assert_eq!(cancel(jobs.path(), "shared-1", digest_given, owner), error(codes::REQUEST_ID_REUSED), "{what}");
        }
        assert_eq!(clean(jobs.path(), "shared-1", &digest, "a b"), error(codes::BAD_REQUEST));
        // It already ended: there is nothing to cancel, and no cancel note
        // is left behind.
        assert_eq!(cancel(jobs.path(), "shared-1", &digest, OWNER), error(codes::NOT_RUNNING));
        assert!(!jobs.path().join("shared-1/cancel").exists());
        assert_eq!(fs::read(jobs.path().join("shared-1/receipt.json")).unwrap(), before, "untouched");
        // Its own request cleans it.
        assert_eq!(clean(jobs.path(), "shared-1", &digest, OWNER), Reply::Done);
        assert!(!jobs.path().join("shared-1").exists());

        // A receipt from before owners were recorded can be replayed by its
        // payload, as before, but nobody can clean it away.
        let spec = job(jobs.path(), "legacy-1", SCRIPT, None);
        let (_, events) = go(jobs.path(), "legacy-1", &spec, &Signals::default());
        let mut legacy = finished(&events).0;
        legacy.owner.clear();
        write_receipt(&jobs.path().join("legacy-1"), &legacy).unwrap();
        assert_eq!(clean(jobs.path(), "legacy-1", &legacy.digest, OWNER), error(codes::REQUEST_ID_REUSED));
        let (_, events) = go(jobs.path(), "legacy-1", &spec, &Signals::default());
        assert_eq!(finished(&events), (legacy.clone(), true));
        // An interrupted job's folder is its only evidence: not cleaned.
        let mut interrupted = legacy;
        interrupted.owner = OWNER.into();
        interrupted.state = ReceiptState::Interrupted;
        write_receipt(&jobs.path().join("legacy-1"), &interrupted).unwrap();
        assert_eq!(clean(jobs.path(), "legacy-1", &interrupted.digest, OWNER), error(codes::NOT_FINISHED));
        assert!(jobs.path().join("legacy-1/receipt.json").exists());

        // While it runs: another owner's cancel is refused and the job goes
        // on; its own clean is refused; its own cancel stops it.
        let spec = job(jobs.path(), "long-1", WAIT, None);
        let digest = request_digest(&spec, &manifest(jobs.path(), "long-1"));
        let dir = jobs.path().to_path_buf();
        let digest_seen = digest.clone();
        let trigger = thread::spawn(move || {
            let began = Instant::now();
            while !matches!(read_receipt(&dir.join("long-1")), Stored::Read(r) if r.state == ReceiptState::Running) {
                assert!(began.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(50));
            }
            thread::sleep(Duration::from_millis(300));
            assert_eq!(cancel(&dir, "long-1", &digest_seen, OTHER), error(codes::REQUEST_ID_REUSED));
            assert!(!dir.join("long-1/cancel").exists(), "another owner's cancel wrote nothing");
            assert_eq!(clean(&dir, "long-1", &digest_seen, OWNER), error(codes::ALREADY_RUNNING));
            thread::sleep(Duration::from_millis(500));
            assert_eq!(cancel(&dir, "long-1", &digest_seen, OWNER), Reply::Done);
        });
        let began = Instant::now();
        let (code, events) = go(jobs.path(), "long-1", &spec, &Signals::default());
        trigger.join().unwrap();
        assert_eq!(code, 0);
        assert!(began.elapsed() < Duration::from_secs(30), "the 60 s job was stopped");
        let (receipt, _) = finished(&events);
        assert!(receipt.cancelled && receipt.outputs.is_empty());
        assert_eq!(clean(jobs.path(), "long-1", &digest, OWNER), Reply::Done);
    }

    /// Deny this account every right on `path`, and give it back when
    /// dropped (the account still owns it, so it always can).
    struct Denied(PathBuf, String);
    impl Denied {
        fn on(path: &Path) -> Self {
            let me = Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output().unwrap();
            let line = String::from_utf8_lossy(&me.stdout).into_owned();
            let sid = line.trim().rsplit(',').next().unwrap().trim_matches('"').to_owned();
            assert!(sid.starts_with("S-1-"), "{line}");
            let denied = Command::new("icacls").arg(path).arg("/deny").arg(format!("*{sid}:(F)")).output().unwrap();
            assert!(denied.status.success(), "{}", String::from_utf8_lossy(&denied.stdout));
            Self(path.to_path_buf(), sid)
        }
    }
    impl Drop for Denied {
        fn drop(&mut self) {
            let _ = Command::new("icacls").arg(&self.0).arg("/remove:d").arg(format!("*{}", self.1)).args(["/C", "/Q"]).output();
        }
    }
    fn ran(jobs: &Path, id: &str) -> usize {
        fs::read_to_string(jobs.join(id).join("count.txt")).map(|text| text.lines().count()).unwrap_or(0)
    }

    #[test]
    fn a_receipt_that_cannot_be_read_never_passes_for_an_unused_id_and_is_kept_byte_for_byte() {
        let jobs = tempfile::tempdir().unwrap();
        let spec = job(jobs.path(), "kept-1", SCRIPT, None);
        let (code, events) = go(jobs.path(), "kept-1", &spec, &Signals::default());
        assert_eq!(code, 0);
        let (receipt, _) = finished(&events);
        assert_eq!(ran(jobs.path(), "kept-1"), 1);
        let path = jobs.path().join("kept-1/receipt.json");
        let whole = fs::read(&path).unwrap();
        let storage = || error(codes::STORAGE);
        // Cut short (a disk that filled, a copy stopped midway), not JSON,
        // empty: before this pass each read as "no receipt", and the same
        // request ran a second time over it.
        let cases: [(&str, Vec<u8>); 3] = [("cut short", whole[..whole.len() / 2].to_vec()), ("not JSON", b"\x00\xff not a receipt".to_vec()), ("empty", Vec::new())];
        for (what, bytes) in cases {
            fs::write(&path, &bytes).unwrap();
            let (code, events) = go(jobs.path(), "kept-1", &spec, &Signals::default());
            assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::STORAGE.into() }]), "{what}");
            assert_eq!(ran(jobs.path(), "kept-1"), 1, "{what}: nothing ran a second time");
            assert_eq!(fs::read(&path).unwrap(), bytes, "{what}: kept byte for byte");
            assert_eq!(result(jobs.path(), "kept-1"), storage(), "{what}: something is there, so never 'no record'");
            assert_eq!(cancel(jobs.path(), "kept-1", &receipt.digest, OWNER), storage(), "{what}");
            assert_eq!(clean(jobs.path(), "kept-1", &receipt.digest, OWNER), storage(), "{what}");
            assert_eq!(prepare(jobs.path(), "kept-1", OWNER), storage(), "{what}");
            assert!(jobs.path().join("kept-1/in/job.cmd").exists(), "{what}: the workspace is kept");
        }
        // Readable, but Windows denies this account access to it.
        fs::write(&path, &whole).unwrap();
        {
            let _denied = Denied::on(&path);
            assert!(fs::File::open(&path).is_err(), "the receipt really can't be opened");
            let (code, events) = go(jobs.path(), "kept-1", &spec, &Signals::default());
            assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::STORAGE.into() }]));
            assert_eq!(ran(jobs.path(), "kept-1"), 1, "denied: nothing ran a second time");
            assert_eq!(result(jobs.path(), "kept-1"), storage());
            assert_eq!(cancel(jobs.path(), "kept-1", &receipt.digest, OWNER), storage());
            assert_eq!(clean(jobs.path(), "kept-1", &receipt.digest, OWNER), storage());
            assert_eq!(prepare(jobs.path(), "kept-1", OWNER), storage());
        }
        assert_eq!(fs::read(&path).unwrap(), whole);
        // A folder where the receipt should be is not "no receipt" either.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(go(jobs.path(), "kept-1", &spec, &Signals::default()).0, 3);
        assert_eq!(ran(jobs.path(), "kept-1"), 1);
        fs::remove_dir(&path).unwrap();
        fs::write(&path, &whole).unwrap();
        // With the receipt readable again, the same request is answered with
        // it, and still runs nothing.
        let (code, events) = go(jobs.path(), "kept-1", &spec, &Signals::default());
        assert_eq!((code, finished(&events)), (0, (receipt, true)));
        assert_eq!(ran(jobs.path(), "kept-1"), 1);
    }

    #[test]
    fn cancel_and_clean_check_and_change_under_one_lock_outside_the_folder_and_a_note_stops_only_its_own_run() {
        let jobs = tempfile::tempdir().unwrap();
        let storage = || error(codes::STORAGE);
        // A run lock that can't be opened or probed (here a folder in its
        // place) says nothing about whether the job runs. Before this pass a
        // cancel took that as "running", wrote its note and answered Done.
        let spec = job(jobs.path(), "probe-1", SCRIPT, None);
        let (_, events) = go(jobs.path(), "probe-1", &spec, &Signals::default());
        let (mut receipt, _) = finished(&events);
        receipt.state = ReceiptState::Running;
        write_receipt(&jobs.path().join("probe-1"), &receipt).unwrap();
        let lock = jobs.path().join("probe-1/run.lock");
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        assert_eq!(cancel(jobs.path(), "probe-1", &receipt.digest, OWNER), storage());
        assert!(!jobs.path().join("probe-1/cancel").exists(), "no note was written");
        assert_eq!(result(jobs.path(), "probe-1"), storage(), "running or interrupted can't be told");
        receipt.state = ReceiptState::Finished;
        write_receipt(&jobs.path().join("probe-1"), &receipt).unwrap();
        assert_eq!(clean(jobs.path(), "probe-1", &receipt.digest, OWNER), storage());
        assert!(jobs.path().join("probe-1/receipt.json").exists(), "nothing was removed");
        fs::remove_dir(&lock).unwrap();

        // Between clean's checks and its change, nothing else on that id can
        // act: a prepare of the same id waits for the lock (held outside the
        // folder). The cleaned folder was taken out of the namespace in one
        // step, and the id retired for good (eighth pass: before, the prepare
        // was given a fresh folder, so the same id could run again).
        let (tried, outcome) = mpsc::channel();
        let held_back = Arc::new(AtomicBool::new(false));
        let (dir, saw) = (jobs.path().to_path_buf(), held_back.clone());
        when("clean", move || {
            let other = thread::spawn(move || tried.send(prepare(&dir, "probe-1", OWNER)).unwrap());
            thread::sleep(Duration::from_millis(600));
            saw.store(!other.is_finished(), Ordering::Release);
        });
        assert_eq!(clean(jobs.path(), "probe-1", &receipt.digest, OWNER), Reply::Done);
        assert!(held_back.load(Ordering::Acquire), "the prepare waited until the clean had retired the folder");
        assert_eq!(outcome.recv_timeout(Duration::from_secs(30)).unwrap(), error(codes::REQUEST_ID_REUSED));
        assert!(!jobs.path().join("probe-1").exists(), "no new folder under a cleaned id");
        assert!(fs::read_dir(jobs.path().join(RETIRED)).unwrap().next().is_none(), "the retired folder is deleted");
        assert!(jobs.path().join(LOCKS).join("probe-1").is_file(), "the id's lock stays, outside any folder");
        assert!(cleaned_mark(jobs.path(), "probe-1").is_file(), "and so does its retirement record");

        // A running job. A note naming another run of this id stops nothing;
        // between cancel's checks and its note, a clean of the same id waits.
        let spec = job(jobs.path(), "gen-2", WAIT, None);
        let digest = request_digest(&spec, &manifest(jobs.path(), "gen-2"));
        let (dir, digest_seen) = (jobs.path().to_path_buf(), digest.clone());
        let watcher = thread::spawn(move || {
            let began = Instant::now();
            let running = loop {
                if let Stored::Read(r) = read_receipt(&dir.join("gen-2"))
                    && r.state == ReceiptState::Running
                {
                    break r;
                }
                assert!(began.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(50));
            };
            // An earlier generation's note: the same request, started at
            // another time.
            let mut earlier = running.clone();
            earlier.started_at -= 60;
            fs::write(dir.join("gen-2/cancel"), cancel_note(&earlier)).unwrap();
            thread::sleep(Duration::from_millis(1500));
            assert!(matches!(probe(&dir.join("gen-2")), Probe::Held), "a note for another run did not stop this one");
            let (tried, outcome) = mpsc::channel();
            let held_back = Arc::new(AtomicBool::new(false));
            let (inner, saw, digest_clean) = (dir.clone(), held_back.clone(), digest_seen.clone());
            when("cancel", move || {
                let other = thread::spawn(move || tried.send(clean(&inner, "gen-2", &digest_clean, OWNER)).unwrap());
                thread::sleep(Duration::from_millis(600));
                saw.store(!other.is_finished(), Ordering::Release);
            });
            assert_eq!(cancel(&dir, "gen-2", &digest_seen, OWNER), Reply::Done);
            assert!(held_back.load(Ordering::Acquire), "the clean waited until the cancel had written its note");
            outcome.recv_timeout(Duration::from_secs(30)).unwrap()
        });
        let began = Instant::now();
        let (code, events) = go(jobs.path(), "gen-2", &spec, &Signals::default());
        let raced_clean = watcher.join().unwrap();
        assert_eq!(code, 0);
        assert!(began.elapsed() < Duration::from_secs(30), "its own cancel stopped the 60 s job");
        assert!(finished(&events).0.cancelled);
        assert!(raced_clean == error(codes::ALREADY_RUNNING) || raced_clean == Reply::Done, "{raced_clean:?}");
    }

    /// The seventh review's P2: a cleaned id could be prepared and run again
    /// by the same owner with the same payload, and a Cancel or Clean that
    /// arrived late for the cleaned run then matched the new one (id,
    /// digest and owner are all the wire carries). Now a cleaned id is
    /// retired for good: the same request is refused before anything runs,
    /// and the late Cancel and Clean find nothing to act on.
    #[test]
    fn a_cleaned_id_is_never_run_again_so_a_late_cancel_or_clean_for_it_has_nothing_to_hit() {
        let jobs = tempfile::tempdir().unwrap();
        // Counts its runs outside its own folder, which a clean removes.
        const COUNTED: &str = "@echo off\r\necho ran>> \"%~dp0..\\..\\reuse-runs.txt\"\r\necho frame> \"%RW_OUT%\\frame_0001.txt\"\r\n";
        let runs = || fs::read_to_string(jobs.path().join("reuse-runs.txt")).map(|text| text.lines().count()).unwrap_or(0);
        let spec = job(jobs.path(), "reuse-1", COUNTED, None);
        let inputs = manifest(jobs.path(), "reuse-1");
        let (code, events) = go_with(jobs.path(), "reuse-1", &spec, &inputs, &Signals::default());
        assert_eq!(code, 0);
        let (first, _) = finished(&events);
        assert_eq!(runs(), 1);
        assert_eq!(clean(jobs.path(), "reuse-1", &first.digest, OWNER), Reply::Done);
        assert!(!jobs.path().join("reuse-1").exists());
        // The same owner sends the identical request under that id again:
        // refused before anything is prepared or run (a proven "did nothing"
        // for the bridge), and no folder appears.
        assert_eq!(prepare(jobs.path(), "reuse-1", OWNER), error(codes::REQUEST_ID_REUSED));
        assert!(!jobs.path().join("reuse-1").exists());
        let (code, events) = go_with(jobs.path(), "reuse-1", &spec, &inputs, &Signals::default());
        assert_eq!(code, 3);
        assert_eq!(events, [JobEvent::Error { code: codes::REQUEST_ID_REUSED.into() }]);
        assert!(!jobs.path().join("reuse-1").exists(), "nothing was created for it");
        assert_eq!(runs(), 1, "it never ran a second time");
        // The late Cancel and Clean for the cleaned run: nothing to act on.
        assert_eq!(cancel(jobs.path(), "reuse-1", &first.digest, OWNER), error(codes::NOT_FOUND));
        assert_eq!(clean(jobs.path(), "reuse-1", &first.digest, OWNER), Reply::Done);
        assert_eq!(result(jobs.path(), "reuse-1"), error(codes::NOT_FOUND));
        // Other ids are unaffected.
        let spec = job(jobs.path(), "reuse-2", COUNTED, None);
        assert_eq!(go(jobs.path(), "reuse-2", &spec, &Signals::default()).0, 0);
        assert_eq!(runs(), 2);
    }

    #[test]
    fn a_folder_one_computer_prepared_is_never_shared_with_another_that_picked_the_same_id() {
        let jobs = tempfile::tempdir().unwrap();
        // This computer prepared the id and copied its inputs in.
        let spec = job(jobs.path(), "same-id", SCRIPT, None);
        let before = fs::read(jobs.path().join("same-id/in/job.cmd")).unwrap();
        let inputs = manifest(jobs.path(), "same-id");
        // Another computer picked the same id: its prepare is refused and
        // clears nothing, and it can't run on these inputs.
        assert_eq!(prepare(jobs.path(), "same-id", OTHER), error(codes::REQUEST_ID_REUSED));
        assert_eq!(fs::read(jobs.path().join("same-id/in/job.cmd")).unwrap(), before, "the first computer's input is untouched");
        let (code, events) = go_as(jobs.path(), "same-id", OTHER, &spec, &inputs, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::REQUEST_ID_REUSED.into() }]));
        assert_eq!(ran(jobs.path(), "same-id"), 0, "nothing ran for the other computer");
        // An owner is required to prepare at all.
        assert_eq!(prepare(jobs.path(), "same-id", ""), error(codes::BAD_REQUEST));
        // The computer that prepared it runs it.
        let (code, _) = go(jobs.path(), "same-id", &spec, &Signals::default());
        assert_eq!((code, ran(jobs.path(), "same-id")), (0, 1));
        // A folder nobody prepared for this owner (an older worker's, or made
        // by hand) runs nothing.
        let bare = jobs.path().join("bare-1");
        fs::create_dir_all(bare.join("in")).unwrap();
        fs::write(bare.join("in/job.cmd"), SCRIPT).unwrap();
        let (code, events) = go(jobs.path(), "bare-1", &spec, &Signals::default());
        assert_eq!((code, events), (3, vec![JobEvent::Error { code: codes::INPUT_MISMATCH.into() }]));
        assert_eq!(ran(jobs.path(), "bare-1"), 0);
    }
}
