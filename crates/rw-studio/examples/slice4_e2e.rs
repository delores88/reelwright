//! Slice 4's run against the real crates, headless (no window, no
//! microphone, no internet download, no sign-in):
//!
//! 1. the settings function on an installed layout (the expanded installer's
//!    programs, the preset beside them): every part found in bin\ with no override;
//! 2. first launch through the real component manager: the vendor catalog
//!    listed and its development signature checked (a development build of
//!    rw-components.exe, no network); then, with a manager built for a
//!    test-only key and signed fixture catalogs (spikes/ui-slice4/fixture),
//!    install with progress from a seeded cache, a failed source reported in
//!    the manager's words with the earlier set kept, resume, and Cancel of an
//!    install waiting on a source that never answers;
//! 3. the hardware check, live on this computer, and the verdict for the S8
//!    evidence report (written for the browser preview's fixture);
//! 4. a Recorder capture from the scripted input into a scratch film, with
//!    stop, trim, a pronunciation label with its word, routes, and a stalled
//!    capture with its real length;
//! 5. publishing on the scratch film: the guided export of a real MP4, the
//!    host's records in a scratch LOCALAPPDATA, a review refused with no
//!    connected account, and Connect refused with no registered client.
//!
//!   cargo run -p rw-studio --example slice4_e2e -- --scratch <EMPTY_DIR> --install <INSTALL_FOLDER>
//!       --dev-manager <rw-components.exe, debug> --fixture-manager <rw-components.exe, test key>
//!       --fixtures <make_fixture.py OUT_DIR> --hang-port <PORT> --mp4 <a real film.mp4>
//!       --out spikes/ui-slice4/e2e.json --fixture app/src/preview/fixtures/hardware-laptop.json
//! `--install` must hold bin\ with the engine programs; this run adds the
//! component manager, the catalog and the preset there. The store under
//! `--scratch`\LocalAppData must already hold make_fixture.py's seeded cache.
use rw_studio::{
    engine_setup, hardware,
    publish::{self, Desk, Platform, Request, Visibility, YoutubeChoices},
    recorder::{self, Command, Event, Fixture, Input, LabelChoice, Recorder, RouteTo},
    tools::{self, Places},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn arg(name: &str) -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == name).unwrap_or_else(|| panic!("missing {name}"));
    PathBuf::from(&args[i + 1])
}
fn sha(p: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(std::fs::read(p).unwrap()))
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn set(var: &str, value: &std::path::Path) {
    // SAFETY: Windows environment calls are serialized by the OS; no other
    // thread of this run reads these variables while they change.
    unsafe { std::env::set_var(var, value) };
}

fn main() {
    let scratch = arg("--scratch");
    let install = arg("--install");
    let mp4 = arg("--mp4");
    let out = arg("--out");
    let fixture = arg("--fixture");
    let fixtures = arg("--fixtures");
    let hang_port: u16 = arg("--hang-port").to_string_lossy().parse().unwrap();
    let local = scratch.join("LocalAppData");
    std::fs::create_dir_all(&local).unwrap();
    // rw-publish and the component store keep their records under %LOCALAPPDATA%: this run's own folder.
    set("LOCALAPPDATA", &local);
    for v in ["RW_EXE", "RW_AGENTS_EXE", "RW_VOICE_EXE", "RW_MOTION_EXE", "RW_FFMPEG_EXE", "RW_MING_WEIGHTS", "RW_CHARLOTTE_ANCHOR", "RW_COMPONENTS_EXE", "RW_COMPONENT_CATALOG"] {
        assert!(std::env::var_os(v).is_none(), "{v} is set: this run checks the defaults");
    }
    let repo = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let bin = install.join("bin");
    for (from, to) in [
        ("assets/voice/charlotte.preset.json", "assets/voice/charlotte.preset.json"),
        ("assets/voice/MING-LICENSE.txt", "assets/voice/MING-LICENSE.txt"),
        ("components/vendor.windows-x64.json", "components/vendor.windows-x64.json"),
        ("components/vendor.windows-x64.dev.sig", "components/vendor.windows-x64.dev.sig"),
    ] {
        std::fs::create_dir_all(bin.join(to).parent().unwrap()).unwrap();
        std::fs::copy(repo.join(from), bin.join(to)).unwrap();
    }
    std::fs::copy(arg("--dev-manager"), bin.join("rw-components.exe")).unwrap();
    let mut receipt = json!({});

    // 1. The settings function on the installed layout, as on a clean PC.
    let places = Places { resources: Some(install.clone()), beside: Some(install.clone()), engine_json: None, local_app_data: Some(local.clone()), app_data: None, developer: false, app_version: Some("0.0.1-beta.1".into()) };
    let report = tools::report(&places);
    let programs: Vec<Value> = report
        .iter()
        .filter(|f| ["rw", "agents", "voice", "motion", "anchor"].contains(&f.key))
        .map(|f| json!({ "part": f.key, "path": f.path, "from": f.from, "sha256": f.path.as_ref().map(|p| sha(std::path::Path::new(p))) }))
        .collect();
    let mcp = bin.join("rw-agent-mcp.exe");
    receipt["installed_lookup"] = json!({ "install": install, "parts": programs, "rw_agent_mcp_beside_rw_agents": mcp.is_file(), "rw_agent_mcp_sha256": mcp.is_file().then(|| sha(&mcp)) });

    // 2a. First launch with the vendor catalog: listed and checked, nothing fetched.
    let vendor = engine_setup::status(&places);
    receipt["first_launch_vendor"] = json!({ "status": vendor, "store_created": local.join("Reelwright").join("components").join("registry").exists() });

    // 2b. The signed fixtures, with a manager built for their test-only key.
    let manager = arg("--fixture-manager");
    set("RW_COMPONENTS_EXE", &manager);
    let mut steps = Vec::new();
    let mut run = |name: &str, catalog: &str, cancel_after: Option<Duration>| {
        set("RW_COMPONENT_CATALOG", &fixtures.join(catalog));
        let before = engine_setup::status(&places);
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(after) = cancel_after {
            let c = Arc::clone(&cancel);
            std::thread::spawn(move || {
                std::thread::sleep(after);
                c.store(true, Ordering::Release);
            });
        }
        let mut events = Vec::new();
        let started = Instant::now();
        let result = engine_setup::download(&places, &cancel, |p| events.push(p));
        let after = engine_setup::status(&places);
        steps.push(json!({
            "step": name, "catalog": catalog, "seconds": started.elapsed().as_secs_f64(),
            "before": { "ready": before.ready, "trust": before.catalog.trust, "accepted": before.catalog.accepted, "generation": before.catalog.generation, "missing_bytes": before.missing_bytes },
            "progress": events, "result": result.as_ref().map(|s| json!({ "ready": s.ready })).unwrap_or_else(|e| json!({ "kind": e.kind, "title": e.title, "detail": e.detail, "fix": e.fix })),
            "after": { "ready": after.ready, "needs": after.needs.iter().map(|n| json!({ "role": n.role, "present": n.present, "found_by": n.found_by, "found_at": n.found_at })).collect::<Vec<_>>() },
        }));
    };
    run("install from the seeded cache", "ready", None);
    run("a source that refuses", "error", None);
    let extra = b"a later required file\n";
    let cache = local.join("Reelwright/components/cache/ming-voice/fixture2");
    std::fs::write(cache.join(format!("{}.part", { use sha2::{Digest, Sha256}; hex(&Sha256::digest(extra)) })), extra).unwrap();
    run("resume once the file has arrived", "error", None);
    // A local port that accepts and never answers: the install waits on it until Cancel.
    let listener = std::net::TcpListener::bind(("127.0.0.1", hang_port)).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in listener.incoming().flatten() {
            held.push(s);
        }
    });
    run("cancel while a source never answers", "cancel", Some(Duration::from_millis(2500)));
    for var in ["RW_COMPONENTS_EXE", "RW_COMPONENT_CATALOG"] {
        // SAFETY: as in `set`.
        unsafe { std::env::remove_var(var) };
    }
    receipt["first_launch_fixture"] = json!(steps);

    // 3. Hardware: live, and the verdict for the S8 evidence report.
    let started = Instant::now();
    let live = hardware::check(&local, 5 << 30);
    receipt["hardware_live"] = json!({ "seconds": started.elapsed().as_secs_f64(), "verdict": live.as_ref().ok(), "error": live.as_ref().err() });
    let evidence: Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hardware-laptop.json")).unwrap()).unwrap();
    let explained = hardware::explain(&evidence);
    std::fs::create_dir_all(fixture.parent().unwrap()).unwrap();
    std::fs::write(&fixture, serde_json::to_string_pretty(&explained).unwrap() + "\n").unwrap();
    receipt["hardware_evidence"] = json!(explained);

    // 4. The Recorder, from the scripted input (no device is opened).
    let film = scratch.join("Library").join("Slice 4").join("Recorder film");
    std::fs::create_dir_all(&film).unwrap();
    let rec = Arc::new(Recorder::default());
    let seen = Arc::new(Mutex::new(Vec::<Event>::new()));
    let wait = |seen: &Arc<Mutex<Vec<Event>>>| {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(e) = seen.lock().unwrap().iter().find(|e| !matches!(e, Event::Recording { .. })).cloned() {
                return e;
            }
            assert!(Instant::now() < end, "the Recorder did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let s = Arc::clone(&seen);
    let session = rec.start(&film, LabelChoice::Note { position_ms: 4_000 }, Input::Fixture(Fixture { tick: Duration::from_millis(50), ..Default::default() }), move |e| s.lock().unwrap().push(e)).unwrap();
    std::thread::sleep(Duration::from_millis(1600));
    rec.control(&session, Command::Stop).unwrap();
    let Event::Saved { clip, .. } = wait(&seen) else { panic!("not saved") };
    let live_events = seen.lock().unwrap().iter().filter(|e| matches!(e, Event::Recording { .. })).count();
    let trimmed = recorder::trim(&film, &clip.id, 250, 1250).unwrap();
    let unnamed = recorder::label(&film, &clip.id, LabelChoice::Pronunciation { word: " ".into() }, "").unwrap_err();
    let named = recorder::label(&film, &clip.id, LabelChoice::Pronunciation { word: "Worcestershire".into() }, "said the English way").unwrap();
    let to_pron = recorder::route(&film, &clip.id, RouteTo::Pronunciation).unwrap();
    let to_chat = recorder::route(&film, &clip.id, RouteTo::Chat).unwrap();
    let wrong = recorder::route(&film, &clip.id, RouteTo::SoundClip).unwrap_err();
    let stalled_seen = Arc::new(Mutex::new(Vec::<Event>::new()));
    let s = Arc::clone(&stalled_seen);
    rec.start(&film, LabelChoice::Sound, Input::Fixture(Fixture { limit: Duration::from_secs(3), tick: Duration::from_millis(50), stall_after: Some(Duration::from_millis(1400)), ..Default::default() }), move |e| s.lock().unwrap().push(e)).unwrap();
    let stalled = wait(&stalled_seen);
    receipt["recorder"] = json!({
        "film": film, "device_opened": false, "live_events": live_events, "saved": clip, "trimmed": { "start_ms": trimmed.trim_start_ms, "end_ms": trimmed.trim_end_ms, "kept_seconds": trimmed.kept_seconds, "path": trimmed.path, "original_sha256_unchanged": sha(std::path::Path::new(&clip.original)) == sha(std::path::Path::new(&trimmed.original)) },
        "pronunciation_without_word": unnamed.title, "labelled": { "label": named.label, "word": named.word, "description": named.description },
        "route_pronunciation": to_pron["route"], "route_chat": to_chat["route"]["target"], "route_mismatch_refused": wrong.detail,
        "stalled": stalled, "clips_listed": recorder::list(&film).unwrap().len(),
    });

    // 5. Publishing on a scratch film with a real MP4.
    let pfilm = scratch.join("Library").join("Slice 4").join("Publish film");
    std::fs::create_dir_all(pfilm.join("out")).unwrap();
    std::fs::copy(&mp4, pfilm.join("out").join("film.mp4")).unwrap();
    let base = Request {
        platform: Platform::Tiktok,
        account: None,
        video: "film.mp4".into(),
        title: "The Weekly Figure".into(),
        caption: "A two-second film made by Reelwright's engine.".into(),
        visibility: Visibility::Public,
        youtube: None,
    };
    let exported = publish::export(&pfilm, &base).unwrap();
    let folder = PathBuf::from(&exported.folder);
    let yt = Request { platform: Platform::Youtube, account: Some("UCscratch01".into()), visibility: Visibility::Private, youtube: Some(YoutubeChoices { made_for_kids: false, contains_synthetic_media: true, notify_subscribers: false }), ..base.clone() };
    let needs = publish::requirements(&pfilm, &yt).unwrap();
    // The real host, with no connected account: the card cannot be made, and nothing is sent.
    let desk = Desk::default();
    let accounts = desk.accounts().unwrap();
    let not_connected = desk.review(&pfilm, &yt).unwrap_err();
    let connect = desk.connect(Platform::Youtube, |_| panic!("no sign-in page may open"), &AtomicBool::new(false));
    receipt["publish"] = json!({
        "export": { "folder": exported.folder, "composer": exported.composer, "video_sha256": exported.video_sha256, "source_sha256": sha(&mp4), "copy_sha256": sha(&folder.join("video.mp4")), "caption": std::fs::read_to_string(folder.join("caption.txt")).unwrap() },
        "youtube_requirements": needs["delivery"], "host_records": local.join("Reelwright").join("Publishing").join("intents.sqlite").is_file(),
        "accounts": accounts.len(), "review_without_account": not_connected.title,
        "connect": connect.map(|_| "connected?!".to_owned()).unwrap_or_else(|e| format!("{}: {}", e.kind, e.title)),
        "may_open": { "studio.youtube.com": publish::may_open("https://studio.youtube.com/"), "example.com": publish::may_open("https://example.com/") },
    });

    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, serde_json::to_string_pretty(&receipt).unwrap() + "\n").unwrap();
    println!("{}", serde_json::to_string_pretty(&receipt).unwrap());
}
