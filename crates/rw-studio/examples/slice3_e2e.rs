//! Interface slice 3, end to end and headless: the same rw-studio calls the
//! app's commands make (app/src-tauri/src/jobs.rs, studio.rs and director.rs
//! wrap these one to one), against the real engine and a live Codex session.
//! No window, no audio, no microphone.
//!
//! 1. A film whose brief has two conflicting figures: `rw film make --provider
//!    codex` pauses with the writer's question (NeedsAnswer); the answer goes
//!    through `make::answer` (`rw-agents answer`) while the job runs, and the
//!    job carries on to the script review stop.
//! 2. A film made with the composer's choices: a Codex model and effort, the
//!    behavior, and an attached note that holds a fact the brief does not.
//!    `rw film make --model --effort --attach` passes them to the writer and
//!    stops for review.
//! 3. The Director on that film: one message with the note attached, its
//!    history and usage (rw_studio::director).
//! 4. The Library: a rename of the first film, search and recents, and a
//!    scratch film deleted to the Recycle Bin.
//! 5. The first film approved on the revision its review showed, then made:
//!    voiced, rendered and joined; its storyboard (poster frames from the
//!    scene renders) and voice review (takes, pace, level) read from the folder.
//!
//! Usage: cargo run -p rw-studio --example slice3_e2e -- --root DIR --out FILE [--no-director]
use rw_studio::{
    director, edit, film, intake, library, make, providers, review, script,
    tools::{self, Places},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Instant,
};

const QUESTION_BRIEF: &str = "Make a one-scene narrated film called The Weekly Figure, for a store manager. Use a single statement card. The narration is exactly one short sentence that states last week's revenue.

The figures conflict: the finance report says last week's revenue was nine thousand dollars, and the sales report says it was twelve thousand dollars. Do not choose between them yourself and do not mention both. Before writing, ask me which figure to use, offering both figures as the choices.";

const ATTACH_BRIEF: &str = "Make a one-scene narrated film for new staff. Use a single title card whose title is the store's name. The store's name is given only in the attached note, store-note.txt; read it there and spell it exactly. The narration is exactly one short sentence that welcomes new staff to the store by its name. Do not ask me for the name.";

const NOTE: &str = "Store name: Harbor Lantern Hardware\nOpened in 1987 on the Duluth waterfront.\n";

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

struct Run {
    view: make::JobView,
    seconds: f64,
    texts: Vec<String>,
    question: Option<Value>,
    answer: Option<Value>,
    answered_at: Option<f64>,
    resumed_at: Option<f64>,
}

/// One make as the app runs it; a question is answered the way the card does
/// (a second call while the job runs), with the first offered choice.
fn run_make(tools: &tools::Tools, film: &Path, writer: make::Writer, id: &str) -> Run {
    let req = make::Request { film: film.to_path_buf(), provider: make::Provider::Codex, review: make::Review::Stop, writer };
    let t = Instant::now();
    let running = make::start(tools, &req, id.into()).unwrap_or_else(|e| panic!("start: {} {}", e.title, e.detail));
    let tracker = running.tracker();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
    let question: Arc<Mutex<Option<Value>>> = Arc::default();
    let answer: Arc<Mutex<Option<(Value, f64)>>> = Arc::default();
    let mut resumed_at = None;
    let view = running.run(|v| {
        if texts.last() != Some(&v.text) {
            println!("  [{:>6.1}s] {:<9} {}", v.seconds, v.stage, v.text);
            texts.push(v.text.clone());
        }
        if let Some(q) = &v.question {
            let mut seen = question.lock().unwrap();
            if seen.is_none() {
                *seen = Some(q.clone());
                let qid = q["question_id"].as_str().unwrap_or("").to_owned();
                let pick = q["options"].as_array().and_then(|o| o.first()).and_then(Value::as_str).unwrap_or("Nine thousand dollars").to_owned();
                println!("  question {qid}: {} -> answering {pick:?}", q["question"]);
                let (tools, film, answer, t0) = (tools.clone(), film.to_path_buf(), answer.clone(), t);
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    let r = make::answer(&tools, &film, &qid, &pick).map_err(|e| json!({"error": e.title, "detail": e.detail}));
                    let r = r.unwrap_or_else(|e| e);
                    println!("  answer routed: {r}");
                    *answer.lock().unwrap() = Some((json!({"answer": pick, "result": r}), t0.elapsed().as_secs_f64()));
                });
            }
        } else if question.lock().unwrap().is_some() && resumed_at.is_none() {
            resumed_at = Some(t.elapsed().as_secs_f64());
        }
    });
    done.store(true, std::sync::atomic::Ordering::Release);
    let _ = ticker.join();
    let q = question.lock().unwrap().clone();
    let a = answer.lock().unwrap().clone();
    Run { seconds: (t.elapsed().as_secs_f64() * 1000.0).round() / 1000.0, view, texts, question: q, answered_at: a.as_ref().map(|x| x.1), answer: a.map(|x| x.0), resumed_at }
}

fn summary(r: &Run) -> Value {
    json!({
        "state": r.view.state, "wall_seconds": r.seconds,
        "question": r.question, "answer": r.answer, "answer_routed_at_seconds": r.answered_at, "resumed_at_seconds": r.resumed_at,
        "tokens": r.view.tokens, "model": r.view.model, "effort": r.view.effort, "attachments": r.view.attachments,
        "sign_in": r.view.sign_in, "sign_in_reason": r.view.sign_in_reason, "engine_seconds": r.view.stage_seconds,
        "progress_texts": r.texts, "error": r.view.error, "log": r.view.log,
    })
}

fn narration(dir: &Path) -> Value {
    script::read_json(&dir.join("script.json")).map(|s| json!({"title": s["title"], "scenes": s["scenes"].as_array().map(|l| l.iter().map(|x| json!({"id": x["id"], "params": x["params"], "narration": x["narration"]})).collect::<Vec<_>>())})).unwrap_or(Value::Null)
}

fn recycle_bin_names() -> Vec<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", "(New-Object -ComObject Shell.Application).Namespace(10).Items() | ForEach-Object { $_.Name }"]);
    make::hide(&mut cmd);
    cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

fn main() {
    let root = PathBuf::from(arg("--root").expect("--root DIR"));
    let out = PathBuf::from(arg("--out").expect("--out FILE"));
    let director_too = !std::env::args().any(|a| a == "--no-director");
    let started = Instant::now();
    let mut report = serde_json::Map::new();
    fs::create_dir_all(&root).unwrap();

    let places = Places::from_env(None, None);
    let found = tools::report(&places);
    for f in &found {
        println!("{:<8} {}  ({})", f.key, f.path.as_deref().unwrap_or("MISSING"), f.from.unwrap_or("-"));
    }
    let tools = tools::resolve(&places).unwrap_or_else(|e| panic!("{}: {} {}", e.title, e.detail, e.fix));
    let mcp = tools.agents.with_file_name("rw-agent-mcp.exe");
    // SAFETY: set before any thread starts; the app does the same at start-up (main.rs).
    unsafe {
        std::env::set_var("RW_AGENTS_EXE", &tools.agents);
        std::env::set_var("RW_AGENT_MCP_EXE", &mcp);
        if let Some(c) = &tools.codex {
            std::env::set_var("RW_CODEX_EXE", c);
        }
    }
    let sha = |p: &Path| script::file_sha256(p).map(|h| h[..16].to_owned());
    report.insert(
        "engine".into(),
        json!({"rw": tools.rw, "rw_sha256_16": sha(&tools.rw), "agents": tools.agents, "agents_sha256_16": sha(&tools.agents), "agent_mcp": mcp, "agent_mcp_sha256_16": sha(&mcp),
               "voice": tools.voice, "voice_sha256_16": sha(&tools.voice), "motion": tools.motion, "motion_sha256_16": sha(&tools.motion), "codex": tools.codex, "codex_sha256_16": tools.codex.as_deref().and_then(sha)}),
    );

    // The composer's model list, as providers_list reads it.
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    let provs = providers::list(&home);
    let codex = provs.iter().find(|p| p.id == "codex").expect("codex row");
    assert!(codex.signed_in, "Codex is not signed in: {}", codex.source);
    let model = codex.models.iter().find(|m| m.efforts.iter().any(|e| e.id == "medium")).expect("a Codex model with medium effort");
    println!("composer: codex {} (efforts {:?})", model.id, model.efforts.iter().map(|e| e.id.as_str()).collect::<Vec<_>>());
    report.insert("composer_choice".into(), json!({"provider": "codex", "model": model.id, "effort": "medium", "behavior": "ask", "catalog": codex.source}));

    // 1. The writer's question, answered while the job runs.
    let _ = library::new_project(&root, "UI slice 3", Some("c3"));
    let f1 = library::new_film_with_brief(&root, Some("UI slice 3"), "The Weekly Figure", Some(QUESTION_BRIEF)).expect("film 1");
    let d1 = intake::film_dir(&root, &f1.path).unwrap();
    println!("film 1: {}", f1.path);
    let r1 = run_make(&tools, &d1, make::Writer::default(), "q1");
    let s1 = narration(&d1);
    println!("film 1 script: {s1}");
    let answered = r1.answer.as_ref().and_then(|a| a["result"]["status"].as_str()) == Some("answer_routed");
    report.insert(
        "question_film".into(),
        json!({"path": f1.path, "make": summary(&r1), "script": s1, "asked": r1.question.is_some(), "answer_routed": answered,
               "stopped_for_review_after_answer": r1.view.state == "awaiting_review",
               "session_record": script::read_json(&d1.join(".rw-script-session.json")).map(|r| json!({"status": r["status"], "questions": r["questions"]}))}),
    );

    // 2. The composer's choices and an attached note reach the writer.
    let note_dir = root.parent().unwrap_or(&root).join("attach-src");
    fs::create_dir_all(&note_dir).unwrap();
    let note = note_dir.join("store-note.txt");
    fs::write(&note, NOTE).unwrap();
    let f2 = library::new_film_with_brief(&root, Some("UI slice 3"), "Welcome Aboard", Some(ATTACH_BRIEF)).expect("film 2");
    let d2 = intake::film_dir(&root, &f2.path).unwrap();
    println!("film 2: {}", f2.path);
    let writer = make::Writer { model: Some(model.id.clone()), effort: Some("medium".into()), behavior: Some("ask".into()), attach: vec![note.clone()], ..Default::default() };
    let r2 = run_make(&tools, &d2, writer, "a1");
    let s2 = narration(&d2);
    println!("film 2 script: {s2}");
    let handoff = fs::read_dir(d2.join("handoffs")).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "json"))).and_then(|p| script::read_json(&p));
    let record = script::read_json(&d2.join(".rw-script-session.json"));
    let text = s2.to_string();
    report.insert(
        "attachment_film".into(),
        json!({"path": f2.path, "make": summary(&r2), "script": s2,
               "script_uses_the_note": text.contains("Harbor Lantern Hardware"),
               "session_record": record.as_ref().map(|r| json!({"status": r["status"], "options": r["options"], "model": r["model"], "effort": r["effort"], "attachments": r["attachments"]})),
               "handoff": handoff.map(|h| json!({"files_read": h["files_read"], "attachments": h["attachments"], "model": h["model"], "effort": h["effort"], "options": h["options"]})),
               "rw_core_state_script": script::read_json(&d2.join("state.json")).map(|s| json!({"status": s.pointer("/stages/script/status"), "settings": s["settings"]})),
               "gate": script::gate(&d2)}),
    );

    // 3. The Director on film 2: one message with the note attached.
    if director_too {
        let events: Arc<Mutex<Vec<Value>>> = Arc::default();
        let ev = events.clone();
        let t = Instant::now();
        let send = director::Send {
            request_id: format!("e2e-{}", std::process::id()),
            provider: "codex".into(),
            text: "In one short sentence: what is the store's name in the attached note, and what year did it open?".into(),
            options: director::SessionOptions { model: Some(model.id.clone()), effort: Some("low".into()).filter(|_| model.efforts.iter().any(|e| e.id == "low")), behavior: "ask_before_large_changes".into() },
            attachments: vec![note.clone()],
        };
        let turn = director::director_send(&d2, send, move |e| ev.lock().unwrap().push(e));
        let seconds = t.elapsed().as_secs_f64();
        let history = director::director_history(&d2).map(|h| h.len()).unwrap_or(0);
        let usage = director::session_usage(&d2).ok();
        match &turn {
            Ok(t) => println!("director: {} {:?} ({:.1} s, {:?} tokens)", t.status, t.reply, seconds, t.tokens),
            Err(e) => println!("director failed: {e:#}"),
        }
        report.insert(
            "director".into(),
            json!({"seconds": seconds, "turn": turn.as_ref().ok(), "error": turn.as_ref().err().map(|e| format!("{e:#}")), "events": *events.lock().unwrap(),
                   "history_turns": history, "usage": usage,
                   "reply_names_the_store": turn.as_ref().ok().and_then(|t| t.reply.as_deref()).is_some_and(|r| r.contains("Harbor Lantern"))}),
        );
    }

    // 4. The Library: rename, search, recents; a scratch film to the Recycle Bin.
    let t = Instant::now();
    let _ = film::open(&root, &f1.path).expect("open film 1 (recents)");
    let renamed = library::library_rename_selected(&root, &f1.selection_id, Path::new(&f1.path), "The Weekly Figure (renamed)").expect("rename");
    let new_path = renamed.film.as_ref().map(|f| library::display(&f.path)).unwrap_or_default();
    let search = library::search_paths(&root, Some("renamed"), None).unwrap_or_default();
    let recents = library::recent_paths(&root).unwrap_or_default();
    let scan_has_new = library::scan(&root).map(|l| l.films.iter().any(|f| f.path == new_path)).unwrap_or(false);
    let scratch = library::new_film_with_brief(&root, None, &format!("Scratch to delete {}", std::process::id()), Some("A scratch film for the Recycle Bin check.")).expect("scratch film");
    let scratch_name = Path::new(&scratch.path).file_name().unwrap().to_string_lossy().into_owned();
    let recycled = library::library_recycle(&root, &scratch.path).map(|c| c.film.is_none());
    let bin = recycle_bin_names();
    report.insert(
        "library".into(),
        json!({"rename": {"from": f1.path, "to": new_path, "old_folder_gone": !Path::new(&f1.path).exists(), "new_folder_exists": Path::new(&new_path).is_dir(), "scan_lists_it": scan_has_new,
                          "search_renamed": search, "recents": recents},
               "recycle": {"film": scratch.path, "ok": recycled.as_ref().ok(), "error": recycled.as_ref().err().map(|e| &e.title), "folder_gone": !Path::new(&scratch.path).exists(),
                           "in_recycle_bin": bin.iter().any(|n| *n == scratch_name), "scan_lists_it": library::scan(&root).map(|l| l.films.iter().any(|f| f.path == scratch.path)).unwrap_or(true)},
               "seconds": t.elapsed().as_secs_f64()}),
    );

    // 5. Approve the renamed first film on the revision its review showed, make it, and read its review areas.
    let d1b = PathBuf::from(&new_path);
    let shown = script::review_dir(&d1b).expect("review");
    let reviewed = shown.reviewed_script_sha256.clone().expect("reviewed revision");
    let stale = edit::approve_reviewed(&tools, &d1b, "0000").map_err(|e| e.title);
    let approved = edit::approve_reviewed(&tools, &d1b, &reviewed).map_err(|e| format!("{}: {}", e.title, e.detail));
    println!("approve: stale {stale:?}, shown {approved:?}");
    let r3 = run_make(&tools, &d1b, make::Writer::default(), "m1");
    let board = review::board(&d1b, Some(&tools.ffmpeg)).ok();
    let audio = review::audio(&root, &d1b).ok();
    report.insert(
        "made_film".into(),
        json!({"path": new_path, "approve_stale_refused": stale.is_err(), "approve": approved, "reviewed_script_sha256": reviewed, "make": summary(&r3),
               "board": board, "audio": audio}),
    );
    report.insert("total_seconds".into(), json!(started.elapsed().as_secs_f64()));
    fs::write(&out, serde_json::to_vec_pretty(&Value::Object(report)).unwrap()).unwrap();
    println!("wrote {}", out.display());
}
