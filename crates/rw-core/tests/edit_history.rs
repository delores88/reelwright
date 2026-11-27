use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, process::Command};

fn script(text: &str) -> Value {
    json!({"title":"Opening","scenes":[{"id":"s01","template":"title","params":{"title":"Opening"},
        "narration":[text],"sentence_ids":["s01-n001"],"element_ids":{"title":"s01-title"}}]})
}
fn run(dir: &Path, command: &str, args: Value, ok: bool) -> Result<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["edit", command, "--project"])
        .arg(dir)
        .args(["--args", &args.to_string()])
        .output()?;
    let row: Value = serde_json::from_slice(&out.stdout)?;
    ensure!(
        out.status.success() == ok && row["ok"] == ok,
        "{command}: {row}"
    );
    Ok(row)
}
fn review_args(dir: &Path) -> Result<Value> {
    let script = serde_json::from_slice(&fs::read(dir.join("script.json"))?)?;
    Ok(json!({"stage":"script","reviewed_script_sha256":rw_core::project::digest(&script)?}))
}
fn set(id: &str, text: &str) -> Value {
    json!({"scene_id":"s01","sentence_id":"s01-n001","text":text,"request_id":id})
}
fn text(dir: &Path) -> Result<String> {
    let v: Value = serde_json::from_slice(&fs::read(dir.join("script.json"))?)?;
    Ok(v["scenes"][0]["narration"][0].as_str().unwrap().into())
}
fn seed(dir: &Path) -> Result<()> {
    let brief = b"The opening.";
    fs::write(dir.join("brief.md"), brief)?;
    let draft = script("First.");
    fs::write(dir.join("script.json"), serde_json::to_vec_pretty(&draft)?)?;
    fs::write(
        dir.join("state.json"),
        serde_json::to_vec(
            &json!({"private_metadata":{"keep":true},"stages":{"script":{
        "status":"awaiting_review","inputs":format!("{:x}",Sha256::digest(brief)),"outputs":rw_core::project::digest(&draft)?}}}),
        )?,
    )?;
    Ok(())
}

#[test]
fn saved_film_approves_edits_undoes_reviews_and_resumes_its_cursor() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    seed(dir)?;
    // A manually saved draft may lack stable IDs. Approval preserves its bytes;
    // Make can add only host IDs and must pass this very gate.
    let imported = tempfile::tempdir()?;
    let imported_dir = imported.path();
    seed(imported_dir)?;
    let mut raw = script("First.");
    raw["scenes"][0]
        .as_object_mut()
        .unwrap()
        .remove("sentence_ids");
    raw["scenes"][0]
        .as_object_mut()
        .unwrap()
        .remove("element_ids");
    let raw_bytes = serde_json::to_vec_pretty(&raw)?;
    fs::write(imported_dir.join("script.json"), &raw_bytes)?;
    run(
        imported_dir,
        "approve_stage",
        review_args(imported_dir)?,
        true,
    )?;
    assert_eq!(fs::read(imported_dir.join("script.json"))?, raw_bytes);
    let make = |dir: &Path| -> Result<Value> {
        let out = Command::new(env!("CARGO_BIN_EXE_rw"))
            .args(["film", "make"])
            .arg(dir)
            .args(["--review-script", "stop", "--agents"])
            .arg(dir.join("no-writer.exe"))
            .arg("--voice")
            .arg(dir.join("no-narrator.exe"))
            .output()?;
        Ok(serde_json::from_slice(
            out.stdout
                .split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .last()
                .unwrap(),
        )?)
    };
    let accepted = make(imported_dir)?;
    assert!(
        accepted["message"]
            .as_str()
            .unwrap()
            .contains("missing rw-voice executable"),
        "{accepted}"
    );
    let normalized: Value = serde_json::from_slice(&fs::read(imported_dir.join("script.json"))?)?;
    let normalized_digest = rw_core::project::digest(&normalized)?;
    let mut saved: Value = serde_json::from_slice(&fs::read(imported_dir.join("state.json"))?)?;
    assert_eq!(saved["approved_script"], normalized_digest);
    // A different brief can produce identical script content. Seed that completed
    // writer receipt and prove the old brief's approval cannot open the new gate.
    fs::write(imported_dir.join("brief.md"), "Second brief.")?;
    saved["stages"]["script"]["inputs"] = json!(format!("{:x}", Sha256::digest(b"Second brief.")));
    fs::write(imported_dir.join("state.json"), serde_json::to_vec(&saved)?)?;
    assert_eq!(make(imported_dir)?["status"], "awaiting_review");

    let file = dir.join("script.json");
    let gate = review_args(dir)?;
    let missing = run(dir, "approve_stage", json!({"stage":"script"}), false)?;
    assert!(
        missing["message"]
            .as_str()
            .unwrap()
            .contains("reviewed_script_sha256")
    );
    let approve = run(dir, "approve_stage", gate.clone(), true)?;
    assert_eq!(approve["entry"]["inverse"]["command"], "unapprove_stage");
    let line = run(dir, "set_sentence_text", set("edit-1", "Edited."), true)?;
    // A hand-saved formatting change must survive direct approval byte-for-byte.
    fs::OpenOptions::new()
        .append(true)
        .open(&file)?
        .write_all(b"  \n")?;
    let edited_bytes = fs::read(&file)?;
    let stale = run(dir, "approve_stage", gate.clone(), false)?;
    assert!(
        stale["message"]
            .as_str()
            .unwrap()
            .contains("changed after review")
    );
    let gate = review_args(dir)?;
    let reviewed = run(dir, "approve_stage", gate.clone(), true)?;
    assert_eq!(reviewed["changed"], true);
    assert_eq!(fs::read(&file)?, edited_bytes);
    assert_eq!(
        run(dir, "approve_stage", gate.clone(), true)?["changed"],
        false
    );
    let undo = json!({"request_id":"undo-review"});
    assert_eq!(
        run(dir, "undo", undo.clone(), true)?["entry"]["command"],
        "unapprove_stage"
    );
    assert_eq!(text(dir)?, "Edited.");
    let replay = run(dir, "undo", undo, true)?;
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["history"]["entries"], 4);
    let conflict = run(dir, "redo", json!({"request_id":"undo-review"}), false)?;
    assert!(
        conflict["message"]
            .as_str()
            .unwrap()
            .contains("different request")
    );
    assert_eq!(
        run(dir, "undo", json!({}), true)?["entry"]["args"]["text"],
        "First."
    );
    assert_eq!(text(dir)?, "First.");
    assert_eq!(
        run(dir, "redo", json!({}), true)?["entry"]["args"]["text"],
        "Edited."
    );
    let redone = run(dir, "redo", json!({}), true)?;
    assert_eq!(redone["entry"]["command"], "approve_stage");
    let state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    assert_eq!(state["approved_script"], reviewed["entry"]["script_hash"]);
    assert_eq!(state["private_metadata"], json!({"keep":true}));
    run(dir, "unapprove_stage", gate.clone(), true)?;
    assert_eq!(
        run(dir, "undo", json!({}), true)?["entry"]["command"],
        "approve_stage"
    );
    run(dir, "undo", json!({}), true)?;
    run(dir, "set_sentence_text", set("edit-2", "New plan."), true)?;
    assert!(run(dir, "history", json!({}), true)?["history"]["redo"].is_null());
    fs::write(&file, serde_json::to_vec(&script("Saved by hand."))?)?;
    let stale = run(dir, "undo", json!({}), false)?;
    assert!(
        stale["message"]
            .as_str()
            .unwrap()
            .contains("current edit was preserved")
    );
    assert_eq!(text(dir)?, "Saved by hand.");
    fs::write(dir.join("brief.md"), "Changed brief.")?;
    let unchanged = fs::read(&file)?;
    let refusal = run(dir, "approve_stage", gate, false)?;
    assert!(
        refusal["message"]
            .as_str()
            .unwrap()
            .contains("brief changed")
    );
    assert_eq!(fs::read(&file)?, unchanged);
    assert_eq!(line["entry"]["inverse"]["args"]["text"], "First.");
    Ok(())
}

#[test]
fn existing_studio_redo_and_interrupted_edit_recover_without_reapplying() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    seed(dir)?;
    let legacy_review = tempfile::tempdir()?;
    seed(legacy_review.path())?;
    let state_file = legacy_review.path().join("state.json");
    let mut approved: Value = serde_json::from_slice(&fs::read(&state_file)?)?;
    let prior_hash = approved["stages"]["script"]["outputs"].clone();
    approved["approved_script"] = prior_hash.clone();
    approved["stages"]["script"]["status"] = json!("done");
    approved["history"] = json!([{"command":"approve_stage","args":{"stage":"script"},"actor":"user","script_hash":prior_hash}]);
    fs::write(&state_file, serde_json::to_vec(&approved)?)?;
    let old_bytes = fs::read(legacy_review.path().join("script.json"))?;
    let revoked = run(legacy_review.path(), "undo", json!({}), true)?;
    assert_eq!(revoked["entry"]["command"], "unapprove_stage");
    assert_eq!(revoked["undone"], approved["history"][0]);
    assert!(serde_json::from_slice::<Value>(&fs::read(&state_file)?)?["approved_script"].is_null());
    let reapplied = run(legacy_review.path(), "redo", json!({}), true)?;
    assert_eq!(reapplied["entry"]["command"], "approve_stage");
    assert_eq!(reapplied["redone"], approved["history"][0]);
    assert_eq!(
        fs::read(legacy_review.path().join("script.json"))?,
        old_bytes
    );

    let first = run(dir, "set_sentence_text", set("original", "B."), true)?["entry"].clone();
    let mut legacy = run(dir, "undo", json!({}), true)?["entry"].clone();
    let mut state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    state.as_object_mut().unwrap().remove("edit_stacks");
    state.as_object_mut().unwrap().remove("edit_receipts");
    legacy.as_object_mut().unwrap().remove("history_action");
    legacy.as_object_mut().unwrap().remove("source_entry");
    state["history"] = json!([first, legacy]);
    fs::create_dir(dir.join(".reelwright"))?;
    fs::write(
        dir.join(".reelwright/undo.json"),
        br#"{"seen":2,"undo":[],"redo":[1],"made":[1]}"#,
    )?;
    fs::write(dir.join("state.json"), serde_json::to_vec(&state)?)?;
    assert!(!rw_core::history(dir)?.redo.is_none());
    assert_eq!(rw_core::history(dir)?.redo.as_ref(), Some(&first));
    assert_eq!(run(dir, "redo", json!({}), true)?["redone"], first);
    assert_eq!(text(dir)?, "B.");

    // Stop after writing the pending transaction (before script publication).
    let mut state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    let before = script("B.");
    let after = script("C.");
    let idx = state["history"].as_array().unwrap().len();
    let mut stacks = state["edit_stacks"].clone();
    stacks["seen"] = json!(idx + 1);
    stacks["undo"].as_array_mut().unwrap().push(json!(idx));
    stacks["redo"] = json!([]);
    let mut semantic_args = set("recovered", "C.");
    semantic_args.as_object_mut().unwrap().remove("request_id");
    let args = set("recovered", "C.");
    let entry = json!({"command":"set_sentence_text","args":args,"actor":"user","request_id":"recovered","inverse":{
        "command":"set_sentence_text","args":{"scene_id":"s01","sentence_id":"s01-n001","text":"B."}}});
    state["pending_edit"] = json!({"before_hash":rw_core::project::digest(&before)?,"script":after,"entry":entry,
      "stacks":stacks,"request_id":"recovered","request_digest":rw_core::project::digest(&json!(["set_sentence_text",semantic_args]))?});
    // An intervening manual save must block journal publication without erasing it.
    fs::write(dir.join("state.json"), serde_json::to_vec(&state)?)?;
    fs::write(
        dir.join("script.json"),
        serde_json::to_vec(&script("Manual."))?,
    )?;
    let stopped = run(dir, "set_sentence_text", set("recovered", "C."), false)?;
    assert!(
        stopped["message"]
            .as_str()
            .unwrap()
            .contains("pending film edit conflicts")
    );
    assert_eq!(text(dir)?, "Manual.");
    assert!(
        !serde_json::from_slice::<Value>(&fs::read(dir.join("state.json"))?)?["pending_edit"]
            .is_null()
    );
    fs::write(dir.join("script.json"), serde_json::to_vec(&before)?)?;
    let response = run(dir, "set_sentence_text", args.clone(), true)?;
    assert_eq!(response["replayed"], true);
    assert_eq!(text(dir)?, "C.");
    assert_eq!(
        run(dir, "set_sentence_text", args, true)?["history"]["entries"],
        idx + 1
    );
    Ok(())
}

#[test]
fn scene_order_and_content_survive_add_move_remove_undo_and_reopen() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    seed(dir)?;
    let scene = json!({"id":"s02","template":"title","params":{"title":"Closing"},"narration":["Goodbye."]});
    let add = json!({"scene":scene,"request_id":"add-closing"});
    run(dir, "add_scene", add.clone(), true)?;
    let replay = run(dir, "add_scene", add, true)?;
    assert_eq!(replay["replayed"], true);
    let read =
        || -> Result<Value> { Ok(serde_json::from_slice(&fs::read(dir.join("script.json"))?)?) };
    let two = read()?;
    assert_eq!(two["scenes"][1]["sentence_ids"][0], "s02-n001");
    run(
        dir,
        "move_scene",
        json!({"scene_id":"s02","before_scene_id":"s01"}),
        true,
    )?;
    assert_eq!(read()?["scenes"][0]["id"], "s02");
    run(dir, "remove_scene", json!({"scene_id":"s01"}), true)?;
    run(dir, "remove_scene", json!({"scene_id":"s02"}), false)?;
    run(dir, "undo", json!({}), true)?;
    run(dir, "undo", json!({}), true)?;
    assert_eq!(read()?, two);
    run(dir, "redo", json!({}), true)?;
    assert_eq!(read()?["scenes"][0]["id"], "s02");
    run(dir, "undo", json!({}), true)?;
    let mut changed = two;
    changed["scenes"][1]["narration"][0] = json!("Edited independently.");
    fs::write(dir.join("script.json"), serde_json::to_vec(&changed)?)?;
    run(dir, "undo", json!({}), false)?;
    assert_eq!(read()?, changed);
    Ok(())
}

#[test]
fn bad_source_links_and_ambiguous_imports_never_credit_the_step_operator() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    seed(dir)?;
    run(dir, "set_sentence_text", set("first", "B."), true)?;
    run(dir, "set_sentence_text", set("second", "C."), true)?;
    run(dir, "undo", json!({"request_id":"historical-undo"}), true)?;
    let state_file = dir.join("state.json");
    let saved: Value = serde_json::from_slice(&fs::read(&state_file)?)?;
    // Reject missing, non-backward or unrelated links and invalid predecessor markers.
    for (link, marker) in [
        (Value::Null, None),
        (json!(2), None),
        (json!(3), None),
        (json!(0), None),
        (json!(1), Some(("history_action", json!("undo")))),
        (json!(1), Some(("history_action", json!("unrecognized")))),
        (json!(1), Some(("source_entry", json!(0)))),
    ] {
        let mut state = saved.clone();
        state["history"][2]["source_entry"] = link;
        if let Some((key, value)) = marker {
            state["history"][1][key] = value;
        }
        fs::write(&state_file, serde_json::to_vec(&state)?)?;
        let menu = rw_core::history(dir)?.redo.unwrap();
        assert_eq!(menu["command"], "set_sentence_text");
        assert_eq!(menu["args"]["text"], "C.");
        assert_eq!(menu["actor"], "unknown");
        assert!(menu.get("origin").is_none());
        let retry = run(dir, "undo", json!({"request_id":"historical-undo"}), true)?;
        assert_eq!(retry["replayed"], true);
        assert_eq!(retry["undone"], menu);
    }

    let mut legacy = saved;
    let mut duplicate = legacy["history"][1].clone();
    duplicate["actor"] = json!("director");
    duplicate["origin"] = json!({"provider":"claude"});
    legacy["history"][0] = duplicate;
    legacy["history"][2]
        .as_object_mut()
        .unwrap()
        .remove("source_entry");
    legacy["history"][2]
        .as_object_mut()
        .unwrap()
        .remove("history_action");
    fs::write(&state_file, serde_json::to_vec(&legacy)?)?;
    let menu = rw_core::history(dir)?.redo.unwrap();
    assert_eq!(menu["actor"], "unknown");
    assert!(menu.get("origin").is_none());
    assert_eq!(menu["args"]["text"], "C.");
    let redo = run(dir, "redo", json!({}), true)?;
    assert_eq!(redo["redone"], menu);
    assert_eq!(redo["entry"]["actor"], "user");
    Ok(())
}
