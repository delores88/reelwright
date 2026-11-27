use anyhow::{Context, Result, ensure};
use rw_core::project;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

const PRIVATE: &str = "HOST-ONLY-STORAGE-MARKER";

struct Film {
    _temp: tempfile::TempDir,
    dir: PathBuf,
}

impl Film {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("Film");
        fs::create_dir(&dir)?;
        let script = json!({
            "title":"Opening",
            "scenes":[
                {"id":"s01","template":"title","params":{"title":"Opening"},
                 "narration":["First sentence.","Second sentence."],
                 "sentence_ids":["line-a","line-b"],"element_ids":{"title":"element-a"}},
                {"id":"s02","template":"title","params":{"title":"End"},
                 "narration":["Close."],"sentence_ids":["line-c"],"element_ids":{"title":"element-b"}}
            ]
        });
        fs::write(dir.join("brief.md"), "Tell the lamp's story.")?;
        project::write(&dir.join("script.json"), &script)?;
        project::write(
            &dir.join("state.json"),
            &json!({
                "stages":{"script":{"status":"done","inputs":project::project_hash(&dir.join("brief.md"))?,
                           "outputs":project::digest(&script)?}},
                "private_metadata":{"path":dir.join(PRIVATE)},
            }),
        )?;
        Ok(Self { _temp: temp, dir })
    }

    fn files(&self) -> Result<(Vec<u8>, Vec<u8>)> {
        Ok((
            fs::read(self.dir.join("script.json"))?,
            fs::read(self.dir.join("state.json"))?,
        ))
    }

    fn state(&self) -> Result<Value> {
        project::read(&self.dir.join("state.json"))
    }

    fn script(&self) -> Result<Value> {
        project::read(&self.dir.join("script.json"))
    }

    fn submit(&self, call: &Value) -> Result<Value> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rw"))
            .args(["director-tool", "--project"])
            .arg(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().context("missing stdin")?;
        serde_json::to_writer(&mut stdin, call)?;
        writeln!(stdin)?;
        drop(stdin);
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "Director protocol exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let body = String::from_utf8(output.stdout)?;
        let row: Value = serde_json::from_str(&body).with_context(|| {
            format!("Director command returned invalid JSON ({})", output.status)
        })?;
        ensure!(
            !body.contains(PRIVATE),
            "exposed a private state field: {body}"
        );
        ensure!(
            !body.to_lowercase().contains(
                &self
                    ._temp
                    .path()
                    .display()
                    .to_string()
                    .replace('\\', "\\\\")
                    .to_lowercase()
            ),
            "provider reply exposed a host directory: {body}"
        );
        Ok(row)
    }

    fn good(&self, call: &Value) -> Result<Value> {
        let row = self.submit(call)?;
        ensure!(row["ok"] == true, "expected a successful tool reply: {row}");
        Ok(row)
    }

    fn refuses(&self, call: &Value) -> Result<Value> {
        let before = self.files()?;
        let row = self.submit(call)?;
        ensure!(row["ok"] == false, "expected a tool refusal: {row}");
        ensure!(
            before == self.files()?,
            "refusal changed script or state: {row}"
        );
        Ok(row)
    }

    fn host_edit(&self, command: &str, args: Value) -> Result<Value> {
        let output = Command::new(env!("CARGO_BIN_EXE_rw"))
            .args(["edit", command, "--project"])
            .arg(&self.dir)
            .args(["--args", &args.to_string()])
            .output()?;
        let reply: Value = serde_json::from_slice(&output.stdout)?;
        ensure!(
            output.status.success() && reply["ok"] == true,
            "native user edit failed: {reply}"
        );
        Ok(reply)
    }
}

fn call(id: &str, command: &str, args: Value) -> Value {
    json!({"protocol":1,"provider":"codex","session_id":"session-local","turn_id":"turn-local",
        "call_id":id,"command":command,"args":args})
}

fn set_line(revision: &Value, text: &str) -> Value {
    json!({"reviewed_revision":revision,"scene_id":"s01","sentence_id":"line-a","text":text})
}

fn script_gate(film: &Film) -> Result<Value> {
    Ok(json!({"stage":"script","reviewed_script_sha256":project::digest(&film.script()?)?}))
}

#[test]
fn director_asset_effects_distinguish_indexing_removal_and_a_missing_file() -> Result<()> {
    let film = Film::new()?;
    let assets = film.dir.join("assets");
    fs::create_dir_all(&assets)?;
    fs::write(assets.join("notes.txt"), "Asset notes.")?;
    let hash = project::project_hash(&assets.join("notes.txt"))?;
    let mut revision = film.good(&call("view", "film_state", json!({})))?["revision"].clone();
    for (id, command, changed) in [
        ("discover", "asset_index", true),
        ("rescan", "asset_index", false),
        ("remove", "asset_remove", true),
        ("already-absent", "asset_remove", false),
    ] {
        let mut args = json!({"reviewed_revision":revision});
        if command == "asset_remove" {
            args["expected_id"] = json!(hash);
            args["file"] = json!("assets/notes.txt");
        }
        let mut req = call(id, command, args);
        req["confirmed"] = json!(true);
        let receipt = film.good(&req)?;
        assert_eq!(receipt["changed"], changed, "{id}: {receipt}");
        assert_eq!(film.good(&req)?, receipt);
        revision = receipt["revision"].clone();
    }
    assert!(!assets.join("notes.txt").exists());
    Ok(())
}

#[test]
fn director_reports_an_unlinked_asset_when_index_or_receipt_publication_is_blocked() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    for blocked in ["asset-index.json", "state.json"] {
        let film = Film::new()?;
        let name = "assets/notes.txt";
        fs::create_dir_all(film.dir.join("assets"))?;
        fs::write(film.dir.join(name), "These notes may be removed.")?;
        let hash = project::project_hash(&film.dir.join(name))?;
        let index = |id, revision| call(id, "asset_index", json!({"reviewed_revision":revision}));
        let indexed = film.good(&index("discover", film.revision()?))?;
        let mut removal = call("remove", "asset_remove", json!({
            "file":name,"expected_id":hash,"reviewed_revision":indexed["revision"]}));
        removal["confirmed"] = json!(true);
        let held = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ)
            .open(film.dir.join(blocked))?;
        let reply = film.submit(&removal)?;
        assert!(!film.dir.join(name).exists(), "{blocked}: {reply}");
        assert_eq!(reply["ok"], true, "{blocked}: {reply}");
        assert_eq!(reply["changed"], true, "{blocked}: {reply}");
        if blocked == "asset-index.json" {
            assert_eq!(reply["index_updated"], false, "{reply}");
            assert!(reply["message"].as_str().is_some_and(|m| m.contains("refresh")), "{reply}");
            assert_eq!(film.good(&removal)?, reply);
        } else {
            assert_eq!(reply["receipt_saved"], false, "{reply}");
            assert!(reply["message"].as_str().is_some_and(|m| m.contains("review")), "{reply}");
        }
        drop(held);
        let refreshed = film.good(&index("refresh", film.revision()?))?;
        assert_eq!(refreshed["asset_count"], 0);
    }
    Ok(())
}

fn import_with_blocked_publication(blocked: &str) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let film = Film::new()?;
    let source = film.dir.join("brief.md");
    let hash = project::project_hash(&source)?;
    let staged = format!("attachments/{hash}.md");
    fs::create_dir_all(film.dir.join("attachments"))?;
    let bytes = fs::copy(&source, film.dir.join(&staged))?;
    let index = |id, revision| call(id, "asset_index", json!({"reviewed_revision":revision}));
    let indexed = film.good(&index("discover", film.revision()?))?;
    let mut import = call("import", "asset_add", json!({
        "attachment_id":hash,"reviewed_revision":indexed["revision"]}));
    import["attachment"] = json!({"id":hash,"name":"notes.md","path":staged,
        "media_type":"text/markdown","bytes":bytes});
    let held = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ)
        .open(film.dir.join(blocked))?;
    let reply = film.submit(&import)?;
    assert_eq!(project::project_hash(&film.dir.join("assets/notes.md"))?, hash);
    assert_eq!(reply["ok"], true, "{blocked}: {reply}");
    assert_eq!(reply["changed"], true, "{reply}");
    assert_eq!(reply["added"], true, "{reply}");
    if blocked == "asset-index.json" {
        assert_eq!(reply["index_updated"], false, "{reply}");
        assert!(reply["message"].as_str().is_some_and(|m| m.contains("refresh")), "{reply}");
        assert_eq!(film.good(&import)?, reply);
    } else {
        assert_eq!(reply["receipt_saved"], false, "{reply}");
        assert!(reply["message"].as_str().is_some_and(|m| m.contains("review")), "{reply}");
    }
    drop(held);
    let refreshed = film.good(&index("refresh", film.revision()?))?;
    assert_eq!(refreshed["asset_count"], 1);
    import["call_id"] = json!("already-present");
    import["args"]["reviewed_revision"] = refreshed["revision"].clone();
    let duplicate = film.good(&import)?;
    assert_eq!(duplicate["changed"], false, "{duplicate}");
    assert_eq!(duplicate["added"], false, "{duplicate}");
    Ok(())
}

#[test]
fn director_reports_import_with_blocked_index() -> Result<()> {
    import_with_blocked_publication("asset-index.json")
}

#[test]
fn director_reports_import_with_blocked_receipt() -> Result<()> {
    import_with_blocked_publication("state.json")
}

#[test]
fn director_setting_effects_distinguish_changes_defaults_and_repeated_values() -> Result<()> {
    let film = Film::new()?;
    let mut revision = film.good(&call("view", "film_state", json!({})))?["revision"].clone();
    for (id, command, args, changed) in [
        ("default-mix", "set_mix", json!({"settings":{}}), false),
        ("pan", "set_mix", json!({"settings":{"narration":{"pan":0.5}}}), true),
        ("same-pan", "set_mix", json!({"settings":{"narration":{"gain":1.0,"pan":0.5}}}), false),
        ("default-shape", "set_format", json!({"aspect_ratio":"16:9"}), false),
        ("portrait", "set_format", json!({"aspect_ratio":"9:16"}), true),
        ("same-shape", "set_format", json!({"aspect_ratio":"9:16"}), false),
    ] {
        let mut req = call(id, command, args);
        req["args"]["reviewed_revision"] = revision.clone();
        let receipt = film.good(&req)?;
        assert_eq!(receipt["changed"], changed, "{id}: {receipt}");
        assert_eq!(receipt["revision"] != revision, changed);
        assert_eq!(film.good(&req)?, receipt);
        revision = receipt["revision"].clone();
    }
    Ok(())
}
impl Film {
    fn revision(&self) -> Result<Value> {
        let view = self.good(&call("view", "film_state", json!({})))?;
        let revision = view["revision"].as_str().context("missing film revision")?;
        ensure!(
            revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid film revision"
        );
        Ok(json!(revision))
    }

    fn error_code(&self, req: &Value, code: &str) -> Result<()> {
        let row = self.refuses(req)?;
        ensure!(row["code"] == code, "expected {code}: {row}");
        Ok(())
    }
}

#[test]
fn scene_menu_and_redo_report_the_original_edit_across_cycles() -> Result<()> {
    let film = Film::new()?;
    let addition = json!({"scene":{"id":"new-scene","template":"title","params":{"title":"Added"},"narration":["More."]},
        "before_scene_id":"s02","reviewed_revision":film.revision()?});
    let mut request = call("director-add", "add_scene", addition);
    request["provider"] = json!("claude");
    assert_eq!(film.good(&request)?["entry"]["scene_id"], "new-scene");
    let original = film.state()?["history"][0].clone();
    assert_eq!(original["actor"], "director");
    assert_eq!(original["args"]["scene"]["id"], "new-scene");

    for pass in 0..3 {
        let undo = film.host_edit("undo", json!({}))?;
        assert_eq!(undo["entry"]["command"], "remove_scene");
        assert_eq!(undo["undone"], original);
        assert_eq!(
            film.host_edit("history", json!({}))?["history"]["redo"],
            original,
            "Redo menu should name the edit that will be restored"
        );
        let redo = film.host_edit("redo", json!({"request_id":format!("redo-{pass}")}))?;
        assert_eq!(redo["entry"]["actor"], "user");
        assert_eq!(redo["entry"]["command"], "add_scene");
        assert_eq!(redo["redone"], original);
        assert_eq!(redo["history"]["undo"], original);
    }
    let removed = film.host_edit("remove_scene", json!({"scene_id":"new-scene"}))?["entry"].clone();
    let undo = film.host_edit("undo", json!({}))?;
    assert_eq!(undo["history"]["redo"], removed);
    assert_eq!(film.host_edit("redo", json!({}))?["redone"], removed);
    let bytes = film.files()?;
    let retry = film.host_edit("redo", json!({"request_id":"redo-0"}))?;
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["redone"], original);
    assert_eq!(film.files()?, bytes);
    Ok(())
}

#[test]
fn history_step_reports_its_committed_source_through_intervening_edits_and_retries() -> Result<()> {
    let film = Film::new()?;
    let empty = film.host_edit("undo", json!({"request_id":"empty"}))?;
    assert_eq!(empty["changed"], false);
    assert!(empty["undone"].is_null());

    let user_edit = film.host_edit(
        "set_sentence_text",
        json!({
            "scene_id":"s01", "sentence_id":"line-b", "text":"Earlier user edit."
        }),
    )?;
    let previously_displayed = film.host_edit("history", json!({}))?["history"]["undo"].clone();
    assert_eq!(previously_displayed, user_edit["entry"]);
    // The Director wins a turn after the host has read the cursor but before the user clicks Undo.
    let director = film.good(&call(
        "change-a",
        "set_sentence_text",
        set_line(&film.revision()?, "Later Director edit."),
    ))?;
    let actual = film.state()?["history"][1].clone();
    assert_ne!(actual, previously_displayed);
    assert_eq!(actual["origin"]["provider"], "codex");

    let undo_args = json!({"request_id":"user-undo"});
    let undo = film.host_edit("undo", undo_args.clone())?;
    assert_eq!(
        undo["undone"], actual,
        "must return the exact source the locked transaction inverted"
    );
    assert!(undo["redone"].is_null());
    assert_eq!(undo["entry"]["actor"], "user");
    assert_eq!(undo["entry"]["source_entry"], 1);
    let redo_args = json!({"request_id":"user-redo"});
    let redo = film.host_edit("redo", redo_args.clone())?;
    assert_eq!(redo["redone"], actual);
    assert!(redo["undone"].is_null());
    assert_eq!(redo["entry"]["source_entry"], 2);

    let provider_call = call(
        "provider-undo",
        "undo",
        json!({"reviewed_revision":film.revision()?}),
    );
    let provider = film.good(&provider_call)?;
    assert_eq!(provider["undone"], director["entry"]);
    assert_eq!(provider["undone"]["sentence_id"], "line-a");
    assert!(provider["undone"].get("args").is_none());
    assert!(provider["undone"].get("inverse").is_none());
    let provider_redo = film.good(&call(
        "provider-redo",
        "redo",
        json!({"reviewed_revision":film.revision()?}),
    ))?;
    assert_eq!(provider_redo["redone"], director["entry"]);
    assert_eq!(director["entry"]["actor"], "director");

    let files = film.files()?;
    assert_eq!(film.good(&provider_call)?["undone"], provider["undone"]);
    for (command, args, field, original) in [
        ("undo", undo_args, "undone", &undo),
        ("redo", redo_args, "redone", &redo),
    ] {
        let replay = film.host_edit(command, args)?;
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["entry"], original["entry"]);
        assert_eq!(replay[field], original[field]);
    }
    let empty_retry = film.host_edit("undo", json!({"request_id":"empty"}))?;
    assert_eq!(empty_retry["replayed"], true);
    assert!(empty_retry["entry"].is_null() && empty_retry["undone"].is_null());
    assert_eq!(film.files()?, files);
    Ok(())
}

#[test]
fn provider_reads_are_paged_and_edits_share_user_history() -> Result<()> {
    let film = Film::new()?;
    let before = film.files()?;
    let first = film.good(&call("page", "film_state", json!({"limit":1})))?;
    assert_eq!(first["data"]["scene_count"], 2);
    assert_eq!(first["data"]["scenes"][0]["id"], "s01");
    assert_eq!(first["data"]["next_offset"], 1);
    let tail = film.good(&call("page-2", "film_state", json!({"offset":1,"limit":1})))?;
    assert_eq!(tail["data"]["scenes"][0]["id"], "s02");
    assert!(tail["data"]["next_offset"].is_null());
    let detail = film.good(&call(
        "line-page",
        "film_state",
        json!({"scene_id":"s01","offset":1,"limit":1}),
    ))?;
    assert_eq!(
        detail["data"]["scene"]["narration"],
        json!(["Second sentence."])
    );
    assert_eq!(detail["data"]["scene"]["sentence_ids"], json!(["line-b"]));
    assert_eq!(
        detail["data"]["written_sha256"],
        json!([project::digest(&json!("Second sentence."))?])
    );
    assert_eq!(detail["data"]["selected_seeds"], json!([null]));
    assert_eq!(detail["revision"], first["revision"]);
    film.refuses(&call("too-large", "film_history", json!({"limit":65})))?;
    assert_eq!(film.files()?, before);

    let edit = call(
        "edit-a",
        "set_sentence_text",
        set_line(&first["revision"], "Director wrote this."),
    );
    let changed = film.good(&edit)?;
    assert_eq!(changed["changed"], true);
    assert_eq!(changed["entry"]["actor"], "director");
    assert_eq!(
        film.script()?["scenes"][0]["narration"][0],
        "Director wrote this."
    );
    let saved = film.state()?;
    let first_entry = &saved["history"][0];
    assert_eq!(first_entry["command"], "set_sentence_text");
    assert_eq!(first_entry["actor"], "director");
    assert_eq!(
        first_entry["origin"],
        json!({"provider":"codex","session_id":"session-local","turn_id":"turn-local"})
    );

    let after = film.files()?;
    let replay = film.good(&edit)?;
    assert_eq!(replay["replayed"], true);
    assert_eq!(film.files()?, after);
    let mut conflict = edit.clone();
    conflict["args"]["text"] = json!("Different use of the same call.");
    film.error_code(&conflict, "request_conflict")?;
    let mut changed_bound = edit.clone();
    changed_bound["args"]["reviewed_revision"] = changed["revision"].clone();
    film.error_code(&changed_bound, "request_conflict")?;
    film.error_code(
        &call(
            "new-call",
            "set_sentence_text",
            set_line(&first["revision"], "Old view."),
        ),
        "stale_revision",
    )?;

    film.host_edit("undo", json!({}))?;
    assert_eq!(
        film.script()?["scenes"][0]["narration"][0],
        "First sentence."
    );
    let redo = call(
        "redo",
        "redo",
        json!({"reviewed_revision":film.revision()?}),
    );
    let done = film.good(&redo)?;
    assert_eq!(done["entry"]["actor"], "director");
    assert_eq!(
        film.script()?["scenes"][0]["narration"][0],
        "Director wrote this."
    );
    let history = film.good(&call(
        "history",
        "film_history",
        json!({"offset":0,"limit":2}),
    ))?;
    assert_eq!(history["data"]["total"], 3);
    assert_eq!(history["data"]["next_offset"], 2);
    assert_eq!(history["data"]["entries"][0]["actor"], "director");
    assert_eq!(history["data"]["entries"][1]["actor"], "user");
    assert!(history["data"]["entries"][0].get("inverse").is_none());
    let oldest = film.good(&call(
        "history-old",
        "film_history",
        json!({"offset":2,"limit":1}),
    ))?;
    assert_eq!(oldest["data"]["entries"][0]["actor"], "director");
    let durable = film.state()?;
    assert!(durable["history"][1].get("origin").is_none());
    assert_eq!(durable["history"][2]["origin"], first_entry["origin"]);
    Ok(())
}

#[test]
fn human_approvals_and_dictionary_paths_stay_outside_director_edits() -> Result<()> {
    let film = Film::new()?;
    for cmd in [
        "approve_stage",
        "unapprove_stage",
        "select_pronunciation_dictionary",
        "publish",
    ] {
        let mut req = call("denied", cmd, json!({"reviewed_revision":film.revision()?}));
        req["confirmed"] = json!(true);
        film.error_code(&req, "command_unavailable")?;
    }
    film.host_edit("approve_stage", script_gate(&film)?)?;
    for action in ["undo", "redo"] {
        let mut req = call(
            action,
            action,
            json!({"reviewed_revision":film.revision()?}),
        );
        req["confirmed"] = json!(true);
        film.error_code(&req, "command_unavailable")?;
        if action == "undo" {
            assert!(film.state()?["approved_script"].is_string());
            film.host_edit("undo", json!({}))?;
        }
    }

    let dict = film._temp.path().join(format!("{PRIVATE}.json"));
    project::write(
        &dict,
        &json!({"version":1,"entries":[{"written":"LED","spoken":"ell ee dee"}]}),
    )?;
    film.host_edit("select_pronunciation_dictionary", json!({"path":dict}))?;
    film.good(&call("read-state", "film_state", json!({})))?;
    let page = film.good(&call("read-private", "film_history", json!({})))?;
    assert_eq!(
        page["data"]["entries"][0]["command"],
        "select_pronunciation_dictionary"
    );
    assert!(page["data"]["entries"][0].get("args").is_none());
    let mut reverse = call(
        "undo-dictionary",
        "undo",
        json!({"reviewed_revision":film.revision()?}),
    );
    reverse["confirmed"] = json!(true);
    film.error_code(&reverse, "command_unavailable")?;
    film.host_edit("undo", json!({}))?;
    let mut redo = call(
        "redo-dictionary",
        "redo",
        json!({"reviewed_revision":film.revision()?}),
    );
    redo["confirmed"] = json!(true);
    film.error_code(&redo, "command_unavailable")?;
    Ok(())
}

#[test]
fn manual_and_pinned_changes_require_current_host_confirmation() -> Result<()> {
    let film = Film::new()?;
    let mut state = film.state()?;
    state["settings"] = json!({"mode":{"value":"manual"}});
    project::write(&film.dir.join("state.json"), &state)?;
    let view = film.good(&call("manual-view", "film_state", json!({})))?;
    assert_eq!(view["data"]["manual"], true);
    let mut req = call(
        "manual",
        "set_sentence_text",
        set_line(&view["revision"], "Confirmed manual change."),
    );
    film.error_code(&req, "confirmation_required")?;
    let mut fake = req.clone();
    fake["args"]["confirmed"] = json!(true);
    film.error_code(&fake, "invalid_request")?;
    film.host_edit(
        "set_sentence_text",
        json!({"scene_id":"s02","sentence_id":"line-c","text":"A user changed this."}),
    )?;
    req["confirmed"] = json!(true);
    film.error_code(&req, "stale_revision")?;
    req["args"]["reviewed_revision"] = film.revision()?;
    film.good(&req)?;
    assert_eq!(
        film.script()?["scenes"][0]["narration"][0],
        "Confirmed manual change."
    );

    let mut state = film.state()?;
    let written = project::digest(&film.script()?["scenes"][0]["narration"][0])?;
    state["settings"] = json!({"voice_takes":{"source":"user","pinned":true,"value":{
        "s01":{"line-a":{"seed":107,"written_sha256":written}}
    }}});
    project::write(&film.dir.join("state.json"), &state)?;
    let pick = call(
        "clear-pick",
        "take_pick",
        json!({
            "scene_id":"s01","sentence_id":"line-a","written_sha256":written,
            "seed":null,"reviewed_revision":film.revision()?
        }),
    );
    film.error_code(&pick, "confirmation_required")?;
    let mut confirmed = pick;
    confirmed["confirmed"] = json!(true);
    let changed = film.good(&confirmed)?;
    assert_eq!(changed["entry"]["actor"], "director");
    assert!(
        film.state()?
            .pointer("/settings/voice_takes/value/s01/line-a")
            .is_none()
    );
    Ok(())
}

#[test]
fn edits_refuse_forged_arguments_and_support_structural_scene_commands() -> Result<()> {
    let film = Film::new()?;
    let rev = film.revision()?;
    for field in ["actor", "origin", "request_id", "turn_id", "project"] {
        let mut req = call(
            "fake-argument",
            "set_sentence_text",
            set_line(&rev, "Should be refused."),
        );
        req["args"][field] = json!(PRIVATE);
        film.error_code(&req, "invalid_request")?;
    }
    let mut unknown = call("fake-envelope", "film_state", json!({}));
    unknown["provider_override"] = json!(PRIVATE);
    film.refuses(&unknown)?;
    let scene =
        json!({"id":"s03","template":"title","params":{"title":"Added"},"narration":["More."]});
    for (name, mut args) in [
        ("add_scene", json!({"scene":scene,"before_scene_id":"s02"})),
        (
            "move_scene",
            json!({"scene_id":"s03","before_scene_id":"s01"}),
        ),
        (
            "set_scene_params",
            json!({"scene_id":"s03","params":{"title":"Revised title"}}),
        ),
        ("remove_scene", json!({"scene_id":"s03"})),
    ] {
        args["reviewed_revision"] = film.revision()?;
        let mut req = call(name, name, args);
        req["provider"] = json!("claude");
        if name == "remove_scene" {
            let confirmation = film.refuses(&req)?;
            assert_eq!(confirmation["code"], "confirmation_required");
            assert_eq!(confirmation["target"]["scene_id"], "s03");
            req["confirmed"] = json!(true);
        }
        let reply = film.good(&req)?;
        assert_eq!(reply["changed"], true);
        let saved = film.state()?;
        assert_eq!(
            saved["history"].as_array().unwrap().last().unwrap()["origin"]["provider"],
            "claude"
        );
    }
    assert_eq!(film.script()?["scenes"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn journal_recovery_and_distinct_turns_preserve_director_origin() -> Result<()> {
    let film = Film::new()?;
    let initial_state = film.state()?;
    let initial_script = film.script()?;
    let first_revision = film.revision()?;
    let first = call(
        "call-1",
        "set_sentence_text",
        set_line(&first_revision, "A saved edit."),
    );
    film.good(&first)?;
    let final_script = film.script()?;
    let final_state = film.state()?;
    let receipts = final_state["edit_receipts"]
        .as_object()
        .context("missing durable receipts")?;
    assert_eq!(receipts.len(), 1);
    let (key, receipt) = receipts.iter().next().unwrap();

    // Restore the two supported interruption points using this actual native
    // edit's journal values, including the generated receipt and audit origin.
    for script_on_disk in [&initial_script, &final_script] {
        let mut pending = initial_state.clone();
        pending["pending_edit"] = json!({
            "before_hash":project::digest(&initial_script)?, "script":final_script,
            "entry":final_state["history"][0], "stacks": final_state["edit_stacks"],
            "request_id":key, "request_digest":receipt["digest"]
        });
        project::write(&film.dir.join("state.json"), &pending)?;
        project::write(&film.dir.join("script.json"), script_on_disk)?;
        let reopened = film.good(&first)?;
        assert_eq!(reopened["replayed"], true);
        let state = film.state()?;
        assert_eq!(state["history"], final_state["history"]);
        assert_eq!(state["edit_receipts"], final_state["edit_receipts"]);
        assert!(state["pending_edit"].is_null());
        assert_eq!(film.script()?, final_script);
    }

    let mut next = call(
        "call-1",
        "set_sentence_text",
        set_line(&film.revision()?, "A second session."),
    );
    next["session_id"] = json!("session-next");
    next["turn_id"] = json!("turn-next");
    next["provider"] = json!("claude");
    assert_eq!(film.good(&next)?["replayed"], false);
    let state = film.state()?;
    let rows = state["history"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0]["request_id"], rows[1]["request_id"]);
    assert_eq!(
        rows[1]["origin"],
        json!({"provider":"claude","session_id":"session-next","turn_id":"turn-next"})
    );
    Ok(())
}

#[test]
fn legacy_scripts_publish_generated_ids_only_with_a_semantic_change() -> Result<()> {
    let film = Film::new()?;
    let mut script = film.script()?;
    for scene in script["scenes"].as_array_mut().unwrap() {
        scene.as_object_mut().unwrap().remove("sentence_ids");
        scene.as_object_mut().unwrap().remove("element_ids");
    }
    project::write(&film.dir.join("script.json"), &script)?;
    let original = fs::read(film.dir.join("script.json"))?;
    let view = film.good(&call(
        "legacy-view",
        "film_state",
        json!({"scene_id":"s01"}),
    ))?;
    let id = &view["data"]["scene"]["sentence_ids"][0];
    assert!(id.as_str().is_some_and(|id| !id.is_empty()));
    let args = |rev: &Value, text: &str| json!({"scene_id":"s01","sentence_id":id,"reviewed_revision":rev,"text":text});
    let noop = film.good(&call(
        "noop",
        "set_sentence_text",
        args(&view["revision"], "First sentence."),
    ))?;
    assert_eq!(noop["changed"], false);
    assert_eq!(fs::read(film.dir.join("script.json"))?, original);
    assert_eq!(
        film.state()?["history"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        0
    );
    film.good(&call(
        "legacy-real",
        "set_sentence_text",
        args(&film.revision()?, "Revised legacy line."),
    ))?;
    assert_eq!(film.script()?["scenes"][0]["sentence_ids"][0], *id);
    assert_eq!(
        film.script()?["scenes"][0]["narration"][0],
        "Revised legacy line."
    );
    Ok(())
}

fn confirmed_change(
    film: &Film,
    id: &str,
    command: &str,
    mut args: Value,
    expected_target: Value,
) -> Result<()> {
    args["reviewed_revision"] = film.revision()?;
    let mut packet = call(id, command, args);
    packet["ask_before_large_changes"] = json!(true);
    let challenge = film.refuses(&packet)?;
    assert_eq!(challenge["code"], "confirmation_required");
    for (field, value) in expected_target.as_object().unwrap() {
        assert_eq!(
            challenge["target"].get(field),
            Some(value),
            "confirmation for {id}: {challenge}"
        );
    }
    for private in [
        "args",
        "inverse",
        "origin",
        "reviewed_revision",
        "narration",
    ] {
        assert!(challenge["target"].get(private).is_none(), "{challenge}");
    }
    packet["confirmed"] = json!(true);
    assert_eq!(film.good(&packet)?["changed"], true);
    Ok(())
}

#[test]
fn ask_before_large_changes_previews_each_direct_and_inverse_scene_operation() -> Result<()> {
    let film = Film::new()?;
    let scene = json!({"id":"s03","template":"title","params":{"title":"Third"},"narration":["Another line."]});
    let structural = |command: &str, before: &str| json!({"command":command,"scene_id":"s03","before_scene_id":before});
    confirmed_change(
        &film,
        "insert",
        "add_scene",
        json!({"scene":scene,"before_scene_id":"s02"}),
        json!({"command":"add_scene","scene_id":"s03","template":"title","before_scene_id":"s02"}),
    )?;
    confirmed_change(
        &film,
        "move",
        "move_scene",
        json!({"scene_id":"s03","before_scene_id":"s01"}),
        structural("move_scene", "s01"),
    )?;
    confirmed_change(
        &film,
        "undo-move",
        "undo",
        json!({}),
        structural("move_scene", "s02"),
    )?;
    confirmed_change(
        &film,
        "redo-move",
        "redo",
        json!({}),
        structural("move_scene", "s01"),
    )?;
    confirmed_change(
        &film,
        "remove",
        "remove_scene",
        json!({"scene_id":"s03"}),
        json!({"command":"remove_scene","scene_id":"s03"}),
    )?;
    confirmed_change(
        &film,
        "undo-remove",
        "undo",
        json!({}),
        json!({"command":"add_scene","scene_id":"s03","before_scene_id":"s01","template":"title"}),
    )?;
    confirmed_change(
        &film,
        "redo-remove",
        "redo",
        json!({}),
        json!({"command":"remove_scene","scene_id":"s03"}),
    )?;

    // A removal from the end has no next neighbour. Show that exact destination on Undo.
    film.host_edit("remove_scene", json!({"scene_id":"s02"}))?;
    confirmed_change(
        &film,
        "undo-ending",
        "undo",
        json!({}),
        json!({"command":"add_scene","scene_id":"s02","template":"title","before_scene_id":null}),
    )?;
    let mut small = call(
        "small",
        "set_sentence_text",
        set_line(&film.revision()?, "One small revision."),
    );
    small["ask_before_large_changes"] = json!(true);
    assert_eq!(film.good(&small)?["changed"], true);
    film.host_edit("add_scene", json!({"scene":scene}))?;
    let mut undo = call(
        "undo-added-in-proceed",
        "undo",
        json!({"reviewed_revision":film.revision()?}),
    );
    undo["ask_before_large_changes"] = json!(false);
    let pending = film.refuses(&undo)?;
    assert_eq!(pending["code"], "confirmation_required");
    assert_eq!(pending["target"]["command"], "remove_scene");
    assert_eq!(pending["target"]["scene_id"], "s03");
    undo["confirmed"] = json!(true);
    film.good(&undo)?;
    let mut redo = call(
        "restore-added-in-proceed",
        "redo",
        json!({"reviewed_revision":film.revision()?}),
    );
    redo["ask_before_large_changes"] = json!(false);
    assert_eq!(film.good(&redo)?["changed"], true);
    Ok(())
}

#[test]
fn host_manual_and_saved_film_manual_independently_require_confirmation() -> Result<()> {
    let film = Film::new()?;
    let mut read = call("inspect", "film_state", json!({}));
    assert_eq!(film.good(&read)?["data"]["manual"], false);
    read["host_manual"] = json!(true);
    let view = film.good(&read)?;
    assert_eq!(view["data"]["manual"], true);
    let mut edit = call(
        "manual-host",
        "set_sentence_text",
        set_line(&view["revision"], "Host manual edit."),
    );
    edit["host_manual"] = json!(true);
    edit["ask_before_large_changes"] = json!(false);
    let refusal = film.refuses(&edit)?;
    assert_eq!(refusal["code"], "confirmation_required");
    assert_eq!(refusal["target"]["command"], "set_sentence_text");
    assert_eq!(refusal["target"]["scene_id"], "s01");
    assert_eq!(refusal["target"]["sentence_id"], "line-a");
    edit["confirmed"] = json!(true);
    assert_eq!(film.good(&edit)?["changed"], true);

    let mut undo = call(
        "host-undo",
        "undo",
        json!({"reviewed_revision":film.good(&read)?["revision"]}),
    );
    undo["host_manual"] = json!(true);
    let refused = film.refuses(&undo)?;
    assert_eq!(refused["code"], "confirmation_required");
    assert_eq!(refused["target"]["command"], "set_sentence_text");
    assert_eq!(refused["target"]["sentence_id"], "line-a");
    film.host_edit(
        "set_sentence_text",
        json!({"scene_id":"s02","sentence_id":"line-c","text":"New human edit."}),
    )?;
    undo["confirmed"] = json!(true);
    film.error_code(&undo, "stale_revision")?;

    let mut state = film.state()?;
    state["settings"]["mode"] = json!({"value":"manual"});
    project::write(&film.dir.join("state.json"), &state)?;
    read["host_manual"] = json!(false);
    let saved = film.good(&read)?;
    assert_eq!(saved["data"]["manual"], true);
    let mut action = call(
        "saved",
        "set_sentence_text",
        set_line(&saved["revision"], "Saved Manual edit."),
    );
    action["host_manual"] = json!(false);
    film.error_code(&action, "confirmation_required")?;
    Ok(())
}

/// S10 review (P2): a confirmation names the content it authorizes. An added
/// scene, a removed scene and the scene an Undo restores each carry a bounded
/// preview of their words and on-screen parameters.
#[test]
fn confirmations_preview_the_added_removed_and_restored_scene() -> Result<()> {
    let film = Film::new()?;
    let long = format!("{}.", "x".repeat(299));
    let words = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let mut lines: Vec<Value> = words.iter().map(|n| json!(format!("Line {n}."))).collect();
    lines[0] = json!(long);
    let scene = json!({"id":"s03","template":"title","params":{"title":"Third"},"narration":lines});
    let mut add = call(
        "preview-add",
        "add_scene",
        json!({"scene":scene,"before_scene_id":"s02","reviewed_revision":film.revision()?}),
    );
    add["ask_before_large_changes"] = json!(true);
    let asked = film.refuses(&add)?;
    let preview = &asked["target"]["preview"];
    assert_eq!(preview["sentence_count"], 9, "{asked}");
    let shown = preview["narration"].as_array().unwrap();
    assert_eq!(shown.len(), 8, "at most eight lines are shown");
    assert_eq!(shown[0].as_str().unwrap().chars().count(), 241, "a long line is cut at 240 characters and marked");
    assert_eq!(shown[1], "Line two.");
    assert_eq!(preview["params"], json!({"title":"Third"}));
    add["confirmed"] = json!(true);
    film.good(&add)?;

    let mut remove = call(
        "preview-remove",
        "remove_scene",
        json!({"scene_id":"s01","reviewed_revision":film.revision()?}),
    );
    let asked = film.refuses(&remove)?;
    assert_eq!(asked["target"]["preview"]["narration"], json!(["First sentence.", "Second sentence."]));
    assert_eq!(asked["target"]["preview"]["params"], json!({"title":"Opening"}));
    assert_eq!(asked["target"]["template"], "title");
    remove["confirmed"] = json!(true);
    film.good(&remove)?;

    // Undo of that deletion: the request names only a revision; the card shows the scene it restores.
    let mut undo = call("preview-undo", "undo", json!({"reviewed_revision":film.revision()?}));
    undo["ask_before_large_changes"] = json!(true);
    let asked = film.refuses(&undo)?;
    assert_eq!(asked["target"]["command"], "add_scene");
    assert_eq!(asked["target"]["scene_id"], "s01");
    assert_eq!(asked["target"]["preview"]["narration"], json!(["First sentence.", "Second sentence."]));
    assert_eq!(asked["target"]["preview"]["sentence_count"], 2);
    for private in ["args", "inverse", "origin", "reviewed_revision", "narration"] {
        assert!(asked["target"].get(private).is_none(), "{asked}");
    }
    Ok(())
}

/// S10 review (P2): in Auto, rewriting a line whose take the user pinned would
/// leave the pin dormant, so it asks first and names the pinned take. A line
/// without a pinned take, or a pin already dormant, does not ask.
#[test]
fn rewriting_a_line_with_a_pinned_take_asks_even_in_auto() -> Result<()> {
    let film = Film::new()?;
    let written = project::digest(&json!("First sentence."))?;
    let mut state = film.state()?;
    state["settings"] = json!({"voice_takes":{"source":"user","pinned":true,"value":{
        "s01":{"line-a":{"seed":107,"written_sha256":written},
               "line-b":{"seed":9,"written_sha256":"0".repeat(64)}}
    }}});
    project::write(&film.dir.join("state.json"), &state)?;
    let mut rewrite = call("pinned-rewrite", "set_sentence_text", set_line(&film.revision()?, "A new first sentence."));
    rewrite["ask_before_large_changes"] = json!(false);
    let asked = film.refuses(&rewrite)?;
    assert_eq!(asked["code"], "confirmation_required", "{asked}");
    assert_eq!(asked["target"]["pinned_take"], json!({"seed":107}));
    assert_eq!(asked["target"]["text"], "A new first sentence.");
    // The dormant pin on line-b (its digest no longer matches) does not ask.
    let mut other = call(
        "dormant-rewrite",
        "set_sentence_text",
        json!({"reviewed_revision":film.revision()?,"scene_id":"s01","sentence_id":"line-b","text":"Changed freely."}),
    );
    other["ask_before_large_changes"] = json!(false);
    assert_eq!(film.good(&other)?["changed"], true);
    // Unpinned takes do not ask either.
    let mut state = film.state()?;
    state["settings"]["voice_takes"]["pinned"] = json!(false);
    project::write(&film.dir.join("state.json"), &state)?;
    rewrite["args"]["reviewed_revision"] = film.revision()?;
    assert_eq!(film.good(&rewrite)?["changed"], true);
    Ok(())
}
