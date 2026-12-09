//! The live Blender viewer (0.5.4, docs/EDITABLE-SHOTS.md "Interactive editing"): Blender stays open
//! on a shot (blender/live.py) so the Studio can render frames on demand, outline layers, drag them
//! and change them in memory, then save. One process per shot, in a kill-on-close job; frames are
//! written to the film's work/.live folder for the viewer.
use anyhow::{Context, Result, bail, ensure};
use rw_agents::OwnedProcess;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

const LIVE: &str = include_str!("../blender/live.py");
const BRIDGE: &str = include_str!("../blender/shots.py");

struct Viewer {
    child: OwnedProcess,
    input: File,
    output: BufReader<File>,
    _dir: tempfile::TempDir,
    seq: u64,
}
/// The open live viewers, by film and shot.
type Viewers = HashMap<(PathBuf, String), Arc<Mutex<Viewer>>>;
static OPEN: LazyLock<Mutex<Viewers>> = LazyLock::new(Mutex::default);

fn ask(v: &mut Viewer, req: &Value) -> Result<Value> {
    writeln!(v.input, "{req}")?;
    v.input.flush()?;
    reply(v)
}

/// The next answer from the viewer (Blender's own messages are skipped).
fn reply(v: &mut Viewer) -> Result<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        ensure!(v.output.read_line(&mut line)? > 0, "Blender closed the live viewer.");
        if let Some(j) = line.trim_end().strip_prefix("@@") {
            let r: Value = serde_json::from_str(j)?;
            if let Some(e) = r["error"].as_str() {
                bail!("Blender: {e}");
            }
            return Ok(r);
        }
    }
}

fn open(blender: &Path, film: &Path, shot: &str, tools_env: &BTreeMap<String, String>) -> Result<Arc<Mutex<Viewer>>> {
    let key = (film.to_path_buf(), shot.to_owned());
    if let Some(v) = OPEN.lock().unwrap().get(&key).cloned()
        && matches!(v.lock().unwrap().child.try_wait(), Ok(None))
    {
        return Ok(v);
    }
    // Plain paths only: Blender reads the app's \\?\ form ("//") as "next to the scene".
    let blend = PathBuf::from(crate::library::display(&film.join(shot)));
    ensure!(blend.is_file() && shot.starts_with("shots/") && shot.ends_with(".blend"), "That isn't one of this film's shots.");
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("live.py"), LIVE)?;
    fs::write(dir.path().join("shots.py"), BRIDGE)?;
    let script = dir.path().join("live.py");
    let python = blender.file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("python"));
    let args: Vec<OsString> = if python {
        vec![script.into(), blend.clone().into()]
    } else {
        vec!["-b".into(), blend.clone().into(), "--python".into(), script.into()]
    };
    let mut env = rw_agents::harness::environment();
    env.extend(tools_env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
    let mut child = OwnedProcess::spawn(blender, &args, film, &env).context("Blender could not be started")?;
    let input = child.stdin.take().context("no Blender input")?;
    let output = BufReader::new(child.stdout.take().context("no Blender output")?);
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut err, &mut std::io::sink());
        });
    }
    let mut v = Viewer { child, input, output, _dir: dir, seq: 0 };
    // Blender says "ready" once the shot is open.
    reply(&mut v).context("Blender didn't open the shot")?;
    let v = Arc::new(Mutex::new(v));
    OPEN.lock().unwrap().insert(key, Arc::clone(&v));
    Ok(v)
}

/// Send a request to the shot's live viewer (opening it if needed). For "frame", the frame is
/// written into the film's work/.live folder and its path (relative to the film) is returned.
pub fn request(blender: &Path, film: &Path, shot: &str, tools_env: &BTreeMap<String, String>, mut req: Value) -> Result<Value> {
    let cmd = req["cmd"].as_str().unwrap_or("").to_owned();
    ensure!(["frame", "boxes", "path", "move", "edits", "inspect", "save"].contains(&cmd.as_str()), "That isn't a viewer request.");
    let v = open(blender, film, shot, tools_env)?;
    let mut g = v.lock().unwrap();
    if cmd == "frame" {
        let dir = film.join("work").join(".live");
        fs::create_dir_all(&dir)?;
        g.seq += 1;
        let name = format!("frame-{}.jpg", g.seq);
        // Keep only the last few frames.
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.strip_prefix("frame-").and_then(|x| x.strip_suffix(".jpg")).and_then(|x| x.parse::<u64>().ok()).is_some_and(|k| k + 4 < g.seq) {
                let _ = fs::remove_file(e.path());
            }
        }
        req["out"] = json!(crate::library::display(&dir.join(&name)).replace('\\', "/"));
        ask(&mut g, &req)?;
        return Ok(json!({ "file": format!("work/.live/{name}") }));
    }
    if cmd == "save" {
        // Keep the scene as it was, as any edit does.
        let blend = film.join(shot);
        let stem = blend.file_stem().and_then(|s| s.to_str()).unwrap_or("shot").to_owned();
        let versions = film.join("shots").join(".versions");
        fs::create_dir_all(&versions)?;
        let n = (1..).find(|n| !versions.join(format!("{stem}-{n}.blend")).exists()).unwrap();
        fs::copy(&blend, versions.join(format!("{stem}-{n}.blend")))?;
    }
    ask(&mut g, &req)
}

/// Close a shot's live viewer (unsaved changes are dropped).
pub fn close(film: &Path, shot: &str) {
    if let Some(v) = OPEN.lock().unwrap().remove(&(film.to_path_buf(), shot.to_owned())) {
        let mut g = v.lock().unwrap();
        let _ = writeln!(g.input, "{}", json!({"cmd": "quit"}));
        let _ = g.child.terminate();
    }
}

#[cfg(test)]
mod real {
    /// RW_BLENDER=<blender.exe> RW_SHOT=<a .blend with Title and Logo> cargo test -p rw-studio real_live_viewer -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_live_viewer() {
        let blender = std::path::PathBuf::from(std::env::var("RW_BLENDER").unwrap());
        let dir = tempfile::tempdir().unwrap();
        // The app keeps film folders in the \\?\ form; Blender must get plain paths.
        let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", dir.path().display()));
        let film = verbatim.as_path();
        std::fs::create_dir_all(film.join("shots")).unwrap();
        std::fs::copy(std::env::var("RW_SHOT").unwrap(), film.join("shots/title-card.blend")).unwrap();
        let shot = "shots/title-card.blend";
        let env = std::collections::BTreeMap::new();
        let t = std::time::Instant::now();
        let f = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "frame", "frame": 48, "width": 960})).unwrap();
        println!("first frame {:?} in {:?}", f, t.elapsed());
        let t = std::time::Instant::now();
        let f2 = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "frame", "frame": 24, "width": 960})).unwrap();
        println!("next frame {:?} in {:?} ({} bytes)", f2, t.elapsed(), std::fs::metadata(film.join(f2["file"].as_str().unwrap())).unwrap().len());
        let b = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "boxes", "frame": 24})).unwrap();
        println!("boxes {}", b);
        let m = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "move", "object": "Logo", "frame": 24, "to": [0.8, 0.2]})).unwrap();
        println!("move {}", m);
        let i = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "inspect"})).unwrap();
        println!("layers {:?}", i["objects"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap()).collect::<Vec<_>>());
        let s = super::request(&blender, film, shot, &env, serde_json::json!({"cmd": "save"})).unwrap();
        println!("save {} versions {:?}", s, std::fs::read_dir(film.join("shots/.versions")).unwrap().count());
        super::close(film, shot);
    }
}
