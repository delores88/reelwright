//! Putting a file the app writes (the edit, a clip's Finish file) in place of the old one in one
//! step (0.9.0):
//!
//! - A file another program holds open so that it can't be replaced (the film's chat reading it,
//!   a virus scanner: Windows says access denied or a sharing violation) is tried again for about
//!   a second, and then said as that, not as a folder Reelwright couldn't use.
//! - Long paths work. tempfile's persist hands Windows the paths as they are, which stops at 260
//!   characters ("it is not there any more"); here both go as `\\?\` paths, which don't.
//! - Before every try, the caller's check that the file is still what it read runs again: a write
//!   that lands during the retries (a chat holding the file open, then writing it) is never
//!   replaced; the caller gets its own "written meanwhile" answer.
//! - A read-only file isn't tried again, and is said as read-only.
//!
//! The callers keep their SEEN lock through the retries, so a dock save or a look can't land
//! between a check and the replace it guards; another timeline or Finish call waits at most
//! `HELD_FOR` (about a second) for a file that stays held. A look that tries a held put-back again
//! (the watcher's, twice a second) tries once, so it never keeps the lock that long.
use crate::StudioError;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

/// How long a file another program holds open is tried again.
pub const HELD_FOR: Duration = Duration::from_millis(1000);

/// Whether the error says another program has the file open (or it can't be replaced for now).
pub fn held(e: &std::io::Error) -> bool {
    if is_read_only(e) {
        return false;
    }
    // 32: a sharing violation; 33: a lock violation.
    e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33))
}

/// A new, empty file in `dir`, for bytes that will replace a file there.
pub fn temp_in(dir: &Path) -> std::io::Result<NamedTempFile> {
    NamedTempFile::new_in(long(dir))
}

/// Why a file wasn't put in place.
#[derive(Debug)]
pub enum Fail {
    /// `still` said the file isn't what the caller read any more: nothing was replaced.
    Changed,
    Io(std::io::Error),
}

/// Put `tmp` (written and synced, in the same folder) in place of `to` while `still()` says `to`
/// is what the caller read, trying again for about a second while another program holds it open.
pub fn persist(tmp: NamedTempFile, to: &Path, still: impl Fn() -> bool) -> Result<(), Fail> {
    persist_within(tmp, to, HELD_FOR, still)
}

pub(crate) fn persist_within(mut tmp: NamedTempFile, to: &Path, held_for: Duration, still: impl Fn() -> bool) -> Result<(), Fail> {
    let to = long(to);
    let started = Instant::now();
    loop {
        if !still() {
            return Err(Fail::Changed);
        }
        match tmp.persist(&to) {
            Ok(_) => return Ok(()),
            Err(_) if read_only(&to) => return Err(Fail::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, ReadOnly))),
            Err(e) if held(&e.error) && started.elapsed() < held_for => {
                tmp = e.file;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(Fail::Io(e.error)),
        }
    }
}

fn is_read_only(e: &std::io::Error) -> bool {
    e.get_ref().is_some_and(|x| x.is::<ReadOnly>())
}

fn read_only(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.permissions().readonly())
}

/// The file to replace is read-only: no program has to let go of it.
#[derive(Debug)]
struct ReadOnly;
impl std::fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the file is read-only")
    }
}
impl std::error::Error for ReadOnly {}

/// The error for a file that couldn't be put in place: `what` the app was doing, `file` as the
/// user knows it.
pub fn error(what: &str, file: &str, e: &std::io::Error) -> StudioError {
    if is_read_only(e) {
        return StudioError::new(
            "read_only",
            "The file is read-only",
            format!("{what}: {file} is marked read-only, so Reelwright can't change it."),
            "In Explorer, right-click the file, choose Properties, clear Read-only, then try again.",
        );
    }
    if held(e) {
        return StudioError::new(
            "held",
            "Another program has the file open",
            format!("{what}: another program has {file} open, so Reelwright couldn't replace it. It tried again for a second."),
            "Reelwright tries again on its own. If this stays, close the program that has the file open.",
        );
    }
    StudioError::io(what, e)
}

/// The error for a file that is already known to be held (it was tried for a second before) and
/// still is: said at once, with nothing tried again.
pub fn still_held(what: &str, file: &str) -> StudioError {
    StudioError::new(
        "held",
        "Another program still has the file open",
        format!("{what}: another program still has {file} open, so this change wasn't saved."),
        "Close the program that has the file open, then make the change again.",
    )
}

/// `p` as Windows takes a path of any length: absolute, with `\\?\` before it (`\\?\UNC\` for a
/// share). Elsewhere, `p`.
#[cfg(windows)]
pub fn long(p: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let Ok(abs) = std::path::absolute(p) else {
        return p.to_path_buf();
    };
    let w: Vec<u16> = abs.as_os_str().encode_wide().collect();
    let starts = |s: &str| w.starts_with(&s.encode_utf16().collect::<Vec<u16>>());
    if starts(r"\\?\") || starts(r"\\.\") {
        return abs;
    }
    let out: Vec<u16> = if starts(r"\\") { r"\\?\UNC\".encode_utf16().chain(w[2..].iter().copied()).collect() } else { r"\\?\".encode_utf16().chain(w).collect() };
    PathBuf::from(OsString::from_wide(&out))
}

#[cfg(not(windows))]
pub fn long(p: &Path) -> PathBuf {
    p.to_path_buf()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Seek, Write};

    /// For a test: hold `file` open the way a reader that doesn't let it be replaced does, until
    /// the returned handle drops.
    #[cfg(windows)]
    pub fn hold(file: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        // Read and write sharing, but not delete: replacing the file is refused while it's open.
        std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(long(file)).expect("the file opens")
    }

    /// For a test: the chat as Python's `open(p, "r+")` or a .NET writer: it holds `file` (no
    /// delete sharing), writes `bytes` through that handle after `after`, then lets go.
    #[cfg(windows)]
    pub fn write_while_holding(file: &Path, bytes: Vec<u8>, after: Duration) -> std::thread::JoinHandle<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().read(true).write(true).share_mode(0x1 | 0x2).open(long(file)).expect("the file opens");
        std::thread::spawn(move || {
            std::thread::sleep(after);
            f.set_len(0).unwrap();
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.write_all(&bytes).unwrap();
            f.sync_all().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        })
    }

    fn temp_with(dir: &Path, bytes: &[u8]) -> NamedTempFile {
        let mut tmp = temp_in(dir).unwrap();
        tmp.write_all(bytes).unwrap();
        tmp
    }

    #[cfg(windows)]
    #[test]
    fn long_paths_are_written_whole_and_put_in_place() {
        let d = tempfile::tempdir().unwrap();
        let mut dir = d.path().to_path_buf();
        while dir.as_os_str().len() < 300 {
            dir.push("a-folder-with-a-long-name-for-a-long-path");
        }
        std::fs::create_dir_all(long(&dir)).unwrap();
        let to = dir.join("settings.json");
        persist(temp_with(&dir, b"{}"), &to, || true).expect("a path past 260 characters is written");
        assert_eq!(std::fs::read(long(&to)).unwrap(), b"{}");
        assert!(long(Path::new(r"\\nas\share\x")).starts_with(r"\\?\UNC\nas\share"));
        assert_eq!(long(&long(&to)), long(&to));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_open_a_moment_is_replaced_once_it_is_let_go_and_one_held_on_is_said_plainly() {
        let d = tempfile::tempdir().unwrap();
        let to = d.path().join("x.json");
        std::fs::write(&to, b"old").unwrap();
        let held_open = hold(&to);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held_open);
        });
        persist(temp_with(d.path(), b"new"), &to, || true).expect("replaced once the other program let go");
        release.join().unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        let _held_open = hold(&to);
        let started = Instant::now();
        let Err(Fail::Io(e)) = persist_within(temp_with(d.path(), b"newer"), &to, Duration::from_millis(200), || true) else { panic!("still held") };
        assert!(started.elapsed() >= Duration::from_millis(200), "not tried again");
        let said = error("Saving the clip's settings", "edit/finish/x.json", &e);
        assert_eq!((said.kind, said.title.as_str()), ("held", "Another program has the file open"));
        assert!(!said.title.contains("folder") && said.detail.contains("edit/finish/x.json"), "{said:?}");
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
    }

    /// 0.9.0 review M1: a chat holds the file (no delete sharing), writes it 300 ms into the
    /// retries, and lets go. Its write must stay: the caller's check runs before every try.
    #[cfg(windows)]
    #[test]
    fn a_write_that_lands_during_the_retries_is_never_replaced() {
        let d = tempfile::tempdir().unwrap();
        let to = d.path().join("x.json");
        std::fs::write(&to, b"read").unwrap();
        let chat = write_while_holding(&to, b"the chat's".to_vec(), Duration::from_millis(300));
        let r = persist(temp_with(d.path(), b"the app's"), &to, || std::fs::read(long(&to)).is_ok_and(|b| b == b"read"));
        chat.join().unwrap();
        assert!(matches!(r, Err(Fail::Changed)), "{r:?}");
        assert_eq!(std::fs::read(&to).unwrap(), b"the chat's", "the chat's write was replaced");
    }

    /// A read-only file isn't tried again for a second, and is said as read-only.
    #[test]
    fn a_read_only_file_is_said_as_that_at_once() {
        let d = tempfile::tempdir().unwrap();
        let to = d.path().join("x.json");
        std::fs::write(&to, b"old").unwrap();
        let mut p = std::fs::metadata(&to).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&to, p.clone()).unwrap();
        let started = Instant::now();
        let r = persist(temp_with(d.path(), b"new"), &to, || true);
        let took = started.elapsed();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        std::fs::set_permissions(&to, p).unwrap();
        let Err(Fail::Io(e)) = r else { panic!("a read-only file was replaced: {r:?}") };
        assert!(took < Duration::from_millis(500), "tried again for {took:?}");
        let said = error("Saving the edit", "edit/timeline.json", &e);
        assert_eq!(said.kind, "read_only", "{said:?}");
        assert!(said.detail.contains("read-only") && said.fix.contains("Read-only"), "{said:?}");
    }
}
