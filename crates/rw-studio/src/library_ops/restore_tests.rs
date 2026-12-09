//! Films deleted through the Library and put back with the Recycle Bin's Restore.
//!
//! Each fixture lives in a scratch folder given the permissions a folder under the user's
//! profile has: inheritable ACEs, marked auto-inherited. %TEMP%'s own ACL is not marked
//! auto-inherited, and a fixture there hid the 0.8.2 bug. Windows recomputes inherited ACEs
//! only on auto-inherited objects, so changing the staging folder's ACL with a film inside left
//! a Temp film alone but stripped a real Library film, and everything in it, of every ACE.
use super::*;
use std::{
    ffi::OsStr,
    fs,
    os::windows::process::CommandExt,
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use studio_library::windows_ops::{is_bin_payload, set_stage_sealed, stage_control};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_READ_ATTRIBUTES};

const NO_WINDOW: u32 = 0x0800_0000;
const TIMELINE: &str = "{\"tracks\":[]}";
/// A batch nobody stops.
static NEVER: AtomicBool = AtomicBool::new(false);

fn system32(exe: &str) -> Result<PathBuf> {
    let system = std::env::var_os("SystemRoot").context("Windows directory missing")?;
    Ok(PathBuf::from(system).join("System32").join(exe))
}

fn icacls(path: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new(system32("icacls.exe")?)
        .arg(path)
        .args(args.iter().map(OsStr::new))
        .creation_flags(NO_WINDOW)
        .output()?;
    ensure!(
        out.status.success(),
        "icacls {args:?} failed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(())
}

/// A scratch folder with a user profile's kind of permissions. On drop, it unlocks anything a
/// failed run left locked, so Temp can be cleaned.
pub(super) struct Scratch(tempfile::TempDir);
impl Scratch {
    pub(super) fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        icacls(
            dir.path(),
            &[
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
                "*S-1-3-4:(OI)(CI)F",
            ],
        )?;
        Ok(Self(dir))
    }
    /// A second drive's root permissions as Windows sets them: Authenticated Users may modify,
    /// and only a folder's owner may change its permissions.
    fn drive() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        icacls(
            dir.path(),
            &[
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
                "*S-1-5-11:(OI)(CI)M",
                "*S-1-5-32-545:(OI)(CI)RX",
            ],
        )?;
        Ok(Self(dir))
    }
    pub(super) fn path(&self) -> &Path {
        self.0.path()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = icacls(self.0.path(), &["/reset", "/T", "/C", "/Q"]);
    }
}

/// The folder's ACL as SDDL, with user SIDs shortened to U (READ_CONTROL is the owner's even
/// when the ACL grants nothing).
pub(super) fn sddl(path: &Path) -> String {
    let out = Command::new(
        system32("WindowsPowerShell/v1.0/powershell.exe").unwrap_or_default(),
    )
    .args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-Acl -LiteralPath $env:RW_TEST_ACL_PATH).Sddl",
    ])
    .env("RW_TEST_ACL_PATH", path)
    .creation_flags(NO_WINDOW)
    .output();
    let Ok(out) = out else {
        return "unknown".into();
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let text = if text.is_empty() {
        format!("unreadable ({})", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or(""))
    } else {
        text
    };
    let mut short = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("S-1-5-21-") {
        short.push_str(&rest[..at]);
        short.push('U');
        rest = rest[at..].trim_start_matches(|c: char| c == '-' || c == 'S' || c.is_ascii_digit());
    }
    short.push_str(rest);
    short
}

/// Drive Explorer's normal Restore verb for this exact, disposable Bin payload. Do not select
/// by filename alone or change any other Bin item.
pub(super) fn shell_restore(bin: &Path) -> Result<()> {
    let command = r#"$ErrorActionPreference='Stop'
$wanted=$env:RW_TEST_BIN_PAYLOAD -replace '^\\\\\?\\',''
$shell=New-Object -ComObject Shell.Application
$bin=$shell.NameSpace(10)
$found=@($bin.Items() | Where-Object { [StringComparer]::OrdinalIgnoreCase.Equals($_.Path,$wanted) })
if($found.Count -ne 1){throw 'expected exactly one matching disposable Bin object'}
$found[0].InvokeVerb('undelete')"#;
    let out = Command::new(system32("WindowsPowerShell/v1.0/powershell.exe")?)
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .env("RW_TEST_BIN_PAYLOAD", bin)
        .creation_flags(NO_WINDOW)
        .output()?;
    ensure!(
        out.status.success(),
        "Shell Restore failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// Where the Shell put the film back: its old place or the recorded staging folder. Checked
/// by path: a film the Shell left with an empty ACL can't be opened by its file ID.
pub(super) fn wait_restored(original: &Path, staged: &Path) -> Result<PathBuf> {
    let start = Instant::now();
    loop {
        for at in [original, staged] {
            if fs::symlink_metadata(at).is_ok() {
                return Ok(at.to_owned());
            }
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "the Shell did not restore the film"
        );
        std::thread::sleep(Duration::from_millis(80));
    }
}

/// A batch delete of these films, nobody stopping it.
fn delete(index: &mut Library, root: &Path, films: &[&Path]) -> Result<Vec<String>> {
    let mut confirmations = Vec::new();
    for path in films {
        let id = windows_mutations::folder_id(path)?;
        let row = index.details(&id)?;
        confirmations.push(RecycleConfirmation {
            selection_id: id,
            path: row.path,
            name: row.name,
        });
    }
    recycle_batch::execute(index, &confirmations, &NEVER, |index, row| {
        apply_row(index, root, row, Edit::Recycle)
    })
    .map_err(|f| anyhow::anyhow!("the batch delete failed: {}", f.error))?;
    Ok(confirmations.into_iter().map(|c| c.selection_id).collect())
}

/// The film's recorded staging folder and the film's path in it.
fn staging(state: &Path, id: &str, original: &Path) -> Result<(PathBuf, PathBuf)> {
    let stage = PathBuf::from(
        recycles(state)?[id]["stage"]
            .as_str()
            .context("no staging folder recorded")?,
    );
    let staged = stage.join(original.file_name().context("film name")?);
    Ok((stage, staged))
}

/// The ACL is inherited from the folder above (not protected, with inherited ACEs).
fn inherited(acl: &str) -> bool {
    acl.contains("ID;") && !acl.contains("D:P")
}

pub(super) fn film(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir.join("edit"))?;
    fs::write(dir.join("film.json"), "{}")?;
    fs::write(dir.join("edit").join("timeline.json"), TIMELINE)?;
    Ok(())
}

/// The folder lists and its nested timeline reads.
pub(super) fn readable(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok()
        && fs::read_to_string(dir.join("edit").join("timeline.json")).is_ok_and(|t| t == TIMELINE)
}

/// The `.rw-recycle-*` folders beside the films.
fn stages(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(".rw-recycle-") {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn recycles(state: &Path) -> Result<serde_json::Value> {
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(state.join("library.json"))?)?;
    Ok(saved["recycles"].clone())
}

fn shown(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

/// (a) The Library as the app makes it, films straight in its folder. A film deleted through
/// the batch and put back with the Recycle Bin's Restore comes back under its own name at the
/// next Refresh (no restart), lists, reads, and shows in the Library. 0.8.2 changed the staging
/// folder's ACL with the film inside, which stripped the film of every ACE: it was unreadable
/// in the Bin, the Shell restored it into the staging folder, and the Library never moved it.
#[test]
fn batch_delete_then_shell_restore_returns_the_film() -> Result<()> {
    let scratch = Scratch::new()?;
    let root = scratch.path().join("films");
    let state = scratch.path().join("state");
    let original = root.join("Reelwright native bin-restore fixture");
    film(&original)?;
    let mut index = Library::open(&root, &state)?;
    index.rebuild()?;
    let before = sddl(&original);
    let id = delete(&mut index, &root, &[&original])?.remove(0);
    let (_, staged) = staging(&state, &id, &original)?;
    let bin = windows_mutations::moved_path(&original, &id)?
        .context("the film is not in the Recycle Bin")?;
    ensure!(!original.exists() && is_bin_payload(&bin));
    let mut problems = Vec::new();
    if !readable(&bin) {
        problems.push(format!("the film can't be opened in the Recycle Bin ({})", sddl(&bin)));
    }
    let left = stages(&root)?;
    if !left.is_empty() {
        problems.push(format!("the delete left {} staging folder(s)", left.len()));
    }

    let stage_left = staged.parent().is_some_and(Path::exists);
    shell_restore(&bin)?;
    let restored = wait_restored(&original, &staged)?;
    let windows = format!(
        "the Shell put the film at {} ({}), with ACL {}",
        shown(&root, &restored),
        if stage_left { "the staging folder was still there" } else { "it recreated the staging folder" },
        sddl(&restored)
    );
    // The app's Refresh: no restart.
    let library = crate::library::scan_index(&root, false, &mut index)?;
    if windows_mutations::folder_id(&original).ok().as_deref() != Some(id.as_str()) {
        problems.push(format!(
            "Refresh left the film at {}",
            windows_mutations::moved_path(&original, &id)?
                .map_or("an unknown place".into(), |p| shown(&root, &p))
        ));
    } else if !readable(&original) {
        problems.push(format!("the film is back but can't be read ({})", sddl(&original)));
    }
    if !library.films.iter().any(|f| f.selection_id == id) {
        problems.push("the film isn't in the Library".into());
    }
    if !library.restore_conflicts.is_empty() {
        problems.push(format!("{} restore notice(s) shown", library.restore_conflicts.len()));
    }
    let left = stages(&root)?;
    if !left.is_empty() {
        problems.push(format!("{} staging folder(s) left after the restore", left.len()));
    }
    if recycles(&state)?.get(&id).is_some() {
        problems.push("the recycle record outlived the restore".into());
    }
    println!("Windows: {windows}. The film's ACL before the delete: {before}.");
    ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}

/// (a2) The same, with the Library opened afresh, as every app command opens it. The delete
/// leaves its Library holding the Library's folder for updates (write sharing on); a fresh
/// Library holds it without write sharing, which refuses the rename back into it (error 32).
/// The installed 0.8.3 failed this way on a film 0.8.2 left: the tests above reuse the
/// deleting Library, so they passed. Covers a 0.8.3 delete and a film 0.8.2 locked.
#[test]
fn a_fresh_library_brings_the_restored_film_back() -> Result<()> {
    for locked in [false, true] {
        let kind = if locked { "locked by 0.8.2" } else { "deleted by this version" };
        let scratch = Scratch::new()?;
        let root = scratch.path().join("films");
        let state = scratch.path().join("state");
        let original = root.join("Reelwright native fresh-Library fixture");
        film(&original)?;
        let mut index = Library::open(&root, &state)?;
        index.rebuild()?;
        let id = windows_mutations::folder_id(&original)?;
        let staged = if locked {
            locked_082(&root, &state, &mut index, &original, false)?
        } else {
            ensure!(delete(&mut index, &root, &[&original])?.remove(0) == id);
            let (_, staged) = staging(&state, &id, &original)?;
            let bin = windows_mutations::moved_path(&original, &id)?
                .context("the film is not in the Recycle Bin")?;
            shell_restore(&bin)?;
            wait_restored(&original, &staged)?
        };
        drop(index);
        // The app's next command: a fresh Library, which recovers as it opens, then a Refresh.
        let mut index = Library::open(&root, &state)?;
        let library = crate::library::scan_index(&root, false, &mut index)?;
        ensure!(
            windows_mutations::folder_id(&original).ok().as_deref() == Some(id.as_str()),
            "{kind}: a fresh Library left the film at {} (recovery.log: {})",
            shown(&root, &staged),
            fs::read_to_string(state.join("recovery.log")).unwrap_or_default().trim_end()
        );
        ensure!(readable(&original), "{kind}: the film is back but can't be read ({})", sddl(&original));
        ensure!(library.films.iter().any(|f| f.selection_id == id), "{kind}: the film isn't in the Library");
        ensure!(library.restore_conflicts.is_empty(), "{kind}: a restore notice is shown");
        ensure!(stages(&root)?.is_empty(), "{kind}: the staging folder was left behind");
        ensure!(recycles(&state)?.get(&id).is_none(), "{kind}: the recycle record outlived the restore");
        println!("{kind}: a fresh Library brought the film back, readable");
    }
    Ok(())
}

/// What 0.8.x left on disk, made the way it happened: a real batch delete, a private staging
/// folder at the recorded path (0.8.x kept it, with an ACL that offers nothing to inherit), and
/// the Shell's Restore into it, which re-inherits the film, and everything in it, from that
/// folder: an empty ACL. `recreated`: the film then sits in a plain folder at that path instead,
/// as after 0.8.3 removed the empty staging folder, had Windows not re-inherited on Restore.
pub(super) fn locked_082(root: &Path, state: &Path, index: &mut Library, original: &Path, recreated: bool) -> Result<PathBuf> {
    let name = original.file_name().context("film name")?;
    let id = delete(index, root, &[original])?.remove(0);
    let bin = windows_mutations::moved_path(original, &id)?.context("the film is not in the Recycle Bin")?;
    let (stage, staged) = staging(state, &id, original)?;
    if !stage.exists() {
        // 0.8.3 removed it after the delete: put back the 0.8.x one, and its identity in the record.
        fs::create_dir(&stage)?;
        let control = stage_control(&stage)?;
        set_stage_sealed(&control, false)?;
        let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(state.join("library.json"))?)?;
        saved["recycles"][&id]["stage_id"] = windows_mutations::id_for_handle(&control)?.into();
        fs::write(state.join("library.json"), serde_json::to_vec_pretty(&saved)?)?;
    }
    shell_restore(&bin)?;
    wait_restored(original, &staged)?;
    if recreated {
        let private = root.join(".rw-recycle-0.8.2-private");
        fs::rename(&stage, &private)?;
        fs::create_dir(&stage)?;
        // A locked folder refuses SYNCHRONIZE, which fs::rename asks for.
        let film = studio_library::windows_ops::entry(&private.join(name), DELETE.0 | FILE_READ_ATTRIBUTES.0, 3)?;
        windows_mutations::rename_dir(&film, &staged)?;
        drop(film);
        fs::remove_dir(&private)?;
    }
    ensure!(
        fs::symlink_metadata(&staged).is_ok() && !readable(&staged),
        "the fixture isn't locked the way 0.8.2 left it: {}",
        sddl(&staged)
    );
    Ok(staged)
}

/// (b) A film 0.8.x deleted and Windows restored into its staging folder, unreadable, comes back
/// under its own name at the next Refresh and reads, inside too. Covers the private 0.8.x
/// staging folder, where Windows re-inherited the film from that folder on Restore; a plain
/// folder the Shell recreated, where the film kept its empty ACL; and the private folder while
/// another folder has the film's name, where it is unlocked in place, with a notice, and comes
/// back at the Refresh after the name is free.
#[test]
fn a_film_locked_by_082_comes_back_readable() -> Result<()> {
    for (kind, recreated, taken) in [
        ("private 0.8.x", false, false),
        ("recreated", true, false),
        ("private 0.8.x, name taken", false, true),
    ] {
        let scratch = Scratch::new()?;
        let root = scratch.path().join("films");
        let state = scratch.path().join("state");
        let original = root.join("Locked by 0.8.2");
        film(&original)?;
        let mut index = Library::open(&root, &state)?;
        index.rebuild()?;
        let id = windows_mutations::folder_id(&original)?;
        let staged = locked_082(&root, &state, &mut index, &original, recreated)?;
        if taken {
            fs::create_dir(&original)?;
            fs::write(original.join("keep.txt"), "another folder")?;
            let library = crate::library::scan_index(&root, false, &mut index)?;
            ensure!(
                readable(&staged),
                "{kind}: the film kept beside its old name is still locked ({})",
                sddl(&staged)
            );
            ensure!(
                library.restore_conflicts.len() == 1
                    && library.restore_conflicts[0].selection_id == id
                    && library.restore_conflicts[0].reason == "original_name_occupied",
                "{kind}: no notice says where the film is"
            );
            ensure!(fs::read_to_string(original.join("keep.txt"))? == "another folder");
            ensure!(recycles(&state)?.get(&id).is_some());
            fs::rename(&original, root.join("Renamed by the user"))?;
        }
        let library = crate::library::scan_index(&root, false, &mut index)?;
        ensure!(
            windows_mutations::folder_id(&original).ok().as_deref() == Some(id.as_str()),
            "{kind}: Refresh left the film locked at {} ({})",
            shown(&root, &staged),
            sddl(&staged)
        );
        ensure!(
            readable(&original),
            "{kind}: the film is back but can't be read ({})",
            sddl(&original.join("edit"))
        );
        ensure!(library.films.iter().any(|f| f.selection_id == id));
        ensure!(library.restore_conflicts.is_empty());
        ensure!(stages(&root)?.is_empty(), "{kind}: the staging folder was left behind");
        ensure!(recycles(&state)?.get(&id).is_none());
        println!(
            "{kind} staging: locked film back and readable, ACL {}",
            sddl(&original.join("edit").join("timeline.json"))
        );
    }
    Ok(())
}

/// (c) Recovery touches only a film it can prove is the deleted one. A staging folder of ours
/// that holds something else, a recorded staging path now holding a different folder under the
/// film's name, and a `.rw-recycle-*` folder the journal never made: each keeps its contents
/// and its ACL, and the records wait for their films.
#[test]
fn staging_folders_holding_other_things_are_left_alone() -> Result<()> {
    let scratch = Scratch::new()?;
    let root = scratch.path().join("films");
    let state = scratch.path().join("state");
    let away = scratch.path().join("standing in for the Recycle Bin");
    fs::create_dir(&away)?;
    let first = root.join("First");
    let second = root.join("Second");
    film(&first)?;
    film(&second)?;
    let mut index = Library::open(&root, &state)?;
    index.rebuild()?;
    let mut staged = Vec::new();
    for original in [&first, &second] {
        let id = windows_mutations::folder_id(original)?;
        let stage = tempfile::Builder::new()
            .prefix(".rw-recycle-")
            .tempdir_in(&root)?
            .keep();
        let control = stage_control(&stage)?;
        let stage_id = windows_mutations::id_for_handle(&control)?;
        set_stage_sealed(&control, false)?;
        index.plan_recycle(&id, original, &stage, &stage_id)?;
        let name = original.file_name().unwrap();
        fs::rename(original, stage.join(name))?;
        fs::rename(stage.join(name), away.join(name))?;
        index.mark_recycled(&id)?;
        staged.push((id, stage, control));
    }
    // Ours, holding something that isn't a film.
    fs::write(staged[0].1.join("notes.txt"), "not ours")?;
    // The second staging folder went; a different folder now sits at its path, under the film's name.
    let (_, stage2, control2) = staged.pop().unwrap();
    drop(control2);
    fs::remove_dir(&stage2)?;
    fs::create_dir_all(stage2.join("Second"))?;
    fs::write(stage2.join("Second").join("keep.txt"), "a different folder")?;
    // A staging-looking folder the journal never made.
    let foreign = root.join(".rw-recycle-foreign");
    fs::create_dir_all(foreign.join("Third"))?;
    fs::write(foreign.join("Third").join("keep.txt"), "someone else's")?;
    let (id1, stage1, control1) = staged.pop().unwrap();
    drop(control1);
    let watched = [
        stage1.clone(),
        stage1.join("notes.txt"),
        stage2.clone(),
        stage2.join("Second"),
        stage2.join("Second").join("keep.txt"),
        foreign.clone(),
        foreign.join("Third"),
    ];
    let before: Vec<String> = watched.iter().map(|p| sddl(p)).collect();
    let library = crate::library::scan_index(&root, false, &mut index)?;
    let after: Vec<String> = watched.iter().map(|p| sddl(p)).collect();
    ensure!(before == after, "an ACL changed: {before:?} became {after:?}");
    ensure!(fs::read_to_string(stage1.join("notes.txt"))? == "not ours");
    ensure!(fs::read_to_string(stage2.join("Second").join("keep.txt"))? == "a different folder");
    ensure!(fs::read_to_string(foreign.join("Third").join("keep.txt"))? == "someone else's");
    ensure!(library.restore_conflicts.is_empty() && library.films.is_empty());
    let kept = recycles(&state)?;
    ensure!(
        kept.get(&id1).is_some() && kept.as_object().is_some_and(|m| m.len() == 2),
        "a record was dropped before its film came back"
    );
    println!("Left alone: a staging folder holding a note, a different folder under a film's name, and a folder the journal never made; ACLs unchanged, both records kept.");
    Ok(())
}

/// (e) A delete that doesn't finish leaves the films it didn't send readable: films never moved
/// (Keep it pressed mid-batch), and a film staged and sealed whose Shell step failed, which the
/// next Refresh puts back. Each lists, reads, and keeps an ACL inherited from the Library.
#[test]
fn a_delete_that_does_not_finish_leaves_readable_films() -> Result<()> {
    let scratch = Scratch::new()?;
    let root = scratch.path().join("films");
    let state = scratch.path().join("state");
    let names = ["First", "Second", "Third", "Fourth", "Fifth"];
    let paths: Vec<PathBuf> = names.iter().map(|n| root.join(n)).collect();
    for path in &paths {
        film(path)?;
    }
    let mut index = Library::open(&root, &state)?;
    index.rebuild()?;
    let mut confirmations = Vec::new();
    for path in &paths[..4] {
        let id = windows_mutations::folder_id(path)?;
        let row = index.details(&id)?;
        confirmations.push(RecycleConfirmation { selection_id: id, path: row.path, name: row.name });
    }
    // Keep it, pressed while the first film is on its way to the Recycle Bin.
    let stop = AtomicBool::new(false);
    let failure = recycle_batch::execute(&mut index, &confirmations, &stop, |index, row| {
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        apply_row(index, &root, row, Edit::Recycle)
    })
    .err()
    .context("the batch moved every film though it was stopped")?;
    ensure!(failure.completed == vec![confirmations[0].selection_id.clone()]);
    // The fifth film: staged and sealed exactly as a delete does, then the Shell step fails and
    // the stage is unsealed, as recycle_confirmed does on that failure.
    let fifth = &paths[4];
    let id = windows_mutations::folder_id(fifth)?;
    let stage = tempfile::Builder::new().prefix(".rw-recycle-").tempdir_in(&root)?.keep();
    let control = stage_control(&stage)?;
    set_stage_sealed(&control, false)?;
    index.plan_recycle(&id, fifth, &stage, &windows_mutations::id_for_handle(&control)?)?;
    let held = windows_mutations::directory(fifth, DELETE.0 | FILE_READ_ATTRIBUTES.0, 3)?;
    windows_mutations::rename_dir(&held, &stage.join("Fifth"))?;
    drop(held);
    set_stage_sealed(&control, true)?;
    let sealed = sddl(&stage.join("Fifth").join("edit"));
    set_stage_sealed(&control, false)?;
    drop(control);
    let library = crate::library::scan_index(&root, false, &mut index)?;
    let mut problems = Vec::new();
    for (path, name) in paths.iter().zip(names).skip(1) {
        let acl = sddl(&path.join("edit").join("timeline.json"));
        if !readable(path) || !inherited(&acl) {
            problems.push(format!("{name} can't be read or lost its inherited ACL ({acl})"));
        }
        let id = windows_mutations::folder_id(path).ok();
        if !library.films.iter().any(|f| Some(&f.selection_id) == id.as_ref()) {
            problems.push(format!("{name} isn't in the Library"));
        }
    }
    println!("Stopped batch: Second, Third and Fourth stay; Fifth, staged and sealed (nested ACL while sealed: {sealed}), came back at Refresh.");
    ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}

/// (f) A film the user can open and change, but whose permissions they can't change: on a second
/// drive with Windows' own permissions, a film another account or an elevated tool made. It comes
/// back, from a delete that never moved it and from the Recycle Bin's Restore, shows in the
/// Library (an added folder too), and can be deleted again. Its permissions stay as they are, as
/// in 0.8.2. An OWNER RIGHTS entry on the film stands in for the other account: it takes the
/// owner's right to change permissions.
#[test]
fn a_film_whose_permissions_cant_be_changed_still_comes_back() -> Result<()> {
    let mut problems = Vec::new();
    for case in ["never moved", "restored", "added folder, restored"] {
        let scratch = Scratch::drive()?;
        let root = scratch.path().join("films");
        let state = scratch.path().join("state");
        fs::create_dir(&root)?;
        let added = case.starts_with("added");
        let original = if added {
            scratch.path().join("elsewhere").join("Their film")
        } else {
            root.join("Their film")
        };
        film(&original)?;
        icacls(&original, &["/grant", "*S-1-3-4:(OI)(CI)M"])?;
        let mut index = Library::open(&root, &state)?;
        if added {
            index.add_folder(&original)?;
        }
        index.rebuild()?;
        let id = windows_mutations::folder_id(&original)?;
        if case == "never moved" {
            // What a delete leaves when its move into staging fails (a file in the film open
            // in another program).
            let stage = tempfile::Builder::new().prefix(".rw-recycle-").tempdir_in(&root)?.keep();
            let control = stage_control(&stage)?;
            set_stage_sealed(&control, false)?;
            index.plan_recycle(&id, &original, &stage, &windows_mutations::id_for_handle(&control)?)?;
        } else {
            delete(&mut index, &root, &[&original])?;
            let (_, staged) = staging(&state, &id, &original)?;
            let bin = windows_mutations::moved_path(&original, &id)?
                .context("the film is not in the Recycle Bin")?;
            shell_restore(&bin)?;
            wait_restored(&original, &staged)?;
        }
        let library = crate::library::scan_index(&root, false, &mut index)?;
        if windows_mutations::folder_id(&original).ok().as_deref() != Some(id.as_str())
            || !readable(&original)
        {
            problems.push(format!("{case}: the film isn't back, readable"));
        }
        if !library.films.iter().any(|f| f.selection_id == id) {
            problems.push(format!("{case}: the film isn't in the Library"));
        }
        if recycles(&state)?.get(&id).is_some() {
            problems.push(format!("{case}: the recycle record outlived the film's return"));
        }
        match delete(&mut index, &root, &[&original]) {
            // Put it back, so nothing is left in the Recycle Bin.
            Ok(_) => {
                let (_, staged) = staging(&state, &id, &original)?;
                let bin = windows_mutations::moved_path(&original, &id)?
                    .context("the film is not in the Recycle Bin")?;
                shell_restore(&bin)?;
                wait_restored(&original, &staged)?;
                crate::library::scan_index(&root, false, &mut index)?;
            }
            Err(e) => problems.push(format!("{case}: it can't be deleted again ({e:#})")),
        }
    }
    ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}
