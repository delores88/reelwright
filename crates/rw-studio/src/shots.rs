//! Editable shots (0.5.4, docs/EDITABLE-SHOTS.md): a film's animated shots stay live Blender scenes
//! in `shots/<shot>.blend`, so the Studio can show their objects, properties and keyframes, change
//! them, and render them again. Blender runs headless with Reelwright's bridge script
//! (blender/shots.py). Before an edit, the scene is kept in `shots/.versions/` so it can be undone.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

const BRIDGE: &str = include_str!("../blender/shots.py");

/// A shot in the film, with its newest render and preview when there are any.
#[derive(Serialize, Debug, PartialEq)]
pub struct ShotFile {
    /// The scene, relative to the film: "shots/title.blend".
    pub path: String,
    pub name: String,
    pub modified_ms: u64,
    /// The newest final render in out/ named after the shot.
    pub render: Option<String>,
    /// The quick preview in work/previews/.
    pub preview: Option<String>,
    /// How many earlier versions can be restored.
    pub versions: usize,
}

fn rel(film: &Path, p: &Path) -> String {
    p.strip_prefix(film).unwrap_or(p).to_string_lossy().replace('\\', "/")
}
fn modified(p: &Path) -> u64 {
    fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The scene file for a shot path, refused unless it is a .blend inside the film's shots folder.
fn scene(film: &Path, shot: &str) -> Result<PathBuf> {
    let r = Path::new(shot);
    ensure!(
        r.components().count() == 2 && r.starts_with("shots") && r.extension().is_some_and(|e| e.eq_ignore_ascii_case("blend")),
        "That isn't one of this film's shots."
    );
    // Plain paths only: Blender reads the app's \\?\ form ("//") as "next to the scene".
    let p = PathBuf::from(crate::library::display(&film.join(r)));
    ensure!(p.is_file(), "The shot {shot} is missing.");
    Ok(p)
}

fn versions_dir(film: &Path) -> PathBuf {
    film.join("shots").join(".versions")
}
fn versions_of(film: &Path, stem: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(versions_dir(film))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix(stem)).and_then(|s| s.strip_prefix('-')).is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
        })
        .collect();
    v.sort_by_key(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit('-').next()).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0));
    v
}

/// The film's editable shots, newest first.
pub fn list(film: &Path) -> Vec<ShotFile> {
    let mut out: Vec<ShotFile> = fs::read_dir(film.join("shots"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("blend")))
        .map(|p| {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("shot").to_owned();
            let newest = |dir: PathBuf, pick: &dyn Fn(&str) -> bool| {
                fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|q| q.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) && q.file_stem().and_then(|s| s.to_str()).is_some_and(pick))
                    .max_by_key(|q| modified(q))
            };
            let s2 = stem.clone();
            let render = newest(film.join("out"), &move |n: &str| n == s2 || n.starts_with(&format!("{s2}-v")));
            let s3 = format!("{stem}-preview");
            let preview = newest(film.join("work").join("previews"), &move |n: &str| n == s3);
            ShotFile {
                path: rel(film, &p),
                name: stem.replace(['-', '_'], " "),
                modified_ms: modified(&p),
                render: render.map(|r| rel(film, &r)),
                preview: preview.map(|r| rel(film, &r)),
                versions: versions_of(film, &stem).len(),
            }
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.modified_ms));
    out
}

/// Run the bridge in Blender on a shot. `progress` gets each frame Blender finishes.
fn run(blender: &Path, blend: &Path, cmd: &str, input: &Value, mut progress: impl FnMut(u32)) -> Result<Value> {
    let tmp = tempfile::tempdir()?;
    let script = tmp.path().join("shots.py");
    fs::write(&script, BRIDGE)?;
    let (inp, outp) = (tmp.path().join("in.json"), tmp.path().join("out.json"));
    fs::write(&inp, serde_json::to_vec(input)?)?;
    let mut c = Command::new(blender);
    // A Python with Blender's bpy module works too (the bridge opens the scene itself).
    if blender.file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("python")) {
        c.arg(&script).arg(cmd).arg(blend).arg(&inp).arg(&outp);
    } else {
        c.arg("-b").arg(blend).arg("--python").arg(&script).arg("--").arg(cmd).arg(blend).arg(&inp).arg(&outp);
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    let mut child = c.spawn().context("Blender could not be started")?;
    let mut err = child.stderr.take().context("no Blender diagnostics")?;
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let mut said = Vec::new();
    for line in BufReader::new(child.stdout.take().context("no Blender output")?).lines().map_while(Result::ok) {
        // "Fra:12 Mem:..." and "Saved: '...f_0012.png'" as frames finish.
        if let Some(n) = line.strip_prefix("Saved: ").and_then(|s| s.rsplit("f_").next()).and_then(|s| s.get(..4)).and_then(|s| s.parse::<u32>().ok()) {
            progress(n);
        }
        if said.len() > 40 {
            said.remove(0);
        }
        said.push(line);
    }
    let status = child.wait()?;
    let errs = errs.join().unwrap_or_default();
    if !status.success() || !outp.is_file() {
        let why = errs
            .lines()
            .chain(said.iter().map(String::as_str))
            .rev()
            .find(|l| l.contains("Error") || l.contains("No object") || l.contains("has no"))
            .unwrap_or("Blender stopped without saying why.");
        bail!("Blender: {}", why.trim());
    }
    Ok(serde_json::from_slice(&fs::read(&outp)?)?)
}

/// The shot's frames, size and objects with their properties and keyframes.
pub fn inspect(blender: &Path, film: &Path, shot: &str) -> Result<Value> {
    run(blender, &scene(film, shot)?, "inspect", &json!({}), |_| {})
}

/// Apply edits to the shot (see blender/shots.py), keeping the scene as it was in shots/.versions.
pub fn apply(blender: &Path, film: &Path, shot: &str, edits: &Value) -> Result<Value> {
    let blend = scene(film, shot)?;
    ensure!(edits.as_array().is_some_and(|a| !a.is_empty()), "Nothing to change.");
    let stem = blend.file_stem().and_then(|s| s.to_str()).unwrap_or("shot").to_owned();
    fs::create_dir_all(versions_dir(film))?;
    let n = versions_of(film, &stem).len() + 1;
    fs::copy(&blend, versions_dir(film).join(format!("{stem}-{n}.blend")))?;
    run(blender, &blend, "apply", &json!({ "edits": edits }), |_| {})
}

/// Put the shot back as it was before the last edit. Returns how many earlier versions are left.
pub fn undo(film: &Path, shot: &str) -> Result<usize> {
    let blend = scene(film, shot)?;
    let stem = blend.file_stem().and_then(|s| s.to_str()).unwrap_or("shot").to_owned();
    let mut v = versions_of(film, &stem);
    let last = v.pop().context("There's no earlier version of this shot.")?;
    fs::copy(&last, &blend)?;
    fs::remove_file(&last)?;
    Ok(v.len())
}

/// Render the shot to a video: a quick, smaller preview in work/previews, or the final render as a new
/// version in out/. `progress` gets 0..=100. Returns the video's path relative to the film.
pub fn render(blender: &Path, ffmpeg: &Path, film: &Path, shot: &str, quick: bool, mut progress: impl FnMut(u8)) -> Result<String> {
    let blend = scene(film, shot)?;
    let stem = blend.file_stem().and_then(|s| s.to_str()).unwrap_or("shot").to_owned();
    let info = inspect(blender, film, shot)?;
    let (first, last) = (info["start"].as_u64().unwrap_or(1) as u32, info["end"].as_u64().unwrap_or(1) as u32);
    let total = (last.saturating_sub(first) + 1).max(1);
    let frames = tempfile::tempdir()?;
    let dir = frames.path().to_string_lossy().replace('\\', "/");
    let done = run(blender, &blend, "frames", &json!({ "dir": dir, "scale": if quick { 0.5 } else { 1.0 }, "quick": quick }), |f| {
        progress((((f.saturating_sub(first) + 1) as f64 / total as f64) * 90.0) as u8)
    })?;
    let fps = done["fps"].as_f64().unwrap_or(24.0);
    let out = if quick {
        let d = film.join("work").join("previews");
        fs::create_dir_all(&d)?;
        d.join(format!("{stem}-preview.mp4"))
    } else {
        let d = film.join("out");
        fs::create_dir_all(&d)?;
        (1..).map(|n| d.join(format!("{stem}-v{n}.mp4"))).find(|p| !p.exists()).unwrap()
    };
    let mut c = Command::new(ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-framerate"]).arg(format!("{fps}"));
    c.arg("-start_number").arg(first.to_string()).arg("-i").arg(frames.path().join("f_%04d.png"));
    c.args(["-c:v", "libx264", "-preset", if quick { "veryfast" } else { "medium" }, "-crf", if quick { "22" } else { "14" }, "-pix_fmt", "yuv420p", "-movflags", "+faststart"]).arg(&out);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    let o = c.output().context("ffmpeg could not be started")?;
    ensure!(o.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("no detail"));
    progress(100);
    Ok(rel(film, &out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_shots_with_their_renders_and_versions() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path();
        for p in ["shots/title-card.blend", "shots/.versions/title-card-1.blend", "out/title-card-v1.mp4", "out/other.mp4", "work/previews/title-card-preview.mp4"] {
            fs::create_dir_all(f.join(p).parent().unwrap()).unwrap();
            fs::write(f.join(p), b"x").unwrap();
        }
        let l = list(f);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].path.as_str(), l[0].name.as_str(), l[0].versions), ("shots/title-card.blend", "title card", 1));
        assert_eq!(l[0].render.as_deref(), Some("out/title-card-v1.mp4"));
        assert_eq!(l[0].preview.as_deref(), Some("work/previews/title-card-preview.mp4"));
        assert!(scene(f, "shots/../out/x.blend").is_err() && scene(f, "out/title-card.blend").is_err());
        assert_eq!(undo(f, "shots/title-card.blend").unwrap(), 0);
        assert!(undo(f, "shots/title-card.blend").is_err());
    }
}

#[cfg(test)]
mod real {
    /// RW_BLENDER=<blender.exe, or a python with bpy> RW_FFMPEG=<ffmpeg> RW_SHOT=<a .blend>
    /// cargo test -p rw-studio real_shot -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_shot() {
        let blender = std::path::PathBuf::from(std::env::var("RW_BLENDER").unwrap());
        let ffmpeg = std::path::PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
        let dir = tempfile::tempdir().unwrap();
        // The app keeps film folders in the \\?\ form; Blender must get plain paths.
        let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", dir.path().display()));
        let film = verbatim.as_path();
        std::fs::create_dir_all(film.join("shots")).unwrap();
        std::fs::copy(std::env::var("RW_SHOT").unwrap(), film.join("shots/title-card.blend")).unwrap();
        let shot = "shots/title-card.blend";
        let info = super::inspect(&blender, film, shot).unwrap();
        println!("objects: {:?}", info["objects"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>());
        let edits = serde_json::json!([
            {"object": "Title", "op": "text", "value": "From Reelwright"},
            {"object": "Title", "op": "key", "prop": "position", "frame": 40, "value": [0, 0, 2]},
            {"object": "Title", "op": "easing", "prop": "position", "frame": 40, "value": "ease_in_out"}
        ]);
        println!("apply: {}", super::apply(&blender, film, shot, &edits).unwrap());
        let after = super::inspect(&blender, film, shot).unwrap();
        let title = after["objects"].as_array().unwrap().iter().find(|o| o["name"] == "Title").unwrap();
        println!("text: {} keys: {}", title["text"], title["keys"]["position"]);
        assert_eq!(title["text"], "From Reelwright");
        let mut last = 0;
        let preview = super::render(&blender, &ffmpeg, film, shot, true, |p| last = p).unwrap();
        println!("preview {preview} progress {last} bytes {}", std::fs::metadata(film.join(&preview)).unwrap().len());
        let l = super::list(film);
        println!("list: {:?}", l);
        assert_eq!(l[0].versions, 1);
        assert_eq!(super::undo(film, shot).unwrap(), 0);
        let back = super::inspect(&blender, film, shot).unwrap();
        let title_of = |v: &serde_json::Value| v["objects"].as_array().unwrap().iter().find(|o| o["name"] == "Title").unwrap()["text"].clone();
        assert_eq!(title_of(&back), title_of(&info));
    }
}
