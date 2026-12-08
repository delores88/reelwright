//! Saved render helpers.
//!
//! A profile holds only references: a name, an address, an account name and
//! the *path* of a key file. Key contents are never read, copied or stored,
//! and nothing secret is written to `helpers.json`.
//!
//! Adapted from RTX Bridge 0.6.4 (commit `dbc1e2c`): the validation rules are
//! `enroll.rs` lines 41-55 and 102-115 and `nodes.rs` lines 79-95, and the
//! lock-then-rewrite store follows `state.rs` lines 75-111 and 497-515. See
//! PROVENANCE.md.

use crate::{
    error::{BridgeError, Result},
    protocol::GpuInfo,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const MAX_HELPERS: usize = 16;
const MAX_SAVED_BYTES: u64 = 256 * 1024;

/// The identity the owner confirmed for a helper. The key itself is in the
/// helper's own pin file; this is what the interface shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedKey {
    pub key_type: String,
    pub fingerprint: String,
    pub pinned_at: u64,
}

/// What the helper runs, as last observed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperOs {
    /// "windows", "linux", "macos" or "unknown".
    pub family: String,
    /// For example "Windows 10.0.26200".
    pub label: String,
    /// The helper's own computer name.
    pub hostname: String,
    /// "cmd" when the SSH shell is the Windows Command Prompt, the one shell
    /// the worker's fixed commands are written and tested for.
    pub shell: String,
}

/// The worker as last installed or checked. Saved only for an install whose
/// last check confirmed this computer's program was the one in place
/// (`worker::install_on`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerState {
    pub version: String,
    pub sha256: String,
    pub installed_at: u64,
    /// At that install's last check, a rollback copy of an earlier worker
    /// (`rw-worker.retired-*.exe`, kept by a removal that was refused part
    /// way) couldn't be deleted yet. It stays on the helper until the next
    /// Repair worker deletes it. False in a record from before this existed.
    #[serde(default)]
    pub rollback_left: bool,
}

/// One render helper. Confirmed identity, a working sign-in, a detected GPU
/// and an installed worker are four separate facts, each with its own field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelperProfile {
    /// Lowercase letters, digits and single hyphens. Names the helper's
    /// folder and its pin (`reelwright-<id>`).
    pub id: String,
    /// The name shown in the interface.
    pub name: String,
    /// What the owner typed when adding it: an alias from their SSH
    /// configuration, or a computer name or address. Shown, never dialed.
    pub target: String,
    /// The helper's address on the local network. Every dial goes here.
    pub lan_address: String,
    /// The Windows account Reelwright signs in to.
    pub user: String,
    pub port: u16,
    /// A reference to a private key file. Reelwright hands the path to
    /// OpenSSH and never opens the file. None uses the account's default key.
    #[serde(default)]
    pub identity_file: Option<PathBuf>,
    /// The identity the owner confirmed. Always set for a saved helper.
    pub host_key: PinnedKey,
    /// When a sign-in last succeeded; None until the first one does.
    #[serde(default)]
    pub signed_in_at: Option<u64>,
    #[serde(default)]
    pub os: Option<HelperOs>,
    #[serde(default)]
    pub gpus: Vec<GpuInfo>,
    #[serde(default)]
    pub worker: Option<WorkerState>,
    /// The Blender a 3D job runs with on this helper: blender.exe (what Install
    /// Blender saves, rw_bridge::blender_install), or a Python that has Blender's
    /// bpy module, set by hand. The name is kept for saved profiles.
    #[serde(default)]
    pub blender_python: Option<String>,
    /// VRAM kept free on each GPU for whoever sits at the helper.
    #[serde(default = "default_reserve")]
    pub vram_reserve_mb: u32,
    /// Most jobs Reelwright runs at once on one of this helper's GPUs.
    #[serde(default = "default_slots")]
    pub max_slots_per_gpu: u32,
    /// The owner explicitly allowed this helper's address to be a public
    /// one. Without it only private-network addresses are dialed (`net.rs`).
    #[serde(default)]
    pub allow_public_address: bool,
    /// This enrollment's own identity: made once, at random, when the owner
    /// confirmed the helper's fingerprint. Jobs are bound to it, not to the
    /// helper's name or id, which a different computer could be given later.
    #[serde(default)]
    pub enrollment: String,
    #[serde(default)]
    pub added_at: u64,
    /// When this computer started removing the helper. Set first, under
    /// the registry lock and only for this enrollment; the row is deleted
    /// last, once its settings, pin and slot records are gone. A row still
    /// marked is a removal that did not finish: nothing dials it, and
    /// removing it again by its id finishes the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removing_since: Option<u64>,
    /// When an install last got as far as putting its program in place and
    /// was then not confirmed (its last check found another program there,
    /// no answer came, or the new worker never answered): a worker this
    /// computer didn't record may be on the helper, even when `worker` is
    /// None. Removing the helper with its worker takes it off like a
    /// recorded one; a confirmed install or a removal clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_unconfirmed: Option<u64>,
}
pub fn default_reserve() -> u32 {
    2048
}
pub fn default_slots() -> u32 {
    2
}

impl HelperProfile {
    /// The name this helper's key is pinned under. It belongs to the helper,
    /// not to an address, so a helper that moves to another address is still
    /// checked against the same key.
    pub fn host_key_alias(&self) -> String {
        alias(&self.id)
    }
}
impl HelperProfile {
    /// The identity jobs are bound to. A profile saved before enrollments
    /// had one is identified by the moment its key was pinned.
    pub fn enrollment_id(&self) -> String {
        if self.enrollment.is_empty() {
            format!("pinned-{}-{}", self.host_key.pinned_at, self.id)
        } else {
            self.enrollment.clone()
        }
    }
}
pub fn alias(id: &str) -> String {
    format!("reelwright-{id}")
}

fn invalid(detail: &str, fix: &str) -> BridgeError {
    BridgeError::invalid(detail, fix)
}

// --------------------------------------------------------------- ADAPTED --
// nodes.rs lines 79-95 (`validate_id`): the same rule, with Reelwright's
// reserved words.
pub fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 32
        || !id.as_bytes()[0].is_ascii_lowercase()
        || id.ends_with('-')
        || id.contains("--")
        || !id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        || matches!(id, "this" | "laptop" | "auto" | "local")
    {
        return Err(BridgeError::local("A saved helper has an invalid identifier."));
    }
    Ok(())
}
/// A helper id from its display name: lowercase letters, digits and single
/// hyphens, starting with a letter, different from every id in `taken`.
pub fn slug(name: &str, taken: &[String]) -> String {
    let mut base = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.ends_with('-') && !base.is_empty() {
            base.push('-');
        }
    }
    let mut base: String = base.trim_end_matches('-').chars().take(24).collect();
    base = base.trim_end_matches('-').to_owned();
    if base.is_empty() || !base.as_bytes()[0].is_ascii_lowercase() || validate_id(&base).is_err() {
        base = format!("helper-{base}").trim_end_matches('-').to_owned();
    }
    let mut id = base.clone();
    let mut n = 2;
    while taken.iter().any(|t| *t == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

// ---------------------------------------------------------------- COPIED --
// enroll.rs lines 41-55 (`validate_host`) and 102-115 (`validate_user`):
// the rules are unchanged; the messages are Reelwright's.

/// A host name or IPv4 address that needs no quoting anywhere it is used.
pub fn validate_address(host: &str) -> Result<()> {
    if host.is_empty()
        || host.len() > 253
        || host.starts_with(['-', '.'])
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
    {
        return Err(invalid(
            "Enter the helper's name or address, for example RenderPC or 192.168.1.20.",
            "Use only letters, digits, dots and dashes.",
        ));
    }
    Ok(())
}
pub fn validate_user(user: &str) -> Result<()> {
    if user.is_empty()
        || user.len() > 64
        || user.starts_with(['-', '.'])
        || !user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(invalid(
            "Enter the account name you sign in with on the helper, for example alex.",
            "Use the Windows account name, without a domain or an @.",
        ));
    }
    Ok(())
}
// COPIED from state.rs lines 293-309 (`validate_host`): the plain-identifier
// rule for a value that reaches OpenSSH as its own argument. Reelwright uses
// it for the alias an owner types, which is only ever passed to `ssh -G`.
pub fn validate_plain(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 253
        || value.starts_with('-')
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:-@[]".contains(c))
    {
        return Err(invalid(
            "An SSH alias or computer name can only contain letters, digits, dots, dashes and underscores.",
            "Check it for spaces or other symbols.",
        ));
    }
    Ok(())
}
/// What kind of storage a drive letter is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    /// A disk inside this computer.
    Fixed,
    /// A network drive, a removable disk, or nothing at all.
    Other,
}
/// The only ways Reelwright ever touches the filesystem on behalf of a
/// key-file reference. Injected, so a test can prove which lookups happen.
pub trait LocalFiles: Send + Sync {
    /// A question about the drive letter, answered by Windows from its own
    /// table of drives. It does not open the path and contacts no server.
    fn drive_kind(&self, letter: char) -> DriveKind;
    fn is_file(&self, path: &Path) -> bool;
    /// A link or junction, which could lead off this computer.
    fn is_reparse(&self, path: &Path) -> bool;
}
pub struct SystemFiles;
impl LocalFiles for SystemFiles {
    fn drive_kind(&self, letter: char) -> DriveKind {
        #[cfg(windows)]
        {
            use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::HSTRING};
            // 3 is DRIVE_FIXED.
            if unsafe { GetDriveTypeW(&HSTRING::from(format!("{letter}:\\"))) } == 3 {
                return DriveKind::Fixed;
            }
        }
        let _ = letter;
        DriveKind::Other
    }
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn is_reparse(&self, path: &Path) -> bool {
        crate::download::is_reparse(path)
    }
}

fn key_shape() -> BridgeError {
    invalid(
        "The key file must be given as a full path on a disk in this computer, for example C:\\Users\\You\\.ssh\\id_ed25519.",
        "Type the whole path, starting with a drive letter. Network folders, and paths with quotes or percent signs, can't be used.",
    )
}
/// The shape of a key-file reference, judged from its text alone: a drive
/// letter, a colon, a backslash, and nothing that needs quoting. A network
/// path (`\\server\share`), a device path (`\\?\`) and a relative path are
/// refused here, before anything could look them up. **No filesystem access.**
pub fn key_reference_syntax(text: &str) -> Result<PathBuf> {
    let text = text.trim().replace('/', "\\");
    let bytes = text.as_bytes();
    let drive = bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !drive
        || text.len() > 400
        || text[2..].contains(':')
        || text.contains("\\\\")
        || text.split('\\').any(|part| part == ".." || part == ".")
        || text.chars().any(|c| c.is_control() || "\"%<>|?*".contains(c))
    {
        return Err(key_shape());
    }
    Ok(PathBuf::from(text))
}
/// Whether a key-file reference may be used at all: the right shape, on a
/// disk inside this computer. Safe to call before a helper is trusted: for a
/// disallowed path it makes no lookup of any kind, and for an allowed one it
/// asks only what kind of drive the letter is. The path itself is not
/// touched.
pub fn key_reference_eligible(files: &dyn LocalFiles, text: &str) -> Result<PathBuf> {
    let path = key_reference_syntax(text)?;
    let letter = text.trim().chars().next().unwrap_or('?');
    if files.drive_kind(letter) != DriveKind::Fixed {
        return Err(key_shape());
    }
    Ok(path)
}
/// Whether an eligible key file is really there, with no link or junction on
/// the way to it. Called only after the owner has confirmed the helper's
/// fingerprint. The file is never opened.
pub fn key_reference_present(files: &dyn LocalFiles, path: &Path) -> bool {
    let mut step = PathBuf::new();
    for part in path.components() {
        step.push(part);
        if step.parent().is_some() && files.is_reparse(&step) {
            return false;
        }
    }
    files.is_file(path)
}
/// A full Windows path to a program on the helper. It travels as JSON data
/// and is launched without a shell; this only refuses the obviously wrong.
pub fn validate_remote_program(value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    let drive = bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if !drive || value.len() > 240 || value.chars().any(|c| c.is_control() || "\"<>|?*".contains(c)) {
        return Err(invalid(
            "A program on the helper must be a full Windows path, such as C:\\Tools\\python.exe.",
            "Check the path for quotes or other symbols.",
        ));
    }
    Ok(())
}
pub fn validate(profile: &HelperProfile) -> Result<()> {
    validate_id(&profile.id)?;
    let name = profile.name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(invalid(
            "A helper needs a name of up to 40 characters.",
            "Give it a short name, like the computer's own name.",
        ));
    }
    validate_plain(&profile.target)?;
    validate_address(&profile.lan_address)?;
    validate_user(&profile.user)?;
    if profile.port == 0 {
        return Err(invalid(
            "The SSH port can't be zero.",
            "Leave the port empty to use the usual one (22).",
        ));
    }
    if let Some(path) = &profile.identity_file {
        // Shape only: validating a saved profile never touches the file.
        key_reference_syntax(&path.to_string_lossy())?;
    }
    if profile.lan_address.parse::<std::net::Ipv4Addr>().is_err() {
        return Err(invalid(
            "A saved helper's address must be an IPv4 address.",
            "Remove the helper and add it again.",
        ));
    }
    if let Some(python) = &profile.blender_python {
        validate_remote_program(python)?;
    }
    if profile.max_slots_per_gpu == 0 || profile.max_slots_per_gpu > 8 {
        return Err(invalid(
            "A GPU can run between 1 and 8 jobs at once.",
            "Choose a number from 1 to 8.",
        ));
    }
    if !profile.host_key.fingerprint.starts_with("SHA256:") || profile.host_key.fingerprint.len() > 128 {
        return Err(BridgeError::local("A saved helper has an unreadable identity."));
    }
    Ok(())
}

// --------------------------------------------------------------- ADAPTED --
// state.rs lines 75-111 and 497-515: every writer holds one lock file, reads,
// changes, validates and renames a temporary file over the old one. Reads are
// bounded, as in nodes.rs.

#[derive(Serialize, Deserialize)]
struct Saved {
    v: u32,
    helpers: Vec<HelperProfile>,
}

/// The saved helpers of one Reelwright state folder.
#[derive(Clone, Debug)]
pub struct ProfileStore {
    root: PathBuf,
}
impl ProfileStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }
    fn file(&self) -> PathBuf {
        self.root.join("helpers.json")
    }
    fn locked<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        fs::create_dir_all(&self.root)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.root.join("helpers.lock"))?;
        fs2::FileExt::lock_exclusive(&lock)?;
        work()
    }
    fn read(&self) -> Result<Vec<HelperProfile>> {
        let file = self.file();
        if !file.exists() {
            return Ok(Vec::new());
        }
        let mut bytes = Vec::new();
        fs::File::open(file)?
            .take(MAX_SAVED_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SAVED_BYTES {
            return Err(BridgeError::local("The saved helpers file is too large to be Reelwright's."));
        }
        let saved: Saved = serde_json::from_slice(&bytes)?;
        Ok(saved.helpers)
    }
    fn write(&self, helpers: &[HelperProfile]) -> Result<()> {
        let saved = Saved {
            v: 1,
            helpers: helpers.to_vec(),
        };
        atomic_bytes(&self.file(), &serde_json::to_vec_pretty(&saved)?)
    }
    pub fn list(&self) -> Result<Vec<HelperProfile>> {
        self.locked(|| self.read())
    }
    pub fn get(&self, id: &str) -> Result<HelperProfile> {
        self.list()?
            .into_iter()
            .find(|helper| helper.id == id)
            .ok_or_else(missing)
    }
    /// Save a new profile. One computer is one helper: a second profile for
    /// the same address and port is refused, because two cards for one
    /// computer would send it twice the work.
    pub fn add(&self, profile: HelperProfile) -> Result<HelperProfile> {
        validate(&profile)?;
        self.locked(|| {
            let mut helpers = self.read()?;
            if helpers.len() >= MAX_HELPERS {
                return Err(invalid(
                    "Reelwright keeps up to 16 helpers.",
                    "Remove one you no longer use, then add this one.",
                ));
            }
            if let Some(existing) = helpers.iter().find(|h| {
                h.id == profile.id
                    || (h.lan_address.eq_ignore_ascii_case(&profile.lan_address) && h.port == profile.port)
            }) {
                return Err(invalid(
                    &format!("{} is already added as {}. Each computer only needs adding once.", profile.lan_address, existing.name),
                    "Use its card in the list, or remove it first.",
                ));
            }
            if helpers.iter().any(|h| h.name.eq_ignore_ascii_case(&profile.name)) {
                return Err(invalid(
                    &format!("Another helper is already called {}.", profile.name),
                    "Give this one a different name.",
                ));
            }
            helpers.push(profile.clone());
            self.write(&helpers)?;
            Ok(profile)
        })
    }
    /// Add a helper as one transaction. The registry lock is taken first;
    /// `stage` then sees every saved helper, reserves an id, and writes the
    /// new helper's pin and profile into a folder that it creates for this
    /// attempt alone, returning that folder. Only then is the registry
    /// written. If the registry cannot be written, that one folder is
    /// removed. Nothing belonging to another helper, or to another attempt
    /// running at the same moment, is ever touched.
    pub fn add_trusted(&self, stage: impl FnOnce(&[HelperProfile]) -> Result<(HelperProfile, PathBuf)>) -> Result<HelperProfile> {
        self.locked(|| {
            let mut helpers = self.read()?;
            if helpers.len() >= MAX_HELPERS {
                return Err(invalid(
                    "Reelwright keeps up to 16 helpers.",
                    "Remove one you no longer use, then add this one.",
                ));
            }
            let (profile, staged) = stage(&helpers)?;
            helpers.push(profile.clone());
            if let Err(error) = self.write(&helpers) {
                let _ = fs::remove_dir_all(&staged);
                return Err(error);
            }
            Ok(profile)
        })
    }
    /// Change one saved profile under the lock and return the result.
    pub fn update(&self, id: &str, change: impl FnOnce(&mut HelperProfile)) -> Result<HelperProfile> {
        self.locked(|| {
            let mut helpers = self.read()?;
            let helper = helpers.iter_mut().find(|h| h.id == id).ok_or_else(missing)?;
            change(helper);
            validate(helper)?;
            let result = helper.clone();
            self.write(&helpers)?;
            Ok(result)
        })
    }
    /// Change the saved profile `id` only if it is still the enrollment
    /// `enrollment`. A helper id can be reused by a later enrollment once
    /// the first is removed; a change meant for the first never reaches it.
    pub fn update_enrolled(&self, id: &str, enrollment: &str, change: impl FnOnce(&mut HelperProfile)) -> Result<HelperProfile> {
        self.update_where(id, |h| h.enrollment_id() == enrollment, change)?.ok_or_else(missing)
    }
    /// Change the saved profile `id` only if `accept` holds for it as it is
    /// under the lock. None, and nothing written, when it does not.
    pub fn update_where(&self, id: &str, accept: impl FnOnce(&HelperProfile) -> bool, change: impl FnOnce(&mut HelperProfile)) -> Result<Option<HelperProfile>> {
        self.locked(|| {
            let mut helpers = self.read()?;
            let Some(helper) = helpers.iter_mut().find(|h| h.id == id) else {
                return Ok(None);
            };
            if !accept(helper) {
                return Ok(None);
            }
            change(helper);
            validate(helper)?;
            let result = helper.clone();
            self.write(&helpers)?;
            Ok(Some(result))
        })
    }
    /// Remove the saved profile `id` only if it is the enrollment
    /// `enrollment`. Returns whether it was removed.
    pub fn remove_enrolled(&self, id: &str, enrollment: &str) -> Result<bool> {
        self.locked(|| {
            let mut helpers = self.read()?;
            let before = helpers.len();
            helpers.retain(|h| !(h.id == id && h.enrollment_id() == enrollment));
            if helpers.len() == before {
                return Ok(false);
            }
            self.write(&helpers)?;
            Ok(true)
        })
    }
}
fn missing() -> BridgeError {
    invalid("That helper is no longer saved.", "Add it again from Machines.")
}

pub fn atomic_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| BridgeError::local("A settings path is invalid."))?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture(id: &str, address: &str) -> HelperProfile {
    HelperProfile {
        id: id.into(),
        name: id.into(),
        target: address.into(),
        lan_address: address.into(),
        user: "ada".into(),
        port: 22,
        identity_file: None,
        host_key: PinnedKey {
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:Mp/+7chdCKA18z2Nkc1AbQBK9Y0YoxlDfw9ZkdI/cfo".into(),
            pinned_at: crate::protocol::now(),
        },
        signed_in_at: None,
        os: None,
        gpus: Vec::new(),
        worker: None,
        blender_python: None,
        vram_reserve_mb: default_reserve(),
        max_slots_per_gpu: default_slots(),
        allow_public_address: false,
        enrollment: format!("enrollment-of-{id}"),
        added_at: crate::protocol::now(),
        removing_since: None,
        worker_unconfirmed: None,
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A filesystem that records every question it is asked.
    pub(crate) struct Watched {
        pub fixed: Vec<char>,
        pub files: Vec<PathBuf>,
        pub links: Vec<PathBuf>,
        pub asked: std::sync::Mutex<Vec<String>>,
    }
    impl LocalFiles for Watched {
        fn drive_kind(&self, letter: char) -> DriveKind {
            self.asked.lock().unwrap().push(format!("drive {letter}"));
            if self.fixed.contains(&letter.to_ascii_uppercase()) { DriveKind::Fixed } else { DriveKind::Other }
        }
        fn is_file(&self, path: &Path) -> bool {
            self.asked.lock().unwrap().push(format!("is_file {}", path.display()));
            self.files.iter().any(|f| f == path)
        }
        fn is_reparse(&self, path: &Path) -> bool {
            self.asked.lock().unwrap().push(format!("is_reparse {}", path.display()));
            self.links.iter().any(|f| f == path)
        }
    }
    pub(crate) fn watched() -> Watched {
        Watched {
            fixed: vec!['C'],
            files: vec![PathBuf::from("C:\\Users\\Ada\\.ssh\\id_ed25519")],
            links: Vec::new(),
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::watched;
    use super::*;
    use crate::error::ErrorKind;

    // The host and user cases are enroll.rs's `hosts_and_users_never_need_quoting`.
    #[test]
    fn hosts_and_users_never_need_quoting() {
        for good in ["RenderPC", "192.168.1.121", "renderpc.local", "spark-bb3b"] {
            assert!(validate_address(good).is_ok(), "{good}");
        }
        for bad in ["", "-oProxyCommand=x", ".hidden", "render pc", "a;b", "a\"b", "a_b", "[fe80::1]", &"x".repeat(254)] {
            assert_eq!(validate_address(bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
        for good in ["alex", "Alex", "alex.v", "b_1"] {
            assert!(validate_user(good).is_ok(), "{good}");
        }
        for bad in ["", "-l", "alex ny", "alex@x", "a'b", "a%b"] {
            assert!(validate_user(bad).is_err(), "{bad}");
        }
        for good in ["renderpc", "my_box", "render-box.local"] {
            assert!(validate_plain(good).is_ok(), "{good}");
        }
        for bad in ["", "-oProxyCommand=x", "host name", "host;id", "h$(x)", "h|x", "h&x"] {
            assert!(validate_plain(bad).is_err(), "{bad}");
        }
        for good in ["C:\\Users\\alex\\render-kit\\envs\\bpy311\\python.exe", "D:/Program Files/Blender/python.exe"] {
            assert!(validate_remote_program(good).is_ok(), "{good}");
        }
        for bad in ["python.exe", "\\\\server\\share\\python.exe", "C:\\a\"b.exe", "C:\\a|b", "C:"] {
            assert!(validate_remote_program(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ids_come_from_names_and_follow_the_device_id_rule() {
        assert_eq!(slug("RenderPC", &[]), "renderpc");
        assert_eq!(slug("  Render Box #2 ", &[]), "render-box-2");
        assert_eq!(slug("4090 tower", &[]), "helper-4090-tower");
        assert_eq!(slug("!!!", &[]), "helper");
        assert_eq!(slug("laptop", &[]), "helper-laptop");
        assert_eq!(slug("RenderPC", &["renderpc".into(), "renderpc-2".into()]), "renderpc-3");
        for name in ["RenderPC", "Render Box #2", "4090 tower", "!!!", "a--b", &"long name ".repeat(9)] {
            let id = slug(name, &[]);
            assert!(validate_id(&id).is_ok(), "{name} -> {id}");
        }
        for bad in ["", "Render", "a--b", "a-", "1a", "this", "a_b", &"a".repeat(33)] {
            assert!(validate_id(bad).is_err(), "{bad}");
        }
        assert_eq!(fixture("renderpc", "192.168.50.20").host_key_alias(), "reelwright-renderpc");
    }

    #[test]
    fn a_profile_holds_a_key_reference_and_never_key_contents() {
        let folder = tempfile::tempdir().unwrap();
        let key = folder.path().join("helper_ed25519");
        fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\nNOT-A-REAL-KEY\n").unwrap();
        let store = ProfileStore::new(&folder.path().join("bridge"));
        let mut profile = fixture("render-box", "192.168.50.20");
        profile.identity_file = Some(key.clone());
        let saved = store.add(profile.clone()).unwrap();
        let text = fs::read_to_string(folder.path().join("bridge/helpers.json")).unwrap();
        assert!(text.contains("helper_ed25519"), "the path is the reference");
        assert!(!text.contains("PRIVATE KEY") && !text.contains("NOT-A-REAL-KEY"));
        assert_eq!(store.list().unwrap(), vec![saved.clone()]);
        // No leftover temporary files beside the settings.
        let names: Vec<String> = fs::read_dir(folder.path().join("bridge"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");

        // A relative, network or unquotable key path is refused.
        for bad in [PathBuf::from("id_ed25519"), PathBuf::from("\\\\server\\share\\key"), folder.path().join("a%b")] {
            let mut other = fixture("other", "192.168.50.21");
            other.identity_file = Some(bad);
            assert_eq!(store.add(other).unwrap_err().kind, ErrorKind::InvalidInput);
        }
        // So is an address that is not a literal IPv4 address.
        assert!(store.add(fixture("named", "render-box.local")).is_err());
        // One computer is one helper; names are unique too.
        assert!(store.add(fixture("second", "192.168.50.20")).is_err());
        let mut same_name = fixture("third", "192.168.50.23");
        same_name.name = "RENDER-BOX".into();
        assert!(store.add(same_name).is_err());
        // The same address on another port is another SSH server.
        let mut other_port = fixture("fourth", "192.168.50.20");
        other_port.port = 2222;
        assert!(store.add(other_port).is_ok());

        let updated = store.update(&saved.id, |helper| helper.signed_in_at = Some(42)).unwrap();
        assert_eq!(updated.signed_in_at, Some(42));
        // An update that breaks the rules changes nothing on disk.
        assert!(store.update(&saved.id, |helper| helper.lan_address = "bad address".into()).is_err());
        assert!(store.update(&saved.id, |helper| helper.user = "a;b".into()).is_err());
        assert_eq!(store.get(&saved.id).unwrap().lan_address, "192.168.50.20");
        // Removal is by enrollment: another enrollment's id is left alone.
        assert!(!store.remove_enrolled(&saved.id, "another-enrollment").unwrap());
        assert!(store.remove_enrolled(&saved.id, &saved.enrollment_id()).unwrap());
        assert!(store.get(&saved.id).is_err());
    }


    #[test]
    fn a_disallowed_key_path_causes_no_lookup_of_any_kind() {
        let files = watched();
        for bad in [
            "\\\\fileserver\\keys\\id_ed25519",
            "\\\\192.0.2.9\\c$\\id_ed25519",
            "//fileserver/keys/id_ed25519",
            "\\\\?\\UNC\\fileserver\\keys\\id",
            "\\\\?\\C:\\Users\\Ada\\.ssh\\id_ed25519",
            "\\\\.\\pipe\\x",
            "id_ed25519",
            ".ssh\\id_ed25519",
            "C:id_ed25519",
            "C:\\Users\\..\\..\\x",
            "C:\\a\"b",
            "C:\\a%b",
            "C:\\a:stream",
            "",
        ] {
            assert_eq!(key_reference_eligible(&files, bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
        assert!(files.asked.lock().unwrap().is_empty(), "{:?}", files.asked.lock().unwrap());
        // A well-shaped path on a network or removable drive is refused after
        // one question about the drive letter, and none about the path.
        assert!(key_reference_eligible(&files, "Z:\\keys\\id_ed25519").is_err());
        assert_eq!(*files.asked.lock().unwrap(), ["drive Z"]);
    }

    #[test]
    fn an_allowed_key_path_is_not_looked_up_until_presence_is_asked_for() {
        let files = watched();
        let path = key_reference_eligible(&files, "C:/Users/Ada/.ssh/id_ed25519").unwrap();
        assert_eq!(path, PathBuf::from("C:\\Users\\Ada\\.ssh\\id_ed25519"));
        assert_eq!(*files.asked.lock().unwrap(), ["drive C"], "eligibility never touches the path");
        assert!(key_reference_present(&files, &path));
        assert!(files.asked.lock().unwrap().iter().any(|q| q.starts_with("is_file")));
        assert!(!key_reference_present(&files, Path::new("C:\\Users\\Ada\\.ssh\\missing")));
        // A junction on the way to the key could lead off this computer.
        let mut linked = watched();
        linked.links.push(PathBuf::from("C:\\Users\\Ada\\.ssh"));
        assert!(!key_reference_present(&linked, &path));
        assert!(!linked.asked.lock().unwrap().iter().any(|q| q.starts_with("is_file")), "the file behind a link is never looked at");
    }

    #[test]
    fn an_oversized_or_foreign_settings_file_is_refused_not_trusted() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("helpers.json"), vec![b' '; (MAX_SAVED_BYTES + 2) as usize]).unwrap();
        assert!(ProfileStore::new(folder.path()).list().is_err());
        fs::write(folder.path().join("helpers.json"), b"{\"v\":1,\"helpers\":[{\"id\":\"x\"}]}").unwrap();
        assert!(ProfileStore::new(folder.path()).list().is_err());
    }
}
