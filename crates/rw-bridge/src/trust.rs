//! First-time trust for a helper.
//!
//! Adapted from RTX Bridge 0.6.4 (`delores88/nvidialink` at `dbc1e2c`,
//! `crates/sparkdev/src/enroll.rs`, MIT). PROVENANCE.md lists each piece.
//!
//! The flow, as in RTX Bridge:
//! 1. **Observe.** A dial with every sign-in method switched off, no SSH
//!    configuration read and no session requested (`-N`): even a server that
//!    lets anyone in is asked to run nothing. OpenSSH writes the public host
//!    key it is shown into a throwaway file that belongs to this one attempt.
//!    The dial normally ends in the expected sign-in refusal, and is cut off
//!    after six seconds if it does not. With no key and a timeout the dial
//!    is repeated once in a fresh throwaway file. This is a preview, and
//!    no credential is offered.
//! 2. **Show.** The SHA-256 fingerprint of that key, in OpenSSH's format, for
//!    the owner to compare with the one read on the helper itself.
//! 3. **Confirm, enforced here.** Trusting takes the fingerprint the owner
//!    confirmed. The helper is observed again; a different key, or no
//!    confirmation, saves nothing and no sign-in is attempted.
//! 4. **Pin.** The key goes into the helper's own pin file under Reelwright's
//!    state folder, next to a generated SSH profile that names that file, an
//!    alias of Reelwright's own, strict checking and key-only sign-in.
//!
//! Nothing in the owner's `~/.ssh` is changed, and no private key is read:
//! the profile holds the key file's path, which OpenSSH opens by itself.
//!
//! What Reelwright does not carry over: RTX Bridge makes a key per device and
//! authorizes it with a one-time password sign-in. Reelwright's brief is to
//! reference a key the owner already has, so there is no key generation, no
//! password and no askpass here.

use crate::{
    error::{BridgeError, ErrorKind, Result},
    profile::{self, HelperProfile, atomic_bytes},
    ssh::{Ran, Route, Tools, null_device, run_process, ssh_path},
};
use base64::{Engine, engine::general_purpose::STANDARD, engine::general_purpose::STANDARD_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Two attempts at most, keeping the twelve-second observation budget.
const OBSERVE_ATTEMPT: Duration = Duration::from_secs(6);

// ---------------------------------------------------------------- COPIED --
// enroll.rs lines 57-79 (`resolve`); the messages are Reelwright's.

/// The helper's IPv4 address. OpenSSH on Windows can fail to resolve a bare
/// computer name it would find over IPv4, so names are resolved here.
pub fn resolve(host: &str, port: u16) -> Result<Ipv4Addr> {
    profile::validate_address(host)?;
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| {
            found.find_map(|address| match address {
                SocketAddr::V4(v4) => Some(*v4.ip()),
                SocketAddr::V6(_) => None,
            })
        })
        .ok_or_else(|| {
            BridgeError::new(
                ErrorKind::Unreachable,
                format!("Couldn't find {host} on this network"),
                "No computer with that name answered a name lookup.",
                "Check that it is on, or enter its address instead (for example 192.168.1.20).",
            )
        })
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 117-137 (`device_dir`): a helper's folder must be a real
// directory, never a link that could send the pin somewhere else.

/// The folder that holds every helper's own folder.
pub fn helpers_dir(root: &Path) -> Result<PathBuf> {
    plain_dir(&root.join("helpers"))
}
/// One helper's folder: its pin file and its generated SSH profile.
pub fn helper_dir(root: &Path, id: &str) -> Result<PathBuf> {
    profile::validate_id(id)?;
    plain_dir(&helpers_dir(root)?.join(id))
}
fn plain_dir(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(dir.to_path_buf()),
        _ => Err(BridgeError::local(
            "A helper's settings folder is not a plain folder, so nothing was changed.",
        )),
    }
}

// ---------------------------------------------------------------- COPIED --
// enroll.rs lines 186-214: IdentityProbeFile and scanned_ed25519, unchanged.

/// A probe records an untrusted public key only for this attempt. It never
/// reads or changes the owner's known_hosts, and cleanup runs on every outcome.
struct IdentityProbeFile(PathBuf);

impl IdentityProbeFile {
    fn new(dir: &Path) -> Result<Self> {
        let path = dir.join(format!("identity-{}-known_hosts", uuid::Uuid::new_v4().simple()));
        fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        Ok(Self(path))
    }
}

impl Drop for IdentityProbeFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn scanned_ed25519(text: &str) -> Option<String> {
    for line in text.lines().filter(|line| !line.trim_start().starts_with('#')) {
        let mut parts = line.split_whitespace();
        if let (Some(_), Some("ssh-ed25519"), Some(blob)) = (parts.next(), parts.next(), parts.next()) {
            if STANDARD.decode(blob).is_ok_and(|bytes| !bytes.is_empty()) {
                return Some(blob.to_string());
            }
        }
    }
    None
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 216-229 (`identity_command`). Same options. The program is
// the Windows-supplied ssh, and the throwaway login name is Reelwright's.
fn identity_command(tools: &Tools, host: &str, port: u16, known: &Path) -> Command {
    let null = null_device();
    let mut command = Command::new(&tools.ssh);
    command
        .args(["-F", null, "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new", "-o"])
        .arg(format!("UserKnownHostsFile=\"{}\"", ssh_path(known)))
        .args([
            "-o",
            &format!("GlobalKnownHostsFile={null}"),
            "-o",
            "HostKeyAlgorithms=ssh-ed25519",
            "-o",
            "PreferredAuthentications=none",
            "-o",
            "PubkeyAuthentication=no",
            "-o",
            "ConnectTimeout=5",
            "-o",
            "RequestTTY=no",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ClearAllForwardings=yes",
            // No session and no command: nothing is asked to run remotely,
            // even where a server accepts a sign-in with no credential.
            "-N",
            "-l",
            "reelwright-identity-check",
            "-p",
        ])
        .arg(port.to_string())
        .arg(host);
    command
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 231-247 (`identity_error`): the same three bounded causes,
// as Reelwright's error cards. stderr is only searched, never shown.
const LOCAL_TIMEOUT: &str = "Reading the identity timed out on this computer.";

fn timeout_detail(outcome: &std::io::Result<Ran>) -> Option<&'static str> {
    match outcome {
        Ok(Ran::TimedOut(_)) => Some(LOCAL_TIMEOUT),
        Ok(Ran::Exited((Some(255), _, stderr))) => {
            // Only the connection messages count, not a banner from the peer.
            let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
            stderr.lines().any(|line| {
                (line.starts_with("ssh: connect to host ") && line.ends_with(": connection timed out"))
                    || line == "connection timed out during banner exchange"
                    || (line.starts_with("banner exchange: connection to ") && line.ends_with(" timed out"))
                    || (line.starts_with("connection to ") && line.ends_with(" timed out"))
            }).then_some("The connection to the helper timed out before it showed its identity.")
        }
        _ => None,
    }
}

fn identity_error(host: &str, outcome: &std::io::Result<Ran>) -> BridgeError {
    let unreachable = |detail: &str| {
        BridgeError::new(
            ErrorKind::Unreachable,
            format!("Couldn't read the identity of {host}"),
            detail,
            "Check that the helper is on and awake, and that OpenSSH Server is turned on in its Windows Settings under Optional features.",
        )
    };
    match outcome {
        Err(_) => BridgeError::new(
            ErrorKind::Local,
            "OpenSSH isn't available on this computer",
            "Reelwright uses the OpenSSH client that comes with Windows, and it couldn't be started.",
            "Turn on \"OpenSSH Client\" in Windows Settings under Optional features, then try again.",
        ),
        Ok(Ran::TimedOut(_)) => unreachable(LOCAL_TIMEOUT),
        Ok(Ran::Exited((_, _, stderr))) => {
            let error = String::from_utf8_lossy(stderr).to_ascii_lowercase();
            if let Some(detail) = timeout_detail(outcome) {
                unreachable(detail)
            } else if error.contains("connection refused") {
                unreachable("The connection was refused, so nothing there is accepting SSH connections.")
            } else {
                BridgeError::new(
                    ErrorKind::NotSsh,
                    format!("Couldn't read the identity of {host}"),
                    "It answered, but showed no ed25519 identity key, the kind every Windows OpenSSH server has.",
                    "Check the address. If this is the right computer, restart its OpenSSH Server service and try again.",
                )
            }
        }
    }
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 249-261 (`keyscan_with`), with a second fresh probe after a timeout.
fn observe_with(
    tools: &Tools,
    dir: &Path,
    host: &str,
    port: u16,
    mut run: impl FnMut(Command) -> std::io::Result<Ran>,
) -> Result<String> {
    let mut retried = false;
    loop {
        let known = IdentityProbeFile::new(dir)?;
        let outcome = run(identity_command(tools, host, port, &known.0));
        let text = fs::read_to_string(&known.0).unwrap_or_default();
        if let Some(key) = scanned_ed25519(&text) {
            return Ok(key);
        }
        if retried || timeout_detail(&outcome).is_none() {
            return Err(identity_error(host, &outcome));
        }
        retried = true;
    }
}

/// The ed25519 host key `host` presents right now, before trusting it or
/// signing in. The throwaway file lives in the helpers folder and is gone
/// when this returns.
pub fn observe(tools: &Tools, root: &Path, host: &str, port: u16) -> Result<String> {
    profile::validate_address(host)?;
    let dir = helpers_dir(root)?;
    observe_with(tools, &dir, host, port, |command| run_process(command, &[], OBSERVE_ATTEMPT))
}

// ---------------------------------------------------------------- COPIED --
// enroll.rs lines 280-285 (`fingerprint`).
pub fn fingerprint(blob: &str) -> Result<String> {
    let bytes = STANDARD
        .decode(blob)
        .map_err(|_| BridgeError::local("The helper presented an unreadable identity."))?;
    Ok(format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&bytes))))
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 295-302 (`with_confirmed_host`) and the check in `trust`
// (lines 502-508): the action runs only when the key just observed is the
// one the owner confirmed.
pub fn with_confirmed_host<T>(
    blob: &str,
    confirmed: &str,
    action: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let observed = fingerprint(blob)?;
    if confirmed.is_empty() || observed != confirmed {
        return Err(BridgeError::new(
            ErrorKind::HostKeyChanged,
            "The helper's identity doesn't match what you confirmed",
            "The fingerprint this computer presents now is not the one you checked, so nothing was saved and no sign-in was attempted.",
            "Check that you're adding the right computer, then read and compare its fingerprint again.",
        ));
    }
    action(&observed)
}

// --------------------------------------------------------------- ADAPTED --
// enroll.rs lines 304-322 (`profile_text`, `write_profile`). The same pinned,
// key-only, never-prompting profile. Changes: the alias is Reelwright's; the
// key is the owner's own, by reference, and the line is left out when the
// owner named none (OpenSSH then uses the account's default key files).
pub fn profile_text(helper: &HelperProfile, known: &Path) -> String {
    let null = null_device();
    let identity = helper
        .identity_file
        .as_ref()
        .map(|key| format!("    IdentityFile \"{}\"\n", ssh_path(key)))
        .unwrap_or_default();
    format!(
        "# Written by Reelwright. Changes here are overwritten.\nHost {alias}\n    HostName {host}\n    User {user}\n    Port {port}\n{identity}    IdentitiesOnly yes\n    BatchMode yes\n    PreferredAuthentications publickey\n    PasswordAuthentication no\n    KbdInteractiveAuthentication no\n    HostKeyAlias {alias}\n    HostKeyAlgorithms ssh-ed25519\n    UserKnownHostsFile \"{known}\"\n    GlobalKnownHostsFile {null}\n    StrictHostKeyChecking yes\n    UpdateHostKeys no\n    ForwardAgent no\n    ConnectTimeout 5\n    ServerAliveInterval 15\n    ServerAliveCountMax 3\n",
        alias = helper.host_key_alias(),
        host = helper.lan_address,
        user = helper.user,
        port = helper.port,
        known = ssh_path(known),
    )
}

/// Create a new helper's folder for one attempt to add it. `create_dir`
/// fails when the name exists, so a folder this returns was made by this
/// call and holds nothing of anyone else's. None means the id is taken.
pub fn stage_helper_dir(root: &Path, id: &str) -> Result<Option<PathBuf>> {
    profile::validate_id(id)?;
    let dir = helpers_dir(root)?.join(id);
    match fs::create_dir(&dir) {
        Ok(()) => Ok(Some(dir)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Where a helper's pin and profile live.
pub fn route(root: &Path, helper: &HelperProfile) -> Result<Route> {
    let dir = helper_dir(root, &helper.id)?;
    Ok(Route {
        profile: dir.join("ssh.conf"),
        known_hosts: dir.join("known_hosts"),
        alias: helper.host_key_alias(),
    })
}
/// Write the generated profile from the saved helper. Called when a helper
/// is trusted and whenever its saved settings change.
pub fn write_profile(root: &Path, helper: &HelperProfile) -> Result<Route> {
    profile::validate(helper)?;
    let route = route(root, helper)?;
    let known = ssh_path(&route.known_hosts);
    if known.contains(['"', '%']) {
        return Err(BridgeError::local(
            "Reelwright's settings folder has a quote or percent sign in its path, which OpenSSH can't be given.",
        ));
    }
    atomic_bytes(&route.profile, profile_text(helper, &route.known_hosts).as_bytes())?;
    Ok(route)
}
/// Pin `blob` as the helper's one host key.
pub fn write_pin(root: &Path, helper: &HelperProfile, blob: &str) -> Result<()> {
    fingerprint(blob)?;
    let route = route(root, helper)?;
    atomic_bytes(
        &route.known_hosts,
        format!("{} ssh-ed25519 {blob}\n", helper.host_key_alias()).as_bytes(),
    )
}
/// Forget a helper: its pin, its profile and its folder. Only Windows'
/// "not found" means the folder is already gone; a folder that can't be
/// examined (access denied, or another error) is an error, so the removal
/// stays unfinished and is retried, never counted as done.
pub fn forget(root: &Path, id: &str) -> Result<()> {
    profile::validate_id(id)?;
    let dir = root.join("helpers").join(id);
    match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            fs::remove_dir_all(&dir)?;
            Ok(())
        }
        Ok(_) => Err(BridgeError::local(
            "A helper's settings folder is not a plain folder, so nothing was changed.",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIK1qY7sQ/4ABeSXU6Xmg1OkFsb1Y5x2Il2OeNwIuFn5r";
    fn tools() -> Tools {
        Tools {
            ssh: "ssh".into(),
            scp: "scp".into(),
        }
    }

    // COPIED from enroll.rs `fingerprints_match_openssh`.
    #[test]
    fn fingerprints_match_openssh() {
        // Windows OpenSSH `ssh-keygen -lf` on this public key prints exactly this.
        assert_eq!(fingerprint(BLOB).unwrap(), "SHA256:Mp/+7chdCKA18z2Nkc1AbQBK9Y0YoxlDfw9ZkdI/cfo");
        assert!(fingerprint("not base64!").is_err());
        // Measured against RenderPC on 2026-11-24: ssh-keygen, ssh-keyscan and
        // the pin RTX Bridge holds all print this for this key.
        assert_eq!(
            fingerprint("AAAAC3NzaC1lZDI1NTE5AAAAILgCCKgMb5HEZq30EmaKf9/xOiq2c7cGn0OzA8UBYBKW").unwrap(),
            "SHA256:NTTg8qAmoxteZFmOTvzQI/5VRFjX9hLaqqVvMQ+Ctvg"
        );
    }

    // COPIED from enroll.rs `known_hosts_lines_return_only_a_nonempty_ed25519_blob`.
    #[test]
    fn known_hosts_lines_return_only_a_nonempty_ed25519_blob() {
        for host in ["192.168.1.170", "[192.168.1.170]:2222", "|1|hashed|hostname"] {
            let text = format!("# comment\r\n\r\n{host} ssh-ed25519 {BLOB}\r\n");
            assert_eq!(scanned_ed25519(&text).as_deref(), Some(BLOB));
        }
        for bad in ["", "# no key", "  # ssh-ed25519 AAAA", "host ssh-rsa AAAA", "host ssh-ed25519 not-base64!", "host ssh-ed25519", "@cert-authority host ssh-ed25519 AAAA"] {
            assert!(scanned_ed25519(bad).is_none(), "{bad}");
        }
        assert_eq!(scanned_ed25519(&format!("bad ssh-ed25519 !\nhost ssh-rsa AAAA\nhost ssh-ed25519 {BLOB} comment")).as_deref(), Some(BLOB));
    }

    // ADAPTED from enroll.rs
    // `identity_probe_is_config_free_noninteractive_and_quotes_the_temp_path`.
    #[test]
    fn identity_probe_is_config_free_noninteractive_and_quotes_the_temp_path() {
        let command = identity_command(&tools(), "192.168.1.170", 2222, Path::new(r"C:\State with spaces\helpers\identity-known_hosts"));
        assert_eq!(command.get_program(), "ssh");
        let args: Vec<_> = command.get_args().map(|x| x.to_string_lossy().into_owned()).collect();
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        assert_eq!(args[0..2], ["-F", null]);
        for option in ["BatchMode=yes", "StrictHostKeyChecking=accept-new", "UserKnownHostsFile=\"C:/State with spaces/helpers/identity-known_hosts\"", "HostKeyAlgorithms=ssh-ed25519", "PreferredAuthentications=none", "PubkeyAuthentication=no", "ConnectTimeout=5"] {
            assert!(args.windows(2).any(|pair| pair[0] == "-o" && pair[1] == option), "{option}");
        }
        assert!(args.windows(2).any(|pair| pair[0] == "-o" && pair[1] == format!("GlobalKnownHostsFile={null}")));
        // No session, and no remote command after the host: the dial ends with the address.
        assert_eq!(&args[args.len() - 6..], ["-N", "-l", "reelwright-identity-check", "-p", "2222", "192.168.1.170"]);
        assert!(!args.iter().any(|a| a == "exit"));
        // No key file is ever named on an identity probe.
        assert!(!args.iter().any(|a| a == "-i" || a.to_ascii_lowercase().contains("identityfile")));
    }

    fn probe_path(command: &Command) -> PathBuf {
        command.get_args().find_map(|arg| {
            let arg = arg.to_str()?;
            arg.strip_prefix("UserKnownHostsFile=\"")?.strip_suffix('"').map(PathBuf::from)
        }).unwrap()
    }

    // COPIED from enroll.rs
    // `refused_identity_probe_still_reads_the_key_and_always_removes_its_file`.
    #[test]
    fn refused_identity_probe_still_reads_the_key_and_always_removes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let sentinel = dir.path().join("known_hosts");
        fs::write(&sentinel, "existing pin must stay untouched").unwrap();
        let mut paths = Vec::new();
        for _ in 0..2 {
            let found = observe_with(&tools(), dir.path(), "192.168.1.170", 22, |command| {
                let path = probe_path(&command);
                assert!(path.exists());
                assert_eq!(fs::read(&path).unwrap(), b"");
                fs::write(&path, format!("192.168.1.170 ssh-ed25519 {BLOB}\n")).unwrap();
                paths.push(path);
                Ok(Ran::Exited((Some(255), Vec::new(), b"Permission denied (publickey).".to_vec())))
            }).unwrap();
            assert_eq!(found, BLOB);
            assert!(!paths.last().unwrap().exists());
        }
        assert_ne!(paths[0], paths[1]);
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "existing pin must stay untouched");
    }

    // ADAPTED from enroll.rs
    // `failed_identity_probes_remove_their_files_and_report_bounded_causes`.
    #[test]
    fn failed_identity_probes_remove_their_files_and_report_bounded_causes() {
        let dir = tempfile::tempdir().unwrap();
        let outcomes: [(std::io::Result<Ran>, &str, ErrorKind); 5] = [
            (Ok(Ran::TimedOut(None)), "timed out on this computer", ErrorKind::Unreachable),
            (Ok(Ran::Exited((Some(255), Vec::new(), b"connect: Connection refused\nprivate detail".to_vec()))), "refused", ErrorKind::Unreachable),
            (Ok(Ran::Exited((Some(255), Vec::new(), b"ssh: connect to host 192.168.1.170 port 22: Connection timed out\nprivate detail".to_vec()))), "before it showed its identity", ErrorKind::Unreachable),
            (Ok(Ran::Exited((Some(255), Vec::new(), b"Permission denied\nprivate detail".to_vec()))), "no ed25519 identity key", ErrorKind::NotSsh),
            (Err(std::io::Error::other("private detail")), "couldn't be started", ErrorKind::Local),
        ];
        for (outcome, cause, kind) in outcomes {
            let attempts = if timeout_detail(&outcome).is_some() { 2 } else { 1 };
            let mut probes = Vec::new();
            let mut outcome = Some(outcome);
            let error = observe_with(&tools(), dir.path(), "192.168.1.170", 22, |command| {
                probes.push(probe_path(&command));
                if probes.len() == attempts { outcome.take().unwrap() } else { Ok(Ran::TimedOut(None)) }
            }).unwrap_err();
            assert_eq!(error.kind, kind);
            let shown = serde_json::to_string(&error).unwrap();
            assert!(shown.contains(cause), "{shown}");
            assert!(!shown.contains("private detail"));
            assert_eq!(probes.len(), attempts);
            assert!(probes.iter().all(|path| !path.exists()));
        }
    }

    #[test]
    fn an_identity_timeout_retries_once_with_a_fresh_observation() {
        let dir = tempfile::tempdir().unwrap();
        let mut probes = Vec::new();
        let result = observe_with(&tools(), dir.path(), "192.168.1.170", 22, |command| {
            let path = probe_path(&command);
            probes.push(path.clone());
            if probes.len() == 2 {
                fs::write(path, format!("host ssh-ed25519 {BLOB}\n"))?;
            }
            Ok(Ran::TimedOut(None))
        }).unwrap();
        assert_eq!(result, BLOB);
        assert_eq!(probes.len(), 2);
        assert_ne!(probes[0], probes[1]);
        assert!(probes.iter().all(|path| !path.exists()));
    }

    // ADAPTED from enroll.rs
    // `changed_host_key_never_starts_password_authorization_or_its_writes`.
    #[test]
    fn a_changed_or_unconfirmed_host_key_never_reaches_trust_or_sign_in() {
        let first = STANDARD.encode(b"synthetic original host public key");
        let changed = STANDARD.encode(b"synthetic different host public key");
        let confirmed = fingerprint(&first).unwrap();
        let mut trusted = 0;
        let rejected = with_confirmed_host(&changed, &confirmed, |_| {
            trusted += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(rejected.kind, ErrorKind::HostKeyChanged);
        assert_eq!(trusted, 0);
        assert!(rejected.detail.contains("nothing was saved"));
        with_confirmed_host(&first, &confirmed, |actual| {
            assert_eq!(actual, confirmed);
            trusted += 1;
            Ok(())
        }).unwrap();
        assert_eq!(trusted, 1);
        // No confirmation at all is a refusal too, never a default yes.
        assert!(with_confirmed_host(&first, "", |_| Ok(())).is_err());
        assert_eq!(trusted, 1);
    }

    // ADAPTED from enroll.rs `the_profile_pins_one_key_and_never_prompts`.
    #[test]
    fn the_profile_pins_one_key_references_the_owners_key_and_never_prompts() {
        let state = tempfile::tempdir().unwrap();
        let key = state.path().join("helper_ed25519");
        fs::write(&key, "PRIVATE-KEY-BYTES").unwrap();
        let mut helper = crate::profile::fixture("renderpc", "192.168.1.121");
        helper.user = "alex".into();
        helper.identity_file = Some(key.clone());
        let route = write_profile(state.path(), &helper).unwrap();
        write_pin(state.path(), &helper, BLOB).unwrap();
        let text = fs::read_to_string(&route.profile).unwrap();
        let known = ssh_path(&route.known_hosts);
        for line in [
            "Host reelwright-renderpc".to_string(),
            "HostName 192.168.1.121".to_string(),
            "User alex".to_string(),
            "Port 22".to_string(),
            format!("IdentityFile \"{}\"", ssh_path(&key)),
            "IdentitiesOnly yes".to_string(),
            "BatchMode yes".to_string(),
            "PasswordAuthentication no".to_string(),
            "KbdInteractiveAuthentication no".to_string(),
            "HostKeyAlias reelwright-renderpc".to_string(),
            "HostKeyAlgorithms ssh-ed25519".to_string(),
            format!("UserKnownHostsFile \"{known}\""),
            format!("GlobalKnownHostsFile {}", null_device()),
            "StrictHostKeyChecking yes".to_string(),
            "UpdateHostKeys no".to_string(),
        ] {
            assert!(text.contains(&line), "{line}");
        }
        // A reference, never the key.
        assert!(!text.contains("PRIVATE-KEY-BYTES"));
        assert_eq!(
            fs::read_to_string(&route.known_hosts).unwrap(),
            format!("reelwright-renderpc ssh-ed25519 {BLOB}\n")
        );
        assert_eq!(route.alias, "reelwright-renderpc");
        assert!(route.profile.starts_with(state.path().join("helpers").join("renderpc")));
        // Without a key reference no IdentityFile line is written.
        helper.identity_file = None;
        write_profile(state.path(), &helper).unwrap();
        assert!(!fs::read_to_string(&route.profile).unwrap().contains("IdentityFile"));
        // Forgetting removes the pin and the profile.
        forget(state.path(), "renderpc").unwrap();
        assert!(!route.known_hosts.exists() && !route.profile.exists());
        forget(state.path(), "renderpc").unwrap();
        assert!(forget(state.path(), "..").is_err());
        // A settings folder Windows won't let Reelwright examine is not
        // "already gone": the removal fails, stays unfinished, and finishes
        // once the folder can be seen.
        #[cfg(windows)]
        {
            write_profile(state.path(), &helper).unwrap();
            {
                let _denied = crate::test_acl::Denied::on(&state.path().join("helpers"));
                assert!(fs::symlink_metadata(state.path().join("helpers").join("renderpc")).is_err());
                assert!(forget(state.path(), "renderpc").is_err());
            }
            assert!(route.profile.exists(), "nothing was taken as removed");
            forget(state.path(), "renderpc").unwrap();
            assert!(!state.path().join("helpers").join("renderpc").exists());
        }
    }

    #[test]
    fn names_resolve_to_ipv4_and_bad_names_are_refused_before_any_lookup() {
        assert_eq!(resolve("192.168.0.56", 22).unwrap(), Ipv4Addr::new(192, 168, 0, 56));
        assert_eq!(resolve("localhost", 22).unwrap(), Ipv4Addr::LOCALHOST);
        for bad in ["-oProxyCommand=x", "a b", "a;b", ""] {
            assert_eq!(resolve(bad, 22).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
    }
}
