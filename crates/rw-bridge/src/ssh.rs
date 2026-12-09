//! The system OpenSSH client, always with a strict host-key pin.
//!
//! Most of this file is copied from RTX Bridge 0.6.4 (`delores88/nvidialink`
//! at commit `dbc1e2ca769ef75f443ca3c72d7ff56de48e3667`,
//! `crates/sparkdev/src/transport.rs`, MIT, Ben Van Dorn / DeloresAI).
//! `PROVENANCE.md` at the repository root lists each piece and what changed.
//! Regions are marked `COPIED` (unchanged logic) or `ADAPTED`.
//!
//! What Reelwright keeps from RTX Bridge:
//! - every dial is BatchMode with `StrictHostKeyChecking=yes` against an
//!   app-owned `HostKeyAlias` pin, with no password prompt and no agent
//!   forwarding;
//! - every dial reads one generated SSH profile with `-F`, so nothing in the
//!   owner's own `~/.ssh` is read or changed by a dial;
//! - stderr is only classified, never shown or stored, and only the lines
//!   OpenSSH wrote itself count;
//! - a dial that dropped before sign-in ran nothing and may be repeated once;
//!   after sign-in nothing is ever repeated.
//!
//! What was left behind: multi-address rediscovery, prechecks, learned LAN
//! routes and the paired-relay fallback (one helper, one address for now).

mod aliases;
pub(crate) use aliases::static_alias;

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

// ---------------------------------------------------------------- COPIED --
// transport.rs lines 759-947: Phase, Failure, the marker tables, openssh_own,
// lost, classify, authenticated, before_auth. Logic unchanged; `authenticated`
// and `before_auth` are now public and `Failure::status` was dropped.

/// When a connection dropped, as far as stderr can prove it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Before authentication (the identification or key exchange, or user
    /// authentication itself): nothing ran.
    Handshake,
    /// Nothing proves the drop came before authentication, so the command
    /// may have run remotely.
    Session,
}
/// How one failed dial ended. See `classify`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The pinned host key or the login was rejected.
    Rejected,
    /// OpenSSH could not reach the address: refusal, timeout, no route or DNS.
    Unreachable,
    /// Something answered that is not a compatible SSH server.
    Mismatch,
    /// The connection broke off.
    Dropped(Phase),
    /// Anything else, including a remote command's own exit status.
    CommandFailed,
}
const AUTH_MARKERS: &[&str] = &[
    "host key verification failed",
    "remote host identification has changed",
    "permission denied",
    "bad permissions",
    "no matching host key",
];
const UNREACHABLE_MARKERS: &[&str] = &[
    "connection timed out",
    "connection refused",
    "no route to host",
    "network is unreachable",
    "could not resolve hostname",
];
/// OpenSSH's names for the identification (banner) exchange, which comes
/// before key exchange and authentication; "ssh_exchange_identification" is
/// the name before OpenSSH 8.x.
const TAG_MARKERS: &[&str] = &[
    "kex_exchange_identification",
    "ssh_exchange_identification",
    "banner exchange",
];
/// The link itself broke, in Unix and Windows wordings.
const LINK_MARKERS: &[&str] = &[
    "connection reset",
    "connection closed",
    "connection aborted",
    "broken pipe",
    "software caused connection abort",
];
/// Besides LINK_MARKERS, what OpenSSH prints when an open connection is lost.
const LOST_MARKERS: &[&str] = &[
    "closed by remote host",
    "read from remote host",
    "client_loop",
    "timeout, server",
    "corrupted mac",
    "message authentication code incorrect",
    "bad packet length",
];
fn has_any(message: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| message.contains(marker))
}
/// What OpenSSH itself wrote to stderr, without the text a device on the SSH
/// port controls before the pinned host key is checked. Measured with
/// OpenSSH 9.5 (Windows) against a loopback peer, that text reaches stderr
/// verbatim in three messages: a malformed banner in "Bad remote protocol
/// version identification: '...'", the text of the peer's disconnect message
/// after "Received disconnect from <ip> port <n>:<code>: ", and the peer's
/// algorithm list after "Their offer: " in "Unable to negotiate with ...".
/// The banner cannot hold a line break, so that one line is dropped. The
/// other two pass CR and LF through and can forge whole lines after them, so
/// the text ends where they begin; OpenSSH exits right after either one.
/// `message` is lowercased stderr. Every marker search reads only this.
pub fn openssh_own(message: &str) -> String {
    let mut own = String::new();
    for line in message.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.contains("bad remote protocol version identification") {
            continue;
        }
        if line.contains("received disconnect from") {
            break;
        }
        if line.contains("unable to negotiate with") {
            own.push_str(line.split(" their offer:").next().unwrap_or(line));
            own.push('\n');
            break;
        }
        own.push_str(line);
        own.push('\n');
    }
    own
}
fn lost(message: &str) -> bool {
    has_any(message, LINK_MARKERS)
        || has_any(message, LOST_MARKERS)
        || (message.contains("connection to ") && message.contains(" timed out"))
}
/// Classify a failed dial from its exit code, stdout and lowercased stderr.
/// Only what OpenSSH itself wrote counts (see `openssh_own`): text a device
/// on the SSH port echoes before the host-key check never decides a result.
///
/// An authentication or host-key marker is a rejection at any exit code.
/// Otherwise only OpenSSH's own failure (exit 255) can be unreachability or
/// a drop; a remote command's exit status is `CommandFailed`, whatever it
/// printed. The authentication line (see `authenticated`) or any stdout
/// proves the session phase, so text a remote command writes can never look
/// like a handshake drop. Without that proof the dial ended before
/// authentication (see `before_auth`), so a broken link there ran nothing
/// and is a handshake drop. That includes the untagged "Connection reset by
/// <ip> port <n>" and "Connection closed by <ip> port <n>", which OpenSSH
/// prints from one template in every phase: after authentication they
/// follow the authentication line, and before it (in key exchange, or a
/// reset before or after the banner on OpenSSH 9.5) they do not.
pub fn classify(code: Option<i32>, stdout: &[u8], message: &str) -> Failure {
    let message = &openssh_own(message);
    if has_any(message, AUTH_MARKERS) {
        return Failure::Rejected;
    }
    if code != Some(255) {
        return Failure::CommandFailed;
    }
    let tag = has_any(message, TAG_MARKERS);
    let unreachable = has_any(message, UNREACHABLE_MARKERS);
    if authenticated(message) || !stdout.is_empty() {
        return if lost(message) || tag || unreachable {
            Failure::Dropped(Phase::Session)
        } else {
            Failure::CommandFailed
        };
    }
    if lost(message) && !tag {
        return Failure::Dropped(Phase::Handshake);
    }
    if unreachable {
        return Failure::Unreachable;
    }
    if tag && has_any(message, LINK_MARKERS) {
        return Failure::Dropped(Phase::Handshake);
    }
    if tag || message.contains("unable to negotiate with") {
        return Failure::Mismatch;
    }
    Failure::CommandFailed
}
/// Positive evidence that OpenSSH authenticated. Every dial runs with
/// `LogLevel=VERBOSE`, at which OpenSSH writes a line starting "Authenticated
/// to <host> ... using ..." (or "... (via proxy) using ...") to stderr when
/// user authentication succeeds, before it opens the session that runs the
/// command. Only such a line that OpenSSH wrote itself counts, never the same
/// words inside a peer's banner or disconnect text. `message` is lowercased
/// stderr.
pub fn authenticated(message: &str) -> bool {
    openssh_own(message)
        .lines()
        .any(|line| line.starts_with("authenticated to "))
}
/// OpenSSH's own failure (exit 255) with no stdout and without the
/// authentication line: it ended before authentication, so no remote command
/// ran and dialing again cannot duplicate work. A remote command's own exit
/// status, any stdout, or the authentication line means the command may have
/// run.
pub fn before_auth(code: Option<i32>, stdout: &[u8], message: &str) -> bool {
    code == Some(255) && stdout.is_empty() && !authenticated(message)
}

// ---------------------------------------------------------------- COPIED --
// transport.rs lines 948-968 and 1082-1125: quiet, Finished, Ran,
// run_process. The error type is std::io's; the logic is unchanged.

/// Keep a console window from flashing up behind the app on Windows.
pub fn quiet(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = command;
}
/// A finished child: exit code (None when ended by a signal), stdout, stderr.
pub type Finished = (Option<i32>, Vec<u8>, Vec<u8>);
/// How a child ended: it exited, or it was killed at the timeout. A killed
/// child's stderr is kept only when the pipe closed within STDERR_GRACE
/// after the kill, so what is kept is complete; a grandchild such as a
/// ProxyCommand can hold the pipe open, and then it is None.
#[derive(Debug, PartialEq, Eq)]
pub enum Ran {
    Exited(Finished),
    TimedOut(Option<Vec<u8>>),
}
const STDERR_GRACE: Duration = Duration::from_millis(500);
pub fn run_process(mut command: Command, input: &[u8], timeout: Duration) -> std::io::Result<Ran> {
    quiet(&mut command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let bytes = input.to_vec();
    let writer = thread::spawn(move || stdin.write_all(&bytes));
    let reader = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.by_ref().take(8 * 1024 * 1024).read_to_end(&mut b);
        b
    });
    let (errors, error_output) = mpsc::channel();
    thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.by_ref().take(64 * 1024).read_to_end(&mut b);
        let _ = errors.send(b);
    });
    let started = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait()? {
            break status.code();
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Ran::TimedOut(error_output.recv_timeout(STDERR_GRACE).ok()));
        }
        thread::sleep(Duration::from_millis(25));
    };
    let _ = writer.join();
    Ok(Ran::Exited((
        code,
        reader.join().unwrap_or_default(),
        error_output.recv().unwrap_or_default(),
    )))
}

// --------------------------------------------------------------- ADAPTED --
// transport.rs lines 475-514 and 529-560: AliasRoute, parse_ssh_g,
// alias_lookup_command, alias_route. `parse_ssh_g` also returns the alias's
// user, port and key-file references now: Reelwright reads an alias from the
// owner's SSH configuration once, when a helper is added, and copies those
// references into its own profile. Dials never read that configuration.

/// What the target's local OpenSSH configuration says about reaching it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AliasRoute {
    /// The alias's own concrete HostName. None when `ssh -G` merely echoes
    /// the alias (no HostName is configured) or the value is not a plain host.
    pub hostname: Option<String>,
    /// OpenSSH connects to this target directly from this computer: no
    /// ProxyJump, ProxyCommand, BindAddress or BindInterface applies. False
    /// when the configuration could not be read.
    pub direct: bool,
    /// The login user OpenSSH would use.
    pub user: Option<String>,
    /// The port OpenSSH would use.
    pub port: Option<u16>,
    /// Key-file *references* (paths) the configuration names. Never opened.
    pub identity_files: Vec<String>,
}
/// Read the target's HostName, routing options, user, port and key-file
/// references from `ssh -G` output.
pub fn parse_ssh_g(output: &str, alias: &str) -> AliasRoute {
    let mut hostname = None;
    let mut routed = false;
    let mut user = None;
    let mut port = None;
    let mut identity_files = Vec::new();
    for line in output.lines() {
        let Some((key, value)) = line.trim_end_matches('\r').split_once(' ') else {
            continue;
        };
        let value = value.trim();
        match key {
            "proxyjump" | "proxycommand" | "bindaddress" | "bindinterface" => {
                routed |= !value.eq_ignore_ascii_case("none");
            }
            "hostname" => {
                hostname.get_or_insert(value);
            }
            "user" => {
                user.get_or_insert(value);
            }
            "port" => {
                port = port.or(value.parse::<u16>().ok().filter(|p| *p != 0));
            }
            "identityfile" if !value.is_empty() && identity_files.len() < 8 => {
                identity_files.push(value.to_owned());
            }
            _ => {}
        }
    }
    AliasRoute {
        // `ssh -G` always prints a hostname; without one this is not its output.
        direct: hostname.is_some() && !routed,
        hostname: hostname
            .filter(|host| {
                crate::profile::validate_plain(host).is_ok() && !host.eq_ignore_ascii_case(alias)
            })
            .map(str::to_owned),
        user: user
            .filter(|user| crate::profile::validate_user(user).is_ok())
            .map(str::to_owned),
        port,
        identity_files,
    }
}

/// Where the OpenSSH programs are. Reelwright uses the copy that ships with
/// Windows (`System32\OpenSSH`) when it exists, so a different `ssh` earlier
/// on PATH (Git's, for example) never changes which configuration is read.
#[derive(Clone, Debug)]
pub struct Tools {
    pub ssh: PathBuf,
    pub scp: PathBuf,
}
impl Tools {
    pub fn system() -> Self {
        let folder = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .map(|root| root.join("System32").join("OpenSSH"));
        let find = |name: &str| {
            folder
                .as_ref()
                .map(|folder| folder.join(format!("{name}.exe")))
                .filter(|path| path.is_file())
                .unwrap_or_else(|| PathBuf::from(name))
        };
        Self {
            ssh: find("ssh"),
            scp: find("scp"),
        }
    }
}

/// `ssh -G` only evaluates local OpenSSH configuration; it opens no network
/// connection and never touches known_hosts.
pub fn alias_lookup_command(tools: &Tools, target: &str) -> Command {
    let mut command = Command::new(&tools.ssh);
    command.arg("-G").arg(target);
    command
}
/// The target's route as the owner's local configuration describes it. A
/// failed lookup is the default (not direct, nothing known). The `-G` output
/// may describe private configuration and is never logged.
pub fn alias_route(tools: &Tools, target: &str) -> AliasRoute {
    match run_process(alias_lookup_command(tools, target), &[], Duration::from_secs(3)) {
        Ok(Ran::Exited((Some(0), out, _))) => parse_ssh_g(&String::from_utf8_lossy(&out), target),
        _ => AliasRoute::default(),
    }
}

// --------------------------------------------------------------- ADAPTED --
// transport.rs lines 515-528 (`pin_file`), 1257-1316 (`dial_command`) and
// 1323-1409 (`file_copy_command`). The option lists are the same pinned
// sets. Changes: the profile (`-F`) and the pin file are always Reelwright's
// own, so there is no "owner's known_hosts" branch; the address, user, port
// and key reference come from that generated profile; and the remote command
// is a `&'static str`, so no dial can interpolate run-time text into the
// helper's shell.

/// OpenSSH ConnectTimeout, in whole seconds, of an ordinary dial.
pub const CONNECT_TIMEOUT_SECS: u64 = 5;

/// A path as OpenSSH reads it inside quotes in an option or a profile:
/// forward slashes need no escaping on Windows. Callers refuse paths that
/// hold a quote, a percent sign or a control character before they get here.
pub fn ssh_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
pub fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// How to reach one trusted helper: the generated profile, its pin file and
/// the alias both are written for. Built by `trust::route`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub profile: PathBuf,
    pub known_hosts: PathBuf,
    pub alias: String,
}

fn pin(command: &mut Command, route: &Route) {
    command
        .arg("-o")
        .arg(format!("HostKeyAlias={}", route.alias))
        .arg("-o")
        .arg(format!("UserKnownHostsFile=\"{}\"", ssh_path(&route.known_hosts)))
        .arg("-o")
        .arg(format!("GlobalKnownHostsFile={}", null_device()))
        .args(["-o", "UpdateHostKeys=no"]);
}
const COMMON: &[&str] = &[
    "-o",
    "BatchMode=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "ConnectionAttempts=1",
    "-o",
    "ServerAliveInterval=5",
    "-o",
    "ServerAliveCountMax=2",
    "-o",
    "PasswordAuthentication=no",
    "-o",
    "KbdInteractiveAuthentication=no",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
];
/// The one pinned ssh command line. `LogLevel=VERBOSE` adds OpenSSH's
/// authentication line to the stderr that is read for classification and
/// never shown or stored. `remote` is one of the fixed commands in
/// `remote.rs`; everything that varies travels on stdin.
pub fn ssh_command(tools: &Tools, route: &Route, remote: &'static str, connect_timeout: u64) -> Command {
    let mut command = Command::new(&tools.ssh);
    command.arg("-F").arg(&route.profile).args(["-T", "-o", "LogLevel=VERBOSE"]);
    command.args(COMMON);
    command.arg("-o").arg(format!("ConnectTimeout={connect_timeout}"));
    pin(&mut command, route);
    command.arg(&route.alias).arg(remote);
    command
}
/// The pinned scp command line, without its source and destination. `-s`
/// selects the SFTP protocol, so a remote path is a path and never passes
/// through the helper's shell.
pub fn scp_command(tools: &Tools, route: &Route) -> Command {
    let mut command = Command::new(&tools.scp);
    command
        .arg("-F")
        .arg(&route.profile)
        .args(["-s", "-q", "-o", "LogLevel=ERROR", "-o", "Compression=no"]);
    command.args(COMMON);
    command.arg("-o").arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"));
    pin(&mut command, route);
    command
}

// ------------------------------------------------------------------- NEW --
// One dial with RTX Bridge's repeat rule in its simplest form: a drop that
// is proven to be before sign-in ran nothing, so it is dialed once more;
// nothing else is ever repeated.

/// A dial that did not exit 0.
#[derive(Debug)]
pub enum DialError {
    /// ssh (or scp) exited with a failure. `own` is the lowercased part of
    /// stderr OpenSSH wrote itself; `authenticated` says whether sign-in
    /// succeeded before the failure.
    Failed {
        failure: Failure,
        code: Option<i32>,
        stdout: Vec<u8>,
        own: String,
        authenticated: bool,
    },
    /// The process was killed at its timeout. `authenticated` is None when
    /// stderr was incomplete.
    TimedOut { authenticated: Option<bool> },
    /// The OpenSSH program could not be started on this computer.
    NotStarted,
}
/// A dial that exited 0.
#[derive(Debug)]
pub struct Reply {
    pub stdout: Vec<u8>,
    /// How long the whole dial took.
    pub elapsed: Duration,
    /// Whether a handshake drop was repeated to get this reply.
    pub repeated: bool,
}
const BACKOFF: Duration = Duration::from_millis(1000);

/// Run the command `make` builds, feeding `input` to its stdin.
pub fn exchange(
    make: &dyn Fn() -> Command,
    input: &[u8],
    timeout: Duration,
) -> std::result::Result<Reply, DialError> {
    exchange_with(make, input, timeout, &run_process, &thread::sleep)
}
/// Runs one ssh command with its input and time limit (the process, or a test's stand-in).
type Runner<'a> = dyn Fn(Command, &[u8], Duration) -> std::io::Result<Ran> + 'a;
pub(crate) fn exchange_with(
    make: &dyn Fn() -> Command,
    input: &[u8],
    timeout: Duration,
    run: &Runner<'_>,
    pause: &dyn Fn(Duration),
) -> std::result::Result<Reply, DialError> {
    let started = Instant::now();
    let mut repeated = false;
    loop {
        let ran = run(make(), input, timeout).map_err(|_| DialError::NotStarted)?;
        match ran {
            Ran::Exited((Some(0), stdout, _)) => {
                return Ok(Reply {
                    stdout,
                    elapsed: started.elapsed(),
                    repeated,
                });
            }
            Ran::Exited((code, stdout, stderr)) => {
                let message = String::from_utf8_lossy(&stderr).to_lowercase();
                let failure = classify(code, &stdout, &message);
                if failure == Failure::Dropped(Phase::Handshake) && !repeated {
                    repeated = true;
                    pause(BACKOFF);
                    continue;
                }
                return Err(DialError::Failed {
                    failure,
                    code,
                    authenticated: authenticated(&message) || !stdout.is_empty(),
                    stdout,
                    own: openssh_own(&message),
                });
            }
            Ran::TimedOut(stderr) => {
                return Err(DialError::TimedOut {
                    authenticated: stderr
                        .map(|bytes| authenticated(&String::from_utf8_lossy(&bytes).to_lowercase())),
                });
            }
        }
    }
}

// ------------------------------------------------------------------- NEW --
// A dial that stays open and is spoken to line by line: the install session,
// whose helper-side process holds the install guard for as long as it lives.

/// How a held-open session ended.
#[derive(Debug)]
pub struct Closed {
    pub code: Option<i32>,
    /// The first 64 KiB of stderr, when it was read to its end in time.
    pub stderr: Option<Vec<u8>>,
    /// Any byte at all arrived on stdout.
    pub stdout_seen: bool,
    /// It had to be killed.
    pub killed: bool,
}
impl Closed {
    /// The ending as a dial error, for `explain`.
    pub fn dial_error(&self) -> DialError {
        match &self.stderr {
            Some(stderr) if !self.killed => {
                let message = String::from_utf8_lossy(stderr).to_lowercase();
                let stdout: &[u8] = if self.stdout_seen { b"?" } else { &[] };
                DialError::Failed {
                    failure: classify(self.code, stdout, &message),
                    code: self.code,
                    stdout: stdout.to_vec(),
                    own: openssh_own(&message),
                    authenticated: authenticated(&message) || self.stdout_seen,
                }
            }
            Some(stderr) => DialError::TimedOut {
                authenticated: Some(authenticated(&String::from_utf8_lossy(stderr).to_lowercase()) || self.stdout_seen),
            },
            None => DialError::TimedOut { authenticated: None },
        }
    }
}

/// One process with its stdin held open, read a line at a time. stdout
/// lines are capped at 4 KiB each and at 1,000 in all; stderr is drained
/// for the whole session and its first 64 KiB kept. Dropping a session that
/// was not closed kills it.
pub struct Session {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    lines: mpsc::Receiver<String>,
    stdout_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stderr: mpsc::Receiver<(Vec<u8>, bool)>,
    reaped: bool,
}
impl Session {
    /// Start `command` and write `first` to its stdin.
    pub fn start(mut command: Command, first: &[u8]) -> std::io::Result<Self> {
        use std::io::BufRead;
        use std::sync::atomic::{AtomicBool, Ordering};
        quiet(&mut command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let (lines_to, lines) = mpsc::channel();
        let stdout_seen = std::sync::Arc::new(AtomicBool::new(false));
        let seen = stdout_seen.clone();
        thread::spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            for _ in 0..1000 {
                let mut line = Vec::new();
                match reader.by_ref().take(4096).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        seen.store(true, Ordering::Release);
                        if lines_to.send(String::from_utf8_lossy(&line).trim().to_owned()).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
        let (errors, stderr_out) = mpsc::channel();
        thread::spawn(move || {
            let mut kept = Vec::new();
            let _ = stderr.by_ref().take(64 * 1024).read_to_end(&mut kept);
            let more = std::io::copy(&mut stderr, &mut std::io::sink()).unwrap_or(1);
            let _ = errors.send((kept, more == 0));
        });
        let mut session = Self {
            stdin: child.stdin.take(),
            child,
            lines,
            stdout_seen,
            stderr: stderr_out,
            reaped: false,
        };
        session.send(first);
        Ok(session)
    }
    /// Write to the session's stdin. False when it is gone.
    pub fn send(&mut self, bytes: &[u8]) -> bool {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.write_all(bytes).and_then(|_| stdin.flush()).is_ok(),
            None => false,
        }
    }
    /// Read lines until `pick` accepts one, the session's stdout ends, or
    /// `within` passes. None for the last two.
    pub fn expect<T>(&mut self, within: Duration, pick: impl Fn(&str) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    if let Some(found) = pick(&line) {
                        return Some(found);
                    }
                }
                Err(_) => return None,
            }
        }
    }
    /// Close stdin, wait up to `within` for the process to end, and kill it
    /// if it does not.
    pub fn close(&mut self, within: Duration) -> Closed {
        use std::sync::atomic::Ordering;
        self.stdin = None;
        let started = Instant::now();
        let mut killed = false;
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if started.elapsed() < within => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    killed = true;
                    break None;
                }
            }
        };
        self.reaped = true;
        let stderr = self
            .stderr
            .recv_timeout(STDERR_GRACE)
            .ok()
            .and_then(|(kept, complete)| complete.then_some(kept));
        Closed {
            code,
            stderr,
            stdout_seen: self.stdout_seen.load(Ordering::Acquire),
            killed,
        }
    }
    /// The process id, for a test that ends it from outside.
    pub fn id(&self) -> u32 {
        self.child.id()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if !self.reaped {
            self.stdin = None;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::ffi::OsStr;

    fn arguments(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }
    fn tools() -> Tools {
        Tools {
            ssh: "ssh".into(),
            scp: "scp".into(),
        }
    }
    fn fixture() -> Route {
        Route {
            profile: PathBuf::from("C:\\State dir\\helpers\\render-box\\ssh.conf"),
            known_hosts: PathBuf::from("C:\\State dir\\helpers\\render-box\\known_hosts"),
            alias: "reelwright-render-box".into(),
        }
    }
    // ADAPTED from transport.rs `assert_pinned` (line 2840). RTX Bridge
    // forbade any UserKnownHostsFile because it used the owner's; Reelwright
    // always names its own pin file, so that option is required here.
    fn assert_pinned(command: &Command, route: &Route) {
        let args = arguments(command);
        assert_eq!(&args[0..2], ["-F", route.profile.to_str().unwrap()]);
        for required in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "PasswordAuthentication=no",
            "KbdInteractiveAuthentication=no",
            "ForwardAgent=no",
            "UpdateHostKeys=no",
            "HostKeyAlias=reelwright-render-box",
            "UserKnownHostsFile=\"C:/State dir/helpers/render-box/known_hosts\"",
        ] {
            assert!(
                args.windows(2).any(|w| w[0] == "-o" && w[1] == required),
                "{required} missing from {args:?}"
            );
        }
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        assert!(args.iter().any(|a| *a == format!("GlobalKnownHostsFile={null}")));
        for forbidden in [
            "accept-new",
            "stricthostkeychecking=no",
            "stricthostkeychecking=ask",
            "hostname=",
            "proxy",
        ] {
            assert!(
                !args.iter().any(|a| a.to_ascii_lowercase().contains(forbidden)),
                "{forbidden} present in {args:?}"
            );
        }
    }

    // ADAPTED from transport.rs `every_ssh_dial_keeps_the_strict_pin` (line 3159).
    #[test]
    fn every_ssh_dial_and_copy_keeps_the_strict_pin() {
        let route = fixture();
        let ssh = ssh_command(&tools(), &route, "ver", CONNECT_TIMEOUT_SECS);
        assert_eq!(ssh.get_program(), OsStr::new("ssh"));
        assert_pinned(&ssh, &route);
        let args = arguments(&ssh);
        assert!(args.iter().any(|a| a == "-T"));
        assert!(args.windows(2).any(|w| w == ["-o", "LogLevel=VERBOSE"]));
        assert!(args.windows(2).any(|w| w == ["-o", "ConnectTimeout=5"]));
        assert_eq!(&args[args.len() - 2..], ["reelwright-render-box", "ver"]);
        let scp = scp_command(&tools(), &route);
        assert_eq!(scp.get_program(), OsStr::new("scp"));
        assert_pinned(&scp, &route);
        let args = arguments(&scp);
        // SFTP mode, so a remote path never reaches the helper's shell; and
        // no -T, which would switch off scp's file-name checks.
        assert!(args.iter().any(|a| a == "-s") && !args.iter().any(|a| a == "-T"));
        assert_eq!(
            arguments(&alias_lookup_command(&tools(), "renderpc")),
            ["-G", "renderpc"]
        );
    }

    fn route(hostname: Option<&str>, direct: bool) -> AliasRoute {
        AliasRoute {
            hostname: hostname.map(str::to_owned),
            direct,
            ..AliasRoute::default()
        }
    }
    fn routing(output: &str, alias: &str) -> AliasRoute {
        let parsed = parse_ssh_g(output, alias);
        route(parsed.hostname.as_deref(), parsed.direct)
    }
    // COPIED from transport.rs
    // `ssh_g_parser_reads_hostname_and_detects_proxied_or_bound_routes`; only
    // the comparison goes through `routing` because the struct grew fields.
    #[test]
    fn ssh_g_parser_reads_hostname_and_detects_proxied_or_bound_routes() {
        let plain =
            "user owner\nhostname 192.0.2.186\nport 22\nproxycommand none\nhostkeyalias pin\n";
        let alias = "my-spark";
        assert_eq!(routing(plain, alias), route(Some("192.0.2.186"), true));
        assert_eq!(
            routing(&plain.replace('\n', "\r\n"), alias),
            route(Some("192.0.2.186"), true)
        );
        assert_eq!(
            routing(
                "proxyjump none\nhostname spark.local\nhostname 192.0.2.9\n",
                alias
            ),
            route(Some("spark.local"), true)
        );
        // A proxied or bound alias keeps its HostName (dialed through the
        // alias's own route) but is not direct.
        for routed in [
            "hostname 192.0.2.5\nproxyjump bastion\n",
            "proxycommand ssh -W %h:%p bastion\r\nhostname 192.0.2.5\r\n",
            "hostname 192.0.2.5\nproxyjump \n",
            "hostname 192.0.2.5\nbindaddress 198.51.100.2\n",
            "bindinterface eth1\nhostname 192.0.2.5\n",
        ] {
            assert_eq!(
                routing(routed, alias),
                route(Some("192.0.2.5"), false),
                "{routed:?}"
            );
        }
        assert_eq!(
            routing("hostname my-spark\nproxyjump bastion\n", alias),
            route(None, false)
        );
        for unusable in [
            "hostname -oProxyCommand=x\n",
            "hostname spark;id\n",
            "hostname \n",
            // No HostName configured: -G echoes the (lowercased) alias.
            "hostname my-spark\nport 22\n",
            "hostname MY-SPARK\n",
        ] {
            assert_eq!(routing(unusable, alias), route(None, true), "{unusable:?}");
        }
        // Output without a hostname line is not `ssh -G` output at all.
        for unknown in ["hostnames 192.0.2.6\nxhostname 192.0.2.6\n", ""] {
            assert_eq!(routing(unknown, alias), route(None, false), "{unknown:?}");
        }
        assert_eq!(AliasRoute::default(), route(None, false));
    }

    #[test]
    fn ssh_g_parser_reads_user_port_and_key_references() {
        let output = "user alex\nhostname 192.0.2.56\nport 2022\nidentitiesonly yes\nidentityfile C:/Users/alex/.ssh/helper_ed25519\nidentityfile ~/.ssh/id_rsa\n";
        let parsed = parse_ssh_g(output, "renderpc");
        assert_eq!(parsed.user.as_deref(), Some("alex"));
        assert_eq!(parsed.port, Some(2022));
        assert_eq!(
            parsed.identity_files,
            ["C:/Users/alex/.ssh/helper_ed25519", "~/.ssh/id_rsa"]
        );
        // A user that is not a plain identifier is not offered.
        assert_eq!(parse_ssh_g("hostname h\nuser a;b\n", "x").user, None);
        assert_eq!(parse_ssh_g("hostname h\nport 0\n", "x").port, None);
    }

    fn auth_line(host: &str) -> String {
        format!("Authenticated to {host} ([{host}]:22) using \"publickey\".\r\n")
    }

    // COPIED from transport.rs
    // `classify_reads_drops_and_unreachability_only_from_openssh_itself`,
    // without the `Failure::status` assertions (that method was not carried
    // over).
    #[test]
    fn classify_reads_drops_and_unreachability_only_from_openssh_itself() {
        use Failure::{CommandFailed, Dropped, Mismatch, Rejected, Unreachable};
        use Phase::{Handshake, Session};
        let auth = auth_line("192.0.2.5");
        let classified = |code: Option<i32>, stdout: &[u8], stderr: &str| {
            classify(code, stdout, &stderr.to_lowercase())
        };
        let codes = [Some(255), Some(1), Some(127), None];
        // A rejection at every exit code, even after the authentication line.
        for rejection in [
            "Host key verification failed.\r\n",
            "owner@192.0.2.5: Permission denied (publickey).\r\n",
            "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\r\n",
            "Bad permissions. Try removing permissions for user: OWNER\r\n",
            "Unable to negotiate with 192.0.2.5 port 22: no matching host key type found.\r\n",
        ] {
            for code in codes {
                assert_eq!(
                    classified(code, b"", rejection),
                    Rejected,
                    "{code:?} {rejection}"
                );
                let late = format!("{auth}{rejection}");
                assert_eq!(classified(code, b"{", &late), Rejected, "{code:?} {late}");
            }
        }
        // A remote command's own exit status is never unreachability or a
        // drop, whatever it printed: the worker or a job can write these
        // words themselves (RTX Bridge names sparkdev-link and its controller).
        for code in [Some(1), Some(127), Some(70), None] {
            for remote in [
                "ssh: connect to host 192.0.2.5 port 22: Connection refused\r\n",
                "BrokenPipeError: [Errno 32] Broken pipe\r\n",
                "kex_exchange_identification: read: Connection reset by peer\r\n",
                "Connection reset by 192.0.2.5 port 22\r\n",
                "Connection to 192.0.2.5 closed by remote host.\r\n",
                "Could not resolve hostname spark.local\r\n",
                "",
            ] {
                assert_eq!(
                    classified(code, b"", remote),
                    CommandFailed,
                    "{code:?} {remote}"
                );
            }
        }
        // Unix and Windows wordings of a broken link, untagged. OpenSSH prints
        // "Connection reset by" and "Connection closed by" from one template
        // in every phase, so only the authentication line or stdout tells
        // the phases apart: without either the dial ended before
        // authentication and ran nothing, after either it may have run.
        let broken = [
            "Read from remote host 192.0.2.5: Connection timed out\r\n",
            "Read from remote host 192.0.2.5: Connection reset by peer\r\n",
            "Connection reset by 192.0.2.5 port 22\r\n",
            "Connection closed by 192.0.2.5 port 22\r\n",
            "Connection closed by UNKNOWN port 65535\r\n",
            "client_loop: send disconnect: Connection reset\r\n",
            "client_loop: send disconnect: Broken pipe\r\n",
            "Connection to 192.0.2.5 closed by remote host.\r\n",
            "Timeout, server 192.0.2.5 not responding.\r\n",
            "Connection to 192.0.2.5 port 22 timed out\r\n",
            "ssh_dispatch_run_fatal: Connection to 192.0.2.5 port 22 timed out\r\n",
            "Corrupted MAC on input.\r\nssh_dispatch_run_fatal: Connection to 192.0.2.5 port 22: message authentication code incorrect\r\n",
            "ssh_dispatch_run_fatal: Connection to 192.0.2.5 port 22: Bad packet length 1349676916.\r\n",
            "Write failed: Software caused connection abort\r\n",
        ];
        let auth_lines = [
            auth.clone(),
            "Authenticated to 192.0.2.5 (via proxy) using \"publickey\".\r\n".to_owned(),
        ];
        for stderr in broken {
            assert_eq!(
                classified(Some(255), b"", stderr),
                Dropped(Handshake),
                "{stderr}"
            );
            assert!(
                before_auth(Some(255), b"", &stderr.to_lowercase()),
                "{stderr}"
            );
            for prefix in &auth_lines {
                let message = format!("{prefix}{stderr}");
                assert_eq!(
                    classified(Some(255), b"", &message),
                    Dropped(Session),
                    "{message}"
                );
            }
            assert_eq!(
                classified(Some(255), b"{", stderr),
                Dropped(Session),
                "stdout {stderr}"
            );
        }
        // OpenSSH's own failure (exit 255) without the authentication line.
        for (stderr, expected) in [
            // Tagged with the identification exchange: before authentication.
            (
                "kex_exchange_identification: read: Connection reset by peer\r\nConnection reset by 192.0.2.5 port 22\r\n",
                Dropped(Handshake),
            ),
            // OpenSSH 9.5 (Windows) leaves out "by peer".
            (
                "kex_exchange_identification: read: Connection reset\r\n",
                Dropped(Handshake),
            ),
            (
                "kex_exchange_identification: Connection closed by remote host\r\nConnection closed by 192.0.2.5 port 22\r\n",
                Dropped(Handshake),
            ),
            (
                "ssh_exchange_identification: Connection closed by remote host\r\n",
                Dropped(Handshake),
            ),
            (
                "kex_exchange_identification: read: Software caused connection abort\r\n",
                Dropped(Handshake),
            ),
            (
                "banner exchange: Connection to 192.0.2.5 port 22: Broken pipe\r\n",
                Dropped(Handshake),
            ),
            // Nothing answered in time, or a ProxyCommand could not connect.
            (
                "Connection timed out during banner exchange\r\nbanner exchange: Connection to 192.0.2.5 port 22 timed out\r\n",
                Unreachable,
            ),
            (
                "nc: connect to 192.0.2.5 port 22 (tcp) failed: Connection refused\r\nkex_exchange_identification: Connection closed by remote host\r\nConnection closed by UNKNOWN port 65535\r\n",
                Unreachable,
            ),
            (
                "ssh: connect to host 192.0.2.5 port 22: Connection refused\r\n",
                Unreachable,
            ),
            (
                "ssh: connect to host 192.0.2.5 port 22: Connection timed out\r\n",
                Unreachable,
            ),
            (
                "ssh: connect to host 192.0.2.5 port 22: Network is unreachable\r\n",
                Unreachable,
            ),
            (
                "ssh: connect to host 192.0.2.5 port 22: No route to host\r\n",
                Unreachable,
            ),
            (
                "ssh: Could not resolve hostname spark.local: No such host is known. \r\n",
                Unreachable,
            ),
            // Something other than a compatible SSH server answered.
            (
                "Unable to negotiate with 192.0.2.5 port 22: no matching key exchange method found. Their offer: diffie-hellman-group1-sha1\r\n",
                Mismatch,
            ),
            (
                "banner exchange: Connection to 192.0.2.5 port 22: invalid format\r\n",
                Mismatch,
            ),
            (
                "kex_exchange_identification: banner line contains invalid characters\r\n",
                Mismatch,
            ),
            // No evidence of either.
            ("", CommandFailed),
            (
                "Received disconnect from 192.0.2.5 port 22:2: Too many authentication failures\r\nDisconnected from 192.0.2.5 port 22\r\n",
                CommandFailed,
            ),
        ] {
            assert_eq!(classified(Some(255), b"", stderr), expected, "{stderr}");
        }
        // The authentication line or any stdout proves the session phase:
        // text written by the remote never reads as a handshake drop or as
        // unreachability.
        let proxied = "Authenticated to 192.0.2.5 (via proxy) using \"publickey\".\r\n";
        for (stderr, expected) in [
            (
                "kex_exchange_identification: read: Connection reset\r\n",
                Dropped(Session),
            ),
            (
                "Connection reset by 192.0.2.5 port 22\r\n",
                Dropped(Session),
            ),
            (
                "Connection closed by 192.0.2.5 port 22\r\n",
                Dropped(Session),
            ),
            (
                "ssh: connect to host 192.0.2.5 port 22: Connection refused\r\n",
                Dropped(Session),
            ),
            (
                "banner exchange: Connection to 192.0.2.5 port 22: invalid format\r\n",
                Dropped(Session),
            ),
            (
                "Unable to negotiate with 192.0.2.5 port 22: no matching cipher found\r\n",
                CommandFailed,
            ),
            ("bash: python3: command not found\r\n", CommandFailed),
            ("", CommandFailed),
        ] {
            for prefix in [auth.as_str(), proxied] {
                let message = format!("{prefix}{stderr}");
                assert_eq!(classified(Some(255), b"", &message), expected, "{message}");
            }
            assert_eq!(
                classified(Some(255), b"{", stderr),
                expected,
                "stdout {stderr}"
            );
        }
        // Before the host-key check a device on the SSH port controls some
        // of stderr: a malformed banner, the text of a disconnect message and
        // its algorithm list. These were captured from OpenSSH 9.5 (Windows)
        // against a loopback peer; the disconnect text keeps CR and LF, so
        // it can forge whole lines. None of it decides the result: a dial
        // that never authenticated never reads as one that may have run.
        let echoes = [
            (
                "Bad remote protocol version identification: 'SSH-2.0x authenticated to x connection reset'\r\nbanner exchange: Connection to 127.0.0.1 port 55420: invalid format\r\n",
                Mismatch,
            ),
            (
                "Received disconnect from 127.0.0.1 port 55422:2: x authenticated to x connection reset\r\nDisconnected from 127.0.0.1 port 55422\r\n",
                CommandFailed,
            ),
            (
                "Received disconnect from 127.0.0.1 port 63404:2: x\r\nAuthenticated to 192.0.2.5 ([192.0.2.5]:22) using \"publickey\".\r\nConnection reset by 192.0.2.5 port 22\r\nDisconnected from 127.0.0.1 port 63404\r\n",
                CommandFailed,
            ),
            (
                "Received disconnect from 127.0.0.1 port 55451:2: Permission denied (publickey). remote host identification has changed\r\nDisconnected from 127.0.0.1 port 55451\r\n",
                CommandFailed,
            ),
            (
                "Unable to negotiate with 192.0.2.5 port 22: no matching key exchange method found. Their offer: x\r\nAuthenticated to 192.0.2.5 ([192.0.2.5]:22) using \"publickey\".\r\nConnection reset by 192.0.2.5 port 22\r\n",
                Mismatch,
            ),
            (
                "Unable to negotiate with 192.0.2.5 port 22: no matching key exchange method found. Their offer: host key verification failed, connection reset\r\n",
                Mismatch,
            ),
        ];
        for (stderr, expected) in echoes {
            assert_eq!(classified(Some(255), b"", stderr), expected, "{stderr}");
            assert!(
                before_auth(Some(255), b"", &stderr.to_lowercase()),
                "{stderr}"
            );
        }
        // OpenSSH's own part of a failed negotiation still counts.
        assert_eq!(
            classified(
                Some(255),
                b"",
                "Unable to negotiate with 192.0.2.5 port 22: no matching host key type found. Their offer: ssh-dss\r\n"
            ),
            Rejected
        );
        // The authentication line counts only at the start of a line.
        assert!(before_auth(
            Some(255),
            b"",
            "kex_exchange_identification: x authenticated to 192.0.2.5\r\n"
        ));
        assert_eq!(
            openssh_own(
                "a\r\nbad remote protocol version identification: 'x'\r\nb\r\nreceived disconnect from x\r\nc\r\n"
            ),
            "a\nb\n"
        );
        // Only OpenSSH's own failure with no stdout and no authentication
        // line ended before authentication.
        assert!(before_auth(Some(255), b"", ""));
        assert!(before_auth(
            Some(255),
            b"",
            "connection reset by 192.0.2.5 port 22"
        ));
        assert!(!before_auth(Some(1), b"", ""));
        assert!(!before_auth(None, b"", ""));
        assert!(!before_auth(Some(255), b"{", ""));
        assert!(!before_auth(Some(255), b"", &auth.to_lowercase()));
        assert!(!before_auth(Some(255), b"", &proxied.to_lowercase()));
    }

    fn scripted(results: Vec<std::io::Result<Ran>>) -> (RefCell<Vec<std::io::Result<Ran>>>, Cell<u32>) {
        let mut results = results;
        results.reverse();
        (RefCell::new(results), Cell::new(0))
    }
    fn failed(stderr: &str) -> std::io::Result<Ran> {
        Ok(Ran::Exited((Some(255), Vec::new(), stderr.as_bytes().to_vec())))
    }

    #[test]
    fn only_a_drop_before_sign_in_is_dialed_again_and_only_once() {
        let make = || Command::new("ssh");
        let dial = |results: Vec<std::io::Result<Ran>>| {
            let (queue, dials) = scripted(results);
            let pauses = Cell::new(0);
            let outcome = exchange_with(
                &make,
                b"",
                Duration::from_secs(1),
                &|_, _, _| {
                    dials.set(dials.get() + 1);
                    queue.borrow_mut().pop().expect("an unexpected extra dial")
                },
                &|_| pauses.set(pauses.get() + 1),
            );
            (outcome, dials.get(), pauses.get())
        };
        let reset = "Connection reset by 192.0.2.5 port 22\r\n";
        // A handshake drop, then success: one repeat after one pause.
        let (outcome, dials, pauses) = dial(vec![
            failed(reset),
            Ok(Ran::Exited((Some(0), b"ok".to_vec(), Vec::new()))),
        ]);
        let reply = outcome.unwrap();
        assert_eq!((reply.stdout.as_slice(), reply.repeated, dials, pauses), (&b"ok"[..], true, 2, 1));
        // Two handshake drops: the link is bad, and that is the answer.
        let (outcome, dials, _) = dial(vec![failed(reset), failed(reset)]);
        assert!(matches!(
            outcome,
            Err(DialError::Failed { failure: Failure::Dropped(Phase::Handshake), authenticated: false, .. })
        ));
        assert_eq!(dials, 2);
        // A drop after sign-in may have run the command: never repeated.
        let (outcome, dials, pauses) = dial(vec![failed(&format!("{}{reset}", auth_line("192.0.2.5")))]);
        assert!(matches!(
            outcome,
            Err(DialError::Failed { failure: Failure::Dropped(Phase::Session), authenticated: true, .. })
        ));
        assert_eq!((dials, pauses), (1, 0));
        // Rejections, unreachability, command failures and timeouts: one dial.
        for (result, expected) in [
            (failed("Host key verification failed.\r\n"), Failure::Rejected),
            (
                failed("ssh: connect to host 192.0.2.5 port 22: Connection refused\r\n"),
                Failure::Unreachable,
            ),
            (
                Ok(Ran::Exited((Some(1), Vec::new(), b"'x' is not recognized".to_vec()))),
                Failure::CommandFailed,
            ),
        ] {
            let (outcome, dials, pauses) = dial(vec![result]);
            match outcome {
                Err(DialError::Failed { failure, .. }) => assert_eq!(failure, expected),
                other => panic!("{other:?}"),
            }
            assert_eq!((dials, pauses), (1, 0));
        }
        let (outcome, dials, _) = dial(vec![Ok(Ran::TimedOut(Some(
            auth_line("192.0.2.5").into_bytes(),
        )))]);
        assert!(matches!(outcome, Err(DialError::TimedOut { authenticated: Some(true) })));
        assert_eq!(dials, 1);
        let (outcome, _, _) = dial(vec![Ok(Ran::TimedOut(None))]);
        assert!(matches!(outcome, Err(DialError::TimedOut { authenticated: None })));
        let (outcome, _, _) = dial(vec![Err(std::io::Error::other("no ssh"))]);
        assert!(matches!(outcome, Err(DialError::NotStarted)));
    }
}
