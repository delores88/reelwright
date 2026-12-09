//! Reelwright render helpers: other Windows PCs with NVIDIA RTX cards, reached
//! over the system OpenSSH client with a strict host-key pin.
//!
//! The connection model, host-key trust and error classification come from
//! RTX Bridge 0.6.4 (`delores88/nvidialink` at `dbc1e2c`, MIT, Ben Van Dorn /
//! DeloresAI). `PROVENANCE.md` at the repository root records every copied
//! piece. What Reelwright adds is in `probe`, `worker`, `job`, `transfer`,
//! `download`, `slots`, `net`, `board`, `acceptance` and `local`.
//!
//! `Bridge` is the one entry point the app uses. Everything it does blocks,
//! so the app calls it from worker threads, never from the interface thread.

pub mod acceptance;
pub mod blender_install;
pub mod board;
pub mod download;
pub mod error;
pub mod explain;
pub mod gate;
pub mod job;
mod legacy_install;
pub mod local;
pub mod net;
pub mod probe;
pub mod profile;
pub mod protocol;
pub mod remote;
pub mod slots;
pub mod ssh;
pub mod transfer;
pub mod trust;
pub mod worker;

use error::{BridgeError, ErrorKind, Result};
use profile::{HelperProfile, LocalFiles, PinnedKey, ProfileStore, SystemFiles};
use protocol::{GpuInfo, InputFile, JobEvent, JobSpec, Receipt, ReceiptState, Reply, Request, WorkerStatus, now, request_digest, safe_file_name, valid_job_id};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh::{Route, Tools};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

/// What the owner typed in "Add a helper".
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HelperDraft {
    pub name: String,
    /// A computer name, an address or a name from the owner's SSH configuration.
    pub target: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    /// A key-file reference (a path). Never the key.
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub lan_address: Option<String>,
    /// Have OpenSSH evaluate the full configuration, including any commands
    /// it names. Ordinary named entries are read as text without this option.
    #[serde(default)]
    pub import_alias: bool,
    /// The owner explicitly allows this helper's address to be a public one.
    #[serde(default)]
    pub allow_public: bool,
}

/// The draft with every blank filled in. Nothing here has touched a key file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedDraft {
    pub name: String,
    pub target: String,
    /// The IPv4 address every dial will go to.
    pub lan_address: String,
    pub user: String,
    pub port: u16,
    /// The key-file reference the owner typed: the right shape, on a disk in
    /// this computer. Whether the file exists is not looked at until after
    /// the fingerprint is confirmed.
    pub identity_file: Option<PathBuf>,
    /// Key-file references the imported alias names, in its order, each the
    /// right shape and on a local disk. The first that exists is used, and
    /// that is decided after the fingerprint is confirmed.
    pub identity_candidates: Vec<PathBuf>,
    /// The values above were read from the owner's SSH configuration.
    pub from_alias: bool,
    pub allow_public: bool,
}

/// What "Add a helper" shows before anything is trusted or saved.
#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub resolved: ResolvedDraft,
    pub key_type: String,
    /// For the owner to compare with the one read on the helper itself.
    pub fingerprint: String,
}

/// A helper as it is right now.
#[derive(Clone, Debug, Serialize)]
pub struct LiveStatus {
    pub helper_id: String,
    pub reachable: bool,
    pub gpus: Vec<GpuInfo>,
    /// The worker's own report, when it is installed and answered.
    pub worker: Option<WorkerStatus>,
    pub error: Option<BridgeError>,
    pub checked_at: u64,
}

/// One local file a job needs on the helper: `dir/name`.
#[derive(Clone, Debug)]
pub struct JobInput {
    pub dir: PathBuf,
    pub name: String,
}

/// How a job ended. The receipt has been bound to this request (helper,
/// request id and payload digest) before it is reported here.
#[derive(Clone, Debug, Serialize)]
pub struct JobReport {
    pub request_id: String,
    /// The GPU the job was given. None for a replayed result, whose
    /// receipt carries the GPU it ran on.
    pub gpu_index: Option<u32>,
    pub receipt: Receipt,
    /// The receipt is from an earlier session; nothing ran this time.
    pub replayed: bool,
    /// The worker confirmed a cancel that was requested in this session.
    pub cancel_confirmed: bool,
    /// Log lines dropped because the job wrote faster than they were read.
    pub dropped_logs: u64,
}

/// This computer's record of a job it sent, written before the job is sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub request_id: String,
    /// The helper's id when the job was sent, for display.
    pub helper_id: String,
    /// The enrollment the job is bound to (`HelperProfile::enrollment_id`).
    #[serde(default)]
    pub enrollment: String,
    /// `request_digest` of the spec and the input manifest.
    pub digest: String,
    #[serde(default)]
    pub inputs: Vec<InputFile>,
    pub submitted_at: u64,
    /// "submitted" (reserved, not yet sent), "dispatched" (the request may
    /// have reached the worker), "finished" or "unknown".
    pub state: String,
    #[serde(default)]
    pub receipt: Option<Receipt>,
    /// When the helper this job was sent to was removed from this computer.
    /// A retired job is kept for inspection and never resent or adopted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_at: Option<u64>,
}
impl LedgerEntry {
    /// Recorded before jobs were bound to an enrollment: nothing proves
    /// which computer it went to.
    pub fn is_unbound(&self) -> bool {
        self.enrollment.is_empty()
    }
    /// Move to `state` only if it says more about whether the job ran than
    /// the state already held (`rank`). Finished is terminal. The same state
    /// arriving with its receipt, where the record holds none for it (an
    /// "interrupted" refusal first, the interrupted receipt later), fills
    /// that gap. Returns whether anything changed.
    fn advance(&mut self, state: &str, receipt: Option<Receipt>) -> bool {
        if rank(state) > rank(&self.state) {
            self.state = state.to_owned();
            if receipt.is_some() {
                self.receipt = receipt;
            }
            return true;
        }
        if state == self.state && receipt.is_some() && !self.holds_receipt_for_state() {
            self.receipt = receipt;
            return true;
        }
        false
    }
    /// The record's receipt is one of its own state.
    fn holds_receipt_for_state(&self) -> bool {
        self.receipt.as_ref().is_some_and(|held| receipt_state(held) == self.state)
    }
}
fn receipt_state(receipt: &Receipt) -> &'static str {
    match receipt.state {
        ReceiptState::Finished => "finished",
        ReceiptState::Running => "running",
        ReceiptState::Interrupted => "interrupted",
    }
}
/// How much a job's recorded state says about whether it ran, lowest first.
/// A state this version does not know counts as unknown.
fn rank(state: &str) -> u8 {
    match state {
        "submitted" => 0,
        "dispatched" => 1,
        "running" => 3,
        "interrupted" => 4,
        "finished" => 5,
        _ => 2,
    }
}
/// The largest job record this computer reads. A record holds a job's
/// input list, bounded by the request line the worker reads
/// (`protocol::MAX_REQUEST_LINE`, 1 MiB), and at most one receipt, bounded
/// by `protocol::MAX_RECEIPT_LINE` (1 MiB): written compactly, the largest
/// record any job can have is under half of this. The writer refuses
/// anything larger (`ledger_bytes`), so a record written is always read.
const MAX_LEDGER_BYTES: u64 = 4 * 1024 * 1024;

/// A helper as the host is given it: `enrollment` always holds the identity
/// its jobs and removal are bound to (`HelperProfile::enrollment_id`). A
/// helper saved before enrollments existed has none stored, and its derived
/// one is what `remove_helper_enrolled` compares; handing the host the empty
/// stored field made every removal of it look like a replaced helper.
fn shown(mut helper: HelperProfile) -> HelperProfile {
    helper.enrollment = helper.enrollment_id();
    helper
}

/// A job record as it is written: compact, and never larger than the reader
/// reads.
fn ledger_bytes(entry: &LedgerEntry) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(entry)?;
    if bytes.len() as u64 > MAX_LEDGER_BYTES {
        return Err(BridgeError::local("That job's record would be larger than Reelwright keeps, so it wasn't recorded or sent."));
    }
    Ok(bytes)
}
/// The run request for this job fits the one line the worker reads. Checked
/// before the job is recorded, so nothing is recorded or sent for a job the
/// worker could never read.
fn request_fits(request_id: &str, digest: &str, spec: &JobSpec, manifest: &[InputFile], owner: &str) -> Result<()> {
    let line = serde_json::to_vec(&Request::Run {
        request_id: request_id.to_owned(),
        digest: digest.to_owned(),
        spec: spec.clone(),
        inputs: manifest.to_vec(),
        gpu_index: Some(u32::MAX),
        owner: owner.to_owned(),
    })?;
    if line.len() + 1 > protocol::MAX_REQUEST_LINE {
        return Err(BridgeError::invalid(
            "This job names more input files, or longer settings, than a helper's worker reads in one request, so nothing was recorded or sent.",
            "Put the inputs in fewer files (an archive, for example), then start the job again.",
        ));
    }
    Ok(())
}

/// What `Bridge::remove_helper` did.
#[derive(Clone, Debug, Serialize)]
pub struct RemovalReport {
    /// The worker removal on the helper, when one was asked for and a worker
    /// was installed (or an install wasn't confirmed). `leftover`: a file
    /// that was in use stayed behind in Reelwright's folder on the helper;
    /// `kept`: where files someone had left in the worker program's place
    /// are kept there, whole. Both can be true at once.
    pub worker: Option<worker::Removed>,
    /// Jobs this computer had sent to the helper, now retired.
    pub retired_jobs: usize,
}

/// What the first recovery pass of this process found (`Bridge::open`).
static STARTUP_RECOVERY: std::sync::OnceLock<download::Recovery> = std::sync::OnceLock::new();

#[derive(Clone)]
pub struct Bridge {
    root: PathBuf,
    tools: Tools,
    profiles: ProfileStore,
    slots: slots::SlotStore,
    files: Arc<dyn LocalFiles>,
}

fn expand_home(path: &str) -> Option<String> {
    if path.contains('%') {
        return None;
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => Some(format!("{}\\{rest}", std::env::var("USERPROFILE").ok()?)),
        None => Some(path.to_owned()),
    }
}
fn changed_job() -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        "That job was changed after it was first sent",
        "A job with this name was already sent with different contents or to another helper, so nothing new was sent and the earlier job is unchanged.",
        "Start it as a new job.",
    )
}
fn historical() -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        "That job is from an earlier version of Reelwright",
        "It was sent before jobs were tied to one enrolled helper, so Reelwright can't prove which computer ran it. Its record is kept on this computer, but no result is accepted for it and it won't be sent again.",
        "Start it as a new job.",
    )
}
fn never_sent(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        format!("That job never reached {name}"),
        format!("Reelwright set the job aside for {name} but never sent it, so it did not run there."),
        "Start it again.",
    )
}
fn in_use(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::GpuBusy,
        format!("Reelwright is using {name} right now"),
        format!("Another operation on {name} is still in progress."),
        "Wait for it to finish, then try again.",
    )
}
fn replaced(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::InvalidInput,
        format!("{name} was replaced before it could be removed"),
        format!("The helper you asked to remove was removed and another computer was added as {name} meanwhile, so nothing was removed or changed."),
        format!("Check the list, then remove {name} again if that is what you want."),
    )
}
/// Install or Repair worker was asked for one enrollment and the id names
/// another by now: nothing was dialed or installed.
fn replaced_install(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::InvalidInput,
        format!("{name} was replaced before the worker could be installed"),
        format!("The helper you chose was removed and another computer was added as {name} meanwhile, so nothing was installed or changed on either."),
        format!("Check the list, then install the worker on {name} again if that is what you want."),
    )
}
/// The intent to install couldn't be saved on this computer first, so the
/// install never started: without it, a stop part way could leave a worker
/// on the helper that nothing here knows to remove.
fn install_intent_unsaved(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::Local,
        format!("Reelwright couldn't get ready to install the worker on {name}"),
        format!("Before it puts a worker on {name}, Reelwright saves that it is doing so, so that removing {name} later always takes that worker off. That couldn't be saved on this computer (its settings file may be open in another program, or the disk is full), so nothing was sent to {name}."),
        "Close any program that may have Reelwright's settings open, then try again.",
    )
}
/// A send to a helper whose last install or repair wasn't confirmed: the
/// worker there may not be the one this computer last checked.
fn worker_unconfirmed(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} isn't confirmed"),
        format!("The last install or repair on {name} didn't finish with Reelwright's check, so the worker there may not be the one Reelwright last checked. Nothing was sent."),
        format!("Choose Repair worker on {name}, then try again."),
    )
}
fn check_worker_intent(helper: &HelperProfile) -> Result<()> {
    if helper.worker_unconfirmed.is_some() {
        return Err(worker_unconfirmed(&helper.name));
    }
    Ok(())
}
fn removal_unfinished(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::GpuBusy,
        format!("{name} is being removed"),
        format!("A removal of {name} from this computer started and hasn't finished, so Reelwright didn't start anything there."),
        format!("Remove {name} again to finish it."),
    )
}
fn profile_missing() -> BridgeError {
    BridgeError::invalid("That helper is no longer saved.", "Add it again from Machines.")
}
fn not_seen_finished(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        format!("This computer hasn't seen that job finish on {name}"),
        format!("Reelwright cleans up a job's folder on {name} only once it holds that job's finished result, so nothing was deleted."),
        "Choose Check result first.",
    )
}
/// The answer to a retiring cancel or clean (`Request::CancelRetiring`,
/// `Request::CleanRetiring`). A worker that couldn't decode it is one from
/// before cleaned ids were retired for good, or before those requests: it
/// did nothing, and it gets the same Repair card a status check gives it.
fn retiring_answer(name: &str, reply: Reply) -> Result<()> {
    match reply {
        Reply::Done => Ok(()),
        Reply::Error { code } if code == protocol::codes::BAD_REQUEST => Err(worker::failed(
            name,
            &format!("{name} has an older worker that this version of Reelwright doesn't use. It couldn't read the request, so it didn't act on it."),
        )),
        Reply::Error { code } => Err(worker::coded(name, &code)),
        _ => Err(worker::coded(name, "")),
    }
}
fn no_record(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        "This computer has no record of that job",
        format!("Reelwright only accepts a result for a job it sent itself, and it has no note of sending this one to {name}."),
        "Start the job again.",
    )
}

impl Bridge {
    /// The bridge under this account's `%LOCALAPPDATA%\Reelwright\bridge`.
    /// The first time in a process, results whose publication a stopped
    /// process left half done are put right (`recover_results`), and what
    /// that pass could not settle is kept for the host (`startup_recovery`).
    pub fn open() -> Result<Self> {
        static RECOVERED: std::sync::Once = std::sync::Once::new();
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| BridgeError::local("Windows didn't say where this account keeps app data."))?;
        let bridge = Self::at(&base.join("Reelwright").join("bridge"));
        RECOVERED.call_once(|| {
            let _ = STARTUP_RECOVERY.set(bridge.recover_results());
        });
        Ok(bridge)
    }
    /// What recovery did when the bridge was first opened in this process,
    /// including every results folder it could not settle (an unreadable
    /// journal, a conflict, a blocked restore or clean-up). The host shows
    /// these; none of them is deleted or guessed at. None before `open`.
    pub fn startup_recovery() -> Option<download::Recovery> {
        STARTUP_RECOVERY.get().cloned()
    }
    /// Settle every replacement of a results folder that a stopped process
    /// left half done, anywhere below the data folder (`download::recover_all`):
    /// the previous set is put back, or the new set, identified file by file
    /// by its digests, kept and the previous one cleared. Returns what was
    /// settled and what is still waiting, each kept as it is.
    pub fn recover_results(&self) -> download::Recovery {
        download::recover_all(&self.data_root())
    }
    pub fn at(root: &Path) -> Self {
        Self::with_files(root, Arc::new(SystemFiles))
    }
    /// A bridge whose only access to key-file paths goes through `files`.
    pub fn with_files(root: &Path, files: Arc<dyn LocalFiles>) -> Self {
        Self {
            root: root.to_path_buf(),
            tools: Tools::system(),
            profiles: ProfileStore::new(root),
            slots: slots::SlotStore::new(root),
            files,
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Every saved helper, as the host shows it: each with the enrollment
    /// its removal and jobs are bound to (`shown`).
    pub fn helpers(&self) -> Result<Vec<HelperProfile>> {
        Ok(self.profiles.list()?.into_iter().map(shown).collect())
    }
    pub fn helper(&self, id: &str) -> Result<HelperProfile> {
        self.profiles.get(id).map(shown)
    }
    pub fn this_computer(&self) -> local::LocalMachine {
        local::this_computer(&self.root)
    }

    /// Fill in a draft, before anything is trusted. What this does and does
    /// not touch:
    /// - **Key files: nothing.** A key-file reference is judged by its text
    ///   and by what kind of drive its letter is. No path is looked up, so a
    ///   network path can never make this computer contact a file server.
    /// - **The owner's SSH configuration:** for a name, look for a static
    ///   entry. Only an explicit import runs OpenSSH's config evaluator.
    ///   Literal addresses skip both lookups.
    /// - **The network:** one name lookup, when the target is a name.
    /// - **The address policy** (`net.rs`) is applied to the resolved address.
    pub fn resolve_draft(&self, draft: &HelperDraft) -> Result<ResolvedDraft> {
        let name = error::display_text(&draft.name, 64);
        if name.is_empty() || name.chars().count() > 40 {
            return Err(BridgeError::invalid(
                "A helper needs a name of up to 40 characters.",
                "Give it a short name, like the computer's own name.",
            ));
        }
        let target = draft.target.trim();
        profile::validate_plain(target)?;
        let given = |value: &Option<String>| value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let literal = target.parse::<Ipv4Addr>().is_ok();
        let alias = if literal {
            None
        } else if draft.import_alias {
            let route = ssh::alias_route(&self.tools, target);
            if route.hostname.is_none() {
                return Err(BridgeError::invalid(
                    format!("Your SSH configuration has no entry called {target} with an address."),
                    "Check the name, or turn off \"Read it from my SSH config\" and enter the address and account here.",
                ));
            }
            Some(route)
        } else {
            ssh::static_alias(target)
        };
        if alias.as_ref().is_some_and(|route| !route.direct) {
            return Err(BridgeError::new(
                ErrorKind::UnsupportedHelper,
                format!("{target} is reached through another computer"),
                "Your SSH settings send this name through another computer or a particular network connection. Reelwright connects to helpers directly.",
                "Enter the helper's own address instead.",
            ));
        }
        let host = given(&draft.lan_address)
            .or_else(|| alias.as_ref().and_then(|a| a.hostname.clone()))
            .unwrap_or_else(|| target.to_owned());
        let port = draft.port.or(alias.as_ref().and_then(|a| a.port)).unwrap_or(22);
        if port == 0 {
            return Err(BridgeError::invalid("The SSH port can't be zero.", "Leave the port empty to use the usual one (22)."));
        }
        let address = trust::resolve(&host, port)?;
        net::check(address, draft.allow_public)?;
        net::refuse_own_address(address)?;
        let user = given(&draft.user)
            .or_else(|| alias.as_ref().and_then(|a| a.user.clone()))
            .ok_or_else(|| {
                BridgeError::invalid(
                    "Reelwright needs to know which account to sign in to on the helper.",
                    "Enter the Windows account name. If this name uses advanced SSH settings, select the SSH config option.",
                )
            })?;
        profile::validate_user(&user)?;
        let identity_file = match given(&draft.identity_file) {
            Some(text) => {
                let text = expand_home(&text).ok_or_else(|| {
                    BridgeError::invalid("That key file path can't be used.", "Type the whole path, without percent signs.")
                })?;
                Some(profile::key_reference_eligible(self.files.as_ref(), &text)?)
            }
            None => None,
        };
        let identity_candidates = match (&identity_file, &alias) {
            (None, Some(alias)) => alias
                .identity_files
                .iter()
                .filter_map(|path| expand_home(path))
                .filter_map(|path| profile::key_reference_eligible(self.files.as_ref(), &path).ok())
                .collect(),
            _ => Vec::new(),
        };
        Ok(ResolvedDraft {
            name,
            target: target.to_owned(),
            lan_address: address.to_string(),
            user,
            port,
            identity_file,
            identity_candidates,
            from_alias: alias.is_some(),
            allow_public: draft.allow_public,
        })
    }

    /// Step 1 of adding a helper: read the identity it presents, without
    /// signing in, running anything on it, trusting or saving anything.
    pub fn preview(&self, draft: &HelperDraft) -> Result<Preview> {
        let resolved = self.resolve_draft(draft)?;
        self.refuse_duplicate(&resolved, &self.profiles.list()?)?;
        let blob = trust::observe(&self.tools, &self.root, &resolved.lan_address, resolved.port)?;
        Ok(Preview {
            resolved,
            key_type: "ssh-ed25519".into(),
            fingerprint: trust::fingerprint(&blob)?,
        })
    }
    fn refuse_duplicate(&self, resolved: &ResolvedDraft, saved: &[HelperProfile]) -> Result<()> {
        if let Some(existing) = saved
            .iter()
            .find(|h| h.lan_address == resolved.lan_address && h.port == resolved.port)
        {
            return Err(BridgeError::invalid(
                format!("{} is already added as {}. Each computer only needs adding once.", resolved.lan_address, existing.name),
                "Use its card in the list, or remove it first.",
            ));
        }
        if saved.iter().any(|h| h.name.eq_ignore_ascii_case(&resolved.name)) {
            return Err(BridgeError::invalid(
                format!("Another helper is already called {}.", resolved.name),
                "Give this one a different name.",
            ));
        }
        Ok(())
    }

    /// Step 2: trust the helper whose fingerprint the owner confirmed. The
    /// helper is observed again here, and anything but that exact identity
    /// saves nothing. This check is the backend's; it does not depend on
    /// what the interface enabled or disabled. (What the backend cannot
    /// know is whether a person really compared the fingerprint: that
    /// gesture comes from the app's own window, which is trusted for it.)
    pub fn trust(&self, draft: &HelperDraft, confirmed_fingerprint: &str) -> Result<HelperProfile> {
        let resolved = self.resolve_draft(draft)?;
        self.refuse_duplicate(&resolved, &self.profiles.list()?)?;
        let blob = trust::observe(&self.tools, &self.root, &resolved.lan_address, resolved.port)?;
        self.trust_observed(&resolved, &blob, confirmed_fingerprint)
    }

    /// Save a helper whose key was just observed, as one transaction.
    fn trust_observed(&self, resolved: &ResolvedDraft, blob: &str, confirmed_fingerprint: &str) -> Result<HelperProfile> {
        trust::with_confirmed_host(blob, confirmed_fingerprint.trim(), |fingerprint| {
            // Only now, with the identity confirmed, is a key file looked at.
            let identity_file = match &resolved.identity_file {
                Some(path) if profile::key_reference_present(self.files.as_ref(), path) => Some(path.clone()),
                Some(_) => {
                    return Err(BridgeError::invalid(
                        "There is no key file at that path.",
                        "Check the path, or leave it empty to use your account's default SSH key.",
                    ));
                }
                None => resolved
                    .identity_candidates
                    .iter()
                    .find(|path| profile::key_reference_present(self.files.as_ref(), path))
                    .cloned(),
            };
            // Under the registry lock: reserve an id, stage this helper's pin
            // and profile in a folder made for this attempt alone, then write
            // the registry. A failure removes that one folder and nothing else.
            self.profiles.add_trusted(|saved| {
                self.refuse_duplicate(resolved, saved)?;
                let mut taken: Vec<String> = saved.iter().map(|h| h.id.clone()).collect();
                let (id, staged) = loop {
                    let id = profile::slug(&resolved.name, &taken);
                    match trust::stage_helper_dir(&self.root, &id)? {
                        Some(dir) => break (id, dir),
                        // A folder with no registry row: not ours to reuse.
                        None => taken.push(id),
                    }
                };
                let helper = HelperProfile {
                    id,
                    name: resolved.name.clone(),
                    target: resolved.target.clone(),
                    lan_address: resolved.lan_address.clone(),
                    user: resolved.user.clone(),
                    port: resolved.port,
                    identity_file,
                    host_key: PinnedKey {
                        key_type: "ssh-ed25519".into(),
                        fingerprint: fingerprint.to_owned(),
                        pinned_at: now(),
                    },
                    signed_in_at: None,
                    os: None,
                    gpus: Vec::new(),
                    worker: None,
                    blender_python: None,
                    vram_reserve_mb: profile::default_reserve(),
                    max_slots_per_gpu: profile::default_slots(),
                    allow_public_address: resolved.allow_public,
                    enrollment: uuid::Uuid::new_v4().simple().to_string(),
                    added_at: now(),
                    removing_since: None,
                    worker_unconfirmed: None,
                };
                let written = profile::validate(&helper)
                    .and_then(|_| trust::write_pin(&self.root, &helper, blob))
                    .and_then(|_| trust::write_profile(&self.root, &helper).map(|_| ()));
                if let Err(error) = written {
                    let _ = fs::remove_dir_all(&staged);
                    return Err(error);
                }
                Ok((helper, staged))
            })
        })
    }

    /// The pinned route to a saved helper, checked every time before a dial:
    /// the saved address must be a literal address the policy allows, and the
    /// helper's pin must be on disk. The profile is rewritten from the saved
    /// settings, so it can never drift from them; the pin is only ever
    /// written by `trust`.
    fn route(&self, helper: &HelperProfile) -> Result<Route> {
        let address: Ipv4Addr = helper.lan_address.parse().map_err(|_| {
            BridgeError::invalid(
                format!("{}'s saved address isn't an IPv4 address.", helper.name),
                "Remove it and add it again.",
            )
        })?;
        net::check(address, helper.allow_public_address)?;
        net::refuse_own_address(address)?;
        if let Some(key) = &helper.identity_file {
            // A saved key reference is checked again before every use, by
            // the same rules as when it was first accepted: on a disk in
            // this computer, with no link on the way to it.
            let eligible = profile::key_reference_eligible(self.files.as_ref(), &key.to_string_lossy()).is_ok();
            if !eligible || !profile::key_reference_present(self.files.as_ref(), key) {
                return Err(BridgeError::new(
                    ErrorKind::KeyFile,
                    "Your key file can't be used",
                    format!("The key file saved for {} is no longer an ordinary file on a disk in this computer.", helper.name),
                    format!("Remove {} and add it again with a key file kept on this computer.", helper.name),
                ));
            }
        }
        let route = trust::write_profile(&self.root, helper)?;
        if !route.known_hosts.is_file() {
            return Err(BridgeError::new(
                ErrorKind::NotTrusted,
                format!("{}'s identity isn't confirmed", helper.name),
                "Its saved identity is missing from this computer, so Reelwright won't connect to it.",
                format!("Remove {} and add it again to confirm its fingerprint.", helper.name),
            ));
        }
        Ok(route)
    }

    /// This computer's use of one enrolled helper, as a lock the operating
    /// system holds (released if the process dies). Everything that dials a
    /// helper or sends it a job holds it shared. Installing or removing
    /// the worker, or forgetting the helper, holds it exclusively.
    fn helper_lock(&self, helper: &HelperProfile, exclusive: bool) -> Result<fs::File> {
        let dir = self.root.join("locks");
        fs::create_dir_all(&dir)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(dir.join(Self::helper_lock_name(helper)))?;
        let taken = if exclusive {
            fs2::FileExt::try_lock_exclusive(&lock)
        } else {
            fs2::FileExt::try_lock_shared(&lock)
        };
        taken.map_err(|_| in_use(&helper.name))?;
        Ok(lock)
    }
    fn helper_lock_name(helper: &HelperProfile) -> String {
        let digest = format!("{:x}", Sha256::digest(helper.enrollment_id().as_bytes()));
        format!("helper-{}.lock", &digest[..32])
    }
    /// A saved helper, held for use: the shared lock, then the profile read
    /// again, so a helper forgotten meanwhile is never dialed, and one whose
    /// removal is under way or did not finish is never dialed either.
    fn using(&self, id: &str) -> Result<(HelperProfile, fs::File)> {
        self.using_as(id, None, false)
    }
    /// Compare the displayed enrollment before and after taking its OS
    /// lock. An install needs exclusive access until its outcome is saved.
    fn using_as(&self, id: &str, expected: Option<&str>, install: bool) -> Result<(HelperProfile, fs::File)> {
        let changed = |name: &str| {
            if install {
                replaced_install(name)
            } else if expected.is_some() {
                BridgeError::invalid("The selected helper has changed.", "Choose the helper again from Machines.")
            } else {
                profile_missing()
            }
        };
        let first = self.profiles.get(id)?;
        if expected.is_some_and(|enrollment| enrollment != first.enrollment_id()) {
            return Err(changed(&first.name));
        }
        let lock = self.helper_lock(&first, install)?;
        let helper = self.profiles.get(id)?;
        if helper.enrollment_id() != first.enrollment_id() {
            return Err(changed(&helper.name));
        }
        if helper.removing_since.is_some() {
            return Err(removal_unfinished(&helper.name));
        }
        Ok((helper, lock))
    }
    /// A saved helper, held exclusively for a step that removes something:
    /// the profile is read, that enrollment's lock taken, and the profile
    /// read again under it. If the id now names a different enrollment (the
    /// helper was removed and another added under the same name meanwhile),
    /// nothing is done to it: it is not the helper that was asked for. With
    /// `expected`, the caller names the enrollment it means.
    fn sole(&self, id: &str, expected: Option<&str>) -> Result<(HelperProfile, fs::File)> {
        let first = self.profiles.get(id)?;
        if expected.is_some_and(|enrollment| enrollment != first.enrollment_id()) {
            return Err(replaced(&first.name));
        }
        #[cfg(test)]
        tests::before_sole_lock();
        let lock = self.helper_lock(&first, true)?;
        let helper = self.profiles.get(id)?;
        if helper.enrollment_id() != first.enrollment_id() {
            return Err(replaced(&helper.name));
        }
        Ok((helper, lock))
    }

    /// Test the connection: sign in and find out what the helper runs.
    pub fn test(&self, id: &str) -> Result<(HelperProfile, probe::SignIn)> {
        let (helper, _in_use) = self.using(id)?;
        let route = self.route(&helper)?;
        let signed_in = probe::sign_in(&self.tools, &route, &helper.name)?;
        let os = signed_in.os.clone();
        let helper = self.profiles.update_enrolled(id, &helper.enrollment_id(), |h| {
            h.signed_in_at = Some(now());
            h.os = Some(os);
        })?;
        Ok((shown(helper), signed_in))
    }

    /// Detect the helper's NVIDIA GPUs.
    pub fn detect_gpu(&self, id: &str) -> Result<HelperProfile> {
        let (helper, _in_use) = self.using(id)?;
        let route = self.route(&helper)?;
        let gpus = probe::gpus(&self.tools, &route, &helper.name)?;
        self.profiles.update_enrolled(id, &helper.enrollment_id(), |h| h.gpus = gpus).map(shown)
    }

    /// Install the worker, or repair it by installing it again, on the
    /// enrollment the caller showed the owner (`HelperProfile::enrollment`):
    /// compared before anything is held or dialed and again under the hold,
    /// so if the id names another enrollment by now (the helper was removed
    /// and another added under its name), nothing is dialed or installed.
    /// The shell is checked here, every time: the install steps are written
    /// for cmd.exe, and this does not rely on a connection test having been
    /// run first.
    pub fn install_worker(&self, id: &str, enrollment: &str, local_exe: &Path) -> Result<HelperProfile> {
        self.install_worker_with(id, enrollment, |helper| {
            let route = self.route(helper)?;
            probe::require_cmd(&self.tools, &route, &helper.name)?;
            worker::install(&self.tools, &route, &helper.name, local_exe)
        })
    }
    fn install_worker_with(&self, id: &str, enrollment: &str, install: impl FnOnce(&HelperProfile) -> Result<profile::WorkerState>) -> Result<HelperProfile> {
        let (helper, _exclusive) = self.using_as(id, Some(enrollment), true)?;
        self.install_as(id, &helper, || install(&helper))
    }
    /// One install on `helper`, which the caller holds: **the intent first**,
    /// then the install, then what it ended with.
    ///
    /// Before anything is sent that could put a worker on the helper, the
    /// enrollment's row is marked `worker_unconfirmed` (kept if it already
    /// was) and that is saved durably; if it can't be, nothing is sent
    /// (`install_intent_unsaved`). So whatever happens next (this computer
    /// stops, the answer is lost, the receipt can't be saved), the saved row
    /// says a worker may be there, and a full Remove takes it off. The mark
    /// stays until a confirmed install is saved, or a removal of the worker
    /// goes through. Only a failure that proves nothing was put in place
    /// (the helper refused before promoting, or the upload failed) takes a
    /// mark this install made back off; one that was there before stays.
    fn install_as(&self, id: &str, helper: &HelperProfile, install: impl FnOnce() -> Result<profile::WorkerState>) -> Result<HelperProfile> {
        let mut made = None;
        self.profiles
            .update_enrolled(id, &helper.enrollment_id(), |h| {
                if h.worker_unconfirmed.is_none() {
                    let stamp = now();
                    h.worker_unconfirmed = Some(stamp);
                    made = Some(stamp);
                }
            })
            .map_err(|error| if error.kind == ErrorKind::InvalidInput { replaced_install(&helper.name) } else { install_intent_unsaved(&helper.name) })?;
        self.record_install(id, helper, install(), made)
    }
    /// Save what an install ended with. Only an install whose last check
    /// confirmed this computer's program in place (`worker::install_on`) is
    /// saved, with whether a rollback copy is still waiting to be deleted,
    /// and only that clears `worker_unconfirmed`. A changed program, a lost
    /// last answer or any other failure saves no receipt: the expected digest
    /// is never recorded for a worker nobody confirmed, and an earlier
    /// receipt is kept only beside the mark, which the screen shows first
    /// and which refuses new sends (`submit`) until a repair is confirmed.
    ///
    /// `made`: the mark this install set (`install_as`). A failure that
    /// proves nothing was put in place takes it off again, only if it is
    /// still that mark; an unconfirmed failure, or a receipt that can't be
    /// saved, leaves it.
    fn record_install(&self, id: &str, helper: &HelperProfile, installed: Result<profile::WorkerState>, made: Option<u64>) -> Result<HelperProfile> {
        let state = match installed {
            Ok(state) => state,
            Err(error) => {
                if !error.install_unconfirmed()
                    && let Some(stamp) = made
                {
                    let _ = self.profiles.update_where(id, |h| h.enrollment_id() == helper.enrollment_id() && h.worker_unconfirmed == Some(stamp), |h| h.worker_unconfirmed = None);
                }
                return Err(error);
            }
        };
        self.profiles
            .update_enrolled(id, &helper.enrollment_id(), |h| {
                h.worker = Some(state);
                h.worker_unconfirmed = None;
            })
            .map(shown)
    }

    /// Remove the worker from the helper, after the same shell check, for
    /// the enrollment the caller showed the owner (`HelperProfile::
    /// enrollment`): it is compared before anything is held and again under
    /// the hold, so if the id names another enrollment by now (the helper was
    /// removed and another added under its name), nothing is dialed or
    /// changed. This computer holds the helper exclusively meanwhile, so none
    /// of its own jobs, checks or copies can be under way or start; on the
    /// helper, the removal itself refuses while any worker process is alive.
    /// Returns how the removal ended (files someone left in the program's
    /// place are kept on the helper, never deleted, and named:
    /// `Removed::kept`).
    pub fn remove_worker(&self, id: &str, enrollment: &str) -> Result<(HelperProfile, worker::Removed)> {
        let (helper, _sole) = self.sole(id, Some(enrollment))?;
        let removed = self.remove_worker_held(&helper)?;
        let helper = self
            .profiles
            .update_enrolled(id, &helper.enrollment_id(), |h| {
                h.worker = None;
                h.worker_unconfirmed = None;
            })
            .map(shown)?;
        Ok((helper, removed))
    }
    fn remove_worker_held(&self, helper: &HelperProfile) -> Result<worker::Removed> {
        let route = self.route(helper)?;
        probe::require_cmd(&self.tools, &route, &helper.name)?;
        worker::remove(&self.tools, &route, &helper.name)
    }

    /// Forget a helper on this computer: its settings, pin and profile, its
    /// slot records, and every job this computer sent it, which is retired:
    /// kept for inspection, never resent, and no result for it is accepted
    /// again. Refused while this computer is using the helper. The worker on
    /// the helper is removed separately (`remove_helper` does both).
    pub fn forget(&self, id: &str) -> Result<()> {
        let (helper, sole) = self.sole(id, None)?;
        self.forget_held(&helper)?;
        drop(sole);
        let _ = fs::remove_file(self.root.join("locks").join(Self::helper_lock_name(&helper)));
        Ok(())
    }
    /// Forget `helper`, which the caller holds exclusively. Every step is
    /// bound to this one enrollment:
    /// 1. its row is marked as being removed, only if the row is still this
    ///    enrollment (from here nothing dials it);
    /// 2. its jobs are retired, and its pin, generated profile and slot
    ///    records deleted. While the marked row exists no other enrollment
    ///    can be given this id, so these per-id folders are this one's;
    /// 3. only then the row is deleted, again only if it is this enrollment.
    ///
    /// If a step in 2 fails the row stays, marked, and is listed: removing
    /// it again by its id finishes the job.
    fn forget_held(&self, helper: &HelperProfile) -> Result<usize> {
        let enrollment = helper.enrollment_id();
        self.profiles
            .update_where(&helper.id, |h| h.enrollment_id() == enrollment, |h| {
                h.removing_since.get_or_insert_with(now);
            })?
            .ok_or_else(|| replaced(&helper.name))?;
        let retired = self.retire_jobs(helper)?;
        trust::forget(&self.root, &helper.id)?;
        match fs::remove_dir_all(self.root.join("slots").join(&helper.id)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        if !self.profiles.remove_enrolled(&helper.id, &enrollment)? {
            return Err(replaced(&helper.name));
        }
        Ok(retired)
    }

    /// Remove a helper: take the worker off it when asked (and installed, or
    /// left by an install that wasn't confirmed: `worker_unconfirmed`), then
    /// forget it here, as one operation that holds the helper exclusively
    /// throughout. Whether a worker is installed is read under that hold, so
    /// an install that finished just before is not skipped.
    /// If the worker cannot be removed the helper stays saved, so the owner
    /// is never left with a worker they can no longer reach from here.
    ///
    /// What this can and cannot revoke: Reelwright never adds anything to
    /// the helper's sign-in settings (the owner's SSH key was authorized
    /// there by the owner), so that key keeps working for the owner's own
    /// SSH until they remove it on the helper. What Reelwright owns is gone:
    /// the pinned identity and generated profile (nothing here can dial the
    /// helper any more), the worker and every job file on the helper, and
    /// the jobs' standing on this computer.
    pub fn remove_helper(&self, id: &str, remove_worker: bool) -> Result<RemovalReport> {
        self.remove_helper_as(id, None, remove_worker)
    }
    /// `remove_helper`, for the enrollment the caller showed the owner
    /// (`HelperProfile::enrollment`). If the id names another enrollment by
    /// now, nothing is removed.
    pub fn remove_helper_enrolled(&self, id: &str, enrollment: &str, remove_worker: bool) -> Result<RemovalReport> {
        self.remove_helper_as(id, Some(enrollment), remove_worker)
    }
    fn remove_helper_as(&self, id: &str, expected: Option<&str>, remove_worker: bool) -> Result<RemovalReport> {
        let (helper, sole) = self.sole(id, expected)?;
        // A worker this computer recorded, or one an install put in place and
        // never confirmed: either may be on the helper.
        let worker = if remove_worker && (helper.worker.is_some() || helper.worker_unconfirmed.is_some()) {
            let removed = self.remove_worker_held(&helper)?;
            // Recorded at once, for this enrollment only, so a later step
            // that fails leaves a record that matches the helper.
            self.profiles.update_enrolled(id, &helper.enrollment_id(), |h| {
                h.worker = None;
                h.worker_unconfirmed = None;
            })?;
            Some(removed)
        } else {
            None
        };
        let retired_jobs = self.forget_held(&helper)?;
        drop(sole);
        let _ = fs::remove_file(self.root.join("locks").join(Self::helper_lock_name(&helper)));
        Ok(RemovalReport { worker, retired_jobs })
    }

    pub fn set_blender_python(&self, id: &str, path: Option<String>) -> Result<HelperProfile> {
        let enrollment = self.profiles.get(id)?.enrollment_id();
        self.set_blender_python_enrolled(id, &enrollment, path)
    }
    /// Save Blender's path only for the enrollment whose settings the caller opened.
    pub fn set_blender_python_enrolled(&self, id: &str, enrollment: &str, path: Option<String>) -> Result<HelperProfile> {
        let (_helper, _in_use) = self.using_as(id, Some(enrollment), false)?;
        let path = path.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty());
        if let Some(path) = &path {
            profile::validate_remote_program(path)?;
        }
        self.profiles.update_enrolled(id, enrollment, |h| h.blender_python = path).map(shown)
    }

    /// One dial for the list's live status: the worker's report when it is
    /// installed, otherwise the direct GPU query. Nothing is dialed while
    /// the helper is being removed. The helper stays held until what was
    /// observed is written back, and the write-back applies only to the
    /// enrollment, and for the worker only to the worker record, that were
    /// observed (`record_live`).
    pub fn live(&self, id: &str) -> LiveStatus {
        let mut status = LiveStatus {
            helper_id: id.to_owned(),
            reachable: false,
            gpus: Vec::new(),
            worker: None,
            error: None,
            checked_at: now(),
        };
        let (helper, _in_use) = match self.using(id) {
            Ok(held) => held,
            Err(error) => {
                status.error = Some(error);
                return status;
            }
        };
        if let Err(error) = check_worker_intent(&helper) {
            status.error = Some(error);
            return status;
        }
        let observed = self.route(&helper).and_then(|route| {
            if helper.worker.is_some() {
                let report = worker::status(&self.tools, &route, &helper.name)?;
                Ok((report.gpus.clone(), Some(report)))
            } else {
                Ok((probe::gpus(&self.tools, &route, &helper.name)?, None))
            }
        });
        self.record_live(&helper, observed, &mut status);
        status
    }
    /// Write back what one live check observed of `seen`. Sign-in time and
    /// GPUs go to that enrollment only. "No worker" clears the worker record
    /// only if it is still the one that check started from: a repair that
    /// finished meanwhile installed a different one, and is kept.
    fn record_live(&self, seen: &HelperProfile, observed: Result<(Vec<GpuInfo>, Option<WorkerStatus>)>, status: &mut LiveStatus) {
        let enrollment = seen.enrollment_id();
        match observed {
            Ok((gpus, worker)) => {
                status.reachable = true;
                status.gpus = gpus.clone();
                status.worker = worker;
                let _ = self.profiles.update_where(&seen.id, |h| h.enrollment_id() == enrollment, |h| {
                    h.signed_in_at = Some(now());
                    if !gpus.is_empty() {
                        h.gpus = gpus;
                    }
                });
            }
            Err(error) => {
                // These three mean the helper answered and signed us in.
                status.reachable = matches!(error.kind, ErrorKind::NoGpu | ErrorKind::WorkerMissing | ErrorKind::WorkerFailed);
                if error.kind == ErrorKind::WorkerMissing {
                    let _ = self.profiles.update_where(&seen.id, |h| h.enrollment_id() == enrollment && h.worker == seen.worker, |h| h.worker = None);
                }
                status.error = Some(error);
            }
        }
    }

    // ------------------------------------------------------------- ledger

    fn ledger_file(&self, request_id: &str) -> Result<PathBuf> {
        if !valid_job_id(request_id) {
            return Err(BridgeError::local("A job was given an unusable name."));
        }
        Ok(self.root.join("jobs").join(format!("{request_id}.json")))
    }
    pub fn ledger(&self, request_id: &str) -> Result<Option<LedgerEntry>> {
        let file = self.ledger_file(request_id)?;
        if !file.is_file() {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        fs::File::open(file)?.take(MAX_LEDGER_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_LEDGER_BYTES {
            return Err(BridgeError::local("A job record on this computer is too large to be Reelwright's."));
        }
        Ok(Some(serde_json::from_slice(&bytes)?))
    }
    fn write_ledger(&self, entry: &LedgerEntry) -> Result<()> {
        profile::atomic_bytes(&self.ledger_file(&entry.request_id)?, &ledger_bytes(entry)?)
    }
    /// Every job record on this computer that can be read.
    fn ledger_entries(&self) -> Vec<LedgerEntry> {
        let mut entries = Vec::new();
        for item in fs::read_dir(self.root.join("jobs")).into_iter().flatten().flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let Some(request_id) = name.strip_suffix(".json") else { continue };
            if let Ok(Some(entry)) = self.ledger(request_id) {
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| a.request_id.cmp(&b.request_id));
        entries
    }
    /// Jobs recorded by a version of Reelwright from before jobs were bound
    /// to one enrollment. They are kept as they are, for inspection: no
    /// result is accepted for them and none is resent, because nothing
    /// proves which computer they went to.
    pub fn historical_jobs(&self) -> Vec<LedgerEntry> {
        self.ledger_entries().into_iter().filter(LedgerEntry::is_unbound).collect()
    }
    /// Close for good every job this computer sent to this enrollment.
    fn retire_jobs(&self, helper: &HelperProfile) -> Result<usize> {
        let mut retired = 0;
        for mut entry in self.ledger_entries() {
            if entry.enrollment != helper.enrollment_id() || entry.retired_at.is_some() {
                continue;
            }
            entry.retired_at = Some(now());
            self.write_ledger(&entry)?;
            let _ = fs::remove_file(self.root.join("jobs").join(format!("{}.lock", entry.request_id)));
            // A test render's scene, if a stopped process left it.
            let staging = self.root.join("staging").join(&entry.request_id);
            if download::is_reparse(&staging) {
                let _ = fs::remove_dir(&staging);
            } else {
                let _ = fs::remove_dir_all(&staging);
            }
            retired += 1;
        }
        Ok(retired)
    }
    /// Reserve a request id for one payload on one enrolled helper. The
    /// reservation is the creation of its file, which the filesystem lets
    /// exactly one caller do. Returns the entry and whether it already
    /// existed. An id already reserved for another payload, another set of
    /// input files or another enrollment is refused, and so is one recorded
    /// before enrollments existed or retired with a removed helper. The
    /// helper is bound by its enrollment identity, which is made once when it
    /// is trusted: a different computer later added under the same name is
    /// not this one.
    ///
    /// The caller holds the id's request lock (`lock_request`), so no other
    /// sender on this computer is between the look for an existing record
    /// and the publication of a new one. The new record is **published whole
    /// or not at all**: written in full to a temporary of this id's own,
    /// flushed, then renamed into place. A stop or a full disk at any point
    /// leaves no record (the id is still free, and a retry reserves it) or
    /// the whole one; never a cut-off record that no later send or check of
    /// that id could read.
    fn reserve(&self, request_id: &str, helper: &HelperProfile, digest: &str, inputs: &[InputFile]) -> Result<(LedgerEntry, bool)> {
        let file = self.ledger_file(request_id)?;
        fs::create_dir_all(self.root.join("jobs"))?;
        let entry = LedgerEntry {
            request_id: request_id.to_owned(),
            helper_id: helper.id.clone(),
            enrollment: helper.enrollment_id(),
            digest: digest.to_owned(),
            inputs: inputs.to_vec(),
            submitted_at: now(),
            state: "submitted".into(),
            receipt: None,
            retired_at: None,
        };
        // Only Windows' "not found" means there is no record.
        match fs::symlink_metadata(&file) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let bytes = ledger_bytes(&entry)?;
                let temporary = self.root.join("jobs").join(format!(".{request_id}.json.new"));
                // One a stopped publication of this id left is this id's to
                // clear: the request lock is held.
                let _ = fs::remove_file(&temporary);
                let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
                #[cfg(test)]
                if tests::publication_cut_off() {
                    // As a stop or a full disk mid-write leaves it.
                    out.write_all(&bytes[..bytes.len() / 2])?;
                    return Err(std::io::Error::other("the disk is full").into());
                }
                let written = out.write_all(&bytes).and_then(|_| out.sync_all());
                drop(out);
                if let Err(error) = written.and_then(|_| fs::rename(&temporary, &file)) {
                    let _ = fs::remove_file(&temporary);
                    return Err(error.into());
                }
                return Ok((entry, false));
            }
            Err(error) => return Err(error.into()),
        }
        let existing = self.ledger(request_id)?.ok_or_else(changed_job)?;
        if existing.is_unbound() {
            return Err(historical());
        }
        if existing.digest != digest || existing.enrollment != helper.enrollment_id() || existing.retired_at.is_some() {
            return Err(changed_job());
        }
        Ok((existing, true))
    }
    /// The ledger entry for a job this computer sent to exactly this
    /// enrolled helper, and that was not retired with an earlier helper.
    fn entry_for(&self, helper: &HelperProfile, request_id: &str) -> Result<LedgerEntry> {
        let entry = self.ledger(request_id)?.ok_or_else(|| no_record(&helper.name))?;
        if entry.is_unbound() {
            return Err(historical());
        }
        if entry.enrollment != helper.enrollment_id() || entry.retired_at.is_some() {
            return Err(no_record(&helper.name));
        }
        Ok(entry)
    }
    /// Only one sender or checker per request id at a time on this computer.
    /// Every change to a job's record is made while holding this, after the
    /// record has been read again under it.
    fn lock_request(&self, request_id: &str) -> Result<fs::File> {
        self.ledger_file(request_id)?;
        fs::create_dir_all(self.root.join("jobs"))?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.root.join("jobs").join(format!("{request_id}.lock")))?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| {
            BridgeError::new(
                ErrorKind::GpuBusy,
                "That job is already being sent or checked",
                "Another part of Reelwright is sending, running or checking this same job right now.",
                "Wait for it to finish.",
            )
        })?;
        Ok(lock)
    }
    /// A helper's receipt, accepted only as the result of this ledger entry:
    /// same request id and same payload digest.
    fn bind(&self, name: &str, entry: &LedgerEntry, receipt: Receipt) -> Result<Receipt> {
        if !job::receipt_is_for(&receipt, &entry.request_id, &entry.digest, &entry.enrollment) {
            return Err(worker::coded(name, protocol::codes::REQUEST_ID_REUSED));
        }
        Ok(receipt)
    }
    /// The finished receipt this entry holds, if it holds one that is bound
    /// to it.
    fn local_result(entry: &LedgerEntry) -> Option<Receipt> {
        let receipt = entry.receipt.clone()?;
        (entry.state == "finished" && job::receipt_is_for(&receipt, &entry.request_id, &entry.digest, &entry.enrollment) && receipt.state == ReceiptState::Finished)
            .then_some(receipt)
    }
    /// Take what the helper says it holds for this entry: bound to the
    /// request first, then recorded only if it says more than the record
    /// already does. Returns what this computer now holds, so an older
    /// observation can never stand in for a finished receipt.
    ///
    /// When the record already holds stronger evidence than this receipt
    /// (an older "running" after "interrupted" or "finished"), the answer is
    /// the record's own receipt for that stronger state, and if it holds
    /// none (the worker said "interrupted" without one), it is that stronger
    /// state as a card, never the weaker receipt.
    fn observe(&self, name: &str, entry: &mut LedgerEntry, receipt: Receipt) -> Result<Receipt> {
        let receipt = self.bind(name, entry, receipt)?;
        let state = receipt_state(&receipt);
        if entry.advance(state, Some(receipt.clone())) {
            self.write_ledger(entry)?;
        }
        if rank(&entry.state) <= rank(state) {
            return Ok(receipt);
        }
        match &entry.receipt {
            Some(held) if entry.holds_receipt_for_state() && job::receipt_is_for(held, &entry.request_id, &entry.digest, &entry.enrollment) => Ok(held.clone()),
            _ if entry.state == "interrupted" => Err(worker::coded(name, protocol::codes::INTERRUPTED)),
            _ => Err(self.lost(name, entry)),
        }
    }
    /// The helper has no record of a job that may have been dispatched. That
    /// is not proof that it never ran: the record says unknown (or keeps the
    /// stronger evidence it already has) and nothing is run again.
    fn lost(&self, name: &str, entry: &mut LedgerEntry) -> BridgeError {
        if entry.advance("unknown", None) {
            let _ = self.write_ledger(entry);
        }
        let seen = match entry.state.as_str() {
            "running" => format!(" When Reelwright last asked, {name} said it was running."),
            "interrupted" => format!(" {name} had said an earlier run of it was cut off."),
            _ => String::new(),
        };
        BridgeError::new(
            ErrorKind::ResultUnknown,
            format!("Nobody knows how that job ended on {name}"),
            format!("Reelwright sent this job to {name} earlier and never saw it finish, and {name} no longer has a record of it.{seen} It may have run. Reelwright did not run it again."),
            "Start it as a new job if you still need it.",
        )
    }

    /// The canonical manifest of a job's input files: name, size and SHA-256
    /// of each, read from this computer's copies. Two names that differ only
    /// by case are one file on the helper, so they are refused.
    pub fn manifest(inputs: &[JobInput]) -> Result<Vec<InputFile>> {
        let unusable = || BridgeError::local("A file the job needs is missing or has an unusable name.");
        let mut manifest = Vec::with_capacity(inputs.len());
        let mut folded = BTreeSet::new();
        for input in inputs {
            if !safe_file_name(&input.name) || !folded.insert(input.name.to_ascii_lowercase()) {
                return Err(unusable());
            }
            let mut file = fs::File::open(input.dir.join(&input.name)).map_err(|_| unusable())?;
            let mut hash = Sha256::new();
            let size = std::io::copy(&mut file, &mut hash).map_err(|_| unusable())?;
            manifest.push(InputFile {
                name: input.name.clone(),
                size,
                sha256: format!("{:x}", hash.finalize()),
            });
        }
        manifest.sort();
        Ok(manifest)
    }

    /// Run a job on a helper.
    ///
    /// 1. The request id is reserved on this computer for exactly this
    ///    payload: the spec **and** a manifest of the input files' names,
    ///    sizes and hashes, for this enrolled helper.
    /// 2. A repeat of a request this computer already holds a finished
    ///    receipt for is answered from that receipt. The helper is not asked
    ///    and nothing is prepared, uploaded or run: a helper that no longer
    ///    has the job (its folder was cleaned, its worker reinstalled) says
    ///    nothing about whether the job ran.
    /// 3. A repeat of a request that may already have been dispatched asks
    ///    the helper first. If the helper has a receipt, that is the answer.
    ///    If it has none, **the result stays unknown**; it is not run again.
    ///    Only a request that was reserved and never dispatched goes on.
    /// 4. The helper's GPU is read now, and a slot is taken inside the VRAM
    ///    budget. The job is given that GPU.
    /// 5. Inputs are copied, the entry is marked dispatched, and the job runs
    ///    in the foreground of one held-open session.
    /// 6. The receipt is bound to this request before it is reported.
    ///
    /// The record of a job only ever gains evidence: submitted, dispatched,
    /// unknown, running, interrupted, finished. The one step back is from
    /// dispatched to submitted, on positive proof that nothing ran (the
    /// worker refused the request, or sign-in never happened). The worker's
    /// "already running" and "interrupted" are evidence that it ran, and are
    /// kept even if the helper later loses its record.
    #[allow(clippy::too_many_arguments)]
    pub fn run_job(
        &self,
        id: &str,
        request_id: &str,
        spec: &JobSpec,
        inputs: &[JobInput],
        vram_mb: u32,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<JobReport> {
        let (helper, _in_use) = self.using(id)?;
        self.run_job_held(&helper, request_id, spec, inputs, vram_mb, cancel, on_event)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_job_held(
        &self,
        helper: &HelperProfile,
        request_id: &str,
        spec: &JobSpec,
        inputs: &[JobInput],
        vram_mb: u32,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<JobReport> {
        let route = self.route(helper)?;
        let dispatch = SshDispatch {
            tools: &self.tools,
            route: &route,
            name: &helper.name,
            owner: helper.enrollment_id(),
        };
        self.submit(helper, &dispatch, request_id, spec, inputs, vram_mb, cancel, on_event)
    }

    /// `run_job`, with the helper behind `dispatch`.
    #[allow(clippy::too_many_arguments)]
    fn submit(
        &self,
        helper: &HelperProfile,
        dispatch: &dyn Dispatch,
        request_id: &str,
        spec: &JobSpec,
        inputs: &[JobInput],
        vram_mb: u32,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<JobReport> {
        let name = helper.name.as_str();
        // A worker an install or repair didn't confirm may not be the one
        // recorded: nothing new is sent until a repair confirms it.
        check_worker_intent(helper)?;
        if helper.worker.is_none() {
            return Err(worker::missing(name));
        }
        let plan = if spec.program == protocol::render_plan::PROGRAM {
            Some(transfer::render_plan::Upload::open(spec, inputs)?)
        } else {
            profile::validate_remote_program(&spec.program)?;
            None
        };
        let manifest = Self::manifest(inputs)?;
        if let Some(plan) = &plan {
            plan.check_inventory(&manifest)?;
        }
        let digest = request_digest(spec, &manifest);
        request_fits(request_id, &digest, spec, &manifest, &helper.enrollment_id())?;
        let _sending = self.lock_request(request_id)?;
        let (mut entry, existed) = self.reserve(request_id, helper, &digest, &manifest)?;
        let replay = |receipt: Receipt| JobReport {
            request_id: request_id.to_owned(),
            gpu_index: receipt.gpu_index,
            receipt,
            replayed: true,
            cancel_confirmed: false,
            dropped_logs: 0,
        };
        if existed {
            // This computer already knows how it ended: that is the answer.
            if let Some(receipt) = Self::local_result(&entry) {
                return Ok(replay(receipt));
            }
            match dispatch.receipt(request_id)? {
                Some(receipt) => {
                    let held = self.observe(name, &mut entry, receipt)?;
                    return match held.state {
                        ReceiptState::Finished => Ok(replay(held)),
                        ReceiptState::Running => Err(worker::coded(name, protocol::codes::ALREADY_RUNNING)),
                        ReceiptState::Interrupted => Err(worker::coded(name, protocol::codes::INTERRUPTED)),
                    };
                }
                // Reserved, never dispatched: nothing can have run.
                None if entry.state == "submitted" => {}
                // It may have been dispatched, and neither side has a
                // result. Absence is not proof that nothing ran.
                None => return Err(self.lost(name, &mut entry)),
            }
        }
        // The helper is shared: look at its GPU now, not at a saved reading.
        let gpus = dispatch.gpus(plan.as_ref().map(|p| p.capability.as_str()))?;
        if gpus.is_empty() {
            return Err(probe::no_gpu(name));
        }
        let mut denied = None;
        let mut taken = None;
        for gpu in &gpus {
            match self.slots.try_acquire(&helper.id, gpu, request_id, vram_mb, helper.vram_reserve_mb, helper.max_slots_per_gpu)? {
                Ok(guard) => {
                    taken = Some((gpu.index, guard));
                    break;
                }
                Err(why) => {
                    denied.get_or_insert((gpu.clone(), why));
                }
            }
        }
        let Some((gpu_index, _slot)) = taken else {
            let (gpu, why) = denied.expect("a helper with a GPU either admits or denies");
            return Err(slots::explain_denied(name, &gpu, why));
        };
        dispatch.prepare(request_id)?;
        for input in inputs {
            dispatch.upload(request_id, input)?;
        }
        // From here the request may reach the worker. Recorded first, so a
        // crash or a lost session can never look like "never sent".
        entry.advance("dispatched", None);
        self.write_ledger(&entry)?;
        match dispatch.run(request_id, &digest, spec, &manifest, gpu_index, cancel, on_event) {
            Ok(outcome) => {
                entry.advance("finished", Some(outcome.receipt.clone()));
                self.write_ledger(&entry)?;
                Ok(JobReport {
                    request_id: request_id.to_owned(),
                    gpu_index: Some(gpu_index),
                    receipt: outcome.receipt,
                    replayed: outcome.replayed,
                    cancel_confirmed: outcome.cancel == job::Cancel::Confirmed,
                    dropped_logs: outcome.dropped_logs,
                })
            }
            Err(error) => {
                match error.worker_code() {
                    // The worker's own words that the job ran, or is running.
                    Some(protocol::codes::ALREADY_RUNNING) => {
                        entry.advance("running", None);
                    }
                    Some(protocol::codes::INTERRUPTED) => {
                        entry.advance("interrupted", None);
                    }
                    // Positive proof that this attempt ran nothing: nothing
                    // left this computer, sign-in never happened, or the
                    // worker refused it before starting anything, with a
                    // word it only sends then. Only then does this attempt's
                    // own dispatch go back, freeing the id.
                    _ if error.nothing_ran() => {
                        if entry.state == "dispatched" {
                            entry.state = "submitted".into();
                        }
                    }
                    // Anything else (a refusal after the job started, a word
                    // this version doesn't know, a lost session) may have
                    // run: the record says unknown, and the id is never
                    // sent again.
                    _ => {
                        entry.advance("unknown", None);
                    }
                }
                let _ = self.write_ledger(&entry);
                Err(error)
            }
        }
    }

    /// Ask the helper how a job this computer sent to it ended ("Check
    /// result"). The answer is accepted only for a job in this computer's
    /// ledger, sent to this enrolled helper, and only when the receipt
    /// carries that job's request id and payload digest. Under the job's own
    /// lock, its record is read again and only ever gains evidence: a
    /// finished receipt this computer holds is returned as it is, and an
    /// older "running" can never replace it. A helper with no record of a
    /// job that may have been dispatched means the result is unknown, never
    /// that the job failed or should be started again.
    pub fn reconcile(&self, id: &str, request_id: &str) -> Result<Receipt> {
        let (helper, _in_use) = self.using(id)?;
        // Refused before any dial when this computer has no record of it;
        // read again, under the job's lock, below.
        let entry = self.entry_for(&helper, request_id)?;
        if let Some(receipt) = Self::local_result(&entry) {
            return Ok(receipt);
        }
        check_worker_intent(&helper)?;
        let route = self.route(&helper)?;
        let dispatch = SshDispatch {
            tools: &self.tools,
            route: &route,
            name: &helper.name,
            owner: helper.enrollment_id(),
        };
        self.reconcile_with(&helper, &dispatch, request_id)
    }
    fn reconcile_with(&self, helper: &HelperProfile, dispatch: &dyn Dispatch, request_id: &str) -> Result<Receipt> {
        let _checking = self.lock_request(request_id)?;
        let mut entry = self.entry_for(helper, request_id)?;
        if let Some(receipt) = Self::local_result(&entry) {
            return Ok(receipt);
        }
        match dispatch.receipt(request_id)? {
            Some(receipt) => self.observe(&helper.name, &mut entry, receipt),
            None if entry.state == "submitted" => Err(never_sent(&helper.name)),
            None => Err(self.lost(&helper.name, &mut entry)),
        }
    }

    /// The finished receipt this computer holds for a job it sent to this
    /// enrolled helper. Files are fetched against this, never against a
    /// receipt handed in from outside.
    pub fn finished_receipt(&self, id: &str, request_id: &str) -> Result<Receipt> {
        let helper = self.profiles.get(id)?;
        self.finished_receipt_for(&helper, request_id)
    }
    fn finished_receipt_for(&self, helper: &HelperProfile, request_id: &str) -> Result<Receipt> {
        let entry = self.entry_for(helper, request_id)?;
        Self::local_result(&entry).ok_or_else(|| no_record(&helper.name))
    }

    /// The owner's way out at a results folder that recovery reported and
    /// can't settle on its own (`download::Pending::UnreadableJournal`,
    /// `EarlierKept`, and any other item that names an earlier set): the
    /// earlier set the report named (`Unresolved::earlier`), or every one
    /// beside the folder when it named none, is marked as the owner's, then
    /// put back in place if the results folder is missing, or else moved into
    /// view beside it. Nothing is deleted, and ordinary recovery is not run
    /// (`download::keep_earlier`). `folder` and `earlier` are the `Unresolved`
    /// item that was shown. Returns where each set is now and what couldn't
    /// be moved yet.
    pub fn keep_earlier_results(&self, folder: &Path, earlier: Option<&Path>) -> Result<download::Kept> {
        download::keep_earlier(&self.data_root(), folder, earlier)
    }

    /// The folder this app owns and trusts on this computer: results are
    /// only ever written below it.
    pub fn data_root(&self) -> PathBuf {
        self.root.parent().unwrap_or(&self.root).to_path_buf()
    }

    /// Copy a finished job's output files to `data_root()/relative…`
    /// (`download.rs`): the path is built down from the trusted root with no
    /// link allowed on the way, the files are staged, bounded while they
    /// transfer and hash-checked, and the results folder is replaced as one
    /// unit only when every file verified. Only a receipt whose file list the
    /// worker proved whole (`protocol::Inventory::Complete`) is fetched;
    /// anything else leaves the results already there as they are. Returns
    /// the folder and the files.
    pub fn fetch_outputs(&self, id: &str, request_id: &str, relative: &[&str]) -> Result<(PathBuf, Vec<PathBuf>)> {
        self.fetch_outputs_until(id, request_id, relative, &AtomicBool::new(false))
    }
    /// `fetch_outputs`, stopped as soon as `stop` is set. A transfer that
    /// stalls is stopped on its own (`transfer::IDLE`). Either way the
    /// results already there are left as they were.
    pub fn fetch_outputs_until(&self, id: &str, request_id: &str, relative: &[&str], stop: &AtomicBool) -> Result<(PathBuf, Vec<PathBuf>)> {
        let (helper, _in_use) = self.using(id)?;
        self.fetch_outputs_held(&helper, request_id, relative, stop)
    }
    fn fetch_outputs_held(&self, helper: &HelperProfile, request_id: &str, relative: &[&str], stop: &AtomicBool) -> Result<(PathBuf, Vec<PathBuf>)> {
        let receipt = self.finished_receipt_for(helper, request_id)?;
        // A partial list never replaces a whole earlier set.
        download::whole_list(&helper.name, &receipt)?;
        let route = self.route(helper)?;
        let watch = transfer::Watch {
            idle: transfer::IDLE,
            stop: Some(stop),
        };
        download::fetch_verified(
            &helper.name,
            &receipt.outputs,
            &self.data_root(),
            relative,
            &download::Limits::default(),
            Some(stop),
            &mut |file, staging, limit| transfer::pull_watched(&self.tools, &route, &helper.name, request_id, file, staging, limit, &watch),
        )
    }

    /// Delete a finished job's folder on the helper. Only for a job this
    /// computer sent to this enrollment, has not retired, and holds a
    /// finished, bound receipt for: a reservation that was never confirmed
    /// authorizes nothing, and a stale request can never be aimed at a
    /// replacement helper's job of the same id. The worker checks again at
    /// the point of change: it deletes the folder only if its receipt is this
    /// request's (id, payload digest and this enrollment as owner) and says
    /// finished (`Request::CleanJob`).
    ///
    /// A clean relies on the worker retiring that id for good, so the
    /// worker's status is checked first (`worker::current`): one that doesn't
    /// say it does (an earlier build of the same version) gets the Repair
    /// card and is asked to delete nothing.
    pub fn clean_job(&self, id: &str, request_id: &str) -> Result<()> {
        let (helper, _in_use) = self.using(id)?;
        self.clean_job_held(&helper, request_id)
    }
    fn clean_job_held(&self, helper: &HelperProfile, request_id: &str) -> Result<()> {
        let entry = self.entry_for(helper, request_id)?;
        if entry.state == "submitted" {
            return Err(never_sent(&helper.name));
        }
        if Self::local_result(&entry).is_none() {
            return Err(not_seen_finished(&helper.name));
        }
        check_worker_intent(helper)?;
        let route = self.route(helper)?;
        Self::clean_on(&self.tools, &route, helper, &entry)
    }
    /// The dials of `clean_job`: the worker's status, then the clean. The
    /// clean goes under `Request::CleanRetiring`, which no worker that lets
    /// a cleaned id be used again can decode, so a worker replaced between
    /// the two connections refuses it and deletes nothing.
    fn clean_on(tools: &Tools, route: &Route, helper: &HelperProfile, entry: &LedgerEntry) -> Result<()> {
        worker::status(tools, route, &helper.name)?;
        let request = Request::CleanRetiring {
            request_id: entry.request_id.clone(),
            digest: entry.digest.clone(),
            owner: helper.enrollment_id(),
        };
        retiring_answer(&helper.name, worker::ask(tools, route, &helper.name, &request)?)
    }

    /// Ask a job that is running in another session to stop. Only for a job
    /// this computer sent to this enrollment and may be running (dispatched
    /// and not known to have ended): a reservation never sent, or a job this
    /// computer knows finished or was cut off, is refused before any dial.
    /// The worker writes the stop request only if the job's receipt is this
    /// request's (id, digest, this enrollment as owner) and the job is
    /// running now (`Request::CancelJob`). The request goes under
    /// `Request::CancelRetiring`: a worker that lets a cleaned id be used
    /// again can't decode it, refuses it and stops nothing, so a cancel for
    /// an old or outstanding entry never reaches a later identical job.
    pub fn cancel_job(&self, id: &str, request_id: &str) -> Result<()> {
        let (helper, _in_use) = self.using(id)?;
        let entry = self.entry_for(&helper, request_id)?;
        if entry.state == "submitted" {
            return Err(never_sent(&helper.name));
        }
        if Self::local_result(&entry).is_some() || entry.state == "interrupted" {
            return Err(worker::coded(&helper.name, protocol::codes::NOT_RUNNING));
        }
        check_worker_intent(&helper)?;
        let route = self.route(&helper)?;
        Self::cancel_on(&self.tools, &route, &helper, &entry)
    }
    /// The dial of `cancel_job`.
    fn cancel_on(tools: &Tools, route: &Route, helper: &HelperProfile, entry: &LedgerEntry) -> Result<()> {
        let request = Request::CancelRetiring {
            request_id: entry.request_id.clone(),
            digest: entry.digest.clone(),
            owner: helper.enrollment_id(),
        };
        retiring_answer(&helper.name, worker::ask(tools, route, &helper.name, &request)?)
    }
}

/// The helper, as far as sending one job goes. The real one is SSH; a test
/// stands in a helper that counts what it is asked to do.
trait Dispatch {
    /// The helper's receipt for a request, or None when it has no record.
    fn receipt(&self, request_id: &str) -> Result<Option<Receipt>>;
    fn gpus(&self, required: Option<&str>) -> Result<Vec<GpuInfo>>;
    fn prepare(&self, request_id: &str) -> Result<()>;
    fn upload(&self, request_id: &str, input: &JobInput) -> Result<()>;
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        request_id: &str,
        digest: &str,
        spec: &JobSpec,
        inputs: &[InputFile],
        gpu_index: u32,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<job::JobOutcome>;
}
struct SshDispatch<'a> {
    tools: &'a Tools,
    route: &'a Route,
    name: &'a str,
    /// This computer's enrollment of the helper: the owner its jobs carry.
    owner: String,
}
impl Dispatch for SshDispatch<'_> {
    fn receipt(&self, request_id: &str) -> Result<Option<Receipt>> {
        job::reconcile(self.tools, self.route, self.name, request_id)
    }
    fn gpus(&self, required: Option<&str>) -> Result<Vec<GpuInfo>> {
        let unavailable = || {
            BridgeError::new(
                ErrorKind::UnsupportedHelper,
                "The helper does not have this film's render runtime.",
                "This film requires the same compositor and decoder on both machines.",
                "Schedule this scene locally or select a matching enrolled helper.",
            ).proving_nothing_ran()
        };
        let Some(expected) = required else {
            return Ok(worker::status(self.tools, self.route, self.name)?.gpus);
        };
        let reply = worker::ask(self.tools, self.route, self.name, &Request::RenderPlanStatus)
            .map_err(BridgeError::proving_nothing_ran)?;
        let status = match reply {
            Reply::Status(status) => status,
            Reply::Error { code } if code != protocol::codes::BAD_REQUEST => {
                return Err(worker::coded(self.name, &code).proving_nothing_ran());
            }
            _ => return Err(unavailable()),
        };
        let status = worker::current(self.name, status).map_err(BridgeError::proving_nothing_ran)?;
        if status.capabilities.iter().any(|c| c == expected) {
            Ok(status.gpus)
        } else {
            Err(unavailable())
        }
    }
    fn prepare(&self, request_id: &str) -> Result<()> {
        let request = Request::Prepare {
            job: request_id.to_owned(),
            owner: self.owner.clone(),
        };
        match worker::rpc(self.tools, self.route, self.name, &request)? {
            Reply::Done => Ok(()),
            _ => Err(worker::coded(self.name, "")),
        }
    }
    fn upload(&self, request_id: &str, input: &JobInput) -> Result<()> {
        transfer::push(
            self.tools,
            self.route,
            self.name,
            &input.dir,
            &input.name,
            &transfer::job_input_path(request_id, &input.name)?,
        )
    }
    fn run(
        &self,
        request_id: &str,
        digest: &str,
        spec: &JobSpec,
        inputs: &[InputFile],
        gpu_index: u32,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<job::JobOutcome> {
        job::run(self.tools, self.route, self.name, request_id, digest, &self.owner, spec, inputs, Some(gpu_index), cancel, on_event)
    }
}

/// For tests that need Windows to refuse to show a path.
#[cfg(all(test, windows))]
pub(crate) mod test_acl {
    use std::path::{Path, PathBuf};

    /// Deny this account every right on `path` (and, for a folder, on what is
    /// inside it), and give it back when dropped. The account still owns the
    /// path, so it can always put the rights back.
    pub struct Denied(PathBuf, String);
    impl Denied {
        pub fn on(path: &Path) -> Self {
            Self::rights(path, if path.is_dir() { "(OI)(CI)(F)" } else { "(F)" })
        }
        /// Deny only writing to `path` itself (for a folder: adding files or
        /// folders to it, so nothing can be created or renamed into it). It
        /// can still be listed and examined.
        pub fn writing(path: &Path) -> Self {
            Self::rights(path, "(W)")
        }
        fn rights(path: &Path, grant: &str) -> Self {
            let me = std::process::Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output().unwrap();
            let line = String::from_utf8_lossy(&me.stdout).into_owned();
            let sid = line.trim().rsplit(',').next().unwrap().trim_matches('"').to_owned();
            assert!(sid.starts_with("S-1-"), "{line}");
            let denied = std::process::Command::new("icacls").arg(path).arg("/deny").arg(format!("*{sid}:{grant}")).output().unwrap();
            assert!(denied.status.success(), "{}", String::from_utf8_lossy(&denied.stdout));
            Self(path.to_path_buf(), sid)
        }
    }
    impl Drop for Denied {
        fn drop(&mut self) {
            let _ = std::process::Command::new("icacls").arg(&self.0).arg("/remove:d").arg(format!("*{}", self.1)).args(["/T", "/C", "/Q"]).output();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use profile::testing::watched;

    thread_local! {
        /// Run once, on this thread, between a destructive step's first read
        /// of a helper and its lock: the window a delayed removal waits in.
        static BEFORE_SOLE_LOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    }
    pub(super) fn before_sole_lock() {
        if let Some(step) = BEFORE_SOLE_LOCK.with(|hook| hook.borrow_mut().take()) {
            step();
        }
    }
    fn while_waiting_for_the_lock(step: impl FnOnce() + 'static) {
        BEFORE_SOLE_LOCK.with(|hook| *hook.borrow_mut() = Some(Box::new(step)));
    }

    fn bridge() -> (tempfile::TempDir, Bridge) {
        let state = tempfile::tempdir().unwrap();
        let bridge = Bridge::at(&state.path().join("bridge"));
        (state, bridge)
    }
    fn draft(name: &str, target: &str, user: Option<&str>) -> HelperDraft {
        HelperDraft {
            name: name.into(),
            target: target.into(),
            user: user.map(str::to_owned),
            ..HelperDraft::default()
        }
    }

    #[test]
    fn a_draft_is_refused_before_any_connection_when_it_is_not_plain() {
        let (_state, bridge) = bridge();
        for bad in [
            draft("", "192.168.7.9", Some("ada")),
            draft("Box", "-oProxyCommand=calc", Some("ada")),
            draft("Box", "host name", Some("ada")),
            draft("Box", "192.168.7.9", Some("ada;rm")),
            draft("Box", "192.168.7.9", None),
            draft(&"x".repeat(41), "192.168.7.9", Some("ada")),
        ] {
            assert_eq!(bridge.resolve_draft(&bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad:?}");
        }
        let resolved = bridge.resolve_draft(&draft(" Den PC ", "192.168.7.9", Some("ada"))).unwrap();
        assert_eq!(
            (resolved.name.as_str(), resolved.lan_address.as_str(), resolved.user.as_str(), resolved.port, resolved.from_alias),
            ("Den PC", "192.168.7.9", "ada", 22, false)
        );
        assert_eq!(resolved.identity_file, None);
        let mut with_port = draft("Box", "192.168.7.9", Some("ada"));
        with_port.port = Some(0);
        assert!(bridge.resolve_draft(&with_port).is_err());
    }

    #[test]
    fn only_private_network_addresses_are_dialed_unless_the_owner_allows_a_public_one() {
        let (_state, bridge) = bridge();
        for private in ["192.168.0.56", "10.0.0.7", "172.20.1.1", "100.101.102.103"] {
            assert!(bridge.resolve_draft(&draft("Box", private, Some("ada"))).is_ok(), "{private}");
        }
        for public in ["8.8.8.8", "203.0.113.20", "192.0.2.50"] {
            let refused = bridge.resolve_draft(&draft("Box", public, Some("ada"))).unwrap_err();
            assert_eq!(refused.kind, ErrorKind::InvalidInput, "{public}");
            assert!(refused.detail.contains("public internet"));
            let mut allowed = draft("Box", public, Some("ada"));
            allowed.allow_public = true;
            assert!(bridge.resolve_draft(&allowed).unwrap().allow_public, "{public}");
        }
        assert!(bridge.resolve_draft(&draft("Box", "127.0.0.1", Some("ada"))).is_err());
        // The policy is checked again before every dial, against what is
        // saved: a helper whose saved address is public is not dialed.
        let mut saved = profile::fixture("den-pc", "8.8.8.8");
        assert_eq!(bridge.route(&saved).unwrap_err().kind, ErrorKind::InvalidInput);
        saved.lan_address = "render-box.local".into();
        assert_eq!(bridge.route(&saved).unwrap_err().kind, ErrorKind::InvalidInput);
    }

    #[test]
    fn no_key_file_path_is_looked_up_before_the_fingerprint_is_confirmed() {
        let state = tempfile::tempdir().unwrap();
        let files = Arc::new(watched());
        let bridge = Bridge::with_files(&state.path().join("bridge"), files.clone());
        // Disallowed references: refused with no lookup of any kind.
        for bad in ["\\\\fileserver\\keys\\id_ed25519", "//fileserver/keys/id", "\\\\?\\C:\\Users\\Ada\\.ssh\\id", "id_ed25519"] {
            let mut with_key = draft("Box", "192.168.7.9", Some("ada"));
            with_key.identity_file = Some(bad.into());
            assert_eq!(bridge.resolve_draft(&with_key).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
        assert!(files.asked.lock().unwrap().is_empty(), "{:?}", files.asked.lock().unwrap());
        // An allowed reference: resolving the draft asks what kind of drive
        // C: is, and does not touch the path, even though the file exists.
        let mut with_key = draft("Box", "192.168.7.9", Some("ada"));
        with_key.identity_file = Some("C:\\Users\\Ada\\.ssh\\id_ed25519".into());
        let resolved = bridge.resolve_draft(&with_key).unwrap();
        assert_eq!(resolved.identity_file, Some(PathBuf::from("C:\\Users\\Ada\\.ssh\\id_ed25519")));
        assert_eq!(*files.asked.lock().unwrap(), ["drive C"]);
        // A wrong fingerprint: still no lookup, and nothing saved.
        let blob = STANDARD.encode(b"a helper's public host key");
        assert_eq!(
            bridge.trust_observed(&resolved, &blob, "SHA256:not-what-it-presents").unwrap_err().kind,
            ErrorKind::HostKeyChanged
        );
        assert_eq!(*files.asked.lock().unwrap(), ["drive C"], "refused before any key file was looked at");
        assert!(bridge.helpers().unwrap().is_empty());
        // The confirmed fingerprint: now, and only now, the file is looked at.
        let helper = bridge.trust_observed(&resolved, &blob, &trust::fingerprint(&blob).unwrap()).unwrap();
        assert_eq!(helper.identity_file, resolved.identity_file);
        assert!(files.asked.lock().unwrap().iter().any(|q| q.starts_with("is_file")));
        assert_eq!(helper.enrollment.len(), 32, "each enrollment gets its own identity");
        // The saved reference is checked again on every later use. One that
        // now points off this computer's disks is refused before any dial,
        // without the path being looked at.
        assert!(bridge.route(&helper).is_ok());
        let mut moved = helper.clone();
        moved.identity_file = Some(PathBuf::from("Z:\\keys\\id_ed25519"));
        files.asked.lock().unwrap().clear();
        assert_eq!(bridge.route(&moved).unwrap_err().kind, ErrorKind::KeyFile);
        assert_eq!(*files.asked.lock().unwrap(), ["drive Z"]);
        // A reference to a file that is not there is refused at that point.
        let mut missing = draft("Other", "192.168.7.10", Some("ada"));
        missing.identity_file = Some("C:\\Users\\Ada\\.ssh\\gone".into());
        let resolved = bridge.resolve_draft(&missing).unwrap();
        assert_eq!(
            bridge.trust_observed(&resolved, &blob, &trust::fingerprint(&blob).unwrap()).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        assert_eq!(bridge.helpers().unwrap().len(), 1);
    }

    fn resolved(name: &str, address: &str) -> ResolvedDraft {
        ResolvedDraft {
            name: name.into(),
            target: address.into(),
            lan_address: address.into(),
            user: "ada".into(),
            port: 22,
            identity_file: None,
            identity_candidates: Vec::new(),
            from_alias: false,
            allow_public: false,
        }
    }
    /// Every registry row has its own folder, and the pin in it is the key
    /// that helper was confirmed with.
    fn assert_rows_match_their_pins(bridge: &Bridge, blobs: &[(String, String)]) {
        for helper in bridge.helpers().unwrap() {
            let dir = bridge.root().join("helpers").join(&helper.id);
            let pin = fs::read_to_string(dir.join("known_hosts")).unwrap();
            let blob = &blobs.iter().find(|(address, _)| *address == helper.lan_address).unwrap().1;
            assert_eq!(pin, format!("reelwright-{} ssh-ed25519 {blob}\n", helper.id), "{}", helper.id);
            assert_eq!(helper.host_key.fingerprint, trust::fingerprint(blob).unwrap());
            let conf = fs::read_to_string(dir.join("ssh.conf")).unwrap();
            assert!(conf.contains(&format!("HostName {}", helper.lan_address)) && conf.contains(&format!("Host reelwright-{}", helper.id)));
        }
    }

    #[test]
    fn two_confirmations_at_once_never_damage_each_others_pin() {
        // Same display name (so the same first-choice id), different
        // computers, confirmed at the same moment, many times over.
        for round in 0..12 {
            let (_state, bridge) = bridge();
            let attempts: Vec<(String, String)> = (0..4)
                .map(|n| (format!("192.168.9.{}", 10 + n), STANDARD.encode(format!("host key {round}-{n}"))))
                .collect();
            let outcomes: Vec<Result<HelperProfile>> = std::thread::scope(|scope| {
                let handles: Vec<_> = attempts
                    .iter()
                    .map(|(address, blob)| {
                        let bridge = bridge.clone();
                        scope.spawn(move || bridge.trust_observed(&resolved("Render Box", address), blob, &trust::fingerprint(blob).unwrap()))
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            // Names are unique, so exactly one wins; the others are refused.
            let saved = bridge.helpers().unwrap();
            assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1, "round {round}");
            assert_eq!(saved.len(), 1);
            assert_rows_match_their_pins(&bridge, &attempts);
            // The losers left nothing behind: one folder, the winner's.
            let folders: Vec<String> = fs::read_dir(bridge.root().join("helpers"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(folders, [saved[0].id.clone()], "round {round}");
        }
        // Different names that make the same id: both are saved, each under
        // its own id, each with its own pin.
        for round in 0..12 {
            let (_state, bridge) = bridge();
            let attempts: Vec<(String, String, String)> = ["Render Box", "render-box", "RENDER  BOX!", "render box"]
                .iter()
                .enumerate()
                .map(|(n, name)| (name.to_string(), format!("192.168.9.{}", 20 + n), STANDARD.encode(format!("host key b{round}-{n}"))))
                .collect();
            std::thread::scope(|scope| {
                for (name, address, blob) in &attempts {
                    let bridge = bridge.clone();
                    scope.spawn(move || bridge.trust_observed(&resolved(name, address), blob, &trust::fingerprint(blob).unwrap()));
                }
            });
            let saved = bridge.helpers().unwrap();
            assert!(saved.len() >= 2, "round {round}: names differing only by case are refused, the rest are saved");
            let mut ids: Vec<&str> = saved.iter().map(|h| h.id.as_str()).collect();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), saved.len(), "every saved helper has its own id");
            let blobs: Vec<(String, String)> = attempts.iter().map(|(_, a, b)| (a.clone(), b.clone())).collect();
            assert_rows_match_their_pins(&bridge, &blobs);
            assert_eq!(fs::read_dir(bridge.root().join("helpers")).unwrap().count(), saved.len(), "no folder without a row");
        }
    }

    #[test]
    fn a_failed_add_removes_only_what_that_attempt_staged() {
        let (_state, bridge) = bridge();
        let first_blob = STANDARD.encode(b"first helper key");
        let first = bridge.trust_observed(&resolved("Render Box", "192.168.9.30"), &first_blob, &trust::fingerprint(&first_blob).unwrap()).unwrap();
        // The same computer again, and the same name again: both refused.
        let other_blob = STANDARD.encode(b"another key");
        let fp = trust::fingerprint(&other_blob).unwrap();
        assert!(bridge.trust_observed(&resolved("Second", "192.168.9.30"), &other_blob, &fp).is_err());
        assert!(bridge.trust_observed(&resolved("render box", "192.168.9.31"), &other_blob, &fp).is_err());
        // The first helper's pin and profile are exactly as they were.
        assert_rows_match_their_pins(&bridge, &[("192.168.9.30".into(), first_blob)]);
        assert_eq!(fs::read_dir(bridge.root().join("helpers")).unwrap().count(), 1);
        assert_eq!(bridge.helpers().unwrap(), vec![first]);
        // A leftover folder with no registry row is never adopted: the new
        // helper gets the next id and the leftover is untouched.
        fs::create_dir_all(bridge.root().join("helpers").join("den-pc")).unwrap();
        fs::write(bridge.root().join("helpers/den-pc/known_hosts"), "someone else's pin").unwrap();
        let den = bridge.trust_observed(&resolved("Den PC", "192.168.9.32"), &other_blob, &fp).unwrap();
        assert_eq!(den.id, "den-pc-2");
        assert_eq!(fs::read_to_string(bridge.root().join("helpers/den-pc/known_hosts")).unwrap(), "someone else's pin");
    }

    #[test]
    fn a_request_id_is_bound_to_its_spec_its_input_files_and_its_helper() {
        let (state, bridge) = bridge();
        let inputs_dir = state.path().join("in");
        fs::create_dir_all(&inputs_dir).unwrap();
        fs::write(inputs_dir.join("scene.py"), "print('first scene')").unwrap();
        let input = [JobInput {
            dir: inputs_dir.clone(),
            name: "scene.py".into(),
        }];
        let spec = JobSpec {
            program: "C:\\Blender\\python.exe".into(),
            args: vec!["{in}\\scene.py".into()],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        let render_pc = profile::fixture("renderpc", "192.168.9.60");
        let den = profile::fixture("den-pc", "192.168.9.61");
        let manifest = Bridge::manifest(&input).unwrap();
        assert_eq!(manifest.len(), 1);
        assert_eq!((manifest[0].name.as_str(), manifest[0].size), ("scene.py", 20));
        let digest = request_digest(&spec, &manifest);
        let (first, existed) = bridge.reserve("render-1", &render_pc, &digest, &manifest).unwrap();
        assert!(!existed);
        assert_eq!(first.state, "submitted");
        // The same request again is the same reservation.
        let (again, existed) = bridge.reserve("render-1", &render_pc, &digest, &manifest).unwrap();
        assert!(existed);
        assert_eq!(again, first);
        // The scene file changes; the arguments do not. Same id: refused.
        fs::write(inputs_dir.join("scene.py"), "print('edited scene')").unwrap();
        let edited = Bridge::manifest(&input).unwrap();
        let edited_digest = request_digest(&spec, &edited);
        assert_ne!(edited_digest, digest, "the digest covers the file's contents");
        assert_eq!(bridge.reserve("render-1", &render_pc, &edited_digest, &edited).unwrap_err().kind, ErrorKind::JobFailed);
        // Another helper under the same id: refused.
        assert_eq!(bridge.reserve("render-1", &den, &digest, &manifest).unwrap_err().kind, ErrorKind::JobFailed);
        // A different computer enrolled later under the same name and id is
        // another enrollment: it does not inherit the earlier helper's job.
        let mut replacement = render_pc.clone();
        replacement.enrollment = "a-later-enrollment".into();
        assert_eq!(bridge.reserve("render-1", &replacement, &digest, &manifest).unwrap_err().kind, ErrorKind::JobFailed);
        assert_eq!(bridge.entry_for(&replacement, "render-1").unwrap_err().title, "This computer has no record of that job");
        assert_eq!(bridge.ledger("render-1").unwrap(), Some(first.clone()));
        // Two senders of one id at once: the second is refused while the
        // first holds the request.
        let held = bridge.lock_request("render-1").unwrap();
        assert_eq!(bridge.lock_request("render-1").unwrap_err().kind, ErrorKind::GpuBusy);
        drop(held);
        assert!(bridge.lock_request("render-1").is_ok());
        // Input names are checked before anything is read or sent.
        for bad in ["NUL", "..\\x", "a b"] {
            let unsafe_input = [JobInput { dir: inputs_dir.clone(), name: bad.into() }];
            assert!(Bridge::manifest(&unsafe_input).is_err(), "{bad}");
        }
        // Names that differ only by case are one file on the helper, even
        // when another name sorts between them.
        for name in ["A.txt", "B.txt", "a.txt"] {
            fs::write(inputs_dir.join(name), name).ok();
        }
        let folded: Vec<JobInput> = ["A.txt", "B.txt", "a.txt"].iter().map(|n| JobInput { dir: inputs_dir.clone(), name: n.to_string() }).collect();
        assert!(Bridge::manifest(&folded).is_err());
        assert!(Bridge::manifest(&folded[..2]).is_ok());
        assert!(bridge.ledger("../x").is_err());
    }

    #[test]
    fn a_result_is_accepted_only_for_the_request_helper_and_payload_it_was_sent_as() {
        let (_state, bridge) = bridge();
        let render_pc = bridge.profiles.add(profile::fixture("renderpc", "192.168.9.40")).unwrap();
        bridge.profiles.add(profile::fixture("den-pc", "192.168.9.41")).unwrap();
        let (mut entry, _) = bridge.reserve("render-1", &render_pc, "digest-1", &[]).unwrap();
        let receipt = |request_id: &str, digest: &str, state| Receipt {
            request_id: request_id.into(),
            digest: digest.into(),
            state,
            started_at: 1,
            exit_code: Some(0),
            cancelled: false,
            timed_out: false,
            elapsed_s: 1.0,
            outputs: Vec::new(),
            gpu_index: Some(0),
            gpu_process_seen: None,
            inventory: protocol::Inventory::Complete,
            outputs_skipped: 0,
            owner: render_pc.enrollment_id(),
        };
        // A well-formed receipt for another request, or for another payload
        // under this id, is not this job's result.
        assert!(bridge.bind("RenderPC", &entry, receipt("render-1", "digest-1", ReceiptState::Finished)).is_ok());
        // Nor is one another computer's request left under this id.
        let mut theirs = receipt("render-1", "digest-1", ReceiptState::Finished);
        theirs.owner = "another-computers-enrollment".into();
        assert_eq!(bridge.bind("RenderPC", &entry, theirs).unwrap_err().kind, ErrorKind::JobFailed);
        for (id, digest) in [("render-2", "digest-1"), ("render-1", "digest-2")] {
            assert_eq!(
                bridge.bind("RenderPC", &entry, receipt(id, digest, ReceiptState::Finished)).unwrap_err().kind,
                ErrorKind::JobFailed,
                "{id} {digest}"
            );
        }
        // Nothing is fetched until this computer holds a finished, bound
        // receipt for that helper.
        assert!(bridge.finished_receipt("renderpc", "render-1").is_err(), "only submitted so far");
        entry.state = "finished".into();
        entry.receipt = Some(receipt("render-2", "digest-1", ReceiptState::Finished));
        bridge.write_ledger(&entry).unwrap();
        assert!(bridge.finished_receipt("renderpc", "render-1").is_err(), "a receipt for another request");
        entry.receipt = Some(receipt("render-1", "digest-1", ReceiptState::Interrupted));
        bridge.write_ledger(&entry).unwrap();
        assert!(bridge.finished_receipt("renderpc", "render-1").is_err(), "not finished");
        entry.receipt = Some(receipt("render-1", "digest-1", ReceiptState::Finished));
        bridge.write_ledger(&entry).unwrap();
        assert!(bridge.finished_receipt("renderpc", "render-1").is_ok());
        // The same job asked of another helper, or a job never sent: refused
        // before any dial (these helpers have no pin, so a dial would say so).
        assert_eq!(bridge.finished_receipt("den-pc", "render-1").unwrap_err().kind, ErrorKind::JobFailed);
        assert_eq!(bridge.reconcile("den-pc", "render-1").unwrap_err().title, "This computer has no record of that job");
        assert_eq!(bridge.reconcile("renderpc", "never-sent").unwrap_err().title, "This computer has no record of that job");
        assert!(bridge.fetch_outputs("den-pc", "render-1", &["pulled"]).is_err());
    }

    /// A helper that counts what it is asked to do.
    #[derive(Default)]
    struct Counting {
        asked: std::sync::atomic::AtomicU32,
        prepared: std::sync::atomic::AtomicU32,
        uploaded: std::sync::atomic::AtomicU32,
        ran: std::sync::atomic::AtomicU32,
        /// What the helper says it holds for a request. None: no record.
        holds: std::sync::Mutex<Option<Receipt>>,
        fail_upload: AtomicBool,
        /// How the next run ends: None finishes; Some is that error.
        run_fails: std::sync::Mutex<Option<BridgeError>>,
    }
    impl Counting {
        fn counts(&self) -> (u32, u32, u32, u32) {
            use std::sync::atomic::Ordering::SeqCst;
            (self.asked.load(SeqCst), self.prepared.load(SeqCst), self.uploaded.load(SeqCst), self.ran.load(SeqCst))
        }
    }
    impl Dispatch for Counting {
        fn receipt(&self, _: &str) -> Result<Option<Receipt>> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.holds.lock().unwrap().clone())
        }
        fn gpus(&self, _required:Option<&str>) -> Result<Vec<GpuInfo>> {
            Ok(protocol::parse_nvidia_smi("0, NVIDIA GeForce RTX 4090, 24564, 3739, 610.88, 2, 41\n"))
        }
        fn prepare(&self, _: &str) -> Result<()> {
            self.prepared.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn upload(&self, _: &str, _: &JobInput) -> Result<()> {
            self.uploaded.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail_upload.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(BridgeError::new(ErrorKind::Transfer, "t", "d", "f"));
            }
            Ok(())
        }
        fn run(&self, request_id: &str, digest: &str, _: &JobSpec, _: &[InputFile], gpu_index: u32, _: &AtomicBool, _: &mut dyn FnMut(&JobEvent)) -> Result<job::JobOutcome> {
            self.ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(error) = self.run_fails.lock().unwrap().take() {
                return Err(error);
            }
            Ok(job::JobOutcome {
                receipt: Receipt {
                    request_id: request_id.into(),
                    digest: digest.into(),
                    state: ReceiptState::Finished,
                    started_at: 1,
                    exit_code: Some(0),
                    cancelled: false,
                    timed_out: false,
                    elapsed_s: 2.0,
                    outputs: Vec::new(),
                    gpu_index: Some(gpu_index),
                    gpu_process_seen: None,
                    inventory: protocol::Inventory::Complete,
                    outputs_skipped: 0,
                    owner: String::new(),
                },
                replayed: false,
                cancel: job::Cancel::NotRequested,
                dropped_logs: 0,
            })
        }
    }

    #[test]
    fn a_repeat_of_a_finished_request_never_prepares_uploads_or_runs() {
        let (state, bridge) = bridge();
        let mut helper = profile::fixture("renderpc", "192.168.9.70");
        helper.worker = Some(profile::WorkerState {
            version: protocol::WORKER_VERSION.into(),
            sha256: "ab".repeat(32),
            installed_at: 1,
            rollback_left: false,
        });
        let inputs_dir = state.path().join("in");
        fs::create_dir_all(&inputs_dir).unwrap();
        fs::write(inputs_dir.join("scene.py"), "print('scene')").unwrap();
        let inputs = [JobInput {
            dir: inputs_dir,
            name: "scene.py".into(),
        }];
        let spec = JobSpec {
            program: "C:\\Blender\\python.exe".into(),
            args: vec!["{in}\\scene.py".into()],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        let go = |id: &str| bridge.submit(&helper, &fake, id, &spec, &inputs, 256, &cancel, &mut |_| {});

        // The job runs once and this computer records its completion.
        let first = go("render-1").unwrap();
        assert!(!first.replayed);
        assert_eq!(fake.counts(), (0, 1, 1, 1));
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "finished");
        // The helper then loses the job (its folder was cleaned after the
        // files came home, or its worker was reinstalled): it reports no
        // record. The identical request is retried.
        *fake.holds.lock().unwrap() = None;
        let again = go("render-1").unwrap();
        assert!(again.replayed);
        assert_eq!(again.receipt, first.receipt, "the local, bound receipt is the answer");
        assert_eq!(fake.counts(), (0, 1, 1, 1), "zero prepare, upload and run calls; the helper is not even asked");

        // Dispatched, and then nobody saw it finish: unknown.
        *fake.run_fails.lock().unwrap() = Some(crate::explain::result_unknown("RenderPC"));
        assert_eq!(go("render-2").unwrap_err().kind, ErrorKind::ResultUnknown);
        assert_eq!(fake.counts(), (0, 2, 2, 2));
        assert_eq!(bridge.ledger("render-2").unwrap().unwrap().state, "unknown");
        // Retried while neither side holds a terminal receipt: the helper is
        // asked, has no record, and the result stays unknown. Not run again.
        let retried = go("render-2").unwrap_err();
        assert_eq!(retried.kind, ErrorKind::ResultUnknown);
        assert!(retried.detail.contains("did not run it again"));
        assert_eq!(fake.counts(), (1, 2, 2, 2), "asked once; zero new prepare, upload or run calls");
        assert_eq!(go("render-2").unwrap_err().kind, ErrorKind::ResultUnknown);
        assert_eq!(fake.counts(), (2, 2, 2, 2));
        // When the helper does hold the receipt, that is the answer, and
        // still nothing is prepared, uploaded or run.
        let held = bridge.ledger("render-2").unwrap().unwrap();
        let mut receipt = first.receipt.clone();
        receipt.request_id = "render-2".into();
        receipt.digest = held.digest.clone();
        *fake.holds.lock().unwrap() = Some(receipt);
        assert!(go("render-2").unwrap().replayed);
        assert_eq!(fake.counts(), (3, 2, 2, 2));
        *fake.holds.lock().unwrap() = None;

        // Reserved but never dispatched (the upload failed): nothing can
        // have run, so a retry goes ahead.
        fake.fail_upload.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(go("render-3").unwrap_err().kind, ErrorKind::Transfer);
        assert_eq!(bridge.ledger("render-3").unwrap().unwrap().state, "submitted");
        assert_eq!(fake.counts(), (3, 3, 3, 2));
        fake.fail_upload.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(!go("render-3").unwrap().replayed);
        assert_eq!(fake.counts(), (4, 4, 4, 3));
        // A run the worker itself refused is a proven "did not run" too.
        *fake.run_fails.lock().unwrap() = Some(job::refusal("RenderPC", protocol::codes::PROGRAM_MISSING, false));
        assert_eq!(go("render-4").unwrap_err().kind, ErrorKind::JobFailed);
        assert_eq!(bridge.ledger("render-4").unwrap().unwrap().state, "submitted");

        // The RTX Bridge chat's seventh review: the first record of a job was
        // created under its final name and then written, so a stop or a full
        // disk mid-write left an empty or cut-off record, and every retry of
        // that id failed to read it, for good. Now a publication cut off
        // mid-write leaves no record at all; nothing was sent; the retry of
        // the same id reserves it and the job is dispatched exactly once.
        let before = fake.counts();
        CUT_OFF.with(|cut| cut.set(true));
        assert!(go("render-5").is_err());
        assert!(bridge.ledger("render-5").unwrap().is_none(), "no record, rather than a cut-off one");
        assert!(state.path().join("bridge").join("jobs").join(".render-5.json.new").exists(), "only the cut-off temporary, under another name");
        assert!(!bridge.ledger_entries().iter().any(|entry| entry.request_id == "render-5"));
        assert_eq!(fake.counts(), before, "nothing was prepared, uploaded or run");
        let sent = go("render-5").unwrap();
        assert!(!sent.replayed);
        assert_eq!(fake.counts(), (before.0, before.1 + 1, before.2 + 1, before.3 + 1), "dispatched once");
        assert_eq!(bridge.ledger("render-5").unwrap().unwrap().state, "finished");
        assert!(!state.path().join("bridge").join("jobs").join(".render-5.json.new").exists());
        assert!(go("render-5").unwrap().replayed);
        assert_eq!(fake.counts(), (before.0, before.1 + 1, before.2 + 1, before.3 + 1), "and never again");
    }
    thread_local! {
        /// The next initial job record on this thread is cut off mid-write.
        static CUT_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    pub(super) fn publication_cut_off() -> bool {
        CUT_OFF.with(|cut| cut.replace(false))
    }

    /// A helper whose job sessions are played by a script standing in for
    /// ssh, through the real `job::run`. It has no record of any job.
    #[cfg(windows)]
    struct Scripted {
        tools: Tools,
        route: Route,
        asked: std::sync::atomic::AtomicU32,
        ran: std::sync::atomic::AtomicU32,
    }
    #[cfg(windows)]
    impl Dispatch for Scripted {
        fn receipt(&self, _: &str) -> Result<Option<Receipt>> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(None)
        }
        fn gpus(&self, _required:Option<&str>) -> Result<Vec<GpuInfo>> {
            Ok(protocol::parse_nvidia_smi("0, NVIDIA GeForce RTX 4090, 24564, 3739, 610.88, 2, 41\n"))
        }
        fn prepare(&self, _: &str) -> Result<()> {
            Ok(())
        }
        fn upload(&self, _: &str, _: &JobInput) -> Result<()> {
            Ok(())
        }
        fn run(&self, request_id: &str, digest: &str, spec: &JobSpec, inputs: &[InputFile], gpu_index: u32, cancel: &AtomicBool, on_event: &mut dyn FnMut(&JobEvent)) -> Result<job::JobOutcome> {
            self.ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            job::run(&self.tools, &self.route, "RenderPC", request_id, digest, "", spec, inputs, Some(gpu_index), cancel, on_event)
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_job_that_started_and_then_got_an_unfamiliar_refusal_is_never_sent_again() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let script = state.path().join("fake-ssh.cmd");
        // Signed in; the worker says the job started, then answers with a
        // word this version doesn't know.
        fs::write(
            &script,
            "@echo off\r\necho Authenticated to 192.168.9.71 ([192.168.9.71]:22) using \"publickey\". 1>&2\r\necho {\"event\":\"started\",\"request_id\":\"render-1\",\"pid\":7,\"worker\":\"0.0.1\"}\r\necho {\"event\":\"error\",\"code\":\"no_such_word\"}\r\nexit /b 3\r\n",
        )
        .unwrap();
        let helper_side = Scripted {
            tools: Tools { ssh: script, scp: "scp".into() },
            route: Route {
                profile: state.path().join("ssh.conf"),
                known_hosts: state.path().join("known_hosts"),
                alias: "reelwright-renderpc".into(),
            },
            asked: Default::default(),
            ran: Default::default(),
        };
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let error = bridge.submit(&helper, &helper_side, "render-1", &spec, &inputs, 256, &cancel, &mut |e| events.push(e.clone())).unwrap_err();
        assert!(matches!(events.first(), Some(JobEvent::Started { .. })), "{events:?}");
        assert_eq!(error.kind, ErrorKind::ResultUnknown, "{error:?}");
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "unknown", "not reset to submitted");
        // The helper has no receipt for it. The retry asks, and runs nothing.
        let retried = bridge.submit(&helper, &helper_side, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(retried.kind, ErrorKind::ResultUnknown);
        assert!(retried.detail.contains("did not run it again"));
        use std::sync::atomic::Ordering::SeqCst;
        assert_eq!((helper_side.asked.load(SeqCst), helper_side.ran.load(SeqCst)), (1, 1), "one dispatch, ever");
    }

    #[test]
    fn only_a_refusal_that_proves_nothing_ran_frees_the_id() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        let go = |id: &str| bridge.submit(&helper, &fake, id, &spec, &inputs, 256, &cancel, &mut |_| {});
        for (n, (code, after_start)) in [("no_such_word", true), (protocol::codes::PROGRAM_MISSING, true), ("no_such_word", false)].into_iter().enumerate() {
            let id = format!("render-{n}");
            *fake.run_fails.lock().unwrap() = Some(job::refusal("RenderPC", code, after_start));
            assert_eq!(go(&id).unwrap_err().kind, ErrorKind::ResultUnknown, "{code} {after_start}");
            assert_eq!(bridge.ledger(&id).unwrap().unwrap().state, "unknown", "{code} {after_start}");
            let (_, prepared, uploaded, ran) = fake.counts();
            assert_eq!(go(&id).unwrap_err().kind, ErrorKind::ResultUnknown);
            let (_, prepared_now, uploaded_now, ran_now) = fake.counts();
            assert_eq!((prepared_now, uploaded_now, ran_now), (prepared, uploaded, ran), "{code} {after_start}: no second dispatch");
        }
        // A proven pre-start refusal frees the id, and the retry goes ahead.
        *fake.run_fails.lock().unwrap() = Some(job::refusal("RenderPC", protocol::codes::INPUT_MISMATCH, false));
        assert_eq!(go("render-9").unwrap_err().kind, ErrorKind::JobFailed);
        assert_eq!(bridge.ledger("render-9").unwrap().unwrap().state, "submitted");
        assert!(!go("render-9").unwrap().replayed);
    }

    #[test]
    fn an_interrupted_record_is_never_answered_with_an_older_running_receipt() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        // The worker says "interrupted" without a receipt.
        *fake.run_fails.lock().unwrap() = Some(job::refusal("RenderPC", protocol::codes::INTERRUPTED, false));
        assert_eq!(bridge.submit(&helper, &fake, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err().kind, ErrorKind::ResultUnknown);
        let entry = bridge.ledger("render-1").unwrap().unwrap();
        assert_eq!((entry.state.as_str(), entry.receipt.is_none()), ("interrupted", true));
        // A stale "running" receipt arrives: the answer is the stronger
        // "interrupted", by check and by resubmission, never "running".
        *fake.holds.lock().unwrap() = Some(receipt_for(&entry, ReceiptState::Running));
        let checked = bridge.reconcile_with(&helper, &fake, "render-1").unwrap_err();
        assert!(checked.kind == ErrorKind::ResultUnknown && checked.title.contains("interrupted"), "{checked:?}");
        let resent = bridge.submit(&helper, &fake, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err();
        assert!(resent.title.contains("interrupted"), "{resent:?}");
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap(), entry, "the record is unchanged");
        // The helper's own interrupted receipt fills the gap and is the
        // answer from then on, even when a stale "running" comes back.
        let interrupted = receipt_for(&entry, ReceiptState::Interrupted);
        *fake.holds.lock().unwrap() = Some(interrupted.clone());
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap(), interrupted);
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().receipt, Some(interrupted.clone()));
        *fake.holds.lock().unwrap() = Some(receipt_for(&entry, ReceiptState::Running));
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap(), interrupted);
        assert_eq!(fake.counts().3, 1, "never run again");
    }

    #[test]
    fn clean_and_cancel_reach_only_this_enrollments_own_jobs() {
        let (state, bridge) = bridge();
        // Saved with no pin: any request that got as far as dialing would be
        // refused as not trusted, so each refusal below came before a dial.
        let helper = bridge.profiles.add(profile::fixture("renderpc", "192.168.9.72")).unwrap();
        let (inputs, spec) = a_job(&state);
        let manifest = Bridge::manifest(&inputs).unwrap();
        let digest = request_digest(&spec, &manifest);
        let mut other = profile::fixture("renderpc", "192.168.9.72");
        other.enrollment = "an-earlier-enrollment".into();
        bridge.reserve("theirs", &other, &digest, &manifest).unwrap();
        let (mut retired, _) = bridge.reserve("retired", &helper, &digest, &manifest).unwrap();
        retired.retired_at = Some(1);
        bridge.write_ledger(&retired).unwrap();
        for job in ["never-sent", "theirs", "retired"] {
            for refused in [bridge.clean_job(&helper.id, job).unwrap_err(), bridge.cancel_job(&helper.id, job).unwrap_err()] {
                assert_eq!(refused.title, "This computer has no record of that job", "{job}");
            }
        }
        // Its own job, only reserved (never confirmed sent): a reservation
        // authorizes neither, and nothing is dialed.
        let (mut mine, _) = bridge.reserve("mine", &helper, &digest, &manifest).unwrap();
        for refused in [bridge.clean_job(&helper.id, "mine").unwrap_err(), bridge.cancel_job(&helper.id, "mine").unwrap_err()] {
            assert!(refused.title.contains("never reached"), "{refused:?}");
        }
        // Sent, and not seen to finish: a cancel gets as far as the dial; a
        // clean is refused here, because only a finished job is cleaned.
        mine.state = "dispatched".into();
        bridge.write_ledger(&mine).unwrap();
        assert_eq!(bridge.cancel_job(&helper.id, "mine").unwrap_err().kind, ErrorKind::NotTrusted);
        assert!(bridge.clean_job(&helper.id, "mine").unwrap_err().title.contains("hasn't seen that job finish"));
        // Known to be cut off: nothing to cancel, nothing cleaned.
        mine.state = "interrupted".into();
        bridge.write_ledger(&mine).unwrap();
        assert_eq!(bridge.cancel_job(&helper.id, "mine").unwrap_err().worker_code(), Some(protocol::codes::NOT_RUNNING));
        assert!(bridge.clean_job(&helper.id, "mine").is_err());
        // Finished, with its bound receipt here: a clean gets as far as the
        // dial, and a cancel is refused before one.
        mine.state = "finished".into();
        mine.receipt = Some(receipt_for(&mine, ReceiptState::Finished));
        bridge.write_ledger(&mine).unwrap();
        assert_eq!(bridge.clean_job(&helper.id, "mine").unwrap_err().kind, ErrorKind::NotTrusted);
        assert_eq!(bridge.cancel_job(&helper.id, "mine").unwrap_err().worker_code(), Some(protocol::codes::NOT_RUNNING));
        // A finished receipt whose file list the worker couldn't prove whole
        // is never fetched: refused before any dial, the results already
        // here untouched.
        let earlier = bridge.data_root().join("pulled");
        fs::create_dir_all(&earlier).unwrap();
        fs::write(earlier.join("frame_0001.jpg"), b"earlier, whole").unwrap();
        for (inventory, says) in [
            (protocol::Inventory::TooMany, "more than 2,000"),
            (protocol::Inventory::Unreadable, "couldn't read"),
            (protocol::Inventory::Unlistable, "couldn't read"),
            (protocol::Inventory::Unproven, "older worker"),
        ] {
            let mut partial = receipt_for(&mine, ReceiptState::Finished);
            partial.inventory = inventory;
            partial.outputs = vec![protocol::OutputFile { name: "frame_0001.jpg".into(), size: 3, sha256: "ab".repeat(32) }];
            mine.receipt = Some(partial);
            bridge.write_ledger(&mine).unwrap();
            let refused = bridge.fetch_outputs(&helper.id, "mine", &["pulled"]).unwrap_err();
            assert!(refused.kind == ErrorKind::Transfer && refused.detail.contains(says), "{inventory:?}: {refused:?}");
            assert_eq!(fs::read(earlier.join("frame_0001.jpg")).unwrap(), b"earlier, whole");
        }
        assert_eq!(fs::read_dir(&earlier).unwrap().count(), 1);
    }

    /// A helper with a worker, saved, and a job with one input file.
    fn sendable(state: &tempfile::TempDir, bridge: &Bridge) -> (HelperProfile, [JobInput; 1], JobSpec) {
        let mut helper = profile::fixture("renderpc", "192.168.9.71");
        helper.worker = Some(profile::WorkerState {
            version: protocol::WORKER_VERSION.into(),
            sha256: "ab".repeat(32),
            installed_at: 1,
            rollback_left: false,
        });
        let helper = bridge.profiles.add(helper).unwrap();
        let (inputs, spec) = a_job(state);
        (helper, inputs, spec)
    }
    fn a_job(state: &tempfile::TempDir) -> ([JobInput; 1], JobSpec) {
        let inputs_dir = state.path().join("in");
        fs::create_dir_all(&inputs_dir).unwrap();
        fs::write(inputs_dir.join("scene.py"), "print('scene')").unwrap();
        let spec = JobSpec {
            program: "C:\\Blender\\python.exe".into(),
            args: vec!["{in}\\scene.py".into()],
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        ([JobInput { dir: inputs_dir, name: "scene.py".into() }], spec)
    }
    fn receipt_for(entry: &LedgerEntry, state: ReceiptState) -> Receipt {
        Receipt {
            request_id: entry.request_id.clone(),
            digest: entry.digest.clone(),
            state,
            started_at: 1,
            exit_code: (state == ReceiptState::Finished).then_some(0),
            cancelled: false,
            timed_out: false,
            elapsed_s: 1.0,
            outputs: Vec::new(),
            gpu_index: Some(0),
            gpu_process_seen: None,
            inventory: protocol::Inventory::Complete,
            outputs_skipped: 0,
            owner: entry.enrollment.clone(),
        }
    }

    #[test]
    fn the_workers_already_running_and_interrupted_are_evidence_that_survives_a_lost_record() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        let go = |id: &str| bridge.submit(&helper, &fake, id, &spec, &inputs, 256, &cancel, &mut |_| {});
        // The run is refused with "already running": something under this id
        // holds the job's lock on the helper. That is not "did not run".
        *fake.run_fails.lock().unwrap() = Some(worker::coded("RenderPC", protocol::codes::ALREADY_RUNNING));
        assert_eq!(go("render-1").unwrap_err().kind, ErrorKind::GpuBusy);
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "running", "not reset to submitted");
        // The helper then loses its record. The retry is not run: the result
        // is unknown, and the card says it was seen running.
        let retried = go("render-1").unwrap_err();
        assert_eq!(retried.kind, ErrorKind::ResultUnknown);
        assert!(retried.detail.contains("said it was running") && retried.detail.contains("did not run it again"), "{retried:?}");
        assert_eq!(fake.counts(), (1, 1, 1, 1), "asked once; no second prepare, upload or run");
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "running", "the stronger evidence is kept");
        // "Interrupted" is evidence too, and terminal.
        *fake.run_fails.lock().unwrap() = Some(worker::coded("RenderPC", protocol::codes::INTERRUPTED));
        assert_eq!(go("render-2").unwrap_err().kind, ErrorKind::ResultUnknown);
        assert_eq!(bridge.ledger("render-2").unwrap().unwrap().state, "interrupted");
        assert_eq!(go("render-2").unwrap_err().kind, ErrorKind::ResultUnknown);
        assert_eq!(fake.counts(), (2, 2, 2, 2), "never run again");
        // A refusal that proves nothing ran still frees the id, as before.
        *fake.run_fails.lock().unwrap() = Some(job::refusal("RenderPC", protocol::codes::CLOSED, false));
        assert_eq!(go("render-3").unwrap_err().kind, ErrorKind::WorkerFailed);
        assert_eq!(bridge.ledger("render-3").unwrap().unwrap().state, "submitted");
    }

    #[test]
    fn check_result_never_turns_a_missing_record_into_start_again_and_finished_is_terminal() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        // A job dispatched and then lost: unknown.
        *fake.run_fails.lock().unwrap() = Some(crate::explain::result_unknown("RenderPC"));
        assert!(bridge.submit(&helper, &fake, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).is_err());
        // "Check result" with no record on the helper: unknown, not "failed,
        // start it again", exactly as a resubmission says.
        let checked = bridge.reconcile_with(&helper, &fake, "render-1").unwrap_err();
        assert_eq!(checked.kind, ErrorKind::ResultUnknown);
        assert!(checked.title.starts_with("Nobody knows") && checked.detail.contains("did not run it again"), "{checked:?}");
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "unknown");
        // The helper says running: recorded. Then finished: recorded, terminal.
        let entry = bridge.ledger("render-1").unwrap().unwrap();
        *fake.holds.lock().unwrap() = Some(receipt_for(&entry, ReceiptState::Running));
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap().state, ReceiptState::Running);
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "running");
        let finished = receipt_for(&entry, ReceiptState::Finished);
        *fake.holds.lock().unwrap() = Some(finished.clone());
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap(), finished);
        // A stale "running" (or "interrupted") afterwards changes nothing:
        // the finished receipt is the answer and the record keeps it. (The
        // finished record answers before the helper is even asked.)
        for stale in [ReceiptState::Running, ReceiptState::Interrupted] {
            *fake.holds.lock().unwrap() = Some(receipt_for(&entry, stale));
            assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap(), finished);
            let mut record = bridge.ledger("render-1").unwrap().unwrap();
            assert_eq!((record.state.as_str(), record.receipt.clone()), ("finished", Some(finished.clone())));
            // Even applied directly, an older observation never replaces it.
            assert_eq!(bridge.observe("RenderPC", &mut record, receipt_for(&entry, stale)).unwrap(), finished);
            assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "finished");
        }
        // A job reserved but never sent: Check result says so plainly.
        let manifest = Bridge::manifest(&inputs).unwrap();
        bridge.reserve("render-2", &helper, &request_digest(&spec, &manifest), &manifest).unwrap();
        *fake.holds.lock().unwrap() = None;
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-2").unwrap_err().title, "That job never reached renderpc");
    }

    /// A helper whose receipt lookup waits until it is told to answer.
    struct Slow {
        asked: std::sync::Barrier,
        answer: std::sync::Barrier,
        holds: Receipt,
    }
    impl Dispatch for Slow {
        fn receipt(&self, _: &str) -> Result<Option<Receipt>> {
            self.asked.wait();
            self.answer.wait();
            Ok(Some(self.holds.clone()))
        }
        fn gpus(&self, _required:Option<&str>) -> Result<Vec<GpuInfo>> {
            unreachable!()
        }
        fn prepare(&self, _: &str) -> Result<()> {
            unreachable!()
        }
        fn upload(&self, _: &str, _: &JobInput) -> Result<()> {
            unreachable!()
        }
        fn run(&self, _: &str, _: &str, _: &JobSpec, _: &[InputFile], _: u32, _: &AtomicBool, _: &mut dyn FnMut(&JobEvent)) -> Result<job::JobOutcome> {
            unreachable!()
        }
    }

    #[test]
    fn a_check_in_flight_holds_the_job_so_nothing_else_writes_its_record_meanwhile() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        *fake.run_fails.lock().unwrap() = Some(crate::explain::result_unknown("RenderPC"));
        assert!(bridge.submit(&helper, &fake, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).is_err());
        let entry = bridge.ledger("render-1").unwrap().unwrap();
        let slow = Slow {
            asked: std::sync::Barrier::new(2),
            answer: std::sync::Barrier::new(2),
            holds: receipt_for(&entry, ReceiptState::Running),
        };
        std::thread::scope(|scope| {
            let checking = scope.spawn(|| bridge.reconcile_with(&helper, &slow, "render-1"));
            slow.asked.wait();
            // While that check waits on the helper, a resubmission and a second
            // check are refused at the job's lock, before they read or write
            // anything.
            let before = fs::read(bridge.ledger_file("render-1").unwrap()).unwrap();
            let finished = receipt_for(&entry, ReceiptState::Finished);
            *fake.holds.lock().unwrap() = Some(finished);
            assert_eq!(bridge.submit(&helper, &fake, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err().kind, ErrorKind::GpuBusy);
            assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap_err().kind, ErrorKind::GpuBusy);
            assert_eq!(fs::read(bridge.ledger_file("render-1").unwrap()).unwrap(), before, "nothing wrote the record meanwhile");
            slow.answer.wait();
            assert_eq!(checking.join().unwrap().unwrap().state, ReceiptState::Running);
        });
        // Afterwards the finished receipt is taken, and stays.
        assert_eq!(bridge.reconcile_with(&helper, &fake, "render-1").unwrap().state, ReceiptState::Finished);
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "finished");
    }

    #[test]
    fn a_job_recorded_before_enrollments_is_kept_for_inspection_and_never_adopted() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let manifest = Bridge::manifest(&inputs).unwrap();
        let digest = request_digest(&spec, &manifest);
        // What an earlier version wrote: no enrollment, and a finished receipt.
        fs::create_dir_all(bridge.root().join("jobs")).unwrap();
        let old = LedgerEntry {
            request_id: "old-1".into(),
            helper_id: helper.id.clone(),
            enrollment: String::new(),
            digest: digest.clone(),
            inputs: manifest.clone(),
            submitted_at: 1,
            state: "finished".into(),
            receipt: None,
            retired_at: None,
        };
        let mut old = old;
        old.receipt = Some(receipt_for(&old, ReceiptState::Finished));
        let file = bridge.ledger_file("old-1").unwrap();
        fs::write(&file, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        let bytes = fs::read(&file).unwrap();
        // It is told apart from a job this computer never sent...
        assert_eq!(bridge.historical_jobs(), vec![old.clone()]);
        assert_eq!(bridge.finished_receipt(&helper.id, "old-1").unwrap_err().title, "That job is from an earlier version of Reelwright");
        assert_eq!(bridge.finished_receipt(&helper.id, "never-sent").unwrap_err().title, "This computer has no record of that job");
        // ...it is not resent, adopted or bound to the helper that is saved
        // now (which could be a replacement PC under the same name)...
        let cancel = AtomicBool::new(false);
        let fake = Counting::default();
        let refused = bridge.submit(&helper, &fake, "old-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(refused.title, "That job is from an earlier version of Reelwright");
        assert_eq!(bridge.reconcile_with(&helper, &fake, "old-1").unwrap_err().title, refused.title);
        assert_eq!(fake.counts(), (0, 0, 0, 0), "the helper was never asked or sent anything");
        // ...and its record is exactly as it was.
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }

    #[test]
    fn removing_a_helper_waits_for_this_computers_jobs_and_retires_them() {
        let (state, bridge) = bridge();
        let blob = STANDARD.encode(b"render-pc's host key");
        let helper = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &blob, &trust::fingerprint(&blob).unwrap()).unwrap();
        let folder = bridge.root().join("helpers").join(&helper.id);
        assert!(folder.join("known_hosts").is_file());
        // A job this computer sent it, still unknown.
        let (inputs, spec) = a_job(&state);
        let manifest = Bridge::manifest(&inputs).unwrap();
        let (entry, _) = bridge.reserve("render-1", &helper, &request_digest(&spec, &manifest), &manifest).unwrap();
        // A scene a stopped test render left in this computer's staging.
        fs::create_dir_all(bridge.root().join("staging").join("render-1")).unwrap();
        fs::write(bridge.root().join("staging/render-1/scene.py"), "left behind").unwrap();

        // While this computer is using the helper (a job, a check or a copy
        // holds it shared), it cannot be removed or forgotten, and nothing
        // changes.
        let job_running = bridge.helper_lock(&helper, false).unwrap();
        assert_eq!(bridge.forget(&helper.id).unwrap_err().kind, ErrorKind::GpuBusy);
        assert_eq!(bridge.remove_helper(&helper.id, true).unwrap_err().kind, ErrorKind::GpuBusy);
        assert_eq!(bridge.remove_worker(&helper.id, &helper.enrollment).unwrap_err().kind, ErrorKind::GpuBusy);
        assert!(folder.join("known_hosts").is_file() && bridge.helper(&helper.id).is_ok());
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap(), entry);
        drop(job_running);
        // While it is being removed, nothing new starts on it and nothing
        // dials it.
        let removing = bridge.helper_lock(&helper, true).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(bridge.run_job(&helper.id, "render-2", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err().kind, ErrorKind::GpuBusy);
        assert_eq!(bridge.reconcile(&helper.id, "render-1").unwrap_err().kind, ErrorKind::GpuBusy);
        assert_eq!(bridge.test(&helper.id).unwrap_err().kind, ErrorKind::GpuBusy);
        let live = bridge.live(&helper.id);
        assert!(!live.reachable && live.error.unwrap().kind == ErrorKind::GpuBusy);
        drop(removing);

        // Removed (the worker was never installed, so there is none to take
        // off): its pin, profile, slots and lock go; its job is retired.
        let report = bridge.remove_helper(&helper.id, true).unwrap();
        assert_eq!((report.worker, report.retired_jobs), (None, 1));
        assert!(bridge.helpers().unwrap().is_empty());
        assert!(!folder.exists(), "the pinned identity and generated profile are gone");
        assert!(!bridge.root().join("slots").join(&helper.id).exists());
        assert!(fs::read_dir(bridge.root().join("locks")).unwrap().next().is_none(), "no lock file lingers");
        let retired = bridge.ledger("render-1").unwrap().unwrap();
        assert!(retired.retired_at.is_some() && retired.state == entry.state, "kept for inspection, closed for good");
        assert!(!bridge.root().join("staging").join("render-1").exists(), "its leftover staging went too");

        // The same computer, or a replacement, added again under the same
        // name gets the same id but a new enrollment: the retired job is not
        // its job, and cannot be resent or checked through it.
        let again = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &blob, &trust::fingerprint(&blob).unwrap()).unwrap();
        assert_eq!(again.id, helper.id);
        assert_ne!(again.enrollment, helper.enrollment);
        assert_eq!(bridge.finished_receipt(&again.id, "render-1").unwrap_err().title, "This computer has no record of that job");
        assert_eq!(bridge.reserve("render-1", &again, &entry.digest, &manifest).unwrap_err().kind, ErrorKind::JobFailed);
        // And a helper whose worker cannot be removed stays saved.
        let mut with_worker = again.clone();
        with_worker.worker = Some(profile::WorkerState {
            version: protocol::WORKER_VERSION.into(),
            sha256: "ab".repeat(32),
            installed_at: 1,
            rollback_left: false,
        });
        bridge.profiles.update(&again.id, |h| *h = with_worker.clone()).unwrap();
        fs::remove_file(bridge.root().join("helpers").join(&again.id).join("known_hosts")).unwrap();
        assert_eq!(bridge.remove_helper(&again.id, true).unwrap_err().kind, ErrorKind::NotTrusted);
        assert!(bridge.helper(&again.id).is_ok(), "kept, so its worker is not orphaned");
        // Removing it here only, as the owner may choose, still works.
        assert_eq!(bridge.remove_helper(&again.id, false).unwrap().worker, None);
        assert!(bridge.helpers().unwrap().is_empty());
    }

    #[test]
    fn a_helper_without_its_pin_is_never_dialed() {
        let (_state, bridge) = bridge();
        let helper = bridge.profiles.add(profile::fixture("den-pc", "192.168.9.50")).unwrap();
        // Saved, but no pin file was ever written for it.
        let error = bridge.test(&helper.id).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotTrusted);
        // Install and remove are refused the same way, before any step runs.
        assert_eq!(bridge.install_worker(&helper.id, &helper.enrollment, Path::new("C:\\nowhere\\rw-worker.exe")).unwrap_err().kind, ErrorKind::NotTrusted);
        assert_eq!(bridge.remove_worker(&helper.id, &helper.enrollment).unwrap_err().kind, ErrorKind::NotTrusted);
        let live = bridge.live(&helper.id);
        assert!(!live.reachable);
        assert_eq!(live.error.unwrap().kind, ErrorKind::NotTrusted);
        // Forgetting removes the settings and the folder.
        bridge.forget(&helper.id).unwrap();
        assert!(bridge.helpers().unwrap().is_empty());
        assert!(!bridge.root().join("helpers").join("den-pc").exists());
    }

    fn a_worker(sha: &str) -> profile::WorkerState {
        profile::WorkerState {
            version: protocol::WORKER_VERSION.into(),
            sha256: sha.repeat(32),
            installed_at: 1,
            rollback_left: false,
        }
    }
    /// Everything this computer keeps for the helper saved as `id`.
    fn kept_for(bridge: &Bridge, id: &str) -> (HelperProfile, Vec<u8>, bool) {
        (
            bridge.helper(id).unwrap(),
            fs::read(bridge.root().join("helpers").join(id).join("known_hosts")).unwrap(),
            bridge.root().join("slots").join(id).join("gpu-0").exists(),
        )
    }

    #[test]
    fn a_removal_delayed_until_its_id_names_another_enrollment_removes_nothing() {
        let (state, bridge) = bridge();
        let (inputs, spec) = a_job(&state);
        let manifest = Bridge::manifest(&inputs).unwrap();
        let digest = request_digest(&spec, &manifest);
        let first_key = STANDARD.encode(b"the first PC's host key");
        let mut current = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &first_key, &trust::fingerprint(&first_key).unwrap()).unwrap();
        for (round, which) in ["remove_helper", "forget", "remove_worker"].into_iter().enumerate() {
            // The step reads the helper, then waits for its lock. Meanwhile the
            // helper is removed and a replacement PC is added under the same
            // name: same id, new enrollment, with an installed worker, a slot
            // record and a job of its own.
            let replacement = std::rc::Rc::new(std::cell::RefCell::new(None));
            let (other, filled, old) = (bridge.clone(), replacement.clone(), current.clone());
            let (job, digest, manifest) = (format!("replacement-job-{round}"), digest.clone(), manifest.clone());
            while_waiting_for_the_lock(move || {
                other.forget(&old.id).unwrap();
                let key = STANDARD.encode(format!("replacement {round}'s host key"));
                let new = other.trust_observed(&resolved("RenderPC", "192.168.9.80"), &key, &trust::fingerprint(&key).unwrap()).unwrap();
                assert_eq!(new.id, old.id, "the same id is given again");
                let new = other.profiles.update(&new.id, |h| h.worker = Some(a_worker("cd"))).unwrap();
                fs::create_dir_all(other.root().join("slots").join(&new.id).join("gpu-0")).unwrap();
                other.reserve(&job, &new, &digest, &manifest).unwrap();
                *filled.borrow_mut() = Some(new);
            });
            let refused = match which {
                "remove_helper" => bridge.remove_helper(&current.id, true).map(|_| ()),
                "forget" => bridge.forget(&current.id),
                _ => bridge.remove_worker(&current.id, &current.enrollment).map(|_| ()),
            }
            .unwrap_err();
            assert!(refused.title.contains("was replaced"), "{which}: {refused:?}");
            // The replacement is exactly as it was added: its row, its worker
            // record, its pin, its slot records and its job.
            let new = replacement.borrow().clone().unwrap();
            let (row, pin, slots) = kept_for(&bridge, &new.id);
            assert_eq!(row, new, "{which}: the replacement's row is untouched");
            assert!(String::from_utf8(pin).unwrap().contains(&STANDARD.encode(format!("replacement {round}'s host key"))), "{which}: its pin is kept");
            assert!(slots, "{which}: its slot records are kept");
            let job = bridge.ledger(&format!("replacement-job-{round}")).unwrap().unwrap();
            assert!(job.retired_at.is_none() && job.enrollment == new.enrollment, "{which}: its job is not retired");
            assert!(bridge.route(&new).is_ok(), "{which}: it can still be dialed");
            current = new;
        }
        // Naming the enrollment the owner was shown refuses another one at once.
        let refused = bridge.remove_helper_enrolled(&current.id, "an-enrollment-that-is-gone", false).unwrap_err();
        assert!(refused.title.contains("was replaced"));
        assert!(bridge.helper(&current.id).is_ok());
        assert_eq!(bridge.remove_helper_enrolled(&current.id, &current.enrollment, false).unwrap().retired_jobs, 1);
        assert!(bridge.helpers().unwrap().is_empty());
        // The builder's ninth review (P1): Remove worker named only the id, so
        // a replacement made after the card was shown and before the first
        // read was taken for the helper on the card, and its worker removed.
        // It is bound to the card's enrollment now: the card shows the
        // previous enrollment, the id names the replacement at both reads,
        // and nothing is dialed or changed (the replacement can be dialed:
        // a removal that went ahead would have reached it).
        let key = STANDARD.encode(b"the helper on the card");
        let shown_on_card = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &key, &trust::fingerprint(&key).unwrap()).unwrap();
        bridge.forget(&shown_on_card.id).unwrap();
        let key = STANDARD.encode(b"a replacement added after the card was shown");
        let replacement = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &key, &trust::fingerprint(&key).unwrap()).unwrap();
        let replacement = bridge.profiles.update(&replacement.id, |h| h.worker = Some(a_worker("ef"))).unwrap();
        assert_eq!(replacement.id, shown_on_card.id);
        assert!(bridge.route(&replacement).is_ok());
        let refused = bridge.remove_worker(&shown_on_card.id, &shown_on_card.enrollment).unwrap_err();
        assert!(refused.title.contains("was replaced"), "{refused:?}");
        assert_eq!(bridge.helper(&replacement.id).unwrap(), replacement, "the replacement's worker record is untouched");
        bridge.forget(&replacement.id).unwrap();
        // The registry's own operations are conditional on the enrollment too.
        let saved = bridge.profiles.add(profile::fixture("den-pc", "192.168.9.50")).unwrap();
        assert!(bridge.profiles.update_enrolled("den-pc", "not-this-one", |h| h.worker = Some(a_worker("ef"))).is_err());
        assert!(!bridge.profiles.remove_enrolled("den-pc", "not-this-one").unwrap());
        assert_eq!(bridge.helper("den-pc").unwrap(), saved);
    }

    #[cfg(windows)]
    #[test]
    fn a_removal_that_stops_part_way_stays_listed_and_finishes_when_asked_again() {
        use std::os::windows::fs::OpenOptionsExt;
        let (state, bridge) = bridge();
        let blob = STANDARD.encode(b"render-pc's host key");
        let helper = bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &blob, &trust::fingerprint(&blob).unwrap()).unwrap();
        let (inputs, spec) = a_job(&state);
        let manifest = Bridge::manifest(&inputs).unwrap();
        bridge.reserve("render-1", &helper, &request_digest(&spec, &manifest), &manifest).unwrap();
        // Another program has the helper's settings open, so they can't be
        // deleted: the removal stops part way.
        let folder = bridge.root().join("helpers").join(&helper.id);
        let open_elsewhere = fs::OpenOptions::new().read(true).share_mode(0x1).open(folder.join("ssh.conf")).unwrap();
        assert!(bridge.forget(&helper.id).is_err());
        // The helper stays listed, marked, so the owner can finish by id; and
        // nothing dials it meanwhile.
        let marked = bridge.helper(&helper.id).unwrap();
        assert!(marked.removing_since.is_some() && marked.enrollment == helper.enrollment);
        assert_eq!(bridge.test(&helper.id).unwrap_err().title, "RenderPC is being removed");
        assert_eq!(bridge.live(&helper.id).error.unwrap().title, "RenderPC is being removed");
        assert!(bridge.ledger("render-1").unwrap().unwrap().retired_at.is_some(), "its job is already closed");
        drop(open_elsewhere);
        // Asked again, it finishes: nothing is left.
        assert_eq!(bridge.remove_helper(&helper.id, true).unwrap().worker, None);
        assert!(bridge.helpers().unwrap().is_empty());
        assert!(!folder.exists());
    }

    #[test]
    fn a_late_live_check_never_undoes_a_repair_or_reaches_another_enrollment() {
        let (_state, bridge) = bridge();
        let mut helper = profile::fixture("renderpc", "192.168.9.71");
        helper.worker = Some(a_worker("ab"));
        let helper = bridge.profiles.add(helper).unwrap();
        let status = || LiveStatus {
            helper_id: "renderpc".into(),
            reachable: false,
            gpus: Vec::new(),
            worker: None,
            error: None,
            checked_at: 0,
        };
        // A check starts from the worker record it read, then waits on the
        // helper. A repair finishes meanwhile and records the new worker.
        let seen = helper.clone();
        bridge.profiles.update_enrolled("renderpc", &helper.enrollment, |h| h.worker = Some(a_worker("cd"))).unwrap();
        // The check's delayed "no worker" answer does not clear the repair.
        let mut late = status();
        bridge.record_live(&seen, Err(worker::missing("renderpc")), &mut late);
        assert_eq!(late.error.unwrap().kind, ErrorKind::WorkerMissing, "still reported as seen");
        assert_eq!(bridge.helper("renderpc").unwrap().worker, Some(a_worker("cd")), "the repair is kept");
        // Without a repair in between, the same answer clears the record.
        let seen = bridge.helper("renderpc").unwrap();
        bridge.record_live(&seen, Err(worker::missing("renderpc")), &mut status());
        assert_eq!(bridge.helper("renderpc").unwrap().worker, None);
        // A check of an enrollment that was replaced under the same id
        // writes nothing to the replacement.
        let old = bridge.helper("renderpc").unwrap();
        let replacement = bridge
            .profiles
            .update("renderpc", |h| {
                h.enrollment = "the-replacement".into();
                h.worker = Some(a_worker("ef"));
            })
            .unwrap();
        let gpus = protocol::parse_nvidia_smi("0, NVIDIA GeForce RTX 4090, 24564, 3739, 610.88, 2, 41\n");
        bridge.record_live(&old, Ok((gpus, None)), &mut status());
        bridge.record_live(&old, Err(worker::missing("renderpc")), &mut status());
        assert_eq!(bridge.helper("renderpc").unwrap(), replacement);
    }

    #[test]
    fn key_references_from_an_alias_expand_the_home_folder_only() {
        assert_eq!(expand_home("C:/Users/Ada/.ssh/id_ed25519").as_deref(), Some("C:/Users/Ada/.ssh/id_ed25519"));
        assert_eq!(expand_home("%d/.ssh/id_ed25519"), None);
        if let Ok(home) = std::env::var("USERPROFILE") {
            assert_eq!(expand_home("~/.ssh/id_rsa"), Some(format!("{home}\\.ssh/id_rsa")));
        }
    }

    #[test]
    fn the_record_of_the_largest_job_this_version_sends_is_read_back_whole() {
        let (state, bridge) = bridge();
        let helper = bridge.profiles.add(profile::fixture("bigbox", "192.168.9.60")).unwrap();
        let owner = helper.enrollment_id();
        let spec = JobSpec {
            program: "C:\\Blender\\blender.exe".into(),
            args: Vec::new(),
            cwd: None,
            env: Default::default(),
            timeout_s: None,
        };
        // Inputs with the longest name and the widest size a manifest can
        // carry: as many as fit the one request line the worker reads.
        let input = |n: usize| InputFile {
            name: format!("{n:0>122}.blend"),
            size: u64::MAX,
            sha256: "ab".repeat(32),
        };
        let request_id = "r".repeat(64);
        let fits = |count: usize| {
            let manifest: Vec<InputFile> = (0..count).map(input).collect();
            request_fits(&request_id, &"d".repeat(64), &spec, &manifest, &owner).is_ok()
        };
        // The review's case, 2,000 inputs and 2,000 outputs, is well inside.
        let mut most = protocol::MAX_OUTPUTS;
        assert!(fits(most));
        while fits(most + 100) {
            most += 100;
        }
        while fits(most + 1) {
            most += 1;
        }
        let mut entry = LedgerEntry {
            request_id: request_id.clone(),
            helper_id: helper.id.clone(),
            enrollment: owner.clone(),
            digest: "d".repeat(64),
            inputs: (0..most).map(input).collect(),
            submitted_at: u64::MAX,
            state: "finished".into(),
            receipt: None,
            retired_at: Some(u64::MAX),
        };
        let mut receipt = receipt_for(&entry, ReceiptState::Finished);
        receipt.outputs = (0..protocol::MAX_OUTPUTS)
            .map(|n| protocol::OutputFile {
                name: format!("{n:0>128}"),
                size: u64::MAX,
                sha256: "cd".repeat(32),
            })
            .collect();
        entry.receipt = Some(receipt);
        bridge.write_ledger(&entry).unwrap();
        let written = fs::metadata(bridge.ledger_file(&request_id).unwrap()).unwrap().len();
        // Before this pass the record was written pretty and read only up to
        // 1 MiB: this one, and smaller ones, became unreadable once finished.
        assert!(written > 1024 * 1024, "{most} inputs and 2,000 outputs: {written} bytes");
        assert!(written < MAX_LEDGER_BYTES / 2, "{written}");
        assert_eq!(bridge.ledger(&request_id).unwrap(), Some(entry.clone()), "read back whole, after reopening");
        assert_eq!(Bridge::at(bridge.root()).ledger(&request_id).unwrap(), Some(entry.clone()));
        // A record larger than the reader reads is never written.
        let mut huge = entry;
        huge.request_id = "huge-1".into();
        huge.inputs = (0..most * 5).map(input).collect();
        assert!(bridge.write_ledger(&huge).is_err());
        assert!(!bridge.ledger_file("huge-1").unwrap().exists());
        // A job whose request the worker could never read is refused before
        // it is recorded, and the helper is never asked or sent anything.
        let (sendable_helper, inputs, mut spec) = sendable(&state, &bridge);
        spec.args = vec!["x".repeat(protocol::MAX_REQUEST_LINE)];
        let fake = Counting::default();
        let cancel = AtomicBool::new(false);
        assert!(bridge.submit(&sendable_helper, &fake, "too-long-1", &spec, &inputs, 256, &cancel, &mut |_| {}).is_err());
        assert_eq!(fake.counts(), (0, 0, 0, 0));
        assert!(!bridge.ledger_file("too-long-1").unwrap().exists(), "nothing was recorded");
    }

    #[test]
    fn a_helper_saved_before_enrollments_existed_is_shown_with_the_identity_its_removal_is_bound_to() {
        let (_state, bridge) = bridge();
        let mut old = profile::fixture("oldbox", "192.168.9.61");
        old.enrollment = String::new();
        bridge.profiles.add(old.clone()).unwrap();
        // What the host is given carries the identity the removal compares.
        let listed = bridge.helpers().unwrap().into_iter().find(|h| h.id == "oldbox").unwrap();
        assert_eq!(listed.enrollment, old.enrollment_id());
        assert!(listed.enrollment.starts_with("pinned-"));
        assert_eq!(bridge.helper("oldbox").unwrap().enrollment, listed.enrollment);
        // Before this pass the host was handed the empty stored field, and
        // the removal it sent refused the actual helper as "replaced".
        assert!(bridge.remove_helper_enrolled("oldbox", "", false).unwrap_err().title.contains("was replaced"));
        assert!(bridge.helper("oldbox").is_ok(), "that refusal changed nothing");
        // With the identity it is shown, the local-only removal goes through.
        bridge.remove_helper_enrolled("oldbox", &listed.enrollment, false).unwrap();
        assert!(bridge.helpers().unwrap().is_empty());
    }

    /// A status answer as the worker writes it: the current version and
    /// protocol, with the given capabilities.
    fn status_reply(capabilities: &[&str]) -> String {
        serde_json::to_string(&Reply::Status(WorkerStatus {
            worker: protocol::WORKER_VERSION.into(),
            hostname: "RENDERPC".into(),
            disk_free_bytes: 0,
            disk_total_bytes: 0,
            gpus: protocol::parse_nvidia_smi("0, NVIDIA GeForce RTX 4090, 24564, 3739, 610.88, 2, 41\n"),
            gpu_query_ok: true,
            jobs: Vec::new(),
            admission_gate: true,
            protocol: protocol::PROTOCOL,
            capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
        }))
        .unwrap()
    }

    /// Both eighth reviews: whatever the install's last check said, the
    /// bridge saved the expected digest for the helper. Through the install
    /// entry point and the step that saves it: a changed program or a lost
    /// last answer saves nothing, and a verified install with a rollback copy
    /// still to delete is saved as such.
    /// A helper that promotes this computer's program and answers the
    /// install's last check with the given word.
    struct LastCheck(worker::Confirmation);
    impl worker::InstallTarget for LastCheck {
        fn begin(&self, _: &str) -> Result<worker::Begin> {
            Ok(worker::Begin::Acquired)
        }
        fn upload(&self, _: &str, _: &Path, _: &str) -> Result<()> {
            Ok(())
        }
        fn promote(&self, _: &str, expected: &str) -> Result<worker::Promotion> {
            Ok(worker::Promotion::Promoted(expected.to_owned()))
        }
        fn status(&self) -> Result<WorkerStatus> {
            match serde_json::from_str(&status_reply(protocol::CAPABILITIES)).unwrap() {
                Reply::Status(status) => Ok(status),
                _ => unreachable!(),
            }
        }
        fn confirm(&self, _: &str) -> worker::Confirmation {
            self.0
        }
        fn end(&self, _: &str) {}
    }

    /// With the tenth reviews (RTX Bridge chat R2, builder P1): a repair of a
    /// worker with a confirmed record whose last check fails keeps that old
    /// record only beside the unconfirmed mark, and the mark refuses new
    /// sends until a repair is confirmed (before: the old record let sends
    /// go to a worker nobody had checked). Kept apart from a first install
    /// (`an_install_put_in_place_but_never_confirmed_…`).
    #[test]
    fn only_an_install_its_last_check_confirmed_is_saved() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let build = state.path().join("build");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join("rw-worker.exe"), b"the build this computer ships").unwrap();
        let expected = format!("{:x}", Sha256::digest(b"the build this computer ships"));
        let before = bridge.profiles.get(&helper.id).unwrap().worker;
        assert!(before.is_some(), "a repair of a worker with a confirmed record");
        let cancel = AtomicBool::new(false);
        for answer in [worker::Confirmation::Changed, worker::Confirmation::Lost] {
            let error = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(answer), &helper.name, &build.join("rw-worker.exe"))).unwrap_err();
            assert!(error.fix.contains("Repair worker"), "{answer:?}: {error:?}");
            let saved = bridge.profiles.get(&helper.id).unwrap();
            assert_eq!(saved.worker, before, "{answer:?}: no receipt saved; the old one stays");
            assert!(saved.worker_unconfirmed.is_some(), "{answer:?}: and beside it, the mark");
            // Nothing new is sent to a worker nobody confirmed.
            let fake = Counting::default();
            let refused = bridge.submit(&saved, &fake, &format!("render-{answer:?}"), &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err();
            assert!(refused.title.contains("isn't confirmed") && refused.fix.contains("Repair worker"), "{refused:?}");
            assert_eq!(fake.counts(), (0, 0, 0, 0), "nothing dialed");
        }
        let saved = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(worker::Confirmation::RollbackLeft), &helper.name, &build.join("rw-worker.exe"))).unwrap();
        assert!(saved.worker.as_ref().is_some_and(|w| w.sha256 == expected && w.rollback_left) && saved.worker_unconfirmed.is_none(), "{saved:?}");
        let saved = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(worker::Confirmation::Clear), &helper.name, &build.join("rw-worker.exe"))).unwrap();
        assert!(saved.worker.as_ref().is_some_and(|w| w.sha256 == expected && !w.rollback_left) && saved.worker_unconfirmed.is_none(), "{saved:?}");
        // Confirmed: sends go again.
        let fake = Counting::default();
        assert!(bridge.submit(&saved, &fake, "render-confirmed", &spec, &inputs, 256, &cancel, &mut |_| {}).is_ok());
    }

    /// A helper that refuses to begin: nothing is ever put in place.
    struct Refused;
    /// Local fixture for a truncated acknowledgment after the copy completed.
    struct IncompletePromotion;
    impl worker::InstallTarget for IncompletePromotion {
        fn begin(&self, _: &str) -> Result<worker::Begin> {
            Ok(worker::Begin::Acquired)
        }
        fn upload(&self, _: &str, _: &Path, _: &str) -> Result<()> {
            Ok(())
        }
        fn promote(&self, _: &str, _: &str) -> Result<worker::Promotion> {
            Ok(worker::promotion("rw-promoted abcd"))
        }
        fn status(&self) -> Result<WorkerStatus> {
            panic!("a worker with an incomplete acknowledgment cannot be run");
        }
        fn confirm(&self, _: &str) -> worker::Confirmation {
            unreachable!()
        }
        fn end(&self, _: &str) {}
    }
    #[test]
    fn pass12_only_one_install_owns_the_intent_and_live_waits_for_confirmed_repair() {
        let (state, mut bridge) = bridge();
        bridge.tools.ssh = state.path().join("absent-test-transport.exe");
        let mut initial = profile::fixture("fixture", "192.168.9.90");
        initial.worker = Some(profile::WorkerState { version: protocol::WORKER_VERSION.into(), sha256: "ab".repeat(32), installed_at: 1, rollback_left: false });
        let helper = bridge.profiles.add(initial).unwrap();
        let enrollment = helper.enrollment_id();
        let exe = state.path().join("fixture-worker.bin");
        fs::write(&exe, b"ordinary in-memory transport fixture").unwrap();
        let other = Bridge::at(bridge.root());

        // run_job holds this same OS lease for its entire dispatch.
        let (_, active_job) = other.using(&helper.id).unwrap();
        let busy = bridge.install_worker_with(&helper.id, &enrollment, |_| panic!("repair interrupted an active job")).unwrap_err();
        assert_eq!(busy.kind, ErrorKind::GpuBusy);
        assert!(other.profiles.get(&helper.id).unwrap().worker_unconfirmed.is_none());
        drop(active_job);

        let failure = bridge.install_worker_with(&helper.id, &enrollment, |held| {
            let intent = other.profiles.get(&held.id)?.worker_unconfirmed;
            assert!(intent.is_some());
            let busy = other.install_worker_with(&held.id, &enrollment, |_| panic!("overlapping install ran")).unwrap_err();
            assert_eq!(busy.kind, ErrorKind::GpuBusy);
            assert_eq!(other.profiles.get(&held.id)?.worker_unconfirmed, intent);
            worker::install_on(&IncompletePromotion, &held.name, &exe)
        }).unwrap_err();
        assert!(failure.install_unconfirmed());
        let saved = other.profiles.get(&helper.id).unwrap();
        assert_eq!(saved.worker, helper.worker);
        assert!(saved.worker_unconfirmed.is_some());
        let live = bridge.live(&helper.id);
        assert!(live.worker.is_none() && live.gpus.is_empty());
        assert_eq!(live.error.unwrap().title, worker_unconfirmed(&helper.name).title);
        let repaired = bridge.install_worker_with(&helper.id, &enrollment, |h| worker::install_on(&LastCheck(worker::Confirmation::Clear), &h.name, &exe)).unwrap();
        assert!(repaired.worker.is_some() && repaired.worker_unconfirmed.is_none());
    }

    #[test]
    fn pass12_test_render_and_blender_setting_follow_the_displayed_enrollment() {
        let (state, mut bridge) = bridge();
        bridge.tools.ssh = state.path().join("absent-test-transport.exe");
        let first = bridge.profiles.add(profile::fixture("fixture", "192.168.9.90")).unwrap();
        bridge.forget(&first.id).unwrap();
        let mut replacement = profile::fixture("fixture", "192.168.9.91");
        replacement.enrollment = "replacement-enrollment".to_owned();
        let current = bridge.profiles.add(replacement).unwrap();
        assert_eq!(current.id, first.id);
        let path = Some(r"C:\Blender\python.exe".to_owned());
        let old = bridge.set_blender_python_enrolled(&first.id, &first.enrollment, path.clone()).unwrap_err();
        assert_eq!(old.kind, ErrorKind::InvalidInput);
        assert!(bridge.helper(&current.id).unwrap().blender_python.is_none());
        let stop = AtomicBool::new(false);
        let stale = bridge.test_render_enrolled(&first.id, &first.enrollment, "render-1", &["results"], &stop, &mut |_| panic!("stale render started")).unwrap_err();
        assert_eq!(stale.title, old.title);
        assert!(!bridge.root().join("staging").join("render-1").exists());
        let missing = bridge.test_render_enrolled(&current.id, &current.enrollment, "render-1", &["results"], &stop, &mut |_| panic!("missing Blender started")).unwrap_err();
        assert!(missing.title.contains("Blender"));
        assert_eq!(bridge.set_blender_python_enrolled(&current.id, &current.enrollment, path.clone()).unwrap().blender_python, path);
        assert!(bridge.set_blender_python(&current.id, None).unwrap().blender_python.is_none());
    }
    impl worker::InstallTarget for Refused {
        fn begin(&self, _: &str) -> Result<worker::Begin> {
            Ok(worker::Begin::Held)
        }
        fn upload(&self, _: &str, _: &Path, _: &str) -> Result<()> {
            unreachable!()
        }
        fn promote(&self, _: &str, _: &str) -> Result<worker::Promotion> {
            unreachable!()
        }
        fn status(&self) -> Result<WorkerStatus> {
            unreachable!()
        }
        fn confirm(&self, _: &str) -> worker::Confirmation {
            unreachable!()
        }
        fn end(&self, _: &str) {}
    }
    fn trusted(bridge: &Bridge, round: &str) -> HelperProfile {
        let key = STANDARD.encode(format!("{round}'s host key"));
        bridge.trust_observed(&resolved("RenderPC", "192.168.9.80"), &key, &trust::fingerprint(&key).unwrap()).unwrap()
    }
    /// A full Remove must go to the helper for its worker: with the pin taken
    /// away it can't, so the helper stays saved exactly as it was (before the
    /// fix: forgotten, and the worker left on the helper).
    fn full_remove_goes_to_the_helper(bridge: &Bridge, helper: &HelperProfile) {
        let saved = bridge.helper(&helper.id).unwrap();
        let pin = bridge.root().join("helpers").join(&helper.id).join("known_hosts");
        let pinned = fs::read(&pin).unwrap();
        fs::remove_file(&pin).unwrap();
        assert_eq!(bridge.remove_helper_enrolled(&helper.id, &helper.enrollment, true).unwrap_err().kind, ErrorKind::NotTrusted);
        assert_eq!(bridge.helper(&helper.id).unwrap(), saved, "kept, so its worker is not orphaned");
        fs::write(&pin, pinned).unwrap();
    }

    /// The RTX Bridge chat's ninth review (P2): an install whose program was
    /// put in place and whose last answer was then lost (or that found the
    /// program changed) saved nothing. For a helper with no worker recorded,
    /// a full Remove then forgot it without taking that worker off. Such an
    /// install is now recorded as unconfirmed, for its enrollment only, and a
    /// full Remove goes to the helper for it (here it can't: the pin is gone,
    /// so the helper stays saved, as for a recorded worker). Removing it from
    /// this computer only still forgets it without dialing. A confirmed
    /// install clears the mark.
    #[test]
    fn an_install_put_in_place_but_never_confirmed_is_still_taken_off_by_a_full_remove() {
        let (state, bridge) = bridge();
        let build = state.path().join("build");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join("rw-worker.exe"), b"the build this computer ships").unwrap();
        let exe = build.join("rw-worker.exe");
        for (round, answer) in [worker::Confirmation::Lost, worker::Confirmation::Changed].into_iter().enumerate() {
            let helper = trusted(&bridge, &format!("helper {round}"));
            assert!(helper.worker.is_none() && helper.worker_unconfirmed.is_none(), "an empty profile");
            // Promoted, then the last answer was lost (or said changed).
            let error = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(answer), &helper.name, &exe)).unwrap_err();
            assert!(error.install_unconfirmed() && error.fix.contains("Repair worker"), "{answer:?}: {error:?}");
            let saved = bridge.helper(&helper.id).unwrap();
            assert!(saved.worker.is_none() && saved.worker_unconfirmed.is_some(), "{answer:?}: {saved:?}");
            full_remove_goes_to_the_helper(&bridge, &helper);
            if round == 0 {
                // Removing it from this computer only forgets it, dialing nothing.
                let report = bridge.remove_helper_enrolled(&helper.id, &helper.enrollment, false).unwrap();
                assert_eq!(report.worker, None);
            } else {
                // A confirmed install clears the mark.
                let confirmed = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(worker::Confirmation::Clear), &helper.name, &exe)).unwrap();
                assert!(confirmed.worker.is_some() && confirmed.worker_unconfirmed.is_none(), "{confirmed:?}");
                bridge.forget(&helper.id).unwrap();
            }
            assert!(bridge.helpers().unwrap().is_empty());
        }
        // A failure before anything was promoted (the helper refused to
        // begin) takes back the mark this install made...
        let helper = trusted(&bridge, "a helper that refused");
        assert!(!bridge.install_as(&helper.id, &helper, || worker::install_on(&Refused, &helper.name, &exe)).unwrap_err().install_unconfirmed());
        assert!(bridge.helper(&helper.id).unwrap().worker_unconfirmed.is_none());
        // ...but never one an earlier install left: that worker may still be there.
        let error = bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(worker::Confirmation::Lost), &helper.name, &exe)).unwrap_err();
        assert!(error.install_unconfirmed());
        let marked = bridge.helper(&helper.id).unwrap().worker_unconfirmed;
        assert!(marked.is_some());
        assert!(bridge.install_as(&helper.id, &helper, || worker::install_on(&Refused, &helper.name, &exe)).is_err());
        assert_eq!(bridge.helper(&helper.id).unwrap().worker_unconfirmed, marked, "the earlier install's mark stays");
    }

    /// A helper that puts this computer's program in place and then never
    /// answers, because this computer stopped: `status` stands for the
    /// moment the process ended. Before anything is sent (`begin`), it checks
    /// the saved row already says a worker may be coming.
    struct StopsAfterPromotion(PathBuf, String);
    impl worker::InstallTarget for StopsAfterPromotion {
        fn begin(&self, _: &str) -> Result<worker::Begin> {
            let saved = profile::ProfileStore::new(&self.0).get(&self.1).unwrap();
            assert!(saved.worker_unconfirmed.is_some(), "the intent is saved before the first step that could put a worker there");
            Ok(worker::Begin::Acquired)
        }
        fn upload(&self, _: &str, _: &Path, _: &str) -> Result<()> {
            Ok(())
        }
        fn promote(&self, _: &str, expected: &str) -> Result<worker::Promotion> {
            Ok(worker::Promotion::Promoted(expected.to_owned()))
        }
        fn status(&self) -> Result<WorkerStatus> {
            panic!("this computer stopped right after the helper promoted its program");
        }
        fn confirm(&self, _: &str) -> worker::Confirmation {
            unreachable!()
        }
        fn end(&self, _: &str) {}
    }
    fn held_open(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    /// Both tenth reviews' P1: the install sent its first step before
    /// anything was saved here, and discarded a failure to save the mark. If
    /// the program was promoted and this computer then stopped, or the
    /// receipt couldn't be saved, the row said nothing about a worker and a
    /// full Remove forgot the helper without taking it off. Now the intent
    /// is saved, bound to the enrollment, before the first step, and stays
    /// until a confirmed install is saved or the worker is removed. Each case
    /// on its own: a restart after promotion; a receipt that couldn't be
    /// saved (first install, and a repair with a confirmed record); a save of
    /// the intent itself that fails (nothing is sent); and a removal from
    /// this computer only, which still forgets the helper without dialing.
    #[test]
    fn the_intent_to_install_is_saved_first_and_outlives_a_stop_or_a_receipt_that_cant_be_saved() {
        let (state, bridge) = bridge();
        let build = state.path().join("build");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join("rw-worker.exe"), b"the build this computer ships").unwrap();
        let exe = build.join("rw-worker.exe");

        // 1. This computer stops right after the helper promoted the program.
        let helper = trusted(&bridge, "a restart");
        let target = StopsAfterPromotion(bridge.root().to_path_buf(), helper.id.clone());
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| bridge.install_as(&helper.id, &helper, || worker::install_on(&target, &helper.name, &exe))));
        assert!(stopped.is_err(), "the process 'ended' mid-install");
        // The next start reads the saved row: a worker may be there.
        let restarted = Bridge::at(bridge.root());
        let saved = restarted.helper(&helper.id).unwrap();
        assert!(saved.worker.is_none() && saved.worker_unconfirmed.is_some(), "{saved:?}");
        full_remove_goes_to_the_helper(&restarted, &helper);
        // Removing it from this computer only still forgets it, dialing nothing.
        assert_eq!(restarted.remove_helper_enrolled(&helper.id, &helper.enrollment, false).unwrap().worker, None);
        assert!(restarted.helpers().unwrap().is_empty());

        // 2. The install is confirmed, but its receipt can't be saved here:
        //    the settings file is held by another program at that moment.
        let file = bridge.root().join("helpers.json");
        for (round, earlier) in [("a first install", false), ("a repair", true)] {
            let helper = trusted(&bridge, round);
            if earlier {
                bridge.install_as(&helper.id, &helper, || worker::install_on(&LastCheck(worker::Confirmation::Clear), &helper.name, &exe)).unwrap();
            }
            let before = bridge.helper(&helper.id).unwrap().worker;
            let held = std::cell::RefCell::new(None);
            let error = bridge
                .install_as(&helper.id, &helper, || {
                    let installed = worker::install_on(&LastCheck(worker::Confirmation::Clear), &helper.name, &exe);
                    *held.borrow_mut() = Some(held_open(&file));
                    installed
                })
                .unwrap_err();
            assert_eq!(error.kind, ErrorKind::Local, "{round}: {error:?}");
            drop(held.borrow_mut().take());
            let saved = bridge.helper(&helper.id).unwrap();
            assert!(saved.worker_unconfirmed.is_some() && saved.worker == before, "{round}: the mark stays, nothing new recorded: {saved:?}");
            full_remove_goes_to_the_helper(&bridge, &helper);
            bridge.forget(&helper.id).unwrap();
        }

        // 3. The intent itself can't be saved: nothing is sent at all.
        let helper = trusted(&bridge, "a held settings file");
        let sent = std::cell::Cell::new(false);
        let error = {
            let _held = held_open(&file);
            bridge.install_as(&helper.id, &helper, || {
                sent.set(true);
                worker::install_on(&LastCheck(worker::Confirmation::Clear), &helper.name, &exe)
            })
        }
        .unwrap_err();
        assert!(!sent.get() && error.title.contains("couldn't get ready to install"), "{error:?}");
        assert!(bridge.helper(&helper.id).unwrap().worker_unconfirmed.is_none());
    }

    /// The RTX Bridge chat's tenth review, R2: Install and Repair named the
    /// card by its reusable id alone, so an old card could install on a
    /// helper enrolled under that id after the card was shown. The card's
    /// enrollment now goes with the request and is compared before anything
    /// is held or dialed, and again under the hold.
    #[test]
    fn install_for_a_card_whose_helper_was_replaced_installs_nothing() {
        let (state, bridge) = bridge();
        let build = state.path().join("build");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join("rw-worker.exe"), b"the build this computer ships").unwrap();
        let exe = build.join("rw-worker.exe");
        let shown = trusted(&bridge, "the card's helper");
        bridge.forget(&shown.id).unwrap();
        let replacement = trusted(&bridge, "a replacement");
        assert_eq!(replacement.id, shown.id, "the same id, another enrollment");
        let before = fs::read(bridge.root().join("helpers.json")).unwrap();
        let error = bridge.install_worker(&shown.id, &shown.enrollment, &exe).unwrap_err();
        assert!(error.title.contains("was replaced before the worker could be installed"), "{error:?}");
        assert_eq!(fs::read(bridge.root().join("helpers.json")).unwrap(), before, "nothing about the replacement changed");
        // Its own card's enrollment gets past that check (and then needs the helper).
        let pin = bridge.root().join("helpers").join(&replacement.id).join("known_hosts");
        fs::remove_file(&pin).unwrap();
        assert_eq!(bridge.install_worker(&replacement.id, &replacement.enrollment, &exe).unwrap_err().kind, ErrorKind::NotTrusted);
    }

    /// The follow-up to the eighth review: a seventh-pass and an eighth-pass
    /// worker both report the same version and protocol 3, so nothing showed
    /// whether a helper retires cleaned ids for good. A worker that doesn't
    /// say it does gets the Repair card before a send or a clean relies on
    /// it: through the real job client and a script standing in for ssh that
    /// records every request it is given.
    #[cfg(windows)]
    #[test]
    fn a_worker_that_doesnt_say_it_retires_cleaned_ids_gets_repair_before_a_send_or_a_clean() {
        let (state, bridge) = bridge();
        let (helper, inputs, spec) = sendable(&state, &bridge);
        let side = state.path().join("helper side");
        fs::create_dir_all(&side).unwrap();
        let script = side.join("fake-ssh.cmd");
        fs::write(
            &script,
            // With `old-handler` beside it, every request but status is
            // answered as a worker from before the retiring tags answers a
            // tag it can't decode (the decoder test is in `protocol.rs`).
            "@echo off\r\necho Authenticated to 192.168.9.71 ([192.168.9.71]:22) using \"publickey\". 1>&2\r\nfindstr \"^\" > \"%~dp0last.json\"\r\ntype \"%~dp0last.json\" >> \"%~dp0asked.log\"\r\nfindstr /c:\"status\" \"%~dp0last.json\" >nul && (type \"%~dp0status.json\" & exit /b 0)\r\nif exist \"%~dp0old-handler\" (echo {\"reply\":\"error\",\"code\":\"bad_request\"} & exit /b 3)\r\necho {\"reply\":\"done\"}\r\n",
        )
        .unwrap();
        let tools = Tools { ssh: script, scp: "scp".into() };
        let route = Route {
            profile: state.path().join("ssh.conf"),
            known_hosts: state.path().join("known_hosts"),
            alias: "reelwright-renderpc".into(),
        };
        let asked = || fs::read_to_string(side.join("asked.log")).unwrap_or_default();
        // The eighth pass's worker: gate, protocol 3, no capabilities.
        fs::write(side.join("status.json"), status_reply(&[])).unwrap();
        let dispatch = SshDispatch {
            tools: &tools,
            route: &route,
            name: &helper.name,
            owner: helper.enrollment_id(),
        };
        let cancel = AtomicBool::new(false);
        let refused = bridge.submit(&helper, &dispatch, "render-1", &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err();
        assert!(refused.title.ends_with("needs repair") && refused.fix.contains("Repair worker"), "{refused:?}");
        assert!(asked().contains("\"op\":\"status\"") && !asked().contains("prepare") && !asked().contains("\"op\":\"run\""), "{}", asked());
        assert_eq!(bridge.ledger("render-1").unwrap().unwrap().state, "submitted", "never sent");
        // A job this computer saw finish there: its clean is refused the same
        // way, and the worker is never asked to delete anything.
        let manifest = Bridge::manifest(&inputs).unwrap();
        let (mut done, _) = bridge.reserve("done-1", &helper, &request_digest(&spec, &manifest), &manifest).unwrap();
        done.state = "finished".into();
        done.receipt = Some(receipt_for(&done, ReceiptState::Finished));
        bridge.write_ledger(&done).unwrap();
        let refused = Bridge::clean_on(&tools, &route, &helper, &done).unwrap_err();
        assert!(refused.title.ends_with("needs repair"), "{refused:?}");
        assert!(!asked().contains("clean_"), "{}", asked());
        // After Repair (a worker that says it retires cleaned ids), the clean
        // goes, under the retiring tag.
        fs::write(side.join("status.json"), status_reply(protocol::CAPABILITIES)).unwrap();
        Bridge::clean_on(&tools, &route, &helper, &done).unwrap();
        assert!(asked().contains("\"op\":\"clean_retiring\",\"request_id\":\"done-1\""), "{}", asked());

        // Both ninth reviews: the status check and the clean are two
        // connections, and Cancel had no check at all. A capable status
        // followed by an older worker's handler (one put in place between
        // the two): the clean reaches it under a tag it can't decode, so it
        // deletes nothing, and the card is the Repair card. Cancel the same.
        fs::write(side.join("old-handler"), b"").unwrap();
        let refused = Bridge::clean_on(&tools, &route, &helper, &done).unwrap_err();
        assert!(refused.title.ends_with("needs repair") && refused.detail.contains("older worker"), "{refused:?}");
        let (mut running, _) = bridge.reserve("running-1", &helper, &request_digest(&spec, &manifest), &manifest).unwrap();
        running.state = "dispatched".into();
        let refused = Bridge::cancel_on(&tools, &route, &helper, &running).unwrap_err();
        assert!(refused.title.ends_with("needs repair") && refused.detail.contains("older worker"), "{refused:?}");
        assert!(asked().contains("\"op\":\"cancel_retiring\",\"request_id\":\"running-1\""), "{}", asked());
        // No cancel or clean ever goes under the tags an older worker reads.
        assert!(!asked().contains("\"op\":\"clean_job\"") && !asked().contains("\"op\":\"cancel_job\""), "{}", asked());
    }
}
