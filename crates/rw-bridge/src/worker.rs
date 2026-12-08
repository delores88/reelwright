//! The worker on a helper: install, repair, remove, and one-line requests.
//!
//! Installation, in order (each step is a fixed command in `remote.rs`):
//! 1. **The shell is checked** (`probe::require_cmd`, by the caller in
//!    `lib.rs`), every time, because every step below is written for cmd.exe.
//! 2. **Begin: one session that stays open** (`remote::INSTALL_SESSION`).
//!    The whole destination is validated before anything is written: a link
//!    or junction anywhere refuses the install. Then the helper-side process
//!    opens the install guard exclusively and keeps it open (`gate.rs`), and
//!    creates a staging folder named for this installation's token.
//! 3. **The program is uploaded** into that staging folder, over SFTP.
//! 4. **Verify and promote, inside that session.** The helper reads the
//!    staged file once, hashes those bytes, and writes those same bytes into
//!    place. Only the process holding the guard can do this.
//! 5. **The installed worker is asked its version while the guard is held.**
//! 6. **End.** The session clears its staging and closes the guard. If the
//!    client disappears instead, the helper ends its idle wait and closes
//!    the guard itself. Windows also releases it if that process dies.
//!
//! **Removal** (`remote::WORKER_REMOVE`) takes the same guard, then closes
//! admission and proves the worker idle by taking the gate every worker
//! process holds, then moves the whole worker folder out of service in one
//! step. Only then does it delete anything. Any refusal changes nothing.
//!
//! **Older versions.** A worker from before the gate and an installer from
//! before the guard hold neither, so both an install and a removal also
//! require evidence that none is active (`remote.rs`, "Older versions are
//! drained first"), and otherwise refuse with nothing changed: "a worker
//! program is running" or "an install from an older version may be under
//! way".
//!
//! The digest this computer records is the one it computed from its own
//! copy and that the helper confirmed for the bytes it installed. It can
//! never be the digest of a program some other installer uploaded.
//!
//! The rule that the upload's hash is checked on the helper before the
//! program is run comes from RTX Bridge's bootstrap (docs/LINK.md).

use crate::{
    error::{BridgeError, ErrorKind, Result},
    explain::explain,
    profile::WorkerState,
    protocol::{Reply, Request, WORKER_VERSION, WorkerStatus, codes, now},
    remote,
    ssh::{self, DialError, Failure, Route, Tools},
    transfer,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Mutex, time::Duration};

const STEP: Duration = Duration::from_secs(30);
/// Hashing and writing the program on the helper.
const PROMOTE_STEP: Duration = Duration::from_secs(120);
/// Removal waits up to six seconds for the gate, then deletes what may be
/// many job files.
const REMOVE_STEP: Duration = Duration::from_secs(300);

fn dial(tools: &Tools, route: &Route, command: &'static str, input: &[u8]) -> std::result::Result<ssh::Reply, DialError> {
    ssh::exchange(
        &|| ssh::ssh_command(tools, route, command, ssh::CONNECT_TIMEOUT_SECS),
        input,
        STEP,
    )
}

pub fn missing(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerMissing,
        format!("The worker isn't installed on {name}"),
        format!("Reelwright runs jobs on a helper through a small program it installs there, and {name} doesn't have it."),
        format!("Choose Install worker on {name}."),
    )
}
pub fn failed(name: &str, detail: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} needs repair"),
        detail,
        format!("Choose Repair worker on {name}, then try again."),
    )
}
fn legacy_install(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("An install from an older Reelwright may be under way on {name}"),
        format!("{name} shows signs of an install from an earlier version of Reelwright: its install lock was taken in the last 15 minutes, one of its steps is running, or it put a program back while Reelwright was removing the worker. Reelwright can't tell whether that install is still under way, so nothing was changed."),
        "Let the other computer's install finish, or wait 15 minutes, then try again.",
    )
}
fn worker_running(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} is in use"),
        format!("A worker program is running on {name}: a job, a check, or a worker from an earlier version of Reelwright that doesn't say when it is busy. Nothing was changed."),
        format!("Cancel the job or let it finish, or restart {name}, then try again."),
    )
}
/// A refused step couldn't put back everything it had moved. Never "nothing
/// changed".
fn unrestored(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} needs repair"),
        format!("A change to the worker on {name} was refused part way, and Reelwright couldn't put back everything it had moved: the worker program, files that were in its place, or an earlier version's install lock. Nothing was deleted; what was moved is still in Reelwright's folder on {name}."),
        format!("Choose Repair worker on {name}. If the worker should go, choose Remove again."),
    )
}
/// The program's place holds a folder that isn't a removal's fence.
fn fenced(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} needs to be removed and installed again"),
        format!("Where the worker program belongs on {name} (the folder named rw-worker.exe in {}) there is a folder with files in it that Reelwright didn't leave there; an older Reelwright's install may have put them there. Reelwright won't delete it to make room, so nothing was installed or deleted. Removing the worker keeps those files: they are moved, whole, to a folder named kept-… in {} on {name}, and nothing in them is deleted.", r"%LOCALAPPDATA%\Reelwright\worker", remote::KEPT_PARENT),
        format!("Choose Remove worker on {name}, then Install worker. Afterwards, look through the kept folder on {name} and delete it yourself if you don't need it."),
    )
}
/// The install's last check found something other than this install's
/// program in its place. Nothing was recorded or deleted.
fn changed(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} needs repair"),
        format!("Reelwright installed the worker on {name} and it answered, but at Reelwright's last check the program in its place was no longer the one just installed (something replaced it, or it couldn't be read). Reelwright didn't record this install and deleted nothing."),
        format!("Choose Repair worker on {name}."),
    )
}
/// The install's last check got no answer. Whether the program in place is
/// this install's is not known.
fn unconfirmed(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The install on {name} wasn't confirmed"),
        format!("The connection to {name} closed before it answered Reelwright's last check, so Reelwright can't tell whether the worker it installed is still the one in place. It didn't record this install and deleted nothing."),
        format!("Choose Repair worker on {name}."),
    )
}
fn busy(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The worker on {name} is busy"),
        format!("The worker is running a job on {name}, or another install is under way there, so nothing was changed."),
        "Wait for it to finish, then try again.",
    )
}
/// A worker's fixed error word as a card. Nothing else comes back from a
/// worker error, so nothing else can be shown.
pub fn coded(name: &str, code: &str) -> BridgeError {
    let card = match code {
        codes::NOT_FOUND => BridgeError::new(
            ErrorKind::JobFailed,
            format!("{name} has no record of that job"),
            format!("Its folder isn't on {name}: the job never reached it, or its files there were already cleaned up. That alone doesn't show whether it ran."),
            "Reelwright won't start it on its own. Look at what this computer knows about the job before deciding what to do.",
        ),
        codes::CLOSED => BridgeError::new(
            ErrorKind::WorkerFailed,
            format!("The worker on {name} is being removed"),
            format!("A removal of the worker on {name} was under way, so the worker refused the request and did nothing."),
            "Wait a moment. If the worker is still needed, install it again.",
        ),
        codes::ALREADY_RUNNING => BridgeError::new(
            ErrorKind::GpuBusy,
            format!("That job is still running on {name}"),
            "It was started earlier and hasn't finished, so Reelwright didn't start it a second time.",
            "Wait for it to finish, or cancel it first.",
        ),
        codes::INTERRUPTED => BridgeError::new(
            ErrorKind::ResultUnknown,
            format!("That job was interrupted on {name}"),
            "An earlier run was cut off before it could record a result, so nobody knows how far it got. Reelwright did not run it again.",
            "Start it as a new job.",
        ),
        codes::REQUEST_ID_REUSED | codes::DIGEST_MISMATCH | codes::INPUT_MISMATCH => BridgeError::new(
            ErrorKind::JobFailed,
            "That job was changed after it was first sent",
            format!("{name} already has a job under this name with different contents, or the files it was given are not the ones the job names. Nothing new was run and the earlier job is unchanged."),
            "Start it as a new job.",
        ),
        codes::NOT_RUNNING => BridgeError::new(
            ErrorKind::JobFailed,
            format!("That job isn't running on {name}"),
            format!("{name} has the job, but it already ended or was cut off, so there was nothing to cancel. Nothing was changed."),
            "Choose Check result to see how it ended.",
        ),
        codes::NOT_FINISHED => BridgeError::new(
            ErrorKind::JobFailed,
            format!("That job hasn't finished on {name}"),
            format!("Its folder on {name} is kept: the job is still running, or it was cut off and its folder is the only record of how far it got."),
            "Choose Check result. Once it has finished, its folder can be cleaned up.",
        ),
        codes::PROGRAM_MISSING => BridgeError::new(
            ErrorKind::JobFailed,
            format!("{name} doesn't have the program this job needs"),
            format!("The program the job should run isn't at the expected place on {name}."),
            format!("Check the program path saved for {name}."),
        ),
        codes::START_FAILED => BridgeError::new(
            ErrorKind::JobFailed,
            format!("The job couldn't be started on {name}"),
            format!("{name} found the program but couldn't start it."),
            format!("Check that the program runs on {name}, then try again."),
        ),
        _ => return failed(name, &format!("The worker on {name} couldn't handle the request.")),
    };
    // The fixed word is kept (never shown) so a caller can tell an explicit
    // "already running" or "interrupted" from a refusal that proves nothing ran.
    card.with_worker_code(code)
}

/// Explain a failed worker dial. A command that fails with no output after a
/// successful sign-in means the fixed worker path does not exist: cmd.exe
/// reports that and nothing was run.
fn explain_worker(name: &str, error: &DialError) -> BridgeError {
    match error {
        DialError::Failed {
            failure: Failure::CommandFailed,
            authenticated: true,
            stdout,
            ..
        } if stdout.is_empty() => missing(name),
        _ => explain(name, error),
    }
}

/// Send one request to the worker and read its one-line answer, with a
/// refusal returned as `Reply::Error`. Only for requests that are safe to
/// send again (everything except `Run`, which `job.rs` streams and never
/// repeats).
pub fn ask(tools: &Tools, route: &Route, name: &str, request: &Request) -> Result<Reply> {
    debug_assert!(!matches!(request, Request::Run { .. }));
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    let stdout = match dial(tools, route, remote::WORKER_RPC, &line) {
        Ok(reply) => reply.stdout,
        // The worker answers a request it refuses with an error line and a
        // failing exit code. The line is the answer; read it.
        Err(DialError::Failed {
            failure: Failure::CommandFailed,
            authenticated: true,
            stdout,
            ..
        }) if !stdout.is_empty() => stdout,
        Err(error) => return Err(explain_worker(name, &error)),
    };
    let text = String::from_utf8_lossy(&stdout);
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    serde_json::from_str::<Reply>(last)
        .map_err(|_| failed(name, &format!("The worker on {name} answered in a way this version of Reelwright doesn't understand.")))
}
/// `ask`, with a refusal turned into its card.
pub fn rpc(tools: &Tools, route: &Route, name: &str, request: &Request) -> Result<Reply> {
    match ask(tools, route, name, request)? {
        Reply::Error { code } => Err(coded(name, &code)),
        reply => Ok(reply),
    }
}

pub fn status(tools: &Tools, route: &Route, name: &str) -> Result<WorkerStatus> {
    match rpc(tools, route, name, &Request::Status)? {
        Reply::Status(status) => current(name, status),
        _ => Err(failed(name, &format!("The worker on {name} gave an unexpected answer."))),
    }
}
/// A worker this version can use: one that enters the admission gate.
/// Anything older is refused with a repair card, so no job is ever sent to
/// a worker that a removal could not see running.
pub fn current(name: &str, status: WorkerStatus) -> Result<WorkerStatus> {
    // The same version number can be an older build: one without the gate,
    // or without whole inventories, owners and bound cancel and clean, or
    // one that doesn't say it retires cleaned ids for good.
    let capable = crate::protocol::CAPABILITIES.iter().all(|needed| status.capabilities.iter().any(|has| has == needed));
    if status.worker != WORKER_VERSION || !status.admission_gate || status.protocol != crate::protocol::PROTOCOL || !capable {
        return Err(failed(name, &format!("The installed worker on {name} is incompatible with this version of Reelwright.")));
    }
    Ok(status)
}

/// What the helper said about verify-and-promote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Promotion {
    /// The helper installed bytes with this SHA-256.
    Promoted(String),
    Mismatch,
    Reparse,
    Busy,
    /// This installation does not hold the guard (model only: on a real
    /// helper only the session that holds it can be asked to promote).
    NotOwner,
    /// An older installer took its old lock back while this one waited, so
    /// nothing was promoted.
    Legacy,
    /// Something other than a removal's fence (a folder with anything but
    /// its marker in it) is in the program's place. Nothing was deleted or
    /// promoted.
    Fenced,
    Unreadable,
    /// The session ended before the helper answered. Its process, and with
    /// it the guard, is gone; whether the program was swapped is not known.
    Lost,
}
/// One line of the install session, as a promotion answer. None for a line
/// that is not one.
pub fn promotion_word(line: &str) -> Option<Promotion> {
    let line = line.trim();
    if let Some(hash) = line.strip_prefix(remote::WORKER_PROMOTED) {
        let hash = hash.trim();
        return Some(if hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            Promotion::Promoted(hash.to_ascii_lowercase())
        } else {
            Promotion::Unreadable
        });
    }
    match line.strip_prefix(remote::WORKER_REFUSED)? {
        "mismatch" => Some(Promotion::Mismatch),
        "reparse" => Some(Promotion::Reparse),
        "busy" => Some(Promotion::Busy),
        "legacy" => Some(Promotion::Legacy),
        "fenced" => Some(Promotion::Fenced),
        _ => Some(Promotion::Unreadable),
    }
}
/// The promotion answer in a block of output.
pub fn promotion(output: &str) -> Promotion {
    output.lines().find_map(promotion_word).unwrap_or(Promotion::Unreadable)
}

/// What the helper said to `confirmed`, the install's last check, sent once
/// the new worker answered as the current version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// This install's program is still the one in place, and no rollback
    /// copy is left.
    Clear,
    /// This install's program is in place; a rollback copy an earlier
    /// refused removal kept couldn't be deleted yet. It stays, and the next
    /// confirmed install deletes it.
    RollbackLeft,
    /// The program in place isn't the bytes this install promoted, or it
    /// can't be read. Nothing was deleted.
    Changed,
    /// No answer: the session ended, or the answer didn't come in time.
    Lost,
}
/// One line of the install session, as its answer to `confirmed`.
pub fn confirmation_word(line: &str) -> Option<Confirmation> {
    match line.trim() {
        remote::RETIRED_CLEARED => Some(Confirmation::Clear),
        remote::RETIRED_LEFT => Some(Confirmation::RollbackLeft),
        remote::WORKER_CHANGED => Some(Confirmation::Changed),
        _ => None,
    }
}

/// What the helper said when an install asked to begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    /// The destination is ordinary, this session holds the guard, and its
    /// own staging folder exists.
    Acquired,
    /// Another install, repair or removal holds the guard.
    Held,
    /// The destination holds a link or junction. Nothing was written.
    Reparse,
    /// A worker process is running (perhaps one from before the gate).
    Running,
    /// An older installer's lock was taken in the last 15 minutes, or a step
    /// of an older version is running.
    Legacy,
    /// Refused, and something it had moved couldn't be put back.
    Unrestored,
    Unreadable,
}
/// One line of the install session, as its answer to the token.
pub fn begin_word(line: &str) -> Option<Begin> {
    match line.trim() {
        remote::INSTALL_LOCK_ACQUIRED => Some(Begin::Acquired),
        remote::UNRESTORED => Some(Begin::Unrestored),
        remote::INSTALL_LOCK_HELD => Some(Begin::Held),
        remote::WORKER_RUNNING => Some(Begin::Running),
        remote::LEGACY_INSTALL => Some(Begin::Legacy),
        "rw-refused reparse" => Some(Begin::Reparse),
        other if other.starts_with(remote::WORKER_REFUSED) => Some(Begin::Unreadable),
        _ => None,
    }
}
pub fn begun(output: &str) -> Begin {
    output.lines().find_map(begin_word).unwrap_or(Begin::Unreadable)
}
/// A fresh token for one installation: 32 lowercase hexadecimal digits.
pub fn install_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn linked_folder(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::UnsupportedHelper,
        format!("Reelwright's folder on {name} isn't an ordinary folder"),
        format!("The place the worker belongs on {name} holds a link to somewhere else, so nothing was written, changed or removed there."),
        format!("On {name}, delete the Reelwright folder in that account's local app data, then try again."),
    )
}
fn cut_off(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::WorkerFailed,
        format!("The install on {name} was cut off"),
        format!("The connection closed before {name} confirmed the new worker, so the worker there may be the old one or the new one."),
        format!("Choose Repair worker on {name}."),
    )
}

/// The helper, as far as installing goes. The real one speaks the fixed
/// commands in `remote.rs` over SSH; a test stands in a model of the helper.
/// Every step carries the installation's token: the staging folder is its,
/// and no step acts for anyone else's.
pub trait InstallTarget {
    /// Validate the whole destination, take the guard, create the staging
    /// folder. Nothing is written unless validation passed. On `Acquired`
    /// the guard stays held until `end`.
    fn begin(&self, token: &str) -> Result<Begin>;
    /// Put `dir/file` in this installation's staging folder.
    fn upload(&self, token: &str, dir: &Path, file: &str) -> Result<()>;
    /// Verify the staged program against `expected` and promote those bytes,
    /// while this installation holds the guard.
    fn promote(&self, token: &str, expected: &str) -> Result<Promotion>;
    fn status(&self) -> Result<WorkerStatus>;
    /// The install's last check, once the promoted worker answered as the
    /// current version: is this installation's promotion still what is in
    /// place? Only then may the helper delete a rollback copy an earlier
    /// refused removal kept. The answer decides the install's outcome.
    fn confirm(&self, token: &str) -> Confirmation;
    /// Remove this installation's staging folder and let go of the guard.
    fn end(&self, token: &str);
}

struct GuardHolder {
    process: ssh::Session,
    token: String,
    proof: String,
    control: Box<dyn Fn() -> std::process::Command + Send>,
}

impl GuardHolder {
    /// Win32-OpenSSH and Windows PowerShell 5.1 reliably pass the startup
    /// line. A fresh pinned SSH process relays it to the guard holder.
    fn deliver(&self, word: &str, within: Duration) -> bool {
        let line = format!("{} {} {word}\n", self.token, self.proof);
        ssh::exchange(&self.control, line.as_bytes(), within)
            .is_ok_and(|reply| String::from_utf8_lossy(&reply.stdout).trim() == "rw-delivered")
    }
}

/// The open install session of one installation, between `begin` and `end`.
#[derive(Default)]
pub struct HeldSession(Mutex<Option<GuardHolder>>);
impl HeldSession {
    /// Read the helper's answer to the token. `Acquired` keeps the session,
    /// and with it the guard on the helper, open.
    pub fn begin(&self, name: &str, mut session: ssh::Session, token: &str, proof: String, control: impl Fn() -> std::process::Command + Send + 'static) -> Result<Begin> {
        match session.expect(STEP, begin_word) {
            Some(Begin::Acquired) => {
                *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(GuardHolder {
                    process: session,
                    token: token.to_owned(),
                    proof,
                    control: Box::new(control),
                });
                Ok(Begin::Acquired)
            }
            Some(other) => {
                session.close(STEP);
                Ok(other)
            }
            None => {
                let closed = session.close(Duration::from_secs(5));
                if closed.code == Some(0) {
                    Ok(Begin::Unreadable)
                } else {
                    Err(explain(name, &closed.dial_error()))
                }
            }
        }
    }
    /// Send the expected digest and read the promotion answer.
    pub fn promote(&self, expected: &str) -> Promotion {
        let mut held = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some(session) = held.as_mut() else {
            return Promotion::Lost;
        };
        if expected.len() != 64 || !expected.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
            return Promotion::Unreadable;
        }
        if !session.deliver(expected, STEP) {
            return Promotion::Lost;
        }
        session.process.expect(PROMOTE_STEP, promotion_word).unwrap_or(Promotion::Lost)
    }
    /// Say `confirmed` and wait for the helper's answer: whether this
    /// session's promotion is still in place, and whether the rollback
    /// copies a refused removal kept are gone. No answer is `Lost`.
    pub fn confirm(&self) -> Confirmation {
        let mut held = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some(session) = held.as_mut() else {
            return Confirmation::Lost;
        };
        if !session.deliver("confirmed", STEP) {
            return Confirmation::Lost;
        }
        session.process.expect(STEP, confirmation_word).unwrap_or(Confirmation::Lost)
    }
    /// Say `end`, wait for the helper to clear its staging and let go of the
    /// guard, and close the session. Whatever happens, the guard is released
    /// when the helper-side process ends.
    pub fn end(&self) -> bool {
        let Some(mut session) = self.0.lock().unwrap_or_else(|p| p.into_inner()).take() else {
            return false;
        };
        let grace = Duration::from_secs(5);
        let released = session.deliver("end", grace)
            && session.process.expect(grace, |line| (line == remote::INSTALL_LOCK_RELEASED).then_some(())).is_some();
        session.process.close(Duration::ZERO);
        released
    }
}

struct SshTarget<'a> {
    tools: &'a Tools,
    route: &'a Route,
    name: &'a str,
    session: HeldSession,
}
impl InstallTarget for SshTarget<'_> {
    fn begin(&self, token: &str) -> Result<Begin> {
        let begin = || {
            let proof = install_token();
            let command = ssh::ssh_command(self.tools, self.route, remote::INSTALL_SESSION, ssh::CONNECT_TIMEOUT_SECS);
            let session = ssh::Session::start(command, format!("{token} {proof}\n").as_bytes()).map_err(|_| explain(self.name, &DialError::NotStarted))?;
            let tools = self.tools.clone();
            let route = self.route.clone();
            self.session.begin(self.name, session, token, proof, move || {
                ssh::ssh_command(&tools, &route, remote::INSTALL_CONTROL, ssh::CONNECT_TIMEOUT_SECS)
            })
        };
        match begin()? {
            Begin::Held if crate::legacy_install::release_abandoned(self.tools, self.route) => begin(),
            answer => Ok(answer),
        }
    }
    fn upload(&self, token: &str, dir: &Path, file: &str) -> Result<()> {
        transfer::push(self.tools, self.route, self.name, dir, file, &transfer::worker_staging_path(token)?)
    }
    fn promote(&self, _token: &str, expected: &str) -> Result<Promotion> {
        Ok(self.session.promote(expected))
    }
    fn status(&self) -> Result<WorkerStatus> {
        status(self.tools, self.route, self.name)
    }
    fn confirm(&self, _token: &str) -> Confirmation {
        self.session.confirm()
    }
    fn end(&self, _token: &str) {
        self.session.end();
    }
}

/// Install the worker on `target`, or replace it (repair). The guard is held
/// from before the first write until after the installed worker has
/// answered: nothing else can install, repair or remove in between.
pub fn install_on(target: &dyn InstallTarget, name: &str, local_exe: &Path) -> Result<WorkerState> {
    let unusable = || BridgeError::local("The worker program that ships with Reelwright is missing. Reinstall Reelwright.");
    let (dir, file) = match (local_exe.parent(), local_exe.file_name().and_then(|f| f.to_str())) {
        (Some(dir), Some(file)) if local_exe.is_file() => (dir, file),
        _ => return Err(unusable()),
    };
    let sha256 = format!("{:x}", Sha256::digest(std::fs::read(local_exe).map_err(|_| unusable())?));
    let token = install_token();
    match target.begin(&token)? {
        Begin::Acquired => {}
        Begin::Held => return Err(busy(name)),
        Begin::Reparse => return Err(linked_folder(name)),
        Begin::Running => return Err(worker_running(name)),
        Begin::Legacy => return Err(legacy_install(name)),
        Begin::Unrestored => return Err(unrestored(name)),
        Begin::Unreadable => {
            target.end(&token);
            return Err(failed(name, &format!("{name} couldn't get ready for the install.")));
        }
    }
    let installed = (|| {
        target.upload(&token, dir, file)?;
        match target.promote(&token, &sha256).map_err(BridgeError::leaving_install_unconfirmed)? {
            // Only the helper's confirmation of this computer's own digest
            // counts. Any other digest, however well formed, is a failure.
            Promotion::Promoted(hash) if hash == sha256 => {}
            Promotion::Busy | Promotion::NotOwner => return Err(busy(name)),
            Promotion::Legacy => return Err(legacy_install(name)),
            Promotion::Fenced => return Err(fenced(name)),
            Promotion::Reparse => return Err(linked_folder(name)),
            // The session ended before the answer: the program may have
            // been swapped (`leaving_install_unconfirmed`).
            Promotion::Lost => return Err(cut_off(name).leaving_install_unconfirmed()),
            // The helper says it put other bytes in place than this computer
            // sent: something is there that nobody confirmed.
            Promotion::Promoted(_) => return Err(failed(name, &format!("{name} said it installed a different program than the one Reelwright sent.")).leaving_install_unconfirmed()),
            Promotion::Unreadable => {
                return Err(BridgeError::new(
                    ErrorKind::WorkerFailed,
                    format!("The install on {name} wasn't confirmed"),
                    format!("Reelwright couldn't read the answer about which worker is in place on {name}."),
                    format!("Choose Repair worker on {name}."),
                ).leaving_install_unconfirmed());
            }
            Promotion::Mismatch => {
                return Err(BridgeError::new(
                    ErrorKind::Transfer,
                    format!("The worker didn't arrive intact on {name}"),
                    format!("The copy on {name} doesn't match the program Reelwright sent, so it was not installed or run. This also happens when {name}'s account keeps its app data somewhere unusual."),
                    "Try Install worker again.",
                ));
            }
        }
        // From here this computer's program was put in place: whatever goes
        // wrong now leaves a worker nobody confirmed, and the card says so to
        // the caller (`leaving_install_unconfirmed`), which records it so a
        // full Remove still takes that worker off.
        (|| {
            // Verified while the guard is still held.
            let status = current(name, target.status()?).map_err(|_| failed(name, &format!("{name} is still running an older worker after the install.")))?;
            // The last check: this install's bytes are still the ones in
            // place. Only then is the install a success (and only then may a
            // rollback copy an earlier refused removal kept go). A changed
            // program or a lost answer is never recorded as this computer's
            // digest.
            match target.confirm(&token) {
                Confirmation::Clear => Ok((status.worker, false)),
                Confirmation::RollbackLeft => Ok((status.worker, true)),
                Confirmation::Changed => Err(changed(name)),
                Confirmation::Lost => Err(unconfirmed(name)),
            }
        })()
        .map_err(BridgeError::leaving_install_unconfirmed)
    })();
    target.end(&token);
    let (version, rollback_left) = installed?;
    Ok(WorkerState {
        version,
        sha256,
        installed_at: now(),
        rollback_left,
    })
}

/// Install over SSH. The caller has checked the shell.
pub fn install(tools: &Tools, route: &Route, name: &str, local_exe: &Path) -> Result<WorkerState> {
    install_on(
        &SshTarget {
            tools,
            route,
            name,
            session: HeldSession::default(),
        },
        name,
        local_exe,
    )
}

/// What the helper said about a removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    Removed,
    /// The worker is out of service and gone from its place, but a file that
    /// was in use had to stay behind; the next install or removal clears it.
    RemovedLeftover,
    /// Another install, repair or removal holds the guard.
    Held,
    /// A worker process is alive: a job, or a status check that did not end.
    Running,
    /// Something in the worker folder is open in another program.
    InUse,
    /// An older installer's lock was taken in the last 15 minutes, a step of
    /// an older version is running, or the fence couldn't be put in place.
    Legacy,
    /// Refused part way, and something it had moved couldn't be put back
    /// (the program's bytes back in its place are checked by SHA-256).
    Unrestored,
    /// The helper could not determine the state of a file it needed to inspect.
    Inspection,
    /// An existing removal marker must be preserved.
    Marker,
    Reparse,
    Unreadable,
}
/// The folders on the helper that hold files someone left in the program's
/// place, as a removal named them (`rw-files-kept kept-<token>[-n]`): every
/// one in the Reelwright folder, this removal's and any kept before, so a
/// retry after a lost answer still says where they are. Each is given as the
/// helper account names it (`%LOCALAPPDATA%\Reelwright\kept-…`): the helper
/// uses that account's own local app data, wherever it is. A malformed name
/// is dropped, never sliced (`remote::kept_name`).
pub fn kept_folders(output: &str) -> Vec<String> {
    named(output, remote::FILES_KEPT, |name| remote::kept_name(name).then(|| name.to_owned()))
}
/// What a removal left alone because it couldn't prove this app put it
/// there (`rw-left-alone <name>`): someone's folder whose name merely starts
/// `worker.removing`, a link, a folder without the removal's mark. Named as
/// the helper account names it; a name that isn't plain is said without it.
pub fn left_alone(output: &str) -> Vec<String> {
    named(output, remote::LEFT_ALONE, |name| Some(if remote::left_alone_name(name) { name.to_owned() } else { "worker.removing…".to_owned() }))
}
fn named(output: &str, word: &str, shown: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut found = Vec::new();
    for line in output.lines() {
        let Some(name) = line.trim().strip_prefix(word) else { continue };
        let Some(name) = shown(name.trim()) else { continue };
        let path = format!(r"{}\{}", remote::KEPT_PARENT, name);
        if !found.contains(&path) {
            found.push(path);
        }
    }
    found
}
pub fn removal(output: &str) -> Removal {
    let has = |word: &str| output.lines().any(|line| line.trim() == word);
    if has(remote::UNRESTORED) {
        Removal::Unrestored
    } else if has(remote::INSTALL_LOCK_HELD) {
        Removal::Held
    } else if has(remote::WORKER_RUNNING) {
        Removal::Running
    } else if has(remote::WORKER_IN_USE) {
        Removal::InUse
    } else if has(remote::LEGACY_INSTALL) {
        Removal::Legacy
    } else if has("rw-refused reparse") {
        Removal::Reparse
    } else if has("rw-refused inspection") {
        Removal::Inspection
    } else if has("rw-refused marker") {
        Removal::Marker
    } else if output.lines().any(|line| line.trim().starts_with(remote::WORKER_REFUSED)) {
        Removal::Unreadable
    } else if has(remote::WORKER_REMOVED_LEFTOVER) {
        Removal::RemovedLeftover
    } else if has(remote::WORKER_REMOVED) {
        Removal::Removed
    } else {
        Removal::Unreadable
    }
}

/// How a removal that went through ended: the worker is gone and out of
/// service either way. The two things that can stay are reported on their
/// own, so neither hides the other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Removed {
    /// A file that was in use stayed in Reelwright's folder on the helper;
    /// the next install or removal clears it.
    pub leftover: bool,
    /// Where files someone had left in the worker program's place are kept
    /// on the helper, whole: each `%LOCALAPPDATA%\Reelwright\kept-…` folder
    /// there now (the helper account's own local app data), including ones
    /// an earlier removal kept (`kept_folders`). Empty when there are none.
    pub kept: Vec<String>,
    /// Entries in that folder whose names start `worker.removing` that the
    /// removal couldn't prove this app moved there, left exactly as they are
    /// (`left_alone`). Empty when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_alone: Vec<String>,
}

/// The card for a removal answer that is not a removal. Every one of these
/// but `Unrestored` changed nothing on the helper: the script proves the
/// program is back, byte for byte, before it says anything else.
pub fn removal_refused(name: &str, answer: Removal) -> BridgeError {
    match answer {
        Removal::Unrestored => unrestored(name),
        Removal::Held => busy(name),
        Removal::Running => worker_running(name),
        Removal::Legacy => legacy_install(name),
        Removal::InUse => BridgeError::new(
            ErrorKind::WorkerFailed,
            format!("Some of the worker's files on {name} are in use"),
            format!("A program on {name} has a file in Reelwright's worker folder open, so nothing was moved or deleted."),
            format!("Close that program on {name}, or restart {name}, then remove the worker again."),
        ),
        Removal::Reparse => linked_folder(name),
        Removal::Inspection => BridgeError::new(
            ErrorKind::WorkerFailed,
            format!("The worker's files on {name} couldn't be checked"),
            "Reelwright stopped the removal when it couldn't inspect a file or folder.",
            format!("Check that the worker's files on {name} are accessible, then try Remove again."),
        ),
        Removal::Marker => BridgeError::new(
            ErrorKind::WorkerFailed,
            format!("An existing removal marker on {name} needs attention"),
            "Reelwright preserved the existing marker and stopped the removal.",
            format!("Inspect the worker folder on {name} before trying Remove again."),
        ),
        _ => BridgeError::new(
            ErrorKind::WorkerFailed,
            format!("The worker couldn't be removed from {name}"),
            format!("{name} didn't say whether the removal finished, so the worker may still be there."),
            "Try Remove again.",
        ),
    }
}

/// Remove the worker from the helper (`remote::WORKER_REMOVE`): only once no
/// install is in progress, no worker process is alive and admission is
/// closed, and only by moving the whole folder out of service first. A
/// refusal changes nothing. Idempotent. The caller has checked the shell.
pub fn remove(tools: &Tools, route: &Route, name: &str) -> Result<Removed> {
    let token = install_token();
    let make = || ssh::ssh_command(tools, route, remote::WORKER_REMOVE, ssh::CONNECT_TIMEOUT_SECS);
    let attempt = || match ssh::exchange(&make, format!("{token}\n").as_bytes(), REMOVE_STEP) {
        Ok(reply) => Ok(reply.stdout),
        Err(DialError::Failed {
            failure: Failure::CommandFailed,
            authenticated: true,
            stdout,
            ..
        }) => Ok(stdout),
        Err(error) => Err(explain(name, &error)),
    };
    let mut output = attempt()?;
    if removal(&String::from_utf8_lossy(&output)) == Removal::Held && crate::legacy_install::release_abandoned(tools, route) {
        output = attempt()?;
    }
    removed(name, &String::from_utf8_lossy(&output))
}
/// A removal's answer, as its outcome or its card. Where kept files are is
/// said whatever else happened: they are the owner's.
pub fn removed(name: &str, output: &str) -> Result<Removed> {
    let kept = kept_folders(output);
    let left_alone = left_alone(output);
    match removal(output) {
        Removal::Removed => Ok(Removed { leftover: false, kept, left_alone }),
        Removal::RemovedLeftover => Ok(Removed { leftover: true, kept, left_alone }),
        Removal::Unrestored if !kept.is_empty() => {
            let mut card = unrestored(name);
            card.detail.push_str(&format!(" Files that were in the worker program's place are in {} on {name}.", kept.join("; ")));
            Err(card)
        }
        refused => Err(removal_refused(name, refused)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};
    use std::sync::{Arc, Mutex};

    #[test]
    fn worker_error_words_map_to_fixed_cards() {
        for (code, kind) in [
            (codes::NOT_FOUND, ErrorKind::JobFailed),
            (codes::ALREADY_RUNNING, ErrorKind::GpuBusy),
            (codes::INTERRUPTED, ErrorKind::ResultUnknown),
            (codes::REQUEST_ID_REUSED, ErrorKind::JobFailed),
            (codes::INPUT_MISMATCH, ErrorKind::JobFailed),
            (codes::PROGRAM_MISSING, ErrorKind::JobFailed),
            (codes::START_FAILED, ErrorKind::JobFailed),
            (codes::CLOSED, ErrorKind::WorkerFailed),
            (codes::STORAGE, ErrorKind::WorkerFailed),
            ("<script>alert(1)</script>", ErrorKind::WorkerFailed),
        ] {
            let card = coded("RenderPC", code);
            assert_eq!(card.kind, kind, "{code}");
            // An unknown word is never echoed.
            assert!(!serde_json::to_string(&card).unwrap().contains("script"));
        }
        // An interrupted job is reported as unknown and never re-run.
        assert!(coded("RenderPC", codes::INTERRUPTED).detail.contains("did not run it again"));
        // "No record" is not advice to run the job again: absence is not
        // proof that it never ran.
        let none = coded("RenderPC", codes::NOT_FOUND);
        assert!(!none.fix.contains("again") && none.detail.contains("doesn't show whether it ran"), "{none:?}");
        // A worker built before the admission gate reports the same version
        // number; it is refused with a repair card, never used.
        let old: WorkerStatus = serde_json::from_str(&format!(
            "{{\"worker\":\"{WORKER_VERSION}\",\"hostname\":\"H\",\"disk_free_bytes\":0,\"disk_total_bytes\":0,\"gpus\":[],\"gpu_query_ok\":true,\"jobs\":[]}}"
        ))
        .unwrap();
        assert!(!old.admission_gate);
        let refused = current("RenderPC", old.clone()).unwrap_err();
        assert!(refused.kind == ErrorKind::WorkerFailed && refused.fix.contains("Repair worker"), "{refused:?}");
        assert!(current("RenderPC", WorkerStatus { admission_gate: true, ..old.clone() }).is_err(), "gated, but from before whole inventories and owners");
        // The seventh and eighth passes' workers report the same version and
        // protocol, and only the eighth retires cleaned ids: neither says so,
        // so both are sent to Repair (the follow-up to the eighth review).
        let eighth = WorkerStatus { admission_gate: true, protocol: crate::protocol::PROTOCOL, ..old.clone() };
        let refused = current("RenderPC", eighth.clone()).unwrap_err();
        assert!(refused.title.ends_with("needs repair") && refused.fix.contains("Repair worker"), "{refused:?}");
        let other = WorkerStatus { capabilities: vec!["something_else".into()], ..eighth.clone() };
        assert!(current("RenderPC", other).is_err());
        // The ninth pass's worker retired cleaned ids but can't decode the
        // retiring cancel and clean: it is sent to Repair too.
        let ninth = WorkerStatus { capabilities: vec!["something_else".into(), crate::protocol::capability::RETIRES_CLEANED_IDS.into()], ..eighth.clone() };
        assert!(current("RenderPC", ninth).unwrap_err().fix.contains("Repair worker"));
        let capable = WorkerStatus {
            capabilities: vec!["something_else".into(), crate::protocol::capability::RETIRES_CLEANED_IDS.into(), crate::protocol::capability::RETIRING_REQUESTS.into()],
            ..eighth
        };
        assert!(current("RenderPC", capable).is_ok());
        // A cancel of a job that ended and a clean of one that hasn't each
        // say so, and neither is mistaken for a refusal that proves anything.
        for code in [codes::NOT_RUNNING, codes::NOT_FINISHED] {
            let card = coded("RenderPC", code);
            assert!(card.kind == ErrorKind::JobFailed && card.title.contains("RenderPC") && card.worker_code() == Some(code), "{card:?}");
        }
        // The card remembers the worker's word, so a caller can tell an
        // explicit "already running" from every other refusal.
        assert_eq!(coded("RenderPC", codes::ALREADY_RUNNING).worker_code(), Some(codes::ALREADY_RUNNING));
        assert_eq!(coded("RenderPC", "<script>").worker_code(), None);
    }

    #[test]
    fn a_missing_worker_is_told_apart_from_a_failing_one() {
        let no_output = DialError::Failed {
            failure: Failure::CommandFailed,
            code: Some(1),
            stdout: Vec::new(),
            own: String::new(),
            authenticated: true,
        };
        assert_eq!(explain_worker("Box", &no_output).kind, ErrorKind::WorkerMissing);
        let refused = DialError::Failed {
            failure: Failure::Rejected,
            code: Some(255),
            stdout: Vec::new(),
            own: "ada@h: permission denied (publickey).\n".into(),
            authenticated: false,
        };
        assert_eq!(explain_worker("Box", &refused).kind, ErrorKind::LoginRefused);
    }

    #[test]
    fn pass12_prior_worker_identity_needs_repair_with_otherwise_current_protocol() {
        let mut report = WorkerStatus {
            worker: "0.0.1".into(),
            hostname: "fixture".into(),
            disk_free_bytes: 0,
            disk_total_bytes: 0,
            gpus: Vec::new(),
            gpu_query_ok: true,
            jobs: Vec::new(),
            admission_gate: true,
            protocol: crate::protocol::PROTOCOL,
            capabilities: crate::protocol::CAPABILITIES.iter().map(|c| (*c).into()).collect(),
        };
        let old = current("Fixture", report.clone()).unwrap_err();
        assert_eq!(old.kind, ErrorKind::WorkerFailed);
        assert!(old.title.ends_with("needs repair") && old.fix.contains("Repair worker"));
        report.worker = WORKER_VERSION.into();
        assert_eq!(current("Fixture", report.clone()).unwrap(), report);
    }
    #[test]
    fn pass12_removal_inspection_and_marker_refusals_take_precedence() {
        for (word, refusal) in [("rw-refused inspection", Removal::Inspection), ("rw-refused marker", Removal::Marker)] {
            assert_eq!(removal(word), refusal);
            assert!(removed("Fixture", word).is_err());
            for mixed in [format!("{}\n{word}", remote::WORKER_REMOVED), format!("{word}\n{}", remote::WORKER_REMOVED_LEFTOVER)] {
                assert_eq!(removal(&mixed), refusal);
                assert_eq!(removed("Fixture", &mixed).unwrap_err().kind, ErrorKind::WorkerFailed);
            }
        }
        assert_eq!(removal("rw-refused future"), Removal::Unreadable);
        assert_eq!(removal(remote::WORKER_REMOVED), Removal::Removed);
    }
    #[test]
    fn the_install_answers_are_read_strictly() {
        let hash = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        assert_eq!(promotion(&format!("rw-promoted {hash}\r\n")), Promotion::Promoted(hash.into()));
        assert_eq!(promotion("rw-refused mismatch\r\n"), Promotion::Mismatch);
        assert_eq!(promotion("rw-refused reparse\r\n"), Promotion::Reparse);
        assert_eq!(promotion("rw-refused busy\r\n"), Promotion::Busy);
        for odd in ["", "rw-promoted", "rw-promoted nothex", &format!("rw-promoted {}", &hash[..60]), "rw-refused request", "rw-refused missing", "promoted"] {
            assert_eq!(promotion(odd), Promotion::Unreadable, "{odd}");
        }
        assert_eq!(promotion_word("some other line"), None, "lines that are not an answer are skipped");
        assert_eq!(begun("rw-lock-acquired\r\n"), Begin::Acquired);
        assert_eq!(begun("rw-lock-held\r\n"), Begin::Held);
        assert_eq!(begun("rw-refused reparse\r\n"), Begin::Reparse);
        assert_eq!(begun("rw-refused request\r\n"), Begin::Unreadable);
        assert_eq!(begun("not rw-lock-acquired at all"), Begin::Unreadable);
        assert_eq!(removal("rw-worker-removed\r\n"), Removal::Removed);
        assert_eq!(removal("rw-worker-removed-leftover\r\n"), Removal::RemovedLeftover);
        assert_eq!(removal("rw-lock-held\r\n"), Removal::Held);
        assert_eq!(removal("rw-worker-running\r\n"), Removal::Running);
        assert_eq!(removal("rw-worker-in-use\r\n"), Removal::InUse);
        assert_eq!(removal("rw-refused reparse\r\n"), Removal::Reparse);
        assert_eq!(removal("rw-legacy-install\r\n"), Removal::Legacy);
        assert_eq!(removal(""), Removal::Unreadable);
        assert_eq!(begun("rw-worker-running\r\n"), Begin::Running);
        assert_eq!(begun("rw-legacy-install\r\n"), Begin::Legacy);
        assert_eq!(promotion("rw-refused legacy\r\n"), Promotion::Legacy);
        assert_eq!(confirmation_word("rw-retired-cleared\r"), Some(Confirmation::Clear));
        assert_eq!(confirmation_word("rw-retired-left"), Some(Confirmation::RollbackLeft));
        assert_eq!(confirmation_word("rw-worker-changed"), Some(Confirmation::Changed));
        for other in ["rw-retired-kept", "rw-retired-cleared and more", "", "rw-promoted"] {
            assert_eq!(confirmation_word(other), None, "{other}");
        }
        // Every kept folder is named, exactly as the helper said it, and kept
        // files and a leftover are reported together, neither hiding the
        // other (the ninth reviews: "kept + leftover" was flattened to kept,
        // and the folder's name was dropped).
        let (a, b) = ("kept-0123456789abcdef0123456789abcdef", "kept-fedcba9876543210fedcba9876543210-1");
        let at = |name: &str| format!(r"%LOCALAPPDATA%\Reelwright\{name}");
        assert_eq!(kept_folders(&format!("rw-files-kept {a}\r\nrw-files-kept {b}\r\nrw-files-kept {a}\r\nrw-worker-removed\r\n")), [at(a), at(b)]);
        for hostile in ["rw-files-kept", "rw-files-kept ..\\..\\Windows", "rw-files-kept kept-zz", "rw-files-kept kept-0123456789abcdef0123456789abcdef\\x"] {
            assert!(kept_folders(hostile).is_empty(), "{hostile}");
        }
        assert_eq!(removed("Box", &format!("rw-files-kept {a}\r\nrw-worker-removed\r\n")).unwrap(), Removed { leftover: false, kept: vec![at(a)], ..Removed::default() });
        assert_eq!(removed("Box", &format!("rw-files-kept {a}\r\nrw-worker-removed-leftover\r\n")).unwrap(), Removed { leftover: true, kept: vec![at(a)], ..Removed::default() });
        assert_eq!(removed("Box", "rw-worker-removed\r\n").unwrap(), Removed::default());
        assert_eq!(removed("Box", "rw-worker-removed-leftover\r\n").unwrap(), Removed { leftover: true, kept: Vec::new(), ..Removed::default() });
        assert!(removed("Box", &format!("rw-files-kept {a}\r\nrw-worker-in-use\r\n")).is_err(), "a refusal is a refusal");
        // The tenth reviews: a malformed kept name (a multi-byte character
        // across byte 32) is dropped, never sliced through; what a removal
        // left alone is named as the helper account names it, and a name
        // that isn't plain is said without it.
        let e = '\u{e9}';
        assert!(kept_folders(&format!("rw-files-kept kept-{}{e}\r\nrw-files-kept kept-{}{e}-1\r\n", "a".repeat(31), "b".repeat(31))).is_empty());
        let alone = removed("Box", "rw-left-alone worker.removing-backup\r\nrw-left-alone worker.removing old\r\nrw-left-alone worker.removing-backup\r\nrw-worker-removed\r\n").unwrap();
        assert_eq!(alone.left_alone, [r"%LOCALAPPDATA%\Reelwright\worker.removing-backup", r"%LOCALAPPDATA%\Reelwright\worker.removing…"]);
        assert!(!alone.leftover && alone.kept.is_empty());
        // A refusal that couldn't put everything back names the kept folder.
        let unrestored = removed("Box", &format!("rw-files-kept {a}\r\nrw-unrestored\r\nrw-worker-in-use\r\n")).unwrap_err();
        assert!(unrestored.title.ends_with("needs repair") && unrestored.detail.contains(&at(a)), "{unrestored:?}");
        for refused in [Removal::Held, Removal::Running, Removal::InUse, Removal::Legacy, Removal::Unreadable] {
            assert_eq!(removal_refused("Box", refused).kind, ErrorKind::WorkerFailed, "{refused:?}");
        }
        let token = install_token();
        assert!(token.len() == 32 && token.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        assert_ne!(token, install_token());
    }

    /// A model of the helper: per-installation staging, an installed slot,
    /// and a guard with a holder. `promote` behaves as the real step does: it
    /// refuses a caller that does not hold the guard, hashes what is in that
    /// caller's staging at that moment, and installs exactly those bytes.
    #[derive(Default)]
    struct Helper {
        staged: Mutex<HashMap<String, Vec<u8>>>,
        installed: Mutex<Option<Vec<u8>>>,
        owner: Mutex<Option<String>>,
        /// Something overwrites the caller's staged program before promote.
        intruder: Mutex<Option<Vec<u8>>>,
        /// The helper-side process dies between upload and promote: Windows
        /// lets go of the guard, and the session is gone.
        dies: Mutex<bool>,
        status_calls_while_locked_by: Mutex<Vec<Option<String>>>,
        /// The answer to the install's last check (`Clear` when unset).
        confirms: Mutex<Option<Confirmation>>,
    }
    impl InstallTarget for Arc<Helper> {
        fn begin(&self, token: &str) -> Result<Begin> {
            let mut owner = self.owner.lock().unwrap();
            if owner.is_some() {
                return Ok(Begin::Held);
            }
            *owner = Some(token.to_owned());
            Ok(Begin::Acquired)
        }
        fn upload(&self, token: &str, dir: &Path, file: &str) -> Result<()> {
            self.staged.lock().unwrap().insert(token.to_owned(), std::fs::read(dir.join(file)).unwrap());
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        }
        fn promote(&self, token: &str, expected: &str) -> Result<Promotion> {
            if std::mem::take(&mut *self.dies.lock().unwrap()) {
                *self.owner.lock().unwrap() = None;
                return Ok(Promotion::Lost);
            }
            if self.owner.lock().unwrap().as_deref() != Some(token) {
                return Ok(Promotion::NotOwner);
            }
            if let Some(other) = self.intruder.lock().unwrap().take() {
                self.staged.lock().unwrap().insert(token.to_owned(), other);
            }
            let Some(bytes) = self.staged.lock().unwrap().get(token).cloned() else {
                return Ok(Promotion::Unreadable);
            };
            let hash = format!("{:x}", Sha256::digest(&bytes));
            if hash != expected {
                return Ok(Promotion::Mismatch);
            }
            *self.installed.lock().unwrap() = Some(bytes);
            Ok(Promotion::Promoted(hash))
        }
        fn status(&self) -> Result<WorkerStatus> {
            self.status_calls_while_locked_by.lock().unwrap().push(self.owner.lock().unwrap().clone());
            Ok(fake_status())
        }
        fn confirm(&self, _token: &str) -> Confirmation {
            self.confirms.lock().unwrap().unwrap_or(Confirmation::Clear)
        }
        fn end(&self, token: &str) {
            self.staged.lock().unwrap().remove(token);
            let mut owner = self.owner.lock().unwrap();
            if owner.as_deref() == Some(token) {
                *owner = None;
            }
        }
    }
    fn fake_status() -> WorkerStatus {
        WorkerStatus {
            worker: WORKER_VERSION.into(),
            hostname: "MODEL".into(),
            disk_free_bytes: 0,
            disk_total_bytes: 0,
            gpus: Vec::new(),
            gpu_query_ok: false,
            jobs: Vec::new(),
            admission_gate: true,
            protocol: crate::protocol::PROTOCOL,
            capabilities: crate::protocol::CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        }
    }
    fn build(dir: &Path, name: &str, bytes: &[u8]) -> (std::path::PathBuf, String) {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("rw-worker.exe");
        std::fs::write(&exe, bytes).unwrap();
        (exe, format!("{:x}", Sha256::digest(bytes)))
    }

    #[test]
    fn concurrent_repairs_with_different_builds_never_record_the_other_builds_digest() {
        let dir = tempfile::tempdir().unwrap();
        let builds: Vec<(std::path::PathBuf, String, Vec<u8>)> = (0..6u8)
            .map(|n| {
                let bytes = vec![n; 4000 + n as usize];
                let (exe, hash) = build(dir.path(), &format!("build{n}"), &bytes);
                (exe, hash, bytes)
            })
            .collect();
        let helper = Arc::new(Helper::default());
        let outcomes: Vec<(usize, Result<WorkerState>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = builds
                .iter()
                .enumerate()
                .map(|(n, (exe, _, _))| {
                    let target = helper.clone();
                    scope.spawn(move || (n, install_on(&target, "Model", exe)))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut succeeded = 0;
        for (n, outcome) in &outcomes {
            match outcome {
                // Whoever succeeded recorded its own build's digest.
                Ok(state) => {
                    succeeded += 1;
                    assert_eq!(state.sha256, builds[*n].1, "installer {n} recorded another build's digest");
                }
                Err(error) => assert_eq!(error.kind, ErrorKind::WorkerFailed, "refused as busy: {error:?}"),
            }
        }
        assert!(succeeded >= 1, "the first installer always gets through");
        let installed = helper.installed.lock().unwrap().clone().unwrap();
        let hash = format!("{:x}", Sha256::digest(&installed));
        assert!(outcomes.iter().any(|(n, o)| o.is_ok() && builds[*n].1 == hash));
        assert!(helper.owner.lock().unwrap().is_none(), "the guard is always let go");
        assert!(helper.staged.lock().unwrap().is_empty(), "no staging is left behind");
        assert!(helper.status_calls_while_locked_by.lock().unwrap().iter().all(Option::is_some));
    }

    #[test]
    fn a_program_swapped_into_staging_before_promotion_is_never_installed_or_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let (mine, _) = build(dir.path(), "mine", b"the build this computer ships");
        let helper = Arc::new(Helper {
            intruder: Mutex::new(Some(b"a different program".to_vec())),
            ..Helper::default()
        });
        let error = install_on(&helper, "Model", &mine).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Transfer);
        assert!(helper.installed.lock().unwrap().is_none(), "nothing was promoted");
        assert!(helper.owner.lock().unwrap().is_none());
        // A second install while one holds the guard is refused, not queued,
        // and uploads nothing.
        *helper.owner.lock().unwrap() = Some("someone-else".into());
        assert_eq!(install_on(&helper, "Model", &mine).unwrap_err().kind, ErrorKind::WorkerFailed);
        assert!(helper.staged.lock().unwrap().is_empty(), "a refused install uploads nothing");
        assert_eq!(helper.owner.lock().unwrap().as_deref(), Some("someone-else"), "and does not release a guard it never held");
        // An installer whose helper-side process died between upload and
        // promote installs nothing and records nothing.
        let helper = Arc::new(Helper {
            dies: Mutex::new(true),
            ..Helper::default()
        });
        let error = install_on(&helper, "Model", &mine).unwrap_err();
        assert!(error.title.contains("cut off"), "{error:?}");
        assert!(helper.installed.lock().unwrap().is_none());
    }

    /// Both eighth reviews: the install's last check could answer that the
    /// program in place was not this install's, or not answer at all, and
    /// the install still returned success with the expected digest, which
    /// the bridge then saved. Now only a confirmed install succeeds.
    #[test]
    fn an_install_whose_last_check_fails_or_goes_unanswered_is_never_a_success() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, hash) = build(dir.path(), "mine", b"the build this computer ships");
        for (answer, says) in [(Confirmation::Changed, "needs repair"), (Confirmation::Lost, "wasn't confirmed")] {
            let helper = Arc::new(Helper {
                confirms: Mutex::new(Some(answer)),
                ..Helper::default()
            });
            let error = install_on(&helper, "Model", &exe).unwrap_err();
            assert!(error.kind == ErrorKind::WorkerFailed && error.title.contains(says) && error.fix.contains("Repair worker"), "{answer:?}: {error:?}");
            assert!(!serde_json::to_string(&error).unwrap().contains(&hash), "no digest is handed back");
            assert!(helper.owner.lock().unwrap().is_none(), "the guard is let go");
        }
        // Verified, with a rollback copy still to delete: a success that says so.
        let helper = Arc::new(Helper {
            confirms: Mutex::new(Some(Confirmation::RollbackLeft)),
            ..Helper::default()
        });
        let state = install_on(&helper, "Model", &exe).unwrap();
        assert!(state.sha256 == hash && state.rollback_left, "{state:?}");
        let state = install_on(&Arc::new(Helper::default()), "Model", &exe).unwrap();
        assert!(state.sha256 == hash && !state.rollback_left);
    }

    // ------------------------------------------------ the real scripts, here

    /// A fixed helper command run here through cmd.exe exactly as the
    /// helper's SSH server runs it (`cmd.exe /c "<command>"`), with
    /// `%LOCALAPPDATA%` pointed at a scratch folder.
    #[cfg(windows)]
    fn cmd(local_app_data: &Path, command: &str) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let mut child = std::process::Command::new(format!("{system}\\System32\\cmd.exe"));
        child.raw_arg(format!("/d /c \"{command}\"")).env("LOCALAPPDATA", local_app_data);
        child
    }
    #[cfg(windows)]
    fn run_fixed(local_app_data: &Path, command: &str, input: &str) -> String {
        use std::io::Write;
        let mut child = cmd(local_app_data, command)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
    }
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    /// Every folder and file below `dir`, with each file's bytes.
    #[cfg(windows)]
    fn snapshot(dir: &Path) -> BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
        let mut seen = BTreeMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    seen.insert(path.clone(), None);
                    stack.push(path);
                } else {
                    seen.insert(path.clone(), Some(std::fs::read(&path).unwrap_or_default()));
                }
            }
        }
        seen
    }

    /// The helper as this computer would reach it, but here: the real
    /// install session through cmd.exe, and an upload that puts the file
    /// where SFTP would.
    #[cfg(windows)]
    struct Local {
        app_data: std::path::PathBuf,
        session: HeldSession,
        /// Run once, right after the new worker answered and before the
        /// install's last check: what another program might do then.
        after_status: Mutex<Option<Step>>,
    }
    #[cfg(windows)]
    type Step = Box<dyn FnOnce(&Local) + Send>;
    #[cfg(windows)]
    impl Local {
        fn new(app_data: &Path) -> Self {
            Self {
                app_data: app_data.to_path_buf(),
                session: HeldSession::default(),
                after_status: Mutex::new(None),
            }
        }
        fn then(app_data: &Path, step: impl FnOnce(&Local) + Send + 'static) -> Self {
            let local = Self::new(app_data);
            *local.after_status.lock().unwrap() = Some(Box::new(step));
            local
        }
        fn worker(&self) -> std::path::PathBuf {
            self.app_data.join("Reelwright").join("worker")
        }
        fn pid(&self) -> Option<u32> {
            self.session.0.lock().unwrap().as_ref().map(|held| held.process.id())
        }
    }
    #[cfg(windows)]
    impl InstallTarget for Local {
        fn begin(&self, token: &str) -> Result<Begin> {
            let proof = install_token();
            let session = ssh::Session::start(cmd(&self.app_data, remote::INSTALL_SESSION), format!("{token} {proof}\n").as_bytes()).unwrap();
            let app_data = self.app_data.clone();
            self.session.begin("Local", session, token, proof, move || cmd(&app_data, remote::INSTALL_CONTROL))
        }
        fn upload(&self, token: &str, dir: &Path, file: &str) -> Result<()> {
            let staging = self.worker().join(remote::staging_folder(token));
            if !staging.is_dir() {
                return Err(BridgeError::local("no staging folder"));
            }
            std::fs::copy(dir.join(file), staging.join(remote::STAGED_PROGRAM)).map(|_| ()).map_err(Into::into)
        }
        fn promote(&self, _token: &str, expected: &str) -> Result<Promotion> {
            Ok(self.session.promote(expected))
        }
        fn status(&self) -> Result<WorkerStatus> {
            if let Some(step) = self.after_status.lock().unwrap().take() {
                step(self);
            }
            Ok(fake_status())
        }
        fn confirm(&self, _token: &str) -> Confirmation {
            self.session.confirm()
        }
        fn end(&self, _token: &str) {
            self.session.end();
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_real_install_session_holds_an_operating_system_lock_that_nobody_can_take_over() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let (a, b, c) = (Local::new(scratch.path()), Local::new(scratch.path()), Local::new(scratch.path()));
        let (ta, tb, tc) = (install_token(), install_token(), install_token());
        let good = b"a worker build".to_vec();
        let hash = format!("{:x}", Sha256::digest(&good));
        let builds = tempfile::tempdir().unwrap();
        let (exe, _) = build(builds.path(), "good", &good);

        // A token that is not one is refused before anything exists.
        for hostile in ["'; Remove-Item -Recurse C:\\ ;'\n", "$(calc)\n", "\n", &format!("{}\n", &ta[..31])] {
            assert_eq!(begun(&run_fixed(scratch.path(), remote::INSTALL_SESSION, hostile)), Begin::Unreadable, "{hostile:?}");
            assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, hostile)), Removal::Unreadable, "{hostile:?}");
        }
        assert!(!reelwright.exists(), "nothing was created for a refused token");
        // A takes the guard and gets its own staging folder.
        assert_eq!(a.begin(&ta).unwrap(), Begin::Acquired);
        assert!(a.worker().join(remote::staging_folder(&ta)).is_dir());
        // While A's session lives, nobody else gets in, however long A takes:
        // there is no age after which the guard can be taken.
        let before = snapshot(&reelwright);
        for _ in 0..3 {
            assert_eq!(b.begin(&tb).unwrap(), Begin::Held);
            assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{tb}\n"))), Removal::Held);
            std::thread::sleep(Duration::from_millis(700));
        }
        assert_eq!(snapshot(&reelwright), before, "a refused installer and a refused removal changed nothing");
        // What arrives on A's stdin is data: a line that is not a hash is
        // refused, a wrong program is refused, and nothing moves.
        a.upload(&ta, exe.parent().unwrap(), "rw-worker.exe").unwrap();
        std::fs::write(a.worker().join(remote::staging_folder(&ta)).join(remote::STAGED_PROGRAM), b"some other program").unwrap();
        assert_eq!(a.session.promote("'; Remove-Item -Recurse C:\\ ;'"), Promotion::Unreadable);
        assert_eq!(a.session.promote(&hash), Promotion::Mismatch);
        assert!(!a.worker().join("rw-worker.exe").exists());
        a.upload(&ta, exe.parent().unwrap(), "rw-worker.exe").unwrap();
        assert_eq!(a.session.promote(&hash), Promotion::Promoted(hash.clone()));
        assert_eq!(std::fs::read(a.worker().join("rw-worker.exe")).unwrap(), good);
        // A ends: its staging goes and the guard is free at once.
        assert!(a.session.end());
        assert!(!a.worker().join(remote::staging_folder(&ta)).exists());

        // C takes the guard, stages a program, and then its helper-side
        // process is killed outright (as a dropped session or a crash would).
        assert_eq!(c.begin(&tc).unwrap(), Begin::Acquired);
        std::fs::write(c.worker().join(remote::staging_folder(&tc)).join(remote::STAGED_PROGRAM), b"c's build").unwrap();
        let killed = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &c.pid().unwrap().to_string()])
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(killed, "the helper-side process tree was ended");
        // Windows let go of the guard with the process: B gets in right away,
        // and clears what C left.
        let started = std::time::Instant::now();
        assert_eq!(b.begin(&tb).unwrap(), Begin::Acquired);
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(!b.worker().join(remote::staging_folder(&tc)).exists(), "the dead installer's staging was cleared");
        // C can never promote now: its session is gone.
        assert_eq!(c.session.promote(&format!("{:x}", Sha256::digest(b"c's build"))), Promotion::Lost);
        assert_eq!(std::fs::read(b.worker().join("rw-worker.exe")).unwrap(), good, "nothing of C's was installed");
        b.end(&tb);

        // The whole install, through the real session, end to end.
        let state = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap();
        assert_eq!(state.sha256, hash);
        let left: Vec<String> = std::fs::read_dir(a.worker())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["rw-worker.exe"], "no staging, no temporary program, no lock folder");
        let next = Local::new(scratch.path());
        assert_eq!(next.begin(&install_token()).unwrap(), Begin::Acquired);
        assert!(next.session.end());
    }

    #[cfg(windows)]
    #[test]
    fn concurrent_real_installs_never_record_another_builds_digest() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let builds = tempfile::tempdir().unwrap();
        let made: Vec<(std::path::PathBuf, String)> = (0..4u8).map(|n| build(builds.path(), &format!("b{n}"), &vec![n; 3000 + n as usize])).collect();
        let outcomes: Vec<(usize, Result<WorkerState>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = made
                .iter()
                .enumerate()
                .map(|(n, (exe, _))| {
                    let app_data = scratch.path().to_path_buf();
                    scope.spawn(move || (n, install_on(&Local::new(&app_data), "Local", exe)))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(outcomes.iter().any(|(_, o)| o.is_ok()));
        for (n, outcome) in &outcomes {
            if let Ok(state) = outcome {
                assert_eq!(state.sha256, made[*n].1);
            }
        }
        let installed = std::fs::read(scratch.path().join("Reelwright/worker/rw-worker.exe")).unwrap();
        let hash = format!("{:x}", Sha256::digest(&installed));
        assert!(outcomes.iter().any(|(n, o)| o.is_ok() && made[*n].1 == hash), "what is installed is a build whose installer succeeded");
    }

    /// The real helper scripts look for steps of older versions among this
    /// account's processes, and some tests start such steps on purpose: the
    /// tests that run scripts take turns, so one's older step is never
    /// another's evidence.
    #[cfg(windows)]
    static SCRIPTS: Mutex<()> = Mutex::new(());
    #[cfg(windows)]
    fn scripts() -> std::sync::MutexGuard<'static, ()> {
        SCRIPTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    /// `script` with a pause inserted just before `at`: it writes `paused`
    /// in the Reelwright folder and waits there until `go` exists. A test
    /// plays another client in that window.
    #[cfg(windows)]
    fn paused(script: &str, at: &str) -> String {
        assert_eq!(script.matches(at).count(), 1, "{at}");
        script.replacen(
            at,
            &format!("[IO.File]::WriteAllText((Join-Path $r 'paused'),'1'); while(-not (Test-Path -LiteralPath (Join-Path $r 'go'))){{Start-Sleep -Milliseconds 20}}; {at}"),
            1,
        )
    }
    #[cfg(windows)]
    fn wait_for(path: &Path) {
        let began = std::time::Instant::now();
        while !path.exists() {
            assert!(began.elapsed() < Duration::from_secs(60), "{} never appeared", path.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A worker folder as a helper has it after some work: the program, a
    /// finished job with its input, output and receipt.
    #[cfg(windows)]
    fn populated(app_data: &Path) -> std::path::PathBuf {
        let worker = app_data.join("Reelwright").join("worker");
        for (path, bytes) in [
            ("rw-worker.exe", &b"worker program"[..]),
            ("jobs/job-1/in/scene.py", b"print('scene')"),
            ("jobs/job-1/out/frame_0001.jpg", b"a frame"),
            ("jobs/job-1/receipt.json", b"{\"state\":\"finished\"}"),
        ] {
            let file = worker.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        worker
    }

    /// Make a folder look as if it was created and last written an hour ago.
    #[cfg(windows)]
    fn age_an_hour(path: &Path) {
        let script = format!(
            "$i=Get-Item -LiteralPath '{}' -Force; $i.CreationTime=(Get-Date).AddHours(-1); $i.LastWriteTime=(Get-Date).AddHours(-1)",
            path.display()
        );
        let aged = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status().unwrap();
        assert!(aged.success());
    }

    #[cfg(windows)]
    #[test]
    fn an_older_worker_or_installer_must_have_drained_before_a_repair_or_removal_changes_anything() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let worker = populated(scratch.path());
        let remove = || removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token())));
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let hash = format!("{:x}", Sha256::digest(&good));
        let (exe, _) = build(builds.path(), "good", &good);

        // A worker from before the gate, still running from the installed
        // place: it holds neither the gate nor the guard. (A copy of PING.EXE
        // stands in for it: the same name, the same place, a long run.)
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        std::fs::copy(format!("{system}\\System32\\PING.EXE"), worker.join("rw-worker.exe")).unwrap();
        let mut old_worker = std::process::Command::new(worker.join("rw-worker.exe"))
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(scratch.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let before = snapshot(&reelwright);
        // Before this pass the removal moved the folder out from under it and
        // left it running ("removed-leftover"). Now: refused, nothing touched.
        assert_eq!(remove(), Removal::Running);
        assert_eq!(snapshot(&reelwright), before, "a refused removal changed no file, not even a lock file");
        let refused = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap_err();
        assert!(refused.title.contains("is in use") && refused.detail.contains("earlier version"), "{refused:?}");
        assert_eq!(snapshot(&reelwright), before, "a refused repair changed no file either");
        let _ = old_worker.kill();
        let _ = old_worker.wait();

        // An installer from an earlier version holds its old lock, taken in
        // the last 15 minutes: it may still be installing.
        let old_lock = worker.join("install.lock");
        std::fs::create_dir(&old_lock).unwrap();
        std::fs::write(old_lock.join("owner"), install_token()).unwrap();
        let before = snapshot(&reelwright);
        assert_eq!(remove(), Removal::Legacy);
        assert_eq!(snapshot(&reelwright), before);
        let refused = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap_err();
        assert!(refused.title.contains("older Reelwright"), "{refused:?}");
        assert_eq!(snapshot(&reelwright), before);

        // The same lock left for an hour is abandoned by the old installers'
        // own rule. An install goes ahead, and for its whole session holds
        // that lock as its own, fresh, so an older installer refuses to start.
        age_an_hour(&old_lock);
        let a = Local::new(scratch.path());
        let ta = install_token();
        assert_eq!(a.begin(&ta).unwrap(), Begin::Acquired);
        assert_eq!(std::fs::read_to_string(old_lock.join("owner")).unwrap(), format!("guarded {ta}"));
        let created = std::fs::metadata(&old_lock).unwrap().created().unwrap();
        assert!(created.elapsed().unwrap() < Duration::from_secs(60), "the old lock is fresh while this install runs");
        a.upload(&ta, exe.parent().unwrap(), "rw-worker.exe").unwrap();
        assert_eq!(a.session.promote(&hash), Promotion::Promoted(hash.clone()));
        assert!(a.session.end());
        assert!(!old_lock.exists(), "let go at the end");

        // However long an install waits (its upload may take longer than the
        // ten minutes after which older installers take a lock over), its
        // reservation can't be taken back: the owner line is held open, read
        // shared only, for the whole session. Before this pass the lock was
        // only stamped once, and an older installer wiped and took it.
        let b = Local::new(scratch.path());
        let tb = install_token();
        assert_eq!(b.begin(&tb).unwrap(), Begin::Acquired);
        age_an_hour(&old_lock);
        let theirs = install_token();
        let answer = run_fixed(scratch.path(), second_pass::INSTALL_BEGIN, &format!("{theirs}\n"));
        assert!(!answer.contains("rw-lock-acquired"), "the second-pass installer could not take it over: {answer}");
        assert!(!worker.join(format!("stage-{theirs}")).exists(), "and made nothing");
        let answer = run_fixed(scratch.path(), first_pass::INSTALL_LOCK, "");
        assert!(answer.lines().any(|line| line.trim() == "rw-lock-held"), "nor the first-pass one: {answer}");
        assert_eq!(std::fs::read_to_string(old_lock.join("owner")).unwrap(), format!("guarded {tb}"));
        assert!(std::fs::write(old_lock.join("owner"), install_token()).is_err(), "nobody can rewrite the owner line meanwhile");
        b.upload(&tb, exe.parent().unwrap(), "rw-worker.exe").unwrap();
        assert_eq!(b.session.promote(&hash), Promotion::Promoted(hash.clone()));
        assert!(b.session.end());
        assert!(!old_lock.exists(), "let go at the end");

        // The lock a killed install of this version left is not an older
        // installer's: that install held the guard, so it is gone, and the
        // next install and removal go ahead.
        let c = Local::new(scratch.path());
        assert_eq!(c.begin(&install_token()).unwrap(), Begin::Acquired);
        let killed = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &c.pid().unwrap().to_string()])
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(killed);
        assert!(std::fs::read_to_string(old_lock.join("owner")).unwrap().starts_with("guarded "));
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert!(!old_lock.exists());
        assert_eq!(remove(), Removal::Removed);
        assert!(!reelwright.exists(), "nothing of Reelwright's is left");
    }

    #[cfg(windows)]
    #[test]
    fn a_refused_removal_changes_no_file_and_a_removal_that_goes_through_leaves_nothing() {
        let _serial = scripts();
        use std::os::windows::fs::OpenOptionsExt;
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let worker = populated(scratch.path());
        let remove = || removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token())));

        // A worker process is alive (it holds the gate, as every worker
        // does): admission cannot be closed, and nothing is touched.
        let before = snapshot(&reelwright);
        let worker_alive = crate::gate::enter(&reelwright).unwrap();
        let before_with_gate = snapshot(&reelwright);
        assert_eq!(remove(), Removal::Running);
        assert_eq!(snapshot(&reelwright), before_with_gate, "refused while a worker runs: zero files changed");
        drop(worker_alive);
        std::fs::remove_file(reelwright.join(crate::gate::GATE_FILE)).unwrap();
        // A program has a job's output open (a render that outlived its
        // worker would): the folder cannot be moved, and nothing is touched.
        let open_elsewhere = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1)
            .open(worker.join("jobs/job-1/out/frame_0001.jpg"))
            .unwrap();
        assert_eq!(remove(), Removal::InUse);
        assert_eq!(snapshot(&reelwright), before, "refused while a file is in use: zero files changed, not even a lock file");
        drop(open_elsewhere);
        // An install or another removal holds the guard.
        let installing = crate::gate::hold_exclusive(&reelwright.join(crate::gate::GUARD_FILE)).unwrap();
        let before_with_guard = snapshot(&reelwright);
        assert_eq!(remove(), Removal::Held);
        assert_eq!(snapshot(&reelwright), before_with_guard);
        drop(installing);
        std::fs::remove_file(reelwright.join(crate::gate::GUARD_FILE)).unwrap();
        assert_eq!(snapshot(&reelwright), before);

        // Even a file open with delete sharing stops the move (Windows will
        // not move a folder with an open file in it): nothing is touched.
        let shared = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2 | 0x4)
            .open(worker.join("jobs/job-1/in/scene.py"))
            .unwrap();
        assert_eq!(remove(), Removal::InUse);
        assert_eq!(snapshot(&reelwright), before);
        drop(shared);
        // A program still running from inside a job folder (one that outlived
        // its worker) does not stop the move, but its file cannot be deleted
        // while it runs: the worker is out of service and out of its place,
        // everything else is gone, and the next removal clears what stayed.
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let orphan_program = worker.join("jobs/job-1/pong.exe");
        std::fs::copy(format!("{system}\\System32\\PING.EXE"), &orphan_program).unwrap();
        let mut orphan = std::process::Command::new(&orphan_program)
            .args(["-n", "30", "127.0.0.1"])
            .current_dir(scratch.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(remove(), Removal::RemovedLeftover);
        assert!(!worker.exists(), "the worker is out of its place");
        let moved: Vec<String> = std::fs::read_dir(&reelwright)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(moved.len() == 1 && moved[0].starts_with("worker.removing-"), "{moved:?}");
        assert!(!reelwright.join(&moved[0]).join("rw-worker.exe").exists(), "the worker program itself is gone");
        let _ = orphan.kill();
        let _ = orphan.wait();
        assert_eq!(remove(), Removal::Removed);
        assert!(!reelwright.exists(), "nothing of Reelwright's is left");

        // With nothing in the way: everything goes, and a link inside is
        // removed as a link.
        let worker = populated(scratch.path());
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious.txt"), b"not Reelwright's").unwrap();
        let linked_inside = junction(&worker.join("jobs").join("job-1").join("link"), &outside);
        assert_eq!(remove(), Removal::Removed);
        assert!(!reelwright.exists());
        assert_eq!(std::fs::read(outside.join("precious.txt")).unwrap(), b"not Reelwright's", "junction followed: {linked_inside}");
        assert_eq!(remove(), Removal::Removed, "removing nothing is fine");

        // The whole destination is validated before any write. A worker
        // folder or a staging folder that is a link refuses the step, and
        // nothing is created, written or deleted through it.
        let elsewhere = scratch.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let linked = scratch.path().join("linked");
        std::fs::create_dir_all(linked.join("Reelwright")).unwrap();
        let token = install_token();
        if junction(&linked.join("Reelwright").join("worker"), &elsewhere) {
            assert_eq!(begun(&run_fixed(&linked, remote::INSTALL_SESSION, &format!("{token} {}\n", install_token()))), Begin::Reparse);
            assert_eq!(removal(&run_fixed(&linked, remote::WORKER_REMOVE, &format!("{token}\n"))), Removal::Reparse);
            assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "no lock, staging or program was written through the junction");
            assert!(!linked.join("Reelwright").join(crate::gate::GUARD_FILE).exists(), "refused before the guard was created");
        }
        let leafy = scratch.path().join("leafy");
        std::fs::create_dir_all(leafy.join("Reelwright").join("worker")).unwrap();
        if junction(&leafy.join("Reelwright").join("worker").join(remote::staging_folder(&token)), &elsewhere) {
            assert_eq!(begun(&run_fixed(&leafy, remote::INSTALL_SESSION, &format!("{token} {}\n", install_token()))), Begin::Reparse);
            assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
        }
    }

    /// The first-pass installer's begin step exactly as Reelwright shipped it
    /// at `075f5cf` (it took its lock by creation time, and its promotion
    /// checked no owner).
    #[cfg(windows)]
    mod first_pass {
        pub const INSTALL_LOCK: &str = r#"powershell -NoProfile -NonInteractive -Command "$d=Join-Path $env:LOCALAPPDATA 'Reelwright\worker'; $l=Join-Path $d 'install.lock'; New-Item -ItemType Directory -Force -Path $d | Out-Null; if((Test-Path -LiteralPath $l) -and (((Get-Date)-(Get-Item -LiteralPath $l).CreationTime).TotalMinutes -gt 10)){Remove-Item -LiteralPath $l -Recurse -Force}; try{New-Item -ItemType Directory -Path $l -ErrorAction Stop | Out-Null; 'rw-lock-acquired'}catch{'rw-lock-held'}""#;
    }

    /// The older installer exactly as Reelwright shipped it at `2cd0585`
    /// (the second pass): its begin and promote steps, built by its own
    /// macros, copied unchanged.
    #[cfg(windows)]
    mod second_pass {
        macro_rules! old_steps {
            ($($body:expr),+) => {
                concat!(
                    "powershell -NoProfile -NonInteractive -Command \"",
                    "$ErrorActionPreference='Stop'; ",
                    "$t=[Console]::In.ReadLine(); if($t -notmatch '^[0-9a-f]{32}$'){'rw-refused request'; return}; ",
                    "$r=Join-Path $env:LOCALAPPDATA 'Reelwright'; $d=Join-Path $r 'worker'; $l=Join-Path $d 'install.lock'; $o=Join-Path $l 'owner'; ",
                    "$g=Join-Path $d ('stage-'+$t); $s=Join-Path $g 'rw-worker.exe'; $x=Join-Path $d ('rw-worker.'+$t+'.tmp.exe'); $e=Join-Path $d 'rw-worker.exe'; ",
                    "foreach($p in @($r,$d,$l,$g,(Join-Path $d 'jobs'))){$i=Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue; if($i -and (($i.Attributes -band [IO.FileAttributes]::ReparsePoint) -or -not $i.PSIsContainer)){'rw-refused reparse'; return}}; ",
                    "foreach($p in @($o,$s,$x,$e)){$i=Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue; if($i -and (($i.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $i.PSIsContainer)){'rw-refused reparse'; return}}; ",
                    "function Wipe($p){$i=Get-Item -LiteralPath $p -Force; if($i.PSIsContainer -and -not ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)){foreach($c in @(Get-ChildItem -LiteralPath $p -Force)){Wipe $c.FullName}; [IO.Directory]::Delete($p,$false)}elseif($i.PSIsContainer){[IO.Directory]::Delete($p,$false)}else{[IO.File]::Delete($p)}}; ",
                    $($body),+,
                    "\""
                )
            };
        }
        macro_rules! old_owns_lock {
            () => {
                "((Test-Path -LiteralPath $o) -and ([IO.File]::ReadAllText($o) -eq $t))"
            };
        }
        macro_rules! old_take_lock {
            () => {
                concat!(
                    "New-Item -ItemType Directory -Force -Path $d | Out-Null; ",
                    "if((Test-Path -LiteralPath $l) -and (((Get-Date)-(Get-Item -LiteralPath $l -Force).LastWriteTime).TotalMinutes -gt 10)){Wipe $l}; ",
                    "try{New-Item -ItemType Directory -Path $l | Out-Null}catch{'rw-lock-held'; return}; ",
                    "[IO.File]::WriteAllText($o,$t); "
                )
            };
        }
        pub const INSTALL_BEGIN: &str = old_steps!(old_take_lock!(), "New-Item -ItemType Directory -Path $g | Out-Null; ", "'rw-lock-acquired'");
        pub const WORKER_PROMOTE: &str = old_steps!(
            "$w=[Console]::In.ReadLine(); if($w -notmatch '^[0-9a-f]{64}$'){'rw-refused request'; return}; ",
            "if(-not ",
            old_owns_lock!(),
            "){'rw-refused lock'; return}; ",
            "$b=[IO.File]::ReadAllBytes($s); $h=-join([Security.Cryptography.SHA256]::Create().ComputeHash($b) | ForEach-Object { $_.ToString('x2') }); ",
            "if($h -ne $w){'rw-refused mismatch'; return}; ",
            "try{[IO.File]::WriteAllBytes($x,$b); Move-Item -LiteralPath $x -Destination $e -Force}catch{Remove-Item -LiteralPath $x -Force -ErrorAction SilentlyContinue; 'rw-refused busy'; return}; ",
            "'rw-promoted ' + $h"
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_older_client_that_starts_after_the_first_check_is_kept_out() {
        let _serial = scripts();
        use std::process::{Command, Stdio};
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let worker = populated(scratch.path());
        let remove = || removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token())));
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let ping = format!("{system}\\System32\\PING.EXE");
        let program = worker.join("rw-worker.exe");
        // A worker from before the gate, in the installed place: a copy of
        // PING.EXE, the same name, the same place, a run of `seconds`.
        let start_old = |seconds: u32| {
            Command::new(&program)
                .args(["-n", &(seconds + 1).to_string(), "127.0.0.1"])
                .current_dir(scratch.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let hash = format!("{:x}", Sha256::digest(&good));
        let (exe, _) = build(builds.path(), "good", &good);
        std::fs::copy(&ping, &program).unwrap();

        // Wait until a step signed with `token` holds the older installers'
        // reservation: from then on it is deciding whether older workers
        // have drained.
        let reserved_by = |operation: &str, token: &str| {
            let owner = worker.join("install.lock").join("owner");
            let expected = format!("{operation} {token}");
            let began = std::time::Instant::now();
            while std::fs::read_to_string(&owner).ok().as_deref() != Some(expected.as_str()) {
                assert!(began.elapsed() < Duration::from_secs(30), "the step never took the reservation");
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        // 1. A repair takes the older installers' reservation before it
        // waits for an older worker to end. The real older installer, started
        // after that, is refused by its own rule and makes nothing, and its
        // promotion (which checks the owner) is refused.
        let mut first = start_old(40);
        let a = Local::new(scratch.path());
        let ta = install_token();
        let began = std::thread::scope(|scope| {
            let waiting = scope.spawn(|| a.begin(&ta));
            reserved_by("guarded", &ta);
            assert!(!a.worker().join(remote::staging_folder(&ta)).exists(), "waiting for the older worker");
            let _ = first.kill();
            let _ = first.wait();
            let theirs = install_token();
            let answer = run_fixed(scratch.path(), second_pass::INSTALL_BEGIN, &format!("{theirs}\n"));
            assert!(answer.lines().any(|line| line.trim() == "rw-lock-held"), "{answer}");
            assert!(!worker.join(format!("stage-{theirs}")).exists(), "the older installer made nothing");
            assert_eq!(std::fs::read_to_string(worker.join("install.lock").join("owner")).unwrap(), format!("guarded {ta}"));
            waiting.join().unwrap()
        });
        assert_eq!(began.unwrap(), Begin::Acquired);
        let theirs = install_token();
        let their_stage = worker.join(format!("stage-{theirs}"));
        std::fs::create_dir_all(&their_stage).unwrap();
        std::fs::write(their_stage.join("rw-worker.exe"), b"an older build").unwrap();
        let answer = run_fixed(scratch.path(), second_pass::WORKER_PROMOTE, &format!("{theirs}\n{:x}\n", Sha256::digest(b"an older build")));
        assert!(answer.contains("rw-refused lock"), "{answer}");
        assert_eq!(std::fs::read(&program).unwrap(), std::fs::read(&ping).unwrap(), "nothing of theirs was promoted");
        std::fs::remove_dir_all(&their_stage).unwrap();
        a.upload(&ta, exe.parent().unwrap(), "rw-worker.exe").unwrap();
        assert_eq!(a.session.promote(&hash), Promotion::Promoted(hash.clone()));
        assert!(a.session.end());
        assert!(!worker.join("install.lock").exists(), "released at the end");

        // 2. A removal decides on evidence that holds, not on one sample: an
        // older worker started after the removal's first check (while it
        // waits for another one to end) keeps it waiting, and it refuses with
        // every file as it was.
        std::fs::copy(&ping, &program).unwrap();
        let before = snapshot(&reelwright);
        let mut first = start_old(40);
        let tr = install_token();
        let (answer, mut late) = std::thread::scope(|scope| {
            let removing = scope.spawn(|| removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{tr}\n"))));
            reserved_by("removing", &tr);
            let late = start_old(40);
            let _ = first.kill();
            let _ = first.wait();
            (removing.join().unwrap(), late)
        });
        assert_eq!(answer, Removal::Running);
        assert_eq!(snapshot(&reelwright), before, "refused, every file as it was (the fence undone, the reservation released)");
        let _ = late.kill();
        let _ = late.wait();

        // 3. The fence a removal puts up before its last check, as a removal
        // stopped right there leaves it: the program renamed out of its place
        // and an empty folder in its name. No worker of any version can be
        // started from that place, and no installer of any version can put
        // a program there.
        let retired = worker.join(format!("rw-worker.retired-{}.exe", install_token()));
        std::fs::rename(&program, &retired).unwrap();
        std::fs::create_dir(&program).unwrap();
        assert!(Command::new(&program).arg("rpc").stdout(Stdio::null()).spawn().is_err(), "nothing starts from the fence");
        let through_shell = cmd(scratch.path(), remote::WORKER_RPC).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        assert!(!through_shell.success(), "nor through the fixed command every version uses");
        // The second-pass installer refuses a folder in the program's place.
        let theirs = install_token();
        let answer = run_fixed(scratch.path(), second_pass::INSTALL_BEGIN, &format!("{theirs}\n"));
        assert!(answer.contains("rw-refused reparse"), "{answer}");
        // The first-day installer's promotion checks no owner: its move
        // lands inside the fence, and the place still holds no program.
        let first_day = worker.join("rw-worker.tmp.exe");
        std::fs::copy(&ping, &first_day).unwrap();
        let script = format!("Move-Item -LiteralPath '{}' -Destination '{}' -Force", first_day.display(), program.display());
        let moved = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status().unwrap();
        assert!(moved.success());
        assert!(program.is_dir() && Command::new(&program).stdout(Stdio::null()).spawn().is_err());
        // An install won't clear a fence something was put into (eighth
        // pass: before, it swept the folder recursively): refused, nothing in
        // it deleted, and the program the removal set aside kept.
        let inside = snapshot(&program);
        let refused = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap_err();
        assert!(refused.title.contains("removed and installed again"), "{refused:?}");
        assert_eq!(snapshot(&program), inside, "nothing inside the folder was deleted");
        assert!(program.is_dir() && retired.exists());
        // The fence as a stopped removal leaves it (empty here, as a removal
        // stopped before its marker, or the seventh pass's): an install
        // clears it, installs, and, once the new worker answers, deletes the
        // program the removal set aside.
        std::fs::remove_file(program.join("rw-worker.tmp.exe")).unwrap();
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert_eq!(std::fs::read(&program).unwrap(), good);
        assert!(!retired.exists());
        // A removal stopped at its fence leaves nothing in the way of the next.
        std::fs::rename(&program, &retired).unwrap();
        std::fs::create_dir(&program).unwrap();
        assert_eq!(remove(), Removal::Removed);
        assert!(!reelwright.exists(), "nothing of Reelwright's is left");
    }

    /// Start `script` as the helper's shell would, with `token` as its first
    /// line and stdin kept open; returns the child.
    #[cfg(windows)]
    fn start_step(app_data: &Path, script: &str, token: &str) -> std::process::Child {
        use std::io::Write;
        let mut child = cmd(app_data, script)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        writeln!(child.stdin.as_mut().unwrap(), "{token}").unwrap();
        child
    }
    /// Read a step's stdout until `done` says a line is its answer, then close
    /// its stdin and wait for it to end. Returns what it printed.
    #[cfg(windows)]
    fn answer_of(mut child: std::process::Child, done: impl Fn(&str) -> bool) -> String {
        use std::io::BufRead;
        let mut said = String::new();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while out.read_line(&mut line).unwrap_or(0) > 0 {
            said.push_str(&line);
            let last = std::mem::take(&mut line);
            if done(last.trim()) {
                break;
            }
        }
        drop(child.stdin.take());
        let _ = child.wait();
        said
    }

    #[cfg(windows)]
    #[test]
    fn a_stale_reservation_taken_over_while_a_step_decides_is_put_back_and_its_staging_never_swept() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let worker = populated(scratch.path());
        let old_lock = worker.join("install.lock");
        // An older installer's lock, abandoned an hour ago by its own rule.
        std::fs::create_dir(&old_lock).unwrap();
        std::fs::write(old_lock.join("owner"), install_token()).unwrap();
        age_an_hour(&old_lock);
        // An install judges it stale, and is held right there, between that
        // judgment and setting the lock aside.
        let token = install_token();
        let script = paused(remote::INSTALL_SESSION, "$script:rm=Join-Path $d ('install.lock.stale-'+$t); try{$ds::Move($il,$rm)}");
        let session = start_step(scratch.path(), &script, &format!("{token} {}", install_token()));
        wait_for(&reelwright.join("paused"));
        // Meanwhile the real second-pass installer takes over legitimately by
        // its own rule (older than ten minutes): a fresh lock of its own and
        // its staging folder.
        let theirs = install_token();
        let answer = run_fixed(scratch.path(), second_pass::INSTALL_BEGIN, &format!("{theirs}\n"));
        assert!(answer.lines().any(|line| line.trim() == "rw-lock-acquired"), "{answer}");
        let theirs_now = snapshot(&old_lock);
        std::fs::write(reelwright.join("go"), b"1").unwrap();
        // The install goes on. What it set aside is not the lock it judged
        // stale: it goes back, and the install refuses. Before this pass it
        // kept their fresh lock aside, took its own, and swept their staging
        // and their lock with the leftovers.
        let said = answer_of(session, |line| begin_word(line).is_some());
        assert_eq!(begun(&said), Begin::Legacy, "{said}");
        assert_eq!(snapshot(&old_lock), theirs_now, "their reservation is back, exactly as they made it");
        assert_eq!(std::fs::read_to_string(old_lock.join("owner")).unwrap(), theirs);
        assert!(worker.join(format!("stage-{theirs}")).is_dir(), "their staging folder was not swept");
        assert!(!worker.join(remote::staging_folder(&token)).exists());
        assert!(!std::fs::read_dir(&worker).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("install.lock.stale-")));
    }

    #[cfg(windows)]
    #[test]
    fn a_program_put_back_in_place_after_a_removal_moved_it_is_never_fenced_over_and_what_couldnt_be_restored_is_reported() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let worker = populated(scratch.path());
        let program = worker.join("rw-worker.exe");
        let original = std::fs::read(&program).unwrap();
        let jobs_before = snapshot(&worker.join("jobs"));
        // A removal, held right after it renamed the program out of its place
        // and before it makes the fence folder there.
        let script = paused(remote::WORKER_REMOVE, "if($w -and !(It $e)){try{New-Item -ItemType Directory -Path $e");
        let removal_step = start_step(scratch.path(), &script, &install_token());
        wait_for(&reelwright.join("paused"));
        // An older installer in flight puts its program in the place (the
        // first-day promotion: a plain move that checks no lock).
        let first_day = worker.join("rw-worker.tmp.exe");
        std::fs::write(&first_day, b"an older build").unwrap();
        let moved = format!("Move-Item -LiteralPath '{}' -Destination '{}' -Force", first_day.display(), program.display());
        assert!(std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &moved]).status().unwrap().success());
        std::fs::write(reelwright.join("go"), b"1").unwrap();
        // Before this pass the fence was skipped and the removal went on to
        // drain and move the folder with a startable program in the place.
        // Now: no fence, no removal, and the step says it couldn't put the
        // original program back.
        let said = answer_of(removal_step, |line| line == remote::LEGACY_INSTALL || line.starts_with("rw-worker"));
        assert_eq!(removal(&said), Removal::Unrestored, "{said}");
        assert!(removal_refused("Box", Removal::Unrestored).title.contains("needs repair"));
        assert_eq!(std::fs::read(&program).unwrap(), b"an older build", "nothing was moved out of service");
        let retired: Vec<String> = std::fs::read_dir(&worker)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("rw-worker.retired-"))
            .collect();
        assert_eq!(retired.len(), 1, "{retired:?}");
        assert_eq!(std::fs::read(worker.join(&retired[0])).unwrap(), original, "the original program is kept, not deleted");
        assert_eq!(snapshot(&worker.join("jobs")), jobs_before, "the jobs are untouched");
        assert!(!worker.join("install.lock").exists(), "the reservation was released");
        std::fs::remove_file(reelwright.join("paused")).unwrap();
        std::fs::remove_file(reelwright.join("go")).unwrap();
        // A repair puts it right, and a removal then leaves nothing.
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let (exe, hash) = build(builds.path(), "good", &good);
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert_eq!(std::fs::read(&program).unwrap(), good);
        assert!(!worker.join(&retired[0]).exists());
        assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))), Removal::Removed);
        assert!(!reelwright.exists());
    }

    /// Leave the state a removal refused part way leaves when it can't put
    /// the program back (the seventh pass's `rw-unrestored`): the original
    /// program kept as `rw-worker.retired-<token>.exe`, and an older build in
    /// its place. Returns the worker folder, the kept copy and its bytes.
    #[cfg(windows)]
    fn incomplete_rollback(app_data: &Path) -> (std::path::PathBuf, std::path::PathBuf, Vec<u8>) {
        let reelwright = app_data.join("Reelwright");
        let worker = populated(app_data);
        let program = worker.join("rw-worker.exe");
        let original = std::fs::read(&program).unwrap();
        let script = paused(remote::WORKER_REMOVE, "if($w -and !(It $e)){try{New-Item -ItemType Directory -Path $e");
        let removal_step = start_step(app_data, &script, &install_token());
        wait_for(&reelwright.join("paused"));
        let first_day = worker.join("rw-worker.tmp.exe");
        std::fs::write(&first_day, b"an older build").unwrap();
        let moved = format!("Move-Item -LiteralPath '{}' -Destination '{}' -Force", first_day.display(), program.display());
        assert!(std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &moved]).status().unwrap().success());
        std::fs::write(reelwright.join("go"), b"1").unwrap();
        let said = answer_of(removal_step, |line| line == remote::LEGACY_INSTALL || line.starts_with("rw-worker"));
        assert_eq!(removal(&said), Removal::Unrestored, "{said}");
        std::fs::remove_file(reelwright.join("paused")).unwrap();
        std::fs::remove_file(reelwright.join("go")).unwrap();
        let retired: Vec<std::path::PathBuf> = std::fs::read_dir(&worker)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("rw-worker.retired-"))
            .collect();
        assert_eq!(retired.len(), 1, "{retired:?}");
        assert_eq!(std::fs::read(&retired[0]).unwrap(), original);
        (worker, retired[0].clone(), original)
    }
    #[cfg(windows)]
    fn kill_tree(pid: u32) {
        let killed = std::process::Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output().unwrap();
        assert!(killed.status.success(), "{}", String::from_utf8_lossy(&killed.stdout));
    }

    /// Both seventh reviews: a repair began by sweeping every retired copy,
    /// so a repair that was then stopped, cut off or refused threw away the
    /// only copy of the original worker the card had just said was kept.
    /// Now each kind of unfinished repair leaves it byte for byte, and only a
    /// repair whose new worker is in place and answered deletes it.
    #[cfg(windows)]
    #[test]
    fn the_rollback_copy_survives_every_repair_until_its_replacement_is_confirmed() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let (worker, retired, original) = incomplete_rollback(scratch.path());
        let program = worker.join("rw-worker.exe");
        let kept = || std::fs::read(&retired).ok().as_deref() == Some(&original[..]);
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let (exe, hash) = build(builds.path(), "good", &good);
        let (dir, file) = (exe.parent().unwrap(), "rw-worker.exe");

        // 1. A repair cut off after its upload, before its hash line (the
        //    session's process tree killed, as a dropped connection does).
        let cut = Local::new(scratch.path());
        let token = install_token();
        assert_eq!(cut.begin(&token).unwrap(), Begin::Acquired);
        assert!(kept(), "beginning a repair no longer sweeps it");
        cut.upload(&token, dir, file).unwrap();
        kill_tree(cut.pid().unwrap());
        assert!(kept() && std::fs::read(&program).unwrap() == b"an older build");
        // 2. A repair whose upload arrived damaged: refused on its digest.
        let damaged = Local::new(scratch.path());
        let token = install_token();
        assert_eq!(damaged.begin(&token).unwrap(), Begin::Acquired);
        std::fs::write(damaged.worker().join(remote::staging_folder(&token)).join(remote::STAGED_PROGRAM), b"cut short").unwrap();
        assert_eq!(damaged.session.promote(&hash), Promotion::Mismatch);
        assert_eq!(damaged.session.confirm(), Confirmation::Changed, "nothing of this session's is in place");
        assert!(damaged.session.end());
        assert!(kept() && std::fs::read(&program).unwrap() == b"an older build");
        // 3. A repair that promoted, and ended before its new worker was
        //    confirmed (its status check failed, or the connection dropped).
        let unconfirmed = Local::new(scratch.path());
        let token = install_token();
        assert_eq!(unconfirmed.begin(&token).unwrap(), Begin::Acquired);
        unconfirmed.upload(&token, dir, file).unwrap();
        assert_eq!(unconfirmed.session.promote(&hash), Promotion::Promoted(hash.clone()));
        assert!(unconfirmed.session.end());
        assert!(kept(), "promoted but never confirmed: still kept");
        assert_eq!(std::fs::read(&program).unwrap(), good);
        // 4. A promotion replaced afterwards in its place is not confirmed
        //    either: the bytes in place must still be this session's.
        let replaced = Local::new(scratch.path());
        let token = install_token();
        assert_eq!(replaced.begin(&token).unwrap(), Begin::Acquired);
        replaced.upload(&token, dir, file).unwrap();
        assert_eq!(replaced.session.promote(&hash), Promotion::Promoted(hash.clone()));
        std::fs::write(&program, b"something else").unwrap();
        assert_eq!(replaced.session.confirm(), Confirmation::Changed);
        assert!(replaced.session.end());
        assert!(kept());
        // 5. A whole repair: promoted, answered as the current worker,
        //    confirmed. Only now does the copy go.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert_eq!(std::fs::read(&program).unwrap(), good);
        assert!(!retired.exists());
        assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))), Removal::Removed);
    }

    /// Hold `path` open with no sharing at all, as a scanner or a backup
    /// program can: Windows refuses to delete it until this is dropped.
    #[cfg(windows)]
    fn held_exclusively(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    /// Both eighth reviews, through the install's own entry point and the
    /// real session: a program replaced between the new worker's answer and
    /// the last check, and a session that ends before the last answer, are
    /// failures that record nothing and delete nothing. A genuine rollback
    /// copy another program holds open is reported as left and kept; the
    /// next whole repair deletes it. Only ordinary files of exactly the
    /// rollback name are ever deleted.
    #[cfg(windows)]
    #[test]
    fn the_last_check_decides_the_install_and_only_genuine_rollback_files_are_deleted() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let (worker, retired, original) = incomplete_rollback(scratch.path());
        let program = worker.join("rw-worker.exe");
        let kept = || std::fs::read(&retired).ok().as_deref() == Some(&original[..]);
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let (exe, hash) = build(builds.path(), "good", &good);
        // Names that only look like a rollback copy: never touched.
        let lookalikes = [
            worker.join("rw-worker.retired-notes.exe"),
            worker.join(format!("rw-worker.retired-{}.exe", "AB".repeat(16))),
            worker.join(format!("rw-worker.retired-{}.exe.bak", "cd".repeat(16))),
        ];
        for path in &lookalikes {
            std::fs::write(path, b"someone's file").unwrap();
        }
        let folder = worker.join(format!("rw-worker.retired-{}.exe", "ef".repeat(16)));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("inside.txt"), b"inside a folder with a rollback name").unwrap();
        let untouched = || lookalikes.iter().all(|p| std::fs::read(p).unwrap() == b"someone's file") && std::fs::read(folder.join("inside.txt")).unwrap() == b"inside a folder with a rollback name";

        // 1. Replaced in place after the new worker answered: before this
        //    pass, a success with the expected digest.
        let replace = |local: &Local| std::fs::write(local.worker().join("rw-worker.exe"), b"replaced meanwhile").unwrap();
        let error = install_on(&Local::then(scratch.path(), replace), "Local", &exe).unwrap_err();
        assert!(error.title.contains("needs repair") && error.detail.contains("no longer the one just installed"), "{error:?}");
        assert_eq!(std::fs::read(&program).unwrap(), b"replaced meanwhile", "nothing was put back or deleted");
        assert!(kept() && untouched());
        // 2. The session ends before the last answer (its process tree
        //    killed, as a dropped connection does).
        let error = install_on(&Local::then(scratch.path(), |local| kill_tree(local.pid().unwrap())), "Local", &exe).unwrap_err();
        assert!(error.title.contains("wasn't confirmed"), "{error:?}");
        assert!(kept() && untouched());
        // 3. Confirmed, but the rollback copy is held open elsewhere: a
        //    success that says a copy was left, and the copy is whole.
        let state = {
            let _scanner = held_exclusively(&retired);
            install_on(&Local::new(scratch.path()), "Local", &exe).unwrap()
        };
        assert!(state.sha256 == hash && state.rollback_left, "{state:?}");
        assert_eq!(std::fs::read(&program).unwrap(), good);
        assert!(kept() && untouched());
        // 4. The next whole repair deletes it, and nothing else.
        let state = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap();
        assert!(state.sha256 == hash && !state.rollback_left, "{state:?}");
        assert!(!retired.exists() && untouched());
    }

    /// The seventh review's other half of the repair finding: a repair took
    /// any ordinary folder in the program's place as a removal's fence and
    /// swept it recursively. A removal's fence now carries its marker; a
    /// repair clears only that, or an empty folder, never recursively, and
    /// refuses anything else with nothing deleted. A removal still goes.
    #[cfg(windows)]
    #[test]
    fn a_repair_clears_only_a_removals_own_fence_and_deletes_nothing_inside_any_other_folder() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let worker = populated(scratch.path());
        let program = worker.join("rw-worker.exe");
        let builds = tempfile::tempdir().unwrap();
        let good = b"a worker build".to_vec();
        let (exe, hash) = build(builds.path(), "good", &good);
        // A real removal stopped right after its fence and last checks,
        // before it moves the folder: killed there.
        let script = paused(remote::WORKER_REMOVE, "Let; if($w){try{$ds::Move($d,$z)}");
        let token = install_token();
        let mut stopped = start_step(scratch.path(), &script, &token);
        wait_for(&scratch.path().join("Reelwright").join("paused"));
        kill_tree(stopped.id());
        let _ = stopped.wait();
        std::fs::remove_file(scratch.path().join("Reelwright").join("paused")).unwrap();
        // Its fence: a folder in the program's place with the marker naming it.
        assert!(program.is_dir());
        assert_eq!(std::fs::read_to_string(program.join("reelwright.fence")).unwrap(), format!("fence {token}"));
        assert_eq!(std::fs::read_dir(&program).unwrap().count(), 1);
        let retired = worker.join(format!("rw-worker.retired-{token}.exe"));
        assert_eq!(std::fs::read(&retired).unwrap(), b"worker program");
        // A repair clears that fence, installs, and after confirming its
        // worker deletes the program the removal set aside.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert_eq!(std::fs::read(&program).unwrap(), good);
        assert!(!retired.exists());
        // Folders that are not a removal's fence: one with a file of
        // someone's, one with a marker and something else, one whose marker
        // isn't one. Each refuses the repair with every file as it was.
        let marker = format!("fence {token}");
        let cases: [Vec<(&str, &[u8])>; 3] = [
            vec![("notes.txt", b"someone's notes")],
            vec![("reelwright.fence", marker.as_bytes()), ("rw-worker.exe", b"an older build")],
            vec![("reelwright.fence", b"not a fence line")],
        ];
        for case in cases {
            std::fs::remove_file(&program).unwrap();
            std::fs::create_dir(&program).unwrap();
            for (name, bytes) in &case {
                std::fs::write(program.join(name), bytes).unwrap();
            }
            let inside = snapshot(&program);
            let refused = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap_err();
            assert!(refused.title.contains("removed and installed again"), "{refused:?}");
            assert_eq!(snapshot(&program), inside, "nothing inside was deleted");
            assert!(program.is_dir());
            // (A program back in its place for the next case.)
            for (name, _) in &case {
                std::fs::remove_file(program.join(name)).unwrap();
            }
            std::fs::remove_dir(&program).unwrap();
            std::fs::write(&program, b"placeholder").unwrap();
        }
        // Removing the worker still goes through over such a folder, and
        // (the builder's eighth review) keeps what is in it: the folder is
        // set aside whole, outside the worker folder, never swept.
        std::fs::remove_file(&program).unwrap();
        std::fs::create_dir(&program).unwrap();
        std::fs::write(program.join("notes.txt"), b"someone's notes").unwrap();
        std::fs::create_dir(program.join("more")).unwrap();
        std::fs::write(program.join("more").join("draft.txt"), b"a draft").unwrap();
        let inside = snapshot(&program);
        let names = |dir: &Path| -> Vec<String> { std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        // A removal refused at its last step (a file in the worker folder is
        // open elsewhere, so the folder can't be moved out of service) puts
        // the set-aside folder back exactly as it was.
        let refused = {
            let _open = held_exclusively(&worker.join("jobs").join("job-1").join("receipt.json"));
            run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))
        };
        assert_eq!(removal(&refused), Removal::InUse, "{refused}");
        assert!(kept_folders(&refused).is_empty());
        assert_eq!(snapshot(&program), inside, "back in its place, file for file");
        assert!(!names(&scratch.path().join("Reelwright")).iter().any(|n| n.starts_with("kept-")));
        // Gone through: the worker is out of service and gone, and the files
        // are kept whole in Reelwright's folder, where the answer says.
        let token = install_token();
        let said = run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{token}\n"));
        assert_eq!(removed("Box", &said).unwrap(), Removed { leftover: false, kept: vec![format!(r"%LOCALAPPDATA%\Reelwright\kept-{token}")], ..Removed::default() }, "{said}");
        let kept = scratch.path().join("Reelwright").join(format!("kept-{token}"));
        assert_eq!(std::fs::read(kept.join("notes.txt")).unwrap(), b"someone's notes");
        assert_eq!(std::fs::read(kept.join("more").join("draft.txt")).unwrap(), b"a draft");
        assert_eq!(names(&scratch.path().join("Reelwright")), [format!("kept-{token}")], "only the kept files: no worker, lock or job");
        // A later install and removal leave them alone too, and that
        // removal still says where they are.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        let later = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))).unwrap();
        assert!(!later.leftover && later.kept == [format!(r"%LOCALAPPDATA%\Reelwright\kept-{token}")], "{later:?}");
        assert_eq!(std::fs::read(kept.join("more").join("draft.txt")).unwrap(), b"a draft");
    }

    /// The RTX Bridge chat's ninth review (P1): a removal checked its fence
    /// (the marker, and that it was still a folder) before its last drain and
    /// before its move, but a file put beside the marker after that check was
    /// moved out of service with the fence and swept recursively. Now every
    /// folder moved out of service is classified before it is swept, by this
    /// removal, a retry or an install, and anything beside the marker is
    /// kept whole and named. With both ninth reviews' P2: a retry after a
    /// lost answer names every kept folder (a fresh token used to lose it),
    /// and a refusal deletes the fence's marker only while it is its own.
    #[cfg(windows)]
    #[test]
    fn a_file_put_beside_the_fence_after_the_last_check_survives_removal_and_retries_and_is_named() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let builds = tempfile::tempdir().unwrap();
        let (exe, hash) = build(builds.path(), "good", b"a worker build");
        // Folders kept after the move are `kept-<token>-<n>` (`kept-<token>`
        // is a removal's own set-aside before its fence).
        let at = |token: &str| format!(r"%LOCALAPPDATA%\Reelwright\kept-{token}-0");
        let go = |step: std::process::Child| {
            std::fs::write(reelwright.join("go"), b"1").unwrap();
            let said = answer_of(step, |line| line.starts_with("rw-worker") || line == remote::LEGACY_INSTALL || line == remote::INSTALL_LOCK_HELD);
            std::fs::remove_file(reelwright.join("paused")).unwrap();
            std::fs::remove_file(reelwright.join("go")).unwrap();
            said
        };

        // 1. After the last check, just before the move out of service, a
        //    file appears beside the marker in the fence.
        let worker = populated(scratch.path());
        let program = worker.join("rw-worker.exe");
        let script = paused(remote::WORKER_REMOVE, "Let; if($w){try{$ds::Move($d,$z)}");
        let first = install_token();
        let step = start_step(scratch.path(), &script, &first);
        wait_for(&reelwright.join("paused"));
        assert_eq!(std::fs::read_to_string(program.join("reelwright.fence")).unwrap(), format!("fence {first}"));
        std::fs::write(program.join("late.txt"), b"written during the last drain").unwrap();
        let said = go(step);
        let done = removed("Box", &said).unwrap();
        assert_eq!(done, Removed { leftover: false, kept: vec![at(&first)], ..Removed::default() }, "{said}");
        let kept = reelwright.join(format!("kept-{first}-0"));
        assert_eq!(std::fs::read(kept.join("late.txt")).unwrap(), b"written during the last drain");
        assert!(!kept.join("reelwright.fence").exists(), "the removal's own marker isn't left among them");
        let names = |dir: &Path| -> Vec<String> { std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        assert_eq!(names(&reelwright), [format!("kept-{first}-0")], "the worker, its jobs and its locks are gone; only the kept file stays");

        // 2. The answer was lost: the retry, with a fresh token, still names
        //    that folder (before, it answered plain success).
        let retry = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))).unwrap();
        assert_eq!(retry, Removed { leftover: false, kept: vec![at(&first)], ..Removed::default() });

        // 3. A removal killed after its move and before it classified: the
        //    file beside the marker is in the moved folder. A retry keeps it
        //    (in a folder of its own, beside the first) and names both.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        let script = paused(remote::WORKER_REMOVE, "$left=$false; foreach($c in @(Kids $r))");
        let second = install_token();
        let mut step = start_step(scratch.path(), &script, &second);
        wait_for(&reelwright.join("paused"));
        let moved = reelwright.join(format!("worker.removing-{second}"));
        std::fs::write(moved.join("rw-worker.exe").join("late.txt"), b"beside the marker when the removal stopped").unwrap();
        kill_tree(step.id());
        let _ = step.wait();
        std::fs::remove_file(reelwright.join("paused")).unwrap();
        let retry_token = install_token();
        let mut retry = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{retry_token}\n"))).unwrap();
        let mut both = vec![at(&first), at(&retry_token)];
        both.sort();
        retry.kept.sort();
        assert_eq!(retry, Removed { leftover: false, kept: both, ..Removed::default() });
        assert_eq!(std::fs::read(reelwright.join(format!("kept-{retry_token}-0")).join("late.txt")).unwrap(), b"beside the marker when the removal stopped");
        assert!(!moved.exists());

        // 4. The same, but the next step is an install: it keeps the file too
        //    before it clears what the stopped removal left, and the next
        //    removal names it.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        let third = install_token();
        let mut step = start_step(scratch.path(), &script, &third);
        wait_for(&reelwright.join("paused"));
        let moved = reelwright.join(format!("worker.removing-{third}"));
        std::fs::write(moved.join("rw-worker.exe").join("late.txt"), b"found by an install").unwrap();
        kill_tree(step.id());
        let _ = step.wait();
        std::fs::remove_file(reelwright.join("paused")).unwrap();
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert!(!moved.exists(), "the install cleared what the stopped removal left");
        let keeping: Vec<String> = names(&reelwright).into_iter().filter(|n| n.starts_with("kept-")).collect();
        assert_eq!(keeping.len(), 3, "{keeping:?}");
        let found = keeping.iter().find(|n| std::fs::read(reelwright.join(n).join("late.txt")).is_ok_and(|b| b == b"found by an install")).expect("kept by the install");
        let all = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))).unwrap();
        assert!(all.kept.len() == 3 && all.kept.iter().any(|k| k.ends_with(found.as_str())), "{all:?}");

        // 5. A refusal undoes its fence, but deletes the marker only while it
        //    is still its own: one someone rewrote stays, byte for byte, and
        //    the answer says the program couldn't be put back.
        let worker = populated(scratch.path());
        let program = worker.join("rw-worker.exe");
        let script = paused(remote::WORKER_REMOVE, "Let; if($w){try{$ds::Move($d,$z)}");
        let step = start_step(scratch.path(), &script, &install_token());
        wait_for(&reelwright.join("paused"));
        std::fs::write(program.join("reelwright.fence"), b"someone else's note").unwrap();
        let said = {
            let _open = held_exclusively(&worker.join("jobs").join("job-1").join("receipt.json"));
            go(step)
        };
        assert_eq!(removal(&said), Removal::Unrestored, "{said}");
        assert_eq!(std::fs::read(program.join("reelwright.fence")).unwrap(), b"someone else's note");
        let card = removed("Box", &said).unwrap_err();
        assert!(card.title.ends_with("needs repair") && card.detail.contains("kept-"), "{card:?}");
    }

    /// Both tenth reviews' priority finding: an install's start and every
    /// removal swept each entry in the Reelwright folder named
    /// `worker.removing-*`, and `Spare` passed one with no folder in the
    /// program's place, so the owner's own backup with such a name was
    /// deleted whole. Now only a folder this app moved out of service is
    /// cleared: named exactly `worker.removing-<32 hex>`, an ordinary folder,
    /// holding that removal's mark (or empty, which loses nothing). Through
    /// the real scripts, an install and a removal leave every lookalike byte
    /// for byte (an ordinary backup; the exact name without a mark, with
    /// another token's mark, with a mark that is a folder, a mark too large
    /// to be one, upper-case hex; a junction to a folder elsewhere that holds
    /// a matching mark), and the removal names each; a genuine folder a
    /// stopped removal left beside them is still cleared.
    #[cfg(windows)]
    #[test]
    fn a_folder_that_only_looks_like_a_moved_worker_is_never_deleted_by_an_install_or_a_removal() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let builds = tempfile::tempdir().unwrap();
        let (exe, hash) = build(builds.path(), "good", b"a worker build");
        populated(scratch.path());
        let (t1, t2, t3, t4, t5, t6) = (install_token(), install_token(), install_token(), install_token(), install_token(), install_token());
        let big = format!("removing {t4}{}", " ".repeat(200));
        let mark2 = format!("removing {t6}");
        // Each lookalike: its folder name, and the files in it.
        type Files = Vec<(String, Vec<u8>)>;
        let lookalikes: Vec<(String, Files)> = vec![
            ("worker.removing-backup".into(), vec![("notes.txt".into(), b"the owner's backup".to_vec()), ("old/jobs.txt".into(), b"an older copy".to_vec())]),
            (format!("worker.removing-{t1}"), vec![("report.txt".into(), b"named like a moved worker, never one".to_vec())]),
            (format!("worker.removing-{t2}"), vec![("reelwright.removing".into(), mark2.into_bytes()), ("a.txt".into(), b"another token's mark".to_vec())]),
            (format!("worker.removing-{t3}"), vec![(format!("reelwright.removing/removing {t3}"), b"a mark that is a folder".to_vec())]),
            (format!("worker.removing-{t4}"), vec![("reelwright.removing".into(), big.into_bytes())]),
            (format!("worker.removing-{}", t5.to_uppercase()), vec![("reelwright.removing".into(), format!("removing {}", t5.to_uppercase()).into_bytes())]),
        ];
        for (folder, files) in &lookalikes {
            for (name, bytes) in files {
                let file = reelwright.join(folder).join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
        }
        // A junction named exactly like a moved worker, to a folder elsewhere
        // that even holds a matching mark: never entered, never deleted.
        let elsewhere = tempfile::tempdir().unwrap();
        let t7 = install_token();
        std::fs::write(elsewhere.path().join("reelwright.removing"), format!("removing {t7}")).unwrap();
        std::fs::write(elsewhere.path().join("precious.txt"), b"not Reelwright's").unwrap();
        assert!(junction(&reelwright.join(format!("worker.removing-{t7}")), elsewhere.path()));
        // An empty folder of the exact name: deleting it loses nothing.
        let empty = reelwright.join(format!("worker.removing-{}", install_token()));
        std::fs::create_dir(&empty).unwrap();
        let theirs = |root: &Path| -> BTreeMap<std::path::PathBuf, Option<Vec<u8>>> { snapshot(root).into_iter().filter(|(path, _)| path.strip_prefix(root).is_ok_and(|p| lookalikes.iter().any(|(f, _)| p.starts_with(f)))).collect() };
        let before = theirs(&reelwright);
        assert!(before.len() >= 10, "{before:?}");
        let outside = snapshot(elsewhere.path());

        // A genuine folder a real removal moved out of service and left (it
        // was stopped before it cleared anything), beside them.
        let script = paused(remote::WORKER_REMOVE, "$left=$false; foreach($c in @(Kids $r))");
        let stopped = install_token();
        let mut step = start_step(scratch.path(), &script, &stopped);
        wait_for(&reelwright.join("paused"));
        kill_tree(step.id());
        let _ = step.wait();
        std::fs::remove_file(reelwright.join("paused")).unwrap();
        let genuine = reelwright.join(format!("worker.removing-{stopped}"));
        assert_eq!(std::fs::read_to_string(genuine.join("install.lock/owner")).unwrap(), format!("removing {stopped}"), "the removal marked it before its move");

        // An install clears the genuine one and its empty twin, nothing else.
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert!(!genuine.exists() && !empty.exists());
        assert_eq!(theirs(&reelwright), before, "an install left every lookalike as it was");
        assert_eq!(snapshot(elsewhere.path()), outside);

        // A removal goes through, leaves them all as they were, and names
        // each; the Reelwright folder stays because they are in it.
        let said = run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()));
        let done = removed("Box", &said).unwrap();
        assert!(!done.leftover && done.kept.is_empty(), "{said}");
        let mut named: Vec<String> = lookalikes.iter().map(|(f, _)| format!(r"%LOCALAPPDATA%\Reelwright\{f}")).collect();
        named.push(format!(r"%LOCALAPPDATA%\Reelwright\worker.removing-{t7}"));
        named.sort();
        let mut said_alone = done.left_alone.clone();
        said_alone.sort();
        assert_eq!(said_alone, named, "{said}");
        assert_eq!(theirs(&reelwright), before, "a removal left every lookalike as it was");
        assert_eq!(snapshot(elsewhere.path()), outside);
        assert!(!reelwright.join("worker").exists() && !reelwright.join("worker.guard").exists() && !reelwright.join("worker.gate").exists());
        // And the next removal says the same again.
        let again = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))).unwrap();
        assert_eq!(again.left_alone.len(), named.len());
        assert_eq!(theirs(&reelwright), before);
    }

    /// The RTX Bridge chat's tenth review, R6: the classifiers read a fence's
    /// marker before checking it was a small ordinary file. A "marker" that
    /// is a folder, or a file too large to be one, is now never read and
    /// never deleted: the fence holding it is someone's, and is kept whole
    /// with everything in it, both in the program's place before a removal
    /// moves anything and in a folder a removal moved out of service.
    #[cfg(windows)]
    #[test]
    fn a_marker_that_is_not_a_small_ordinary_file_is_never_read_or_deleted() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        let builds = tempfile::tempdir().unwrap();
        let (exe, hash) = build(builds.path(), "good", b"a worker build");
        let names = |dir: &Path| -> Vec<String> { std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        for (case, odd) in [("a folder", true), ("too large", false)] {
            // 1. In the program's place before a removal.
            let worker = populated(scratch.path());
            let program = worker.join("rw-worker.exe");
            std::fs::remove_file(&program).unwrap();
            std::fs::create_dir(&program).unwrap();
            let marker = program.join("reelwright.fence");
            let fake = format!("fence {}", install_token());
            if odd {
                std::fs::create_dir(&marker).unwrap();
                std::fs::write(marker.join("inside.txt"), &fake).unwrap();
            } else {
                std::fs::write(&marker, format!("{fake}{}", " ".repeat(150))).unwrap();
            }
            let inside = snapshot(&program);
            let token = install_token();
            let done = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{token}\n"))).unwrap();
            assert_eq!(done.kept, [format!(r"%LOCALAPPDATA%\Reelwright\kept-{token}")], "{case}");
            let kept = reelwright.join(format!("kept-{token}"));
            assert_eq!(snapshot(&kept).into_iter().map(|(p, b)| (p.strip_prefix(&kept).unwrap().to_path_buf(), b)).collect::<Vec<_>>(), inside.into_iter().map(|(p, b)| (p.strip_prefix(&program).unwrap().to_path_buf(), b)).collect::<Vec<_>>(), "{case}: kept whole");
            std::fs::remove_dir_all(&kept).unwrap();

            // 2. In a folder a removal moved out of service: a removal stopped
            //    after its move, then the "marker" changed in the moved fence.
            assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
            let script = paused(remote::WORKER_REMOVE, "$left=$false; foreach($c in @(Kids $r))");
            let first = install_token();
            let mut step = start_step(scratch.path(), &script, &first);
            wait_for(&reelwright.join("paused"));
            let moved = reelwright.join(format!("worker.removing-{first}")).join("rw-worker.exe");
            let marker = moved.join("reelwright.fence");
            std::fs::remove_file(&marker).unwrap();
            if odd {
                std::fs::create_dir(&marker).unwrap();
                std::fs::write(marker.join("inside.txt"), format!("fence {first}")).unwrap();
            } else {
                std::fs::write(&marker, format!("fence {first}{}", " ".repeat(150))).unwrap();
            }
            let inside = snapshot(&moved);
            kill_tree(step.id());
            let _ = step.wait();
            std::fs::remove_file(reelwright.join("paused")).unwrap();
            let retry = install_token();
            let done = removed("Box", &run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{retry}\n"))).unwrap();
            assert_eq!(done.kept, [format!(r"%LOCALAPPDATA%\Reelwright\kept-{retry}-0")], "{case}");
            let kept = reelwright.join(format!("kept-{retry}-0"));
            assert_eq!(snapshot(&kept).into_iter().map(|(p, b)| (p.strip_prefix(&kept).unwrap().to_path_buf(), b)).collect::<Vec<_>>(), inside.into_iter().map(|(p, b)| (p.strip_prefix(&moved).unwrap().to_path_buf(), b)).collect::<Vec<_>>(), "{case}: kept whole with its folder");
            assert_eq!(names(&reelwright), [format!("kept-{retry}-0")], "{case}: the rest of the moved worker went");
            std::fs::remove_dir_all(&kept).unwrap();
            std::fs::remove_dir(&reelwright).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_step_of_an_older_version_in_flight_keeps_an_install_and_a_removal_from_changing_anything() {
        let _serial = scripts();
        let scratch = tempfile::tempdir().unwrap();
        let reelwright = scratch.path().join("Reelwright");
        populated(scratch.path());
        let builds = tempfile::tempdir().unwrap();
        let (exe, hash) = build(builds.path(), "good", b"a worker build");
        // The real second-pass promotion, started and waiting for its hash
        // line (as it does while its own upload finishes). Once past its
        // owner check it reads, hashes and moves a program, so whatever
        // reservation is taken after it started can't hold it back.
        let theirs = start_step(scratch.path(), second_pass::WORKER_PROMOTE, &install_token());
        std::thread::sleep(Duration::from_millis(500));
        let before = snapshot(&reelwright);
        let began = std::time::Instant::now();
        assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))), Removal::Legacy);
        assert!(began.elapsed() >= Duration::from_secs(5), "it waited for the older step first");
        assert_eq!(snapshot(&reelwright), before, "refused with every file as it was");
        let refused = install_on(&Local::new(scratch.path()), "Local", &exe).unwrap_err();
        assert!(refused.title.contains("older Reelwright"), "{refused:?}");
        assert_eq!(snapshot(&reelwright), before);
        // Once it has ended, both go ahead.
        let mut theirs = theirs;
        drop(theirs.stdin.take());
        let _ = theirs.wait();
        assert_eq!(install_on(&Local::new(scratch.path()), "Local", &exe).unwrap().sha256, hash);
        assert_eq!(removal(&run_fixed(scratch.path(), remote::WORKER_REMOVE, &format!("{}\n", install_token()))), Removal::Removed);
        assert!(!reelwright.exists());
    }
}
