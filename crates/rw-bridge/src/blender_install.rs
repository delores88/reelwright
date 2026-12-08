//! Find Blender on a helper, or install it there for the helper's user.
//!
//! A job like the test render: `assets/install_blender.ps1` travels as the job's one input and runs
//! in Windows PowerShell on the helper. It uses a Blender 4 or newer that is already there; otherwise
//! it gets Blender's official Windows installer (a copy already on the helper, or a download from
//! Blender's mirrors), checks it against the SHA-256 pinned in the script and Blender Foundation's
//! signature, and installs it per user (no administrator) into the user's Programs folder. Its only
//! output is `blender.json`, which says where Blender and its Python are; Reelwright saves
//! blender.exe as the helper's Blender, so the test render and render jobs can use it (Blender's
//! bundled python.exe has no bpy module, so it can't run a scene by itself).
use crate::{
    Bridge, JobInput,
    error::{BridgeError, ErrorKind, Result},
    profile::{self, HelperProfile},
    protocol::{JobEvent, JobSpec, Receipt, ReceiptState, valid_job_id},
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

pub const SCRIPT: &str = include_str!("../assets/install_blender.ps1");
pub const SCRIPT_NAME: &str = "install_blender.ps1";
pub const REPORT_NAME: &str = "blender.json";
const MAX_REPORT_BYTES: u64 = 64 * 1024;
/// Windows PowerShell 5.1, which every supported Windows has.
pub const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
/// The job holds a GPU slot like any job; it needs next to none of its memory.
const VRAM_MB: u32 = 64;
/// A 344 MB download on a slow line, then the installer.
const TIMEOUT_S: u64 = 45 * 60;
/// The Blender version the script installs (it uses any Blender 4 or newer already there).
pub const VERSION: &str = "4.5.10";

pub fn spec() -> JobSpec {
    JobSpec {
        program: POWERSHELL.to_owned(),
        args: vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            format!("{{in}}\\{SCRIPT_NAME}"),
            "-Out".into(),
            "{out}".into(),
        ],
        cwd: None,
        env: BTreeMap::new(),
        timeout_s: Some(TIMEOUT_S),
    }
}

/// `blender.json`, as the script writes it.
#[derive(Clone, Debug, Deserialize)]
pub struct Found {
    /// "existing" or "installed".
    pub found: String,
    pub blender: String,
    pub python: String,
    #[serde(default)]
    pub version: String,
}

/// What came back: what was found or installed, and the helper as saved with it.
#[derive(Clone, Debug)]
pub struct Installed {
    pub found: Found,
    pub helper: HelperProfile,
}

fn failed(name: &str, detail: String) -> BridgeError {
    BridgeError::new(
        ErrorKind::JobFailed,
        format!("Blender wasn't set up on {name}"),
        detail,
        format!("Try again, or install Blender on {name} yourself and point Reelwright at its python.exe."),
    )
}

/// The script's exit codes, in words (its own last "rw:" line says more, when there is one).
fn exit_words(code: Option<i32>) -> &'static str {
    match code {
        Some(4) => "Blender's installer couldn't be downloaded from any of Blender's mirrors. Check that the helper is online.",
        Some(5) => "The downloaded installer isn't signed by Blender Foundation, so it wasn't run.",
        Some(6) => "Blender's installer stopped with an error.",
        Some(7) => "Blender's installer finished, but Blender isn't where it installs to.",
        _ => "The set-up script stopped with an error.",
    }
}

/// Before anything is fetched: a finished run that left only `blender.json`, and a small one.
pub fn check_receipt(name: &str, receipt: &Receipt, said: Option<&str>) -> Result<()> {
    if receipt.state != ReceiptState::Finished {
        return Err(failed(name, format!("{name} has no finished result for it.")));
    }
    if receipt.cancelled {
        return Err(BridgeError::new(
            ErrorKind::Cancelled,
            "Setting up Blender was cancelled",
            format!("{name} stopped it before it finished. Nothing half-installed is used."),
            "Start it again whenever you like.",
        ));
    }
    if receipt.timed_out {
        return Err(failed(name, "It ran past its time limit (45 minutes) and was stopped.".into()));
    }
    if receipt.exit_code != Some(0) {
        let detail = match said {
            Some(s) => format!("{} {s}", exit_words(receipt.exit_code)),
            None => exit_words(receipt.exit_code).to_owned(),
        };
        return Err(failed(name, detail).with_exit_code(receipt.exit_code));
    }
    if receipt.outputs.len() != 1 || receipt.outputs[0].name != REPORT_NAME || receipt.outputs[0].size == 0 {
        return Err(failed(name, "The set-up script finished but didn't say where Blender is.".into()));
    }
    if receipt.outputs[0].size > MAX_REPORT_BYTES {
        return Err(failed(name, "The set-up script's answer is far larger than it should be, so it wasn't fetched.".into()));
    }
    Ok(())
}

/// The answer, read and checked: two full Windows paths, the Python inside Blender's own folder.
pub fn read_found(name: &str, bytes: &[u8]) -> Result<Found> {
    let text = std::str::from_utf8(bytes).map_err(|_| failed(name, "The set-up script's answer isn't text.".into()))?;
    let found: Found = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| failed(name, "The set-up script's answer couldn't be read.".into()))?;
    profile::validate_remote_program(&found.python)?;
    profile::validate_remote_program(&found.blender)?;
    let lower = found.python.to_lowercase().replace('/', "\\");
    let dir = found.blender.to_lowercase().replace('/', "\\");
    let dir = dir.rsplit_once('\\').map(|(d, _)| d).unwrap_or(&dir);
    if !lower.ends_with("\\python.exe") || !lower.starts_with(&format!("{dir}\\")) || !found.blender.to_lowercase().ends_with("blender.exe") {
        return Err(failed(name, "The set-up script named a Blender that doesn't look like one.".into()));
    }
    if found.found != "existing" && found.found != "installed" {
        return Err(failed(name, "The set-up script's answer couldn't be read.".into()));
    }
    Ok(found)
}

impl Bridge {
    /// Find Blender on the helper, or install it, and save its blender.exe as the helper's Blender.
    /// Runs against the enrollment the caller displayed, holding it like a test render does.
    pub fn install_blender_enrolled(
        &self,
        id: &str,
        enrollment: &str,
        request_id: &str,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(&JobEvent),
    ) -> Result<Installed> {
        let (helper, _in_use) = self.using_as(id, Some(enrollment), false)?;
        crate::check_worker_intent(&helper)?;
        if !valid_job_id(request_id) {
            return Err(BridgeError::local("A job was given an unusable name."));
        }
        let staging = self.root().join("staging").join(request_id);
        std::fs::create_dir_all(&staging)?;
        std::fs::write(staging.join(SCRIPT_NAME), SCRIPT)?;
        let inputs = [JobInput {
            dir: staging.clone(),
            name: SCRIPT_NAME.into(),
        }];
        // The script's own words ("rw: ...") explain a failure better than its exit code.
        let mut said: Option<String> = None;
        let mut forward = |event: &JobEvent| {
            if let JobEvent::Log { line, .. } = event
                && let Some(s) = line.trim().strip_prefix("rw: ")
            {
                said = Some(s.chars().take(300).collect());
            }
            on_event(event);
        };
        let result = self.run_job_held(&helper, request_id, &spec(), &inputs, VRAM_MB, cancel, &mut forward);
        let _ = std::fs::remove_dir_all(&staging);
        let report = result?;
        check_receipt(&helper.name, &report.receipt, said.as_deref())?;
        let (folder, _files) = self.fetch_outputs_held(&helper, request_id, &["blender", request_id], cancel)?;
        let bytes = std::fs::read(folder.join(REPORT_NAME))?;
        let found = read_found(&helper.name, &bytes)?;
        let _ = self.clean_job_held(&helper, request_id);
        let _ = std::fs::remove_dir_all(&folder);
        let saved = self.profiles.update_enrolled(id, enrollment, |h| h.blender_python = Some(found.blender.clone()))?;
        Ok(Installed {
            found,
            helper: crate::shown(saved),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::OutputFile;

    fn receipt(code: Option<i32>, outputs: &[(&str, u64)]) -> Receipt {
        Receipt {
            request_id: "blender-1".into(),
            digest: "d".repeat(64),
            state: ReceiptState::Finished,
            started_at: 1,
            exit_code: code,
            cancelled: false,
            timed_out: false,
            elapsed_s: 30.0,
            outputs: outputs
                .iter()
                .map(|(name, size)| OutputFile {
                    name: (*name).into(),
                    size: *size,
                    sha256: "0".repeat(64),
                })
                .collect(),
            gpu_index: Some(0),
            gpu_process_seen: None,
            inventory: crate::protocol::Inventory::Complete,
            outputs_skipped: 0,
            owner: "enrollment-1".into(),
        }
    }

    #[test]
    fn only_a_small_blender_json_from_a_clean_exit_passes() {
        assert!(check_receipt("Render", &receipt(Some(0), &[("blender.json", 200)]), None).is_ok());
        assert!(check_receipt("Render", &receipt(Some(0), &[]), None).is_err());
        assert!(check_receipt("Render", &receipt(Some(0), &[("blender.json", 200), ("x.exe", 9)]), None).is_err());
        assert!(check_receipt("Render", &receipt(Some(0), &[("blender.json", 1 << 20)]), None).is_err());
        let e = check_receipt("Render", &receipt(Some(5), &[]), Some("The installer isn't signed by Blender Foundation; not installing it.")).unwrap_err();
        assert_eq!(e.exit_code, Some(5));
        assert!(e.detail.contains("isn't signed by Blender Foundation"), "{}", e.detail);
    }

    #[test]
    fn the_answer_must_name_blender_and_its_own_python() {
        let ok = br#"{"found":"installed","blender":"C:\\Users\\a\\AppData\\Local\\Programs\\Blender Foundation\\Blender 4.5\\blender.exe","python":"C:\\Users\\a\\AppData\\Local\\Programs\\Blender Foundation\\Blender 4.5\\4.5\\python\\bin\\python.exe","version":"4.5"}"#;
        let f = read_found("Render", ok).unwrap();
        assert_eq!(f.found, "installed");
        // A Python outside Blender's folder, a relative path, or a program that isn't python.exe is refused.
        for bad in [
            br#"{"found":"existing","blender":"C:\\B\\blender.exe","python":"C:\\Other\\python.exe"}"#.as_slice(),
            br#"{"found":"existing","blender":"C:\\B\\blender.exe","python":"python.exe"}"#.as_slice(),
            br#"{"found":"existing","blender":"C:\\B\\blender.exe","python":"C:\\B\\4.5\\cmd.exe"}"#.as_slice(),
            br#"{"found":"maybe","blender":"C:\\B\\blender.exe","python":"C:\\B\\4.5\\python\\bin\\python.exe"}"#.as_slice(),
            b"not json".as_slice(),
        ] {
            assert!(read_found("Render", bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn the_script_pins_the_installer_and_stays_ascii() {
        assert!(SCRIPT.is_ascii());
        assert!(SCRIPT.contains("38a3f6eed2da970ed14721f8312a8187487a35bb69a1f88bffaadb4e0612c957"));
        assert!(SCRIPT.contains("O=Blender Foundation"));
        assert!(SCRIPT.contains("MSIINSTALLPERUSER=1"));
        assert!(SCRIPT.contains(&format!("$Version = \"{VERSION}\"")));
        assert!(spec().args.iter().any(|a| a == "{in}\\install_blender.ps1"));
    }

    #[test]
    fn the_test_render_runs_the_scene_inside_blender_exe() {
        let b = crate::acceptance::spec(r"C:\Users\a\AppData\Local\Programs\Blender Foundation\Blender 4.5\blender.exe");
        assert_eq!(&b.args[..7], ["-b", "--factory-startup", "--python-exit-code", "1", "--python", "{in}\\test_render.py", "--"]);
        assert_eq!(b.args[7..9], ["--out", "{out}"]);
        // A Python that has bpy runs the scene directly, as before.
        let p = crate::acceptance::spec(r"C:\bpy\python.exe");
        assert_eq!(&p.args[..3], ["{in}\\test_render.py", "--out", "{out}"]);
        assert!(crate::acceptance::is_blender_exe("C:/B/BLENDER.EXE") && !crate::acceptance::is_blender_exe(r"C:\B\4.5\python\bin\python.exe"));
    }
}
