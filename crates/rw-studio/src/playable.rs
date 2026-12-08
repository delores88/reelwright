//! Playable previews (0.6.0). The Studio's player is the system WebView, which plays H.264
//! (8-bit 4:2:0), VP8, VP9 and AV1 in MP4, MOV or WebM, with AAC, MP3, Opus,
//! Vorbis or FLAC sound. Camera and pro footage and masters (ProRes, DNxHR, CineForm, HEVC,
//! 10-bit or 4:2:2 H.264 such as Sony XAVC S-I, MXF, MPEG-TS, PCM sound) don't reliably play
//! there, so the player gets a preview copy
//! instead: H.264 4:2:0 at up to 1920 px wide with AAC sound, kept in the film's
//! `work/.previews` folder and remade when the original changes. Trims, looks, layers, finishing
//! and renders always read the original; the copy is only for watching.
//!
//! 0.8.0: copies are made in the background as soon as the film's assets are indexed
//! ([`warm`]), not when a clip is first played, and on the graphics card (NVENC) when it can.
use crate::finish::{self, Probe};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::UNIX_EPOCH,
};

/// Video files the player may be asked to open.
pub fn is_video(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "mxf" | "mts" | "m2ts" | "ts" | "mpg" | "mpeg" | "wmv")
}

/// Whether the WebView plays this file as it is.
pub fn playable(ext: &str, p: &Probe) -> bool {
    let pix = p.pix_fmt.as_deref().unwrap_or("");
    let video = match p.vcodec.as_deref().unwrap_or("") {
        "h264" => matches!(pix, "yuv420p" | "yuvj420p"),
        "vp8" | "vp9" | "av1" => pix.starts_with("yuv420p"),
        // HEVC plays only where the PC's graphics hardware and Windows' HEVC add-on allow it, and
        // never at 4:2:2 (Sony XAVC HS, say), so it always gets a preview.
        _ => false,
    };
    let sound = match p.acodec.as_deref() {
        None => true,
        Some(a) => matches!(a, "aac" | "mp3" | "opus" | "vorbis" | "flac"),
    };
    matches!(ext, "mp4" | "m4v" | "mov" | "webm") && video && sound
}

/// Whether each version of a file plays as it is, so a file is described by ffmpeg once.
/// A file at one version: its path, length and change time.
type Version = (PathBuf, u64, u64);
static PLAYS: LazyLock<Mutex<HashMap<Version, bool>>> = LazyLock::new(Mutex::default);
/// One preview is made at a time.
static MAKING: Mutex<()> = Mutex::new(());

fn hex12(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The preview's name: the file's own name (made safe), a tag for which file it is, and a tag
/// for which version of it, so an older preview of the same file can be found and removed.
fn names(film: &Path, file: &Path, len: u64, mtime: u64, log: Option<crate::logfootage::Log>) -> (String, String) {
    let stem: String = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    let rel = file.strip_prefix(film).unwrap_or(file).to_string_lossy().replace('\\', "/");
    let which = format!("{stem}-{}", &hex12(&rel)[..6]);
    let version = hex12(&format!("{rel}|{len}|{mtime}|{log:?}"));
    (which.clone(), format!("{which}-{version}.mp4"))
}

/// What the player should open for `file`, a file inside `film`: the file itself when the
/// WebView plays it, else its preview copy, made first when it's missing or out of date.
/// `making` is told before a copy is made, which can take a while for long 4K footage. Without
/// ffmpeg the file itself is returned.
pub fn for_player(ffmpeg: Option<&Path>, film: &Path, file: &Path, making: impl FnOnce(&Probe)) -> Result<PathBuf> {
    shown(ffmpeg, film, file, making, false)
}

/// The preview copy for `file`, or the file itself, made at a lower priority when `background`.
fn shown(ffmpeg: Option<&Path>, film: &Path, file: &Path, making: impl FnOnce(&Probe), background: bool) -> Result<PathBuf> {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let Some(ffmpeg) = ffmpeg.filter(|_| is_video(&ext)) else {
        return Ok(file.to_path_buf());
    };
    let meta = std::fs::metadata(file).with_context(|| format!("{} is missing", file.display()))?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
    let key = (file.to_path_buf(), meta.len(), mtime);
    // Log footage always gets a preview, in normal color, even when its codec would play.
    let log = crate::logfootage::detect(file);
    if log.is_none() && PLAYS.lock().unwrap().get(&key) == Some(&true) {
        return Ok(file.to_path_buf());
    }
    let dir = film.join("work").join(".previews");
    let (which, name) = names(film, file, meta.len(), mtime, log);
    let out = dir.join(&name);
    if out.is_file() {
        return Ok(out);
    }
    let probe = finish::probe(ffmpeg, file)?;
    let plays = playable(&ext, &probe);
    PLAYS.lock().unwrap().insert(key, plays);
    if plays && log.is_none() {
        return Ok(file.to_path_buf());
    }
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if out.is_file() {
        return Ok(out);
    }
    making(&probe);
    std::fs::create_dir_all(&dir)?;
    let part = dir.join(format!("{which}.part.mp4"));
    let lut = match log {
        Some(log) => Some(crate::logfootage::lut_file(&film.join("work").join(".luts"), log)?),
        None => None,
    };
    let make = |card: bool| {
        let mut c = finish::command(ffmpeg);
        #[cfg(windows)]
        if background {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS: the Studio stays quick meanwhile.
            c.creation_flags(0x0800_0000 | 0x0000_4000);
        }
        #[cfg(not(windows))]
        let _ = background;
        c.args(arguments_on(file, &part, probe.audio, lut.as_deref(), card)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output()
    };
    // On the graphics card when it can; on the processor when it can't or the card fails.
    let card = crate::effects::gpu::works(ffmpeg, "h264_nvenc");
    let mut output = make(card).context("ffmpeg could not be started")?;
    if card && !output.status.success() {
        output = make(false).context("ffmpeg could not be started")?;
    }
    if !output.status.success() {
        let _ = std::fs::remove_file(&part);
        let why = String::from_utf8_lossy(&output.stderr);
        let last = why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned();
        anyhow::bail!("Reelwright couldn't make a playable preview of this clip. {last}");
    }
    ensure!(part.is_file(), "ffmpeg made no preview");
    // Earlier previews of this file are out of date now.
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(&format!("{which}-")) && n.ends_with(".mp4") && n != name {
            let _ = std::fs::remove_file(e.path());
        }
    }
    std::fs::rename(&part, &out)?;
    Ok(out)
}

/// The preview: H.264 4:2:0 up to 1920 px wide at the clip's own frame rate, AAC stereo, with
/// the index up front so the player can start before the whole file is read.
pub fn arguments(input: &Path, output: &Path, audio: bool, lut: Option<&Path>) -> Vec<String> {
    arguments_on(input, output, audio, lut, false)
}

/// The preview's arguments, encoded on the graphics card (NVENC) when `card`.
pub fn arguments_on(input: &Path, output: &Path, audio: bool, lut: Option<&Path>, card: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error", "-i"].map(String::from).to_vec();
    a.push(input.to_string_lossy().into_owned());
    let scale = "scale='min(1920,iw)':-2:flags=bicubic,format=yuv420p";
    let vf = match lut {
        Some(lut) => format!("{},{scale}", crate::logfootage::filter(lut)),
        None => scale.to_owned(),
    };
    a.extend(["-map".into(), "0:v:0".into(), "-vf".into(), vf]);
    if card {
        a.extend(["-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "23", "-b:v", "0"].map(String::from));
    } else {
        a.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf", "22"].map(String::from));
    }
    if audio {
        a.extend(["-map", "0:a:0", "-c:a", "aac", "-b:a", "160k", "-ac", "2"].map(String::from));
    }
    a.extend(["-movflags", "+faststart"].map(String::from));
    a.push(output.to_string_lossy().into_owned());
    a
}

/// Files queued or being made in the background, so a film indexed again doesn't queue them twice.
static WARMING: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// The film's video files in an asset index (`rw assets index`): rows of kind "video" by their
/// `file` in the film, plainly inside it.
pub fn videos_in_index(film: &Path, index: &serde_json::Value) -> Vec<PathBuf> {
    index["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["kind"] == "video")
        .filter_map(|a| a["file"].as_str())
        .filter(|f| {
            let p = Path::new(f);
            !f.is_empty() && !p.is_absolute() && p.components().all(|c| matches!(c, std::path::Component::Normal(_)))
        })
        .map(|f| film.join(f))
        .collect()
}

/// Make the preview copies `files` need, one after another on a background thread at a lower
/// priority, so a clip plays at once when it's first opened (0.8.0). Files already queued are
/// skipped; `ready` hears each file a copy was made for. Failures are left for the player to
/// report when the clip is opened.
pub fn warm(ffmpeg: PathBuf, film: PathBuf, files: Vec<PathBuf>, ready: impl Fn(&Path) + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    let files: Vec<PathBuf> = {
        let mut queued = WARMING.lock().unwrap_or_else(|e| e.into_inner());
        files.into_iter().filter(|f| queued.insert(f.clone())).collect()
    };
    if files.is_empty() {
        return None;
    }
    Some(std::thread::spawn(move || {
        for f in files {
            let mut made = false;
            let _ = shown(Some(&ffmpeg), &film, &f, |_| made = true, true);
            WARMING.lock().unwrap_or_else(|e| e.into_inner()).remove(&f);
            if made {
                ready(&f);
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(v: &str, pix: &str, a: Option<&str>) -> Probe {
        Probe { seconds: 10.0, vcodec: Some(v.into()), pix_fmt: Some(pix.into()), acodec: a.map(Into::into), audio: a.is_some() }
    }

    #[test]
    fn only_what_the_webview_plays_is_played_as_it_is() {
        assert!(playable("mp4", &probe("h264", "yuv420p", Some("aac"))));
        assert!(playable("mov", &probe("h264", "yuvj420p", None)));
        assert!(playable("webm", &probe("vp9", "yuv420p10le", Some("opus"))));
        assert!(!playable("mp4", &probe("hevc", "yuv420p10le", Some("aac"))));
        // Pro codecs, 4:2:2 or 10-bit H.264, other containers and PCM sound get a preview.
        assert!(!playable("mov", &probe("prores", "yuv422p10le", Some("pcm_s24le"))));
        assert!(!playable("mov", &probe("dnxhd", "yuv422p10le", None)));
        assert!(!playable("mp4", &probe("h264", "yuv422p10le", Some("aac"))));
        assert!(!playable("mp4", &probe("h264", "yuv420p10le", Some("aac"))));
        assert!(!playable("mxf", &probe("h264", "yuv420p", Some("aac"))));
        assert!(!playable("mts", &probe("h264", "yuv420p", Some("ac3"))));
        assert!(!playable("mov", &probe("h264", "yuv420p", Some("pcm_s16le"))));
        assert!(!playable("mov", &probe("cfhd", "yuv422p10le", None)));
    }

    #[test]
    fn previews_are_named_for_the_file_and_its_version() {
        let film = Path::new("C:/films/Ad");
        let (which, name) = names(film, &film.join("assets/A cam 01.mov"), 100, 5, None);
        assert!(which.starts_with("A_cam_01-") && name.starts_with(&format!("{which}-")) && name.ends_with(".mp4"));
        let (which2, name2) = names(film, &film.join("assets/A cam 01.mov"), 100, 6, None);
        assert_eq!(which, which2);
        assert_ne!(name, name2);
        // The same name in another folder is another file.
        assert_ne!(names(film, &film.join("out/A cam 01.mov"), 100, 5, None).0, which);
        // Recognised log footage is another preview of the same file.
        assert_ne!(names(film, &film.join("assets/A cam 01.mov"), 100, 5, Some(crate::logfootage::Log::Slog3Cine)).1, name);
        let a = arguments(Path::new("in.mov"), Path::new("p.mp4"), true, None).join(" ");
        assert!(a.contains("-c:v libx264") && a.contains("format=yuv420p") && a.contains("-c:a aac") && a.contains("+faststart"), "{a}");
        assert!(!arguments(Path::new("in.mov"), Path::new("p.mp4"), false, None).join(" ").contains("0:a:0"));
        let l = arguments(Path::new("in.mp4"), Path::new("p.mp4"), true, Some(Path::new("x.cube"))).join(" ");
        assert!(l.contains("-vf lut3d=file='x.cube':interp=tetrahedral,scale="), "{l}");
        // On the graphics card: the same picture and sound, NVENC in place of x264.
        let g = arguments_on(Path::new("in.mov"), Path::new("p.mp4"), true, None, true).join(" ");
        assert!(g.contains("-c:v h264_nvenc") && !g.contains("libx264") && g.contains("format=yuv420p") && g.contains("+faststart"), "{g}");
    }

    #[test]
    fn the_index_names_the_videos_to_warm() {
        let film = Path::new("F");
        let index = serde_json::json!({"version":1,"assets":[
            {"file":"assets/A.mov","kind":"video"},
            {"file":"assets/logo.png","kind":"logo"},
            {"file":"../x.mov","kind":"video"},
            {"file":"assets/B cam.mxf","kind":"video"}
        ]});
        assert_eq!(videos_in_index(film, &index), vec![film.join("assets/A.mov"), film.join("assets/B cam.mxf")]);
        assert!(videos_in_index(film, &serde_json::json!({})).is_empty());
        // Nothing to make: no thread.
        assert!(warm(PathBuf::from("ffmpeg"), film.to_path_buf(), vec![], |_| {}).is_none());
    }
}

#[cfg(test)]
mod real {
    /// RW_FFMPEG=<ffmpeg> RW_CLIP=<a ProRes or DNxHR clip> cargo test -p rw-studio real_preview -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_preview() {
        let ff = std::path::PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
        let film = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(film.path().join("assets")).unwrap();
        let clip = film.path().join("assets/A cam.mov");
        std::fs::copy(std::env::var("RW_CLIP").unwrap(), &clip).unwrap();
        let t = std::time::Instant::now();
        let mut told = false;
        let shown = super::for_player(Some(&ff), film.path(), &clip, |p| {
            told = true;
            println!("making a preview of {:?} {:?}", p.vcodec, p.pix_fmt);
        })
        .unwrap();
        let p = crate::finish::probe(&ff, &shown).unwrap();
        println!("preview {} {:?} {:?} {:?} {:.2}s in {:.1}s", shown.display(), p.vcodec, p.pix_fmt, p.acodec, p.seconds, t.elapsed().as_secs_f64());
        assert!(told && shown != clip && super::playable("mp4", &p));
        // The second ask is the cached copy, at once.
        let t = std::time::Instant::now();
        assert_eq!(super::for_player(Some(&ff), film.path(), &clip, |_| panic!("made twice")).unwrap(), shown);
        assert!(t.elapsed().as_millis() < 500);
        // A changed original gets a new preview, and the old one goes.
        std::fs::write(&clip, std::fs::read(&clip).unwrap()).unwrap();
        let again = super::for_player(Some(&ff), film.path(), &clip, |_| {}).unwrap();
        println!("after a change: {}", again.display());
        assert!(again.is_file() && (again == shown || !shown.exists()));
    }
}
