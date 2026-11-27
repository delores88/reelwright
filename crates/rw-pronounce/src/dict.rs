//! The brand kit's pronunciation dictionary (`pronunciation.json`) and the script-stage rewrite.
//!
//! File format (version 1):
//! ```json
//! {"version": 1, "entries": [
//!   {"written": "SQL", "spoken": "Ess Cue Ell", "reference_clip": "pronunciation/clips/9f2c....m4a",
//!    "chosen_clip": "pronunciation/clips/41ab....wav", "added": "2026-11-24"}]}
//! ```
//! Rules:
//! * One entry per written form, compared ignoring case and spacing: adding "sql" replaces "SQL".
//! * A written form must start and end with a letter or digit (inner punctuation such as "AT&T"
//!   or "A-B" is fine); ".NET" and "#AI" are refused, because matching is by whole word.
//! * Clips are content-addressed: `pronunciation/clips/<sha256 prefix>.<real extension>`,
//!   written once and never overwritten, so one entry can never change another's clip. They are
//!   kept in their own format (an m4a stays an m4a); the reader converts on use.
//! * Updates are serialized by an operating-system lock on `<dictionary>.lock`, held for the whole
//!   load-change-save, and published with an atomic rename after the clips are staged; a failure
//!   leaves the previous dictionary and every earlier clip intact. The lock file is never removed:
//!   Windows releases the lock when its holder closes the file or exits, so a crash leaves nothing
//!   stale and no writer can take a lock that is still held.
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub written: String,
    pub spoken: String,
    pub reference_clip: Option<String>,
    pub chosen_clip: Option<String>,
    #[serde(default)]
    pub added: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Dictionary {
    pub version: u32,
    pub entries: Vec<Entry>,
}

impl Dictionary {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Dictionary { version: 1, entries: vec![] });
        }
        let d: Dictionary = serde_json::from_str(&std::fs::read_to_string(path)?).with_context(|| format!("parsing {}", path.display()))?;
        if d.version != 1 {
            return Err(anyhow!("{} has dictionary version {}, this build reads version 1", path.display(), d.version));
        }
        Ok(d)
    }

    /// Publish atomically: write a private temporary file beside the dictionary, then rename it over.
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".pronunciation-{}.tmp", crate::audio::unique_tag()));
        let r = std::fs::write(&tmp, serde_json::to_string_pretty(self)?).and_then(|_| std::fs::rename(&tmp, path));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r.with_context(|| format!("saving {}", path.display()))
    }

    /// Load, change and save under a lock, so two updates never overwrite each other.
    ///
    /// The lock is an exclusive operating-system lock (`LockFileEx` on Windows) on
    /// `<dictionary>.lock`, held from before the load until after the atomic publication. Another
    /// update waits up to 30 seconds for it. An earlier version took the lock by creating that
    /// file and removed one older than two minutes even while its writer was still working; the
    /// file's age no longer matters.
    pub fn update<R>(path: &Path, f: impl FnOnce(&mut Dictionary) -> Result<R>) -> Result<R> {
        Self::update_waiting(path, std::time::Duration::from_secs(30), f)
    }

    fn update_waiting<R>(path: &Path, wait: std::time::Duration, f: impl FnOnce(&mut Dictionary) -> Result<R>) -> Result<R> {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let lock_path = PathBuf::from(format!("{}.lock", path.display()));
        // Opened (never truncated or removed) by every writer; only the lock on it matters.
        let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path).with_context(|| format!("opening {}", lock_path.display()))?;
        let started = std::time::Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => std::thread::sleep(std::time::Duration::from_millis(25)),
                Err(std::fs::TryLockError::WouldBlock) => return Err(anyhow!("{} is locked by another update", path.display())),
                Err(std::fs::TryLockError::Error(e)) => return Err(e).with_context(|| format!("locking {}", lock_path.display())),
            }
        }
        // Closing the file releases the lock too; unlocking first makes the order explicit.
        struct Unlock(std::fs::File);
        impl Drop for Unlock {
            fn drop(&mut self) {
                let _ = self.0.unlock();
            }
        }
        let _held = Unlock(lock);
        let mut d = Dictionary::load(path)?;
        let r = f(&mut d)?;
        d.save(path)?;
        Ok(r)
    }

    /// Add or replace the entry for `written` (same form ignoring case and spacing). Each clip is
    /// copied to its content-addressed name first, then the entry is changed in memory; call
    /// [`Dictionary::update`] around this so the change is locked and published atomically.
    pub fn add(&mut self, dict_path: &Path, written: &str, spoken: &str, reference: Option<&Path>, chosen: Option<&Path>, today: &str) -> Result<()> {
        let written = written.split_whitespace().collect::<Vec<_>>().join(" ");
        let spoken = spoken.trim();
        if spoken.is_empty() {
            return Err(anyhow!("the spoken form must not be empty"));
        }
        let (first, last) = (written.chars().next(), written.chars().next_back());
        if !first.is_some_and(char::is_alphanumeric) || !last.is_some_and(char::is_alphanumeric) {
            return Err(anyhow!("the written form {written:?} must start and end with a letter or digit (matching is by whole word)"));
        }
        let base = dict_path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let reference_clip = reference.map(|p| stage_clip(base, p)).transpose()?;
        let chosen_clip = chosen.map(|p| stage_clip(base, p)).transpose()?;
        let e = Entry { written, spoken: spoken.into(), reference_clip, chosen_clip, added: today.into() };
        match self.entries.iter_mut().find(|x| same_form(&x.written, &e.written)) {
            Some(x) => *x = e,
            None => self.entries.push(e),
        }
        Ok(())
    }

    /// Remove the entry for `written` (ignoring case and spacing); returns whether there was one.
    pub fn remove(&mut self, written: &str) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| !same_form(&e.written, written));
        self.entries.len() != n
    }
}

fn same_form(a: &str, b: &str) -> bool {
    let k = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    k(a) == k(b)
}

/// Copy a clip to `<base>/pronunciation/clips/<sha256 prefix>.<ext>` unless that exact file is
/// already there, through a temporary file and a rename. Returns the path relative to `base`.
fn stage_clip(base: &Path, src: &Path) -> Result<String> {
    let bytes = std::fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    if bytes.is_empty() {
        return Err(anyhow!("{} is empty", src.display()));
    }
    let ext = src.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !["wav", "m4a", "mp3", "aac", "flac", "ogg", "mp4"].contains(&ext.as_str()) {
        return Err(anyhow!("{} is not a supported audio file (wav, m4a, mp3, aac, flac, ogg)", src.display()));
    }
    let hash: String = Sha256::digest(&bytes).iter().take(16).map(|b| format!("{b:02x}")).collect();
    let rel = format!("pronunciation/clips/{hash}.{ext}");
    let dst = base.join(&rel);
    if std::fs::read(&dst).is_ok_and(|old| old == bytes) {
        return Ok(rel);
    }
    std::fs::create_dir_all(dst.parent().unwrap())?;
    let tmp = dst.with_extension(format!("{ext}.{}.tmp", crate::audio::unique_tag()));
    let r = std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &dst));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.with_context(|| format!("storing {}", dst.display()))?;
    Ok(rel)
}

/// One replacement made by [`apply`]: the captions keep `written`, the voice gets `spoken`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Span {
    /// The original words as they appeared in the script (e.g. "SQL's").
    pub original: String,
    /// What was put in their place.
    pub spoken: String,
    /// Byte range of the replacement in the returned text.
    pub start: usize,
    pub end: usize,
}

pub struct Applied {
    pub text: String,
    pub spans: Vec<Span>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Entries whose written form has capitals beyond the first letter (SQL, iPhone) must match
/// exactly; plain words (Worcestershire, Cat) match any capitalization.
fn case_sensitive(written: &str) -> bool {
    written.chars().skip(1).any(char::is_uppercase)
}

/// Try to match `written` at the start of `rest`; returns matched length in bytes.
fn match_at(rest: &str, written: &str) -> Option<usize> {
    let sens = case_sensitive(written);
    let mut r = rest.char_indices().peekable();
    let mut end = 0;
    let mut w = written.chars().peekable();
    while let Some(wc) = w.next() {
        if wc.is_whitespace() {
            let mut any = false;
            while let Some(&(i, c)) = r.peek() {
                if c.is_whitespace() {
                    any = true;
                    end = i + c.len_utf8();
                    r.next();
                } else {
                    break;
                }
            }
            if !any {
                return None;
            }
            while w.peek().is_some_and(|c| c.is_whitespace()) {
                w.next();
            }
        } else {
            let (i, c) = r.next()?;
            let same = if sens { c == wc } else { c.to_lowercase().eq(wc.to_lowercase()) };
            if !same {
                return None;
            }
            end = i + c.len_utf8();
        }
    }
    Some(end)
}

fn adapt_case(matched: &str, spoken: &str, sensitive: bool) -> String {
    if sensitive {
        return spoken.to_string();
    }
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        spoken.to_uppercase()
    } else if letters.iter().all(|c| c.is_lowercase()) {
        spoken.to_lowercase()
    } else {
        spoken.to_string()
    }
}

/// Rewrite narration for the voice (each span's `original` and byte range include the ending kept with the word): every whole-word match of a dictionary written form becomes
/// its spoken spelling. Never inside another word ("SQLX" and "PreSQL" are untouched); "SQL's",
/// "SQL’s" and the plural "SQLs" keep their ending. The longest written form wins at a position.
pub fn apply(text: &str, dict: &Dictionary) -> Applied {
    let mut entries: Vec<&Entry> = dict.entries.iter().filter(|e| !e.written.trim().is_empty()).collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.written.chars().count()));
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut prev: Option<char> = None;
    let mut i = 0;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        let at_start = prev.is_none_or(|p| !is_word(p));
        let hit = if at_start && is_word(c) {
            entries.iter().find_map(|e| {
                let len = match_at(&text[i..], e.written.trim())?;
                let after = &text[i + len..];
                let mut it = after.chars();
                // Ending kept with the word: 's or ’s (possessive), s (plural). Anything else
                // word-like after the match means it is inside a longer word.
                let suffix = match it.next() {
                    None => 0,
                    Some(n) if !is_word(n) && !matches!(n, '\'' | '\u{2019}') => 0,
                    Some(q @ ('\'' | '\u{2019}')) => match it.next() {
                        Some(t @ ('s' | 'S')) if it.next().is_none_or(|n| !is_word(n)) => q.len_utf8() + t.len_utf8(),
                        _ => 0,
                    },
                    Some(t @ ('s' | 'S')) if it.next().is_none_or(|n| !is_word(n)) => t.len_utf8(),
                    _ => return None,
                };
                let total = len + suffix;
                Some((*e, len, total))
            })
        } else {
            None
        };
        if let Some((e, len, total)) = hit {
            let matched = &text[i..i + len];
            let mut s = adapt_case(matched, &e.spoken, case_sensitive(e.written.trim()));
            s.push_str(&text[i + len..i + total]);
            let start = out.len();
            out.push_str(&s);
            spans.push(Span { original: text[i..i + total].to_string(), spoken: s, start, end: out.len() });
            prev = text[..i + total].chars().next_back();
            i += total;
        } else {
            out.push(c);
            prev = Some(c);
            i += c.len_utf8();
        }
    }
    Applied { text: out, spans }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn scratch(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rw-dict-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))
    }
    fn entry(written: &str) -> Entry {
        Entry { written: written.into(), spoken: format!("{written} spoken"), reference_clip: None, chosen_clip: None, added: "2026-11-25".into() }
    }

    /// The overlap the review found: a writer is still inside its update when its lock file is
    /// older than two minutes. The old lock let a second writer remove that file and run at the
    /// same time, and the first writer's save then overwrote the second's entry. Now the second
    /// writer waits for the operating-system lock, whatever the file's age, and both entries stay.
    #[test]
    fn an_old_lock_file_never_admits_a_second_writer() {
        let dir = scratch("overlap");
        let path = dir.join("pronunciation.json");
        let (inside_tx, inside_rx) = std::sync::mpsc::channel();
        let first = {
            let path = path.clone();
            std::thread::spawn(move || {
                Dictionary::update(&path, |d| {
                    inside_tx.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(600));
                    d.entries.push(entry("SQL"));
                    Ok(Instant::now())
                })
                .unwrap()
            })
        };
        inside_rx.recv().unwrap();
        // The lock file looks ten minutes old while its writer is still working.
        let lock_path = PathBuf::from(format!("{}.lock", path.display()));
        std::fs::File::options().write(true).open(&lock_path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(600)).unwrap();
        let second_entered = Dictionary::update(&path, |d| {
            d.entries.push(entry("Worcestershire"));
            Ok(Instant::now())
        })
        .unwrap();
        let first_done = first.join().unwrap();
        assert!(second_entered >= first_done, "the second writer entered only after the first had finished");
        let d = Dictionary::load(&path).unwrap();
        let written: Vec<_> = d.entries.iter().map(|e| e.written.as_str()).collect();
        assert_eq!(written, ["SQL", "Worcestershire"], "neither update was lost");
        assert!(lock_path.exists(), "the lock file stays; only the lock on it is released");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Many writers at once, each adding its own entry: every entry is published.
    #[test]
    fn concurrent_updates_keep_every_entry() {
        let dir = scratch("many");
        let path = dir.join("pronunciation.json");
        let writers: Vec<_> = (0..12)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || Dictionary::update(&path, |d| Ok(d.entries.push(entry(&format!("Word{i}"))))).unwrap())
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        assert_eq!(Dictionary::load(&path).unwrap().entries.len(), 12);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A lock that stays held is reported after the wait, and a failed update leaves the
    /// previous dictionary as it was and releases the lock.
    #[test]
    fn a_held_lock_times_out_and_a_failed_update_changes_nothing() {
        let dir = scratch("held");
        let path = dir.join("pronunciation.json");
        Dictionary::update(&path, |d| Ok(d.entries.push(entry("SQL")))).unwrap();
        let lock_path = PathBuf::from(format!("{}.lock", path.display()));
        let holder = std::fs::OpenOptions::new().write(true).open(&lock_path).unwrap();
        holder.lock().unwrap();
        let err = Dictionary::update_waiting(&path, Duration::from_millis(200), |_| Ok(())).unwrap_err();
        assert!(err.to_string().contains("locked by another update"));
        drop(holder);
        assert!(
            Dictionary::update(&path, |d| -> Result<()> {
                d.entries.clear();
                Err(anyhow!("the change failed"))
            })
            .is_err()
        );
        assert_eq!(Dictionary::load(&path).unwrap().entries.len(), 1, "the previous dictionary is intact");
        Dictionary::update(&path, |d| Ok(d.entries.push(entry("Cat")))).unwrap();
        assert_eq!(Dictionary::load(&path).unwrap().entries.len(), 2, "and the lock was released");
        let _ = std::fs::remove_dir_all(dir);
    }
}
