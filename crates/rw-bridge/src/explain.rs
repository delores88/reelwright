//! Turn a failed dial into words a person can act on.
//!
//! The classification is RTX Bridge's (`ssh::classify`). The finer split of a
//! rejection (changed key, unusable key file, refused login, unknown key)
//! follows `crates/sparkdev/src/discover.rs` lines 345-383 at commit
//! `dbc1e2c`: first match wins, and only lines OpenSSH wrote itself are read.
//! The wording is new. Each message is fixed text chosen by the classified
//! cause; no stderr reaches a message.
//!
//! Two rules from RTX Bridge shape the wording:
//! - a host-key or sign-in refusal fails closed, with no other route tried;
//! - once sign-in succeeded, a broken connection says nothing about what
//!   happened on the helper. The result is unknown, nothing is re-run, and
//!   the message says so instead of claiming the task stopped.

use crate::{
    error::{BridgeError, ErrorKind},
    ssh::{DialError, Failure, Phase},
};

/// Why OpenSSH rejected a dial, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// A key is pinned and the computer that answered has a different one.
    KeyChanged,
    /// This computer's own key file or SSH configuration could not be used.
    LocalKey,
    /// The helper refused the user and key. OpenSSH prints this only after
    /// the pinned host key matched.
    Login,
    /// No pinned key matched: nothing is pinned, or the pin is unreadable.
    UnknownKey,
}
/// `own` is the lowercased stderr OpenSSH wrote itself (`ssh::openssh_own`).
pub fn rejection(own: &str) -> Rejection {
    let any = |markers: &[&str]| markers.iter().any(|m| own.contains(m));
    if any(&[
        "remote host identification has changed",
        "has changed and you have requested strict checking",
    ]) {
        Rejection::KeyChanged
    } else if any(&[
        "bad owner or permissions",
        "bad permissions",
        "unprotected private key",
        "load key",
    ]) {
        Rejection::LocalKey
    } else if any(&["permission denied ("]) {
        Rejection::Login
    } else {
        Rejection::UnknownKey
    }
}

pub fn result_unknown(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::ResultUnknown,
        format!("Lost contact with {name}, so the result is unknown"),
        format!("The connection ended after sign-in. The task may have finished, may still be running or may have stopped on {name}. Reelwright did not run it again."),
        format!("Test the connection to {name}, then choose Check result."),
    )
}

/// Explain a failed dial to the helper called `name`.
pub fn explain(name: &str, error: &DialError) -> BridgeError {
    match error {
        DialError::NotStarted => BridgeError::new(
            ErrorKind::Local,
            "OpenSSH isn't available on this computer",
            "Reelwright uses the OpenSSH client that comes with Windows, and it couldn't be started.",
            "Turn on \"OpenSSH Client\" in Windows Settings under Optional features, then try again.",
        ),
        DialError::TimedOut { authenticated } => {
            if *authenticated == Some(false) {
                BridgeError::new(
                    ErrorKind::Timeout,
                    format!("{name} took too long to answer"),
                    format!("{name} didn't finish signing in within the time allowed, so nothing ran on it. It may be asleep, busy or on a slow connection."),
                    format!("Check that {name} is awake, then test the connection again."),
                )
            } else {
                result_unknown(name)
            }
        }
        DialError::Failed {
            failure,
            own,
            authenticated,
            code,
            ..
        } => {
            let explained = match failure {
                Failure::Unreachable => BridgeError::new(
                    ErrorKind::Unreachable,
                    format!("Can't reach {name}"),
                    format!("Nothing answered at {name}'s address. It may be off, asleep or on a different network."),
                    format!("Wake {name} and make sure both computers are on the same network, then test again."),
                ),
                Failure::Mismatch => BridgeError::new(
                    ErrorKind::NotSsh,
                    format!("{name} isn't accepting SSH connections"),
                    "Something answered at that address, but not a compatible OpenSSH server.",
                    format!("On {name}, turn on \"OpenSSH Server\" in Windows Settings under Optional features and start the service. Then check the address here."),
                ),
                Failure::Dropped(Phase::Handshake) => BridgeError::new(
                    ErrorKind::Dropped,
                    format!("The connection to {name} keeps dropping"),
                    format!("The link broke twice before sign-in finished, so nothing ran on {name}."),
                    "Check the network between the two computers (Wi-Fi signal, cables), then try again.",
                ),
                Failure::Dropped(Phase::Session) => result_unknown(name),
                Failure::Rejected => match rejection(own) {
                    Rejection::KeyChanged => BridgeError::new(
                        ErrorKind::HostKeyChanged,
                        format!("This isn't the {name} you trusted"),
                        format!("The computer answering at {name}'s address has a different identity than the one you confirmed. That happens when Windows or OpenSSH was reinstalled on it, or when another device took over its address. It can also mean someone is intercepting the connection. Reelwright stopped before signing in."),
                        format!("If you reinstalled {name}, remove it here and add it again to confirm its new fingerprint. If not, don't connect."),
                    ),
                    Rejection::LocalKey => BridgeError::new(
                        ErrorKind::KeyFile,
                        "Your key file can't be used",
                        "OpenSSH refused the key file on this computer. Usually other Windows accounts are allowed to read it, or the file isn't a private key.",
                        "In the key file's Properties, under Security, leave only your own account with access. Or choose a different key.",
                    ),
                    Rejection::Login => BridgeError::new(
                        ErrorKind::LoginRefused,
                        format!("{name} refused the sign-in"),
                        format!("{name} is reachable and is the computer you trusted, but it didn't accept this account and key."),
                        format!("Check the account name. Then add this computer's public key to that account on {name}: in the account's .ssh\\authorized_keys file, or for an administrator account in C:\\ProgramData\\ssh\\administrators_authorized_keys."),
                    ),
                    Rejection::UnknownKey => BridgeError::new(
                        ErrorKind::NotTrusted,
                        format!("{name}'s identity isn't confirmed"),
                        format!("Reelwright only connects to a helper after you have confirmed its fingerprint, and no confirmed key matched what {name} presented."),
                        format!("Remove {name} and add it again to confirm its fingerprint."),
                    ),
                },
                Failure::CommandFailed if !authenticated => BridgeError::new(
                    ErrorKind::Dropped,
                    format!("{name} ended the connection"),
                    format!("{name} closed the connection before sign-in finished, so nothing ran on it. It may limit sign-in attempts or be restarting its SSH service."),
                    "Wait a minute, then test the connection again.",
                ),
                Failure::CommandFailed => BridgeError::new(
                    ErrorKind::WorkerFailed,
                    format!("{name} couldn't do that"),
                    format!("The connection worked, but the command Reelwright ran on {name} reported a problem."),
                    format!("Choose Repair worker on {name}, then try again."),
                ),
            };
            explained.with_exit_code(*code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(failure: Failure, stderr: &str, authenticated: bool) -> DialError {
        DialError::Failed {
            failure,
            code: Some(255),
            stdout: Vec::new(),
            own: crate::ssh::openssh_own(&stderr.to_lowercase()),
            authenticated,
        }
    }

    // The markers and their order are discover.rs's; these are its cases.
    #[test]
    fn a_rejection_is_split_by_openssh_s_own_words_most_specific_first() {
        for (stderr, expected) in [
            (
                "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\r\nHost key verification failed.\r\n",
                Rejection::KeyChanged,
            ),
            (
                "Host key for reelwright-box has changed and you have requested strict checking.\r\nHost key verification failed.\r\n",
                Rejection::KeyChanged,
            ),
            (
                "Bad permissions. Try removing permissions for user: OTHER on file C:/Users/Ada/.ssh/id_ed25519.\r\nLoad key \"C:/Users/Ada/.ssh/id_ed25519\": bad permissions\r\nada@192.0.2.5: Permission denied (publickey).\r\n",
                Rejection::LocalKey,
            ),
            (
                "Bad owner or permissions on C:\\Users\\Ada/.ssh/config\r\n",
                Rejection::LocalKey,
            ),
            ("ada@192.0.2.5: Permission denied (publickey,password).\r\n", Rejection::Login),
            (
                "No ED25519 host key is known for reelwright-box and you have requested strict checking.\r\nHost key verification failed.\r\n",
                Rejection::UnknownKey,
            ),
            ("Host key verification failed.\r\n", Rejection::UnknownKey),
        ] {
            assert_eq!(rejection(&stderr.to_lowercase()), expected, "{stderr}");
        }
    }

    #[test]
    fn every_failure_gets_fixed_words_a_reason_and_one_fix() {
        let secret = "SECRET-PEER-TEXT C:\\Users\\Ada\\.ssh\\id_ed25519";
        let cases = [
            (failed(Failure::Unreachable, "ssh: connect to host 192.0.2.5 port 22: Connection timed out\r\n", false), ErrorKind::Unreachable),
            (failed(Failure::Mismatch, "banner exchange: invalid format\r\n", false), ErrorKind::NotSsh),
            (failed(Failure::Dropped(Phase::Handshake), "Connection reset by 192.0.2.5 port 22\r\n", false), ErrorKind::Dropped),
            (failed(Failure::Dropped(Phase::Session), "client_loop: send disconnect: Connection reset\r\n", true), ErrorKind::ResultUnknown),
            (failed(Failure::Rejected, "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\r\n", false), ErrorKind::HostKeyChanged),
            (failed(Failure::Rejected, "Load key \"C:/k\": bad permissions\r\n", false), ErrorKind::KeyFile),
            (failed(Failure::Rejected, "ada@h: Permission denied (publickey).\r\n", false), ErrorKind::LoginRefused),
            (failed(Failure::Rejected, "Host key verification failed.\r\n", false), ErrorKind::NotTrusted),
            (failed(Failure::CommandFailed, secret, false), ErrorKind::Dropped),
            (failed(Failure::CommandFailed, secret, true), ErrorKind::WorkerFailed),
            (DialError::TimedOut { authenticated: Some(false) }, ErrorKind::Timeout),
            // A timeout after sign-in, or with incomplete evidence, may have
            // run the command: the result is unknown, not a failure.
            (DialError::TimedOut { authenticated: Some(true) }, ErrorKind::ResultUnknown),
            (DialError::TimedOut { authenticated: None }, ErrorKind::ResultUnknown),
            (DialError::NotStarted, ErrorKind::Local),
        ];
        for (error, kind) in cases {
            let card = explain("RenderPC", &error);
            assert_eq!(card.kind, kind, "{error:?}");
            assert!(!card.title.is_empty() && !card.detail.is_empty() && !card.fix.is_empty());
            let shown = serde_json::to_string(&card).unwrap();
            // Nothing a peer or a remote command wrote reaches the card, and
            // the wording stays free of OpenSSH option names.
            for leaked in ["SECRET", "id_ed25519", "192.0.2.5", "StrictHostKeyChecking", "BatchMode", "known_hosts", "stderr"] {
                assert!(!shown.contains(leaked), "{leaked} in {shown}");
            }
        }
    }

    #[test]
    fn a_drop_after_sign_in_never_claims_the_task_stopped_or_failed() {
        let card = explain(
            "RenderPC",
            &failed(Failure::Dropped(Phase::Session), "Connection reset by 192.0.2.5 port 22\r\n", true),
        );
        assert_eq!(card.kind, ErrorKind::ResultUnknown);
        assert!(card.detail.contains("may have finished") && card.detail.contains("did not run it again"));
        assert_eq!(card.exit_code, Some(255));
    }
}
