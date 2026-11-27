//! The interface's film flow end to end, headless: the same rw-studio calls
//! the app's Tauri commands make (app/src-tauri/src/studio.rs and jobs.rs
//! wrap these one to one), against the real engine. No window, no audio.
//!
//! 1. New film: a project and a film whose brief.md holds a short brief.
//! 2. Make it with Codex and the script review gate on: it stops for review.
//! 3. Read the script as the review area does; approve; make: the film.
//! 4. Edit one line (set_sentence_text); approve (the gate is refreshed on
//!    the changed script); make, and Stop it while the narrator works;
//!    make again: only the edited scene is voiced and rendered again.
//! 5. Undo the edit, approve, make: the first film's bytes come back.
//! 6. Poster frame, a byte-range read of the film, a note.
//!
//! Usage: cargo run -p rw-studio --example film_e2e -- --root DIR --out FILE.json
use rw_studio::{
    edit, intake, library, make, media, notes, script,
    tools::{self, Places},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, UNIX_EPOCH},
};

const BRIEF: &str = "Make a three-scene narrated film called The Morning Count. It is for a stockroom lead who starts each day by counting the shelves. Use three scenes in the order below. Give each scene exactly one short, complete narration sentence, with the quoted wording. Do not add an introduction, an outro, statistics, or a call to action.

s01. Open with a title card. Eyebrow: STOCKROOM. Title: The Morning Count. Narration: “Every morning starts with a count.”
s02. Use a statement card that highlights the phrase “empty hooks”. Narration: “The empty hooks show what sold yesterday.”
s03. Close with a title card. Eyebrow: BEFORE OPENING. Title: Fill what sold. Narration: “Fill what sold before the doors open.”

Keep the cards legible. Use only the motion parameters accepted by the supplied schemas.";

const EDITED: &str = "The empty hooks show what sold out yesterday.";

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn hashes(film: &Path) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let mut files = vec![film.join("out").join("film.mp4")];
    for sub in ["render", "voice/scenes"] {
        if let Ok(rd) = fs::read_dir(film.join(sub)) {
            let mut list: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "mp4" || x == "wav")).collect();
            list.sort();
            files.extend(list);
        }
    }
    for f in files {
        if let (Some(sha), Ok(meta)) = (script::file_sha256(&f), fs::metadata(&f)) {
            let rel = f.strip_prefix(film).unwrap_or(&f).to_string_lossy().replace('\\', "/");
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
            out.insert(rel, json!({ "sha256": sha, "bytes": meta.len(), "mtime_ns": mtime }));
        }
    }
    out
}

fn compare(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> Value {
    let mut out = serde_json::Map::new();
    for (k, a) in after {
        let b = before.get(k);
        out.insert(
            k.clone(),
            json!({
                "same_sha256": b.is_some_and(|b| b["sha256"] == a["sha256"]),
                "same_mtime": b.is_some_and(|b| b["mtime_ns"] == a["mtime_ns"]),
                "sha256": a["sha256"],
            }),
        );
    }
    Value::Object(out)
}

/// Child processes of a process, by image name and id (PowerShell, no window).
fn children(pid: u32) -> Vec<(u32, String)> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &format!("Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}' | ForEach-Object {{ \"$($_.ProcessId) $($_.Name)\" }}")]);
    make::hide(&mut cmd);
    let out = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.lines().filter_map(|l| l.trim().split_once(' ').and_then(|(p, n)| Some((p.parse().ok()?, n.to_owned())))).collect()
}
fn alive(pid: u32) -> bool {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &format!("if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ 'yes' }}")]);
    make::hide(&mut cmd);
    cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).contains("yes")).unwrap_or(false)
}

struct Run {
    view: make::JobView,
    seconds: f64,
    texts: Vec<String>,
    stopped: Option<Value>,
}

/// One make job, as the app runs it. `stop_on` stops it when the view reaches that stage.
fn run_make(tools: &tools::Tools, film: &Path, n: u32, stop_on: Option<&str>) -> Run {
    let req = make::Request { film: film.to_path_buf(), provider: make::Provider::Codex, review: make::Review::Stop, writer: make::Writer::default() };
    let t = Instant::now();
    let running = make::start(tools, &req, format!("job-{n}")).expect("start rw film make");
    let stopper = running.stopper();
    let tracker = running.tracker();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The app's one-second tick (finish times, the script finishing before the engine says so).
    let ticker = {
        let (tracker, done) = (tracker.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Ok(mut t) = tracker.lock() {
                    t.tick();
                }
            }
        })
    };
    let mut texts: Vec<String> = Vec::new();
    let mut stopped = None;
    let view = running.run(|v| {
        if texts.last() != Some(&v.text) && !v.text.starts_with("Rendering scene") {
            println!("  [{:>6.1}s] {:<9} {:>3.0}%  {}", v.seconds, v.stage, v.fraction * 100.0, v.text);
            texts.push(v.text.clone());
        }
        if stopped.is_none() && stop_on.is_some_and(|s| v.stage == s && v.text.starts_with("Voicing line")) {
            let pid = stopper.pid().unwrap_or(0);
            let kids = children(pid);
            println!("  stopping rw.exe {pid} during the narrator; children: {kids:?}");
            let outcome = stopper.stop().map_err(|e| e.detail);
            stopped = Some(json!({ "rw_pid": pid, "stop": format!("{outcome:?}"), "children": kids.iter().map(|(p, n)| json!({"pid": p, "exe": n})).collect::<Vec<_>>(), "at_seconds": v.seconds }));
        }
    });
    done.store(true, std::sync::atomic::Ordering::Release);
    let _ = ticker.join();
    if let Some(s) = stopped.as_mut() {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let gone: Vec<Value> = s["children"].as_array().unwrap().iter().map(|c| json!({"pid": c["pid"], "exe": c["exe"], "gone_within_3s": !alive(c["pid"].as_u64().unwrap() as u32)})).collect();
        s["children"] = json!(gone);
        s["rw_gone"] = json!(!alive(s["rw_pid"].as_u64().unwrap() as u32));
    }
    Run { seconds: (t.elapsed().as_secs_f64() * 1000.0).round() / 1000.0, view, texts, stopped }
}

fn summary(r: &Run) -> Value {
    json!({
        "state": r.view.state, "wall_seconds": r.seconds, "engine_seconds": r.view.stage_seconds,
        "rendered": r.view.rendered, "skipped": r.view.skipped,
        "takes_voiced": r.view.takes_voiced, "takes_reused": r.view.takes_reused,
        "tokens": r.view.tokens, "device": r.view.device, "duration": r.view.duration,
        "progress_texts": r.texts, "error": r.view.error, "log": r.view.log, "stopped": r.stopped,
    })
}

fn main() {
    let root = PathBuf::from(arg("--root").expect("--root DIR"));
    let out = PathBuf::from(arg("--out").expect("--out FILE"));
    let started = Instant::now();
    let mut report = serde_json::Map::new();

    // The settings function the app calls before it runs anything.
    let places = Places::from_env(None, None);
    let found = tools::report(&places);
    for f in &found {
        println!("{:<8} {}  ({})", f.key, f.path.as_deref().unwrap_or("MISSING"), f.from.unwrap_or("-"));
    }
    let tools = tools::resolve(&places).unwrap_or_else(|e| panic!("{}: {} {}", e.title, e.detail, e.fix));
    report.insert(
        "engine".into(),
        json!(found.iter().map(|f| (f.key.to_string(), json!({"path": f.path, "from": f.from, "sha256": f.path.as_ref().filter(|_| f.key != "weights").and_then(|p| script::file_sha256(Path::new(p)))}))).collect::<serde_json::Map<_, _>>()),
    );

    // 1. New film (Library): a project, the brief written into the film folder.
    let _ = library::new_project(&root, "UI slice 2", Some("c2"));
    let film = library::new_film_with_brief(&root, Some("UI slice 2"), "The Morning Count", Some(BRIEF)).expect("new film");
    let dir = intake::film_dir(&root, &film.path).expect("film inside the Library");
    report.insert("film".into(), json!({"path": film.path, "brief_sha256": script::file_sha256(&dir.join("brief.md"))}));
    println!("film: {}", film.path);

    // 2. Make with Codex, review gate on.
    println!("make 1 (script, stops for review)");
    let r1 = run_make(&tools, &dir, 1, None);
    assert_eq!(r1.view.state, "awaiting_review", "{:?}", r1.view.error);
    assert!(!dir.join("voice").join("scenes").exists() && !dir.join("out").exists(), "nothing voiced before approval");
    report.insert("make_1_script_review".into(), summary(&r1));

    // 3. The review area's view of the script.
    let rv = script::review_dir(&dir).unwrap();
    println!("script: {:?}, {} words, {:.1} s ({})", rv.title, rv.words, rv.seconds, if rv.estimated { "estimated" } else { "measured" });
    for s in &rv.scenes {
        for l in &s.lines {
            println!("  {} {:?} {:<50} {:.2} s", s.id, l.id, l.text, l.seconds);
        }
    }
    report.insert("review_before_voice".into(), serde_json::to_value(&rv).unwrap());
    let t = Instant::now();
    let how = edit::approve_reviewed(&tools, &dir, script::review_dir(&dir).unwrap().reviewed_script_sha256.as_deref().unwrap()).expect("approve");
    report.insert("approve_1".into(), json!({"result": how, "seconds": t.elapsed().as_secs_f64()}));
    println!("approved: {how:?}");
    println!("make 2 (voice, render, join)");
    let r2 = run_make(&tools, &dir, 2, None);
    assert_eq!(r2.view.state, "done", "{:?}", r2.view.error);
    let first = hashes(&dir);
    report.insert("make_2_film".into(), summary(&r2));
    report.insert("hashes_after_make_2".into(), json!(first));
    let rv2 = script::review_dir(&dir).unwrap();
    report.insert("review_after_voice".into(), json!({"seconds": rv2.seconds, "estimated": rv2.estimated, "scenes": rv2.scenes.iter().map(|s| json!({"id": s.id, "seconds": s.seconds, "estimated": s.estimated})).collect::<Vec<_>>()}));

    // 4. Edit one line, approve, make (stopped during the narrator), make again.
    let scene = rv.scenes.get(1).expect("a second scene");
    let line = scene.lines[0].id.clone().expect("sentence ids");
    let t = Instant::now();
    edit::set_line(&tools.rw, &dir, &scene.id, &line, EDITED).expect("set line");
    let edit_s = t.elapsed().as_secs_f64();
    let rv3 = script::review_dir(&dir).unwrap();
    println!("edited {} {line}: {} change(s) since approval, gate {}", scene.id, rv3.changes, rv3.gate.state);
    let undo_label = edit::undo_state(&dir).undo;
    let t = Instant::now();
    let how = edit::approve_reviewed(&tools, &dir, script::review_dir(&dir).unwrap().reviewed_script_sha256.as_deref().unwrap()).expect("approve the edit");
    report.insert(
        "edit".into(),
        json!({"scene": scene.id, "sentence": line, "from": scene.lines[0].text, "to": EDITED, "rw_edit_seconds": edit_s,
               "changes_since_approval": rv3.changes, "gate_after_edit": rv3.gate.state, "undo_menu": undo_label,
               "approve": how, "approve_seconds": t.elapsed().as_secs_f64()}),
    );
    println!("make 3 (stopped while the narrator works)");
    let r3 = run_make(&tools, &dir, 3, Some("voice"));
    assert_eq!(r3.view.state, "cancelled");
    report.insert("make_3_stopped".into(), summary(&r3));
    println!("make 4 (only the edited scene)");
    let r4 = run_make(&tools, &dir, 4, None);
    assert_eq!(r4.view.state, "done", "{:?}", r4.view.error);
    let second = hashes(&dir);
    report.insert("make_4_after_edit".into(), summary(&r4));
    report.insert("compare_after_edit".into(), compare(&first, &second));

    // 5. Undo the approval, then the line edit. The original film can be made again.
    edit::undo(&tools.rw, &dir).expect("undo the edited draft approval");
    let t = Instant::now();
    let undone = edit::undo(&tools.rw, &dir).expect("undo");
    let after_undo = script::review_dir(&dir).unwrap().scenes[1].lines[0].text.clone();
    let redo_label = edit::undo_state(&dir).redo;
    let redone = edit::redo(&tools.rw, &dir).expect("redo");
    let after_redo = script::review_dir(&dir).unwrap().scenes[1].lines[0].text.clone();
    let undone2 = edit::undo(&tools.rw, &dir).expect("undo again");
    let undo_s = t.elapsed().as_secs_f64();
    let how = edit::approve_reviewed(&tools, &dir, script::review_dir(&dir).unwrap().reviewed_script_sha256.as_deref().unwrap()).expect("approve the undo");
    println!("{undone:?} / {redone:?} / {undone2:?}; make 5");
    let r5 = run_make(&tools, &dir, 5, None);
    assert_eq!(r5.view.state, "done", "{:?}", r5.view.error);
    let third = hashes(&dir);
    report.insert(
        "undo".into(),
        json!({"undo": undone, "text_after_undo": after_undo, "redo_menu": redo_label, "redo": redone, "text_after_redo": after_redo,
               "undo_again": undone2, "three_commands_seconds": undo_s, "approve": how, "make_5": summary(&r5),
               "film_matches_first_film": third.get("out/film.mp4").map(|v| &v["sha256"]) == first.get("out/film.mp4").map(|v| &v["sha256"]),
               "compare_to_first": compare(&first, &third)}),
    );

    // 6. Poster frame, a range read as the player makes it, a pinned note.
    let t = Instant::now();
    let poster = media::poster(&dir, &tools.ffmpeg).expect("poster");
    let poster_s = t.elapsed().as_secs_f64();
    let cached = media::poster(&dir, &tools.ffmpeg).expect("poster again");
    let a = media::answer(&root, &dir.join("out").join("film.mp4"), Some("bytes=0-65535")).expect("range read");
    let outside = media::answer(&root, &tools.ffmpeg, None).is_err();
    let n = notes::add(&root, &film.path, 2.0, "Hold the title a beat longer").expect("note");
    report.insert(
        "media".into(),
        json!({"poster": poster, "poster_seconds": poster_s, "poster_cached_same": cached.as_ref().map(|c| c.modified_ms) == poster.as_ref().map(|p| p.modified_ms),
               "range": {"status": a.status, "span": a.span, "total": a.total}, "outside_library_refused": outside,
               "film_media": media::film_media(&dir), "notes": n}),
    );
    report.insert("total_seconds".into(), json!(started.elapsed().as_secs_f64()));
    fs::write(&out, serde_json::to_vec_pretty(&Value::Object(report)).unwrap()).unwrap();
    println!("wrote {}", out.display());
}
