use anyhow::{Result, ensure};
use rw_core::{
    project::{self, Project},
    review,
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(args: &[&str], success: bool) -> Result<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(args)
        .env("RW_CODEX_EXE", "missing-provider.exe")
        .env("RW_CLAUDE_EXE", "missing-provider.exe")
        .output()?;
    let text = std::str::from_utf8(&out.stdout)?;
    ensure!(out.status.success() == success, "{text}");
    Ok(serde_json::from_str(text.lines().last().unwrap())?)
}

fn seed(dir: &Path) -> Result<()> {
    let script = json!({"title":"Fixture","scenes":[{"id":"s01","template":"title","params":{"title":"Lesson"},
        "narration":["The lamp shines."],"sentence_ids":["s01-n001"],"element_ids":{"title":"s01-title"}}]});
    fs::write(dir.join("brief.md"), "Describe a lamp")?;
    project::write(&dir.join("script.json"), &script)?;
    Project::open(dir)?.complete(
        "script",
        project::project_hash(&dir.join("brief.md"))?,
        project::digest(&script)?,
        0.0,
        Value::Null,
    )?;
    Ok(())
}

#[test]
fn storyboard_stops_before_sidecars_and_reopens_after_an_edit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    seed(dir)?;
    let path = dir.to_str().unwrap();
    let make = [
        "film",
        "make",
        path,
        "--review-script",
        "skip",
        "--review-storyboard",
        "stop",
        "--voice",
        "missing-voice.exe",
    ];
    let waiting = cli(&make, true)?;
    assert_eq!(waiting["status"], "awaiting_review");
    assert_eq!(waiting["stage"], "storyboard");
    let offered = review::inspect(dir, "storyboard")?;
    assert_eq!(waiting["revision"], offered["revision"]);
    assert_eq!(offered["content"]["scenes"][0]["params"]["title"], "Lesson");
    let wait_again = cli(&["film", "make", path], true)?;
    assert_eq!(wait_again["revision"], waiting["revision"]);
    let approve = |rev: &Value, ok| -> Result<Value> {
        cli(
            &[
                "edit",
                "approve_stage",
                "--project",
                path,
                "--args",
                &json!({"stage":"storyboard","reviewed_revision":rev}).to_string(),
            ],
            ok,
        )
    };
    assert!(
        approve(&Value::Null, false)?["message"]
            .as_str()
            .unwrap()
            .contains("requires reviewed_revision")
    );
    assert!(
        approve(&json!("0000"), false)?["message"]
            .as_str()
            .unwrap()
            .contains("changed after review")
    );
    let approved = approve(&waiting["revision"], true)?;
    assert_eq!(approved["entry"]["gate_revision"], waiting["revision"]);
    assert_eq!(
        cli(&make, false)?["message"]
            .as_str()
            .unwrap()
            .contains("missing rw-voice"),
        true
    );
    let mut script = project::read(&dir.join("script.json"))?;
    script["scenes"][0]["params"]["title"] = json!("Revised");
    project::write(&dir.join("script.json"), &script)?;
    assert!(approve(&waiting["revision"], false)?["message"].is_string());
    let changed = cli(&make, true)?;
    assert_ne!(changed["revision"], waiting["revision"]);
    assert_eq!(
        changed["content"]["scenes"][0]["params"]["title"],
        "Revised"
    );
    Ok(())
}

#[test]
fn output_reviews_validate_the_artifacts_and_use_the_edit_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Original");
    fs::create_dir(&dir)?;
    seed(&dir)?;
    for child in ["voice/scenes", "render", "out"] {
        fs::create_dir_all(dir.join(child))?;
    }
    let wav = dir.join("voice/scenes/s01.wav");
    let mp4 = dir.join("out/film.mp4");
    let scene = dir.join("render/s01.mp4");
    let timeline = dir.join("voice/timeline.json");
    fs::write(&wav, b"fixture audio revision")?;
    fs::write(&scene, b"fixture scene revision")?;
    fs::write(&mp4, b"fixture cut revision")?;
    project::write(
        &timeline,
        &json!({"duration":2.0,"scenes":[{"id":"s01","start":0.0,"end":2.0}]}),
    )?;
    let mut p = Project::open(&dir)?;
    p.complete(
        "voice",
        "voice inputs".into(),
        project::digest(
            &json!([project::project_hash(&timeline)?,{"s01":project::project_hash(&wav)?}]),
        )?,
        0.0,
        Value::Null,
    )?;
    p.complete(
        "render",
        "render inputs".into(),
        project::digest(&json!({"s01":project::project_hash(&scene)?}))?,
        0.0,
        Value::Null,
    )?;
    p.complete(
        "join",
        "join inputs".into(),
        project::project_hash(&mp4)?,
        0.0,
        // A real 643-frame cut. Its decimal duration previously changed by one
        // binary64 step when the next coordinator reopened the project state.
        json!({"duration":643.0 / 60.0}),
    )?;
    let mut first_cut = Value::Null;
    for stage in ["voice", "music", "cut"] {
        assert!(review::checkpoint(&mut p, stage)?.is_none());
        p.state
            .settings
            .insert(format!("{stage}_review"), json!({"value":"notify"}));
        let notice = review::checkpoint(&mut p, stage)?.unwrap();
        assert_eq!(notice["status"], "review_available");
        if stage == "cut" {
            first_cut = notice;
        }
        assert!(review::checkpoint(&mut p, stage)?.is_none());
    }
    drop(p);
    for stage in ["voice", "music", "cut"] {
        let offered = review::inspect(&dir, stage)?;
        match stage {
            "music" => {
                assert_eq!(offered["content"]["mix"], "narration_only");
                assert_eq!(offered["content"]["music_tracks"], json!([]));
            }
            "cut" => {
                assert_eq!(offered["content"]["film"]["path"], "out/film.mp4");
                assert_eq!(offered["revision"], first_cut["revision"]);
                assert_eq!(offered["content"], first_cut["content"]);
            }
            _ => assert_eq!(
                offered["content"]["scenes"][0]["path"],
                "voice/scenes/s01.wav"
            ),
        }
        let a = json!({"stage":stage,"reviewed_revision":offered["revision"]});
        let mut other_actor = a.clone();
        other_actor["actor"] = json!("director");
        assert!(
            rw_core::edit(&dir, "approve_stage", other_actor)
                .unwrap_err()
                .to_string()
                .contains("requires a user")
        );
        assert!(!review::inspect(&dir, stage)?["approved"].as_bool().unwrap());
        assert!(rw_core::edit(&dir, "approve_stage", a.clone())?.changed);
        assert!(rw_core::edit(&dir, "undo", json!({}))?.changed);
        assert_eq!(review::inspect(&dir, stage)?["approved"], false);
        assert!(rw_core::edit(&dir, "redo", json!({}))?.changed);
        assert_eq!(review::inspect(&dir, stage)?["approved"], true);
        assert!(!rw_core::edit(&dir, "approve_stage", a)?.changed);
    }
    // This edit falls in the same native clock tick, but is not the old JSON
    // parser's readback of 643/60. It must invalidate the review.
    let mut state = project::read(&dir.join("state.json"))?;
    let original_duration = state["stages"]["join"]["report"]["duration"].clone();
    state["stages"]["join"]["report"]["duration"] = json!(10.716667);
    project::write(&dir.join("state.json"), &state)?;
    assert!(review::inspect(&dir, "cut").is_err());
    state["stages"]["join"]["report"]["duration"] = original_duration;
    project::write(&dir.join("state.json"), &state)?;
    fs::write(&mp4, b"changed completed cut")?;
    assert!(
        review::inspect(&dir, "cut")
            .unwrap_err()
            .to_string()
            .contains("cut changed")
    );
    fs::write(&mp4, b"fixture cut revision")?;
    fs::write(&wav, b"changed recording")?;
    for stage in ["voice", "music", "cut"] {
        assert!(review::inspect(&dir, stage).is_err());
    }
    fs::write(&wav, b"fixture audio revision")?;
    let dictionary = dir.join("pronunciation.json");
    let data = json!({"version":1,"entries":[{"written":"LED","spoken":"ell ee dee"}]});
    project::write(&dictionary, &data)?;
    {
        let mut p = Project::open(&dir)?;
        p.state.settings.insert(
            "pronunciation_dictionary".into(),
            json!({"value":dictionary}),
        );
        p.save()?;
    }
    assert!(
        review::inspect(&dir, "voice")
            .unwrap_err()
            .to_string()
            .contains("dictionary changed")
    );
    {
        let mut p = Project::open(&dir)?;
        let pinned = review::narration_inputs(&p)?;
        let parsed = pinned.dictionary.as_ref().unwrap();
        assert_eq!(parsed.entries[0].written, "LED");
        assert_eq!(parsed.entries[0].spoken, "ell ee dee");
        assert!(fs::write(&dictionary, b"refuse replacement while pinned").is_err());
        p.state.voice_settings_sha256 = Some(pinned.sha256.clone());
        p.save()?;
        for stage in ["voice", "music", "cut"] {
            let fresh = review::checkpoint(&mut p, stage)?.unwrap();
            assert!(!serde_json::to_string(&fresh)?.contains("ell ee dee"));
            assert!(!serde_json::to_string(&fresh)?.contains("pronunciation.json"));
        }
    }
    let revised = json!({"version":1,"entries":[{"written":"LED","spoken":"led"}]});
    project::write(&dictionary, &revised)?;
    assert!(
        review::inspect(&dir, "music")
            .unwrap_err()
            .to_string()
            .contains("dictionary changed")
    );
    project::write(&dictionary, &data)?;
    {
        let mut p = Project::open(&dir)?;
        p.state.settings.insert(
            "voice_takes".into(),
            json!({"value":{"s01":{"s01-n001":{"seed":107,"written_sha256":"0".repeat(64)}}}}),
        );
        p.save()?;
    }
    assert!(
        review::inspect(&dir, "voice")
            .unwrap_err()
            .to_string()
            .contains("take selection")
    );
    {
        let mut p = Project::open(&dir)?;
        p.state.settings.remove("voice_takes");
        p.state.settings.remove("pronunciation_dictionary");
        p.state.voice_settings_sha256 = Some(review::narration_inputs(&p)?.sha256);
        p.save()?;
        assert!(review::checkpoint(&mut p, "cut")?.is_some());
    }
    let moved = tmp.path().join("Renamed");
    fs::rename(&dir, &moved)?;
    assert!(
        review::inspect(&moved, "cut")
            .unwrap_err()
            .to_string()
            .contains("artifacts changed")
    );
    Ok(())
}

#[test]
fn state_publication_survives_a_short_reader_and_preserves_a_locked_destination() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::Duration;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let scratch = tempfile::tempdir()?;
    let mut p = Project::open(scratch.path())?;
    p.save()?;
    let state = scratch.path().join("state.json");
    let open_reader = || {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&state)
    };
    p.state
        .settings
        .insert("cut_review".into(), json!({"value":"stop"}));
    let read = open_reader()?;
    std::thread::scope(|scope| -> Result<()> {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(read);
        });
        p.save()
    })?;
    assert_eq!(
        project::read(&state)?["settings"]["cut_review"]["value"],
        "stop"
    );

    let bytes = fs::read(&state)?;
    let _continuous_reader = open_reader()?;
    p.state
        .settings
        .insert("cut_review".into(), json!({"value":"notify"}));
    let error = p.save().unwrap_err();
    let native = error
        .downcast_ref::<std::io::Error>()
        .and_then(|e| e.raw_os_error());
    assert!(matches!(native, Some(5 | 32 | 33)), "{error:#}");
    assert_eq!(fs::read(&state)?, bytes);
    Ok(())
}
