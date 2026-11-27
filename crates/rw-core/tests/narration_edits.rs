use anyhow::{Result, ensure};
use rw_core::project::{digest, read, write};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn run(dir: &Path, command: &str, args: Value, expected: bool) -> Result<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["edit", command, "--project"])
        .arg(dir)
        .args(["--args", &args.to_string()])
        .output()?;
    let reply: Value = serde_json::from_slice(&out.stdout)?;
    ensure!(
        out.status.success() == expected && reply["ok"] == expected,
        "{command}: {reply}"
    );
    Ok(reply)
}

fn take(dir: &Path, line: &str, seed: u64, voice: &str) -> Result<PathBuf> {
    let identity = json!({"narrator":{"engine":"rw-voice","voice_sha256":voice,"model":{"revision":"a".repeat(64)},"threads":2},
        "prepared":[line],"text":line,"seed":seed});
    let hash = hex::encode(Sha256::digest(serde_json::to_vec(&identity)?));
    let path = dir
        .join("voice/takes")
        .join(format!("take-{}.wav", &hash[..16]));
    // A mono 48 kHz PCM WAV, four signed samples.
    let mut wav = b"RIFF".to_vec();
    wav.extend(44u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(8u32.to_le_bytes());
    for sample in [0i16, 8192, -8192, 0] {
        wav.extend(sample.to_le_bytes());
    }
    fs::write(&path, &wav)?;
    write(
        &path.with_extension("json"),
        &json!({"identity":identity, "result":{"wav_seconds":4.0/48000.0},
        "wav_sha256":hex::encode(Sha256::digest(wav))}),
    )?;
    Ok(path)
}

const LINE: &str = "The LED is lit.";
const SPOKEN: &str = "The ell ee dee is lit.";

fn fixture() -> Result<(tempfile::TempDir, PathBuf, PathBuf)> {
    let root = tempfile::tempdir()?;
    let film = root.path().join("Project").join("Film");
    let dict = root
        .path()
        .join("Project")
        .join(".brand-kit")
        .join("pronunciation.json");
    fs::create_dir_all(dict.parent().unwrap())?;
    fs::create_dir_all(film.join("voice/takes"))?;
    write(
        &dict,
        &json!({"version":1,"entries":[{"written":"LED","spoken":"ell ee dee"}]}),
    )?;
    fs::write(film.join("brief.md"), "Test lamp.")?;
    write(
        &film.join("script.json"),
        &json!({"title":"Lamp","scenes":[{"id":"s01",
        "template":"title","params":{"title":"Lamp"},"narration":[LINE],"sentence_ids":["old.line1"]}]}),
    )?;
    let wav = take(&film, SPOKEN, 7, "A")?;
    take(&film, SPOKEN, 107, "A")?;
    take(&film, SPOKEN, 207, "B")?;
    take(&film, LINE, 307, "A")?;
    write(
        &film.join("state.json"),
        &json!({"stages":{"voice":{"status":"done","report":{"picks":[
        {"scene":"s01","sentence":1,"text":LINE,"spoken_text":SPOKEN,"take_seed":7,"take":wav}
    ]}}},"private_metadata":{"keep":true}}),
    )?;
    Ok((root, film, dict))
}
fn picker(seed: u64) -> Value {
    json!({"scene_id":"s01","sentence_id":"old.line1","written_sha256":digest(&json!(LINE)).unwrap(),"seed":seed})
}

#[test]
fn additional_take_verifies_the_line_and_preserves_selection_across_recovery() -> Result<()> {
    let (_root, film, dict) = fixture()?;
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":dict}),
        true,
    )?;
    run(&film, "take_pick", picker(107), true)?;
    let state = fs::read(film.join("state.json"))?;
    let script = fs::read(film.join("script.json"))?;
    let written = digest(&json!(LINE))?;
    let additional = |rev: &str, generate: &mut dyn FnMut(&Path, &Value) -> Result<()>| {
        rw_core::additional_take(&film, "s01", "old.line1", rev, 407, |dir, take| {
            assert_eq!(take.weights_sha256, "a".repeat(64));
            assert_eq!(take.threads, 2);
            generate(dir, take.identity)
        })
    };
    let mut unexpected = |_: &Path, _: &Value| -> Result<()> { panic!("unexpected synthesis") };
    assert!(
        additional("old", &mut unexpected)
            .unwrap_err()
            .to_string()
            .contains("revision changed")
    );
    let original = take(&film, SPOKEN, 7, "A")?;
    let original_wav = fs::read(&original)?;
    let original_side = read(&original.with_extension("json"))?;
    let stem = |identity: &Value| -> Result<String> {
        Ok(format!(
            "take-{}",
            &hex::encode(Sha256::digest(serde_json::to_vec(identity)?))[..16]
        ))
    };
    let staged = |dir: &Path, identity: &Value, wrong: bool| -> Result<()> {
        assert_eq!(identity["text"], SPOKEN);
        assert_eq!(identity["seed"], 407);
        let busy = run(&film, "take_pick", picker(7), false)?;
        assert!(
            busy["message"]
                .as_str()
                .unwrap()
                .contains("another film operation"),
            "{busy}"
        );
        let mut record = original_side.clone();
        record["identity"] = identity.clone();
        if wrong {
            record["identity"]["narrator"]["voice_sha256"] = "B".into();
        }
        let name = stem(identity)?;
        fs::write(dir.join(format!("{name}.wav")), &original_wav)?;
        write(&dir.join(format!("{name}.json")), &record)
    };
    assert!(
        additional(&written, &mut |d, i| staged(d, i, true))
            .unwrap_err()
            .to_string()
            .contains("identity changed")
    );
    let result = additional(&written, &mut |d, i| staged(d, i, false))?;
    assert_eq!(result["reused"], false);
    assert_eq!(additional(&written, &mut unexpected)?["reused"], true);

    // The only gap between committing the WAV and committing its sidecar.
    let mut identity = original_side["identity"].clone();
    identity["seed"] = 407.into();
    let target = film.join("voice/takes").join(stem(&identity)?);
    fs::rename(
        target.with_extension("json"),
        target.with_extension("pending"),
    )?;
    fs::write(target.with_extension("wav"), b"interrupted audio")?;
    assert!(
        additional(&written, &mut unexpected)
            .unwrap_err()
            .to_string()
            .contains("checksum changed")
    );
    assert!(target.with_extension("pending").is_file() && !target.with_extension("json").exists());
    fs::write(target.with_extension("wav"), &original_wav)?;
    assert_eq!(additional(&written, &mut unexpected)?["reused"], true);
    assert!(!target.with_extension("pending").exists());
    assert_eq!(fs::read(&original)?, original_wav);
    assert_eq!(fs::read(film.join("state.json"))?, state);
    assert_eq!(fs::read(film.join("script.json"))?, script);
    assert_eq!(run(&film, "take_pick", picker(407), true)?["changed"], true);
    println!(
        "additional take: stale display and wrong narrator refused; competing pick refused; dictionary applied; seed 407 published and reused; WAV/receipt crash gap recovered without narration; previous selection and film files preserved; new seed selectable"
    );
    Ok(())
}

#[test]
fn native_take_edits_validate_the_spoken_ensemble_and_replay_history() -> Result<()> {
    let (_root, film, dict) = fixture()?;
    let script = fs::read(film.join("script.json"))?;
    assert!(
        run(&film, "take_pick", picker(107), false)?["message"]
            .as_str()
            .unwrap()
            .contains("spoken sentence changed")
    );
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":dict}),
        true,
    )?;
    for seed in [207, 307, 777] {
        let r = run(&film, "take_pick", picker(seed), false)?;
        assert!(r["message"].as_str().unwrap().contains("not stored"), "{r}");
    }
    let mut stale = picker(107);
    stale["written_sha256"] = json!("0".repeat(64));
    assert!(
        run(&film, "take_pick", stale, false)?["message"]
            .as_str()
            .unwrap()
            .contains("revision changed")
    );
    let path = take(&film, SPOKEN, 107, "A")?;
    let bytes = fs::read(&path)?;
    fs::write(&path, b"short take")?;
    assert!(
        run(&film, "take_pick", picker(107), false)?["message"]
            .as_str()
            .unwrap()
            .contains("checksum changed")
    );
    fs::write(path, bytes)?;
    let mut requested = picker(107);
    requested["request_id"] = json!("exact-pick");
    assert_eq!(
        run(&film, "take_pick", requested.clone(), true)?["changed"],
        true
    );
    assert_eq!(run(&film, "take_pick", requested, true)?["replayed"], true);
    let state = || read(&film.join("state.json"));
    assert_eq!(
        state()?["settings"]["voice_takes"]["value"]["s01"]["old.line1"]["seed"],
        107
    );
    run(&film, "undo", json!({}), true)?;
    assert!(state()?["settings"].get("voice_takes").is_none());
    run(&film, "undo", json!({}), true)?;
    assert!(
        state()?["settings"]
            .get("pronunciation_dictionary")
            .is_none()
    );
    run(&film, "redo", json!({}), true)?;
    assert_eq!(
        state()?["settings"]["pronunciation_dictionary"]["value"],
        json!(dict)
    );
    run(&film, "redo", json!({}), true)?;
    assert_eq!(
        state()?["settings"]["voice_takes"]["value"]["s01"]["old.line1"]["seed"],
        107
    );
    assert_eq!(state()?["private_metadata"]["keep"], true);
    assert_eq!(fs::read(film.join("script.json"))?, script);
    let mut revised = read(&film.join("script.json"))?;
    revised["scenes"][0]["narration"][0] = json!("The lamp is off.");
    write(&film.join("script.json"), &revised)?;
    let history = state()?["history"].clone();
    assert!(
        run(&film, "undo", json!({}), false)?["message"]
            .as_str()
            .unwrap()
            .contains("revision changed")
    );
    assert_eq!(state()?["history"], history);
    println!(
        "native take edit: wrong voice, wrong spoken text, missing seed, stale written revision, changed WAV all refused; unchanged script; undo/redo and idempotent replay passed"
    );
    Ok(())
}

#[test]
fn dictionary_requires_explicit_local_selection_and_preserves_conflicting_edits() -> Result<()> {
    let (root, film, dict) = fixture()?;
    let state = || read(&film.join("state.json"));
    let bad = root.path().join(".brand-kit").join("pronunciation.json");
    fs::create_dir_all(bad.parent().unwrap())?;
    fs::write(&bad, b"{}")?;
    for args in [
        json!({}),
        json!({"path":"notes.json"}),
        json!({"path":bad}),
        json!({"path":dict,"actor":"director"}),
        json!({"path":r"\\offline-fixture\.brand-kit\pronunciation.json"}),
    ] {
        run(&film, "select_pronunciation_dictionary", args, false)?;
        assert!(state()?.get("settings").is_none());
    }
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":dict}),
        true,
    )?;
    let valid = fs::read(&dict)?;
    fs::write(&dict, b"{")?;
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":dict}),
        false,
    )?;
    fs::write(&dict, valid)?;
    let shared = root.path().join("shared voice kit.json");
    write(&shared, &json!({"version":1,"entries":[]}))?;
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":shared}),
        true,
    )?;
    assert_eq!(
        state()?["settings"]["pronunciation_dictionary"]["value"],
        json!(shared)
    );
    run(&film, "undo", json!({}), true)?;
    assert_eq!(
        state()?["settings"]["pronunciation_dictionary"]["value"],
        json!(dict)
    );
    write(&bad, &json!({"version":1,"entries":[]}))?;
    let mut imported = state()?;
    let imported_setting =
        json!({"value":dict,"source":"auto","pinned":false,"legacy":{"keep":true}});
    imported["settings"]["pronunciation_dictionary"] = imported_setting.clone();
    write(&film.join("state.json"), &imported)?;
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":shared}),
        true,
    )?;
    run(&film, "undo", json!({}), true)?;
    assert_eq!(
        state()?["settings"]["pronunciation_dictionary"],
        imported_setting
    );
    let mut manually_changed = state()?;
    manually_changed["settings"]["pronunciation_dictionary"]["value"] = json!(bad);
    write(&film.join("state.json"), &manually_changed)?;
    let r = run(&film, "undo", json!({}), false)?;
    assert!(r["message"].as_str().unwrap().contains("changed since"));
    assert_eq!(state()?, manually_changed);
    run(
        &film,
        "select_pronunciation_dictionary",
        json!({"path":null}),
        true,
    )?;
    assert!(
        state()?["settings"]
            .get("pronunciation_dictionary")
            .is_none()
    );
    run(&film, "undo", json!({}), true)?;
    assert_eq!(
        state()?["settings"]["pronunciation_dictionary"]["value"],
        json!(bad)
    );
    println!(
        "native project and Library dictionary choices, explicit clear and inverse passed; absent choice, invalid JSON, relative path, UNC and conflicting history refused"
    );
    Ok(())
}
