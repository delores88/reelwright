//! Reelwright's update state folder, durable update writes, and the work
//! admission guard that the updater shares with every job start.
//!
//! Ported from CodaClauda 58712b2 `update_storage.rs`: `reject_links`,
//! `directory` and `atomic_json` are unchanged. CodaClauda's coordination-board
//! guard is replaced by Reelwright's own (docs/UPDATER.md, "Admission guard"):
//!
//! * Every job start takes a [`Permit`]: a shared lock on `admission.lock` in
//!   the update state folder, held for the job's whole life, and a count in
//!   this window's gate. The updater takes the same file exclusively, so a job
//!   in any Reelwright window, or a helper's installation, excludes the other.
//! * Install closes this window's gate first ([`Admission::close`]), names
//!   whatever is still running (this window's own job lists and the permits it
//!   holds), and only then takes the exclusive lock. The gate stays closed
//!   through the handoff; the staged helper takes the exclusive lock before it
//!   confirms READY and holds it through setup and relaunch.
//! * While Windows setup may still be running and its end is not yet
//!   established, the install-in-progress guard (`setup-guard.json`, written by
//!   the helper just before setup starts) refuses every job start and every
//!   install, in every window and across restarts, also after the helper's
//!   locks are gone (Codex re-review of 5d25940, P1).
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

type Result<T> = std::result::Result<T, String>;

/// Tauri's app-local-data folder name for Reelwright (its identifier). The
/// updater keeps its state in `%LOCALAPPDATA%\com.deloresai.reelwright\updates`.
/// It cannot be `%LOCALAPPDATA%\Reelwright\updates`: that folder is the NSIS
/// currentUser install folder, and the helper refuses a state folder inside
/// the installation it replaces.
#[cfg_attr(test, allow(dead_code))]
pub const STATE_FOLDER: &str = "com.deloresai.reelwright";
/// The lock every job start shares and every installation holds alone.
pub const ADMISSION_LOCK: &str = "admission.lock";
/// The install-in-progress guard: the helper writes it (atomically) just
/// before it asks Windows to start setup, and it is removed only once
/// setup's end is established (its exit observed, or setup seen no longer
/// running), or when the person chooses to continue after the bound
/// (docs/UPDATER.md, "Setup that cannot be followed"). While it exists no
/// job and no install is admitted.
pub const SETUP_GUARD: &str = "setup-guard.json";

/// Whether the install-in-progress guard is in `root`. An answer that cannot
/// be read is an error: admission then fails closed.
pub fn setup_guard_present(root: &Path) -> Result<bool> {
    match fs::symlink_metadata(root.join(SETUP_GUARD)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("Reelwright could not check whether Windows setup is still running.".into()),
    }
}

/// Where the update state lives: under the unredirected LocalAppData known
/// folder (no packaged-host redirection). Test builds use a temporary folder
/// and never touch the profile.
pub fn state_root() -> Result<PathBuf> {
    #[cfg(test)]
    {
        crate::update_testkit::root().ok_or_else(|| "No test update folder is set.".to_owned())
    }
    #[cfg(not(test))]
    {
        Ok(crate::update_helper::local_app_data()?
            .join(STATE_FOLDER)
            .join("updates"))
    }
}

fn reject_links(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err("Update storage paths must be absolute.".into());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err("Update storage cannot use reparse points.".into());
                    }
                }
                if metadata.file_type().is_symlink() {
                    return Err("Update storage cannot use symbolic links.".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Update storage is inaccessible.".into()),
        }
    }
    Ok(())
}

fn directory(path: &Path) -> Result<PathBuf> {
    reject_links(path)?;
    let actual = path
        .canonicalize()
        .map_err(|_| "Update storage is missing.")?;
    if !actual.is_dir() {
        return Err("Update storage is not a directory.".into());
    }
    Ok(actual)
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    reject_links(path)?;
    let parent = directory(
        path.parent()
            .ok_or("Update storage has no parent directory.")?,
    )?;
    let name = path.file_name().ok_or("Update storage has no file name.")?;
    let target = parent.join(name);
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "Update state could not be encoded.")?;
    let mut temporary = tempfile::NamedTempFile::new_in(&parent)
        .map_err(|_| "Update state could not be reserved.")?;
    temporary
        .write_all(&bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|_| "Update state could not be saved.")?;
    // Recheck immediately before atomic replacement; never follow a replaced link.
    reject_links(&target)?;
    temporary
        .persist(&target)
        .map_err(|_| "Update state could not be finalized.")?;
    Ok(())
}

/// Open the admission lock in `root` without following links, keeping its
/// identity (no delete sharing), so it cannot be renamed away while held.
pub fn open_admission_lock(root: &Path) -> Result<File> {
    let path = root.join(ADMISSION_LOCK);
    reject_links(&path)?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT; read and write sharing only.
        options.custom_flags(0x00200000).share_mode(3);
    }
    let file = options
        .open(&path)
        .map_err(|_| "The update admission lock is unavailable.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "The update admission lock cannot be checked.")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("The update admission lock cannot be a reparse point.".into());
        }
    }
    if !metadata.is_file() {
        return Err("The update admission lock is not a file.".into());
    }
    Ok(file)
}

/// The kinds of work a permit is taken for, in the words an install refusal uses.
pub mod work {
    pub const FILM: &str = "a film is being made";
    pub const WRITER: &str = "the script writer is working";
    pub const DIRECTOR: &str = "a Director message is being answered";
    pub const EDIT: &str = "an edit to a film is being saved";
    pub const SUGGEST: &str = "a pronunciation suggestion is running";
    pub const PRONOUNCE: &str = "a pronunciation take is being ranked or saved";
    pub const PUBLISH: &str = "a publish upload is in flight";
    pub const RECORDER: &str = "the Recorder is capturing a clip";
    /// A camera or screen take (0.9.0), from its start to Stop or Cancel.
    pub const CAPTURE: &str = "the Recorder is recording the camera or the screen";
    pub const TAKE_RECOVER: &str = "a recording that was cut off is being made into a video";
    pub const COMPONENTS: &str = "the film engine's components are downloading";
    pub const HELPER: &str = "a render helper is being set up, repaired or removed";
    pub const RENDER: &str = "a test render is running on a render helper";
    pub const BLENDER: &str = "Blender is being set up on a render helper";
    /// Saving what a helper is (trusting it, its sign-in check, its graphics card, Blender's path).
    pub const HELPER_SAVE: &str = "a render helper's details are being saved";
    /// Check again, Keep earlier results, Check result, and the first recovery of results folders.
    pub const RESULTS: &str = "render results are being recovered, kept or checked";
    pub const OPINION: &str = "a second opinion is reading the script";
    /// Library file work: a new film or project, Add existing folder, Duplicate,
    /// Make a Short, Rename, Move, Archive or Restore, and the Recycle Bin batch.
    pub const LIBRARY: &str = "films are being added, copied, moved, archived or deleted in the Library";
    /// Guided manual export (the film and its text written into the film's folder).
    pub const EXPORT: &str = "a film is being exported";
    /// "Choose a clip": a picked recording copied into the film's recordings folder.
    pub const CLIP: &str = "a pronunciation clip is being copied into a film";
    /// Publish reconcile: the person's look at the destination recorded in
    /// the publishing records (rw-publish changes the vault's seal before its
    /// database commit).
    pub const PUBLISH_RECORD: &str = "a publish result is being recorded";
}

/// The words a job start is refused with while an update is being installed.
pub const INSTALLING: &str = "Reelwright is installing an update";
const INSTALLING_DETAIL: &str =
    "Windows setup is about to replace Reelwright's programs, so new work can't start now.";
const INSTALLING_FIX: &str = "Wait for setup to finish. Reelwright opens again afterwards.";
/// The words a job start is refused with when admission could not be checked.
pub const UNCHECKED: &str = "Reelwright could not check whether an update is being installed";
const UNCHECKED_DETAIL: &str = "Its update folder or admission lock could not be opened, so this work was not started: Windows setup must never close Reelwright in the middle of it.";
const UNCHECKED_FIX: &str = "Try again. If this keeps happening, restart Reelwright.";
/// The words a job start is refused with while Windows setup from an update
/// may still be running (the install-in-progress guard is present).
pub const SETUP_RUNNING: &str = "Windows setup from an update may still be running";
const SETUP_RUNNING_DETAIL: &str = "Reelwright has not yet confirmed that the setup it started has ended, so it starts no new work: setup could still be replacing its programs.";
const SETUP_RUNNING_FIX: &str = "Finish or close Windows setup. Settings > Updates says what Reelwright last saw, and offers a way on if it cannot tell.";
/// An install refused because setup from an earlier update may still be running.
pub const SETUP_RUNNING_INSTALL: &str = "Windows setup from the last update may still be running, so another update cannot start. Finish or close it (Settings > Updates says what Reelwright last saw), then choose Install update again. Nothing was installed.";

/// A job start was refused: an update is being handed to Windows setup,
/// Windows setup from an update may still be running (the guard), or the
/// admission lock could not be opened or checked (admission fails closed:
/// work that is not counted could outlive an install's check).
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Installing,
    SetupRunning,
    Unchecked,
}
impl Refused {
    fn words(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Refused::Installing => (INSTALLING, INSTALLING_DETAIL, INSTALLING_FIX),
            Refused::SetupRunning => (SETUP_RUNNING, SETUP_RUNNING_DETAIL, SETUP_RUNNING_FIX),
            Refused::Unchecked => (UNCHECKED, UNCHECKED_DETAIL, UNCHECKED_FIX),
        }
    }
}
impl From<Refused> for rw_studio::StudioError {
    fn from(refused: Refused) -> Self {
        let kind = if refused == Refused::Unchecked { "local" } else { "busy" };
        let (title, detail, fix) = refused.words();
        rw_studio::StudioError::new(kind, title, detail, fix)
    }
}
impl From<Refused> for rw_bridge::error::BridgeError {
    fn from(refused: Refused) -> Self {
        let (title, detail, fix) = refused.words();
        rw_bridge::error::BridgeError::new(rw_bridge::error::ErrorKind::Local, title, detail, fix)
    }
}

/// A shared lock attempt's answer: held, refused because an installation
/// holds the lock, or refused because the lock could not be checked.
fn shared(result: std::result::Result<(), std::fs::TryLockError>) -> std::result::Result<(), Refused> {
    match result {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => Err(Refused::Installing),
        Err(std::fs::TryLockError::Error(_)) => Err(Refused::Unchecked),
    }
}

#[derive(Default)]
struct Gate {
    closed: bool,
    running: BTreeMap<&'static str, usize>,
}

/// This window's work admission (see the module notes).
pub struct Admission {
    gate: Mutex<Gate>,
    /// Tests use their own folder; the app uses the update state folder.
    dir: Option<PathBuf>,
}

/// The app's one admission gate. Every job-starting command takes a permit
/// from it before doing anything else.
pub static ADMISSION: Admission = Admission::new();

/// Admission for one job, held for the job's whole life.
pub struct Permit<'a> {
    admission: &'a Admission,
    label: &'static str,
    _lock: File,
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if let Ok(mut gate) = self.admission.gate.lock() {
            if let Some(count) = gate.running.get_mut(self.label) {
                *count = count.saturating_sub(1);
            }
        }
    }
}

/// An update's hold on admission: this window admits no new work until it is
/// dropped, unless the handoff succeeded ([`Hold::keep_closed`]).
pub struct Hold<'a> {
    admission: &'a Admission,
    lock: Option<File>,
    keep_closed: bool,
}
impl Hold<'_> {
    /// Let the staged helper take the exclusive lock (it does so before it
    /// confirms READY). This window's gate stays closed.
    pub fn release_lock(&mut self) {
        self.lock = None;
    }
    /// The helper confirmed the handoff and this window is exiting: it never
    /// admits work again.
    pub fn keep_closed(mut self) {
        self.keep_closed = true;
    }
}
impl Drop for Hold<'_> {
    fn drop(&mut self) {
        if !self.keep_closed {
            if let Ok(mut gate) = self.admission.gate.lock() {
                gate.closed = false;
            }
        }
    }
}

impl Admission {
    pub const fn new() -> Self {
        Self {
            gate: Mutex::new(Gate {
                closed: false,
                running: BTreeMap::new(),
            }),
            dir: None,
        }
    }
    #[cfg(test)]
    pub fn at(dir: &Path) -> Self {
        Self {
            gate: Mutex::new(Gate::default()),
            dir: Some(dir.to_path_buf()),
        }
    }
    fn root(&self) -> Result<PathBuf> {
        match &self.dir {
            Some(dir) => Ok(dir.clone()),
            None => crate::updates::root(),
        }
    }

    /// A job start. Refused while this window hands an update to Windows
    /// setup, while any helper's installation holds the lock exclusively, or
    /// while the install-in-progress guard says Windows setup may still be
    /// running ([`Refused::SetupRunning`]: the helper's locks may be gone,
    /// but setup's end is not established).
    /// Admission fails closed: when the lock cannot be opened, the shared
    /// lock fails for any reason other than an installation holding it, or
    /// the guard cannot be checked, the job is refused ([`Refused::Unchecked`]).
    /// A job admitted without the shared lock would be invisible to another
    /// window's install and to the helper, which could then close Reelwright
    /// in the middle of it.
    pub fn enter(&self, label: &'static str) -> std::result::Result<Permit<'_>, Refused> {
        let mut gate = self.gate.lock().map_err(|_| Refused::Unchecked)?;
        if gate.closed {
            return Err(Refused::Installing);
        }
        let root = self.root().map_err(|_| Refused::Unchecked)?;
        let lock = open_admission_lock(&root).map_err(|_| Refused::Unchecked)?;
        shared(lock.try_lock_shared())?;
        // Checked while the shared lock is held: the guard is written only by
        // a helper holding the lock exclusively, so none can appear meanwhile.
        match setup_guard_present(&root) {
            Ok(false) => {}
            Ok(true) => return Err(Refused::SetupRunning),
            Err(_) => return Err(Refused::Unchecked),
        }
        *gate.running.entry(label).or_default() += 1;
        Ok(Permit {
            admission: self,
            label,
            _lock: lock,
        })
    }

    /// Close admission for an update handoff, or say what is still running.
    /// `active` reads this window's own job lists; the permits this window
    /// holds are added; the exclusive lock covers every other window and any
    /// helper. Nothing waits: the user finishes or stops the work and retries.
    pub fn close(&self, active: impl FnOnce() -> Vec<String>) -> Result<Hold<'_>> {
        let mut gate = self
            .gate
            .lock()
            .map_err(|_| "Reelwright could not check for running work. Nothing was installed.")?;
        if gate.closed {
            return Err("An update is already being handed to Windows setup.".into());
        }
        let mut busy = active();
        for (label, count) in &gate.running {
            if *count > 0 {
                busy.push((*label).to_owned());
            }
        }
        busy.sort();
        busy.dedup();
        if !busy.is_empty() {
            return Err(format!(
                "Finish or stop this work before installing the update: {}. Films being made can be stopped in the Jobs dock. Nothing was installed.",
                busy.join("; ")
            ));
        }
        let unchecked = "Reelwright could not check for running work. Nothing was installed.";
        let root = self.root().map_err(|_| unchecked)?;
        let lock = open_admission_lock(&root).map_err(|_| unchecked)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("Another Reelwright window is still working, or another update is being installed. Let that work finish or close that window, then choose Install update again. Nothing was installed.".into());
            }
            Err(_) => return Err(unchecked.into()),
        }
        // Setup from an earlier update that may still be running refuses
        // another install, as it refuses work.
        match setup_guard_present(&root) {
            Ok(false) => {}
            Ok(true) => return Err(SETUP_RUNNING_INSTALL.into()),
            Err(_) => return Err(unchecked.into()),
        }
        gate.closed = true;
        Ok(Hold {
            admission: self,
            lock: Some(lock),
            keep_closed: false,
        })
    }
}

/// What this window is running, from its own job lists (the state the
/// commands already keep; nothing here is a second record of it).
pub fn running_work(app: &tauri::AppHandle) -> Vec<String> {
    use tauri::Manager;
    let mut busy = Vec::new();
    if app.state::<crate::jobs::FilmJobs>().running() > 0 {
        busy.push(work::FILM.to_owned());
    }
    if app
        .state::<crate::Jobs>()
        .cancels
        .lock()
        .map(|c| !c.is_empty())
        .unwrap_or(true)
    {
        busy.push(work::RENDER.to_owned());
    }
    if app.state::<crate::slice4::Setup>().running() {
        busy.push(work::COMPONENTS.to_owned());
    }
    if app.state::<crate::slice4::Recording>().0.busy() {
        busy.push(work::RECORDER.to_owned());
    }
    if app.state::<crate::capture::Capture>().busy() {
        busy.push(work::CAPTURE.to_owned());
    }
    if app.state::<crate::studio::Suggesting>().running() > 0 {
        busy.push(work::SUGGEST.to_owned());
    }
    if app.state::<crate::opinion::Opinions>().running() > 0 {
        busy.push(work::OPINION.to_owned());
    }
    busy
}

/// At most this many files are checked for holders before setup.
pub const INVENTORY_LIMIT: usize = 4096;

/// Why the list of files Windows setup replaces is not complete. A partial
/// list could let Restart Manager answer "nothing holds them" while an
/// unlisted file is open, so setup is refused instead.
pub fn incomplete(reason: &str) -> String {
    format!("Reelwright could not list every one of its program files ({reason}), so it cannot confirm that none is in use. Nothing was installed.")
}

/// The files Windows setup replaces: the app and every file under `bin\`.
/// The answer is the complete inventory or an error ([`incomplete`]): any
/// folder or entry that cannot be read, a link or reparse point under `bin\`
/// (never followed, so what it leads to would go unchecked), or more than
/// [`INVENTORY_LIMIT`] files. A missing `bin\` holds nothing.
pub fn install_files(install: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    match fs::symlink_metadata(install.join("reelwright.exe")) {
        Ok(meta) if meta.is_file() => files.push(install.join("reelwright.exe")),
        Ok(_) => return Err(incomplete("reelwright.exe is not a plain file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(incomplete("reelwright.exe could not be read")),
    }
    let bin = install.join("bin");
    let mut folders = match fs::symlink_metadata(&bin) {
        Ok(meta) if meta.is_dir() && !reparse(&meta) => vec![bin],
        Ok(_) => return Err(incomplete("bin is not a plain folder")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err(incomplete("bin could not be read")),
    };
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(&folder).map_err(|_| incomplete("a folder under bin could not be listed"))?;
        for entry in entries {
            let entry = entry.map_err(|_| incomplete("a folder under bin could not be listed to the end"))?;
            let meta = entry
                .path()
                .symlink_metadata()
                .map_err(|_| incomplete("a file under bin could not be read"))?;
            if meta.file_type().is_symlink() || reparse(&meta) {
                return Err(incomplete("bin contains a link"));
            }
            if meta.is_dir() {
                folders.push(entry.path());
            } else if meta.is_file() {
                files.push(entry.path());
                if files.len() > INVENTORY_LIMIT {
                    return Err(incomplete(&format!("more than {INVENTORY_LIMIT} files")));
                }
            } else {
                return Err(incomplete("bin contains something that is neither a file nor a folder"));
            }
        }
    }
    Ok(files)
}

fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (c) A job holding admission refuses the installation and is named; a
    /// closed gate refuses new jobs; both reopen when released.
    #[test]
    fn admission_refuses_install_while_a_job_runs_and_jobs_while_installing() {
        let dir = tempfile::tempdir().unwrap();
        let admission = Admission::at(dir.path());
        let job = admission.enter("a film is being made").unwrap();
        let refused = admission.close(Vec::new).err().unwrap();
        assert!(refused.contains("a film is being made"), "{refused}");
        assert!(refused.contains("Nothing was installed"), "{refused}");
        drop(job);
        let hold = admission.close(Vec::new).unwrap();
        assert!(admission.enter("an edit to a film is being saved").is_err());
        // A second installation cannot start while one holds admission.
        assert!(admission.close(Vec::new).is_err());
        drop(hold);
        drop(admission.enter("an edit to a film is being saved").unwrap());
    }

    /// (c) This window's own job lists refuse the installation by name, even
    /// with no permit outstanding.
    #[test]
    fn running_work_from_the_job_lists_refuses_and_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let admission = Admission::at(dir.path());
        let refused = admission
            .close(|| {
                vec![
                    "a test render is running on a render helper".into(),
                    "the Recorder is capturing a clip".into(),
                ]
            })
            .err()
            .unwrap();
        assert!(refused.contains("test render") && refused.contains("Recorder"), "{refused}");
        // Refusing left admission open.
        drop(admission.enter("a Director message is being answered").unwrap());
    }

    /// (c) Another window's job (another process's shared lock) refuses the
    /// installation; a helper's exclusive lock refuses every job start.
    #[test]
    fn the_lock_file_excludes_jobs_and_installs_across_windows() {
        let dir = tempfile::tempdir().unwrap();
        let ours = Admission::at(dir.path());
        let theirs = Admission::at(dir.path());
        let their_job = theirs.enter("a film is being made").unwrap();
        let refused = ours.close(Vec::new).err().unwrap();
        assert!(refused.contains("Another Reelwright window"), "{refused}");
        drop(their_job);
        let mut hold = ours.close(Vec::new).unwrap();
        assert!(theirs.enter("a film is being made").is_err());
        // The helper takes the lock exclusively before READY; until it does,
        // this window's gate alone keeps its own jobs out.
        hold.release_lock();
        let helper = open_admission_lock(dir.path()).unwrap();
        helper.try_lock().unwrap();
        assert!(theirs.enter("a film is being made").is_err());
        assert!(ours.enter("a film is being made").is_err());
        drop(helper);
        hold.keep_closed();
        // A confirmed handoff keeps this (exiting) window closed.
        assert!(ours.enter("a film is being made").is_err());
        drop(theirs.enter("a film is being made").unwrap());
    }

    /// Codex review of d79eaca (P1): admission fails closed. A lock that
    /// cannot be opened (no folder, or something else in its place) or a
    /// shared-lock error other than contention refuses the job, in words that
    /// say so; an installation holding the lock refuses it as before.
    #[test]
    fn admission_fails_closed_when_the_lock_cannot_be_opened_or_checked() {
        let dir = tempfile::tempdir().unwrap();
        let missing = Admission::at(&dir.path().join("missing"));
        assert_eq!(missing.enter(work::LIBRARY).err(), Some(Refused::Unchecked));
        assert!(missing.close(Vec::new).is_err(), "the updater fails closed too");
        // Something that is not a file where the lock belongs.
        let blocked = dir.path().join("blocked");
        fs::create_dir_all(blocked.join(ADMISSION_LOCK)).unwrap();
        assert_eq!(Admission::at(&blocked).enter(work::EXPORT).err(), Some(Refused::Unchecked));
        // A refused start leaves nothing counted.
        let fine = Admission::at(dir.path());
        drop(fine.close(Vec::new).unwrap());
        // The shared lock's three answers.
        assert_eq!(shared(Ok(())), Ok(()));
        assert_eq!(shared(Err(std::fs::TryLockError::WouldBlock)), Err(Refused::Installing));
        assert_eq!(shared(Err(std::fs::TryLockError::Error(std::io::Error::other("transient")))), Err(Refused::Unchecked));
        // The two refusals read differently.
        let installing: rw_studio::StudioError = Refused::Installing.into();
        let unchecked: rw_studio::StudioError = Refused::Unchecked.into();
        assert_eq!(installing.title, INSTALLING);
        assert_eq!(unchecked.title, UNCHECKED);
    }

    /// Codex re-review of 5d25940 (P1): while the install-in-progress guard
    /// is present (Windows setup may still be running, its end not yet
    /// established), every job start is refused in its own words and so is
    /// another install, in any window, even with no helper holding a lock.
    /// A guard that cannot be checked refuses too; removing it reopens
    /// admission.
    #[test]
    fn the_setup_guard_refuses_work_and_installs_until_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let ours = Admission::at(dir.path());
        let theirs = Admission::at(dir.path());
        drop(ours.enter(work::FILM).unwrap());
        fs::write(dir.path().join(SETUP_GUARD), b"{}").unwrap();
        // No lock is held by anyone: the guard alone refuses.
        assert_eq!(ours.enter(work::FILM).err(), Some(Refused::SetupRunning));
        assert_eq!(theirs.enter(work::LIBRARY).err(), Some(Refused::SetupRunning));
        assert_eq!(ours.close(Vec::new).err().unwrap(), SETUP_RUNNING_INSTALL);
        // Refusing left the gate open and nothing counted.
        assert!(!ours.gate.lock().unwrap().closed);
        assert!(ours.gate.lock().unwrap().running.values().all(|n| *n == 0));
        let words: rw_studio::StudioError = Refused::SetupRunning.into();
        assert_eq!((words.kind, words.title.as_str()), ("busy", SETUP_RUNNING));
        assert!(words.fix.contains("Settings > Updates"), "{}", words.fix);
        fs::remove_file(dir.path().join(SETUP_GUARD)).unwrap();
        drop(ours.enter(work::FILM).unwrap());
        drop(theirs.close(Vec::new).unwrap());
        // An update folder that cannot be read fails closed (here it is a file).
        let odd = dir.path().join("odd");
        fs::write(&odd, b"not a folder").unwrap();
        assert_eq!(Admission::at(&odd).enter(work::FILM).err(), Some(Refused::Unchecked));
    }

    #[test]
    fn install_files_lists_the_app_and_everything_under_bin() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("reelwright.exe"), b"app").unwrap();
        fs::create_dir_all(dir.path().join("bin").join("models")).unwrap();
        fs::write(dir.path().join("bin").join("rw-agent-mcp.exe"), b"mcp").unwrap();
        fs::write(dir.path().join("bin").join("models").join("x.json"), b"{}").unwrap();
        fs::create_dir_all(dir.path().join("components")).unwrap();
        fs::write(dir.path().join("components").join("big.bin"), b"kept").unwrap();
        let mut names: Vec<_> = install_files(dir.path())
            .unwrap()
            .iter()
            .map(|p| p.strip_prefix(dir.path()).unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["bin\\models\\x.json", "bin\\rw-agent-mcp.exe", "reelwright.exe"]);
        // No bin\ at all holds nothing.
        let bare = tempfile::tempdir().unwrap();
        fs::write(bare.path().join("reelwright.exe"), b"app").unwrap();
        assert_eq!(install_files(bare.path()).unwrap().len(), 1);
    }

    /// Codex review of d79eaca (P2): the inventory is complete or refused.
    /// More than the limit, a folder that cannot be listed, or a link under
    /// `bin\` is an explicit incomplete result, never a shorter list.
    #[test]
    fn an_incomplete_inventory_is_an_error_never_a_partial_list() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("reelwright.exe"), b"app").unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir_all(bin.join("deep")).unwrap();
        for i in 0..INVENTORY_LIMIT {
            fs::write(bin.join("deep").join(format!("{i}.bin")), b"").unwrap();
        }
        // The app and 4,096 files under bin: one over the limit.
        let over = install_files(dir.path()).unwrap_err();
        assert!(over.contains("more than 4096 files") && over.contains("Nothing was installed"), "{over}");
        fs::remove_file(bin.join("deep").join("0.bin")).unwrap();
        assert_eq!(install_files(dir.path()).unwrap().len(), INVENTORY_LIMIT);

        // bin\ itself is not a folder.
        let odd = tempfile::tempdir().unwrap();
        fs::write(odd.path().join("bin"), b"not a folder").unwrap();
        assert!(install_files(odd.path()).is_err());

        #[cfg(windows)]
        {
            // A directory link (junction) under bin\ is never followed: the inventory is incomplete.
            let linked = tempfile::tempdir().unwrap();
            fs::create_dir_all(linked.path().join("bin")).unwrap();
            let elsewhere = tempfile::tempdir().unwrap();
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(linked.path().join("bin").join("models"))
                .arg(elsewhere.path())
                .output()
                .unwrap();
            assert!(status.status.success(), "{status:?}");
            assert!(install_files(linked.path()).unwrap_err().contains("bin contains a link"));

            // A folder under bin\ that cannot be listed (its owner denied reading
            // it). An elevated administrator can list it anyway (backup
            // semantics), so this part runs as an ordinary user only, as the
            // updater itself does.
            if crate::update_helper::win::normal_user().is_err() {
                return;
            }
            let locked = tempfile::tempdir().unwrap();
            let private = locked.path().join("bin").join("private");
            fs::create_dir_all(&private).unwrap();
            let user = std::env::var("USERNAME").unwrap();
            let deny = std::process::Command::new("icacls")
                .arg(&private)
                .args(["/deny", &format!("{user}:(RD)")])
                .output()
                .unwrap();
            assert!(deny.status.success(), "{deny:?}");
            let refused = install_files(locked.path());
            let _ = std::process::Command::new("icacls").arg(&private).args(["/remove:d", &user]).output();
            assert!(refused.unwrap_err().contains("could not be listed"));
        }
    }
}
