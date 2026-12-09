//! Files the film's chat made from an original when no setting could do what was asked, and what
//! it did: `<file>.made.json` beside the new file (docs/SETTINGS.md, "Never baked into a file").
//! The Edit inspector names the original, and "Use the original" puts the clip back on it.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

/// Added to the made file's own name: `assets/interview-clean.wav.made.json`.
pub const SIDECAR: &str = ".made.json";
/// A record is a line or two; anything bigger isn't one.
const MOST_BYTES: u64 = 64 * 1024;
/// What the inspector shows of `what`, at most.
const MOST_CHARS: usize = 300;

/// The original a file was made from (film-relative) and what the chat did to it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Made {
    pub from: String,
    pub what: String,
}

/// A path inside the film: relative, with no `..`.
fn in_film(path: &str) -> bool {
    let p = Path::new(path);
    !path.trim().is_empty() && !path.chars().any(char::is_control) && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// What the chat recorded about `source`, a file in the film, when its record names an original
/// that is another file in the film; None for a file with no record, or one that can't be used.
pub fn made(film: &Path, source: &str) -> Option<Made> {
    if !in_film(source) {
        return None;
    }
    let record = film.join(format!("{source}{SIDECAR}"));
    let meta = std::fs::symlink_metadata(&record).ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES {
        return None;
    }
    let m: Made = serde_json::from_slice(&std::fs::read(&record).ok()?).ok()?;
    let from = m.from.trim().replace('\\', "/");
    let what: String = m.what.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MOST_CHARS).collect();
    let same = Path::new(&from) == Path::new(&source.replace('\\', "/"));
    if same || !in_film(&from) || !std::fs::symlink_metadata(film.join(&from)).is_ok_and(|m| m.is_file()) {
        return None;
    }
    Some(Made { from, what })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("assets")).unwrap();
        std::fs::write(d.path().join("assets/interview.mov"), b"original").unwrap();
        std::fs::write(d.path().join("assets/interview-clean.wav"), b"made").unwrap();
        d
    }
    fn record(film: &Path, file: &str, json: &str) {
        std::fs::write(film.join(format!("{file}{SIDECAR}")), json).unwrap();
    }

    #[test]
    fn a_made_files_record_names_its_original_and_what_was_done() {
        let d = film();
        let f = d.path();
        assert_eq!(made(f, "assets/interview-clean.wav"), None, "no record");
        record(f, "assets/interview-clean.wav", r#"{ "from": "assets\\interview.mov", "what": "Removed the hum at 50 Hz\nwith a notch filter" }"#);
        assert_eq!(made(f, "assets/interview-clean.wav"), Some(Made { from: "assets/interview.mov".into(), what: "Removed the hum at 50 Hz with a notch filter".into() }));
        // The record is read for a file in the film only.
        assert_eq!(made(f, "../assets/interview-clean.wav"), None);
        assert_eq!(made(f, &f.join("assets/interview-clean.wav").to_string_lossy()), None);
        let long = "x".repeat(900);
        record(f, "assets/interview-clean.wav", &format!(r#"{{ "from": "assets/interview.mov", "what": "{long}" }}"#));
        assert_eq!(made(f, "assets/interview-clean.wav").unwrap().what.chars().count(), MOST_CHARS);
    }

    #[test]
    fn a_record_whose_original_cant_be_used_is_not_offered() {
        let d = film();
        let f = d.path();
        for from in ["assets/gone.mov", "../outside.mov", "C:/elsewhere/interview.mov", "/elsewhere/interview.mov", "assets", "assets/interview-clean.wav", ""] {
            record(f, "assets/interview-clean.wav", &serde_json::json!({ "from": from, "what": "x" }).to_string());
            assert_eq!(made(f, "assets/interview-clean.wav"), None, "{from}");
        }
        record(f, "assets/interview-clean.wav", "not a record");
        assert_eq!(made(f, "assets/interview-clean.wav"), None);
        record(f, "assets/interview-clean.wav", &format!(r#"{{ "from": "assets/interview.mov", "what": "{}" }}"#, "x".repeat(70_000)));
        assert_eq!(made(f, "assets/interview-clean.wav"), None, "too big to be a record");
    }
}
