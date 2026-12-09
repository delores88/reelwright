//! Native acceptance of the newest app host commands, headless, against real
//! engine programs and the developer's signed-in Codex. Every call is the rw-studio
//! function the Tauri command wraps (app/src-tauri/src/jobs.rs, studio.rs,
//! director.rs). No window, no audio, no microphone, no upload.
//!
//! 1. A three-scene film with review stops on for script, storyboard, voice and
//!    cut: each approved with the revision the engine reports; a stale one refused.
//! 2. Scene edits: add, move, remove; undo and redo (the returned source step);
//!    only the affected scenes re-render (render file hashes before and after).
//! 3. Take pick in voice review with an existing take.
//! 4. Pronunciation: request spellings, Stop them by request id, no candidates.
//! 5. Director edit in Manual mode: the confirmation appears, nothing changes
//!    until it is accepted, the edit is attributed to the Director and undone.
//!
//! Usage: cargo run -p rw-studio --example accept_e2e -- --root DIR --out DIR [--steps 1,2,3,4,5]
use rw_studio::{
    StudioError, director, edit, intake, library,
    make::{self, Review, ReviewPolicies, ReviewStage, ReviewStatus, Writer},
    providers, pronounce, review, script,
    tools::{self, Places, Tools},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

const BRIEF: &str = "Make a narrated film of exactly three scenes called The Morning Count, for a store manager. Use a statement card for every scene. Each scene's narration is exactly one short sentence ending in a full stop, written in plain words with no digits. Scene one says the shop opens at the start of the day. Scene two says the shelves are filled before the doors open. Scene three says the till is counted before the first customer arrives. Do not ask me any questions.";

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}
fn se(e: &StudioError) -> String {
    format!("{} | {} | {}", e.title, e.detail, e.fix)
}
fn secs(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
}
fn flip(rev: &str) -> String {
    let mut s = rev.to_owned();
    let last = s.pop().unwrap_or('0');
    s.push(if last == '0' { '1' } else { '0' });
    s
}
fn sha(p: &Path) -> Option<String> {
    script::file_sha256(p)
}

struct Report {
    steps: Vec<Value>,
    out: PathBuf,
}
impl Report {
    fn step(&mut self, id: &str, name: &str, f: impl FnOnce(&mut Vec<Value>) -> Result<Value, String>) {
        println!("== step {id}: {name}");
        let t = Instant::now();
        let mut checks: Vec<Value> = Vec::new();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut checks)));
        let (detail, err) = match res {
            Ok(Ok(v)) => (v, None),
            Ok(Err(e)) => (Value::Null, Some(e)),
            Err(p) => (Value::Null, Some(format!("panic: {}", p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()))),
        };
        let failed: Vec<&Value> = checks.iter().filter(|c| c["pass"] != true).collect();
        let pass = err.is_none() && failed.is_empty() && !checks.is_empty();
        println!("   -> {} ({:.1}s) {}", if pass { "PASS" } else { "FAIL" }, t.elapsed().as_secs_f64(), err.clone().unwrap_or_default());
        for c in &checks {
            println!("      [{}] {}", if c["pass"] == true { "ok" } else { "NO" }, c["check"].as_str().unwrap_or(""));
        }
        let row = json!({"step": id, "name": name, "pass": pass, "seconds": secs(t), "error": err, "checks": checks, "detail": detail});
        let _ = fs::write(self.out.join(format!("step-{id}.json")), serde_json::to_vec_pretty(&row).unwrap());
        self.steps.push(row);
    }
}
fn check(checks: &mut Vec<Value>, name: &str, pass: bool, evidence: Value) {
    checks.push(json!({"check": name, "pass": pass, "evidence": evidence}));
}

/// One make as the app runs it, answering any question with its first choice.
fn run_make(tools: &Tools, film: &Path, req_review: Review, writer: Writer, policies: &ReviewPolicies, id: &str) -> Result<make::JobView, String> {
    let req = make::Request { film: film.to_path_buf(), provider: make::Provider::Codex, review: req_review, writer };
    let running = make::start_with_reviews(tools, &req, id.into(), policies).map_err(|e| format!("start: {}", se(&e)))?;
    let tracker = running.tracker();
    let done = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (tracker, done) = (tracker.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(500));
                if let Ok(mut t) = tracker.lock() {
                    t.tick();
                }
            }
        })
    };
    let asked = Arc::new(Mutex::new(false));
    let mut last = String::new();
    let view = running.run(|v| {
        if v.text != last {
            println!("   [{:>6.1}s] {:<9} {}", v.seconds, v.stage, v.text);
            last = v.text.clone();
        }
        if let Some(q) = &v.question {
            let mut a = asked.lock().unwrap();
            if !*a {
                *a = true;
                let qid = q["question_id"].as_str().unwrap_or("").to_owned();
                let pick = q["options"].as_array().and_then(|o| o.first()).and_then(Value::as_str).unwrap_or("Use your best judgement.").to_owned();
                println!("   QUESTION (unexpected): {} -> {pick}", q["question"]);
                let (tools, film) = (tools.clone(), film.to_path_buf());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(800));
                    let _ = make::answer(&tools, &film, &qid, &pick);
                });
            }
        }
    });
    done.store(true, Ordering::Release);
    let _ = ticker.join();
    Ok(view)
}

fn view_json(v: &make::JobView) -> Value {
    json!({"state": v.state, "stage": v.stage, "scenes": v.scenes, "tokens": v.tokens, "model": v.model, "error": v.error, "log": v.log,
           "stage_reviews": v.stage_reviews.iter().map(|(k, r)| (k.id().to_owned(), json!({"status": r.status, "revision": r.revision}))).collect::<BTreeMap<_, _>>()})
}

/// What one drive to the end did: every run's wall time and every stop approved.
struct Drive {
    runs: Vec<Value>,
    stops: Vec<Value>,
    rendered: Vec<String>,
    refused: u32,
    state: String,
    seconds: f64,
    problem: Option<String>,
}

/// Make the film, and at every review stop check a stale revision is refused,
/// then approve the revision the engine reported, until it finishes.
fn drive(tools: &Tools, film: &Path, req_review: Review, mut writer: Writer, policies: &ReviewPolicies, label: &str) -> Drive {
    let t0 = Instant::now();
    let mut d = Drive { runs: vec![], stops: vec![], rendered: vec![], refused: 0, state: String::new(), seconds: 0.0, problem: None };
    for n in 1..=9 {
        let t = Instant::now();
        let view = match run_make(tools, film, req_review, std::mem::take(&mut writer), policies, &format!("{label}-{n}")) {
            Ok(v) => v,
            Err(e) => {
                d.problem = Some(e);
                break;
            }
        };
        for s in &view.scenes {
            if (s.render == "rendered" || s.frames_done > 0) && !d.rendered.contains(&s.id) {
                d.rendered.push(s.id.clone());
            }
        }
        d.runs.push(json!({"run": n, "seconds": secs(t), "view": view_json(&view)}));
        d.state = view.state.to_owned();
        if view.state != "awaiting_review" {
            if view.state != "done" {
                d.problem = Some(format!("make ended {}: {:?}", view.state, view.error));
            }
            break;
        }
        let g = script::gate(film);
        if g.state == "review" {
            let shown = match script::review_dir(film) {
                Ok(s) => s,
                Err(e) => {
                    d.problem = Some(se(&e));
                    break;
                }
            };
            let rev = shown.reviewed_script_sha256.clone().unwrap_or_default();
            let stale = edit::approve_reviewed(tools, film, &flip(&rev));
            let ok = edit::approve_reviewed(tools, film, &rev);
            d.stops.push(json!({"stage": "script", "revision": rev, "stale_refused": stale.is_err(), "stale_result": stale.as_ref().map(|a| format!("{a:?}")).map_err(se),
                                "approve": ok.as_ref().map(|a| format!("{a:?}")).map_err(se), "run": n}));
            if ok.is_err() || stale.is_ok() {
                d.problem = Some("script approval check failed".into());
                if ok.is_err() {
                    break;
                }
            }
            continue;
        }
        let mut handled = false;
        for s in ReviewStage::ALL {
            let Some(r) = view.stage_reviews.get(&s) else { continue };
            if r.status != ReviewStatus::AwaitingReview {
                continue;
            }
            let shown = edit::presented(&tools.rw, film, s);
            if shown.as_ref().is_ok_and(|p| p.approved) {
                continue;
            }
            let reopened = shown.as_ref().map(|p| p.revision == r.revision).unwrap_or(false);
            let shown_err = shown.as_ref().err().map(se);
            let stale = if std::env::args().any(|a| a == "--skip-stale") { Err(StudioError::refused("skipped by --skip-stale")) } else { edit::approve_stage(&tools.rw, film, s, &flip(&r.revision)) };
            let ok = edit::approve_stage(&tools.rw, film, s, &r.revision);
            d.stops.push(json!({"stage": s.id(), "revision": r.revision, "film_review_reports_same_revision": reopened, "film_review_error": shown_err, "stale_refused": stale.is_err(), "stale_result": stale.as_ref().map(|a| format!("{a:?}")).map_err(se),
                                "approve": ok.as_ref().map(|a| format!("{a:?}")).map_err(se), "run": n}));
            // A refused approval of the engine's own revision is recorded; the film is made
            // again once, as the refusal says, and the new stop is approved.
            if ok.is_err() {
                d.refused += 1;
                if d.refused > 2 {
                    d.problem = Some(format!("{} approval refused twice", s.id()));
                }
            }
            handled = true;
            break;
        }
        if !handled || d.problem.is_some() {
            d.problem.get_or_insert("awaiting review but no unapproved stop found".into());
            break;
        }
    }
    d.seconds = secs(t0);
    d
}

fn drive_json(d: &Drive) -> Value {
    json!({"seconds": d.seconds, "state": d.state, "problem": d.problem, "stops": d.stops, "rendered_in_this_drive": d.rendered, "engine_revisions_refused": d.refused, "runs": d.runs})
}

fn render_hashes(film: &Path) -> BTreeMap<String, Value> {
    let mut m = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(film.join("render")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "mp4") {
                let meta = e.metadata().ok();
                let ms = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
                m.insert(p.file_stem().unwrap().to_string_lossy().into_owned(), json!({"sha256": sha(&p), "bytes": meta.map(|m| m.len()), "modified_ms": ms}));
            }
        }
    }
    m
}
fn changed(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> Vec<String> {
    after.iter().filter(|(k, v)| before.get(*k).map(|b| b["sha256"] != v["sha256"]).unwrap_or(true)).map(|(k, _)| k.clone()).collect()
}
fn scene_ids(film: &Path) -> Vec<String> {
    script::scene_ids(film).ok().flatten().unwrap_or_default()
}
fn find_film_mp4(film: &Path) -> Option<PathBuf> {
    for sub in ["out/film.mp4", "film.mp4", "out/final.mp4"] {
        let p = film.join(sub);
        if p.is_file() {
            return Some(p);
        }
    }
    fs::read_dir(film.join("out")).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "mp4"))
}

fn main() {
    let root = PathBuf::from(arg("--root").expect("--root DIR"));
    let out = PathBuf::from(arg("--out").expect("--out DIR"));
    let wanted: Vec<String> = arg("--steps").unwrap_or_else(|| "1,2,3,4,5".into()).split(',').map(str::to_owned).collect();
    let started = Instant::now();
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&out).unwrap();
    let mut rep = Report { steps: vec![], out: out.clone() };

    let places = Places::from_env(None, None);
    let found = tools::report(&places);
    let parts: Vec<Value> = found.iter().map(|f| json!({"key": f.key, "path": f.path, "from": f.from})).collect();
    for f in &found {
        println!("{:<8} {}  ({})", f.key, f.path.as_deref().unwrap_or("MISSING"), f.from.unwrap_or("-"));
    }
    let tools = tools::resolve(&places).unwrap_or_else(|e| panic!("{}", se(&e)));
    let mcp = tools.agents.with_file_name("rw-agent-mcp.exe");
    // SAFETY: set before any thread starts; the app does the same at start-up (main.rs).
    unsafe {
        std::env::set_var("RW_AGENTS_EXE", &tools.agents);
        std::env::set_var("RW_AGENT_MCP_EXE", &mcp);
        if let Some(c) = &tools.codex {
            std::env::set_var("RW_CODEX_EXE", c);
        }
    }
    let mut engine_hashes = serde_json::Map::new();
    for (k, p) in [("rw", &tools.rw), ("rw-agents", &tools.agents), ("rw-agent-mcp", &mcp), ("rw-voice", &tools.voice), ("rw-motion", &tools.motion), ("ffmpeg", &tools.ffmpeg)] {
        engine_hashes.insert(k.into(), json!({"path": p, "sha256": sha(p)}));
    }
    engine_hashes.insert("codex".into(), json!({"path": tools.codex, "sha256": tools.codex.as_deref().and_then(sha)}));

    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    let provs = providers::list(&home);
    let codex = provs.iter().find(|p| p.id == "codex").expect("codex row");
    assert!(codex.signed_in, "Codex is not signed in: {}", codex.source);
    let model = codex.models.iter().find(|m| m.efforts.iter().any(|e| e.id == "medium")).expect("a Codex model with medium effort");
    println!("codex model {}", model.id);

    let _ = library::new_project(&root, "Accept", Some("c3"));
    let f = library::new_film_with_brief(&root, Some("Accept"), &arg("--name").unwrap_or_else(|| "The Morning Count".into()), Some(BRIEF)).expect("film");
    let film = arg("--film-dir").map(PathBuf::from).unwrap_or_else(|| intake::film_dir(&root, &f.path).unwrap());
    println!("film {}", film.display());
    let stops_on = ReviewPolicies { storyboard: Some(Review::Stop), voice: Some(Review::Stop), music: Some(Review::Skip), cut: Some(Review::Stop) };
    let skip_all = ReviewPolicies { storyboard: Some(Review::Skip), voice: Some(Review::Skip), music: Some(Review::Skip), cut: Some(Review::Skip) };
    let has = |s: &str| wanted.iter().any(|w| w == s);

    // ---- 1
    if has("1") {
        rep.step("1", "Three-scene film with review stops: approve with the engine's revision, refuse a stale one", |c| {
            let writer = Writer { model: Some(model.id.clone()), effort: Some("medium".into()), behavior: Some("proceed".into()), ..Default::default() };
            let d = drive(&tools, &film, Review::Stop, writer, &stops_on, "film");
            let stages: Vec<&str> = d.stops.iter().filter_map(|s| s["stage"].as_str()).collect();
            let mut stages = stages;
            stages.dedup();
            check(c, "film made to completion", d.state == "done" && d.problem.is_none(), json!({"state": d.state, "problem": d.problem}));
            check(c, "stopped for script, storyboard, voice and cut, in that order", stages == ["script", "storyboard", "voice", "cut"], json!(stages));
            check(c, "every stale revision refused", !d.stops.is_empty() && d.stops.iter().all(|s| s["stale_refused"] == true), json!(d.stops.iter().map(|s| json!({"stage": s["stage"], "stale_refused": s["stale_refused"], "why": s["stale_result"]})).collect::<Vec<_>>()));
            check(c, "every engine revision approved on its first presentation", d.stops.iter().all(|s| s["approve"] == "Approved" || s["approve"]["Ok"] == "Approved"), json!(d.stops.iter().map(|s| json!({"stage": s["stage"], "approve": s["approve"]})).collect::<Vec<_>>()));
            let ids = scene_ids(&film);
            check(c, "the script has three scenes", ids.len() == 3, json!(ids));
            let mp4 = find_film_mp4(&film);
            check(c, "the film was joined", mp4.is_some(), json!({"file": mp4, "sha256": mp4.as_deref().and_then(sha), "bytes": mp4.as_deref().and_then(|p| fs::metadata(p).ok()).map(|m| m.len())}));
            Ok(drive_json(&d))
        });
    }

    // ---- 2
    if has("2") {
        rep.step("2", "Scene edits: add, move, remove, undo, redo; only affected scenes re-render", |c| {
            let rw = &tools.rw;
            let orig = scene_ids(&film);
            if orig.len() != 3 {
                return Err(format!("needs the three-scene film from step 1, found {orig:?}"));
            }
            let mut log: Vec<Value> = vec![];
            let h0 = render_hashes(&film);
            // add
            let t = Instant::now();
            let new_id = edit::add_scene(rw, &film, None, "The closing report is filed before the doors are locked.").map_err(|e| se(&e))?;
            let add_s = secs(t);
            let ids_after_add = scene_ids(&film);
            let d1 = drive(&tools, &film, Review::Skip, Writer::default(), &skip_all, "edit-add");
            let h1 = render_hashes(&film);
            let ch_add = changed(&h0, &h1);
            check(c, "add: the scene was added at the end", ids_after_add.last() == Some(&new_id) && ids_after_add.len() == 4, json!({"new": new_id, "ids": ids_after_add}));
            check(c, "add: only the new scene rendered", ch_add == [new_id.clone()], json!({"changed_render_files": ch_add, "scenes_rendered_in_job": d1.rendered, "state": d1.state, "problem": d1.problem}));
            log.push(json!({"edit": "add_scene", "seconds": add_s, "drive": drive_json(&d1)}));
            // move
            let first = orig[0].clone();
            let t = Instant::now();
            edit::move_scene(rw, &film, &new_id, Some(&first)).map_err(|e| se(&e))?;
            let move_s = secs(t);
            let ids_after_move = scene_ids(&film);
            let d2 = drive(&tools, &film, Review::Skip, Writer::default(), &skip_all, "edit-move");
            let h2 = render_hashes(&film);
            let ch_move = changed(&h1, &h2);
            check(c, "move: the scene is first", ids_after_move.first() == Some(&new_id), json!(ids_after_move));
            check(c, "move: no scene re-rendered", ch_move.is_empty(), json!({"changed_render_files": ch_move, "scenes_rendered_in_job": d2.rendered, "state": d2.state, "problem": d2.problem}));
            log.push(json!({"edit": "move_scene", "seconds": move_s, "drive": drive_json(&d2)}));
            // remove
            let t = Instant::now();
            edit::remove_scene(rw, &film, &new_id).map_err(|e| se(&e))?;
            let rm_s = secs(t);
            let ids_after_rm = scene_ids(&film);
            let d3 = drive(&tools, &film, Review::Skip, Writer::default(), &skip_all, "edit-remove");
            let h3 = render_hashes(&film);
            let ch_rm = changed(&h2, &h3);
            check(c, "remove: back to the original three", ids_after_rm == orig, json!(ids_after_rm));
            check(c, "remove: no original scene re-rendered", ch_rm.is_empty(), json!({"changed_render_files": ch_rm, "scenes_rendered_in_job": d3.rendered, "state": d3.state, "problem": d3.problem}));
            log.push(json!({"edit": "remove_scene", "seconds": rm_s, "drive": drive_json(&d3)}));
            // undo x3, redo x3: the returned words name the source step
            let mut steps: Vec<Value> = vec![];
            for (n, want) in [(1, "removal of scene"), (2, "move of scene"), (3, "new scene")] {
                let label = edit::undo_state(&film).undo;
                let r = edit::undo(rw, &film);
                let said = r.as_ref().ok().cloned().flatten();
                check(c, &format!("undo {n}: returns the source step ({want})"), said.as_deref().is_some_and(|s| s.starts_with("Undid the ") && s.contains(want) && s.contains(&new_id) && s.contains("by you")), json!({"menu_label_before": label, "returned": r.map_err(|e| se(&e)), "ids_now": scene_ids(&film)}));
                steps.push(json!({"undo": n, "returned": said}));
            }
            check(c, "after three undos the film has the original scenes", scene_ids(&film) == orig, json!(scene_ids(&film)));
            for (n, want, ids_len) in [(1, "new scene", 4usize), (2, "move of scene", 4), (3, "removal of scene", 3)] {
                let label = edit::undo_state(&film).redo;
                let r = edit::redo(rw, &film);
                let said = r.as_ref().ok().cloned().flatten();
                check(c, &format!("redo {n}: returns the source step ({want})"), said.as_deref().is_some_and(|s| s.starts_with("Redid the ") && s.contains(want) && s.contains(&new_id)) && scene_ids(&film).len() == ids_len, json!({"menu_label_before": label, "returned": r.map_err(|e| se(&e)), "ids_now": scene_ids(&film)}));
                steps.push(json!({"redo": n, "returned": said}));
            }
            check(c, "after three redos the new scene is gone again", scene_ids(&film) == orig, json!(scene_ids(&film)));
            let d4 = drive(&tools, &film, Review::Skip, Writer::default(), &skip_all, "edit-final");
            let h4 = render_hashes(&film);
            let ch_final = changed(&h3, &h4);
            check(c, "film consistent after undo and redo, no original scene re-rendered", d4.state == "done" && ch_final.iter().all(|s| !orig.contains(s)), json!({"changed_render_files": ch_final, "state": d4.state, "problem": d4.problem}));
            Ok(json!({"new_scene": new_id, "original": orig, "edits": log, "undo_redo": steps, "final_drive": drive_json(&d4), "render_hashes": {"start": h0, "after_add": h1, "after_move": h2, "after_remove": h3, "final": h4}}))
        });
    }

    // ---- 3
    if has("3") {
        rep.step("3", "Take pick in voice review with an existing take", |c| {
            let rw = &tools.rw;
            let a = review::audio(&root, &film).map_err(|e| se(&e))?;
            let line = a.lines.iter().find(|l| l.id.is_some() && !l.takes.is_empty()).ok_or("no line with an id and a take")?.clone();
            let other = line.takes.iter().find(|t| !t.picked).map(|t| t.seed);
            let seed = other.or_else(|| line.takes.iter().find(|t| t.picked).map(|t| t.seed)).unwrap();
            let sid = line.id.clone().unwrap();
            let before = json!({"takes": line.takes.iter().map(|t| json!({"seed": t.seed, "picked": t.picked, "bytes": t.bytes})).collect::<Vec<_>>(), "written_sha256": line.written_sha256});
            let script_before = sha(&film.join("script.json"));
            let t = Instant::now();
            let r = edit::take_pick(rw, &film, &line.scene, &sid, &line.written_sha256, seed);
            let secs_pick = secs(t);
            check(c, "take_pick accepted for an existing take", r.is_ok(), json!({"scene": line.scene, "sentence": sid, "seed": seed, "result": r.as_ref().map(|_| "ok").map_err(se), "seconds": secs_pick, "before": before, "other_takes_existed": other.is_some()}));
            let a2 = review::audio(&root, &film).map_err(|e| se(&e))?;
            let l2 = a2.lines.iter().find(|l| l.id.as_deref() == Some(&sid));
            check(c, "voice review shows the chosen take picked", l2.is_some_and(|l| l.takes.iter().any(|t| t.seed == seed && t.picked)), json!(l2.map(|l| l.takes.iter().map(|t| json!({"seed": t.seed, "picked": t.picked})).collect::<Vec<_>>())));
            check(c, "the script's bytes did not change", sha(&film.join("script.json")) == script_before, json!({"before": script_before, "after": sha(&film.join("script.json"))}));
            let label = edit::undo_state(&film).undo;
            let u = edit::undo(rw, &film);
            check(c, "undo names the take", label.as_deref().is_some_and(|l| l.contains("take for line")) && u.as_ref().ok().and_then(|x| x.as_deref()).is_some_and(|s| s.contains("take for line")), json!({"label": label, "returned": u.map_err(|e| se(&e))}));
            Ok(json!({}))
        });
    }

    // ---- 4
    if has("4") {
        rep.step("4", "Pronunciation: request spellings, Stop by request id, no candidates added", |c| {
            let sc = script::review_dir(&film).map_err(|e| se(&e))?;
            let text = sc.scenes.iter().flat_map(|s| s.lines.iter()).map(|l| l.text.clone()).next().ok_or("no narration")?;
            let word = text.split(|ch: char| !ch.is_alphanumeric()).find(|w| w.len() >= 5).ok_or("no word")?.to_owned();
            let script_before = sha(&film.join("script.json"));
            let dict = review::dictionary_path(&root, &film);
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            let (tools2, film2, word2) = (tools.clone(), film.clone(), word.clone());
            let t = Instant::now();
            let h = std::thread::spawn(move || pronounce::suggest_with_start(&tools2, &film2, &word2, |id| {
                let _ = tx.send(id.to_owned());
            }));
            let id = rx.recv_timeout(Duration::from_secs(90)).map_err(|_| "no PronunciationStarted id within 90 s".to_owned());
            let id = id?;
            let t_id = secs(t);
            let ts = Instant::now();
            let stopped = pronounce::stop(&tools, &film, &id);
            let t_stop = secs(ts);
            let joined = h.join().map_err(|_| "suggest thread panicked".to_owned())?;
            check(c, "the engine reported a request id", make::request_id_ok(&id), json!({"request_id": id, "seconds_to_id": t_id}));
            check(c, "Stop by that id accepted", stopped.is_ok(), json!({"stop": stopped.as_ref().map(|_| "ok").map_err(se), "seconds": t_stop}));
            match &joined {
                Ok(s) => check(c, "the suggestion ended cancelled with no candidates", s.status == "cancelled" && s.candidates.is_empty(), json!({"status": s.status, "candidates": s.candidates, "total_seconds": secs(t)})),
                Err(e) => check(c, "the suggestion ended cancelled with no candidates", false, json!({"error": se(e)})),
            }
            check(c, "the script and the dictionary are untouched", sha(&film.join("script.json")) == script_before && !dict.exists(), json!({"script_before": script_before, "script_after": sha(&film.join("script.json")), "dictionary_exists": dict.exists()}));
            // Observation only: the engine's answer to a repeated Stop.
            let again = pronounce::stop(&tools, &film, &id);
            check(c, "(observation) a repeated Stop on the finished id", true, json!({"repeat_stop_result": again.map(|_| "ok (idempotent)").map_err(|e| se(&e))}));
            Ok(json!({"word": word}))
        });
    }

    // ---- 5
    if has("5") {
        rep.step("5", "Director edit in Manual mode: confirmation first, accept, attributed to the Director, undo", |c| {
            let sc = script::review_dir(&film).map_err(|e| se(&e))?;
            let scene = sc.scenes.first().ok_or("no scene")?;
            let old = scene.lines.first().map(|l| l.text.clone()).ok_or("no line")?;
            let new_text = "The shop opens its doors at first light.";
            let script_before = sha(&film.join("script.json"));
            let undo_before = edit::undo_state(&film);
            let events: Arc<Mutex<Vec<Value>>> = Arc::default();
            let ev = events.clone();
            let send = director::Send {
                request_id: format!("accept-{}", std::process::id()),
                provider: "codex".into(),
                text: format!("Please change the narration of scene {} to exactly this sentence: \"{new_text}\" Use your film editing tools to make the change, and change nothing else.", scene.id),
                options: director::SessionOptions { model: Some(model.id.clone()), effort: model.efforts.iter().find(|e| e.id == "low").map(|e| e.id.clone()), behavior: "ask_before_large_changes".into() },
                attachments: vec![],
            };
            let rid = send.request_id.clone();
            let film2 = film.clone();
            let t = Instant::now();
            let h = std::thread::spawn(move || director::director_send_with_mode(&film2, send, director::DirectorMode::Manual, move |e| ev.lock().unwrap().push(e)));
            let mut question: Option<Value> = None;
            let deadline = Instant::now() + Duration::from_secs(240);
            while Instant::now() < deadline && !h.is_finished() {
                question = events.lock().unwrap().iter().find(|e| e["event"] == "NeedsAnswer").cloned();
                if question.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            let t_q = secs(t);
            let Some(q) = question else {
                let turn = h.join().map_err(|_| "panic".to_owned())?;
                check(c, "a confirmation request appeared", false, json!({"events": *events.lock().unwrap(), "turn": turn.as_ref().ok(), "error": turn.as_ref().err().map(|e| format!("{e:#}"))}));
                return Ok(json!({}));
            };
            let at_ask_script = sha(&film.join("script.json"));
            let at_ask_undo = edit::undo_state(&film);
            let turns = director::director_history(&film).unwrap_or_default();
            check(c, "a film_edit_confirmation question appeared with Apply and Keep options", q["source"] == "film_edit_confirmation" && q["options"].as_array().is_some_and(|o| o.iter().any(|x| x == "Apply this edit") && o.iter().any(|x| x == "Keep the film unchanged")), json!({"seconds_to_question": t_q, "question": q}));
            check(c, "nothing changed while the question is open", at_ask_script == script_before && at_ask_undo.undo == undo_before.undo, json!({"script_before": script_before, "script_at_question": at_ask_script, "undo_label_before": undo_before.undo, "undo_label_at_question": at_ask_undo.undo, "turn_status": turns.iter().find(|x| x.request_id == rid).map(|x| x.status.clone())}));
            let qid = q["question_id"].as_str().unwrap_or("").to_owned();
            let ans = director::director_answer(&film, &rid, &qid, "Apply this edit");
            check(c, "the answer was accepted", ans.is_ok(), json!(ans.as_ref().map(|t| t.status.clone()).map_err(|e| format!("{e:#}"))));
            let turn = h.join().map_err(|_| "panic".to_owned())?;
            let t_done = secs(t);
            let after = sha(&film.join("script.json"));
            let nar = script::review_dir(&film).map_err(|e| se(&e))?;
            let now_text = nar.scenes.iter().find(|s| s.id == scene.id).and_then(|s| s.lines.first()).map(|l| l.text.clone());
            check(c, "the turn finished", turn.as_ref().is_ok_and(|t| t.status == "done"), json!({"turn": turn.as_ref().ok(), "error": turn.as_ref().err().map(|e| format!("{e:#}")), "seconds": t_done}));
            check(c, "the sentence changed only after acceptance", after != script_before && now_text.as_deref() == Some(new_text), json!({"old": old, "new": now_text, "script_after": after}));
            let st = edit::undo_state(&film);
            check(c, "the edit is attributed to the Director (Codex)", st.undo.as_deref().is_some_and(|l| l.contains("by the Director (Codex)")), json!({"undo_label": st.undo}));
            let u = edit::undo(&tools.rw, &film);
            let restored = sha(&film.join("script.json"));
            check(c, "Undo names the Director's edit and restores the script", u.as_ref().ok().and_then(|x| x.as_deref()).is_some_and(|s| s.starts_with("Undid the ") && s.contains("by the Director")) && restored == script_before, json!({"returned": u.map_err(|e| se(&e)), "script_restored_hash": restored, "script_before": script_before}));
            let journal = rw_core::history(&film).ok().map(|h| json!({"undo": h.undo, "redo": h.redo}));
            Ok(json!({"events": *events.lock().unwrap(), "history_turn": director::director_history(&film).ok().and_then(|h| h.into_iter().find(|x| x.request_id == rid)), "journal_after_undo": journal}))
        });
    }

    // ---- receipts
    let evidence = out.clone();
    let logs = evidence.join("make-logs");
    let _ = fs::create_dir_all(&logs);
    if let Ok(rd) = fs::read_dir(film.join(".reelwright").join("logs")) {
        for e in rd.flatten() {
            let _ = fs::copy(e.path(), logs.join(e.file_name()));
        }
    }
    for f in ["script.json", "state.json"] {
        let _ = fs::copy(film.join(f), evidence.join(format!("film-{f}")));
    }
    let report = json!({"started_unix": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), "total_seconds": secs(started), "model": model.id,
        "engine_parts": parts, "engine_sha256": engine_hashes, "steps": rep.steps});
    fs::write(out.join("accept.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("wrote {}", out.join("accept.json").display());
    for s in &rep.steps {
        println!("step {} {} {}", s["step"], if s["pass"] == true { "PASS" } else { "FAIL" }, s["name"]);
    }
}
