//! Films, scene renders and poster frames as the player and the Library read
//! them: only media files inside the Library, by byte range.
//!
//! The app serves these through its own `rwmedia` protocol (app/src-tauri);
//! the checks live here so the harness and tests run the same code. The
//! interim player is a WebView2 `<video>` (TODO(native-player)); it asks for
//! byte ranges. Every answer is capped at [`CHUNK`], so no request reads a
//! whole large file into memory, and a HEAD answer reads nothing.
//!
//! A request is checked on the open file: the file is opened once, its final
//! path (after every link) must be inside the Library and name a media kind,
//! and the bytes sent come from that same handle.
//!
//! **Poster frames** come from the film's first scene render (or the
//! finished film), via FFmpeg, and are cached in the film's `.reelwright`
//! folder; a newer render makes a new poster. The scene id comes from
//! script.json and is checked before it names a file; the render and the
//! cache folder are held open (`pin`) while FFmpeg runs, and the cache folder
//! may not be a link or junction.

use crate::{Result, StudioError, library, make, pin, script};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

/// The most one answer carries.
pub const CHUNK: u64 = 4 * 1024 * 1024;

pub fn mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        _ => return None,
    })
}

fn not_playable() -> StudioError {
    StudioError::refused("Only films, renders, posters and clips inside the Library can be played here.")
}

/// A media file opened for a request and checked on its handle.
pub struct Opened {
    pub file: fs::File,
    /// The file's final path, after every link.
    pub path: PathBuf,
    pub mime: &'static str,
    pub len: u64,
}

/// Open a media file the interface asked for, and check the opened file: a
/// regular file of a known media kind whose final path is inside the Library
/// root. The caller reads from `file`, the object that was checked.
pub fn open(root: &Path, path: &Path) -> Result<Opened> {
    let root = fs::canonicalize(root).map_err(|e| StudioError::io("Opening the Library folder", &e))?;
    let joined = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    // Shared like any reader, so the engine can still replace a render while it plays;
    // what is read comes from this handle either way.
    let file = fs::File::open(&joined).map_err(|_| StudioError::refused("That file is not in the Library any more."))?;
    let real = pin::final_path(&file).map_err(|_| not_playable())?;
    let meta = file.metadata().map_err(|e| StudioError::io("Opening the film", &e))?;
    let mime = mime(&real).filter(|_| real.starts_with(&root) && meta.is_file()).ok_or_else(not_playable)?;
    Ok(Opened { file, path: real, mime, len: meta.len() })
}

/// A media file the interface asked for, checked as [`open`] checks it, by
/// its final path (for handing to another program).
pub fn media_file(root: &Path, path: &Path) -> Result<PathBuf> {
    open(root, path).map(|o| o.path)
}

/// What a `Range` header asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// No `Range` header: the whole file.
    Whole,
    /// One satisfiable byte range, inclusive.
    Bytes(u64, u64),
    /// A `Range` header that is malformed, asks for several ranges, or asks
    /// for bytes the file does not have: answered with 416.
    Unsatisfiable,
}

/// The origins the app's own page is served from: Tauri's on Windows (`tauri.localhost`, over http
/// or https) and on macOS and Linux (`tauri://localhost`), and the developer's server
/// (tauri.conf.json `devUrl`). The player reads its frames (the live scopes, 0.9.1) only when the
/// media names its page in `Access-Control-Allow-Origin`; nothing else is named.
pub const APP_ORIGINS: [&str; 4] = ["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost", "http://localhost:1420"];

/// The `Access-Control-Allow-Origin` for a request from `origin`: the origin itself when it is the
/// app's own page, else none.
pub fn allow_origin(origin: Option<&str>) -> Option<&str> {
    origin.filter(|o| APP_ORIGINS.contains(o))
}

/// Parse a `Range` header for a file of `total` bytes. One `bytes=a-b`,
/// `bytes=a-` or `bytes=-n` range is served; anything else is unsatisfiable.
pub fn range(header: Option<&str>, total: u64) -> Range {
    let Some(header) = header else { return Range::Whole };
    let spec = header.trim();
    let Some(spec) = spec.get(..6).filter(|u| u.eq_ignore_ascii_case("bytes=")).map(|_| &spec[6..]) else { return Range::Unsatisfiable };
    let parsed = (|| {
        if spec.contains(',') || total == 0 {
            return None;
        }
        let (a, b) = spec.split_once('-')?;
        let num = |s: &str| (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
        let (start, end) = match (a.trim(), b.trim()) {
            ("", suffix) => {
                let n = num(suffix).filter(|n| *n > 0)?;
                (total.saturating_sub(n), total - 1)
            }
            (a, "") => (num(a)?, total - 1),
            (a, b) => {
                let (a, b) = (num(a)?, num(b)?);
                if a > b {
                    return None;
                }
                (a, b.min(total - 1))
            }
        };
        (start <= end && start < total).then_some((start, end))
    })();
    parsed.map_or(Range::Unsatisfiable, |(s, e)| Range::Bytes(s, e))
}

/// What to send for one request: status, headers' values and the bytes.
pub struct Answer {
    /// 200, 206, or 416 for an unsatisfiable range.
    pub status: u16,
    pub mime: &'static str,
    pub total: u64,
    /// Inclusive byte range sent, for `Content-Range` on a 206. On a 416 the
    /// caller sends `Content-Range: bytes */total`.
    pub span: Option<(u64, u64)>,
    /// `Content-Length`: the body's length (for HEAD, the length GET would send).
    pub length: u64,
    /// Empty for HEAD and 416.
    pub body: Vec<u8>,
}

/// Answer a GET for a media file, honouring one byte range.
pub fn answer(root: &Path, path: &Path, range_header: Option<&str>) -> Result<Answer> {
    respond(root, path, range_header, true)
}

/// Answer a HEAD: the same status and headers as GET, without reading the file.
pub fn head(root: &Path, path: &Path, range_header: Option<&str>) -> Result<Answer> {
    respond(root, path, range_header, false)
}

fn respond(root: &Path, path: &Path, range_header: Option<&str>, body: bool) -> Result<Answer> {
    let Opened { mut file, mime, len: total, .. } = open(root, path)?;
    let (start, end, partial) = match range(range_header, total) {
        Range::Unsatisfiable => return Ok(Answer { status: 416, mime, total, span: None, length: 0, body: Vec::new() }),
        Range::Bytes(s, e) => (s, e.min(s + CHUNK - 1), true),
        Range::Whole if total == 0 => return Ok(Answer { status: 200, mime, total, span: None, length: 0, body: Vec::new() }),
        Range::Whole if total <= CHUNK => (0, total - 1, false),
        // A large file without a range: send the start, as a range, so the player asks for the rest.
        Range::Whole => (0, CHUNK - 1, true),
    };
    let length = end - start + 1;
    let mut bytes = Vec::new();
    if body {
        bytes.reserve_exact(length as usize);
        file.seek(SeekFrom::Start(start)).map_err(|e| StudioError::io("Reading the film", &e))?;
        file.by_ref().take(length).read_to_end(&mut bytes).map_err(|e| StudioError::io("Reading the film", &e))?;
        if (bytes.len() as u64) < length {
            // The file got shorter while it was read (a render being replaced).
            return Err(StudioError::io("Reading the film", &std::io::Error::from(std::io::ErrorKind::UnexpectedEof)));
        }
    }
    Ok(Answer { status: if partial { 206 } else { 200 }, mime, total, span: partial.then_some((start, end)), length, body: bytes })
}

/// One film's playable media: the finished film and each scene's render.
#[derive(Debug, Clone, Serialize)]
pub struct FilmMedia {
    pub film: Option<MediaRef>,
    pub scenes: Vec<SceneMedia>,
    pub poster: Option<MediaRef>,
}
#[derive(Debug, Clone, Serialize)]
pub struct MediaRef {
    pub path: String,
    pub bytes: u64,
    /// Changes when the file changes, so the player and posters can bust caches.
    pub modified_ms: u64,
    /// The clip is log footage (Sony S-Log3, from its camera sidecar): Look converts it by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<crate::logfootage::Log>,
}
#[derive(Debug, Clone, Serialize)]
pub struct SceneMedia {
    pub id: String,
    pub video: Option<MediaRef>,
}

fn media_ref(path: &Path) -> Option<MediaRef> {
    let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(MediaRef {
        path: library::display(path),
        bytes: meta.len(),
        modified_ms: meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64),
        log: None,
    })
}

pub fn film_media(dir: &Path) -> FilmMedia {
    let ids = script::scene_ids(dir).ok().flatten().unwrap_or_default();
    FilmMedia {
        film: media_ref(&dir.join("out").join("film.mp4")),
        scenes: ids.into_iter().map(|id| SceneMedia { video: script::scene_file(dir, &["render"], &id, "mp4").and_then(|p| media_ref(&p)), id }).collect(),
        poster: media_ref(&dir.join(".reelwright").join("poster.jpg")),
    }
}

fn no_poster(why: &str) -> StudioError {
    StudioError::new("media", "No poster frame could be made", why.to_owned(), "Make the film again; its renders may be incomplete.")
}

/// The film's poster frame, made from its first render when there is one and
/// the cached poster is missing or older than that render.
///
/// The first scene's id comes from script.json, which may have been brought
/// in from elsewhere, so it must pass [`script::scene_file_id`] before it
/// names a file; otherwise the finished film is used.
pub fn poster(dir: &Path, ffmpeg: &Path) -> Result<Option<MediaRef>> {
    let film = pin::plain_dir(dir).map_err(|e| StudioError::io("Opening the film's folder", &e))?;
    let first = script::scene_ids(film.path()).ok().flatten().and_then(|ids| ids.into_iter().next()).filter(|id| script::scene_file_id(id));
    let sources = first.map(|id| ("render", format!("{id}.mp4"))).into_iter().chain([("out", "film.mp4".to_owned())]);
    for (sub, name) in sources {
        if let Some(src) = Source::open(&film, sub, &name)? {
            return frame(&film, &src, &[".reelwright"], "poster.jpg", ffmpeg).map(Some);
        }
    }
    Ok(None)
}

/// One scene's poster frame for the storyboard, from its render, cached in
/// `.reelwright\posters\<scene>.jpg`. None until the scene is rendered.
pub fn scene_poster(dir: &Path, scene: &str, ffmpeg: &Path) -> Result<Option<MediaRef>> {
    if !script::scene_file_id(scene) {
        return Err(StudioError::refused("That is not one of the film's scenes."));
    }
    let film = pin::plain_dir(dir).map_err(|e| StudioError::io("Opening the film's folder", &e))?;
    match Source::open(&film, "render", &format!("{scene}.mp4"))? {
        Some(src) => frame(&film, &src, &[".reelwright", "posters"], &format!("{scene}.jpg"), ffmpeg).map(Some),
        None => Ok(None),
    }
}

/// A render held open for FFmpeg: inside the held film folder, not a link,
/// and not writable or replaceable while it is held.
struct Source {
    _dir: pin::HeldDir,
    _file: fs::File,
    path: PathBuf,
    modified: Option<std::time::SystemTime>,
}

impl Source {
    /// None when the render is not there (yet).
    fn open(film: &pin::HeldDir, sub: &str, name: &str) -> Result<Option<Self>> {
        let refused = || StudioError::refused("A render in this film is a link or junction; Reelwright reads only files inside the film's folder.");
        let dir = match pin::child_dir(film, sub.as_ref()) {
            Ok(dir) => dir,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if pin::is_not_plain(&e) => return Err(refused()),
            Err(e) => return Err(StudioError::io("Opening the film's renders", &e)),
        };
        let (file, meta) = match pin::plain_file(&dir.path().join(name), true) {
            Ok(opened) => opened,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if pin::is_not_plain(&e) => return Err(refused()),
            Err(e) => return Err(StudioError::io("Opening a render", &e)),
        };
        let path = pin::final_path(&file).map_err(|e| StudioError::io("Opening a render", &e))?;
        if path.parent() != Some(dir.path()) {
            return Err(refused());
        }
        Ok(Some(Source { _dir: dir, _file: file, path, modified: meta.modified().ok() }))
    }
}

/// Hold the cache folder `film\<subs...>`, making each part when it is
/// missing. Each part must be a plain folder directly inside the one before.
fn cache_dir(film: &pin::HeldDir, subs: &[&str]) -> Result<Vec<pin::HeldDir>> {
    let mut held: Vec<pin::HeldDir> = Vec::new();
    for sub in subs {
        let parent = held.last().unwrap_or(film);
        match fs::create_dir(parent.path().join(sub)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(StudioError::io("Making the poster folder", &e)),
        }
        let dir = pin::child_dir(parent, sub.as_ref()).map_err(|e| {
            if pin::is_not_plain(&e) {
                StudioError::refused("The film's .reelwright folder is a link or junction; posters are kept only inside the film's own folder.")
            } else {
                StudioError::io("Making the poster folder", &e)
            }
        })?;
        held.push(dir);
    }
    Ok(held)
}

/// A frame of `src` as a small JPEG at `<cache>\<out_name>`, made again when
/// `src` is newer. Taken 1.5 s in (or the first frame of a shorter video): a
/// title card builds in from an empty frame, so frame 0 is blank.
fn frame(film: &pin::HeldDir, src: &Source, subs: &[&str], out_name: &str, ffmpeg: &Path) -> Result<MediaRef> {
    let held = cache_dir(film, subs)?;
    let cache = held.last().map(pin::HeldDir::path).unwrap_or(film.path());
    let out = cache.join(out_name);
    // A cached poster counts only as a plain file (never a link left in its place).
    if let Some(cached) = fs::symlink_metadata(&out).ok().filter(|m| m.is_file())
        && cached.modified().ok() >= src.modified
        && let Some(r) = media_ref(&out)
    {
        return Ok(r);
    }
    // A fresh name made here (create_new never opens what is already there), held
    // without delete sharing so the name keeps naming it while FFmpeg writes.
    let stamp = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let tmp = cache.join(format!("{}.{stamp}.tmp.jpg", out_name.trim_end_matches(".jpg")));
    let held_tmp = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        fs::OpenOptions::new().read(true).write(true).create_new(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&tmp).map_err(|e| StudioError::io("Making the poster", &e))?
    };
    let input = library::display(&src.path);
    let mut made = false;
    for at in ["1.5", "0"] {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-v", "error", "-nostdin", "-ss", at, "-i"]).arg(&input).args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "3", "-y"]).arg(library::display(&tmp));
        make::hide(&mut cmd);
        let ok = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        if ok && held_tmp.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            made = true;
            break;
        }
    }
    drop(held_tmp);
    if made {
        if let Err(e) = fs::rename(&tmp, &out) {
            let _ = fs::remove_file(&tmp);
            return Err(StudioError::io("Saving the poster", &e));
        }
        return media_ref(&out).ok_or_else(|| StudioError::io("Saving the poster", &std::io::Error::from(std::io::ErrorKind::NotFound)));
    }
    let _ = fs::remove_file(&tmp);
    Err(no_poster(&format!("FFmpeg could not read a frame from {}.", library::display(&src.path))))
}

/// A media file's reference (path, size, time), when it exists.
pub fn reference(path: &Path) -> Option<MediaRef> {
    media_ref(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rw-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()))
    }

    /// Only the app's own page may read the media's pixels and sound (the live scopes): its origins
    /// are named back exactly; anything else, a look-alike or none, gets no name. The developer's
    /// server is the one tauri.conf.json starts.
    #[test]
    fn only_the_apps_own_page_is_named_for_cors() {
        for o in APP_ORIGINS {
            assert_eq!(allow_origin(Some(o)), Some(o));
        }
        for o in ["http://tauri.localhost.example.com", "http://evil.example", "null", "HTTP://TAURI.LOCALHOST", "http://tauri.localhost/", "http://localhost:1421", ""] {
            assert_eq!(allow_origin(Some(o)), None, "{o}");
        }
        assert_eq!(allow_origin(None), None);
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../../app/src-tauri/tauri.conf.json")).unwrap();
        let dev = conf["build"]["devUrl"].as_str().unwrap().trim_end_matches('/');
        assert!(APP_ORIGINS.contains(&dev), "tauri.conf.json's devUrl {dev} isn't among the app's origins");
    }

    #[test]
    fn ranges_and_containment() {
        for (name, expected) in [("art.SVG","image/svg+xml"), ("preview.jpeg","image/jpeg"),
            ("preview.webp","image/webp"), ("cut.webm","video/webm"), ("mix.opus","audio/ogg")] {
            assert_eq!(mime(Path::new(name)), Some(expected));
        }
        assert!(mime(Path::new("notes.html")).is_none());
        assert_eq!(range(None, 100), Range::Whole);
        assert_eq!(range(Some("bytes=0-"), 100), Range::Bytes(0, 99));
        assert_eq!(range(Some("bytes=10-19"), 100), Range::Bytes(10, 19));
        assert_eq!(range(Some("Bytes=10-19"), 100), Range::Bytes(10, 19));
        assert_eq!(range(Some("bytes=-10"), 100), Range::Bytes(90, 99));
        assert_eq!(range(Some("bytes=-500"), 100), Range::Bytes(0, 99));
        assert_eq!(range(Some("bytes=90-500"), 100), Range::Bytes(90, 99));
        // Unsatisfiable or invalid: 416, never the whole file.
        for bad in ["bytes=100-", "bytes=0-1,4-5", "bytes=20-10", "bytes=-0", "bytes=x-5", "bytes=+5-9", "items=0-5", "bytes=", "bytes=-", "0-5", "bytes=99999999999999999999-"] {
            assert_eq!(range(Some(bad), 100), Range::Unsatisfiable, "{bad}");
        }
        assert_eq!(range(Some("bytes=0-"), 0), Range::Unsatisfiable);
        let base = scratch("media");
        let root = base.join("Reelwright");
        fs::create_dir_all(root.join("Film").join("out")).unwrap();
        fs::write(root.join("Film").join("out").join("film.mp4"), (0..=255u8).collect::<Vec<_>>()).unwrap();
        fs::write(root.join("Film").join("brief.md"), "x").unwrap();
        fs::write(base.join("outside.mp4"), b"no").unwrap();
        let a = answer(&root, Path::new("Film/out/film.mp4"), Some("bytes=16-31")).unwrap();
        assert_eq!((a.status, a.span, a.total, a.length, a.body[0]), (206, Some((16, 31)), 256, 16, 16));
        let whole = answer(&root, &root.join("Film").join("out").join("film.mp4"), None).unwrap();
        assert_eq!((whole.status, whole.body.len()), (200, 256));
        let bad = answer(&root, Path::new("Film/out/film.mp4"), Some("bytes=300-")).unwrap();
        assert_eq!((bad.status, bad.span, bad.total, bad.body.len()), (416, None, 256, 0));
        assert!(answer(&root, &base.join("outside.mp4"), None).is_err(), "outside the Library");
        assert!(answer(&root, Path::new("Film/../../outside.mp4"), None).is_err());
        assert!(answer(&root, Path::new("Film/brief.md"), None).is_err(), "not a media file");
        let _ = fs::remove_dir_all(base);
    }

    /// Finding 7: no answer is larger than CHUNK, whatever the kind, and HEAD reads nothing.
    #[test]
    fn answers_are_bounded_and_head_reads_nothing() {
        let base = scratch("media-bound");
        let root = base.join("Reelwright");
        let film = root.join("Film");
        fs::create_dir_all(film.join("voice")).unwrap();
        let big = (CHUNK + 1000) as usize;
        fs::write(film.join("voice").join("long.wav"), vec![1u8; big]).unwrap();
        let get = answer(&root, Path::new("Film/voice/long.wav"), None).unwrap();
        assert_eq!((get.status, get.length, get.body.len() as u64, get.span), (206, CHUNK, CHUNK, Some((0, CHUNK - 1))), "a large audio file without a range is sent a chunk at a time");
        let wide = answer(&root, Path::new("Film/voice/long.wav"), Some("bytes=0-")).unwrap();
        assert_eq!(wide.body.len() as u64, CHUNK);
        let h = head(&root, Path::new("Film/voice/long.wav"), None).unwrap();
        assert_eq!((h.status, h.length, h.body.len(), h.total), (206, CHUNK, 0, big as u64), "HEAD reports the GET headers with no body");
        let h416 = head(&root, Path::new("Film/voice/long.wav"), Some("bytes=-0")).unwrap();
        assert_eq!(h416.status, 416);
        let _ = fs::remove_dir_all(base);
    }

    /// Finding 3, the protocol half: the file served is the file checked. A
    /// junction inside the Library to a folder outside it is refused on the
    /// opened handle's final path.
    #[test]
    fn a_junction_out_of_the_library_is_refused_on_the_open_file() {
        let base = scratch("media-junction");
        let root = base.join("Reelwright");
        fs::create_dir_all(root.join("Film")).unwrap();
        fs::create_dir_all(base.join("Secret")).unwrap();
        fs::write(base.join("Secret").join("private.mp4"), b"secret").unwrap();
        crate::intake::tests_support::junction(&root.join("Film").join("out"), &base.join("Secret"));
        assert!(answer(&root, Path::new("Film/out/private.mp4"), None).is_err());
        assert!(head(&root, Path::new("Film/out/private.mp4"), None).is_err());
        assert!(media_file(&root, Path::new("Film/out/private.mp4")).is_err());
        let _ = fs::remove_dir_all(base);
    }

    /// The real FFmpeg against the held render and cache folder (opt-in: set
    /// RW_TEST_FFMPEG to ffmpeg.exe). It makes a two-second test video, takes
    /// the poster, and checks the second ask is served from the cache.
    #[test]
    fn real_ffmpeg_makes_and_caches_a_poster() {
        let Some(ffmpeg) = std::env::var_os("RW_TEST_FFMPEG").map(PathBuf::from) else {
            println!("skipped: RW_TEST_FFMPEG is not set");
            return;
        };
        let base = scratch("media-ffmpeg");
        let film = base.join("Reelwright").join("Film");
        fs::create_dir_all(film.join("render")).unwrap();
        fs::write(film.join("script.json"), r#"{"scenes":[{"id":"s01"},{"id":"s02"}]}"#).unwrap();
        let mut make = Command::new(&ffmpeg);
        make.args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=30:duration=2", "-pix_fmt", "yuv420p", "-y"]).arg(film.join("render").join("s01.mp4"));
        crate::make::hide(&mut make);
        assert!(make.status().unwrap().success());
        let first = poster(&film, &ffmpeg).unwrap().expect("a poster");
        let jpg = fs::read(film.join(".reelwright").join("poster.jpg")).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8]) && jpg.len() > 500, "a JPEG");
        let again = poster(&film, &ffmpeg).unwrap().unwrap();
        assert_eq!(first.modified_ms, again.modified_ms, "served from the cache");
        let scene = scene_poster(&film, "s01", &ffmpeg).unwrap().expect("a scene poster");
        assert!(scene.path.ends_with("posters\\s01.jpg"));
        assert!(scene_poster(&film, "s02", &ffmpeg).unwrap().is_none(), "s02 is not rendered");
        let left: Vec<_> = fs::read_dir(film.join(".reelwright")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 2, "poster.jpg and posters, no temporary files: {left:?}");
        println!("poster {} bytes at {}", jpg.len(), first.path);
        let _ = fs::remove_dir_all(base);
    }

    /// Finding 3, the poster half: a script.json scene id that would leave the
    /// film folder never reaches FFmpeg, and a `.reelwright` junction is refused.
    #[test]
    fn poster_scene_ids_and_the_cache_folder_are_checked() {
        let base = scratch("media-poster");
        let film = base.join("Reelwright").join("Film");
        fs::create_dir_all(film.join("render")).unwrap();
        fs::create_dir_all(base.join("Elsewhere")).unwrap();
        fs::write(base.join("Elsewhere").join("x.mp4"), b"not a render").unwrap();
        // A program that records whether it was run, standing in for FFmpeg.
        let ran = base.join("ffmpeg-ran.txt");
        let fake = base.join("fake-ffmpeg.cmd");
        fs::write(&fake, format!("@echo %* > \"{}\"\r\n@exit /b 1\r\n", ran.display())).unwrap();
        for id in ["../../Elsewhere/x", "..\\..\\Elsewhere\\x", "C:\\Windows\\x", "CON", "com1", "a.b", "", &"s".repeat(65)] {
            let script = serde_json::json!({ "scenes": [{ "id": id }] });
            fs::write(film.join("script.json"), script.to_string()).unwrap();
            // No usable render and no finished film: nothing to make a poster from.
            assert!(matches!(poster(&film, &fake), Ok(None)), "scene id {id:?} is not used");
            assert!(scene_poster(&film, id, &fake).is_err());
        }
        assert!(!ran.exists(), "FFmpeg was never started for a bad scene id");
        assert!(!script::scene_file_id("../x") && script::scene_file_id("s01") && script::scene_file_id("intro_2-b") && !script::scene_file_id("LPT9"));
        // A render that is there: FFmpeg is started on it (the fake fails, so no poster).
        fs::write(film.join("script.json"), r#"{"scenes":[{"id":"s01"}]}"#).unwrap();
        fs::write(film.join("render").join("s01.mp4"), b"render").unwrap();
        assert!(poster(&film, &fake).is_err());
        assert!(fs::read_to_string(&ran).unwrap().contains("s01.mp4"), "FFmpeg read the checked render");
        assert!(fs::read_dir(film.join(".reelwright")).unwrap().count() == 0, "no temporary poster left behind");
        // The cache folder as a junction to somewhere else is refused before FFmpeg runs.
        fs::remove_dir_all(film.join(".reelwright")).unwrap();
        fs::remove_file(&ran).unwrap();
        crate::intake::tests_support::junction(&film.join(".reelwright"), &base.join("Elsewhere"));
        assert!(poster(&film, &fake).is_err());
        assert!(!ran.exists() && fs::read_dir(base.join("Elsewhere")).unwrap().count() == 1, "nothing written through the junction");
        // A render folder that is a junction is refused too.
        fs::remove_dir(film.join(".reelwright")).unwrap();
        fs::remove_dir_all(film.join("render")).unwrap();
        crate::intake::tests_support::junction(&film.join("render"), &base.join("Elsewhere"));
        fs::write(film.join("script.json"), r#"{"scenes":[{"id":"x"}]}"#).unwrap();
        assert!(poster(&film, &fake).is_err());
        assert!(!ran.exists());
        let _ = fs::remove_dir_all(base);
    }
}
