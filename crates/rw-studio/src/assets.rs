//! The film's own assets (0.3, docs/CONTRACT-0.3.md "Asset commands"): the
//! photos, clips, audio, music, logos, fonts and LUTs the user drops into a
//! film, over the film engine's `rw assets index|add|remove PROJECT …
//! [--ffmpeg EXE]`. The writer and the Director read the index themselves;
//! the Studio's asset bin only shows it and adds or removes files.
//!
//! Every command prints one JSON object: `{"ok":true,"index":Index}` or
//! `{"ok":false,"code":"film_error","message":"…"}`. Only the inner index is
//! returned, with a `poster_media` reference added to each row so the bin can
//! show its poster. Values the interface sends are checked here first and
//! passed as `--flag=value`; the film and the source are absolute paths, so
//! neither can read as a flag.
use crate::{Result, StudioError, library, make, media};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn arg(s: impl Into<OsString>) -> OsString {
    s.into()
}
fn flag(name: &str, value: impl AsRef<std::ffi::OsStr>) -> OsString {
    let mut f = OsString::from(format!("--{name}="));
    f.push(value);
    f
}

/// `rw assets index PROJECT [--ffmpeg=EXE]`.
pub fn index_args(film: &Path, ffmpeg: Option<&Path>) -> Result<Vec<OsString>> {
    absolute(film)?;
    let mut a = vec![arg("assets"), arg("index"), arg(film)];
    a.extend(ffmpeg.map(|f| flag("ffmpeg", f)));
    Ok(a)
}

/// `rw assets add PROJECT SOURCE [--ffmpeg=EXE]`: one local file, copied to `assets/<basename>`.
pub fn add_args(film: &Path, source: &Path, ffmpeg: Option<&Path>) -> Result<Vec<OsString>> {
    absolute(film)?;
    absolute(source)?;
    let mut a = vec![arg("assets"), arg("add"), arg(film), arg(source)];
    a.extend(ffmpeg.map(|f| flag("ffmpeg", f)));
    Ok(a)
}

/// `rw assets remove PROJECT --file=assets/… --expected-id=SHA256 [--ffmpeg=EXE]`.
pub fn remove_args(film: &Path, file: &str, expected_id: &str, ffmpeg: Option<&Path>) -> Result<Vec<OsString>> {
    absolute(film)?;
    if !file_ok(file) {
        return Err(StudioError::refused("That is not one of this film's assets."));
    }
    if !id_ok(expected_id) {
        return Err(StudioError::refused("That asset's fingerprint is not one the film engine gave."));
    }
    let mut a = vec![arg("assets"), arg("remove"), arg(film), flag("file", file), flag("expected-id", expected_id)];
    a.extend(ffmpeg.map(|f| flag("ffmpeg", f)));
    Ok(a)
}

/// `rw assets restore|forget PROJECT --file=assets/NAME [--ffmpeg=EXE]`: put a kept original back,
/// or let it go (rw_core::originals). Only a file directly inside `assets/`.
pub fn original_args(action: &str, film: &Path, file: &str, ffmpeg: Option<&Path>) -> Result<Vec<OsString>> {
    absolute(film)?;
    if !matches!(action, "restore" | "forget") || !file_ok(file) || file["assets/".len()..].contains('/') {
        return Err(StudioError::refused("That is not one of this film's originals."));
    }
    let mut a = vec![arg("assets"), arg(action), arg(film), flag("file", file)];
    a.extend(ffmpeg.map(|f| flag("ffmpeg", f)));
    Ok(a)
}

fn absolute(p: &Path) -> Result<()> {
    if p.is_absolute() { Ok(()) } else { Err(StudioError::refused("Reelwright needs the whole path to that file.")) }
}

/// A film-relative asset path as the index prints it: under `assets/`, forward
/// slashes, no `..`, no empty or dot segments, one line.
pub fn file_ok(file: &str) -> bool {
    let Some(rest) = file.strip_prefix("assets/") else { return false };
    !rest.is_empty()
        && file.len() <= 1024
        && !file.contains('\\')
        && !file.chars().any(char::is_control)
        && rest.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// An asset id: lowercase SHA-256 hex.
pub fn id_ok(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A dropped file reaches the host only as its copy in the app's inbox
/// (`attach::stage`); any other path the interface sends is refused.
pub fn staged_source(inbox: &Path, staged: &Path) -> Result<PathBuf> {
    let refuse = || StudioError::refused("Only a file dropped in this window can be added that way. Use Add to pick one.");
    let inbox = inbox.canonicalize().map_err(|_| refuse())?;
    let file = staged.canonicalize().map_err(|_| refuse())?;
    if !file.starts_with(&inbox) || !file.is_file() {
        return Err(refuse());
    }
    Ok(file)
}

/// Run one `rw assets …` call: its index, with poster references, or the engine's message as a card.
fn run(rw: &Path, film: &Path, args: Vec<OsString>, what: &str) -> Result<Value> {
    let mut call = Command::new(rw);
    call.args(args);
    make::hide(&mut call);
    let out = call.stdout(Stdio::piped()).stderr(Stdio::null()).output().map_err(|e| {
        StudioError::new("engine", "The film engine could not start", format!("Starting {} failed: {e}.", library::display(rw)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let last = String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).unwrap_or(Value::Null);
    if out.status.success() && last["ok"] == true {
        let mut index = with_posters(film, last["index"].clone());
        // The originals deleted or replaced outside the app, which the bin offers to put back.
        index["originals"] = if last["originals"].is_array() { last["originals"].clone() } else { serde_json::json!([]) };
        return Ok(index);
    }
    if out.status.code() == Some(2) {
        // A usage error: this film engine does not know `rw assets` yet.
        return Err(StudioError::new("engine", "This film engine has no asset bin yet", "The asset commands arrive with the 0.3 film engine.", "Update Reelwright, then try again."));
    }
    Err(asset_error(what, last["message"].as_str().unwrap_or("the film engine gave no answer")))
}

/// The index with a `poster_media` reference on each row whose poster is in the film's cache.
fn with_posters(film: &Path, mut index: Value) -> Value {
    if let Some(list) = index["assets"].as_array_mut() {
        for a in list {
            let poster = a["poster"].as_str().filter(|p| p.starts_with("asset-cache/") && !p.contains("..") && !p.contains('\\')).map(|p| film.join(p.replace('/', "\\")));
            a["poster_media"] = serde_json::json!(poster.and_then(|p| media::reference(&p)));
        }
    }
    index
}

/// An engine refusal about assets, in plain words.
fn asset_error(what: &str, message: &str) -> StudioError {
    let m = message.to_ascii_lowercase();
    if m.contains("another film operation is using this project") {
        return make::engine_error("busy", message);
    }
    if m.contains("different file") || m.contains("already exists") {
        return StudioError::new("assets", "A different file already has that name", "The film keeps one file per name, and both are kept as they were.", "Rename your file, then add it again.");
    }
    if m.contains("used by the current composition") || m.contains("last copy") {
        return StudioError::new("assets", "The film still uses this file", "A scene shows or plays it, and it is the only copy.", "Ask the Director to take it out of the film first, then remove it.");
    }
    if m.contains("keeps no original") {
        return StudioError::new("assets", "There is no original to put back", "Reelwright no longer keeps that file.", "Look at the bin again.");
    }
    if m.contains("still in the film") {
        return StudioError::new("assets", "That original is still in the film", "Its file in the assets folder is the original.", "Remove it from the bin instead.");
    }
    if m.contains("changed") && m.contains("hash") || m.contains("expected") && m.contains("id") {
        return StudioError::new("assets", "The file changed on disk", "It is not the file the bin showed, so it was left alone.", "Look at the bin again, then remove it if you still want to.");
    }
    make::engine_error("assets", &format!("{what}: {message}"))
}

/// Scan the film's `assets` folder (creating it on first use) and return the index.
pub fn index(rw: &Path, ffmpeg: Option<&Path>, film: &Path) -> Result<Value> {
    run(rw, film, index_args(film, ffmpeg)?, "The film's assets could not be read")
}

/// Copy one file into the film's assets and return the new index.
pub fn add(rw: &Path, ffmpeg: Option<&Path>, film: &Path, source: &Path) -> Result<Value> {
    run(rw, film, add_args(film, source, ffmpeg)?, "The file could not be added")
}

/// Put a kept original back in the film's assets (`restore`), or let it go (`forget`).
pub fn original(rw: &Path, ffmpeg: Option<&Path>, film: &Path, action: &str, file: &str) -> Result<Value> {
    let what = if action == "restore" { "The original could not be put back" } else { "The original could not be let go" };
    run(rw, film, original_args(action, film, file, ffmpeg)?, what)
}

/// Take one indexed file out of the film's assets (checked against the id the bin showed).
pub fn remove(rw: &Path, ffmpeg: Option<&Path>, film: &Path, file: &str, expected_id: &str) -> Result<Value> {
    run(rw, film, remove_args(film, file, expected_id, ffmpeg)?, "The file could not be removed")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn put_back_and_let_go_send_one_original_directly_in_assets() {
        let film = Path::new(r"C:\Films\Film");
        assert_eq!(original_args("restore", film, "assets/take.wav", None).unwrap(), vec![arg("assets"), arg("restore"), arg(film), arg("--file=assets/take.wav")]);
        assert_eq!(original_args("forget", film, "assets/a b.mov", None).unwrap()[3], arg("--file=assets/a b.mov"));
        for bad in ["assets/shop/take.wav", "assets/../script.json", "script.json", "assets/"] {
            assert!(original_args("restore", film, bad, None).is_err(), "{bad}");
        }
        assert!(original_args("remove", film, "assets/take.wav", None).is_err());
    }

    #[test]
    fn index_and_add_send_the_film_the_source_and_ffmpeg() {
        let film = Path::new(r"C:\Films\Film");
        let ff = Path::new(r"C:\RW\ffmpeg.exe");
        assert_eq!(index_args(film, Some(ff)).unwrap(), vec![arg("assets"), arg("index"), arg(film), arg(r"--ffmpeg=C:\RW\ffmpeg.exe")]);
        assert_eq!(index_args(film, None).unwrap(), vec![arg("assets"), arg("index"), arg(film)]);
        let src = Path::new(r"C:\Users\you\Pictures\-shop.jpg");
        assert_eq!(add_args(film, src, Some(ff)).unwrap(), vec![arg("assets"), arg("add"), arg(film), arg(src), arg(r"--ffmpeg=C:\RW\ffmpeg.exe")]);
        // Relative paths could read as flags or resolve somewhere else.
        assert!(add_args(film, Path::new("-x.jpg"), None).is_err());
        assert!(index_args(Path::new("Film"), None).is_err());
    }

    #[test]
    fn remove_sends_one_checked_file_and_its_id() {
        let film = Path::new(r"C:\Films\Film");
        let a = remove_args(film, "assets/shop/arrival.mp4", ID, None).unwrap();
        assert_eq!(a, vec![arg("assets"), arg("remove"), arg(film), arg("--file=assets/shop/arrival.mp4"), arg(format!("--expected-id={ID}"))]);
        for bad in ["assets/../script.json", "script.json", "assets/", "assets//x", r"assets\x.mp4", "assets/./x", "/assets/x", "assets/a\nb"] {
            assert!(remove_args(film, bad, ID, None).is_err(), "{bad}");
        }
        assert!(remove_args(film, "assets/x.mp4", &ID.to_uppercase(), None).is_err());
        assert!(remove_args(film, "assets/x.mp4", "--project=x", None).is_err());
        assert!(remove_args(film, "assets/x.mp4", &ID[..63], None).is_err());
    }

    #[test]
    fn a_dropped_file_must_be_in_the_inbox() {
        let temp = tempfile::tempdir().unwrap();
        let inbox = temp.path().join("inbox");
        std::fs::create_dir_all(inbox.join("1")).unwrap();
        std::fs::write(inbox.join("1").join("clip.mp4"), b"x").unwrap();
        std::fs::write(temp.path().join("elsewhere.mp4"), b"x").unwrap();
        assert!(staged_source(&inbox, &inbox.join("1").join("clip.mp4")).is_ok());
        assert!(staged_source(&inbox, &temp.path().join("elsewhere.mp4")).is_err());
        assert!(staged_source(&inbox, &inbox.join("1").join("..").join("..").join("elsewhere.mp4")).is_err());
        assert!(staged_source(&inbox, &inbox.join("1")).is_err());
        assert!(staged_source(&inbox, &inbox.join("missing.mp4")).is_err());
    }

    #[test]
    fn posters_are_referenced_only_inside_the_cache() {
        let temp = tempfile::tempdir().unwrap();
        let film = temp.path();
        std::fs::create_dir_all(film.join("asset-cache").join(ID)).unwrap();
        std::fs::write(film.join("asset-cache").join(ID).join("poster.jpg"), b"jpg").unwrap();
        let index = serde_json::json!({"version":1,"assets":[
            {"id":ID,"poster":format!("asset-cache/{ID}/poster.jpg")},
            {"id":ID,"poster":"../outside.jpg"},
            {"id":ID,"poster":null}
        ]});
        let out = with_posters(film, index);
        assert_eq!(out["assets"][0]["poster_media"]["bytes"], 3);
        assert!(out["assets"][1]["poster_media"].is_null());
        assert!(out["assets"][2]["poster_media"].is_null());
    }

    #[test]
    fn engine_refusals_read_plainly() {
        assert_eq!(asset_error("x", "destination assets/a.jpg exists with different file bytes").title, "A different file already has that name");
        assert_eq!(asset_error("x", "refusing to remove the last copy used by the current composition").title, "The film still uses this file");
    }
}
