//! Files the user attaches in the composer, on their way to a session.
//!
//! A file picked with the Windows picker is sent by its path. A file dropped
//! on the window or pasted reaches the interface as bytes without a path, so
//! it is first written to the app's own inbox
//! (`%LOCALAPPDATA%\DeloresStudio\Reelwright\inbox\<unique>\<name>`), and that
//! copy is sent. rw-agents then imports every file into the film's own
//! attachment store, so the inbox copy is only needed until the send.

use crate::{Result, StudioError, library};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The file types rw-agents accepts (crates/rw-agents/src/attachments.rs).
pub const SUPPORTED: [&str; 28] = [
    "svg", "png", "jpg", "jpeg", "webp", "gif", "pdf", "txt", "srt", "vtt", "md", "csv", "json", "wav", "mp3", "m4a", "flac", "ogg", "aac", "mp4", "mov", "webm", "mkv", "avi", "docx", "xlsx", "pptx", "rtf",
];
/// One stage takes up to 256 MiB in all (rw-agents); a dropped or pasted file is held to this.
pub const MAX_STAGED: u64 = 256 * 1024 * 1024;
/// rw-agents keeps an SVG as opaque bytes and takes one of at most 4 MiB.
pub const MAX_SVG: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct Staged {
    pub path: String,
    pub name: String,
    pub bytes: u64,
    /// The writer and the Director can read this kind of file.
    pub supported: bool,
    /// What the session gets, when it is not simply the file (an SVG), or why it cannot be sent.
    pub note: Option<String>,
}

fn is_svg(name: &str) -> bool {
    Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// Whether a file of this name and size can go to a session, and what to say on its chip.
fn judge(name: &str, bytes: u64) -> (bool, Option<String>) {
    if is_svg(name) {
        if bytes > MAX_SVG {
            return (false, Some("SVG files over 4 MB cannot be sent".into()));
        }
        // rw-agents passes the SVG by name, type and ID; the session reads its source, never a drawing of it.
        return (true, Some("The session reads its code; attach a PNG too if it should see the drawing".into()));
    }
    (supported(name), None)
}

pub fn supported(name: &str) -> bool {
    Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| SUPPORTED.contains(&e.to_ascii_lowercase().as_str()) || e.eq_ignore_ascii_case("odt"))
}

/// A picked file as the composer shows it.
pub fn describe(path: &Path) -> Result<Staged> {
    let meta = fs::metadata(path).map_err(|e| StudioError::io("Reading the attached file", &e))?;
    if !meta.is_file() {
        return Err(StudioError::refused("Attach a file, not a folder."));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (supported, note) = judge(&name, meta.len());
    Ok(Staged { path: library::display(path), supported, note, name, bytes: meta.len() })
}

static N: AtomicU32 = AtomicU32::new(0);

/// A file's own name as rw-agents takes it for an attachment (crates/rw-agents/src/attachments.rs):
/// up to 255 bytes, not starting with a dot, no separators or control characters. It is kept
/// exactly as picked (leading spaces too), and must also be a name Windows can write in the inbox.
pub fn attachment_name(name: &str) -> Result<String> {
    let bad = |why: &str| StudioError::refused(format!("\"{name}\" cannot be attached: {why}."));
    if name.is_empty() || name.trim().is_empty() {
        return Err(bad("the file has no name"));
    }
    if name.len() > 255 {
        return Err(bad("its name is longer than 255 bytes"));
    }
    if name.starts_with('.') {
        return Err(bad("its name starts with a dot"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(bad("Windows cannot keep a name that ends with a dot or a space"));
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')) {
        return Err(bad("its name has one of < > : \" / \\ | ? *"));
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if device {
        return Err(bad("Windows keeps that name for a device"));
    }
    Ok(name.to_owned())
}

/// Write a dropped or pasted file into the inbox and return its path.
pub fn stage(inbox: &Path, name: &str, bytes: &[u8]) -> Result<Staged> {
    let name = attachment_name(name)?;
    if bytes.len() as u64 > MAX_STAGED {
        return Err(StudioError::new("refused", "That file is too large to send", "A session takes up to 256 MB of files at a time.", "Attach a shorter clip or a smaller file."));
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = inbox.join(format!("{stamp}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).map_err(|e| StudioError::io("Making the attachment inbox", &e))?;
    let path = dir.join(&name);
    fs::write(&path, bytes).map_err(|e| StudioError::io("Saving the attached file", &e))?;
    let (supported, note) = judge(&name, bytes.len() as u64);
    Ok(Staged { path: library::display(&path), supported, note, name, bytes: bytes.len() as u64 })
}

/// A file a Director message carried, as the engine kept it (rw-agents
/// `attachments::Attachment`): its content ID (the SHA-256 of its bytes), the
/// name the user saw, its copy under the film's `attachments` folder and its size.
#[derive(Debug, Clone, Deserialize)]
pub struct Kept {
    pub id: String,
    pub name: String,
    pub path: String,
    pub bytes: u64,
}

/// A message sent again (a usage-limit card's Try again or other provider):
/// each file it carried, read from the copy the engine kept in the film's
/// folder (never from where the user first picked it), is checked against its
/// content ID and size and written to the inbox under its own name, so the
/// session receives exactly the bytes and the name of the first send. A copy
/// that is gone or no longer matches is refused in plain words, and nothing
/// is staged.
pub fn restage(film: &Path, inbox: &Path, kept: &[Kept]) -> Result<Vec<Staged>> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut out = Vec::new();
    let mut made = Vec::new();
    let result = (|| -> Result<()> {
        for k in kept {
            // The name of the first send, unchanged (the attachment contract, not a folder name's).
            let name = attachment_name(&k.name)?;
            let gone = || {
                StudioError::new(
                    "refused",
                    "A file this message carried is gone",
                    format!("{name} is no longer kept with this film, or it changed, so the message cannot be sent again exactly as it was."),
                    "Write the message again and attach the file again.",
                )
            };
            // The engine's own reference: attachments/<content id>.<extension>, nothing else.
            let id_ok = k.id.len() == 64 && k.id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            let leaf = k.path.strip_prefix("attachments/").or_else(|| k.path.strip_prefix("attachments\\")).unwrap_or("");
            let leaf_ok = leaf.split_once('.').is_some_and(|(stem, ext)| stem == k.id && !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()));
            if !id_ok || !leaf_ok {
                return Err(gone());
            }
            let source = film.join("attachments").join(leaf);
            let mut input = fs::File::open(&source).map_err(|_| gone())?;
            if input.metadata().map(|m| m.len()).ok() != Some(k.bytes) {
                return Err(gone());
            }
            let dir = inbox.join(format!("{stamp}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&dir).map_err(|e| StudioError::io("Making the attachment inbox", &e))?;
            made.push(dir.clone());
            let path = dir.join(&name);
            let mut output = fs::File::create(&path).map_err(|e| StudioError::io("Saving the attached file", &e))?;
            let mut hash = Sha256::new();
            let mut buffer = vec![0u8; 64 * 1024];
            let mut bytes = 0u64;
            loop {
                let n = input.read(&mut buffer).map_err(|e| StudioError::io("Reading the kept file", &e))?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
                output.write_all(&buffer[..n]).map_err(|e| StudioError::io("Saving the attached file", &e))?;
                bytes += n as u64;
            }
            output.sync_all().map_err(|e| StudioError::io("Saving the attached file", &e))?;
            if bytes != k.bytes || format!("{:x}", hash.finalize()) != k.id {
                return Err(gone());
            }
            let (supported, note) = judge(&name, bytes);
            out.push(Staged { path: library::display(&path), name, bytes, supported, note });
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(out),
        Err(e) => {
            for dir in made {
                let _ = fs::remove_dir_all(dir);
            }
            Err(e)
        }
    }
}

/// The inbox under the app's local data folder.
pub fn inbox() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("DeloresStudio").join("Reelwright").join("inbox"))
}

/// Remove inbox folders older than a week (their files were imported by the session or never sent).
pub fn tidy(inbox: &Path) {
    let Ok(rd) = fs::read_dir(inbox) else { return };
    let week = Duration::from_secs(7 * 24 * 3600);
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > week);
        if old && e.path().is_dir() {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_files_keep_their_names() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let inbox = std::env::temp_dir().join(format!("rw-inbox-{}-{nanos}", std::process::id()));
        let a = stage(&inbox, "store note.txt", b"Harbor Hardware").unwrap();
        let b = stage(&inbox, "store note.txt", b"again").unwrap();
        assert_ne!(a.path, b.path, "each file gets its own folder");
        assert!(a.path.ends_with("store note.txt") && a.supported && a.bytes == 15);
        assert!(stage(&inbox, "..\\x.txt", b"x").is_err());
        assert!(supported("logo.svg") && supported("Logo.PNG") && !supported("tool.exe"));
        let svg = stage(&inbox, "logo.SVG", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        assert!(svg.supported && svg.note.as_deref().is_some_and(|n| n.contains("PNG")));
        let big = judge("big.svg", MAX_SVG + 1);
        assert!(!big.0 && big.1.as_deref().is_some_and(|n| n.contains("4 MB")), "rw-agents refuses an SVG over 4 MiB");
        assert_eq!(judge("note.txt", 10), (true, None));
        assert_eq!(describe(Path::new(&a.path)).unwrap().name, "store note.txt");
        let _ = fs::remove_dir_all(inbox);
    }

    /// 0.3.1 review: a message sent again carries the bytes and the name of its first
    /// send, read from the engine's kept copy; a changed or missing copy is refused.
    #[test]
    fn restaged_files_are_the_kept_bytes_under_their_own_names() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rw-restage-{}-{nanos}", std::process::id()));
        let (film, inbox) = (root.join("film"), root.join("inbox"));
        fs::create_dir_all(film.join("attachments")).unwrap();
        let body = b"a,1
b,2
";
        let id = format!("{:x}", Sha256::digest(body));
        fs::write(film.join("attachments").join(format!("{id}.csv")), body).unwrap();
        let kept = Kept { id: id.clone(), name: "figures-a.csv".into(), path: format!("attachments/{id}.csv"), bytes: body.len() as u64 };
        let staged = restage(&film, &inbox, std::slice::from_ref(&kept)).unwrap();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].path.ends_with("figures-a.csv") && staged[0].supported && staged[0].bytes == body.len() as u64);
        assert_eq!(fs::read(&staged[0].path).unwrap(), body, "the kept bytes, not the picked file");
        // The kept copy changed: refused, and nothing is left staged.
        fs::write(film.join("attachments").join(format!("{id}.csv")), b"a,9
b,2
").unwrap();
        let before = fs::read_dir(&inbox).unwrap().count();
        let e = restage(&film, &inbox, std::slice::from_ref(&kept)).unwrap_err();
        assert!(e.title.contains("gone") && e.detail.contains("figures-a.csv"), "{e:?}");
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), before);
        // The kept copy is gone: refused in plain words.
        fs::remove_file(film.join("attachments").join(format!("{id}.csv"))).unwrap();
        assert!(restage(&film, &inbox, std::slice::from_ref(&kept)).unwrap_err().fix.contains("attach the file again"));
        // Only the engine's own reference is read: no other folder, no other name.
        for path in ["../note.csv".to_string(), format!("attachments/../{id}.csv"), format!("attachments/x{id}.csv")] {
            assert!(restage(&film, &inbox, &[Kept { path, ..kept.clone() }]).is_err());
        }
        // 0.3.1 round 3: the first send's name within the attachment contract (up to 255 bytes,
        // leading spaces kept), not a folder name's 120 characters.
        fs::write(film.join("attachments").join(format!("{id}.csv")), body).unwrap();
        for name in [format!("{}.csv", "q".repeat(117)), format!("{}.csv", "r".repeat(251)), "  spaced figures.csv".to_owned()] {
            let staged = restage(&film, &inbox, &[Kept { name: name.clone(), ..kept.clone() }]).unwrap();
            assert_eq!(staged[0].name, name);
            assert!(staged[0].path.ends_with(&name) && fs::read(&staged[0].path).unwrap() == body);
        }
        for name in [format!("{}.csv", "s".repeat(252)), ".hidden.csv".to_owned(), "a:b.csv".to_owned(), "CON.csv".to_owned(), "trailing.csv ".to_owned()] {
            assert!(restage(&film, &inbox, &[Kept { name, ..kept.clone() }]).is_err());
        }
        assert_eq!(stage(&inbox, &format!("{}.txt", "t".repeat(121)), b"x").unwrap().name.len(), 125, "a dropped file keeps the same contract");
        let _ = fs::remove_dir_all(root);
    }
}
