//! A film's chat history shows what its AI did (0.9.2, Ben: "Reelwright itself does the interview
//! edit, and I see it happen in the film's chat"). This binary doubles as the film's AI: run as
//! `chat_history harness --provider codex ...` it is a scripted chat session that cuts an
//! interview with the same code `rw timeline` runs, reporting each step as the real harness does.
//! No account, model or network is used.
//!
//! Checked through the Studio's own turn engine (`harness::send`), then read back as the chat
//! reads it (`harness::state`):
//! - the message keeps its steps in order (the commands it ran), after it ended;
//! - it says in one line what it changed in the edit;
//! - a change another program makes to the edit afterwards is noted as "Timeline changed outside
//!   the chat", with what changed, and a save in the Studio's own docks is not.
use rw_studio::{finishing, harness, tools::Places};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

const RATE: u32 = 16_000;
/// The speaker's words: three sentences with known pauses between them.
const WORDS: [(&str, f64, f64); 7] = [
    ("So", 0.50, 0.80),
    ("it", 0.84, 1.20),
    ("began.", 1.24, 1.70),
    ("Then", 2.40, 2.90),
    ("waited.", 2.94, 3.50),
    ("Done", 4.30, 5.10),
    ("now.", 5.14, 5.80),
];

fn write_interview(film: &Path) {
    std::fs::create_dir_all(film.join("assets")).unwrap();
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(film.join("assets/talk.wav"), spec).unwrap();
    let mut seed: u32 = 7;
    for i in 0..(6 * RATE as usize + RATE as usize / 2) {
        let t = i as f64 / RATE as f64;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = ((seed >> 8) as f64 / (1u32 << 24) as f64 - 0.5) * 0.002;
        let voice = if WORDS.iter().any(|(_, s, e)| t >= *s && t < *e) { 0.3 * (std::f64::consts::TAU * 180.0 * t).sin() } else { 0.0 };
        w.write_sample(((noise + voice) * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
    // Whisper's times, each off by up to 250 ms.
    let off = [0.12, -0.10, 0.15, 0.25, -0.2, -0.24, 0.19];
    let words: Vec<Value> = WORDS.iter().zip(off).map(|((w, s, e), o)| json!({"word": w, "start": s + o, "end": e + o})).collect();
    std::fs::write(film.join("words.json"), json!({"segments": [{"words": words}]}).to_string()).unwrap();
}

/* ------------------------------------------------------------ the scripted chat */

fn emit(v: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{v}").unwrap();
    out.flush().unwrap();
}

/// The film's AI for one message: it lists the sentences, cuts sentences 1 and 3, checks the
/// joins, and answers, each step reported as the harness reports a command it ran.
fn scripted_chat() {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    let film = std::env::current_dir().unwrap();
    let step = |action: &str| emit(json!({"event": "activity", "provider": "codex", "tool": "commandExecution", "action": action}));
    emit(json!({"event": "session_started", "provider": "codex", "session_id": "scripted-1"}));
    step("rw timeline sentences . --source assets/talk.wav --words words.json");
    let mut f = rw_core::cut::Film::open(&film, None).unwrap();
    rw_core::cut::list_sentences(&mut f, "assets/talk.wav", Some(Path::new("words.json"))).unwrap();
    step("rw timeline cut . --source assets/talk.wav --words words.json --keep s1 --keep s3");
    let mut f = rw_core::cut::Film::open(&film, None).unwrap();
    let keep = ["s1".to_owned(), "s3".to_owned()];
    let r = rw_core::cut::cut(&mut f, &rw_core::cut::CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 3, replace: false, dry_run: false }).unwrap();
    step("rw timeline joins .");
    let j = rw_core::cut::joins(&mut f).unwrap();
    emit(json!({"event": "message", "provider": "codex", "text": format!("{} {}", r["summary"].as_str().unwrap(), j["summary"].as_str().unwrap())}));
    emit(json!({"event": "completed", "provider": "codex", "session_id": "scripted-1"}));
}

/* ------------------------------------------------------------ the checks */

fn check(name: &str, ok: bool, detail: impl std::fmt::Debug) -> bool {
    println!("{} {name}{}", if ok { "PASS" } else { "FAIL" }, if ok { String::new() } else { format!(" — {detail:?}") });
    ok
}

fn scratch() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("rw-chat-history-{}-{nanos}", std::process::id()))
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("harness") {
        return scripted_chat();
    }
    let base = scratch();
    let (film, dir) = (base.join("Interview"), base.join("sessions"));
    std::fs::create_dir_all(&film).unwrap();
    write_interview(&film);
    let me = std::env::current_exe().unwrap();
    let kit = finishing::toolkit(&Places::default(), &film);
    let mut all = true;

    // The film's chat history has seen the film before (the chat was opened): nothing to note.
    all &= check("a first look only remembers the edit", harness::note_outside_edit(&dir, &film).is_none(), ());

    let req = harness::Request {
        request_id: "m1".into(),
        chat: String::new(),
        provider: "codex".into(),
        text: "Cut the interview: keep the first and the last sentence.".into(),
        mode: "auto".into(),
        model: None,
        effort: None,
        behavior: None,
        attachments: vec![],
    };
    let turn = harness::send(&dir, &film, &me, &kit, req, |_| {});
    all &= check("the scripted message ran", turn.as_ref().is_ok_and(|t| t.status == "done"), turn.as_ref().map(|t| (&t.status, &t.detail)).map_err(|e| e.to_string()));

    // Read back as the chat reads it, after the message ended (and so after a restart).
    let st = harness::state(&dir).unwrap();
    let t = &st.turns[0];
    let actions: Vec<&str> = t.steps.iter().map(|s| s.action.as_str()).collect();
    all &= check(
        "the history keeps the message's steps, in order",
        actions == ["rw timeline sentences . --source assets/talk.wav --words words.json", "rw timeline cut . --source assets/talk.wav --words words.json --keep s1 --keep s3", "rw timeline joins ."],
        &actions,
    );
    all &= check("the reply says the cut and its joins are clean", t.reply.contains("Cut 2 passages") && t.reply.contains("all clean"), &t.reply);
    all &= check(
        "the history says in one line what the message changed in the edit",
        t.edit.as_deref() == Some("Started the edit: 2 clips, 0:03 long"),
        &t.edit,
    );
    all &= check("no outside change is noted for the chat's own edit", st.notes.is_empty() && harness::note_outside_edit(&dir, &film).is_none(), &st.notes);

    // Another program (as on Dec 13) rewrites the edit: the history says so, with what changed.
    let path = film.join("edit/timeline.json");
    let mut edit: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    edit["tracks"][0]["items"].as_array_mut().unwrap().pop();
    edit["tracks"][1]["items"].as_array_mut().unwrap().pop();
    edit["tracks"][0]["items"][0]["effects"] = json!({"color": {"lut": "assets/Film.cube"}});
    std::fs::write(&path, serde_json::to_string_pretty(&edit).unwrap()).unwrap();
    let noted = harness::note_outside_edit(&dir, &film);
    all &= check(
        "an outside change to the edit is noted with what changed",
        noted.as_deref() == Some("Timeline changed outside the chat: 1 clip removed, look or sound set on 1 clip (color.lut); length 0:03 → 0:01"),
        &noted,
    );
    let st = harness::state(&dir).unwrap();
    all &= check("the note is in the film's chat history", st.notes.len() == 1 && st.notes[0].text.starts_with("Timeline changed outside the chat"), &st.notes);
    all &= check("it is noted once", harness::note_outside_edit(&dir, &film).is_none(), ());

    // A save from the Studio's own docks is the user's change in Reelwright: not "outside".
    // The hook as the app registers it (app/src-tauri/src/timeline.rs), and the Studio's own save.
    let store = dir.clone();
    rw_studio::timeline::on_studio_write(move |f| harness::edit_written_by_studio(&store, f));
    let opened = rw_studio::timeline::load(&film).unwrap();
    let mut t = opened.timeline.unwrap();
    t.tracks[0].items.clear();
    rw_studio::timeline::save(&film, &t, &opened.revision).unwrap();
    all &= check("a save in the Studio is not noted as outside", harness::note_outside_edit(&dir, &film).is_none() && harness::state(&dir).unwrap().notes.len() == 1, ());

    let _ = std::fs::remove_dir_all(&base);
    if !all {
        std::process::exit(1);
    }
}
