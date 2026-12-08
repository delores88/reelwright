//! What a trusted helper is: its shell, its Windows version and its GPU.
//!
//! Signing in, the operating system, the GPU and the worker are separate
//! checks with separate results, as in RTX Bridge's device probe
//! (`enroll.rs` lines 403-471 at `dbc1e2c`), which this follows. The
//! commands are the fixed ones in `remote.rs`.
//!
//! Helpers need an NVIDIA card for now. The probe is written per vendor so
//! Intel and AMD helpers can be added as further queries later.

use crate::{
    error::{BridgeError, ErrorKind, Result, display_text},
    explain::explain,
    profile::HelperOs,
    protocol::{GpuInfo, parse_nvidia_smi},
    remote,
    ssh::{self, DialError, Failure, Route, Tools},
};
use std::time::Duration;

const STEP: Duration = Duration::from_secs(20);

fn dial(tools: &Tools, route: &Route, command: &'static str) -> std::result::Result<ssh::Reply, DialError> {
    ssh::exchange(
        &|| ssh::ssh_command(tools, route, command, ssh::CONNECT_TIMEOUT_SECS),
        &[],
        STEP,
    )
}
/// A remote command that ran and reported failure itself, as opposed to a
/// connection or sign-in problem.
fn command_failed(error: &DialError) -> bool {
    matches!(
        error,
        DialError::Failed {
            failure: Failure::CommandFailed,
            authenticated: true,
            ..
        }
    )
}

/// The result of a connection test.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SignIn {
    pub os: HelperOs,
    /// How long the first dial took, sign-in included.
    pub latency_ms: u64,
}

fn unsupported(name: &str, detail: String, fix: String) -> BridgeError {
    BridgeError::new(
        ErrorKind::UnsupportedHelper,
        format!("{name} can't be a render helper yet"),
        detail,
        fix,
    )
}

/// "Microsoft Windows [Version 10.0.26200.9974]" as "Windows 11 (build 26200)".
pub fn windows_label(ver: &str) -> Option<String> {
    let version = ver.split("[Version ").nth(1)?.split(']').next()?;
    let build: u32 = version.split('.').nth(2)?.parse().ok()?;
    let release = if build >= 22000 { "11" } else { "10" };
    Some(format!("Windows {release} (build {build})"))
}

/// Sign in and find out what the helper is. Succeeds only for a Windows PC
/// whose SSH shell is the Command Prompt; anything else is refused with one
/// fix rather than driven with commands written for another shell.
pub fn sign_in(tools: &Tools, route: &Route, name: &str) -> Result<SignIn> {
    let reply = dial(tools, route, remote::SHELL_PROBE).map_err(|e| {
        if command_failed(&e) {
            // PowerShell 5 and POSIX shells run `echo`; a shell that fails
            // it is something else again.
            unsupported(
                name,
                format!("Reelwright signed in to {name}, but its SSH shell isn't the Windows Command Prompt."),
                "Use a Windows PC with OpenSSH Server and its default shell as a helper.".into(),
            )
        } else {
            explain(name, &e)
        }
    })?;
    let latency_ms = reply.elapsed.as_millis() as u64;
    let shell = String::from_utf8_lossy(&reply.stdout);
    if !shell.contains(remote::SHELL_PROBE_CMD) {
        return Err(match dial(tools, route, remote::WINDOWS_CHECK) {
            Ok(ver) if String::from_utf8_lossy(&ver.stdout).contains("Windows") => unsupported(
                name,
                format!("{name} runs Windows, but its OpenSSH default shell was changed (usually to PowerShell). Reelwright's helper commands are written and tested for the Command Prompt only."),
                format!("On {name}, open PowerShell as administrator and run: Remove-ItemProperty -Path HKLM:\\SOFTWARE\\OpenSSH -Name DefaultShell. Then test again."),
            ),
            _ => match dial(tools, route, remote::UNIX_CHECK) {
                Ok(_) => unsupported(
                    name,
                    format!("{name} runs Linux or macOS. Render helpers are Windows PCs with an NVIDIA card for now."),
                    "Add a Windows PC with an NVIDIA RTX card instead.".into(),
                ),
                Err(e) if !command_failed(&e) => explain(name, &e),
                Err(_) => unsupported(
                    name,
                    format!("Reelwright signed in to {name}, but couldn't tell what system it runs."),
                    "Use a Windows PC with OpenSSH Server and its default shell as a helper.".into(),
                ),
            },
        });
    }
    let facts = dial(tools, route, remote::WINDOWS_FACTS).map_err(|e| explain(name, &e))?;
    let text = String::from_utf8_lossy(&facts.stdout);
    let label = text
        .lines()
        .find_map(windows_label)
        .unwrap_or_else(|| "Windows".to_owned());
    let hostname = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains("[Version "))
        .next_back()
        .map(|line| display_text(line, 64))
        .unwrap_or_default();
    Ok(SignIn {
        os: HelperOs {
            family: "windows".into(),
            label,
            hostname,
            shell: "cmd".into(),
        },
        latency_ms,
    })
}

/// The installer and the remover are written for the Command Prompt. This is
/// their own check, made every time, in the backend: it does not rely on a
/// connection test having been run, or on what was saved from one.
pub fn require_cmd(tools: &Tools, route: &Route, name: &str) -> Result<()> {
    let reply = dial(tools, route, remote::SHELL_PROBE).map_err(|e| {
        if command_failed(&e) {
            unsupported(
                name,
                format!("Reelwright signed in to {name}, but its SSH shell isn't the Windows Command Prompt."),
                "Use a Windows PC with OpenSSH Server and its default shell as a helper.".into(),
            )
        } else {
            explain(name, &e)
        }
    })?;
    if String::from_utf8_lossy(&reply.stdout).contains(remote::SHELL_PROBE_CMD) {
        Ok(())
    } else {
        Err(unsupported(
            name,
            format!("{name}'s SSH shell isn't the Windows Command Prompt, the one shell Reelwright's install and remove steps are written and tested for. Nothing was installed or removed."),
            format!("On {name}, open PowerShell as administrator and run: Remove-ItemProperty -Path HKLM:\\SOFTWARE\\OpenSSH -Name DefaultShell. Then try again."),
        ))
    }
}

pub fn no_gpu(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorKind::NoGpu,
        format!("{name} has no NVIDIA graphics card Reelwright can use"),
        format!("Helpers need an NVIDIA card for now, and none answered on {name}. Intel and AMD cards on helpers aren't supported yet."),
        format!("Use a PC with an NVIDIA RTX card as a helper. If {name} has one, install NVIDIA's driver on it, then check again."),
    )
}

/// The helper's NVIDIA GPUs, asked directly (before a worker is installed).
pub fn gpus(tools: &Tools, route: &Route, name: &str) -> Result<Vec<GpuInfo>> {
    match dial(tools, route, remote::GPU_QUERY) {
        Ok(reply) => {
            let gpus = parse_nvidia_smi(&String::from_utf8_lossy(&reply.stdout));
            if gpus.is_empty() { Err(no_gpu(name)) } else { Ok(gpus) }
        }
        // The query itself failed on the helper: no driver, or no card.
        Err(e) if command_failed(&e) => Err(no_gpu(name)),
        Err(e) => Err(explain(name, &e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_version_lines_become_a_plain_label() {
        // Measured on RenderPC, 2026-11-24.
        assert_eq!(
            windows_label("Microsoft Windows [Version 10.0.26200.9974]").as_deref(),
            Some("Windows 11 (build 26200)")
        );
        assert_eq!(
            windows_label("Microsoft Windows [Version 10.0.19045.5131]\r").as_deref(),
            Some("Windows 10 (build 19045)")
        );
        for other in ["", "RenderPC", "Linux", "Microsoft Windows [Version x]"] {
            assert_eq!(windows_label(other), None, "{other}");
        }
    }

    #[test]
    fn a_helper_without_an_nvidia_card_is_told_so_plainly() {
        let card = no_gpu("Den PC");
        assert_eq!(card.kind, ErrorKind::NoGpu);
        assert!(card.detail.contains("Helpers need an NVIDIA card for now"));
        assert!(card.detail.contains("Intel and AMD"));
    }
}
