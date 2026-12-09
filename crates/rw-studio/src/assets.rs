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
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc::{RecvTimeoutError, channel},
    time::Duration,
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

/// What the film engine says it is doing (`rw assets … --steps`, 0.8.1), in words for the dock, and the
/// time limit the engine set itself for that step, if it set one.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Step {
    pub doing: String,
    pub limit_ms: Option<u64>,
}

/// How long the film engine may say nothing (0.8.1). The bin's calls on a film take turns, so an engine
/// that never answers would hold every later drop, Add and Remove on that film. A step the engine
/// announces with a limit gets that limit and `grace` (the engine stops the step itself at its limit and
/// goes on); anything else (hashing a large file, copying it in, writing the index) gets `quiet`. A long
/// read that keeps reporting its steps is never cut off.
#[derive(Clone, Copy, Debug)]
pub struct Watch {
    pub quiet: Duration,
    pub grace: Duration,
}

impl Watch {
    pub const NORMAL: Watch = Watch { quiet: Duration::from_secs(10 * 60), grace: Duration::from_secs(60) };
}

/// A step in words: "listening for speech in shop/arrival.mp4".
fn words(step: Option<&str>, file: Option<&str>) -> String {
    let name = file.map(|f| f.strip_prefix("assets/").unwrap_or(f));
    match (step, name) {
        (Some("speech_setup"), _) => "starting Windows speech recognition".into(),
        (Some("copy"), Some(n)) => format!("copying {n} into the film"),
        (Some("remove"), Some(n)) => format!("checking {n} before removing it"),
        (Some("restore"), Some(n)) => format!("putting back the original of {n}"),
        (Some("poster"), Some(n)) => format!("making a preview picture of {n}"),
        (Some("sound"), Some(n)) => format!("decoding the sound of {n}"),
        (Some("speech"), Some(n)) => format!("listening for speech in {n}"),
        (_, Some(n)) => format!("reading {n}"),
        _ => "reading the film's assets".into(),
    }
}

/// A time in words: "45 s", "11 min", "1 min 30 s".
fn spoken(d: Duration) -> String {
    let s = d.as_secs().max(1);
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

enum Heard {
    /// The engine ended: its status and its last JSON line that was not a step.
    Done { status: ExitStatus, last: Value },
    /// The engine said nothing for `after` while `doing` (on `file`, if it named one), and was stopped.
    Silent { doing: String, after: Duration, file: Option<String> },
}

/// Start the engine and listen to it, line by line, as `Watch` says; `on_step` hears each step.
fn watch(call: &mut Command, w: Watch, on_step: &mut dyn FnMut(&Step)) -> std::io::Result<Heard> {
    let mut child = call.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no engine output"))?;
    let (tx, rx) = channel::<String>();
    std::thread::spawn(move || {
        let (mut reader, mut line) = (BufReader::new(stdout), Vec::new());
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let (mut file, mut doing, mut allowed, mut last) = (None::<String>, words(None, None), w.quiet, Value::Null);
    loop {
        match rx.recv_timeout(allowed) {
            Ok(line) => {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
                if v["event"] != "asset_step" {
                    last = v;
                    continue;
                }
                if let Some(f) = v["file"].as_str() {
                    file = Some(f.to_owned());
                }
                let step = Step { doing: words(v["step"].as_str(), file.as_deref()), limit_ms: v["limit_ms"].as_u64() };
                allowed = step.limit_ms.map_or(w.quiet, |ms| Duration::from_millis(ms).saturating_add(w.grace));
                on_step(&step);
                doing = step.doing;
            }
            Err(RecvTimeoutError::Timeout) => {
                // rw holds the only handle to its job, so ending rw ends FFmpeg and the speech host with it.
                let _ = child.kill();
                let _ = child.wait();
                return Ok(Heard::Silent { doing, after: allowed, file });
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(Heard::Done { status: child.wait()?, last })
}

/// An add the bin asked for, so a stopped add can say what it left: the file it copies in, whether the app staged it
/// first (a drop, copied into the app's inbox on this computer's own drive), and whether a file of its name was in the
/// film's assets folder before it began.
#[derive(Clone, Copy)]
struct Adding<'a> {
    source: &'a Path,
    staged: bool,
    taken: bool,
}

impl<'a> Adding<'a> {
    /// Looked at just before rw starts (timeline-ui's review 3). rw publishes its copy whole, and only under a free
    /// name, so a file of this name there after a stop, and not before, is this add's copy, unless something outside
    /// Reelwright put one there in the meantime.
    fn new(film: &Path, source: &'a Path, staged: bool) -> Self {
        let taken = source.file_name().is_some_and(|n| std::fs::symlink_metadata(film.join("assets").join(n)).is_ok());
        Self { source, staged, taken }
    }
}

/// Run one `rw assets …` call: its index, with poster references, or the engine's message as a card.
fn run(rw: &Path, film: &Path, mut args: Vec<OsString>, what: &str, adding: Option<Adding>, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    args.push(arg("--steps"));
    let mut call = Command::new(rw);
    call.args(args);
    make::hide(&mut call);
    run_watched(&mut call, rw, film, what, adding, Watch::NORMAL, on_step)
}

/// The card for an engine that was stopped, saying what the stop left (timeline-core's review L1, timeline-ui's 2, 3
/// and 9). rw stages an added file's copy in the film's folder and publishes it whole, never over a file already
/// there, so a stopped add put the file in the film's assets folder only if its name was free when the add began and
/// a file of the added file's size is there now; otherwise nothing of it went in.
fn stopped(film: &Path, adding: Option<Adding>, file: Option<&str>, said: String) -> StudioError {
    const TITLE: &str = "The film engine stopped answering";
    if let Some(a) = adding {
        let name = a.source.file_name().map_or_else(|| "The file".into(), |n| n.to_string_lossy().into_owned());
        if a.taken {
            return StudioError::new(
                "assets",
                TITLE,
                format!("{said} A file named {name} was already in the film's assets folder before this add."),
                "Look at the assets folder again. If that's a different file, rename yours and add it again.",
            );
        }
        let size = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len());
        if size(&film.join("assets").join(&name)).is_some_and(|n| Some(n) == size(a.source)) {
            return StudioError::new(
                "assets_added",
                TITLE,
                format!("{said} {name} is in the film's assets folder."),
                format!("Look at the assets folder again to list it. If reading stops at {name} again, move it out of the film's assets folder."),
            );
        }
        // Not copied in. A drop's copy is made from the app's inbox, on this computer's own drive, so its stop points at
        // the drive the film is on; a picked file can itself be on another drive.
        return if a.staged {
            // The bin's line for a drop already says it was not added.
            StudioError::new("assets", TITLE, said, "Try again. If the film is on an external or network drive, check it's connected.")
        } else {
            StudioError::new(
                "assets",
                TITLE,
                format!("{said} {name} was not added."),
                "Try again. If it stops again, copy the file onto this computer's own drive, then add it from there.",
            )
        };
    }
    let fix = if file.is_some() { "Try again. If it stops at the same file again, move that file out of the film's assets folder." } else { "Try again." };
    StudioError::new("assets", TITLE, said, fix)
}

fn run_watched(call: &mut Command, rw: &Path, film: &Path, what: &str, adding: Option<Adding>, w: Watch, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    let heard = watch(call, w, on_step).map_err(|e| {
        StudioError::new("engine", "The film engine could not start", format!("Starting {} failed: {e}.", library::display(rw)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let (status, last) = match heard {
        Heard::Done { status, last } => (status, last),
        Heard::Silent { doing, after, file } => {
            let said = format!("It was {doing} and said nothing more for {}, so Reelwright stopped it.", spoken(after));
            return Err(stopped(film, adding, file.as_deref(), said));
        }
    };
    if status.success() && last["ok"] == true {
        let mut index = with_posters(film, last["index"].clone());
        // The originals deleted or replaced outside the app, which the bin offers to put back.
        index["originals"] = if last["originals"].is_array() { last["originals"].clone() } else { serde_json::json!([]) };
        return Ok(index);
    }
    if status.code() == Some(2) {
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
    // The engine refuses a different file under a name already in the film with "Another asset already uses the
    // filename …" (rw-core's import_file); without this it read as "The film could not be made" and "Make it again".
    if m.contains("already uses the filename") || m.contains("different file") || m.contains("already exists") {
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

// Each call below tells `on_step` what the engine is doing as it goes (`Step`), and stops an engine that
// says nothing for longer than `Watch::NORMAL` allows.

/// Scan the film's `assets` folder (creating it on first use) and return the index.
pub fn index(rw: &Path, ffmpeg: Option<&Path>, film: &Path, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    run(rw, film, index_args(film, ffmpeg)?, "The film's assets could not be read", None, on_step)
}

/// Copy one picked file into the film's assets and return the new index.
pub fn add(rw: &Path, ffmpeg: Option<&Path>, film: &Path, source: &Path, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    run(rw, film, add_args(film, source, ffmpeg)?, "The file could not be added", Some(Adding::new(film, source, false)), on_step)
}

/// Copy one dropped file into the film's assets, by its copy in the app's inbox (`staged_source`), and return the new
/// index.
pub fn add_staged(rw: &Path, ffmpeg: Option<&Path>, film: &Path, source: &Path, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    run(rw, film, add_args(film, source, ffmpeg)?, "The file could not be added", Some(Adding::new(film, source, true)), on_step)
}

/// Put a kept original back in the film's assets (`restore`), or let it go (`forget`).
pub fn original(rw: &Path, ffmpeg: Option<&Path>, film: &Path, action: &str, file: &str, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    let what = if action == "restore" { "The original could not be put back" } else { "The original could not be let go" };
    run(rw, film, original_args(action, film, file, ffmpeg)?, what, None, on_step)
}

/// Take one indexed file out of the film's assets (checked against the id the bin showed).
pub fn remove(rw: &Path, ffmpeg: Option<&Path>, film: &Path, file: &str, expected_id: &str, on_step: &mut dyn FnMut(&Step)) -> Result<Value> {
    run(rw, film, remove_args(film, file, expected_id, ffmpeg)?, "The file could not be removed", None, on_step)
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

    /// The engine's own words, exactly as `rw assets add` sends them for a different file under a name the film already
    /// has (pinned by rw-core's CLI test `a_different_file_under_a_taken_name_is_refused_in_the_engines_words`).
    #[test]
    fn the_engines_clash_refusal_is_the_clash_card() {
        let card = asset_error("The file could not be added", r#"Another asset already uses the filename "notes.txt"."#);
        assert_eq!(card.kind, "assets");
        assert_eq!(card.title, "A different file already has that name");
        assert_eq!(card.detail, "The film keeps one file per name, and both are kept as they were.");
        assert_eq!(card.fix, "Rename your file, then add it again.");
    }

    #[test]
    fn engine_refusals_read_plainly() {
        assert_eq!(asset_error("x", "destination assets/a.jpg exists with different file bytes").title, "A different file already has that name");
        assert_eq!(asset_error("x", "refusing to remove the last copy used by the current composition").title, "The film still uses this file");
    }

    /// What the stand-in film engine is to do, as JSON (see [`stand_in_engine`]).
    const STAND_IN: &str = "RW_ASSETS_TEST_ENGINE";

    /// When this test program starts with RW_ASSETS_TEST_ENGINE set, it is the stand-in film engine
    /// the watch listens to: before the test harness starts, it does what the variable lists, in
    /// order (writes a line as `rw assets … --steps` does, waits, writes a file, writes its own
    /// process id), and exits. Without it, this does nothing. A program of its own is up in
    /// milliseconds; a PowerShell stand-in took longer than these tests' 1 and 2 s quiet limits to
    /// start while the whole lib ran beside it, and was stopped before its first line.
    #[used]
    #[unsafe(link_section = ".CRT$XCU")]
    static STAND_IN_ENGINE: extern "C" fn() = stand_in_engine;
    extern "C" fn stand_in_engine() {
        use std::io::Write;
        let Some(acts) = std::env::var_os(STAND_IN) else { return };
        let Ok(Value::Array(acts)) = serde_json::from_str::<Value>(&acts.to_string_lossy()) else { std::process::exit(2) };
        let mut out = std::io::stdout();
        for act in acts {
            if let Some(line) = act["say"].as_str() {
                let _ = writeln!(out, "{line}");
                let _ = out.flush();
            } else if let Some(ms) = act["wait_ms"].as_u64() {
                std::thread::sleep(Duration::from_millis(ms));
            } else if let Some(file) = act["write"].as_str() {
                let _ = std::fs::write(file, act["text"].as_str().unwrap_or_default());
            } else if let Some(file) = act["pid"].as_str() {
                let _ = std::fs::write(file, std::process::id().to_string());
            }
        }
        std::process::exit(0);
    }

    /// The stand-in film engine, doing `acts`.
    fn engine(acts: &[Value]) -> Command {
        let mut call = Command::new(std::env::current_exe().unwrap());
        call.env(STAND_IN, Value::from(acts.to_vec()).to_string());
        make::hide(&mut call);
        call
    }

    /// The engine writes `json` as one line.
    fn say(json: &str) -> Value {
        serde_json::json!({ "say": json })
    }

    fn wait(ms: u64) -> Value {
        serde_json::json!({ "wait_ms": ms })
    }

    fn reply() -> Value {
        say(r#"{"ok":true,"index":{"version":1,"assets":[]},"originals":[]}"#)
    }

    /// Whether the process with this id is still running (`tasklist` lists it).
    fn running(pid: u32) -> bool {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    #[test]
    fn an_engine_that_goes_quiet_past_its_steps_limit_is_stopped_and_the_card_says_where() {
        let temp = tempfile::tempdir().unwrap();
        let pid = temp.path().join("pid.txt");
        // Writes its own process id, announces a 500 ms step on a clip, then hangs for 30 s.
        let script = [
            serde_json::json!({ "pid": pid }),
            say(r#"{"event":"asset_step","step":"file","file":"assets/shop/arrival.mp4"}"#),
            say(r#"{"event":"asset_step","step":"speech","limit_ms":500}"#),
            wait(30_000),
            reply(),
        ];
        let mut heard = Vec::new();
        let started = std::time::Instant::now();
        let watch = Watch { quiet: Duration::from_secs(60), grace: Duration::from_millis(500) };
        let err = run_watched(&mut engine(&script), Path::new("rw.exe"), temp.path(), "x", None, watch, &mut |s| heard.push(s.clone()))
            .expect_err("a quiet engine is stopped");
        let took = started.elapsed();
        // Timeline-core's review T1: the engine itself is gone the moment the watch gives up on it, not 30 s later.
        let pid: u32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
        assert!(!running(pid), "the engine (process {pid}) is still running after it was stopped");
        assert!(took < Duration::from_secs(5), "stopping it took {took:?}");
        assert_eq!(err.kind, "assets");
        assert_eq!(err.title, "The film engine stopped answering");
        assert_eq!(err.detail, "It was listening for speech in shop/arrival.mp4 and said nothing more for 1 s, so Reelwright stopped it.");
        assert_eq!(
            heard,
            [
                Step { doing: "reading shop/arrival.mp4".into(), limit_ms: None },
                Step { doing: "listening for speech in shop/arrival.mp4".into(), limit_ms: Some(500) },
            ]
        );
    }

    #[test]
    fn a_long_read_that_keeps_reporting_its_steps_is_not_cut_off() {
        let temp = tempfile::tempdir().unwrap();
        // Silent for 6 s, past the 4 s `quiet`, but inside the 8 s limit of the step it announced.
        let script = [
            say(r#"{"event":"asset_step","step":"speech","limit_ms":8000}"#),
            wait(6000),
            say(r#"{"event":"asset_step","step":"file","file":"assets/b.wav"}"#),
            reply(),
        ];
        let mut heard = 0;
        let watch = Watch { quiet: Duration::from_secs(4), grace: Duration::from_secs(1) };
        let index = run_watched(&mut engine(&script), Path::new("rw.exe"), temp.path(), "x", None, watch, &mut |_| heard += 1).expect("the read ends");
        assert_eq!(index["assets"], serde_json::json!([]));
        assert_eq!(index["originals"], serde_json::json!([]));
        assert_eq!(heard, 2);
    }

    #[test]
    fn an_engine_that_says_nothing_at_all_gets_the_quiet_limit() {
        let temp = tempfile::tempdir().unwrap();
        let watch = Watch { quiet: Duration::from_secs(2), grace: Duration::from_secs(60) };
        let started = std::time::Instant::now();
        let err = run_watched(&mut engine(&[wait(30_000)]), Path::new("rw.exe"), temp.path(), "x", None, watch, &mut |_| ())
            .expect_err("a silent engine is stopped");
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        assert_eq!(err.detail, "It was reading the film's assets and said nothing more for 2 s, so Reelwright stopped it.");
        assert_eq!(err.fix, "Try again.", "with no file named there's no file to move");
        assert_eq!(spoken(Duration::from_secs(660)), "11 min");
        assert_eq!(spoken(Duration::from_secs(90)), "1 min 30 s");
    }

    /// Timeline-core's review M1, as the Studio sees it: a hash or copy has no limit of its own, so the watch allows it
    /// `quiet` between lines. Read on a slow disk for longer than that, it is not stopped while it keeps saying how far
    /// it has got (rw-core's progress lines, every GiB or 30 s); the same read, silent, is stopped.
    #[test]
    fn a_hash_slowed_past_the_quiet_limit_is_not_stopped_while_it_says_how_far_it_has_got() {
        let temp = tempfile::tempdir().unwrap();
        let watch = Watch { quiet: Duration::from_secs(2), grace: Duration::from_secs(60) };
        let start = say(r#"{"event":"asset_step","step":"file","file":"assets/long-take.mov"}"#);
        let mut saying = vec![start.clone()];
        for i in 1..=6u64 {
            saying.push(wait(900));
            saying.push(say(&format!(r#"{{"event":"asset_step","step":"file","file":"assets/long-take.mov","done_bytes":{},"bytes":6442450944}}"#, i << 30)));
        }
        saying.push(reply());
        let started = std::time::Instant::now();
        let mut heard = Vec::new();
        let index = run_watched(&mut engine(&saying), Path::new("rw.exe"), temp.path(), "x", None, watch, &mut |s| heard.push(s.clone()))
            .expect("a slow read that says how far it has got is not stopped");
        assert!(started.elapsed() > Duration::from_millis(5400), "the read was not slower than the quiet limit: {:?}", started.elapsed());
        assert_eq!(index["assets"], serde_json::json!([]));
        assert_eq!(heard.len(), 7);
        assert!(heard.iter().all(|s| s.doing == "reading long-take.mov" && s.limit_ms.is_none()), "{heard:?}");

        let silent = [start, wait(5400), reply()];
        let err = run_watched(&mut engine(&silent), Path::new("rw.exe"), temp.path(), "x", None, watch, &mut |_| ())
            .expect_err("the same read, silent, is stopped");
        assert_eq!(err.detail, "It was reading long-take.mov and said nothing more for 2 s, so Reelwright stopped it.");
    }

    /// Timeline-core's review L1 and timeline-ui's 2, 3 and 9: a stopped add's card says what the stop left, and what
    /// to try. rw publishes the copy whole and never over a file already there, so the file is in the film's assets
    /// folder only if its name was free when the add began and a file of the added file's size is there now.
    #[test]
    fn a_stopped_add_says_whether_the_file_reached_the_film() {
        let temp = tempfile::tempdir().unwrap();
        let film = temp.path().join("Film");
        std::fs::create_dir_all(film.join("assets")).unwrap();
        let source = temp.path().join("clip.mov");
        std::fs::write(&source, b"0123456789").unwrap();
        // The stop is 1 s of quiet after the stand-in's first line: that line carries the 1 s as its step's own limit
        // (with no grace), so it counts from the line. Before it, the watch's quiet applies, 60 s, so a stand-in slow to
        // start on a busy PC isn't stopped before it has said what it is doing (it was in 1 of 25 whole-lib runs).
        let watch = Watch { quiet: Duration::from_secs(60), grace: Duration::ZERO };
        // The stand-in engine announces the copy, publishes it if `lands` (as rw does, under the name that was free),
        // then says nothing more.
        let quiet = |lands: bool| {
            let mut acts = vec![say(r#"{"event":"asset_step","step":"copy","file":"assets/clip.mov","limit_ms":1000}"#)];
            if lands {
                acts.push(serde_json::json!({ "write": film.join("assets").join("clip.mov"), "text": "0123456789" }));
            }
            acts.push(wait(30_000));
            acts
        };
        let stop = |staged: bool, lands: bool| {
            let adding = Adding::new(&film, &source, staged);
            run_watched(&mut engine(&quiet(lands)), Path::new("rw.exe"), &film, "x", Some(adding), watch, &mut |_| ()).expect_err("stopped")
        };
        let said = "It was copying clip.mov into the film and said nothing more for 1 s, so Reelwright stopped it.";

        // A picked file not copied in: it may be on a slow or unplugged drive of its own.
        let err = stop(false, false);
        assert_eq!(err.kind, "assets");
        assert_eq!(err.detail, format!("{said} clip.mov was not added."));
        assert_eq!(err.fix, "Try again. If it stops again, copy the file onto this computer's own drive, then add it from there.");
        // A drop not copied in: its copy was made from the app's inbox on this computer's own drive, so the stop is
        // about the drive the film is on. The bin's line already says it was not added.
        let err = stop(true, false);
        assert_eq!(err.kind, "assets");
        assert_eq!(err.detail, said);
        assert_eq!(err.fix, "Try again. If the film is on an external or network drive, check it's connected.");

        // The copy was published before the stop: it's in the film.
        let err = stop(true, true);
        assert_eq!(err.kind, "assets_added");
        assert_eq!(err.detail, format!("{said} clip.mov is in the film's assets folder."));
        assert_eq!(err.fix, "Look at the assets folder again to list it. If reading stops at clip.mov again, move it out of the film's assets folder.");

        // timeline-ui's probe: a different file of that name and size was there before the add. It is not this add's,
        // and rw never copies over it.
        std::fs::write(film.join("assets/clip.mov"), b"9876543210").unwrap();
        let err = stop(true, false);
        assert_eq!(err.kind, "assets");
        assert_eq!(err.detail, format!("{said} A file named clip.mov was already in the film's assets folder before this add."));
        assert_eq!(err.fix, "Look at the assets folder again. If that's a different file, rename yours and add it again.");

        // Not an add, with a file named: that file is the one to move out.
        let read = [say(r#"{"event":"asset_step","step":"file","file":"assets/clip.mov","limit_ms":1000}"#), wait(30_000)];
        let err = run_watched(&mut engine(&read), Path::new("rw.exe"), &film, "x", None, watch, &mut |_| ()).expect_err("stopped");
        assert_eq!(err.fix, "Try again. If it stops at the same file again, move that file out of the film's assets folder.");
        assert_eq!(words(Some("remove"), Some("assets/clip.mov")), "checking clip.mov before removing it");
        assert_eq!(words(Some("restore"), Some("assets/clip.mov")), "putting back the original of clip.mov");
    }
}
