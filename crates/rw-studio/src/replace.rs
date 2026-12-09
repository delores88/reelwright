//! Putting a file the app writes (the edit, a clip's Finish file) in place of the old one in one
//! step (0.9.0):
//!
//! - A file another program holds open so that it can't be replaced (the film's chat reading it,
//!   a virus scanner: Windows says access denied or a sharing violation) is tried again for about
//!   a second, and then said as that, not as a folder Reelwright couldn't use.
//! - Long paths work. tempfile's persist hands Windows the paths as they are, which stops at 260
//!   characters ("it is not there any more"); here both go as `\\?\` paths, which don't.
use crate::StudioError;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

/// How long a file another program holds open is tried again.
pub const HELD_FOR: Duration = Duration::from_millis(1000);

/// Whether the error says another program has the file open (or it can't be replaced for now).
pub fn held(e: &std::io::Error) -> bool {
    // 32: a sharing violation; 33: a lock violation.
    e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33))
}

/// A new, empty file in `dir`, for bytes that will replace a file there.
pub fn temp_in(dir: &Path) -> std::io::Result<NamedTempFile> {
    NamedTempFile::new_in(long(dir))
}

/// Put `tmp` (written and synced, in the same folder) in place of `to`, trying again for about a
/// second while another program holds `to` open.
pub fn persist(tmp: NamedTempFile, to: &Path) -> std::io::Result<()> {
    persist_within(tmp, to, HELD_FOR)
}

pub(crate) fn persist_within(mut tmp: NamedTempFile, to: &Path, held_for: Duration) -> std::io::Result<()> {
    let to = long(to);
    let started = Instant::now();
    loop {
        match tmp.persist(&to) {
            Ok(_) => return Ok(()),
            Err(e) if held(&e.error) && started.elapsed() < held_for => {
                tmp = e.file;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.error),
        }
    }
}

/// The error for a file that couldn't be put in place: `what` the app was doing, `file` as the
/// user knows it.
pub fn error(what: &str, file: &str, e: &std::io::Error) -> StudioError {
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

    /// For a test: hold `file` open the way a reader that doesn't let it be replaced does, until
    /// the returned handle drops.
    #[cfg(windows)]
    pub fn hold(file: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        // Read and write sharing, but not delete: replacing the file is refused while it's open.
        std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2).open(long(file)).expect("the file opens")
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
        let mut tmp = temp_in(&dir).unwrap();
        std::io::Write::write_all(&mut tmp, b"{}").unwrap();
        persist(tmp, &to).expect("a path past 260 characters is written");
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
        let mut tmp = temp_in(d.path()).unwrap();
        std::io::Write::write_all(&mut tmp, b"new").unwrap();
        persist(tmp, &to).expect("replaced once the other program let go");
        release.join().unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        let _held_open = hold(&to);
        let mut tmp = temp_in(d.path()).unwrap();
        std::io::Write::write_all(&mut tmp, b"newer").unwrap();
        let started = Instant::now();
        let e = persist_within(tmp, &to, Duration::from_millis(200)).expect_err("still held");
        assert!(started.elapsed() >= Duration::from_millis(200), "not tried again");
        let said = error("Saving the clip's settings", "edit/finish/x.json", &e);
        assert_eq!((said.kind, said.title.as_str()), ("held", "Another program has the file open"));
        assert!(!said.title.contains("folder") && said.detail.contains("edit/finish/x.json"), "{said:?}");
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
    }
}
