//! What the app and the worker say to each other.
//!
//! The app always starts the worker with one fixed command (`remote::
//! WORKER_RPC`) and writes one JSON request line to its stdin. Everything
//! that varies (the program, its arguments, folders, job ids) is data in that
//! line; nothing is ever spliced into a shell command. The worker answers
//! with JSON lines on stdout. `rw-worker` uses these same types, so the two
//! sides cannot drift apart.
//!
//! Every job has a request id and a digest of its payload. The worker keeps a
//! receipt per request id, so an identical repeat gets the original result
//! back instead of a second run, and a different payload under a used id is
//! refused. (The rule is RTX Bridge's, docs/DESIGN.md "Wire contract".)

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub mod render_plan;

/// Identity reported by the installable worker and expected by this bridge.
/// Advance the worker revision when an installed helper must be repaired,
/// independently of the app release, Cargo package version and RPC schema.
pub const WORKER_VERSION: &str = "0.1.0+worker.1";
/// What this build of the worker and the bridge agree on, beyond the version
/// number: 2 is a worker whose
/// finished receipts say whether their file list is whole (`Inventory`),
/// record their owner, and that cancels or cleans only the exact request it
/// is asked about (`Request::CancelJob`, `Request::CleanJob`). A worker that
/// reports less is refused with a Repair card. 3 adds a job folder bound to
/// the owner that prepared it (`Request::Prepare::owner`), one management
/// lock per id outside the job's folder, and a receipt that can't be read
/// refusing a run instead of passing for "never ran".
pub const PROTOCOL: u32 = 3;
/// What a worker build does that its version and `PROTOCOL` can't show,
/// each named in its status (`WorkerStatus::capabilities`). The bridge uses
/// only a worker that names every one of these (`worker::current`), so a
/// helper with an earlier build of the same version and protocol is sent
/// to Repair before anything relies on them.
pub mod capability {
    /// A cleaned job id is retired for good: the clean writes its mark
    /// (`jobs/.locks/<id>.cleaned`) before the folder goes, and the id is
    /// never prepared or run again (rw-worker `jobs.rs`). The seventh pass's
    /// worker cleaned without it; the eighth pass's did it without saying.
    pub const RETIRES_CLEANED_IDS: &str = "retires_cleaned_ids";
    /// The worker decodes `Request::CancelRetiring` and
    /// `Request::CleanRetiring`, the only cancel and clean this bridge sends.
    /// Their tags are new on purpose: a worker built before cleaned ids were
    /// retired refuses them as a bad request (it can't decode them), so the
    /// guarantee is carried by the destructive request itself, not by a
    /// status check made in another connection that a replacement could
    /// follow. The ninth pass's worker retired ids but didn't know these.
    pub const RETIRING_REQUESTS: &str = "retiring_requests";
}
/// Every capability this build of the worker has, and the bridge requires.
pub const CAPABILITIES: &[&str] = &[capability::RETIRES_CLEANED_IDS, capability::RETIRING_REQUESTS];
/// The most files one job may leave for the app to fetch. A job that leaves
/// more has no file list at all (`Inventory::TooMany`), never a cut-down one.
pub const MAX_OUTPUTS: usize = 2000;
/// The longest line the app reads as the worker's last word (`finished`).
/// The largest receipt a worker can write (`MAX_OUTPUTS` files, each with a
/// 128-character name, a 20-digit size and a SHA-256) is under half of this.
/// Every other line keeps its own, smaller limit (`job.rs` `MAX_LINE`).
pub const MAX_RECEIPT_LINE: usize = 1024 * 1024;
/// The longest request line the worker reads (`Request`, one JSON line on
/// its stdin). The bridge refuses to record or send a job whose request is
/// longer (`Bridge::run_job`), so a job's input list is bounded by it.
pub const MAX_REQUEST_LINE: usize = 1024 * 1024;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn nvidia() -> String {
    "nvidia".into()
}
/// One GPU on a helper. Helpers need an NVIDIA card for now, so `vendor` is
/// always "nvidia" today; the field is here so Intel and AMD helpers can be
/// added without changing the shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub index: u32,
    #[serde(default = "nvidia")]
    pub vendor: String,
    pub name: String,
    pub vram_total_mb: u32,
    pub vram_used_mb: u32,
    pub driver: String,
    /// Percent busy; None when the driver does not report it.
    #[serde(default)]
    pub utilization_pct: Option<u32>,
    #[serde(default)]
    pub temperature_c: Option<u32>,
}
impl GpuInfo {
    pub fn vram_free_mb(&self) -> u32 {
        self.vram_total_mb.saturating_sub(self.vram_used_mb)
    }
}

/// The fixed query both the worker and the direct probe run.
pub const NVIDIA_SMI_ARGS: &[&str] = &[
    "--query-gpu=index,name,memory.total,memory.used,driver_version,utilization.gpu,temperature.gpu",
    "--format=csv,noheader,nounits",
];

/// Parse the output of `nvidia-smi` run with `NVIDIA_SMI_ARGS`. Lines that
/// are not a GPU row (a warning, a blank line) are skipped, so an error text
/// yields an empty list rather than a made-up GPU. Names are capped and lose
/// control characters, because they are shown.
pub fn parse_nvidia_smi(output: &str) -> Vec<GpuInfo> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            if fields.len() < 5 {
                return None;
            }
            let name = crate::error::display_text(fields[1], 96);
            let driver = crate::error::display_text(fields[4], 32);
            if name.is_empty() || driver.is_empty() {
                return None;
            }
            Some(GpuInfo {
                index: fields[0].parse().ok()?,
                vendor: nvidia(),
                name,
                vram_total_mb: fields[2].parse().ok()?,
                vram_used_mb: fields[3].parse().ok()?,
                driver,
                utilization_pct: fields.get(5).and_then(|v| v.parse().ok()),
                temperature_c: fields.get(6).and_then(|v| v.parse().ok()),
            })
        })
        .take(8)
        .collect()
}

/// What to run. The worker launches `program` directly with `args` as an
/// argument array (no shell). In `args`, `cwd` and `env` values the worker
/// replaces `{job}`, `{in}` and `{out}` with the job's own folders, so the
/// app never needs to know or send an absolute path on the helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    /// A full path on the helper.
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Working folder; the job's own folder when None.
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The worker stops the job after this many seconds.
    #[serde(default)]
    pub timeout_s: Option<u64>,
}
/// One file a job reads, as it must be in the job's `in` folder when the job
/// starts: its name, its size and the SHA-256 of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InputFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}
/// The digest that ties a request id to one exact payload: SHA-256 of the
/// spec and the input manifest together. The same arguments with a changed
/// scene file are therefore a different request. Deterministic: the manifest
/// is sorted by name, the map is ordered and both sides serialize the same
/// types.
pub fn request_digest(spec: &JobSpec, inputs: &[InputFile]) -> String {
    let mut inputs = inputs.to_vec();
    inputs.sort();
    let bytes = serde_json::to_vec(&(spec, &inputs)).unwrap_or_default();
    format!("{:x}", Sha256::digest(&bytes))
}

/// The one line the app writes to the worker's stdin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Inventory of the optional installed compositor and decoder. Their byte
    /// hashes are requested only by scene jobs, independently of GPU polling.
    RenderPlanStatus,
    Gpu,
    /// Make the job's `in` and `out` folders, before its files are copied,
    /// for `owner` (the sending computer's enrollment). A folder another
    /// owner prepared is refused and left as it is, and only the owner it was
    /// prepared for can run in it: two computers that picked the same id
    /// never share inputs.
    Prepare { job: String, owner: String },
    /// Run in the foreground of this session and stream `JobEvent` lines.
    Run {
        request_id: String,
        /// `request_digest(spec, inputs)`.
        digest: String,
        spec: JobSpec,
        /// What must be in the job's `in` folder, exactly, before it starts.
        #[serde(default)]
        inputs: Vec<InputFile>,
        /// The GPU this job was given a slot on. The worker makes it the only
        /// GPU CUDA shows the job (`CUDA_VISIBLE_DEVICES`), not an OS limit.
        #[serde(default)]
        gpu_index: Option<u32>,
        /// Who sent it: the sending computer's enrollment of this helper.
        /// Recorded in the receipt; another owner's request under the same
        /// id is refused, and only this owner can cancel or clean the job.
        #[serde(default)]
        owner: String,
    },
    /// Ask a job running in another session to stop. The worker does it
    /// only when the job's receipt is this exact request's (`receipt_owned`:
    /// the same id, payload digest and owner) and the job is running now.
    /// (The tag is new on purpose: a worker from before this check refuses
    /// it as a bad request instead of acting on the name alone.)
    CancelJob { request_id: String, digest: String, owner: String },
    /// Delete a job's folder on the helper: only when its receipt is this
    /// exact request's and the job is not running.
    CleanJob { request_id: String, digest: String, owner: String },
    /// `CancelJob`, sent only to a worker that retires cleaned ids for good
    /// (`capability::RETIRING_REQUESTS`): an older worker can't decode this
    /// tag and refuses it as a bad request having done nothing, so a late
    /// cancel can never reach a worker that lets a cleaned id be used again
    /// by a later identical job. The only cancel the bridge sends.
    CancelRetiring { request_id: String, digest: String, owner: String },
    /// `CleanJob`, under the same rule: the clean itself is refused by any
    /// worker that would not retire the id, even one put in place between
    /// the bridge's status check and this request. The only clean the
    /// bridge sends.
    CleanRetiring { request_id: String, digest: String, owner: String },
    /// The receipt of an earlier request, to reconcile a lost connection.
    Result { request_id: String },
    /// Write one of a job's output files to stdout as raw bytes, and nothing
    /// else. The worker refuses a file larger than `max_bytes`; the reader
    /// stops at that many bytes whatever the worker does.
    Read { job: String, name: String, max_bytes: u64 },
}

/// A line the app writes to a running job's stdin after the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Control {
    Cancel,
}

/// A line a job prints to report progress: `RW_PROGRESS {"frame":3,"total":10}`.
pub const PROGRESS_PREFIX: &str = "RW_PROGRESS ";

/// The body of a progress line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    /// 0.0 to 1.0, when the job reports no frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A file a job left in its `out` folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    Running,
    Finished,
    /// The worker that ran it is gone and left no result: nobody knows how
    /// far the job got.
    Interrupted,
}

/// Whether a receipt's `outputs` is every file the job left. The list is all
/// or nothing: a worker that could not list `out` whole, could not read one
/// of its files to the end, or found more than `MAX_OUTPUTS` sends no list
/// at all, and says which. Only a `Complete` list is ever fetched, so a
/// partial render can never replace a whole earlier one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inventory {
    /// Every ordinary, plainly named file in `out`, each read whole and
    /// hashed. (Folders and names Reelwright won't create are counted in
    /// `outputs_skipped`, not listed.)
    Complete,
    /// `out`, or an entry in it, could not be listed.
    Unlistable,
    /// The job left more than `MAX_OUTPUTS` files.
    TooMany,
    /// A file could not be read to its end to hash it (in use, or denied).
    Unreadable,
    /// Not stated: a job still running or interrupted, or a receipt written
    /// by a worker that did not check its list was whole. Never fetched.
    #[default]
    Unproven,
}

/// Whether `receipt` is the record of exactly this request: the same id and
/// payload digest, and the same owner when the receipt names one. A receipt
/// written before owners were recorded is bound by id and digest alone.
pub fn receipt_matches(receipt: &Receipt, request_id: &str, digest: &str, owner: &str) -> bool {
    receipt.request_id == request_id && receipt.digest == digest && (receipt.owner.is_empty() || receipt.owner == owner)
}
/// Whether `owner` may cancel or clean the job `receipt` records: the same
/// id, digest and a named owner that is this one. A receipt with no owner
/// can't be claimed by anybody.
pub fn receipt_owned(receipt: &Receipt, request_id: &str, digest: &str, owner: &str) -> bool {
    !owner.is_empty() && receipt.request_id == request_id && receipt.digest == digest && receipt.owner == owner
}

/// The durable record of one request, kept in the job's folder on the helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub request_id: String,
    pub digest: String,
    pub state: ReceiptState,
    pub started_at: u64,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default)]
    pub elapsed_s: f64,
    #[serde(default)]
    pub outputs: Vec<OutputFile>,
    /// The GPU the job was given, when it was given one: the only one CUDA
    /// showed it. Not proof that it used no other device.
    #[serde(default)]
    pub gpu_index: Option<u32>,
    /// Whether the graphics driver listed the job's process on that GPU
    /// while it ran. None when the driver could not be asked.
    #[serde(default)]
    pub gpu_process_seen: Option<bool>,
    /// Whether `outputs` is the whole list (see `Inventory`). Only a
    /// finished receipt from this protocol says `Complete`.
    #[serde(default)]
    pub inventory: Inventory,
    /// Entries in `out` that are not offered back: folders, links and names
    /// Reelwright won't create on Windows.
    #[serde(default)]
    pub outputs_skipped: u32,
    /// Who sent the request (`Request::Run::owner`). Empty in a receipt
    /// written before owners were recorded.
    #[serde(default)]
    pub owner: String,
}

/// What a `run` request writes to stdout, one JSON object per line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum JobEvent {
    Started {
        request_id: String,
        pid: u32,
        worker: String,
    },
    Progress {
        #[serde(flatten)]
        progress: Progress,
        elapsed_s: f64,
    },
    Log {
        stream: String,
        line: String,
    },
    /// Sent when a job has been quiet for a few seconds, so a silent job and
    /// a dead link look different.
    Heartbeat {
        elapsed_s: f64,
    },
    /// The job ended, now or (when `replayed`) in an earlier session whose
    /// original result is returned instead of running the job again.
    Finished {
        receipt: Receipt,
        replayed: bool,
    },
    /// The worker did not run the job. `code` is one of the fixed words in
    /// `codes`.
    Error {
        code: String,
    },
}

/// The fixed words a worker error carries. No free text crosses the wire.
pub mod codes {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const BAD_JOB_ID: &str = "bad_job_id";
    pub const DIGEST_MISMATCH: &str = "digest_mismatch";
    /// The request id was already used with a different payload.
    pub const REQUEST_ID_REUSED: &str = "request_id_reused";
    pub const ALREADY_RUNNING: &str = "already_running";
    /// An earlier run under this id was interrupted; its result is unknown.
    pub const INTERRUPTED: &str = "interrupted";
    pub const NOT_FOUND: &str = "not_found";
    /// The files in the job's `in` folder are not the ones the request names.
    pub const INPUT_MISMATCH: &str = "input_mismatch";
    pub const PROGRAM_MISSING: &str = "program_missing";
    pub const START_FAILED: &str = "start_failed";
    pub const STORAGE: &str = "storage";
    /// A removal holds the worker's gate: the worker did nothing.
    pub const CLOSED: &str = "worker_closed";
    /// A cancel for a job that is not running now (finished, interrupted, or
    /// not started): nothing was changed.
    pub const NOT_RUNNING: &str = "not_running";
    /// A clean for a job whose receipt is not finished (running, or
    /// interrupted with its result unknown): its folder is kept.
    pub const NOT_FINISHED: &str = "not_finished";
    pub const ALL: &[&str] = &[
        BAD_REQUEST,
        BAD_JOB_ID,
        DIGEST_MISMATCH,
        REQUEST_ID_REUSED,
        ALREADY_RUNNING,
        INTERRUPTED,
        NOT_FOUND,
        INPUT_MISMATCH,
        PROGRAM_MISSING,
        START_FAILED,
        STORAGE,
        CLOSED,
        NOT_RUNNING,
        NOT_FINISHED,
    ];
}

/// A job the worker is running right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningJob {
    pub job: String,
    pub started_at: u64,
}

/// The answer to `Request::Status`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerStatus {
    pub worker: String,
    pub hostname: String,
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
    pub gpus: Vec<GpuInfo>,
    /// False when `nvidia-smi` could not be run.
    pub gpu_query_ok: bool,
    pub jobs: Vec<RunningJob>,
    /// This worker build enters the admission gate (`gate.rs`) before it
    /// does anything, so a removal can see it running and keep it out.
    /// Absent (false) from a worker built before the gate existed, which
    /// reports the same version number: the bridge then asks for a repair
    /// instead of sending it anything.
    #[serde(default)]
    pub admission_gate: bool,
    /// `PROTOCOL` of this worker build; 0 (absent) from one built before
    /// whole inventories, owners and bound cancel and clean existed.
    #[serde(default)]
    pub protocol: u32,
    /// The `capability` names this worker build has. Empty (absent) from
    /// every build before the ninth pass, including the eighth pass's, which
    /// already retired cleaned ids but can't be told from the seventh's.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// The single JSON line that answers every request except `Run`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Status(WorkerStatus),
    Gpus { gpus: Vec<GpuInfo>, query_ok: bool },
    Done,
    Receipt { receipt: Receipt },
    Error { code: String },
}

/// An owner is an enrollment id: plain, and short enough that the largest
/// receipt stays inside `MAX_RECEIPT_LINE`. Empty is allowed in a run (a
/// request from before owners), never in a cancel or clean.
pub fn valid_owner(owner: &str) -> bool {
    owner.len() <= 128 && owner.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// A request id no other computer will make: `prefix` and 128 random bits.
/// Make it once, when the user starts the job, and keep it for every retry
/// and check of that job (a new id for a retry would be a second job). None
/// when `prefix` would not make a valid id (at most 31 plain characters).
pub fn unique_request_id(prefix: &str) -> Option<String> {
    let id = format!("{prefix}-{}", uuid::Uuid::new_v4().simple());
    (prefix.len() <= 31 && valid_job_id(&id)).then_some(id)
}

/// Job ids become folder names on the helper, so they are plain.
pub fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
/// A file name that needs no quoting anywhere: RTX Bridge's `plain` rule from
/// `Transport::file_copy_command` (transport.rs lines 1337-1343 at `dbc1e2c`).
pub fn plain_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && !text.starts_with(['-', '.'])
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// A file name that is safe to create on Windows from a helper's word: a
/// plain name that is not a device name (`CON`, `NUL`, `COM1`, with or
/// without an extension) and does not end in a dot, which Windows strips.
pub fn safe_file_name(text: &str) -> bool {
    if !plain_name(text) || text.ends_with('.') {
        return false;
    }
    let stem = text.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    !device
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ninth reviews: Cancel was sent without any check of the worker,
    /// and Clean checked the worker's status in one connection and cleaned
    /// in another, so a worker that lets a cleaned id be used again could
    /// receive either. Each now travels under a tag that the ninth pass's
    /// decoder (copied here exactly as it was) can't read: that worker, and
    /// every earlier one, refuses it as a bad request and does nothing.
    #[test]
    fn cancel_and_clean_go_under_tags_no_worker_before_this_one_can_decode() {
        #[derive(Debug, Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum NinthPass {
            Status,
            Gpu,
            Prepare { job: String, owner: String },
            Run { request_id: String },
            CancelJob { request_id: String, digest: String, owner: String },
            CleanJob { request_id: String, digest: String, owner: String },
            Result { request_id: String },
            Read { job: String, name: String, max_bytes: u64 },
        }
        let (request_id, digest, owner) = ("job-1".to_owned(), "d".repeat(64), "enrollment-1".to_owned());
        for sent in [
            Request::CancelRetiring { request_id: request_id.clone(), digest: digest.clone(), owner: owner.clone() },
            Request::CleanRetiring { request_id: request_id.clone(), digest: digest.clone(), owner: owner.clone() },
        ] {
            let line = serde_json::to_string(&sent).unwrap();
            assert!(serde_json::from_str::<NinthPass>(&line).is_err(), "an older worker can't read {line}");
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), sent, "this worker reads {line}");
        }
        // The old tags still mean what they meant (a newer worker accepts
        // them from an older bridge: it retires cleaned ids either way).
        let old = serde_json::to_string(&Request::CleanJob { request_id, digest, owner }).unwrap();
        assert!(serde_json::from_str::<NinthPass>(&old).is_ok());
        assert!(CAPABILITIES.contains(&capability::RETIRING_REQUESTS) && CAPABILITIES.contains(&capability::RETIRES_CLEANED_IDS));
    }

    #[test]
    fn file_names_from_a_helper_cannot_name_devices_or_trail_dots() {
        for good in ["frame_0001.jpg", "render.json", "console.txt", "com.txt", "COM10.txt", "nul-device.bin"] {
            assert!(safe_file_name(good), "{good}");
        }
        for bad in ["CON", "con.txt", "NUL", "nul.jpg", "PRN.png", "AUX", "COM1", "com9.dat", "LPT1.txt", "frame.", "frame.jpg.", "..", ".hidden", "a b", "a/b", "a:b"] {
            assert!(!safe_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn nvidia_smi_rows_parse_and_noise_is_skipped() {
        // Measured on RenderPC and on this laptop, 2026-11-24.
        let output = "0, NVIDIA GeForce RTX 4090, 24564, 3739, 610.88, 2, 41\r\n";
        assert_eq!(
            parse_nvidia_smi(output),
            vec![GpuInfo {
                index: 0,
                vendor: "nvidia".into(),
                name: "NVIDIA GeForce RTX 4090".into(),
                vram_total_mb: 24564,
                vram_used_mb: 3739,
                driver: "610.88".into(),
                utilization_pct: Some(2),
                temperature_c: Some(41),
            }]
        );
        assert_eq!(parse_nvidia_smi(output)[0].vram_free_mb(), 20825);
        let two = "0, NVIDIA RTX A6000, 49140, 12, 552.22, [N/A], [N/A]\n1, NVIDIA GeForce RTX 4090 Laptop GPU, 16376, 1809, 596.21, 7, 55\n";
        let gpus = parse_nvidia_smi(two);
        assert_eq!(gpus.len(), 2);
        assert_eq!((gpus[0].utilization_pct, gpus[0].temperature_c), (None, None));
        assert_eq!(gpus[1].index, 1);
        for noise in [
            "",
            "'nvidia-smi' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n",
            "NVIDIA-SMI has failed because it couldn't communicate with the NVIDIA driver.\n",
            "No devices were found\n",
            "0, , 1, 2, \n",
        ] {
            assert!(parse_nvidia_smi(noise).is_empty(), "{noise:?}");
        }
        // A name is shown, so it loses control characters.
        assert_eq!(parse_nvidia_smi("0, RTX\u{1b}[2J 4090, 1, 1, 1.0\n")[0].name, "RTX[2J 4090");
    }

    #[test]
    fn requests_and_events_are_one_tagged_json_object_per_line() {
        let spec = JobSpec {
            program: "C:\\tools\\python.exe".into(),
            args: vec!["{in}\\scene.py".into(), "--out".into(), "{out}".into()],
            cwd: None,
            env: BTreeMap::new(),
            timeout_s: Some(600),
        };
        let scene = InputFile {
            name: "scene.py".into(),
            size: 10,
            sha256: "aa".repeat(32),
        };
        let other = InputFile {
            name: "a.txt".into(),
            size: 1,
            sha256: "bb".repeat(32),
        };
        let digest = request_digest(&spec, &[scene.clone(), other.clone()]);
        assert_eq!(digest.len(), 64);
        assert_eq!(digest, request_digest(&spec, &[other.clone(), scene.clone()]), "input order does not matter");
        // The same arguments with a changed, added or removed input file are
        // a different request.
        let mut edited = scene.clone();
        edited.sha256 = "cc".repeat(32);
        assert_ne!(digest, request_digest(&spec, &[edited, other.clone()]));
        assert_ne!(digest, request_digest(&spec, std::slice::from_ref(&scene)));
        assert_ne!(digest, request_digest(&spec, &[]));
        let mut other = spec.clone();
        other.args.push("--frames".into());
        assert_ne!(digest, request_digest(&other, std::slice::from_ref(&scene)), "any change to the spec changes it");
        let run = Request::Run {
            request_id: "render-1".into(),
            digest: digest.clone(),
            spec: spec.clone(),
            inputs: vec![scene.clone()],
            gpu_index: Some(0),
            owner: "enrollment-1".into(),
        };
        let line = serde_json::to_string(&run).unwrap();
        assert!(line.starts_with(r#"{"op":"run","request_id":"render-1","digest":""#) && !line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), run);
        assert_eq!(serde_json::to_string(&Request::Status).unwrap(), r#"{"op":"status"}"#);
        assert_eq!(serde_json::to_string(&Control::Cancel).unwrap(), r#"{"op":"cancel"}"#);

        let progress = JobEvent::Progress {
            progress: Progress {
                frame: Some(3),
                total: Some(10),
                ..Progress::default()
            },
            elapsed_s: 1.5,
        };
        let line = serde_json::to_string(&progress).unwrap();
        assert_eq!(line, r#"{"event":"progress","frame":3,"total":10,"elapsed_s":1.5}"#);
        assert_eq!(serde_json::from_str::<JobEvent>(&line).unwrap(), progress);
        let body: Progress = serde_json::from_str(r#"{"frame":1,"total":10}"#).unwrap();
        assert_eq!((body.frame, body.total), (Some(1), Some(10)));

        let receipt = Receipt {
            request_id: "render-1".into(),
            digest,
            state: ReceiptState::Finished,
            started_at: 1,
            exit_code: Some(0),
            cancelled: false,
            timed_out: false,
            elapsed_s: 9.25,
            outputs: vec![OutputFile {
                name: "frame_0001.jpg".into(),
                size: 10,
                sha256: "ab".repeat(32),
            }],
            gpu_index: Some(0),
            gpu_process_seen: Some(true),
            inventory: Inventory::Complete,
            outputs_skipped: 0,
            owner: "enrollment-1".into(),
        };
        let finished = JobEvent::Finished {
            receipt: receipt.clone(),
            replayed: true,
        };
        let line = serde_json::to_string(&finished).unwrap();
        assert_eq!(serde_json::from_str::<JobEvent>(&line).unwrap(), finished);
        let reply = Reply::Receipt { receipt };
        let line = serde_json::to_string(&reply).unwrap();
        assert!(line.starts_with(r#"{"reply":"receipt""#));
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), reply);
        assert_eq!(serde_json::to_string(&Reply::Done).unwrap(), r#"{"reply":"done"}"#);
    }

    #[test]
    fn the_largest_finished_receipt_fits_the_last_word_limit_but_not_the_log_line_limit() {
        let receipt = |name_len: usize, size: u64| Receipt {
            request_id: "r".repeat(64),
            digest: "d".repeat(64),
            state: ReceiptState::Finished,
            started_at: u64::MAX,
            exit_code: Some(i32::MIN),
            cancelled: true,
            timed_out: true,
            elapsed_s: f64::MAX,
            outputs: (0..MAX_OUTPUTS)
                .map(|n| OutputFile {
                    name: format!("{n:0>name_len$}"),
                    size,
                    sha256: "ab".repeat(32),
                })
                .collect(),
            gpu_index: Some(u32::MAX),
            gpu_process_seen: Some(true),
            inventory: Inventory::Complete,
            outputs_skipped: u32::MAX,
            owner: "o".repeat(128),
        };
        let line = |receipt: Receipt| serde_json::to_vec(&JobEvent::Finished { receipt, replayed: true }).unwrap().len();
        // The fifth review's case: 2,000 files with 48-character names and
        // five-digit sizes. Its last word is longer than any other line the
        // app reads (`job.rs` MAX_LINE, 256 KiB).
        let typical = line(receipt(48, 99_999));
        assert!(typical > 256 * 1024, "{typical}");
        // The largest a worker can write: every field at its widest.
        let largest = line(receipt(128, u64::MAX));
        assert!(largest < MAX_RECEIPT_LINE / 2, "{largest}");
        assert!(valid_owner(&"a".repeat(128)) && valid_owner("") && valid_owner("pinned-1764000000-render-pc"));
        assert!(!valid_owner(&"a".repeat(129)) && !valid_owner("a b") && !valid_owner("a\"b"));
        // A receipt with no owner (written before owners) is bound by id and
        // digest alone, but nobody can claim it for a cancel or a clean.
        let mut old = receipt(8, 1);
        old.owner.clear();
        assert!(receipt_matches(&old, &old.request_id.clone(), &old.digest.clone(), "anyone"));
        assert!(!receipt_owned(&old, &old.request_id.clone(), &old.digest.clone(), ""));
        assert!(!receipt_owned(&old, &old.request_id.clone(), &old.digest.clone(), "anyone"));
        let mine = receipt(8, 1);
        assert!(receipt_owned(&mine, &mine.request_id, &mine.digest, &"o".repeat(128)));
        assert!(!receipt_matches(&mine, &mine.request_id, &mine.digest, "someone-else"));
        assert!(!receipt_owned(&mine, &mine.request_id, &"e".repeat(64), &"o".repeat(128)));
        // A receipt without the new fields reads as unproven, never complete.
        let bare = r#"{"request_id":"a","digest":"b","state":"finished","started_at":1}"#;
        let read: Receipt = serde_json::from_str(bare).unwrap();
        assert_eq!((read.inventory, read.owner.as_str()), (Inventory::Unproven, ""));
    }

    #[test]
    fn job_ids_and_file_names_are_plain() {
        assert!(valid_job_id("test-render_20261124-ab12"));
        // Ids two computers make for their first render in the same second
        // still differ: 128 random bits each, not a clock and a counter.
        let made: std::collections::BTreeSet<String> = (0..1000).map(|_| unique_request_id("test-render").unwrap()).collect();
        assert_eq!(made.len(), 1000);
        assert!(made.iter().all(|id| valid_job_id(id) && id.len() == "test-render-".len() + 32));
        assert_eq!(unique_request_id(&"x".repeat(32)), None);
        assert_eq!(unique_request_id("a b"), None);
        for bad in ["", "a b", "..", "-a", "_a", "a/b", "a\\b", "a&b", "a%b", &"x".repeat(65)] {
            assert!(!valid_job_id(bad), "{bad}");
        }
        for good in ["frame_0001.jpg", "scene.py", "rw-worker.new.exe"] {
            assert!(plain_name(good), "{good}");
        }
        for bad in ["", ".hidden", "-rf", "a b", "a/b", "..\\x", "a:b", "a\"b", "a%b", "con\n"] {
            assert!(!plain_name(bad), "{bad}");
        }
    }
}
