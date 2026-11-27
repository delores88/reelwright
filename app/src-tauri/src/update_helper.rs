//! Staged same-binary helper; only its owned installer is launched, never a shell script.
//! Ported from CodaClauda 58712b2 (see docs/UPDATER.md, "Provenance"). Reelwright's
//! changes: its own names, the shared admission lock held from before READY through
//! relaunch, a check that nothing holds Reelwright's programs before setup (on a
//! complete inventory only), the staged helper pinned from its verification through
//! launch and READY, sidecars stopped only through the handles that were verified,
//! and a receipt that keeps setup's outcome and appends the relaunch's.
use crate::{
    update_verify::{self as verify, Artifact, Envelope, Result, Verified},
    updates,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zeroize::Zeroizing;
const FLAG: &str = "--reelwright-update-helper";
const READY: &str = "REELWRIGHT_UPDATE_READY";
/// The app's executable name ([[bin]] in app/src-tauri/Cargo.toml).
pub const EXECUTABLE: &str = "reelwright.exe";
/// The verified installer, staged in its update session folder.
pub const STAGED_INSTALLER: &str = "Reelwright-update.exe";
const STAGED_HELPER: &str = "update-helper.exe";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema: u32,
    parent_pid: u32,
    executable: PathBuf,
    installer: PathBuf,
    artifact: Value,
    envelope: Envelope,
    request_id: String,
    request_expires: DateTime<Utc>,
    from_version: String,
}
// Namespace-aware PE manifest validation adapted from the pinned Marketplace nsis.rs.
fn unsafe_setup() -> String {
    "The installer requests unsupported Windows privileges or has an invalid manifest.".into()
}
fn validate_manifest(raw: &[u8]) -> Result<()> {
    use quick_xml::{NsReader, events::Event, name::ResolveResult};
    if raw.len() > 65536 {
        return Err(unsafe_setup());
    }
    let original = if raw.starts_with(&[0xff, 0xfe]) {
        if raw.len() % 2 != 0 {
            return Err(unsafe_setup());
        }
        String::from_utf16(
            &raw[2..]
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .map_err(|_| unsafe_setup())?
    } else {
        std::str::from_utf8(raw)
            .map_err(|_| unsafe_setup())?
            .trim_start_matches('\u{feff}')
            .to_owned()
    };
    if original.contains('&') || original.contains('\0') {
        return Err(unsafe_setup());
    }
    let mut reader = NsReader::from_str(&original);
    reader.config_mut().check_comments = true;
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut levels = 0;
    let mut roots = 0;
    let mut events = 0;
    loop {
        let (namespace, event) = reader.read_resolved_event().map_err(|_| unsafe_setup())?;
        events += 1;
        if events > 4096 {
            return Err(unsafe_setup());
        }
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                let ns = match namespace {
                    ResolveResult::Bound(value) => value.as_ref().to_owned(),
                    ResolveResult::Unbound => String::new(),
                    ResolveResult::Unknown(_) => return Err(unsafe_setup()),
                };
                let name = element.local_name().as_ref().to_owned();
                if stack.is_empty() {
                    roots += 1;
                    if roots != 1 || name != "assembly" || ns != "urn:schemas-microsoft-com:asm.v1"
                    {
                        return Err(unsafe_setup());
                    }
                }
                let attributes = element
                    .attributes()
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(|_| unsafe_setup())?;
                if name == "requestedExecutionLevel" {
                    levels += 1;
                    let expected = ["assembly", "trustInfo", "security", "requestedPrivileges"];
                    if stack.len() != 4
                        || stack
                            .iter()
                            .zip(expected)
                            .any(|((name, _), expected)| name != expected)
                        || stack
                            .iter()
                            .skip(1)
                            .any(|(_, ns)| ns != "urn:schemas-microsoft-com:asm.v3")
                        || ns != "urn:schemas-microsoft-com:asm.v3"
                    {
                        return Err(unsafe_setup());
                    }
                    let mut level = None;
                    let mut ui_access = None;
                    for attribute in attributes {
                        match attribute.key.as_ref() {
                            "level" => level = Some(attribute.value.into_owned()),
                            "uiAccess" => ui_access = Some(attribute.value.into_owned()),
                            key if key == "xmlns" || key.starts_with("xmlns:") => {}
                            _ => return Err(unsafe_setup()),
                        }
                    }
                    if level.as_deref() != Some("asInvoker")
                        || ui_access.as_deref() != Some("false")
                    {
                        return Err(unsafe_setup());
                    }
                }
                if !empty {
                    stack.push((name, ns));
                    if stack.len() > 32 {
                        return Err(unsafe_setup());
                    }
                }
            }
            Event::End(_) => {
                if stack.pop().is_none() {
                    return Err(unsafe_setup());
                }
            }
            Event::Text(text) => {
                if stack.is_empty() && text.as_ref().bytes().any(|v| !v.is_ascii_whitespace()) {
                    return Err(unsafe_setup());
                }
            }
            Event::Comment(_) => {}
            Event::Decl(_) => {
                if roots != 0 {
                    return Err(unsafe_setup());
                }
            }
            Event::Eof => break,
            _ => return Err(unsafe_setup()),
        }
    }
    if levels != 1 || roots != 1 || !stack.is_empty() {
        return Err(unsafe_setup());
    }
    Ok(())
}

pub fn plain(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("Update paths must be absolute.".into());
    }
    for part in path.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(part) {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("Update paths cannot contain links or reparse points.".into());
                }
            }
            if meta.file_type().is_symlink() {
                return Err("Update paths cannot contain symbolic links.".into());
            }
        }
    }
    path.canonicalize()
        .map_err(|_| "An update path is missing or inaccessible.".into())
}
/// This program's own path. The updater's tests stand a stub program in for it.
fn current_exe() -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(path) = crate::update_testkit::current_exe() {
        return Ok(path);
    }
    std::env::current_exe().map_err(|_| "Application location unavailable.".into())
}
pub fn normal_context() -> Result<()> {
    #[cfg(windows)]
    {
        let mut length = 0u32;
        // 15700 = APPMODEL_ERROR_NO_PACKAGE. All other results fail closed.
        if unsafe { win::GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) } != 15700 {
            return Err("Windows setup cannot run from a packaged host such as Codex. Close Reelwright and open its shortcut from ordinary Windows Explorer, then retry Install update.".into());
        }
        win::normal_user()?;
        // The app's own path (in the updater's tests, the stub standing in for it).
        let current = plain(&current_exe()?)?;
        let name = current
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', "\\");
        if name.contains("\\packages\\") && name.contains("\\localcache\\") {
            return Err("This copy is inside a packaged host's private installation. Run the verified Reelwright installer from ordinary Windows Explorer first.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("In-app installation is supported on Windows x64 only.".into())
    }
}
pub fn open_browser(uri: &str) -> Result<()> {
    let prefix = format!("{}/native-updates/", verify::origin());
    if !uri.strip_prefix(&prefix).is_some_and(updates::request_id) {
        return Err("Invalid browser approval address.".into());
    }
    // The updater's tests record the address; they never open a browser.
    #[cfg(test)]
    {
        crate::update_testkit::opened(uri);
        Ok(())
    }
    #[cfg(all(windows, not(test)))]
    {
        win::open(uri)
    }
    #[cfg(all(not(windows), not(test)))]
    {
        Err("Open the approval URL in your browser.".into())
    }
}
/// The unredirected LocalAppData known folder (no packaged-host redirection).
#[cfg_attr(test, allow(dead_code))]
pub fn local_app_data() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        win::local_app_data()
    }
    #[cfg(not(windows))]
    {
        Err("Reelwright's update folder is on Windows only.".into())
    }
}

/// The helper's half of the admission guard: the same `admission.lock` every
/// job start shares, taken exclusively before READY and held through setup
/// and relaunch, so no Reelwright window can start new work meanwhile.
fn admission(root: &Path) -> Result<File> {
    let lock = crate::update_storage::open_admission_lock(root)?;
    lock.try_lock().map_err(|_| {
        "Work started in another Reelwright window before setup could begin. Let it finish, then approve the update again. Nothing was installed."
    })?;
    Ok(lock)
}

/// Programs that still hold Reelwright's files (the app or anything under its
/// `bin\`), other than `except`, named for the person. Windows setup cannot
/// replace a file that is open.
pub fn holders(install: &Path, except: Option<u32>) -> Result<Vec<String>> {
    #[cfg(windows)]
    {
        // An incomplete inventory is an error, never a shorter list to ask about.
        let files = crate::update_storage::install_files(install)?;
        win::holders(&files, except)
    }
    #[cfg(not(windows))]
    {
        let _ = (install, except);
        Ok(Vec::new())
    }
}
pub fn in_use_message(names: &[String]) -> String {
    format!(
        "Reelwright's programs are still in use by {}. Disconnect Reelwright's tools from any outside Claude or Codex session (or close that session), close any other Reelwright window, then try the update again. Nothing was installed.",
        names.join(", ")
    )
}
/// Stop this app's own child programs that run from `bin\` (sidecars), before
/// the handoff. Programs that outside sessions started are never stopped here.
pub fn stop_own_sidecars(install: &Path) -> usize {
    #[cfg(windows)]
    {
        win::stop_descendants_under(&install.join("bin"))
    }
    #[cfg(not(windows))]
    {
        let _ = install;
        0
    }
}

/* ------------------------------------------------------------ receipts: one writer, one attempt */

/// The shared receipt of the last update attempt.
const RECEIPT: &str = "last-update.json";
/// The one-handoff lock. Its holder is the only writer of [`RECEIPT`].
const ACTIVE_LOCK: &str = "active.lock";
/// A receipt larger than this is never read.
const RECEIPT_LIMIT: u64 = 16384;
/// A receipt write is tried this many times (a scanner can hold the file
/// for a moment) before it is reported as failed.
#[cfg(not(test))]
const RECEIPT_TRIES: u32 = 8;
#[cfg(test)]
const RECEIPT_TRIES: u32 = 3;

/// The one-handoff lock (`active.lock` in the update folder), held. The
/// shared receipt is written only by its holder (Codex re-review of 5d25940,
/// P2): a helper that owns its attempt, or a Reelwright window settling the
/// last attempt once no helper holds the lock.
pub(crate) struct Active {
    _file: File,
    root: PathBuf,
}
/// Take the handoff lock without waiting: `None` while someone else holds it.
fn take_active(root: &Path) -> Result<Option<Active>> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(root.join(ACTIVE_LOCK))
        .map_err(|_| "Update lock unavailable.")?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Active { _file: file, root: root.to_path_buf() })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(_) => Err("Update lock unavailable.".into()),
    }
}
/// The shared receipt as stored (bounded), or `None` when there is none or it cannot be read.
fn stored_receipt(root: &Path) -> Option<Value> {
    let path = root.join(RECEIPT);
    if fs::metadata(&path).ok()?.len() > RECEIPT_LIMIT {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
fn write_receipt(root: &Path, value: &Value) -> Result<()> {
    #[cfg(test)]
    if crate::update_testkit::receipt_write_refused(value) {
        return Err("Update receipt could not be saved.".into());
    }
    crate::update_storage::atomic_json(&root.join(RECEIPT), value)
        .map_err(|_| "Update receipt could not be saved.".into())
}
impl Active {
    /// Write `attempt`'s receipt. `first`: this attempt's first record, which
    /// takes the place of the last attempt's (an attempt is started only by
    /// a helper bound to its plan and holding this lock, with no other
    /// attempt's setup possibly still running). Every later write requires
    /// the stored receipt to still be this attempt's, or nothing is written.
    fn put(&self, attempt: &str, value: &Value, first: bool) -> Result<()> {
        let mut value = value.clone();
        value["schema"] = json!(1);
        value["attempt"] = json!(attempt);
        let mut result = Err("Update receipt could not be saved.".to_owned());
        for tries in 0..RECEIPT_TRIES {
            if tries > 0 {
                std::thread::sleep(Duration::from_millis(if cfg!(test) { 20 } else { 250 }));
            }
            if !first && stored_receipt(&self.root).as_ref().and_then(|v| v["attempt"].as_str()) != Some(attempt) {
                return Err("The update receipt belongs to another attempt; it was left as it is.".into());
            }
            result = write_receipt(&self.root, &value);
            if result.is_ok() {
                break;
            }
        }
        result
    }
}

/// The attempt a helper owns: bound to its plan (`read_plan`,
/// `helper_binding`), holding the handoff lock, and with no other attempt's
/// setup possibly still running. Its first receipt write starts the
/// attempt's record; every later write requires it to still be this one's.
struct Attempt {
    /// The attempt's id: its session folder's name (`u-` and 24 characters).
    id: String,
    active: Active,
    began: std::cell::Cell<bool>,
}
impl Attempt {
    fn save(&self, value: &Value) -> Result<()> {
        self.active.put(&self.id, value, !self.began.get())?;
        self.began.set(true);
        Ok(())
    }
}

/* ------------------------------------------------------------ the install-in-progress guard */

/// What the install-in-progress guard (`update_storage::SETUP_GUARD`)
/// records. The helper writes it just before it asks Windows to start
/// setup; it is removed only once setup's end is established (Codex
/// re-review of 5d25940, P1), so a setup the helper could not follow keeps
/// work and installs out across launches, after the helper's locks are gone.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guard {
    schema: u32,
    /// The attempt whose setup this is (its session folder's name).
    attempt: String,
    /// The staged installer setup runs as: its process is found by this exact program file.
    installer: PathBuf,
    from_version: String,
    to_version: String,
    started_at: DateTime<Utc>,
    /// The system time (as Windows gives process creation times) just
    /// before setup was asked to start: a process running the installer
    /// that is older than this is not this setup.
    since: u64,
}
fn guard_path(root: &Path) -> PathBuf {
    root.join(crate::update_storage::SETUP_GUARD)
}
/// Write the guard (only the handoff lock's holder does).
fn write_guard(held: &Active, guard: &Guard) -> Result<()> {
    crate::update_storage::atomic_json(&guard_path(&held.root), guard)
}
/// The guard: `Ok(None)` when there is none, `Err` when one is there but cannot be read.
fn read_guard(root: &Path) -> std::result::Result<Option<Guard>, ()> {
    let path = guard_path(root);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
        Ok(meta) if !meta.is_file() || meta.len() > RECEIPT_LIMIT => return Err(()),
        Ok(_) => {}
    }
    let bytes = fs::read(&path).map_err(|_| ())?;
    serde_json::from_slice(&bytes).map(Some).map_err(|_| ())
}
/// Remove the guard (only the handoff lock's holder does, once setup's end is established).
fn remove_guard(held: &Active) -> Result<()> {
    match fs::remove_file(guard_path(&held.root)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Reelwright could not clear its note that Windows setup was running.".into()),
    }
}
/// When the guard's setup started: its own record, or the file's time when
/// the record cannot be read.
fn guard_since(root: &Path, guard: Option<&Guard>) -> DateTime<Utc> {
    guard.map(|g| g.started_at).unwrap_or_else(|| {
        fs::metadata(guard_path(root))
            .and_then(|m| m.modified())
            .map(DateTime::<Utc>::from)
            .unwrap_or_else(|_| Utc::now())
    })
}
/// Whether the guard's setup still runs: found by its exact program file,
/// started no earlier than the guard says. An error means it could not be
/// told.
fn setup_runs(guard: &Guard) -> Result<bool> {
    #[cfg(windows)]
    {
        win::running(&guard.installer, guard.since).map(|found| !found.is_empty())
    }
    #[cfg(not(windows))]
    {
        let _ = guard;
        Err("Windows only.".into())
    }
}

/// After this long since setup started, a setup whose end Reelwright cannot
/// establish (or that is still open) can be passed by the person's choice.
const CONTINUE_AFTER_MINUTES: i64 = 15;
/// What this window last saw of a setup that may still be running.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
    /// A helper still holds the handoff lock: Windows setup, or the security
    /// prompt Windows shows before it, is still open (or the helper is
    /// following setup by its program's path). Review of 69dfe16, P2.
    SetupOpen,
    Running,
    CannotTell,
}
static GUARD_SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
fn seen(state: Option<Seen>) {
    if let Ok(mut seen) = GUARD_SEEN.lock() {
        *seen = state;
    }
}
/// The words while a helper still holds the handoff lock with its guard down.
const SETUP_OPEN: &str = "Windows setup, or its security prompt, is still open: look for it on the taskbar.";

/// A correction of the last attempt's receipt that this window could not
/// save yet (Codex review of 3f55bc2, P2): the attempt and the receipt to
/// write. `settle_once` keeps trying while it is pending, and Settings >
/// Updates says so ([`receipt_note`]). A later launch that finds the receipt
/// still unsettled makes its own correction.
static PENDING: std::sync::Mutex<Option<(String, Value)>> = std::sync::Mutex::new(None);
fn pending(correction: Option<(String, Value)>) {
    if let Ok(mut pending) = PENDING.lock() {
        *pending = correction;
    }
}
fn pending_correction() -> Option<(String, Value)> {
    PENDING.lock().ok().and_then(|p| p.clone())
}
/// Settings > Updates' words while a correction of the last update's record
/// is pending, or `None`.
pub fn receipt_note() -> Option<&'static str> {
    pending_correction().map(|_| "Reelwright could not save what it found about the last update in its update record, so what this shows about that update may be out of date. It keeps trying.")
}

/// Settings > Updates' view of the install-in-progress guard, or `None`
/// when there is none: what Reelwright last saw, in plain words, and
/// whether the person can now choose to continue (never while a helper
/// still holds the handoff lock: Continue anyway cannot work then).
pub fn guard_view() -> Option<Value> {
    let root = updates::root().ok()?;
    if crate::update_storage::setup_guard_present(&root) == Ok(false) {
        return None;
    }
    let guard = read_guard(&root).ok().flatten();
    let since = guard_since(&root, guard.as_ref());
    let minutes = (Utc::now() - since).num_minutes().max(0);
    let to = guard.as_ref().map(|g| format!(" to {}", g.to_version)).unwrap_or_default();
    let state = match GUARD_SEEN.lock().ok().and_then(|s| *s) {
        Some(Seen::SetupOpen) => "setup_open",
        Some(Seen::Running) => "running",
        Some(Seen::CannotTell) => "unconfirmed",
        None => "checking",
    };
    let can_continue = minutes >= CONTINUE_AFTER_MINUTES && state != "setup_open";
    let ago = if minutes == 1 { "1 minute".to_owned() } else { format!("{minutes} minutes") };
    let first = match state {
        "setup_open" => format!("{SETUP_OPEN} Reelwright starts no new work until setup for the update{to} (started {ago} ago) has ended."),
        "running" => format!("Windows setup for the update{to} is still running (started {ago} ago). Reelwright starts no new work until it has ended. Finish or close setup."),
        _ => format!("Windows setup for the update{to} was started {ago} ago, and Reelwright cannot yet tell whether it has ended. It starts no new work until it can."),
    };
    let then = if state == "setup_open" {
        " Finish or close it; Reelwright goes on by itself once setup has closed."
    } else if can_continue {
        " If setup is closed or stuck, you can choose to continue: new work could then start while setup is still replacing Reelwright's programs."
    } else {
        " If it still cannot tell 15 minutes after setup started, you can choose to continue."
    };
    Some(json!({"state":state,"to_version":guard.as_ref().map(|g| g.to_version.clone()),"started_at":since,"can_continue":can_continue,"message":format!("{first}{then}")}))
}

/// The person chose to continue past a setup whose end Reelwright cannot
/// establish, after the bound (the last resort; docs/UPDATER.md, "Setup that
/// cannot be followed"). The guard is removed and the choice recorded in
/// that attempt's receipt (kept pending and retried if it cannot be saved
/// at once). Refused while a helper holds the handoff lock: setup or its
/// security prompt is still open then.
pub fn continue_past_guard() -> Result<()> {
    let root = updates::root()?;
    let Some(held) = take_active(&root)? else {
        seen(Some(Seen::SetupOpen));
        return Err(format!("{SETUP_OPEN} Continue anyway is offered once it has closed."));
    };
    if !crate::update_storage::setup_guard_present(&root)? {
        return Ok(());
    }
    let guard = read_guard(&root).ok().flatten();
    if (Utc::now() - guard_since(&root, guard.as_ref())).num_minutes() < CONTINUE_AFTER_MINUTES {
        return Err("Reelwright waits for Windows setup until 15 minutes after it started. Finish or close setup.".into());
    }
    if let Some(guard) = &guard {
        if let Some(mut value) = stored_receipt(&root) {
            if value["attempt"] == guard.attempt.as_str() {
                value["setup_guard"] = json!("released_by_person");
                value["guard_released_at"] = json!(Utc::now());
                if held.put(&guard.attempt, &value, false).is_err() {
                    pending(Some((guard.attempt.clone(), value)));
                }
            }
        }
    }
    remove_guard(&held)?;
    seen(None);
    Ok(())
}

/// Public receipt projection excludes local paths, plan contents and all credentials.
pub fn last_receipt() -> Option<Value> {
    let value = stored_receipt(&updates::root().ok()?)?;
    let mut safe = json!({});
    for name in [
        "status",
        "message",
        "from_version",
        "to_version",
        "launched_version",
        "installer_exit_code",
        "finished_at",
        "failed_at",
        "relaunch_at",
        "visible_readiness",
        "setup",
        "setup_end",
        "setup_guard",
        "relaunch",
        "relaunch_message",
    ] {
        if let Some(field) = value.get(name) {
            if field.is_number() || field.as_str().is_some_and(|s| s.len() <= 1000) {
                safe[name] = field.clone();
            }
        }
    }
    Some(safe)
}
fn read_plan(path: &Path) -> Result<(Plan, PathBuf, Artifact)> {
    let path = plain(path)?;
    let root = plain(&updates::root()?)?;
    let session = path.parent().ok_or("Missing update session.")?;
    if path.file_name().and_then(|v| v.to_str()) != Some("plan.json")
        || session.parent() != Some(root.as_path())
        || !session
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|n| n.starts_with("u-") && n.len() == 26 && verify::safe_id(n))
    {
        return Err("Unexpected update plan location.".into());
    }
    if fs::metadata(&path)
        .map_err(|_| "Update plan unavailable.")?
        .len()
        > 1_048_576
    {
        return Err("Update plan exceeded its limit.".into());
    }
    let plan: Plan =
        serde_json::from_slice(&fs::read(&path).map_err(|_| "Update plan unavailable.")?)
            .map_err(|_| "Invalid update plan.")?;
    let executable = plain(&plan.executable)?;
    let installer = plain(&plan.installer)?;
    if plan.schema != 1
        || plan.parent_pid == 0
        || !updates::request_id(&plan.request_id)
        || plan.request_expires <= Utc::now()
        || installer != session.join(STAGED_INSTALLER)
        || !executable
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(EXECUTABLE))
        || executable.starts_with(&root)
        || root.starts_with(
            executable
                .parent()
                .ok_or("Invalid installation directory.")?,
        )
    {
        return Err("Update plan identity or expiry is invalid.".into());
    }
    let a = verify::artifact(&plan.artifact)?;
    let from =
        semver::Version::parse(&plan.from_version).map_err(|_| "Invalid installed version.")?;
    if semver::Version::parse(&a.version).map_err(|_| "Invalid target version.")? <= from {
        return Err("Update plan would downgrade or repeat a release.".into());
    }
    verify::verify(&plan.envelope, &a, Utc::now())?;
    Ok((plan, session.to_path_buf(), a))
}
/// The helper runs from its own approved session, as a byte-identical copy of
/// the application it replaces (kept from CodaClauda's helper binding).
fn helper_binding(plan: &Plan, session: &Path) -> Result<()> {
    let current = plain(&current_exe().map_err(|_| "Update helper location unavailable.")?)?;
    if current != session.join(STAGED_HELPER) {
        return Err("The helper is not running from its approved update session.".into());
    }
    let original = fs::read(plain(&plan.executable)?).map_err(|_| "Original application unavailable.")?;
    let helper = fs::read(&current).map_err(|_| "Update helper unavailable.")?;
    if verify::digest(&original) != verify::digest(&helper) {
        return Err("The staged helper differs from the original application.".into());
    }
    Ok(())
}
/// Keep Windows' downloaded-file warning on the installer (Internet zone).
fn mark_zone(path: &Path) -> Result<()> {
    #[cfg(test)]
    if !crate::update_testkit::zone(path) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        win::mark_download(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}
pub async fn start(
    target: &Path,
    verified: &Verified,
    id: &str,
    proof: &str,
    expires: DateTime<Utc>,
) -> Result<()> {
    normal_context()?;
    if !updates::request_id(id) || !updates::proof_valid(proof) {
        return Err("Invalid update request.".into());
    }
    // Admission is closed by the caller (updates::perform, through
    // update_storage::ADMISSION) and stays closed through this handoff.
    let target = plain(target)?;
    let root = plain(&updates::root()?)?;
    let session = target.parent().ok_or("Missing update staging.")?;
    if session.parent() != Some(root.as_path())
        || target.file_name().and_then(|v| v.to_str()) != Some(STAGED_INSTALLER)
    {
        return Err("Invalid installer staging location.".into());
    }
    let executable = plain(&current_exe()?)?;
    let plan = Plan {
        schema: 1,
        parent_pid: std::process::id(),
        executable: executable.clone(),
        installer: target.clone(),
        artifact: verified.artifact.raw.clone(),
        envelope: verified.envelope.clone(),
        request_id: id.into(),
        request_expires: expires,
        from_version: verify::installed_version().into(),
    };
    let plan_path = session.join("plan.json");
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&plan_path)
        .map_err(|_| "This update handoff was already attempted. Request new approval.")?;
    let data = serde_json::to_vec(&plan).map_err(|_| "Could not prepare update plan.")?;
    out.write_all(&data)
        .and_then(|_| out.sync_all())
        .map_err(|_| "Could not save update plan.")?;
    drop(out);
    // The helper is this program's own bytes, read once and written to a new
    // file. It is then pinned (opened so that nobody can write, rename or
    // delete it, or rename its session folder) and verified through the
    // pinned handle, and the pins are held through process creation and the
    // READY handshake: the program Windows starts is exactly the verified
    // copy (Codex review of d79eaca, P1). The helper checks itself again
    // before it answers READY (`helper_binding`).
    let helper = session.join(STAGED_HELPER);
    let original = fs::read(&executable).map_err(|_| "Could not stage the update helper.")?;
    let expected = verify::digest(&original);
    let mut staged = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&helper)
        .map_err(|_| "Could not reserve the update helper.")?;
    staged
        .write_all(&original)
        .and_then(|_| staged.sync_all())
        .map_err(|_| "Could not stage the update helper.")?;
    drop(staged);
    drop(original);
    #[cfg(test)]
    crate::update_testkit::staging("copied", &helper);
    let pins = pin_helper(session, &helper, &expected)?;
    #[cfg(test)]
    crate::update_testkit::staging("pinned", &helper);
    let outcome = launch(&helper, &plan_path, session, proof).await;
    drop(pins);
    outcome
}

/// The staged helper and its session folder, held open so that neither can
/// be written, renamed or deleted until dropped.
struct Pins {
    _folder: File,
    _helper: File,
}
/// Pin the session folder and the helper in it, then check through the very
/// handles that they are what the paths name (no link anywhere) and that the
/// helper's bytes are the app's (`expected`).
fn pin_helper(session: &Path, helper: &Path, expected: &str) -> Result<Pins> {
    #[cfg(windows)]
    {
        let changed = || "Update helper copy failed verification.".to_owned();
        let folder = win::pin(session, true).map_err(|_| changed())?;
        let mut file = win::pin(helper, false).map_err(|_| changed())?;
        let session = plain(session)?;
        if win::final_path(&folder)? != session
            || win::final_path(&file)? != session.join(STAGED_HELPER)
        {
            return Err(changed());
        }
        let mut hasher = Sha256::new();
        let mut bytes = vec![0u8; 1 << 16];
        loop {
            let n = file.read(&mut bytes).map_err(|_| changed())?;
            if n == 0 {
                break;
            }
            hasher.update(&bytes[..n]);
        }
        let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if digest != expected {
            return Err(changed());
        }
        Ok(Pins { _folder: folder, _helper: file })
    }
    #[cfg(not(windows))]
    {
        let _ = (session, helper, expected);
        Err("In-app installation is supported on Windows x64 only.".into())
    }
}
/// How long the app waits for the helper's READY line. A freshly copied,
/// unsigned helper can be held while antivirus software scans it before it
/// runs (review of 69dfe16, P3; it was 20 seconds).
const READY_WAIT: Duration = Duration::from_secs(60);
/// Start the pinned helper, hand it the proof on its own anonymous pipe and
/// wait for its exact READY line.
async fn launch(helper: &Path, plan_path: &Path, session: &Path, proof: &str) -> Result<()> {
    let mut command = tokio::process::Command::new(helper);
    command
        .args([std::ffi::OsStr::new(FLAG), plan_path.as_os_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .current_dir(session);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|_| "The update helper could not start. Reelwright remains open.")?;
    let result = async {
        let mut input = child
            .stdin
            .take()
            .ok_or("Update helper input unavailable.")?;
        input
            .write_all(proof.as_bytes())
            .await
            .map_err(|_| "Update helper proof transfer failed.")?;
        input
            .shutdown()
            .await
            .map_err(|_| "Update helper input failed.")?;
        drop(input);
        let output = child
            .stdout
            .take()
            .ok_or("Update helper handshake unavailable.")?;
        let mut reader = BufReader::new(output);
        let mut line = Vec::new();
        // A bounded exact line is the only event that permits the GUI to exit.
        use tokio::io::AsyncReadExt;
        (&mut reader)
            .take(1025)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| "Update helper handshake failed.")?;
        if line != format!("{READY}\n").as_bytes() && line != format!("{READY}\r\n").as_bytes() {
            return Err("Update helper did not confirm a safe handoff.");
        }
        Ok::<(), &str>(())
    };
    match tokio::time::timeout(READY_WAIT, result).await {
        Ok(Ok(())) => Ok(()),
        _ => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err("Update helper could not confirm readiness. Reelwright remains open; request a fresh update before retrying.".into())
        }
    }
}
fn hash_locked(file: &mut File, artifact: &Artifact) -> Result<()> {
    if file
        .metadata()
        .map_err(|_| "Installer metadata unavailable.")?
        .len()
        != artifact.size
    {
        return Err("Installer size changed. Nothing was installed.".into());
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| "Installer unavailable.")?;
    let mut hasher = Sha256::new();
    let mut bytes = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut bytes)
            .map_err(|_| "Installer read failed.")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > artifact.size {
            return Err("Installer grew after download.".into());
        }
        hasher.update(&bytes[..n]);
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if total != artifact.size || digest != artifact.sha256 {
        return Err("Installer hash changed. Nothing was installed.".into());
    }
    Ok(())
}
fn nsis_header(file: &mut File, verified: &Verified) -> Result<()> {
    file.seek(SeekFrom::Start(verified.header_offset))
        .map_err(|_| "Installer header unavailable.")?;
    let mut bytes = [0u8; 28];
    file.read_exact(&mut bytes)
        .map_err(|_| "Installer header is truncated.")?;
    // NSIS firstheader: flags, signature 0xdeadbeef, 'NullsoftInst', header size, total length.
    let flags = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let header = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let length = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    if flags & !15 != 0
        || flags & 1 != 0
        || header == 0
        || length < 28
        || u64::from(length) > verified.artifact.size - verified.header_offset
        || bytes[4..8] != 0xdeadbeefu32.to_le_bytes()
        || &bytes[8..20] != b"NullsoftInst"
    {
        return Err("The installer is not the reviewed NSIS installation package.".into());
    }
    Ok(())
}
/// The parameters Windows setup is started with: Tauri's `/UPDATE` switch,
/// then the existing installation folder as `/D=`.
///
/// `/UPDATE` makes the setup Tauri generates for this app go straight past
/// its "Uninstall before installing" choice (its default on an upgrade),
/// which would run the old uninstaller with its "Delete the application
/// data" box and remove the shortcuts. In update mode setup installs over
/// the existing files and keeps the shortcuts (Tauri's installer.nsi:
/// "In update mode, always proceeds without uninstalling"). Setup stays
/// interactive: no `/S` (silent) and no `/P` (passive).
fn nsis_parameters(directory: &Path) -> Result<String> {
    Ok(format!("/UPDATE {}", nsis_destination(directory)?))
}
fn nsis_destination(directory: &Path) -> Result<String> {
    let physical = plain(directory)?;
    let text = physical
        .to_str()
        .ok_or("The existing installation path is not valid Windows text.")?;
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let bytes = text.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
        || text.contains(['"', '\r', '\n', '\0'])
        || text.encode_utf16().count() > 240
    {
        return Err(
            "The existing installation path cannot be passed safely to Windows setup.".into(),
        );
    }
    // NSIS /D consumes the remaining raw command line. It MUST be last and unquoted.
    Ok(format!("/D={text}"))
}

pub fn run_if_requested() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).and_then(|s| s.to_str()) != Some(FLAG) {
        return false;
    }
    run_helper(&args, &mut std::io::stdin(), &mut std::io::stdout());
    true
}
/// What became of Windows setup once the helper asked Windows to start it,
/// as the handle Windows gave at launch shows it.
pub(crate) enum SetupOutcome {
    /// Setup never started: nothing was installed.
    NotStarted(String),
    /// Setup's exit was observed, with its exit code.
    Exited(u32),
    /// Setup's exit was observed, but its exit code could not be read. Its
    /// end is established; only its result is unknown.
    ExitedUnread(String),
    /// Setup was started, but its exit was not observed: Windows gave no
    /// waitable handle, or the wait on it failed. It may still be running
    /// (Codex re-review of 5d25940, P1), so it is followed by its program's
    /// path ([`follow`]).
    NotObserved(String),
}
/// What following setup by its program's path found.
pub(crate) enum Followed {
    /// It was found running and seen to end, through a handle found by its
    /// program's path (with its exit code when there was one process and the
    /// code could be read).
    Exited(Option<u32>),
    /// It was never seen running while it was looked for.
    NotRunning,
    /// Whether it still runs could not be established.
    Unconfirmed(String),
}
/// Setup's end, as far as it is established.
enum End {
    NotStarted(String),
    /// Its exit was observed (`how`: through the launch handle, "observed",
    /// or through one found by its program's path, "observed_by_path"),
    /// with its exit code when that could be read.
    Exited { code: Option<u32>, how: &'static str, message: Option<String> },
    /// Started, not followed, and not running when looked for.
    NotRunning,
    /// Started, and whether it has ended could not be established.
    Unconfirmed(String),
}
impl End {
    /// The receipt's words for this end.
    fn fields(&self, now: DateTime<Utc>) -> Value {
        match self {
            End::NotStarted(message) => {
                json!({"status":"failed","setup":"not_started","message":message,"failed_at":now})
            }
            End::Exited { code: Some(0), how, .. } => {
                json!({"status":"installer_finished","setup":"finished","setup_end":how,"installer_exit_code":0,"finished_at":now})
            }
            End::Exited { code: Some(code), how, .. } => {
                json!({"status":"installer_cancelled_or_failed","setup":"cancelled_or_failed","setup_end":how,"installer_exit_code":code,"finished_at":now})
            }
            End::Exited { code: None, how, message } => {
                let message = message.clone().unwrap_or_else(|| "Windows setup ended, but its exit code could not be read.".into());
                json!({"status":"installer_result_unknown","setup":"unknown","setup_end":how,"message":message,"finished_at":now})
            }
            End::NotRunning => {
                json!({"status":"installer_result_unknown","setup":"unknown","setup_end":"not_running","message":"Windows setup was started, but Reelwright could not follow it to its end; it was not running when Reelwright looked for it.","finished_at":now})
            }
            End::Unconfirmed(why) => {
                json!({"status":"installer_unconfirmed","setup":"unconfirmed","setup_end":"unconfirmed","unconfirmed_because":why,"message":"Windows setup was started, but Reelwright could not confirm that it has ended. Reelwright was not reopened, and starts no new work until it can tell.","relaunch":"deferred","checked_at":now})
            }
        }
    }
}
/// The relaunch request made after setup.
pub(crate) enum Relaunch {
    /// The app at that path was already running (NSIS's Finish page can start it).
    AlreadyRunning,
    /// Windows was asked to start it.
    Requested,
}

/// How long a setup Windows gave no handle for (or whose wait failed) is
/// looked for by its program's path before it is taken as not running, and
/// how long a process list that cannot be read is retried before setup's end
/// is left unconfirmed (the guard then stays).
#[cfg(not(test))]
const FIND_FOR: Duration = Duration::from_secs(15);
#[cfg(test)]
const FIND_FOR: Duration = Duration::from_secs(3);
#[cfg(not(test))]
const LIST_FOR: Duration = Duration::from_secs(60);
#[cfg(test)]
const LIST_FOR: Duration = Duration::from_secs(3);

/// Follow a setup whose exit the launch handle did not show: find it by its
/// exact program file (the staged installer in this attempt's session,
/// pinned unchanged by the helper; nothing else runs from there), started no
/// earlier than `since`, and wait on the handle found. Not seen at all for
/// [`FIND_FOR`]: not running. The process list unreadable (or every wait
/// failing) for [`LIST_FOR`]: unconfirmed.
#[cfg(windows)]
fn follow(installer: &Path, since: u64) -> Followed {
    let started = std::time::Instant::now();
    let mut seen_running = false;
    let mut trouble: Option<std::time::Instant> = None;
    loop {
        match win::running(installer, since) {
            Ok(found) if !found.is_empty() => {
                seen_running = true;
                match win::wait_all(&found) {
                    Ok(code) => return Followed::Exited(code),
                    Err(message) => {
                        if trouble.get_or_insert_with(std::time::Instant::now).elapsed() >= LIST_FOR {
                            return Followed::Unconfirmed(message);
                        }
                    }
                }
            }
            Ok(_) => {
                // Seen running before and gone now: it has ended (its exit code unknown).
                if seen_running {
                    return Followed::Exited(None);
                }
                trouble = None;
                if started.elapsed() >= FIND_FOR {
                    return Followed::NotRunning;
                }
            }
            Err(message) => {
                if trouble.get_or_insert_with(std::time::Instant::now).elapsed() >= LIST_FOR {
                    return Followed::Unconfirmed(message);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Everything checked before setup, and what stays held through setup and
/// the relaunch: the attempt (the handoff lock), the verified installer
/// (open with deny-write sharing) and the admission lock.
struct Prepared {
    plan: Plan,
    artifact: Artifact,
    install: PathBuf,
    attempt: Attempt,
    _installer: File,
    _admission: File,
}
/// Why `prepare` stopped.
enum Refusal {
    /// Before the helper owned an attempt (bound to its plan, holding the
    /// handoff lock, no other attempt's setup possibly running). It has sent
    /// no READY, so the app is still open and says itself that the handoff
    /// failed; it writes nothing, so another attempt's receipt is never
    /// touched (Codex re-review of 5d25940, P2).
    Unowned,
    /// While it owned its attempt: its own receipt says why.
    Owned(Attempt, String),
}

/// The helper itself. `input` carries the proof (an anonymous pipe from the
/// app); `ready` receives the READY line (the same pipe's other half).
///
/// The receipt it leaves says what is known, never more (Codex review of
/// d79eaca, P2): `failed` only when setup never started; otherwise setup's
/// own outcome (`installer_finished`, `installer_cancelled_or_failed` with
/// its exit code, `installer_result_unknown`, or `installer_unconfirmed`),
/// with how its end was established (`setup_end`) and the relaunch's outcome
/// appended (`relaunch`: requested, already_running, failed with its message,
/// or deferred). It makes no claim that user data was preserved: nothing here
/// checks that.
///
/// Codex re-review of 5d25940: setup's outcome is saved before the relaunch
/// (P2); a setup whose exit is not observed through its launch handle is
/// followed by its program's path, and while its end is not established the
/// install-in-progress guard stays, the app is not reopened and no work is
/// admitted (P1).
fn run_helper(args: &[OsString], input: &mut dyn Read, ready: &mut dyn Write) {
    let mut recover_application: Option<PathBuf> = None;
    let prepared = match prepare(args, input, ready, &mut recover_application) {
        Ok(prepared) => prepared,
        Err(Refusal::Unowned) => return,
        Err(Refusal::Owned(attempt, message)) => {
            // Setup never started, so nothing was installed. After READY the
            // app has closed: the old one is opened again.
            let _ = attempt.save(
                &json!({"status":"failed","setup":"not_started","message":message,"failed_at":Utc::now(),"visible_readiness":"unverified"}),
            );
            #[cfg(windows)]
            if let Some(path) = recover_application {
                let _ = win::reopen_path(&path);
            }
            return;
        }
    };
    let p = &prepared;
    let mut receipt = json!({"from_version":p.plan.from_version,"to_version":p.artifact.version,"artifact_id":p.artifact.id,"installer_sha256":p.artifact.sha256,"installer_bytes":p.artifact.size,"executable":p.plan.executable,"visible_readiness":"unverified"});
    // The guard goes down before Windows is asked to start setup, and stays
    // until setup's end is established.
    let guard = Guard {
        schema: 1,
        attempt: p.attempt.id.clone(),
        installer: p.plan.installer.clone(),
        from_version: p.plan.from_version.clone(),
        to_version: p.artifact.version.clone(),
        started_at: Utc::now(),
        since: clock(),
    };
    let end = match write_guard(&p.attempt.active, &guard) {
        Err(_) => End::NotStarted("Reelwright could not record that Windows setup was starting, so it did not start it. Nothing was installed.".into()),
        Ok(()) => {
            #[cfg(windows)]
            let setup = win::install(&p.plan.installer, &p.install);
            #[cfg(not(windows))]
            let setup = SetupOutcome::NotStarted("In-app installation is supported on Windows x64 only.".into());
            match setup {
                SetupOutcome::NotStarted(message) => End::NotStarted(message),
                SetupOutcome::Exited(code) => End::Exited { code: Some(code), how: "observed", message: None },
                SetupOutcome::ExitedUnread(message) => End::Exited { code: None, how: "observed", message: Some(message) },
                #[cfg(windows)]
                SetupOutcome::NotObserved(why) => {
                    // Why setup had to be followed by its program's path.
                    receipt["followed_because"] = json!(why);
                    match follow(&p.plan.installer, guard.since) {
                        Followed::Exited(code) => End::Exited { code, how: "observed_by_path", message: None },
                        Followed::NotRunning => End::NotRunning,
                        Followed::Unconfirmed(message) => End::Unconfirmed(message),
                    }
                }
                #[cfg(not(windows))]
                SetupOutcome::NotObserved(message) => End::Unconfirmed(message),
            }
        }
    };
    for (key, value) in end.fields(Utc::now()).as_object().into_iter().flatten() {
        receipt[key] = value.clone();
    }
    // Setup's outcome is saved first, before anything else happens. (A save
    // that fails is tried again below with the relaunch's outcome; if that
    // fails too, the next Reelwright window finds this attempt's receipt
    // still "installing" with no helper holding it, and says plainly that
    // setup's outcome was not recorded: `settle_once`.)
    let saved = p.attempt.save(&receipt);
    if let End::Unconfirmed(_) = end {
        // Setup may still be replacing Reelwright's programs: the guard stays
        // (no window admits work, across launches), and Reelwright is not
        // reopened. A window the person opens settles it once setup is seen
        // no longer running (`settle_once`).
        if saved.is_err() {
            let _ = p.attempt.save(&receipt);
        }
        drop(prepared);
        return;
    }
    // Setup's end is established. Should removing the guard fail, the next
    // window finds setup no longer running and removes it (`settle_once`).
    let _ = remove_guard(&p.attempt.active);
    // The relaunch is appended to setup's outcome, never put in its place. It
    // is a process-start request, never a claim that the visible window is
    // ready. Admission stays held until it has been requested (RTXBridge keeps
    // its guard through relaunch too); a job started in the new window
    // meanwhile is refused, and the new window confirms its version only once
    // this helper has let go of the handoff lock (`settle_once`).
    #[cfg(windows)]
    let relaunch = win::reopen_path(&p.plan.executable);
    #[cfg(not(windows))]
    let relaunch: Result<Relaunch> = Err("Open Reelwright from its shortcut.".into());
    match relaunch {
        Ok(Relaunch::AlreadyRunning) => receipt["relaunch"] = json!("already_running"),
        Ok(Relaunch::Requested) => receipt["relaunch"] = json!("requested"),
        Err(message) => {
            receipt["relaunch"] = json!("failed");
            receipt["relaunch_message"] = json!(message);
        }
    }
    // With setup's outcome already saved, a failure here leaves only the
    // relaunch field out. With neither saved, the receipt still says
    // "installing" and the next window says that setup's outcome was not
    // recorded (`settle_once`); nothing claims more than is known.
    let _ = p.attempt.save(&receipt);
    drop(prepared);
}

/// Every check before setup: the request, the plan, the helper's own
/// binding, the locks (taken before READY), READY, the app's exit, the
/// revalidation, the locked installer, its expiry, and that nothing holds
/// Reelwright's programs (on a complete inventory). Ends with the
/// "installing" receipt.
fn prepare(
    args: &[OsString],
    input: &mut dyn Read,
    ready: &mut dyn Write,
    recover_application: &mut Option<PathBuf>,
) -> std::result::Result<Prepared, Refusal> {
    let Ok((proof, plan, session, artifact, root, active)) = bind(args, input) else {
        return Err(Refusal::Unowned);
    };
    let id = session
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let attempt = Attempt { id, active, began: std::cell::Cell::new(false) };
    match owned(&attempt, &plan, &artifact, &proof, &root, ready, recover_application) {
        Ok((installer, admission, install)) => Ok(Prepared {
            plan,
            artifact,
            install,
            attempt,
            _installer: installer,
            _admission: admission,
        }),
        Err(message) => Err(Refusal::Owned(attempt, message)),
    }
}
type Bound = (Zeroizing<String>, Plan, PathBuf, Artifact, PathBuf, Active);
/// Everything before the helper owns an attempt: the request, the plan, its
/// own binding (run from its session, byte-identical to the app), the
/// handoff lock, and no other attempt's setup possibly still running (its
/// guard). A refusal here writes nothing.
fn bind(args: &[OsString], input: &mut dyn Read) -> Result<Bound> {
    if args.len() != 3 {
        return Err("Invalid update helper request.".into());
    }
    normal_context()?;
    let mut proof = Zeroizing::new(String::new());
    input
        .take(4097)
        .read_to_string(&mut proof)
        .map_err(|_| "Update proof unavailable.")?;
    if !updates::proof_valid(&proof) {
        return Err("Update proof is invalid.".into());
    }
    let (plan, session, artifact) = read_plan(Path::new(&args[2]))?;
    helper_binding(&plan, &session)?;
    let root = updates::root()?;
    let active = take_active(&root)?.ok_or("Another installer handoff is active.")?;
    // Another attempt's setup that may still be running: that attempt's
    // receipt and guard stay as they are.
    if crate::update_storage::setup_guard_present(&root)? {
        return Err("Windows setup from an earlier update may still be running.".into());
    }
    Ok((proof, plan, session, artifact, root, active))
}
/// The checks made while owning the attempt, through READY and the app's
/// exit to the "installing" receipt.
fn owned(
    attempt: &Attempt,
    plan: &Plan,
    artifact: &Artifact,
    proof: &str,
    root: &Path,
    ready: &mut dyn Write,
    recover_application: &mut Option<PathBuf>,
) -> Result<(File, File, PathBuf)> {
    // Held through setup and relaunch (in `Prepared`).
    let held = admission(root)?;
    #[cfg(windows)]
    let parent = win::parent(plan.parent_pid, &plan.executable)?;
    attempt.save(
        &json!({"status":"waiting_for_shutdown","from_version":plan.from_version,"to_version":artifact.version,"artifact_id":artifact.id,"installer_sha256":artifact.sha256,"installer_bytes":artifact.size,"executable":plan.executable,"started_at":Utc::now(),"visible_readiness":"unverified"}),
    )?;
    writeln!(ready, "{READY}")
        .and_then(|_| ready.flush())
        .map_err(|_| "Update handshake could not be sent.")?;
    #[cfg(windows)]
    win::wait_parent(parent)?;
    *recover_application = Some(plan.executable.clone());
    if plan.request_expires <= Utc::now() {
        return Err("Browser approval expired before installation. Nothing was installed.".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Update verification runtime unavailable.")?;
    let verified = runtime.block_on(updates::revalidate(
        &updates::client()?,
        &plan.request_id,
        proof,
        artifact,
        root,
    ))?;
    mark_zone(&plan.installer)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut file = options
        .open(&plan.installer)
        .map_err(|_| "The verified installer is unavailable or being changed.")?;
    hash_locked(&mut file, artifact)?;
    nsis_header(&mut file, &verified)?;
    #[cfg(windows)]
    validate_manifest(&win::manifest(&plan.installer)?)?;
    if verified.expires_at <= Utc::now() || plan.request_expires <= Utc::now() {
        return Err("Approval expired while checking the installer. Nothing was installed.".into());
    }
    normal_context()?;
    // Setup cannot replace a program that is running or a file that is open.
    let install = plan
        .executable
        .parent()
        .ok_or("The existing installation directory is unavailable.")?
        .to_path_buf();
    let in_use = holders(&install, None)?;
    if !in_use.is_empty() {
        return Err(in_use_message(&in_use));
    }
    attempt.save(
        &json!({"status":"installing","from_version":plan.from_version,"to_version":artifact.version,"artifact_id":artifact.id,"installer_sha256":artifact.sha256,"installer_bytes":artifact.size,"executable":plan.executable,"visible_readiness":"unverified"}),
    )?;
    Ok((file, held, install))
}
/// The system time as Windows gives process creation times.
fn clock() -> u64 {
    #[cfg(windows)]
    {
        win::now()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The descendants of `root` (its id and creation time) in a process
/// snapshot `list` of (id, parent id) taken after the time `before`, each as
/// the handle `open` gave for it (with its creation time read through that
/// handle). Each id is opened once and its handle kept; callers act only
/// through these handles, so a process id reused after the walk can never be
/// stopped (Codex review of d79eaca, P1). A child is accepted only when its
/// handle's process was created no earlier than its parent's (an older
/// process with a reused parent id is not a child) and before `before` (a
/// process created after the snapshot began holds a reused id, not the one
/// the snapshot listed); the parents walked through are themselves held.
pub(crate) fn owned_descendants<P>(
    root: (u32, u64),
    before: u64,
    list: &[(u32, u32)],
    mut open: impl FnMut(u32) -> Option<(P, u64)>,
) -> Vec<(u32, P)> {
    let mut found = Vec::new();
    let mut seen = std::collections::BTreeSet::from([root.0]);
    let mut frontier = vec![root];
    while let Some((parent, born)) = frontier.pop() {
        for &(pid, ppid) in list {
            if ppid != parent || !seen.insert(pid) {
                continue;
            }
            let Some((handle, created)) = open(pid) else { continue };
            if created < born || created >= before {
                continue;
            }
            frontier.push((pid, created));
            found.push((pid, handle));
        }
    }
    found
}

/// What one look at the last update attempt found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Settle {
    /// Nothing more for this window to do.
    Done,
    /// Look again later: a helper holds the handoff lock, or setup may still
    /// be running.
    Later,
}
/// How long a window keeps looking (in the background) before it stops.
const SETTLE_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// At launch, settle the last update attempt without blocking the window:
/// remove the install-in-progress guard once setup is seen no longer
/// running, finish the receipt of an attempt whose helper is gone, and let a
/// running new app confirm its own version (visible readiness stays
/// unverified). While a helper holds the handoff lock or setup may still be
/// running, it looks again in the background.
pub fn confirm_launch() {
    let Ok(current) = current_exe() else { return };
    let version = verify::installed_version();
    if settle_once(version, &current) == Settle::Done {
        return;
    }
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        while started.elapsed() < SETTLE_FOR {
            let pause = if started.elapsed() < Duration::from_secs(60) { 1 } else { 5 };
            std::thread::sleep(Duration::from_secs(pause));
            if settle_once(version, &current) == Settle::Done {
                break;
            }
        }
    });
}

//// One look at the last attempt, made only while holding the handoff lock
/// (so only when no helper holds it), and every receipt write only for the
/// attempt the stored receipt already names (Codex re-review of 5d25940, P2).
/// A correction that cannot be saved stays pending and is tried again on
/// the next look; a later launch that finds the receipt still unsettled
/// corrects it itself (Codex review of 3f55bc2, P2).
pub(crate) fn settle_once(version: &str, current: &Path) -> Settle {
    let Ok(root) = updates::root() else {
        return Settle::Done;
    };
    let held = match take_active(&root) {
        Ok(Some(held)) => held,
        // A helper owns the attempt: it holds the lock from before READY
        // through setup and the relaunch request. While its guard is down,
        // Windows setup or its security prompt is open (review of 69dfe16, P2).
        Ok(None) => {
            seen(Some(Seen::SetupOpen));
            return Settle::Later;
        }
        // The lock could not be opened just now.
        Err(_) => return Settle::Later,
    };
    // Old update session folders, once per launch (review of 69dfe16, P3).
    sweep_once(&held);
    // 1. Setup that may still be running (the guard). Its end is established
    //    when its program is seen no longer running; until then, no work.
    match read_guard(&root) {
        Ok(None) => seen(None),
        Err(()) => {
            seen(Some(Seen::CannotTell));
            return Settle::Later;
        }
        Ok(Some(guard)) => match setup_runs(&guard) {
            Ok(true) => {
                seen(Some(Seen::Running));
                return Settle::Later;
            }
            Err(_) => {
                seen(Some(Seen::CannotTell));
                return Settle::Later;
            }
            Ok(false) => {
                if let Some(mut value) = stored_receipt(&root) {
                    let unsettled = matches!(value["status"].as_str(), Some("installing" | "installer_unconfirmed"));
                    if value["attempt"] == guard.attempt.as_str() && unsettled {
                        value["status"] = json!("installer_result_unknown");
                        value["setup"] = json!("unknown");
                        value["setup_end"] = json!("not_running");
                        value["message"] = json!("Windows setup was started, but Reelwright could not follow it to its end; it was not running when Reelwright looked for it.");
                        value["finished_at"] = json!(Utc::now());
                        // Not saved: the correction stays pending (below).
                        if held.put(&guard.attempt, &value, false).is_err() {
                            pending(Some((guard.attempt.clone(), value)));
                        }
                    }
                }
                // Setup's end is established, so the guard goes and work can start.
                if remove_guard(&held).is_err() {
                    return Settle::Later;
                }
                seen(None);
                if pending_correction().is_some() {
                    return Settle::Later;
                }
            }
        },
    }
    // 2. A correction this window could not save before: tried again while
    //    the stored receipt is still that attempt's.
    if let Some((attempt, value)) = pending_correction() {
        if stored_receipt(&root).as_ref().and_then(|v| v["attempt"].as_str()) != Some(attempt.as_str()) {
            pending(None);
        } else if held.put(&attempt, &value, false).is_ok() {
            pending(None);
        } else {
            return Settle::Later;
        }
    }
    // 3. A receipt left part-way by a helper that is gone (no guard: setup
    //    never started, or its end was established but not recorded).
    let Some(mut value) = stored_receipt(&root) else {
        return Settle::Done;
    };
    let Some(attempt) = value["attempt"].as_str().map(str::to_owned) else {
        return Settle::Done;
    };
    match value["status"].as_str() {
        Some("waiting_for_shutdown") => {
            value["status"] = json!("failed");
            value["setup"] = json!("not_started");
            value["message"] = json!("The update helper stopped before Windows setup started. Nothing was installed.");
            value["failed_at"] = json!(Utc::now());
        }
        // The helper reached setup, and its record of what followed could
        // not be saved (setup's end was established: no guard is left). Or
        // the receipt still says setup's end was not established, and the
        // guard is gone without the person's recorded choice: a window saw
        // setup no longer running but could not save that, in an earlier
        // launch (Codex review of 3f55bc2, P2), or the person's choice to
        // continue could not be saved. Either way it says only what is known.
        Some("installing" | "installer_unconfirmed") if value["setup_guard"] != "released_by_person" => {
            value["status"] = json!("installer_result_unknown");
            value["setup"] = json!("unknown");
            value["setup_end"] = json!("not_recorded");
            value["message"] = json!("Reelwright could not record what became of Windows setup for this update.");
            value["finished_at"] = json!(Utc::now());
        }
        Some("installer_finished") if value["to_version"] == version && normal_context().is_ok() => {
            let Ok(current) = current.canonicalize() else {
                return Settle::Done;
            };
            let Some(expected) = value["executable"].as_str() else {
                return Settle::Done;
            };
            if Path::new(expected).canonicalize().ok().as_ref() != Some(&current) {
                return Settle::Done;
            }
            value["status"] = json!("relaunch_version_confirmed");
            value["launched_version"] = json!(version);
            value["relaunch_at"] = json!(Utc::now());
        }
        _ => return Settle::Done,
    }
    // A write that fails stays pending: this window tries again, and says so.
    if held.put(&attempt, &value, false).is_err() {
        pending(Some((attempt, value)));
        return Settle::Later;
    }
    Settle::Done
}

/* ------------------------------------------------------------ old update session folders */

/// A session folder is kept this long after its last change, so a download
/// staged in another Reelwright window (its approval lasts at most about ten
/// minutes) is never removed under it.
const SWEEP_AFTER: Duration = Duration::from_secs(60 * 60);
fn sweep_after() -> Duration {
    #[cfg(test)]
    if let Some(age) = crate::update_testkit::sweep_after() {
        return age;
    }
    SWEEP_AFTER
}
/// The update folder this process has swept (once per launch).
static SWEPT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
/// The session folders this process staged: never swept by it.
static OWN_SESSIONS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Record a session folder this process staged (its current attempt).
pub(crate) fn own_session(session: &Path) {
    if let (Some(name), Ok(mut own)) = (session.file_name().and_then(|n| n.to_str()), OWN_SESSIONS.lock()) {
        own.push(name.to_owned());
    }
}
/// What a new launch starts with: nothing seen, nothing pending, nothing
/// swept or staged. The tests stand one process in for several launches.
#[cfg(test)]
pub(crate) fn new_launch() {
    pending(None);
    seen(None);
    if let Ok(mut swept) = SWEPT.lock() {
        *swept = None;
    }
    if let Ok(mut own) = OWN_SESSIONS.lock() {
        own.clear();
    }
}
/// An update session folder's name: `u-` and 24 characters.
fn session_name(name: &str) -> bool {
    name.starts_with("u-") && name.len() == 26 && verify::safe_id(name)
}
/// Once per launch, while holding the handoff lock (so no helper runs),
/// remove the folders of finished or abandoned attempts (review of
/// 69dfe16, P3), keeping the one the guard's setup runs from. A guard that
/// cannot be read keeps everything until a later look.
fn sweep_once(held: &Active) {
    if SWEPT.lock().ok().is_some_and(|s| s.as_deref() == Some(held.root.as_path())) {
        return;
    }
    let keep: Vec<String> = match read_guard(&held.root) {
        Err(()) => return,
        Ok(None) => Vec::new(),
        Ok(Some(guard)) => {
            let from = guard.installer.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_owned);
            std::iter::once(guard.attempt).chain(from).collect()
        }
    };
    sweep_sessions(held, &keep, sweep_after());
    if let Ok(mut swept) = SWEPT.lock() {
        *swept = Some(held.root.clone());
    }
}
/// Remove every update session folder in the update folder except those in
/// `keep`, those this process staged, and those changed within `older_than`.
/// Only plain folders named as sessions are touched (never a link, never
/// anything else in the update folder); what cannot be removed now (a file
/// still in use) is left for a later launch. Returns the names removed.
fn sweep_sessions(held: &Active, keep: &[String], older_than: Duration) -> Vec<String> {
    let own = OWN_SESSIONS.lock().map(|o| o.clone()).unwrap_or_default();
    let Ok(entries) = fs::read_dir(&held.root) else { return Vec::new() };
    let now = std::time::SystemTime::now();
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if !session_name(&name) || keep.contains(&name) || own.contains(&name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let link = false;
        if !meta.is_dir() || meta.file_type().is_symlink() || link {
            continue;
        }
        let old = meta.modified().ok().and_then(|at| now.duration_since(at).ok()).is_some_and(|age| age >= older_than);
        if old && fs::remove_dir_all(entry.path()).is_ok() {
            removed.push(name);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(bytes: &[u8]) -> Artifact {
        Artifact {
            raw: json!({}),
            id: "fixture".into(),
            version: "9.1.0".into(),
            size: bytes.len() as u64,
            sha256: verify::digest(bytes),
        }
    }
    #[test]
    fn locked_installer_rehash_rejects_mutated_or_truncated_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("installer.exe");
        let data = b"synthetic installer bytes";
        fs::write(&path, data).unwrap();
        hash_locked(&mut File::open(&path).unwrap(), &fixture(data)).unwrap();
        fs::write(&path, b"synthetic installer BYTEs").unwrap();
        assert!(hash_locked(&mut File::open(&path).unwrap(), &fixture(data)).is_err());
        fs::write(&path, b"short").unwrap();
        assert!(hash_locked(&mut File::open(&path).unwrap(), &fixture(data)).is_err());
    }
    #[test]
    fn approval_browser_url_has_exact_origin_and_request_id() {
        let _serial = crate::update_testkit::serial();
        crate::update_testkit::clear();
        for url in [
            "http://deloresai.com/native-updates/abcdefghijklmnopqrstuvwx",
            "https://evil.test/native-updates/abcdefghijklmnopqrstuvwx",
            "https://deloresai.com/native-updates/short",
            "https://deloresai.com/native-updates/abcdefghijklmnopqrstuvwx?proof=bad",
        ] {
            assert!(open_browser(url).is_err());
        }
        assert!(crate::update_testkit::opened_list().is_empty());
    }
    #[test]
    fn relative_or_missing_staging_paths_are_rejected() {
        assert!(plain(Path::new("relative/plan.json")).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert!(plain(&dir.path().join("missing")).is_err());
    }
    #[test]
    fn manifest_requires_exact_non_elevated_namespace_and_attributes() {
        let good = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1"><trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo></assembly>"#;
        validate_manifest(good.as_bytes()).unwrap();
        for bad in [
            good.replace("asInvoker", "requireAdministrator"),
            good.replace("asInvoker", "highestAvailable"),
            good.replace("uiAccess=\"false\"", "uiAccess=\"true\""),
            good.replace("asm.v3", "wrong.namespace"),
            good.replace("asInvoker", "as&#73;nvoker"),
            format!("<!DOCTYPE assembly>{good}"),
            format!("{good}{good}"),
        ] {
            assert!(validate_manifest(bad.as_bytes()).is_err());
        }
    }
    #[cfg(windows)]
    #[test]
    fn nsis_destination_is_exact_unquoted_final_physical_path() {
        let dir = tempfile::tempdir().unwrap();
        let location = dir.path().join("Reel wright");
        fs::create_dir(&location).unwrap();
        let argument = nsis_destination(&location).unwrap();
        assert!(argument.starts_with("/D="));
        assert!(argument.ends_with("\\Reel wright"));
        assert!(!argument.contains('"'));
        assert!(!argument.contains("/S"));
        assert_eq!(
            plain(Path::new(&argument[3..])).unwrap(),
            plain(&location).unwrap()
        );
    }
    /// Review of 69dfe16 (P1): setup is started in Tauri's update mode, so
    /// an upgrade never runs the old uninstaller (its "Delete the application
    /// data" box, the shortcuts' removal). `/UPDATE` comes first and `/D=`
    /// stays last and unquoted (NSIS reads everything after it as the path);
    /// setup stays interactive (no `/S`, no `/P`).
    #[cfg(windows)]
    #[test]
    fn setup_is_started_in_update_mode_with_the_destination_last() {
        let dir = tempfile::tempdir().unwrap();
        let location = dir.path().join("Reel wright");
        fs::create_dir(&location).unwrap();
        let parameters = nsis_parameters(&location).unwrap();
        assert_eq!(parameters, format!("/UPDATE {}", nsis_destination(&location).unwrap()));
        let (switches, path) = parameters.split_once(" /D=").unwrap();
        assert_eq!(switches.split_whitespace().collect::<Vec<_>>(), ["/UPDATE"], "{parameters}");
        assert_eq!(plain(Path::new(path)).unwrap(), plain(&location).unwrap());
        assert_eq!(parameters.matches("/D=").count(), 1);
        assert!(!parameters.contains('"'));
        // The switch is the one Tauri's generated setup reads (installer.nsi:
        // `${GetOptions} $CMDLINE "/UPDATE" $UpdateMode`); NSIS strips `/D=...`
        // from $CMDLINE, so it must come before it.
        assert!(parameters.find("/UPDATE").unwrap() < parameters.find("/D=").unwrap());
    }
    #[cfg(windows)]
    #[test]
    fn downloaded_file_keeps_windows_internet_zone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture.exe");
        fs::write(&file, b"synthetic package").unwrap();
        win::mark_download(&file).unwrap();
        let zone = PathBuf::from(format!("{}:Zone.Identifier", file.display()));
        assert_eq!(
            fs::read(zone).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://deloresai.com/\r\n"
        );
        assert_eq!(fs::read(file).unwrap(), b"synthetic package");
    }

    use crate::update_testkit as kit;
    use std::sync::{Arc, Mutex};

    fn now_ms() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    }
    /// The helper's READY output, with the time it was written.
    #[derive(Clone, Default)]
    struct Ready(Arc<Mutex<(Vec<u8>, u128)>>);
    impl Write for Ready {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let mut ready = self.0.lock().unwrap();
            if ready.1 == 0 {
                ready.1 = now_ms();
            }
            ready.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Ready {
        fn wait(&self, seconds: u64) -> (Vec<u8>, u128) {
            for _ in 0..seconds * 20 {
                let ready = self.0.lock().unwrap().clone();
                if ready.0.ends_with(b"\n") {
                    return ready;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            self.0.lock().unwrap().clone()
        }
    }

    /// One handoff staged the way `start` leaves it, in a temporary install:
    /// a request approved at the fake Marketplace, the verified installer
    /// (the stub with an NSIS header), the staged helper (a byte-identical
    /// copy of the "app"), the plan, and the "app" itself running as the
    /// parent (the stub as `Reel Install\reelwright.exe`, sleeping `parent_ms`).
    struct Handoff {
        env: kit::Env,
        _market: kit::FakeMarketplace,
        plan: PathBuf,
        installer: PathBuf,
        verifier: String,
        parent: std::process::Child,
    }
    fn handoff(parent_ms: u64) -> Handoff {
        let env = kit::Env::new();
        let staged = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", staged.bytes.clone(), staged.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        let verifier = kit::random_proof();
        let expires = Utc::now() + chrono::Duration::minutes(9);
        let id = market.approved_request(&verifier, expires);
        let session = env.root.join(format!("u-{}", &verify::digest(id.as_bytes())[..24]));
        fs::create_dir(&session).unwrap();
        let installer = session.join(STAGED_INSTALLER);
        fs::write(&installer, &staged.bytes).unwrap();
        fs::copy(&env.app_exe, session.join(STAGED_HELPER)).unwrap();
        kit::set_current_exe(Some(session.join(STAGED_HELPER)));
        let parent = std::process::Command::new(&env.app_exe)
            .args(["--sleep", &parent_ms.to_string()])
            .spawn()
            .unwrap();
        let plan = Plan {
            schema: 1,
            parent_pid: parent.id(),
            executable: plain(&env.app_exe).unwrap(),
            installer: plain(&installer).unwrap(),
            artifact: market.artifact(),
            envelope: market.acquisition(),
            request_id: id,
            request_expires: expires,
            from_version: "0.1.0".into(),
        };
        let plan_path = session.join("plan.json");
        fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        Handoff { env, _market: market, plan: plan_path, installer, verifier, parent }
    }
    fn run(handoff: &Handoff) -> (std::thread::JoinHandle<()>, Ready) {
        let args = vec![
            OsString::from("reelwright.exe"),
            OsString::from(FLAG),
            handoff.plan.clone().into_os_string(),
        ];
        let ready = Ready::default();
        let mut out = ready.clone();
        let proof = handoff.verifier.clone();
        let thread = std::thread::spawn(move || run_helper(&args, &mut proof.as_bytes(), &mut out));
        (thread, ready)
    }
    fn receipt(env: &kit::Env) -> Value {
        serde_json::from_slice(&fs::read(env.root.join("last-update.json")).unwrap()).unwrap()
    }
    /// The attempt id a handoff's helper owns: its session folder's name.
    fn attempt_of(h: &Handoff) -> String {
        h.plan.parent().unwrap().file_name().unwrap().to_str().unwrap().to_owned()
    }
    /// A finished earlier attempt's receipt, written as the shared receipt; its bytes.
    fn earlier_receipt(env: &kit::Env) -> Vec<u8> {
        let bytes = serde_json::to_vec_pretty(&json!({"schema":1,"attempt":"u-earlier00000000000000000","status":"relaunch_version_confirmed","setup":"finished","installer_exit_code":0,"from_version":"0.0.9","to_version":"0.1.0","launched_version":"0.1.0","relaunch":"requested","visible_readiness":"unverified"})).unwrap();
        fs::write(env.root.join(RECEIPT), &bytes).unwrap();
        bytes
    }
    /// Write `stub-setup.txt` beside the staged installer (what setup does).
    fn setup_does(h: &Handoff, lines: &str) {
        fs::write(h.installer.with_file_name("stub-setup.txt"), lines).unwrap();
    }
    /// Wait (bounded) for the stub setup's `end` line; its time.
    fn setup_end(h: &Handoff, seconds: u64) -> u128 {
        for _ in 0..seconds * 10 {
            if let Some(end) = kit::read_log(&h.installer).iter().find(|l| l.get("event") == Some("end")) {
                return end.at();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("setup never ended: {:?}", kit::read_log(&h.installer));
    }

    /// (b) The helper end to end with a stub installer: READY while the app
    /// still runs; admission held so no job can start; the parent waited for;
    /// revalidation; the locked rehash, NSIS header and asInvoker manifest;
    /// setup started only after the app exited, in Tauri's update mode with
    /// the raw `/D=<install dir>` as its last argument (`/UPDATE /D=...`); the
    /// receipt; the relaunch of the exact app; and the new app's version
    /// confirmation.
    #[cfg(windows)]
    #[test]
    fn helper_end_to_end_with_a_stub_installer_and_relaunch() {
        let _serial = kit::serial();
        let mut h = handoff(2500);
        let (thread, ready) = run(&h);
        let (line, ready_at) = ready.wait(20);
        assert_eq!(line, b"REELWRIGHT_UPDATE_READY\n");
        // From READY through relaunch the helper holds admission: no Reelwright window can start work.
        let admission = crate::update_storage::Admission::at(&h.env.root);
        assert!(admission.enter("a film is being made").is_err());
        thread.join().unwrap();
        h.parent.wait().unwrap();

        let app = kit::read_log(&h.env.app_exe);
        let exit_at = app.iter().find(|l| l.get("event") == Some("exit")).expect("the app exited").at();
        assert!(ready_at < exit_at, "READY was sent while the app was still running");
        let setup = kit::wait_log(&h.installer, 1, 10);
        assert_eq!(setup.len(), 1, "setup ran once: {setup:?}");
        assert!(setup[0].at() >= exit_at, "setup started only after the app exited");
        let cmdline = setup[0].get("cmdline").unwrap();
        let install = plain(&h.env.install).unwrap();
        let destination = format!("/D={}", install.to_str().unwrap().trim_start_matches(r"\\?\"));
        // Tauri's update mode (review of 69dfe16, P1), then the raw destination last.
        assert!(cmdline.ends_with(&format!(" /UPDATE {destination}")), "{cmdline}");
        assert_eq!(cmdline.matches("/D=").count(), 1);
        assert_eq!(cmdline.matches("/UPDATE").count(), 1);
        // The switches Windows passed, between the quoted program and /D=: only /UPDATE.
        let (program, rest) = match cmdline.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap(),
            None => cmdline.split_once(' ').unwrap(),
        };
        assert!(program.ends_with(STAGED_INSTALLER), "{cmdline}");
        let switches: Vec<&str> = rest.split(" /D=").next().unwrap().split_whitespace().collect();
        assert_eq!(switches, ["/UPDATE"], "never silent (/S) or passive (/P): {cmdline}");
        assert!(!cmdline.contains(&h.verifier));

        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_finished", "{saved}");
        assert_eq!(saved["installer_exit_code"], 0);
        assert_eq!(saved["from_version"], "0.1.0");
        assert_eq!(saved["to_version"], "9.0.0");
        assert_eq!(saved["visible_readiness"], "unverified");
        assert_eq!(saved["setup"], "finished");
        assert_eq!(saved["setup_end"], "observed");
        assert_eq!(saved["relaunch"], "requested");
        assert_eq!(saved["attempt"], attempt_of(&h));
        assert!(saved.get("user_state").is_none(), "no unverified claim about user data: {saved}");
        // Setup's end was observed: no install-in-progress guard is left.
        assert!(!guard_path(&h.env.root).exists());
        // The relaunch is a request to start the exact app, made after setup ended.
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        let relaunch = app.iter().find(|l| l.get("event") == Some("run")).expect("relaunch requested");
        assert!(relaunch.at() >= setup[0].at());
        // The renderer's projection carries no path, plan or proof.
        let public = last_receipt().unwrap().to_string();
        assert!(!public.contains("Reel Install") && !public.contains("executable") && !public.contains(&h.verifier), "{public}");
        // Admission is free again once the helper has gone.
        drop(admission.enter("a film is being made").unwrap());
        // The Internet-zone mark was requested for exactly the installer (recorded, not written: it would prompt).
        assert_eq!(kit::zoned(), [plain(&h.installer).unwrap()]);
        // The new app confirms its own version at the exact path; visible readiness stays unverified.
        assert_eq!(settle_once("9.0.0", &h.env.app_exe), Settle::Done);
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "relaunch_version_confirmed");
        assert_eq!(saved["launched_version"], "9.0.0");
        assert_eq!(saved["visible_readiness"], "unverified");
        assert_eq!(saved["attempt"], attempt_of(&h));
    }

    /// The helper refuses setup while a program under `bin\` runs (here, the
    /// way an outside session's rw-agent-mcp.exe would), and reopens the app.
    #[cfg(windows)]
    #[test]
    fn helper_refuses_setup_while_anything_holds_a_file_under_bin() {
        let _serial = kit::serial();
        let mut h = handoff(800);
        let mcp = h.env.install.join("bin").join("rw-agent-mcp.exe");
        fs::copy(kit::stub_exe(), &mcp).unwrap();
        let mut outside = std::process::Command::new(&mcp).args(["--sleep", "60000"]).spawn().unwrap();
        kit::wait_log(&mcp, 1, 10);
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let _ = outside.kill();
        let _ = outside.wait();
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "failed", "{saved}");
        let message = saved["message"].as_str().unwrap();
        assert!(message.contains("still in use") && message.contains("outside Claude or Codex"), "{message}");
        assert!(kit::read_log(&h.installer).is_empty(), "setup never ran");
        // A failure after the app closed reopens it.
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        assert!(app.iter().any(|l| l.get("event") == Some("run")), "{app:?}");
    }

    /// A changed installer is refused after the parent exits; setup never runs.
    #[cfg(windows)]
    #[test]
    fn helper_refuses_an_installer_changed_after_download() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        let mut bytes = fs::read(&h.installer).unwrap();
        bytes[100] ^= 1;
        fs::write(&h.installer, bytes).unwrap();
        let (thread, _) = run(&h);
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "failed");
        assert!(saved["message"].as_str().unwrap().contains("Installer hash changed"), "{saved}");
        assert!(kit::read_log(&h.installer).is_empty());
    }

    /// Before READY nothing changes: a helper that is not running from its
    /// session, or not a copy of the app, is refused without a handshake,
    /// and (Codex re-review of 5d25940, P2) without a word written: the
    /// last attempt's receipt stays byte for byte as it was.
    #[cfg(windows)]
    #[test]
    fn helper_refuses_a_foreign_binary_before_ready() {
        let _serial = kit::serial();
        let mut h = handoff(300);
        let earlier = earlier_receipt(&h.env);
        let helper = h.plan.with_file_name(STAGED_HELPER);
        fs::write(&helper, b"not the app").unwrap();
        let (thread, ready) = run(&h);
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(ready.0.lock().unwrap().0.is_empty(), "no READY");
        assert_eq!(fs::read(h.env.root.join(RECEIPT)).unwrap(), earlier, "the earlier receipt is untouched");
        assert!(!guard_path(&h.env.root).exists());
    }

    /// Codex review of d79eaca (P2): setup's outcome stays in the receipt when
    /// the relaunch after it fails; the relaunch's outcome is added beside it,
    /// never put in its place.
    #[cfg(windows)]
    #[test]
    fn helper_keeps_setups_outcome_when_the_relaunch_fails() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        // Setup exits 0 but moves the app away, so the relaunch cannot find it.
        fs::write(h.installer.with_file_name("stub-setup.txt"), format!("move-away={}\n", h.env.app_exe.display())).unwrap();
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert_eq!(kit::wait_log(&h.installer, 1, 10).len(), 1, "setup ran once");
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_finished", "{saved}");
        assert_eq!(saved["setup"], "finished");
        assert_eq!(saved["installer_exit_code"], 0);
        assert_eq!(saved["relaunch"], "failed");
        assert!(saved["relaunch_message"].as_str().unwrap().contains("Open Reelwright from its Windows shortcut"), "{saved}");
        assert!(saved.get("user_state").is_none());
        // What the window is shown carries both outcomes.
        let public = last_receipt().unwrap();
        assert_eq!((public["status"].as_str(), public["setup"].as_str(), public["relaunch"].as_str()), (Some("installer_finished"), Some("finished"), Some("failed")));
        assert!(public["relaunch_message"].is_string());
    }

    /// A cancelled or failed setup is recorded with its exit code (not as a
    /// generic failure, and with no claim that nothing changed), and the app
    /// at its path is opened again.
    #[cfg(windows)]
    #[test]
    fn helper_records_a_cancelled_setup_with_its_exit_code_and_reopens_the_app() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        fs::write(h.installer.with_file_name("stub-setup.txt"), "exit=1\n").unwrap();
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_cancelled_or_failed", "{saved}");
        assert_eq!(saved["setup"], "cancelled_or_failed");
        assert_eq!(saved["installer_exit_code"], 1);
        assert_eq!(saved["relaunch"], "requested");
        assert!(saved.get("message").is_none(), "{saved}");
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        assert!(app.iter().any(|l| l.get("event") == Some("run")), "{app:?}");
    }

    /// Codex review of d79eaca (P2): when the files setup replaces cannot all
    /// be listed (here a link under `bin\`, which is never followed), the
    /// app's check and the helper's both refuse: setup never runs, the
    /// receipt says why, and the old app is opened again.
    #[cfg(windows)]
    #[test]
    fn helper_refuses_setup_when_its_program_files_cannot_all_be_listed() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        let elsewhere = tempfile::tempdir().unwrap();
        let made = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(h.env.install.join("bin").join("models"))
            .arg(elsewhere.path())
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(holders(&h.env.install, None).unwrap_err().contains("could not list every one of its program files"));
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "failed", "{saved}");
        assert_eq!(saved["setup"], "not_started");
        assert!(saved["message"].as_str().unwrap().contains("could not list every one of its program files"), "{saved}");
        assert!(kit::read_log(&h.installer).is_empty(), "setup never ran");
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        assert!(app.iter().any(|l| l.get("event") == Some("run")), "{app:?}");
    }

    /// Codex review of d79eaca (P1): the app pins the staged helper and its
    /// session folder, verifies the helper through the pinned handle, and
    /// holds both through launch and READY. A helper changed before the pin
    /// is refused and never started; once pinned, nothing can write, rename
    /// or delete it or rename its folders, and the verified copy is what runs.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn start_pins_the_verified_helper_through_launch_and_refuses_a_changed_one() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let staged = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", staged.bytes.clone(), staged.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        kit::set_current_exe(Some(env.app_exe.clone()));
        let artifact = verify::artifact(&market.artifact()).unwrap();
        let verified = verify::verify(&market.acquisition(), &artifact, Utc::now()).unwrap();
        let expires = Utc::now() + chrono::Duration::minutes(9);
        let request = || {
            let verifier = kit::random_proof();
            let id = market.approved_request(&verifier, expires);
            let session = env.root.join(format!("u-{}", &verify::digest(id.as_bytes())[..24]));
            fs::create_dir(&session).unwrap();
            let installer = session.join(STAGED_INSTALLER);
            fs::write(&installer, &staged.bytes).unwrap();
            (verifier, id, session, installer)
        };

        // Changed between the copy and the pin (one byte appended: still a
        // runnable program): refused, and never started.
        let (verifier, id, session, installer) = request();
        kit::set_staging_probe(Some(Box::new(|stage: &str, helper: &Path| {
            if stage == "copied" {
                OpenOptions::new().append(true).open(helper).unwrap().write_all(b"x").unwrap();
            }
        })));
        let refused = start(&installer, &verified, &id, &verifier, expires).await.unwrap_err();
        assert!(refused.contains("failed verification"), "{refused}");
        assert!(kit::read_log(&session.join(STAGED_HELPER)).is_empty(), "the changed helper never ran");

        // Pinned: every change is refused while start holds the pins.
        let (verifier, id, session, installer) = request();
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let seen = attempts.clone();
        let root = env.root.clone();
        kit::set_staging_probe(Some(Box::new(move |stage: &str, helper: &Path| {
            if stage != "pinned" {
                return;
            }
            let folder = helper.parent().unwrap().to_path_buf();
            let mut seen = seen.lock().unwrap();
            seen.push(("write the helper", OpenOptions::new().write(true).open(helper).is_ok()));
            seen.push(("append to the helper", OpenOptions::new().append(true).open(helper).is_ok()));
            seen.push(("delete the helper", fs::remove_file(helper).is_ok()));
            seen.push(("rename the helper", fs::rename(helper, folder.join("moved.exe")).is_ok()));
            seen.push(("rename its session folder", fs::rename(&folder, folder.with_extension("moved")).is_ok()));
            let aside = root.with_file_name("updates-moved");
            let moved = fs::rename(&root, &aside).is_ok();
            if moved {
                let _ = fs::rename(&aside, &root);
            }
            seen.push(("rename the update folder", moved));
        })));
        start(&installer, &verified, &id, &verifier, expires).await.unwrap();
        kit::set_staging_probe(None);
        let attempts = attempts.lock().unwrap().clone();
        assert_eq!(attempts.len(), 6, "the pinned stage was reached once: {attempts:?}");
        for (what, done) in attempts {
            assert!(!done, "{what} succeeded while the helper was pinned");
        }
        // The verified copy is what ran, with the proof on its pipe.
        let log = kit::read_log(&session.join(STAGED_HELPER));
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0].get("stdin"), Some(verifier.as_str()));
        assert_eq!(fs::read(session.join(STAGED_HELPER)).unwrap(), fs::read(&env.app_exe).unwrap());
    }

    /// Codex review of d79eaca (P1): sidecars are stopped only through the
    /// handles opened, once each, while walking this app's descendants. A
    /// listed id whose process now was created after the snapshot began (a
    /// reused id) is never taken, nor is a process older than its listed
    /// parent; nothing is opened again by id afterwards.
    #[test]
    fn sidecar_stop_acts_only_through_handles_verified_once() {
        use std::collections::HashMap;
        // This app is 100, created at 1000; the snapshot began at 5000.
        let list = [(200, 100), (300, 200), (400, 100), (450, 400), (500, 100), (600, 999), (700, 100), (100, 50)];
        let created: HashMap<u32, u64> = HashMap::from([(200, 2000), (300, 2500), (400, 6000), (450, 6100), (500, 500), (600, 2000)]);
        let mut opened = Vec::new();
        let owned = owned_descendants((100, 1000), 5000, &list, |pid| {
            opened.push(pid);
            created.get(&pid).map(|&t| (format!("handle {pid}"), t))
        });
        assert_eq!(owned, [(200, "handle 200".to_owned()), (300, "handle 300".to_owned())]);
        // 400 holds a reused id (created after the snapshot began), so its listed
        // child 450 is never reached; 500 is older than its listed parent; 700
        // could not be opened; 600 is another program's child.
        opened.sort();
        assert_eq!(opened, [200, 300, 400, 500, 700], "each id was opened once, during the walk");
    }

    /// The app's half of the handshake: the proof goes on stdin, never as an
    /// argument; a helper that does not confirm READY leaves the app open.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn start_keeps_the_app_open_unless_the_helper_confirms_ready() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let staged = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", staged.bytes.clone(), staged.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        kit::set_current_exe(Some(env.app_exe.clone()));
        let artifact = verify::artifact(&market.artifact()).unwrap();
        let verified = verify::verify(&market.acquisition(), &artifact, Utc::now()).unwrap();
        let expires = Utc::now() + chrono::Duration::minutes(9);
        for silent in [false, true] {
            let verifier = kit::random_proof();
            let id = market.approved_request(&verifier, expires);
            let session = env.root.join(format!("u-{}", &verify::digest(id.as_bytes())[..24]));
            fs::create_dir(&session).unwrap();
            let installer = session.join(STAGED_INSTALLER);
            fs::write(&installer, &staged.bytes).unwrap();
            if silent {
                fs::write(session.join("stub-mode.txt"), "silent").unwrap();
            }
            let result = start(&installer, &verified, &id, &verifier, expires).await;
            let log = kit::read_log(&session.join(STAGED_HELPER));
            assert_eq!(log.len(), 1, "{log:?}");
            assert_eq!(log[0].get("stdin"), Some(verifier.as_str()));
            let cmdline = log[0].get("cmdline").unwrap();
            assert!(cmdline.contains(FLAG) && cmdline.contains("plan.json") && !cmdline.contains(&verifier));
            let plan = fs::read_to_string(session.join("plan.json")).unwrap();
            assert!(!plan.contains(&verifier));
            let plan: Value = serde_json::from_str(&plan).unwrap();
            assert_eq!(plan["parent_pid"], std::process::id());
            assert_eq!(plan["from_version"], verify::installed_version());
            assert_eq!(fs::read(session.join(STAGED_HELPER)).unwrap(), fs::read(&env.app_exe).unwrap());
            if silent {
                assert!(result.unwrap_err().contains("remains open"));
            } else {
                result.unwrap();
            }
            // A handoff is never attempted twice from the same session.
            assert!(start(&installer, &verified, &id, &verifier, expires).await.is_err());
        }
    }

    /// Review of 69dfe16 (P3): the app waits up to a minute for the helper's
    /// READY (a freshly copied, unsigned helper can be held up by an antivirus
    /// scan before it runs). A helper that answers after 22 seconds, past the
    /// old 20-second wait, is accepted.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn start_waits_up_to_a_minute_for_a_slow_helpers_ready() {
        assert_eq!(READY_WAIT, Duration::from_secs(60));
        let _serial = kit::serial();
        let env = kit::Env::new();
        let staged = kit::installer_bytes(&kit::stub_exe());
        let market = kit::FakeMarketplace::start(&env, "9.0.0", staged.bytes.clone(), staged.header_offset);
        kit::set_origin(Some(market.origin.clone()));
        kit::set_current_exe(Some(env.app_exe.clone()));
        let artifact = verify::artifact(&market.artifact()).unwrap();
        let verified = verify::verify(&market.acquisition(), &artifact, Utc::now()).unwrap();
        let expires = Utc::now() + chrono::Duration::minutes(9);
        let verifier = kit::random_proof();
        let id = market.approved_request(&verifier, expires);
        let session = env.root.join(format!("u-{}", &verify::digest(id.as_bytes())[..24]));
        fs::create_dir(&session).unwrap();
        let installer = session.join(STAGED_INSTALLER);
        fs::write(&installer, &staged.bytes).unwrap();
        fs::write(session.join("stub-mode.txt"), "late=22000").unwrap();
        let started = std::time::Instant::now();
        start(&installer, &verified, &id, &verifier, expires).await.unwrap();
        assert!(started.elapsed() >= Duration::from_secs(22), "READY came late: {:?}", started.elapsed());
        assert_eq!(kit::read_log(&session.join(STAGED_HELPER)).len(), 1);
    }

    /// The app stops its own sidecars under `bin\` before the handoff; a
    /// program an outside session started there is named, never stopped.
    #[cfg(windows)]
    #[test]
    fn own_sidecars_stop_and_outside_holders_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("Reel Install");
        let bin = install.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(kit::stub_exe(), install.join("reelwright.exe")).unwrap();
        let (voice, mcp) = (bin.join("rw-voice.exe"), bin.join("rw-agent-mcp.exe"));
        fs::copy(kit::stub_exe(), &voice).unwrap();
        fs::copy(kit::stub_exe(), &mcp).unwrap();
        assert!(holders(&install, None).unwrap().is_empty());
        let mut own = std::process::Command::new(&voice).args(["--sleep", "60000"]).spawn().unwrap();
        // Started through cmd's `start`, so its parent is gone: not this app's child.
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("cmd.exe");
            cmd.raw_arg(format!("/d /c start \"\" \"{}\" --sleep 60000", mcp.display()))
                .creation_flags(0x08000000);
            assert!(cmd.status().unwrap().success());
        }
        kit::wait_log(&voice, 1, 10);
        let outside = kit::wait_log(&mcp, 1, 10)[0].get("pid").unwrap().to_owned();
        assert!(!holders(&install, None).unwrap().is_empty());
        assert_eq!(stop_own_sidecars(&install), 1);
        assert!(own.wait().unwrap().code() == Some(1));
        let left = holders(&install, None).unwrap();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(in_use_message(&left).contains("outside Claude or Codex"));
        // Excluding a process by id leaves the rest reported (the app excludes itself).
        assert_eq!(holders(&install, Some(std::process::id())).unwrap().len(), 1);
        std::process::Command::new("taskkill").args(["/PID", &outside, "/F"]).status().unwrap();
        for _ in 0..50 {
            if holders(&install, None).unwrap().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the outside program still holds bin");
    }

    /// The isolated installed vN -> vN+1 rehearsal (docs/UPDATER.md, "Rehearsal").
    /// A person runs it by hand on a Windows account with no real Reelwright
    /// install: it starts the installed vN Reelwright, runs the helper against
    /// it with the real vN+1 NSIS installer (a loopback Marketplace and
    /// synthetic keys stand in for deloresai.com), opens ordinary Windows setup
    /// for the person to click through, and checks the result. It is not
    /// production acceptance: the browser approval and the real Marketplace
    /// are not part of it.
    #[cfg(windows)]
    #[test]
    #[ignore = "a person runs this by hand: it opens Reelwright and Windows setup (docs/UPDATER.md, Rehearsal)"]
    fn rehearsal_installed_vn_to_vn1() {
        let _serial = kit::serial();
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name} (docs/UPDATER.md, Rehearsal)"));
        let install = plain(Path::new(&var("RW_REHEARSAL_INSTALL"))).unwrap();
        let setup = PathBuf::from(var("RW_REHEARSAL_INSTALLER"));
        let (from, to) = (var("RW_REHEARSAL_FROM"), var("RW_REHEARSAL_TO"));
        let app = install.join(EXECUTABLE);
        assert!(app.is_file(), "vN is installed in RW_REHEARSAL_INSTALL");
        assert_eq!(setup.file_name().and_then(|n| n.to_str()), Some(verify::installer_name(&to).as_str()), "the installer keeps the one asset name");
        // Representative data in the install folder that setup must leave alone
        // (the default install folder is also the component store's parent).
        let keep = [
            install.join("components").join("rehearsal-component.bin"),
            install.join("Publishing").join("rehearsal.json"),
            install.join("updates-rehearsal-film").join("brief.md"),
        ];
        for (i, file) in keep.iter().enumerate() {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            if !file.exists() {
                fs::write(file, format!("rehearsal data {i}")).unwrap();
            }
        }
        let kept: Vec<Vec<u8>> = keep.iter().map(|f| fs::read(f).unwrap()).collect();
        let before = verify::digest(&fs::read(&app).unwrap());

        let env = kit::Env::new();
        kit::set_zone(true); // Windows' downloaded-file warning, exactly as a real update shows it
        let bytes = fs::read(&setup).unwrap();
        let offset = kit::find_nsis_header(&bytes).expect("a real NSIS installer");
        let market = kit::FakeMarketplace::start(&env, &to, bytes.clone(), offset);
        kit::set_origin(Some(market.origin.clone()));
        let verifier = kit::random_proof();
        let expires = Utc::now() + chrono::Duration::minutes(9);
        let id = market.approved_request(&verifier, expires);
        let session = env.root.join(format!("u-{}", &verify::digest(id.as_bytes())[..24]));
        fs::create_dir(&session).unwrap();
        let installer = session.join(STAGED_INSTALLER);
        fs::write(&installer, &bytes).unwrap();
        fs::copy(&app, session.join(STAGED_HELPER)).unwrap();
        kit::set_current_exe(Some(session.join(STAGED_HELPER)));
        let mut parent = std::process::Command::new(&app).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(8));
        let plan = Plan {
            schema: 1,
            parent_pid: parent.id(),
            executable: app.clone(),
            installer: plain(&installer).unwrap(),
            artifact: market.artifact(),
            envelope: market.acquisition(),
            request_id: id,
            request_expires: expires,
            from_version: from.clone(),
        };
        let plan_path = session.join("plan.json");
        fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let args = vec![OsString::from("reelwright.exe"), OsString::from(FLAG), plan_path.into_os_string()];
        let ready = Ready::default();
        let mut out = ready.clone();
        let thread = std::thread::spawn(move || run_helper(&args, &mut verifier.as_bytes(), &mut out));
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        // What the app does after READY: stop its own sidecars, then exit.
        stop_own_sidecars(&install);
        let _ = parent.kill();
        let _ = parent.wait();
        println!("Windows setup opens now. Click through it; Reelwright should open again afterwards.");
        thread.join().unwrap();
        let saved = receipt(&env);
        println!("receipt: {saved:#}");
        assert_eq!(saved["status"], "installer_finished");
        assert_eq!(saved["installer_exit_code"], 0);
        let entry = std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Reelwright", "/v", "DisplayVersion"])
            .output()
            .unwrap();
        let entry = String::from_utf8_lossy(&entry.stdout).into_owned();
        assert!(entry.contains(&to), "Windows' Apps entry names {to}: {entry}");
        assert_ne!(verify::digest(&fs::read(&app).unwrap()), before, "setup replaced reelwright.exe");
        for (file, before) in keep.iter().zip(kept) {
            assert_eq!(fs::read(file).unwrap(), before, "{} was kept", file.display());
        }
        std::thread::sleep(Duration::from_secs(5));
        let running = holders(&install, None).unwrap();
        println!("running from the installation now: {running:?}");
        assert!(!running.is_empty(), "Reelwright was reopened (a process start; whether its window works is for the person to judge)");
    }

    use crate::update_storage::{Admission, Refused, work};

    /// Codex re-review of 5d25940 (P1): when Windows gives no waitable handle
    /// for setup, or the wait on it fails, setup may still be running. The
    /// helper keeps the install-in-progress guard and both locks, finds setup
    /// by its exact program file, waits on the process found, and only then
    /// saves setup's outcome, removes the guard and reopens the app. Here the
    /// stub setup runs on for 2.5 s after its handle is lost: no work is
    /// admitted meanwhile, and the relaunch comes after setup's end.
    #[cfg(windows)]
    #[test]
    fn helper_follows_a_still_running_setup_it_could_not_wait_on_before_reopening() {
        let _serial = kit::serial();
        for mode in [kit::SetupHandle::Dropped, kit::SetupHandle::WaitFails] {
            let mut h = handoff(500);
            kit::set_setup_handle(mode);
            setup_does(&h, "sleep=2500\nexit=0\n");
            let (thread, ready) = run(&h);
            assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
            assert_eq!(kit::wait_log(&h.installer, 1, 15).len(), 1, "{mode:?}: setup started");
            std::thread::sleep(Duration::from_millis(600));
            assert!(kit::read_log(&h.installer).iter().all(|l| l.get("event") != Some("end")), "{mode:?}: setup still runs");
            // Setup runs and its launch handle showed nothing: no work, the guard down, not reopened.
            let admission = Admission::at(&h.env.root);
            assert!(admission.enter(work::FILM).is_err(), "{mode:?}");
            assert!(guard_path(&h.env.root).exists(), "{mode:?}");
            assert_eq!(receipt(&h.env)["status"], "installing", "{mode:?}");
            assert!(kit::read_log(&h.env.app_exe).iter().all(|l| l.get("event") != Some("run")), "{mode:?}: not reopened while setup runs");
            assert_eq!(settle_once("9.0.0", &h.env.app_exe), Settle::Later, "{mode:?}: a window waits for the helper");
            // Review of 69dfe16 (P2): the window says setup (or its prompt) is open, and offers no way past it.
            let view = guard_view().unwrap();
            assert_eq!((view["state"].as_str(), view["can_continue"].as_bool()), (Some("setup_open"), Some(false)), "{mode:?}: {view}");
            assert!(view["message"].as_str().unwrap().contains("look for it on the taskbar"), "{view}");
            thread.join().unwrap();
            h.parent.wait().unwrap();
            let ended = setup_end(&h, 5);
            let saved = receipt(&h.env);
            assert_eq!(saved["status"], "installer_finished", "{mode:?}: {saved}");
            assert_eq!(saved["setup_end"], "observed_by_path", "{mode:?}");
            assert!(saved["followed_because"].is_string(), "{mode:?}: {saved}");
            assert_eq!(saved["installer_exit_code"], 0);
            assert_eq!(saved["relaunch"], "requested");
            assert!(!guard_path(&h.env.root).exists(), "{mode:?}: the guard goes once setup has ended");
            let app = kit::wait_log(&h.env.app_exe, 3, 10);
            let relaunch = app.iter().find(|l| l.get("event") == Some("run")).expect("relaunch requested");
            assert!(relaunch.at() >= ended, "{mode:?}: reopened only after setup ended");
            drop(admission.enter(work::FILM).unwrap());
        }
    }

    /// Codex re-review of 5d25940 (P1): when setup's end cannot be
    /// established (no handle, and the list of running programs cannot be
    /// read), the helper keeps the guard, does not reopen the app, says so in
    /// the receipt and exits. With the helper's locks gone, the guard alone
    /// keeps work and installs out. A window's settle keeps it while it cannot
    /// tell and while setup is seen running; once setup has ended, it removes
    /// the guard, records what it saw, and work is admitted.
    #[cfg(windows)]
    #[test]
    fn a_setup_whose_end_cannot_be_established_keeps_work_out_across_launches() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        kit::set_setup_handle(kit::SetupHandle::Dropped);
        kit::set_process_list_fails(true);
        setup_does(&h, "sleep=9000\nexit=0\n");
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(kit::read_log(&h.installer).iter().all(|l| l.get("event") != Some("end")), "setup still runs after the helper left");
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_unconfirmed", "{saved}");
        assert_eq!(saved["setup"], "unconfirmed");
        assert_eq!(saved["relaunch"], "deferred");
        assert!(saved["unconfirmed_because"].as_str().unwrap().contains("could not be read"), "{saved}");
        assert_eq!(saved["attempt"], attempt_of(&h));
        assert!(kit::read_log(&h.env.app_exe).iter().all(|l| l.get("event") != Some("run")), "not reopened");
        assert!(guard_path(&h.env.root).exists());
        // The helper's locks are gone: the guard alone refuses work and installs, in every window.
        let admission = Admission::at(&h.env.root);
        assert_eq!(admission.enter(work::FILM).err(), Some(Refused::SetupRunning));
        assert_eq!(admission.close(Vec::new).err().unwrap(), crate::update_storage::SETUP_RUNNING_INSTALL);
        // A window opened now cannot tell yet: the guard stays.
        assert_eq!(settle_once("0.1.0", &h.env.app_exe), Settle::Later);
        let view = guard_view().unwrap();
        assert_eq!((view["state"].as_str(), view["can_continue"].as_bool()), (Some("unconfirmed"), Some(false)), "{view}");
        // It can tell now, and setup still runs: still no work, and no way past it yet.
        kit::set_process_list_fails(false);
        assert_eq!(settle_once("0.1.0", &h.env.app_exe), Settle::Later);
        assert_eq!(guard_view().unwrap()["state"], "running");
        assert_eq!(admission.enter(work::FILM).err(), Some(Refused::SetupRunning));
        assert!(continue_past_guard().is_err());
        // Setup ends: the window establishes it, records what it saw, and work can start.
        setup_end(&h, 15);
        let mut settled = Settle::Later;
        for _ in 0..50 {
            settled = settle_once("0.1.0", &h.env.app_exe);
            if settled == Settle::Done {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(settled, Settle::Done);
        assert!(!guard_path(&h.env.root).exists());
        assert!(guard_view().is_none());
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_result_unknown", "{saved}");
        assert_eq!(saved["setup_end"], "not_running");
        assert_eq!(saved["attempt"], attempt_of(&h));
        drop(admission.enter(work::FILM).unwrap());
    }

    /// Codex re-review of 5d25940 (P1): an exit that was observed but whose
    /// code cannot be read is kept apart from an exit that was not observed:
    /// setup's end is established, so the guard goes and the app is reopened
    /// at once (setup is not looked for); only the result is unknown.
    #[cfg(windows)]
    #[test]
    fn an_observed_exit_with_an_unreadable_code_is_not_an_unobserved_one() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        kit::set_setup_handle(kit::SetupHandle::CodeUnreadable);
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_result_unknown", "{saved}");
        assert_eq!(saved["setup"], "unknown");
        assert_eq!(saved["setup_end"], "observed");
        assert!(saved["message"].as_str().unwrap().contains("exit code could not be read"), "{saved}");
        assert_eq!(saved["relaunch"], "requested");
        assert!(!guard_path(&h.env.root).exists());
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        assert!(app.iter().any(|l| l.get("event") == Some("run")), "{app:?}");
        drop(Admission::at(&h.env.root).enter(work::FILM).unwrap());
    }

    /// The last resort (P1): only after the bound (15 minutes after setup
    /// started, by its guard, or by the guard file's own time when it cannot
    /// be read) can the person choose to continue past a setup whose end
    /// Reelwright cannot establish; never while a helper holds the handoff
    /// lock. The choice removes the guard and is recorded in that attempt's
    /// receipt without changing what it says about setup.
    #[cfg(windows)]
    #[test]
    fn continuing_past_a_setup_that_cannot_be_followed_is_the_persons_choice_after_the_bound() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let id = "u-guarded0000000000000000";
        let installer = env.root.join(id).join(STAGED_INSTALLER);
        fs::create_dir_all(installer.parent().unwrap()).unwrap();
        fs::write(&installer, b"staged").unwrap();
        let guard = |minutes: i64| Guard { schema: 1, attempt: id.into(), installer: installer.clone(), from_version: "0.1.0".into(), to_version: "9.0.0".into(), started_at: Utc::now() - chrono::Duration::minutes(minutes), since: 0 };
        let held = take_active(&env.root).unwrap().unwrap();
        write_guard(&held, &guard(2)).unwrap();
        held.put(id, &json!({"status":"installer_unconfirmed","setup":"unconfirmed","to_version":"9.0.0","relaunch":"deferred"}), true).unwrap();
        assert!(continue_past_guard().unwrap_err().contains("look for it on the taskbar"), "never while the lock is held");
        drop(held);
        kit::set_process_list_fails(true);
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        let view = guard_view().unwrap();
        assert_eq!((view["state"].as_str(), view["can_continue"].as_bool()), (Some("unconfirmed"), Some(false)), "{view}");
        assert!(view["message"].as_str().unwrap().contains("cannot yet tell"), "{view}");
        assert!(continue_past_guard().is_err(), "not before the bound");
        assert!(guard_path(&env.root).exists());
        // Twenty minutes after setup started.
        let held = take_active(&env.root).unwrap().unwrap();
        write_guard(&held, &guard(20)).unwrap();
        drop(held);
        let view = guard_view().unwrap();
        assert_eq!(view["can_continue"], true, "{view}");
        assert!(view["message"].as_str().unwrap().contains("closed or stuck"), "{view}");
        continue_past_guard().unwrap();
        assert!(!guard_path(&env.root).exists() && guard_view().is_none());
        let saved = receipt(&env);
        assert_eq!(saved["setup_guard"], "released_by_person");
        assert_eq!(saved["status"], "installer_unconfirmed", "the choice says nothing new about setup");
        drop(Admission::at(&env.root).enter(work::FILM).unwrap());
        // A guard that cannot be read keeps work out the same way, its bound from the file's time.
        fs::write(guard_path(&env.root), b"not a guard").unwrap();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        assert_eq!(guard_view().unwrap()["can_continue"], false);
        assert_eq!(Admission::at(&env.root).enter(work::FILM).err(), Some(Refused::SetupRunning));
    }

    /// Codex re-review of 5d25940 (P2): a helper refused before it owns an
    /// attempt writes nothing. While another handoff holds the handoff lock
    /// (its receipt "installing"), or another attempt's setup may still be
    /// running (its guard), the refused helper sends no READY and leaves that
    /// receipt and guard exactly as they were. A helper refused after it owns
    /// its attempt (work started in another window) writes only its own
    /// attempt's receipt.
    #[cfg(windows)]
    #[test]
    fn refused_helpers_never_touch_another_attempts_receipt() {
        let _serial = kit::serial();
        // Another handoff holds the lock, in the middle of setup.
        let mut h = handoff(300);
        let other = take_active(&h.env.root).unwrap().unwrap();
        other.put("u-other000000000000000000", &json!({"status":"installing","to_version":"9.0.0"}), true).unwrap();
        let before = fs::read(h.env.root.join(RECEIPT)).unwrap();
        let (thread, ready) = run(&h);
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(ready.0.lock().unwrap().0.is_empty(), "no READY");
        assert_eq!(fs::read(h.env.root.join(RECEIPT)).unwrap(), before, "the active attempt's receipt is untouched");
        drop(other);

        // Another attempt's setup may still be running.
        let mut h = handoff(300);
        let earlier = earlier_receipt(&h.env);
        fs::write(guard_path(&h.env.root), br#"{"attempt":"u-earlier00000000000000000"}"#).unwrap();
        let (thread, ready) = run(&h);
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(ready.0.lock().unwrap().0.is_empty(), "no READY");
        assert_eq!(fs::read(h.env.root.join(RECEIPT)).unwrap(), earlier);
        assert_eq!(fs::read(guard_path(&h.env.root)).unwrap(), br#"{"attempt":"u-earlier00000000000000000"}"#);
        assert!(kit::read_log(&h.installer).is_empty(), "setup never ran");

        // Owned: work started in another window before READY. Its own receipt says so.
        let mut h = handoff(300);
        earlier_receipt(&h.env);
        let window = Admission::at(&h.env.root);
        let job = window.enter(work::FILM).unwrap();
        let (thread, ready) = run(&h);
        thread.join().unwrap();
        h.parent.wait().unwrap();
        drop(job);
        assert!(ready.0.lock().unwrap().0.is_empty(), "no READY");
        let saved = receipt(&h.env);
        assert_eq!(saved["attempt"], attempt_of(&h), "{saved}");
        assert_eq!((saved["status"].as_str(), saved["setup"].as_str()), (Some("failed"), Some("not_started")));
        assert!(saved["message"].as_str().unwrap().contains("Work started in another Reelwright window"), "{saved}");
        assert!(kit::read_log(&h.installer).is_empty(), "setup never ran");
    }

    /// Codex re-review of 5d25940 (P2): setup's outcome is saved before the
    /// relaunch: the relaunched app, reading the receipt as it starts, finds
    /// setup's outcome there. A save that fails is retried; the relaunch still
    /// happens, the receipt is left at this attempt's "installing", and the
    /// next window says plainly that setup's outcome was not recorded.
    #[cfg(windows)]
    #[test]
    fn setups_outcome_is_saved_before_the_relaunch_and_a_failed_save_is_surfaced() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        // The relaunched app (the stub at the app's path) logs the receipt it
        // finds as it starts. The write made after the relaunch is refused, so
        // what it finds can only have been saved before the relaunch.
        fs::write(h.env.install.join("stub-setup.txt"), format!("show={}\n", h.env.root.join(RECEIPT).display())).unwrap();
        kit::set_receipt_refusal(Some(|v: &Value| v.get("relaunch").is_some()));
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        let relaunch = app.iter().find(|l| l.get("event") == Some("run")).expect("relaunch requested");
        let shown = relaunch.get("shown").unwrap();
        assert!(shown.contains(r#""status": "installer_finished""#) && shown.contains(&attempt_of(&h)), "{shown}");
        // Only the relaunch's own record was lost: setup's outcome stays, nothing claims more.
        let saved = receipt(&h.env);
        assert_eq!((saved["status"].as_str(), saved["installer_exit_code"].as_u64()), (Some("installer_finished"), Some(0)), "{saved}");
        assert!(saved.get("relaunch").is_none(), "{saved}");

        // Every save after "installing" fails.
        let mut h = handoff(500);
        kit::set_receipt_refusal(Some(|v: &Value| !matches!(v["status"].as_str(), Some("waiting_for_shutdown" | "installing"))));
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(kit::refused_receipts() >= 2 * RECEIPT_TRIES as usize, "tried, and tried again with the relaunch: {}", kit::refused_receipts());
        let app = kit::wait_log(&h.env.app_exe, 3, 10);
        assert!(app.iter().any(|l| l.get("event") == Some("run")), "still reopened: {app:?}");
        assert!(!guard_path(&h.env.root).exists(), "setup's end was established");
        let saved = receipt(&h.env);
        assert_eq!((saved["status"].as_str(), saved["attempt"].as_str()), (Some("installing"), Some(attempt_of(&h).as_str())));
        // The next window says so.
        kit::set_receipt_refusal(None);
        assert_eq!(settle_once("9.0.0", &h.env.app_exe), Settle::Done);
        let saved = receipt(&h.env);
        assert_eq!(saved["status"], "installer_result_unknown", "{saved}");
        assert_eq!(saved["setup_end"], "not_recorded");
        assert!(last_receipt().unwrap()["message"].as_str().unwrap().contains("could not record"), "{saved}");
    }

    /// Codex re-review of 5d25940 (P2): the shared receipt is written only by
    /// the handoff lock's holder, and every write after an attempt's first
    /// requires the stored receipt to still be that attempt's. A window
    /// confirming its version waits while a helper holds the lock, and then
    /// writes only the attempt it read.
    #[cfg(windows)]
    #[test]
    fn receipt_writes_need_the_handoff_lock_and_the_same_attempt() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        kit::set_current_exe(Some(env.app_exe.clone()));
        let held = take_active(&env.root).unwrap().unwrap();
        assert!(take_active(&env.root).unwrap().is_none(), "one holder at a time");
        let finished = json!({"status":"installer_finished","setup":"finished","installer_exit_code":0,"to_version":"9.0.0","executable":env.app_exe});
        held.put("u-a", &finished, true).unwrap();
        let before = fs::read(env.root.join(RECEIPT)).unwrap();
        assert!(held.put("u-b", &json!({"status":"failed"}), false).is_err(), "another attempt's later write");
        assert_eq!(fs::read(env.root.join(RECEIPT)).unwrap(), before);
        // A window cannot settle it while the lock is held elsewhere.
        assert_eq!(settle_once("9.0.0", &env.app_exe), Settle::Later);
        assert_eq!(fs::read(env.root.join(RECEIPT)).unwrap(), before);
        let mut relaunched = finished.clone();
        relaunched["relaunch"] = json!("requested");
        held.put("u-a", &relaunched, false).unwrap();
        drop(held);
        // Free: the window confirms this attempt's new version.
        assert_eq!(settle_once("9.0.0", &env.app_exe), Settle::Done);
        let saved = receipt(&env);
        assert_eq!((saved["status"].as_str(), saved["attempt"].as_str(), saved["launched_version"].as_str()), (Some("relaunch_version_confirmed"), Some("u-a"), Some("9.0.0")), "{saved}");
    }

    /// A guard for `attempt`, written by a holder of the handoff lock, whose
    /// staged installer exists (and is not running), started `minutes` ago.
    fn guard_for(env: &kit::Env, attempt: &str, minutes: i64) -> (Guard, PathBuf) {
        let installer = env.root.join(attempt).join(STAGED_INSTALLER);
        fs::create_dir_all(installer.parent().unwrap()).unwrap();
        fs::write(&installer, b"staged").unwrap();
        let guard = Guard { schema: 1, attempt: attempt.into(), installer: installer.clone(), from_version: "0.1.0".into(), to_version: "9.0.0".into(), started_at: Utc::now() - chrono::Duration::minutes(minutes), since: 0 };
        (guard, installer)
    }

    /// Review of 69dfe16 (P2): while a helper still holds the handoff lock
    /// with its guard down, Windows setup or its security prompt is open. The
    /// window says so ("look for it on the taskbar") instead of "cannot yet
    /// tell", and offers no way past it, even after the 15-minute bound,
    /// because Continue anyway cannot work while the helper lives. Once the
    /// helper has exited, the usual words and the way on come back.
    #[cfg(windows)]
    #[test]
    fn while_a_helper_holds_its_lock_setup_is_said_to_be_open_with_no_way_past_it() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let id = format!("u-{:0<24}", "opened");
        let (guard, _) = guard_for(&env, &id, 20);
        // The helper (this test stands in for it) holds the lock, setup started 20 minutes ago.
        let helper = take_active(&env.root).unwrap().unwrap();
        write_guard(&helper, &guard).unwrap();
        helper.put(&id, &json!({"status":"installing","to_version":"9.0.0"}), true).unwrap();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        let view = guard_view().unwrap();
        assert_eq!((view["state"].as_str(), view["can_continue"].as_bool()), (Some("setup_open"), Some(false)), "{view}");
        let words = view["message"].as_str().unwrap();
        assert!(words.starts_with("Windows setup, or its security prompt, is still open: look for it on the taskbar."), "{words}");
        assert!(words.contains("to 9.0.0") && !words.contains("cannot yet tell") && !words.contains("choose to continue"), "{words}");
        let refused = continue_past_guard().unwrap_err();
        assert!(refused.contains("look for it on the taskbar") && refused.contains("once it has closed"), "{refused}");
        assert!(guard_path(&env.root).exists());
        assert_eq!(Admission::at(&env.root).enter(work::FILM).err(), Some(Refused::SetupRunning));
        // The helper has exited, and whether setup still runs cannot be told: the way on is offered.
        drop(helper);
        kit::set_process_list_fails(true);
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        let view = guard_view().unwrap();
        assert_eq!((view["state"].as_str(), view["can_continue"].as_bool()), (Some("unconfirmed"), Some(true)), "{view}");
        continue_past_guard().unwrap();
        assert!(guard_view().is_none());
        assert_eq!(receipt(&env)["setup_guard"], "released_by_person");
    }

    /// Codex review of 3f55bc2 (P1): a program running as the staged
    /// installer whose identity cannot be read (here its start time; the rest
    /// of the process list reads fine) leaves the answer unresolved, never
    /// "not running". The helper that could not wait on setup keeps the
    /// guard, does not reopen the app and leaves `installer_unconfirmed`; a
    /// window opened afterwards keeps the guard too. Once the process can be
    /// identified, it is followed as before, and its end clears the guard.
    #[cfg(windows)]
    #[test]
    fn a_running_installer_whose_identity_cannot_be_read_is_never_counted_as_ended() {
        let _serial = kit::serial();
        let mut h = handoff(500);
        kit::set_setup_handle(kit::SetupHandle::Dropped);
        kit::set_creation_unreadable(true);
        setup_does(&h, "sleep=9000\nexit=0\n");
        let (thread, ready) = run(&h);
        assert_eq!(ready.wait(20).0, b"REELWRIGHT_UPDATE_READY\n");
        thread.join().unwrap();
        h.parent.wait().unwrap();
        assert!(kit::read_log(&h.installer).iter().all(|l| l.get("event") != Some("end")), "setup still runs after the helper left");
        let saved = receipt(&h.env);
        assert_eq!((saved["status"].as_str(), saved["relaunch"].as_str()), (Some("installer_unconfirmed"), Some("deferred")), "{saved}");
        assert!(saved["unconfirmed_because"].as_str().unwrap().contains("could not be identified"), "{saved}");
        assert!(kit::read_log(&h.env.app_exe).iter().all(|l| l.get("event") != Some("run")), "not reopened");
        assert!(guard_path(&h.env.root).exists());
        // The process list reads; only this one process's start time does not.
        let unresolved = win::running(&h.installer, 0).err().unwrap();
        assert!(unresolved.contains("could not be identified"), "{unresolved}");
        // A window opened now: the guard stays, no work, and no way past it yet.
        assert_eq!(settle_once("0.1.0", &h.env.app_exe), Settle::Later);
        assert!(guard_path(&h.env.root).exists());
        assert_eq!(guard_view().unwrap()["state"], "unconfirmed");
        assert_eq!(Admission::at(&h.env.root).enter(work::FILM).err(), Some(Refused::SetupRunning));
        // Identified again: it is seen running, then its end clears the guard.
        kit::set_creation_unreadable(false);
        assert_eq!(win::running(&h.installer, 0).unwrap().len(), 1);
        assert_eq!(settle_once("0.1.0", &h.env.app_exe), Settle::Later);
        assert_eq!(guard_view().unwrap()["state"], "running");
        setup_end(&h, 15);
        let mut settled = Settle::Later;
        for _ in 0..50 {
            settled = settle_once("0.1.0", &h.env.app_exe);
            if settled == Settle::Done {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(settled, Settle::Done);
        assert!(!guard_path(&h.env.root).exists());
        assert_eq!(receipt(&h.env)["setup_end"], "not_running");
    }

    /// Codex review of 3f55bc2 (P2): a correction of the receipt that keeps
    /// failing to save stays pending. Setup is seen no longer running, so
    /// the guard goes and work can start, but the window keeps trying (it
    /// does not stop at the first failure) and Settings says so; a later
    /// launch that finds `installer_unconfirmed` (or `installing`) with no
    /// guard corrects it itself; a person's recorded choice is left alone.
    #[cfg(windows)]
    #[test]
    fn a_receipt_correction_that_keeps_failing_stays_pending_across_launches() {
        let _serial = kit::serial();
        let unconfirmed = json!({"status":"installer_unconfirmed","setup":"unconfirmed","setup_end":"unconfirmed","relaunch":"deferred","to_version":"9.0.0"});
        // Setup left unconfirmed by its helper; it is not running now.
        let start = |env: &kit::Env, id: &str| {
            let (guard, _) = guard_for(env, id, 2);
            let held = take_active(&env.root).unwrap().unwrap();
            write_guard(&held, &guard).unwrap();
            held.put(id, &unconfirmed, true).unwrap();
        };

        // In one launch: the precise correction is saved once writes work again.
        let env = kit::Env::new();
        let id = format!("u-{:0<24}", "retried");
        start(&env, &id);
        kit::set_receipt_refusal(Some(|_: &Value| true));
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later, "a failed correction is not done");
        assert!(!guard_path(&env.root).exists(), "setup's end is established: the guard goes");
        drop(Admission::at(&env.root).enter(work::FILM).unwrap());
        assert_eq!(receipt(&env)["status"], "installer_unconfirmed");
        assert!(receipt_note().unwrap().contains("keeps trying"));
        let tries = kit::refused_receipts();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later, "it keeps trying");
        assert!(kit::refused_receipts() > tries);
        kit::set_receipt_refusal(None);
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        let saved = receipt(&env);
        assert_eq!((saved["status"].as_str(), saved["setup_end"].as_str()), (Some("installer_result_unknown"), Some("not_running")), "{saved}");
        assert!(receipt_note().is_none());
        drop(env);

        // Across launches, writes still failing: every launch tries and says so,
        // and the first that can save it says only what is known.
        let env = kit::Env::new();
        let id = format!("u-{:0<24}", "relaunched");
        start(&env, &id);
        kit::set_receipt_refusal(Some(|_: &Value| true));
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        assert!(!guard_path(&env.root).exists());
        for _ in 0..2 {
            new_launch();
            assert!(receipt_note().is_none());
            assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later, "an installer_unconfirmed receipt with no guard is corrected");
            assert!(receipt_note().is_some());
            assert_eq!(receipt(&env)["status"], "installer_unconfirmed");
        }
        kit::set_receipt_refusal(None);
        new_launch();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        let saved = receipt(&env);
        assert_eq!((saved["status"].as_str(), saved["setup_end"].as_str()), (Some("installer_result_unknown"), Some("not_recorded")), "{saved}");
        assert!(last_receipt().unwrap()["message"].as_str().unwrap().contains("could not record"));
        assert!(receipt_note().is_none());
        drop(env);

        // A receipt left at "installing" (no guard): a failed correction no longer ends the look.
        let env = kit::Env::new();
        let id = format!("u-{:0<24}", "installing");
        take_active(&env.root).unwrap().unwrap().put(&id, &json!({"status":"installing","to_version":"9.0.0"}), true).unwrap();
        kit::set_receipt_refusal(Some(|_: &Value| true));
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        assert!(receipt_note().is_some());
        kit::set_receipt_refusal(None);
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        assert_eq!(receipt(&env)["setup_end"], "not_recorded");
        drop(env);

        // The person's recorded choice to continue is final: never rewritten.
        let env = kit::Env::new();
        let id = format!("u-{:0<24}", "released");
        let mut released = unconfirmed.clone();
        released["setup_guard"] = json!("released_by_person");
        take_active(&env.root).unwrap().unwrap().put(&id, &released, true).unwrap();
        let before = fs::read(env.root.join(RECEIPT)).unwrap();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        assert_eq!(fs::read(env.root.join(RECEIPT)).unwrap(), before);
    }

    /// Review of 69dfe16 (P3): at launch, holding the handoff lock (so no
    /// helper runs), a window removes the update folders of finished or
    /// abandoned attempts once, keeping the folder the guard's setup runs
    /// from, the folders this process staged, and anything changed within
    /// the hour (a download staged in another window). Only plain folders
    /// named as sessions are touched; a link named as one is never followed;
    /// a guard that cannot be read keeps everything.
    #[cfg(windows)]
    #[test]
    fn old_update_folders_are_removed_at_launch_keeping_the_guards_and_this_windows() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let session = |tag: &str| {
            let name = format!("u-{tag:0<24}");
            let dir = env.root.join(&name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(STAGED_INSTALLER), b"staged").unwrap();
            (name, dir)
        };
        let (_, finished) = session("finished");
        fs::write(finished.join("plan.json"), b"{}").unwrap();
        fs::write(finished.join(STAGED_HELPER), b"helper").unwrap();
        let (_, abandoned) = session("abandoned");
        fs::write(abandoned.join("installer.partial"), b"part").unwrap();
        let (guarded, guarded_dir) = session("guarded");
        let (_, own) = session("own");
        own_session(&own);
        // Not sessions: left alone.
        fs::create_dir_all(env.root.join("u-short")).unwrap();
        fs::write(env.root.join(format!("u-{:0<24}", "file")), b"not a folder").unwrap();
        fs::create_dir_all(env.root.join("keep-me")).unwrap();
        // A junction named as a session: never followed, never removed.
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join("precious.txt"), b"kept").unwrap();
        let link = env.root.join(format!("u-{:0<24}", "link"));
        let made = std::process::Command::new("cmd.exe").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(elsewhere.path()).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        // The guard's setup runs from `guarded` (its installer is not running).
        let held = take_active(&env.root).unwrap().unwrap();
        let guard = Guard { schema: 1, attempt: guarded.clone(), installer: guarded_dir.join(STAGED_INSTALLER), from_version: "0.1.0".into(), to_version: "9.0.0".into(), started_at: Utc::now(), since: 0 };
        write_guard(&held, &guard).unwrap();
        // With the shipped hour, nothing just made is removed.
        assert!(sweep_sessions(&held, &[guarded.clone()], SWEEP_AFTER).is_empty());
        drop(held);

        // A guard that cannot be read keeps everything (and the look waits).
        let real = fs::read(guard_path(&env.root)).unwrap();
        fs::write(guard_path(&env.root), b"not a guard").unwrap();
        kit::set_sweep_after(Some(Duration::ZERO));
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Later);
        assert!(finished.exists() && abandoned.exists());
        fs::write(guard_path(&env.root), real).unwrap();

        // At launch (the age bound set to zero for the test): finished and
        // abandoned attempts go; the guard's and this window's stay.
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        assert!(!finished.exists() && !abandoned.exists());
        assert!(guarded_dir.exists() && own.exists());
        assert!(env.root.join("u-short").is_dir() && env.root.join(format!("u-{:0<24}", "file")).is_file() && env.root.join("keep-me").is_dir());
        assert!(fs::symlink_metadata(&link).is_ok(), "the link is left");
        assert_eq!(fs::read(elsewhere.path().join("precious.txt")).unwrap(), b"kept");
        assert!(env.root.join(ACTIVE_LOCK).exists());
        // Setup was not running: its guard went at this launch.
        assert!(!guard_path(&env.root).exists());
        // Once per launch: a folder made now waits for the next launch.
        let (_, later) = session("later");
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        assert!(later.exists());
        new_launch();
        assert_eq!(settle_once("0.1.0", &env.app_exe), Settle::Done);
        assert!(!later.exists() && !guarded_dir.exists() && !own.exists(), "nothing references them now");
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(fs::read(elsewhere.path().join("precious.txt")).unwrap(), b"kept");
        let _ = fs::remove_dir(&link);
    }

    /// The download step records its session folder as this window's own.
    #[test]
    fn a_session_this_window_staged_is_its_own() {
        let _serial = kit::serial();
        let env = kit::Env::new();
        let dir = env.root.join(format!("u-{:0<24}", "mine"));
        fs::create_dir_all(&dir).unwrap();
        let held = take_active(&env.root).unwrap().unwrap();
        own_session(&dir);
        assert!(sweep_sessions(&held, &[], Duration::ZERO).is_empty());
        assert!(dir.exists());
        new_launch();
        assert_eq!(sweep_sessions(&held, &[], Duration::ZERO), [format!("u-{:0<24}", "mine")]);
    }

    /// The stub installer carries a real embedded manifest that the helper's
    /// namespace-aware check accepts (so (b) exercises it, not a bypass).
    #[cfg(windows)]
    #[test]
    fn stub_installer_manifest_passes_the_privilege_check() {
        validate_manifest(&win::manifest(&kit::stub_exe()).unwrap()).unwrap();
    }
}

#[cfg(windows)]
pub(crate) mod win {
    use super::*;
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr};
    type Handle = *mut c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
        fn K32EnumProcesses(ids: *mut u32, bytes: u32, needed: *mut u32) -> i32;
        fn LoadLibraryExW(path: *const u16, file: Handle, flags: u32) -> Handle;
        fn FindResourceW(module: Handle, name: *const u16, kind: *const u16) -> Handle;
        fn SizeofResource(module: Handle, resource: Handle) -> u32;
        fn LoadResource(module: Handle, resource: Handle) -> Handle;
        fn LockResource(resource: Handle) -> Handle;
        fn FreeLibrary(module: Handle) -> i32;
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentProcessId() -> u32;
        fn CloseHandle(handle: Handle) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn GetProcessTimes(
            process: Handle,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
        fn TerminateProcess(process: Handle, code: u32) -> i32;
        fn GetSystemTimeAsFileTime(time: *mut u64);
        fn GetFinalPathNameByHandleW(file: Handle, path: *mut u16, length: u32, flags: u32) -> u32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            buffer: Handle,
            length: u32,
            needed: *mut u32,
        ) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: Handle, flags: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(memory: Handle);
    }
    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }
    /// FOLDERID_LocalAppData.
    const LOCAL_APP_DATA: Guid = Guid {
        data1: 0xF1B32785,
        data2: 0x6FBA,
        data3: 0x4FCF,
        data4: [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91],
    };
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: Handle,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[repr(C)]
    pub(crate) struct ProcessEntry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RmUniqueProcess {
        pid: u32,
        start: [u32; 2],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RmProcessInfo {
        process: RmUniqueProcess,
        app_name: [u16; 256],
        service_name: [u16; 64],
        app_type: i32,
        app_status: u32,
        session: u32,
        restartable: i32,
    }
    #[link(name = "rstrtmgr", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RmStartSession(session: *mut u32, flags: u32, key: *mut u16) -> u32;
        fn RmRegisterResources(
            session: u32,
            files: u32,
            names: *const *const u16,
            applications: u32,
            processes: *const RmUniqueProcess,
            services: u32,
            service_names: *const *const u16,
        ) -> u32;
        fn RmGetList(
            session: u32,
            needed: *mut u32,
            count: *mut u32,
            info: *mut RmProcessInfo,
            reasons: *mut u32,
        ) -> u32;
        fn RmEndSession(session: u32) -> u32;
    }
    struct Com;
    impl Com {
        fn initialize() -> Result<Self> {
            if unsafe { CoInitializeEx(ptr::null_mut(), 6) } < 0 {
                Err("Windows shell security initialization failed.".into())
            } else {
                Ok(Self)
            }
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    #[repr(C)]
    struct ShellInfo {
        size: u32,
        mask: u32,
        window: Handle,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
        instance: Handle,
        idlist: Handle,
        class: *const u16,
        classkey: Handle,
        hotkey: u32,
        icon: Handle,
        process: Handle,
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteExW(info: *mut ShellInfo) -> i32;
    }
    pub struct Process(Handle);
    impl Drop for Process {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(Some(0)).collect()
    }
    pub fn local_app_data() -> Result<PathBuf> {
        let mut raw: *mut u16 = ptr::null_mut();
        // KF_FLAG_NO_PACKAGE_REDIRECTION: the owner's real folder, never a package's copy.
        let hr = unsafe { SHGetKnownFolderPath(&LOCAL_APP_DATA, 0x00010000, ptr::null_mut(), &mut raw) };
        if hr < 0 || raw.is_null() {
            if !raw.is_null() {
                unsafe { CoTaskMemFree(raw.cast()) };
            }
            return Err("Windows did not say where this account's local app data is.".into());
        }
        let mut len = 0usize;
        while len < 32768 && unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        let text = String::from_utf16(unsafe { std::slice::from_raw_parts(raw, len) });
        unsafe { CoTaskMemFree(raw.cast()) };
        let path = PathBuf::from(text.map_err(|_| "This account's local app data path is not valid text.")?);
        if !path.is_absolute() {
            return Err("This account's local app data path is not absolute.".into());
        }
        Ok(path)
    }
    #[cfg_attr(test, allow(dead_code))]
    pub fn open(value: &str) -> Result<()> {
        let value = value.to_owned();
        std::thread::spawn(move || open_os(std::ffi::OsStr::new(&value)))
            .join()
            .map_err(|_| "Windows browser launch failed.")?
    }
    pub fn open_path(value: &Path) -> Result<()> {
        plain(value)?;
        open_os(value.as_os_str())
    }
    pub fn normal_user() -> Result<()> {
        let mut token = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut token) } == 0 {
            return Err("Windows process privileges could not be verified.".into());
        }
        let token = Process(token);
        let mut elevated = 0u32;
        let mut needed = 0u32;
        let okay = unsafe {
            GetTokenInformation(
                token.0,
                20,
                (&mut elevated as *mut u32).cast(),
                4,
                &mut needed,
            )
        } != 0;
        if !okay || needed != 4 || elevated != 0 {
            return Err("Run Reelwright as your ordinary Windows user before updating; administrator setup is blocked.".into());
        }
        Ok(())
    }
    pub fn manifest(path: &Path) -> Result<Vec<u8>> {
        let name = wide(path.as_os_str());
        let module = unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), 0x60) };
        if module.is_null() {
            return Err(unsafe_setup());
        }
        let result = (|| {
            let resource =
                unsafe { FindResourceW(module, 1usize as *const u16, 24usize as *const u16) };
            if resource.is_null() {
                return Err(unsafe_setup());
            }
            let size = unsafe { SizeofResource(module, resource) } as usize;
            if size == 0 || size > 65536 {
                return Err(unsafe_setup());
            }
            let loaded = unsafe { LoadResource(module, resource) };
            if loaded.is_null() {
                return Err(unsafe_setup());
            }
            let bytes = unsafe { LockResource(loaded) };
            if bytes.is_null() {
                return Err(unsafe_setup());
            }
            Ok(unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), size) }.to_vec())
        })();
        unsafe {
            FreeLibrary(module);
        };
        result
    }
    fn image(process: &Process) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32768];
        let mut len = buffer.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize])))
    }
    pub fn reopen_path(value: &Path) -> Result<Relaunch> {
        // Interactive NSIS can already launch the app from its Finish page.
        // Observe that exact executable before requesting another process.
        let expected = plain(value).map_err(|_| "Setup ended, but Reelwright's program is not where it was. Open Reelwright from its Windows shortcut.".to_owned())?;
        let mut ids = vec![0u32; 16384];
        let mut needed = 0u32;
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut needed) } == 0
            || needed as usize >= ids.len() * 4
        {
            return Err(
                "Setup ended. Open Reelwright from its Windows shortcut to confirm the result."
                    .into(),
            );
        }
        for id in ids.into_iter().take(needed as usize / 4) {
            let handle = unsafe { OpenProcess(0x1000, 0, id) };
            if handle.is_null() {
                continue;
            }
            let process = Process(handle);
            if let Some(path) = image(&process) {
                if path.canonicalize().ok().as_ref() == Some(&expected) {
                    return Ok(Relaunch::AlreadyRunning);
                }
            }
        }
        open_path(value).map(|()| Relaunch::Requested)
    }
    fn open_os(value: &std::ffi::OsStr) -> Result<()> {
        let _com = Com::initialize()?;
        let value = wide(value);
        let verb = wide(std::ffi::OsStr::new("open"));
        let mut info = ShellInfo {
            size: std::mem::size_of::<ShellInfo>() as u32,
            mask: 0x100,
            window: ptr::null_mut(),
            verb: verb.as_ptr(),
            file: value.as_ptr(),
            parameters: ptr::null(),
            directory: ptr::null(),
            show: 1,
            instance: ptr::null_mut(),
            idlist: ptr::null_mut(),
            class: ptr::null(),
            classkey: ptr::null_mut(),
            hotkey: 0,
            icon: ptr::null_mut(),
            process: ptr::null_mut(),
        };
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            Err("Windows could not open the requested browser or application.".into())
        } else {
            Ok(())
        }
    }
    pub fn parent(pid: u32, expected: &Path) -> Result<Process> {
        let handle = unsafe { OpenProcess(0x100000 | 0x1000, 0, pid) };
        if handle.is_null() {
            return Err("The original Reelwright process is unavailable.".into());
        }
        let process = Process(handle);
        let name = image(&process).ok_or("Could not verify the original Reelwright process.")?;
        if plain(&name)? != plain(expected)? {
            return Err("The updater parent process identity changed.".into());
        }
        Ok(process)
    }
    pub fn wait_parent(parent: Process) -> Result<()> {
        if unsafe { WaitForSingleObject(parent.0, 90_000) } != 0 {
            return Err("Reelwright did not close. Nothing was installed.".into());
        }
        Ok(())
    }
    pub fn mark_download(path: &Path) -> Result<()> {
        // Preserve Windows' downloaded-file warning. This installer is intentionally unsigned.
        let zone = PathBuf::from(format!("{}:Zone.Identifier", path.display()));
        fs::write(
            zone,
            b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://deloresai.com/\r\n",
        )
        .map_err(|_| "Windows download provenance could not be recorded.".into())
    }
    /// Run Windows setup and wait for it. `NotStarted` only when Windows did
    /// not start it (nothing was installed); `ExitedUnread` when its exit was
    /// observed but its exit code could not be read; `NotObserved` when it
    /// was started but its exit was not observed through the handle Windows
    /// gave (none was given, or the wait failed): it may still be running.
    pub fn install(path: &Path, destination: &Path) -> SetupOutcome {
        // `/UPDATE /D=<install dir>`: /D= last and unquoted (nsis_parameters).
        let parameters = match normal_user().and_then(|()| nsis_parameters(destination)) {
            Ok(parameters) => parameters,
            Err(message) => return SetupOutcome::NotStarted(message),
        };
        let _com = match Com::initialize() {
            Ok(com) => com,
            Err(message) => return SetupOutcome::NotStarted(message),
        };
        let parameters = wide(std::ffi::OsStr::new(&parameters));
        let file = wide(path.as_os_str());
        let verb = wide(std::ffi::OsStr::new("open"));
        let mut info = ShellInfo {
            size: std::mem::size_of::<ShellInfo>() as u32,
            mask: 0x40 | 0x100,
            window: ptr::null_mut(),
            verb: verb.as_ptr(),
            file: file.as_ptr(),
            parameters: parameters.as_ptr(),
            directory: ptr::null(),
            show: 1,
            instance: ptr::null_mut(),
            idlist: ptr::null_mut(),
            class: ptr::null(),
            classkey: ptr::null_mut(),
            hotkey: 0,
            icon: ptr::null_mut(),
            process: ptr::null_mut(),
        };
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return SetupOutcome::NotStarted("Windows setup was cancelled or could not start. Nothing was installed. Open Reelwright to try a fresh approval.".into());
        }
        // The updater's tests stand in for the two failures Windows cannot be
        // made to produce on demand: no waitable handle, and a failed wait.
        #[cfg(test)]
        let mode = crate::update_testkit::setup_handle();
        #[cfg(test)]
        if mode == crate::update_testkit::SetupHandle::Dropped && !info.process.is_null() {
            unsafe { CloseHandle(info.process) };
            info.process = ptr::null_mut();
        }
        if info.process.is_null() {
            return SetupOutcome::NotObserved("Windows started setup without a handle Reelwright could wait on.".into());
        }
        let process = Process(info.process);
        #[cfg(test)]
        let waited = if mode == crate::update_testkit::SetupHandle::WaitFails { u32::MAX } else { unsafe { WaitForSingleObject(process.0, u32::MAX) } };
        #[cfg(not(test))]
        let waited = unsafe { WaitForSingleObject(process.0, u32::MAX) };
        if waited != 0 {
            return SetupOutcome::NotObserved("Waiting for Windows setup to end failed.".into());
        }
        // Its exit is observed from here on: only its result can be unknown.
        let mut code = 0;
        #[cfg(test)]
        let read = mode != crate::update_testkit::SetupHandle::CodeUnreadable && unsafe { GetExitCodeProcess(process.0, &mut code) } != 0;
        #[cfg(not(test))]
        let read = unsafe { GetExitCodeProcess(process.0, &mut code) } != 0;
        if !read {
            return SetupOutcome::ExitedUnread("Windows setup ended, but its exit code could not be read.".into());
        }
        SetupOutcome::Exited(code)
    }

    /// Every running process whose program is exactly `program`, created no
    /// earlier than `since`, each as a handle to wait on (and to read its
    /// exit code through). An empty list: none runs. An error: the process
    /// list or the program file could not be read, so nothing is known.
    pub fn running(program: &Path, since: u64) -> Result<Vec<Process>> {
        let unreadable = || "Windows' list of running programs could not be read.".to_owned();
        #[cfg(test)]
        if crate::update_testkit::process_list_fails() {
            return Err(unreadable());
        }
        // A running program's file cannot be deleted; a missing one is not
        // taken as proof that nothing runs it (it may have been renamed).
        let expected = program.canonicalize().map_err(|_| "Windows setup's program file could not be found.".to_owned())?;
        let name = expected.file_name().ok_or_else(unreadable)?.to_owned();
        let mut ids = vec![0u32; 16384];
        let mut needed = 0u32;
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut needed) } == 0
            || needed as usize >= ids.len() * 4
        {
            return Err(unreadable());
        }
        let mut found = Vec::new();
        for id in ids.into_iter().take(needed as usize / 4) {
            // SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION: enough to wait on it and read its exit code.
            let handle = unsafe { OpenProcess(0x100000 | 0x1000, 0, id) };
            if handle.is_null() {
                continue;
            }
            let process = Process(handle);
            let Some(path) = image(&process) else { continue };
            if !path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(&name)) {
                continue;
            }
            // A program with the installer's name whose identity cannot be
            // read (its path, or below, its start time) may be this setup:
            // the answer is unresolved, never "not running" (Codex review of
            // 3f55bc2, P1). Callers keep the guard and do not reopen the app.
            match path.canonicalize() {
                Ok(path) if path == expected => {}
                Ok(_) => continue,
                Err(_) => return Err(unresolved()),
            }
            #[cfg(test)]
            let created = if crate::update_testkit::creation_unreadable() { None } else { creation(process.0) };
            #[cfg(not(test))]
            let created = creation(process.0);
            match created {
                None => return Err(unresolved()),
                // Older than this setup: another run of the same file, not this one.
                Some(created) if created < since => continue,
                Some(_) => found.push(process),
            }
        }
        Ok(found)
    }
    /// A program running as the installer whose identity could not be read.
    fn unresolved() -> String {
        "A program running as Windows setup's installer could not be identified (its location or start time could not be read), so Reelwright cannot tell whether setup has ended.".into()
    }
    /// Wait until every one of `found` has ended. The exit code when there
    /// was exactly one and it could be read; an error when a wait failed.
    pub fn wait_all(found: &[Process]) -> Result<Option<u32>> {
        for process in found {
            if unsafe { WaitForSingleObject(process.0, u32::MAX) } != 0 {
                return Err("Waiting for Windows setup to end failed.".into());
            }
        }
        let [one] = found else { return Ok(None) };
        let mut code = 0;
        Ok((unsafe { GetExitCodeProcess(one.0, &mut code) } != 0).then_some(code))
    }

    /// Open `path` so that it cannot be written, renamed or deleted while the
    /// handle is held: a file shared for reading only, a folder (`folder`)
    /// shared for reading and writing but never deletion, so it cannot be
    /// renamed. Links are opened as themselves and refused.
    pub fn pin(path: &Path, folder: bool) -> Result<File> {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let refused = || "An update file could not be held.".to_owned();
        let mut options = OpenOptions::new();
        options.read(true);
        // FILE_FLAG_OPEN_REPARSE_POINT, and FILE_FLAG_BACKUP_SEMANTICS to open a folder.
        options
            .custom_flags(0x0020_0000 | if folder { 0x0200_0000 } else { 0 })
            .share_mode(if folder { 1 | 2 } else { 1 });
        let file = options.open(path).map_err(|_| refused())?;
        let meta = file.metadata().map_err(|_| refused())?;
        if meta.file_attributes() & 0x400 != 0 || meta.is_dir() != folder {
            return Err(refused());
        }
        Ok(file)
    }
    /// The path Windows has for an open handle (`\\?\C:\...`, as `canonicalize` gives).
    pub fn final_path(file: &File) -> Result<PathBuf> {
        use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
        let mut buffer = vec![0u16; 32768];
        let len = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buffer.as_mut_ptr(), buffer.len() as u32, 0) } as usize;
        if len == 0 || len >= buffer.len() {
            return Err("An update file's location could not be confirmed.".into());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }

    /// The system time, as process creation times are given.
    pub fn now() -> u64 {
        let mut time = 0u64;
        unsafe { GetSystemTimeAsFileTime(&mut time) };
        time
    }
    /// Every running process as (id, parent id), with the time just before
    /// the snapshot was taken.
    fn processes() -> (u64, Vec<(u32, u32)>) {
        let before = now();
        let snapshot = unsafe { CreateToolhelp32Snapshot(2, 0) };
        if snapshot.is_null() || snapshot as isize == -1 {
            return (before, Vec::new());
        }
        let snapshot = Process(snapshot);
        let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
        entry.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut list = Vec::new();
        let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
        while more {
            list.push((entry.pid, entry.parent));
            more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
        }
        (before, list)
    }
    fn creation(process: Handle) -> Option<u64> {
        let (mut creation, mut exit, mut kernel, mut user) = (0u64, 0u64, 0u64, 0u64);
        (unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) } != 0)
            .then_some(creation)
    }
    /// A handle to `pid` able to stop it (or, failing that, only to look at
    /// it), with its creation time read through that same handle. While the
    /// handle is held, Windows cannot give the id to another process.
    fn open_owned(pid: u32) -> Option<(Process, u64)> {
        // PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE
        let mut handle = unsafe { OpenProcess(0x1000 | 0x0001 | 0x100000, 0, pid) };
        if handle.is_null() {
            handle = unsafe { OpenProcess(0x1000, 0, pid) };
        }
        if handle.is_null() {
            return None;
        }
        let process = Process(handle);
        let created = creation(process.0)?;
        Some((process, created))
    }
    /// This process's descendants, as the handles that were verified
    /// ([`super::owned_descendants`]).
    fn descendants() -> Vec<(u32, Process)> {
        let me = unsafe { GetCurrentProcessId() };
        let Some(born) = creation(unsafe { GetCurrentProcess() }) else { return Vec::new() };
        let (before, list) = processes();
        super::owned_descendants((me, born), before, &list, open_owned)
    }
    /// Stop this app's own descendants whose program is under `folder`, each
    /// only through the handle verified during the walk (its image path is
    /// read through that handle too); no process is opened again by its id.
    pub fn stop_descendants_under(folder: &Path) -> usize {
        let Ok(folder) = folder.canonicalize() else { return 0 };
        let mut stopped = 0;
        for (_, process) in descendants() {
            let inside = image(&process)
                .and_then(|p| p.canonicalize().ok())
                .is_some_and(|p| p.starts_with(&folder));
            if inside && unsafe { TerminateProcess(process.0, 1) } != 0 {
                unsafe { WaitForSingleObject(process.0, 5000) };
                stopped += 1;
            }
        }
        stopped
    }
    /// Which processes hold any of `files` (Windows Restart Manager), by name.
    pub fn holders(files: &[PathBuf], except: Option<u32>) -> Result<Vec<String>> {
        let unknown = || "Windows could not confirm that Reelwright's programs are closed. Nothing was installed.".to_owned();
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let mut session = 0u32;
        let mut key = [0u16; 33];
        if unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) } != 0 {
            return Err(unknown());
        }
        struct Session(u32);
        impl Drop for Session {
            fn drop(&mut self) {
                unsafe { RmEndSession(self.0) };
            }
        }
        let session = Session(session);
        let names: Vec<Vec<u16>> = files.iter().map(|f| wide(f.as_os_str())).collect();
        let pointers: Vec<*const u16> = names.iter().map(|n| n.as_ptr()).collect();
        if unsafe {
            RmRegisterResources(session.0, pointers.len() as u32, pointers.as_ptr(), 0, ptr::null(), 0, ptr::null())
        } != 0
        {
            return Err(unknown());
        }
        let empty = RmProcessInfo {
            process: RmUniqueProcess { pid: 0, start: [0; 2] },
            app_name: [0; 256],
            service_name: [0; 64],
            app_type: 0,
            app_status: 0,
            session: 0,
            restartable: 0,
        };
        let mut info = vec![empty; 8];
        for _ in 0..4 {
            let (mut needed, mut count, mut reasons) = (0u32, info.len() as u32, 0u32);
            match unsafe { RmGetList(session.0, &mut needed, &mut count, info.as_mut_ptr(), &mut reasons) } {
                0 => {
                    let mut names: Vec<String> = info[..count as usize]
                        .iter()
                        .filter(|p| Some(p.process.pid) != except)
                        .map(|p| {
                            let end = p.app_name.iter().position(|&c| c == 0).unwrap_or(p.app_name.len());
                            let name = String::from_utf16_lossy(&p.app_name[..end]);
                            if name.trim().is_empty() { format!("process {}", p.process.pid) } else { name }
                        })
                        .collect();
                    names.sort();
                    names.dedup();
                    return Ok(names);
                }
                234 => info = vec![empty; needed as usize + 4],
                _ => return Err(unknown()),
            }
        }
        Err(unknown())
    }
}
