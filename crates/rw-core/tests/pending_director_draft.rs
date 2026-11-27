//! A writer handoff enters the normal review gate. Everything after that goes
//! through the public review, Director and approval commands in fresh processes.
use anyhow::{Context, Result, ensure};
use rw_core::{
    draft,
    project::{self, Project},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};

fn setup(root: &Path, opening_layer: Option<Value>) -> Result<Value> {
    fs::write(
        root.join("brief.md"),
        "Introduce Arch with an opening and a closing card.",
    )?;
    fs::create_dir(root.join("handoffs"))?;
    let mut p = Project::open(root)?;
    let mut proposal = json!({"aspect_ratio":"9:16",
        "script":{"version":2,"title":"Original title","scenes":[
            {"id":"opening","timing":{"kind":"silent","duration_ms":700},"layers":[
                {"id":"paper","kind":"shape","shape":"rect","fill":"#ffffff"},
                {"id":"mark","kind":"logo","source":"brand"}]},
            {"id":"closing","timing":{"kind":"silent","duration_ms":500},"layers":[
                {"id":"title","kind":"text","style":"title","text":"Close"}]}]},
        "style":serde_json::from_str::<Value>(include_str!("../../rw-motion/looks/explainer.json"))?,
        "brand":{"version":1,"id":"arch","name":"Arch","palette":{"accent":"#AABB44"},
            "type":{"heading":{"bundled":"Inter SemiBold"},"body":{"bundled":"Source Serif 4 Regular"}},
            "logo":{"svg":"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'><circle cx='10' cy='10' r='5'/></svg>"},
            "intro":null,"outro":null}});
    if let Some(layer) = opening_layer {
        proposal["script"]["scenes"][0]["layers"][0] = layer;
    }
    let handoff = root.join("handoffs/draft-81.json");
    project::write(
        &handoff,
        &json!({"brief_sha256":project::project_hash(&root.join("brief.md"))?,
        "base_revision":draft::base_revision(&p)?,"draft":proposal}),
    )?;
    draft::receive(
        &mut p,
        &json!({"ok":true,"status":"draft_ready","stage":"script","request_id":"81",
        "session_id":"writer-81","provider":"codex","draft_file":"handoffs/draft-81.json",
        "draft_sha256":project::project_hash(&handoff)?}),
    )?;
    Ok(proposal)
}

fn rw() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rw"))
}

fn native(cmd: &mut Command, input: Option<&Value>, success: bool) -> Result<Value> {
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().context("Missing Director input pipe.")?;
        serde_json::to_writer(&mut stdin, input)?;
        writeln!(stdin)?;
    }
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success() == success,
        "Unexpected exit {}: {} {}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(serde_json::from_slice(&result.stdout)?)
}

fn request(id: &str, name: &str, args: Value) -> Value {
    json!({"protocol":1,"provider":"codex","session_id":"director-test","turn_id":"edit-turn",
        "call_id":id,"command":name,"args":args})
}

fn revise(id: &str, revision: &Value, path: &str, value: &str) -> Value {
    request(
        id,
        "revise_pending_draft",
        json!({"reviewed_draft_revision":revision,
        "edits":[{"op":"replace","path":path,"value":value}]}),
    )
}

fn make_for_review(root: &Path) -> std::io::Result<std::process::Output> {
    rw().args(["film", "make"])
        .arg(root)
        .args(["--review-script", "stop", "--agents"])
        .arg(root.join("absent-writer.exe"))
        .output()
}

#[test]
fn pre_guard_pending_draft_reports_layout_and_can_be_repaired() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut before = setup(root, None)?;
    // Reproduce a bound handoff that the 0.3.2 writer and engine accepted.
    before["script"]["scenes"][1]["layers"][0]["transform"] = json!({"x":0.9});
    let path = root.join("handoffs/draft-81.json");
    let mut envelope = project::read(&path)?;
    envelope["draft"] = before.clone();
    project::write(&path, &envelope)?;
    let mut p = Project::open(root)?;
    let revision = project::digest(&json!(["writer-draft-v2", envelope["base_revision"],
        envelope["brief_sha256"], before, before, []]))?;
    let pending = p.state.pending_draft.as_mut().unwrap();
    pending["draft_revision"] = json!(revision);
    pending["report"]["draft_sha256"] = json!(project::project_hash(&path)?);
    p.save()?;
    let review = draft::review(&p)?;
    assert_eq!(review["draft_revision"], revision);
    assert!(review["layout_issues"].to_string().contains("title-safe"));
    assert!(draft::approve(&mut p, &revision).is_err());
    assert!(!root.join("script.json").exists());
    drop(p);
    let repair = request("repair-title", "revise_pending_draft",
        json!({"reviewed_draft_revision":revision,"edits":[{"op":"replace",
        "path":"/script/scenes/1/layers/0/transform","value":{"x":0,"y":0,"width":1,"height":1}}]}));
    let revised = native(rw().args(["director-tool","--project"]).arg(root),Some(&repair),true)?;
    assert_eq!(revised["changed"], true, "{revised}");
    let mut p = Project::open(root)?;
    draft::approve(&mut p, revised["draft_revision"].as_str().unwrap())?;
    Ok(())
}

fn retitle(root: &Path) -> Result<Value> {
    let original = native(
        rw().args(["film", "review"])
            .arg(root)
            .args(["--stage", "script"]),
        None,
        true,
    )?;
    let edit = revise(
        "save-title",
        &original["draft_revision"],
        "/script/title",
        "A different opening",
    );
    native(
        rw().args(["director-tool", "--project"]).arg(root),
        Some(&edit),
        true,
    )
}

#[test]
fn make_preserves_director_revision_when_review_inputs_are_unavailable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    setup(root, None)?;
    let state = || project::read(&root.join("state.json"));
    let edit_receipt = retitle(root)?;
    ensure!(edit_receipt["changed"] == true, "{edit_receipt}");
    let edited = state()?;
    let pending = &edited["pending_draft"];
    ensure!(
        pending["amendment"].is_object()
            && pending["revised_draft"]["script"]["title"] == "A different opening"
    );
    let check_blocked = || -> Result<()> {
        let result = make_for_review(root)?;
        ensure!(
            !result.status.success(),
            "Make accepted an unreadable proposal"
        );
        let after = state()?;
        ensure!(
            after["pending_draft"] == *pending,
            "Make discarded or changed the saved Director revision"
        );
        ensure!(
            after["stages"]["script"] == edited["stages"]["script"],
            "Make changed the pending script stage"
        );
        ensure!(!root.join("script.json").exists());
        Ok(())
    };
    let brief = root.join("brief.md");
    let handoff = root.join("handoffs/draft-81.json");
    for file in [&handoff, &brief] {
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(file)?;
        check_blocked()?;
        drop(lock);
    }
    let offline = root.join("handoffs/offline.json");
    fs::rename(&handoff, &offline)?;
    check_blocked()?;
    fs::rename(&offline, &handoff)?;

    let restored = make_for_review(root)?;
    ensure!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stdout)
    );
    let review: Value = serde_json::from_slice(&restored.stdout)?;
    assert_eq!(review["status"], "awaiting_review");
    assert_eq!(review["draft_revision"], edit_receipt["draft_revision"]);
    assert_eq!(review["draft"], pending["revised_draft"]);
    assert_eq!(review["amendment"], pending["amendment"]);
    assert_eq!(review["writer"], pending["report"]);

    fs::write(&brief, "A replacement brief.")?;
    let stale = make_for_review(root)?;
    ensure!(
        !stale.status.success(),
        "A new draft requires the missing writer"
    );
    ensure!(
        state()?["pending_draft"].is_null(),
        "Make reused the edit against a different brief"
    );
    Ok(())
}

#[test]
fn make_distinguishes_unavailable_photo_aliases_from_replaced_bytes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let photo = root.join("assets/photo.jpg");
    let copy = root.join("assets/copy.jpg");
    let bytes = include_bytes!("../../rw-agents/mcp-sdk/tests/pixel.jpg");
    fs::create_dir(root.join("assets"))?;
    fs::write(&photo, bytes)?;
    fs::write(&copy, bytes)?;
    let id = project::file_hash(&photo)?;
    let rows = ["assets/photo.jpg", "assets/copy.jpg"]
        .map(|file| json!({"file":file,"id":id,"kind":"photo","width":1,"height":1}));
    project::write(
        &root.join("asset-index.json"),
        &json!({"version":1,"assets":rows}),
    )?;
    setup(
        root,
        Some(json!({"kind":"photo","id":"opening-photo","asset":id})),
    )?;
    let receipt = retitle(root)?;
    ensure!(receipt["changed"] == true, "{receipt}");
    let state = || project::read(&root.join("state.json"));
    let pending = state()?["pending_draft"].clone();
    let preserved = |unavailable: &str| -> Result<()> {
        ensure!(!make_for_review(root)?.status.success());
        ensure!(
            state()?["pending_draft"] == pending,
            "Make discarded an amendment while {unavailable} was unavailable"
        );
        Ok(())
    };
    let index = root.join("asset-index.json");
    let offline_index = root.join("offline-index.json");
    fs::rename(&index, &offline_index)?;
    preserved("the asset index")?;
    fs::rename(&offline_index, &index)?;
    fs::write(&photo, b"replacement bytes")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)?;
    preserved("the locked copy of the photo")?;
    drop(lock);
    fs::rename(&copy, root.join("offline.jpg"))?;
    preserved("the offline copy of the photo")?;
    fs::rename(root.join("offline.jpg"), &copy)?;
    fs::write(&photo, bytes)?;
    let restored = make_for_review(root)?;
    ensure!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stdout)
    );
    let restored: Value = serde_json::from_slice(&restored.stdout)?;
    assert_eq!(restored["draft_revision"], receipt["draft_revision"]);
    assert_eq!(restored["draft"], pending["revised_draft"]);

    fs::write(&photo, b"new first photo")?;
    fs::write(&copy, b"new second photo")?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        state()?["pending_draft"].is_null(),
        "Make kept a draft bound to two replaced photo files"
    );
    Ok(())
}

fn apply_lut_look(root: &Path) -> Result<String> {
    let source = root.join("assets/grade.cube");
    fs::create_dir(root.join("assets"))?;
    let lut = b"LUT_1D_SIZE 2\n0 0 0\n1 1 1\n";
    fs::write(&source, lut)?;
    let id = project::file_hash(&source)?;
    project::write(
        &root.join("asset-index.json"),
        &json!({"version":1,"assets":[{"id":id,"file":"assets/grade.cube","kind":"lut"}]}),
    )?;
    let mut look: Value =
        serde_json::from_str(include_str!("../../rw-motion/looks/explainer.json"))?;
    look["effects"] = json!([{"kind":"lut","asset":id,"amount":0.5}]);
    set_look(root, &look)?;
    Ok(id)
}

fn set_look(root: &Path, look: &Value) -> Result<()> {
    let input = root.join("look.json");
    project::write(&input, look)?;
    let current = native(rw().args(["film", "style", "get"]).arg(root), None, true)?;
    native(
        rw().args(["film", "style", "set"])
            .arg(root)
            .arg("--input")
            .arg(&input)
            .arg("--reviewed-revision")
            .arg(current["revision"].as_str().unwrap()),
        None,
        true,
    )?;
    Ok(())
}

#[test]
fn make_preserves_amendment_when_an_applied_look_loses_its_lut_pin() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let id = apply_lut_look(root)?;
    setup(root, None)?;
    let receipt = retitle(root)?;
    ensure!(receipt["changed"] == true, "{receipt}");
    let state_file = root.join("state.json");
    let mut state = project::read(&state_file)?;
    let pin = root.join(format!("design/files/{id}.cube"));
    let metadata = root.join(format!("design/files/{id}.lut.json"));
    for legacy in [false, true] {
        if legacy {
            let saved = state["pending_draft"].as_object_mut().unwrap();
            saved.remove("design_files");
            saved.remove("design_documents");
            saved.remove("reviewed_edit_count");
            project::write(&state_file, &state)?;
        }
        let pending = &state["pending_draft"];
        let definition = root.join("design/style.json");
        for path in [&pin, &metadata, &definition] {
            let offline = root.join("offline-design-pin");
            fs::rename(path, &offline)?;
            ensure!(!make_for_review(root)?.status.success());
            ensure!(
                project::read(&state_file)?["pending_draft"] == *pending,
                "A missing design pin at {} erased the amendment",
                path.display()
            );
            fs::rename(&offline, path)?;
            let restored = native(
                rw().args(["film", "make"])
                    .arg(root)
                    .args(["--review-script", "stop", "--agents"])
                    .arg(root.join("absent-writer.exe")),
                None,
                true,
            )?;
            assert_eq!(restored["draft_revision"], receipt["draft_revision"]);
            assert_eq!(restored["draft"], pending["revised_draft"]);
            assert_eq!(restored["writer"], pending["report"]);
            assert_eq!(restored["amendment"], pending["amendment"]);
            assert_eq!(project::read(&state_file)?["pending_draft"], *pending);
        }
    }
    fs::write(pin, b"changed portable LUT")?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(project::read(&root.join("state.json"))?["pending_draft"].is_null());
    Ok(())
}

#[test]
fn legacy_first_review_survives_an_offline_brand_definition() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let brand = root.join("design/brand.json");
    let offline = root.join("offline-brand.json");
    fs::create_dir_all(root.join("design/files"))?;
    project::write(
        &root.join("asset-index.json"),
        &json!({"version":1,"assets":[]}),
    )?;
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'><circle cx='10' cy='10' r='5'/></svg>";
    let source = root.join("logo.svg");
    fs::write(&source, svg)?;
    let logo = project::file_hash(&source)?;
    fs::copy(source, root.join(format!("design/files/{logo}.svg")))?;
    project::write(&brand, &json!({"version":1,"id":"arch","name":"Arch",
        "palette":{"accent":"#AABB44"},"type":{"heading":{"bundled":"Inter SemiBold"},
        "body":{"bundled":"Source Serif 4 Regular"}},"logo":{"svg":svg},"intro":null,"outro":null}))?;
    setup(root, None)?;
    let state_file = root.join("state.json");
    let mut state = project::read(&state_file)?;
    let pending = json!({"report":state["pending_draft"]["report"],
        "draft_revision":state["pending_draft"]["draft_revision"]});
    state["pending_draft"] = pending.clone();
    project::write(&state_file, &state)?;
    fs::rename(&brand, &offline)?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(project::read(&state_file)?["pending_draft"] == pending,
        "An offline brand erased the original 0.3.0 writer review");
    fs::rename(&offline, &brand)?;
    let result = make_for_review(root)?;
    ensure!(result.status.success());
    let restored: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(restored["draft_revision"], pending["draft_revision"]);
    assert_eq!(restored["writer"], pending["report"]);
    assert_eq!(project::read(&state_file)?["pending_draft"], pending);
    Ok(())
}

#[test]
fn make_accepts_an_applied_look_change_after_its_retired_pin_disappears() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let id = apply_lut_look(root)?;
    setup(root, None)?;
    ensure!(retitle(root)?["changed"] == true);
    fs::remove_file(root.join(format!("design/files/{id}.cube")))?;
    let look: Value = serde_json::from_str(include_str!("../../rw-motion/looks/explainer.json"))?;
    set_look(root, &look)?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        project::read(&root.join("state.json"))?["pending_draft"].is_null(),
        "A verified applied-style change still waited for a retired pin"
    );
    Ok(())
}

#[test]
fn make_recovers_and_invalidates_a_legacy_raw_lut_without_metadata() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let id = apply_lut_look(root)?;
    fs::remove_file(root.join(format!("design/files/{id}.lut.json")))?;
    setup(root, None)?;
    let receipt = retitle(root)?;
    ensure!(receipt["changed"] == true);
    let state_file = root.join("state.json");
    let mut legacy = project::read(&state_file)?;
    let saved = legacy["pending_draft"].as_object_mut().unwrap();
    saved.remove("design_files");
    saved.remove("design_documents");
    project::write(&state_file, &legacy)?;
    let pin = root.join(format!("design/files/{id}.cube"));
    let offline = root.join("offline-lut");
    fs::rename(&pin, &offline)?;
    ensure!(!make_for_review(root)?.status.success());
    assert_eq!(
        project::read(&state_file)?["pending_draft"],
        legacy["pending_draft"]
    );
    fs::rename(&offline, &pin)?;
    let restored = make_for_review(root)?;
    ensure!(restored.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&restored.stdout)?["draft_revision"],
        receipt["draft_revision"]
    );
    fs::write(pin, b"changed legacy LUT")?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        project::read(&state_file)?["pending_draft"].is_null(),
        "A readable changed legacy LUT still waited for pin metadata it never had"
    );
    Ok(())
}

#[test]
fn make_counts_verified_replacement_of_an_inactive_portable_photo_copy() -> Result<()> {
    check_portable_photo_review(false)?;
    check_portable_photo_review(true)
}

fn check_portable_photo_review(photo_added_by_director: bool) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let indexed = root.join("assets/opening.jpg");
    fs::create_dir(root.join("assets"))?;
    let bytes = include_bytes!("../../rw-agents/mcp-sdk/tests/pixel.jpg");
    fs::write(&indexed, bytes)?;
    let id = project::file_hash(&indexed)?;
    let mut row = json!({"file":"assets/opening.jpg","id":id,"kind":"photo","width":1,"height":1});
    project::write(
        &root.join("asset-index.json"),
        &json!({"version":1,"assets":[row]}),
    )?;
    // A former brand's typed copy remains resolvable without contributing to the applied design.
    fs::create_dir_all(root.join("design/files"))?;
    let portable = format!("design/files/{id}.jpg");
    row["file"] = json!(portable);
    let portable = root.join(portable);
    fs::write(&portable, bytes)?;
    let metadata = root.join(format!("design/files/{id}.photo.json"));
    project::write(&metadata, &row)?;
    let layer = json!({"kind":"photo","id":"opening-photo","asset":id});
    setup(root, (!photo_added_by_director).then_some(layer.clone()))?;
    let title = retitle(root)?;
    let receipt = if photo_added_by_director {
        let add_photo = request(
            "use-photo",
            "revise_pending_draft",
            json!({
                "reviewed_draft_revision":title["draft_revision"],
                "edits":[{"op":"replace","path":"/script/scenes/0/layers/0","value":layer}]
            }),
        );
        native(
            rw().args(["director-tool", "--project"]).arg(root),
            Some(&add_photo),
            true,
        )?
    } else {
        title
    };
    ensure!(receipt["changed"] == true, "{receipt}");
    let state = || project::read(&root.join("state.json"));
    let pending = state()?["pending_draft"].clone();
    let files = root.join("design/files");
    let offline = root.join("offline-copy");
    for path in [&metadata, &files, &portable] {
        fs::write(&indexed, b"replacement indexed photo")?;
        fs::rename(path, &offline)?;
        ensure!(!make_for_review(root)?.status.success());
        ensure!(
            state()?["pending_draft"] == pending,
            "Make discarded the amendment while {} was offline",
            path.display()
        );
        fs::rename(&offline, path)?;
        fs::write(&indexed, bytes)?;
        let restored = make_for_review(root)?;
        ensure!(restored.status.success());
        let restored: Value = serde_json::from_slice(&restored.stdout)?;
        assert_eq!(restored["draft_revision"], receipt["draft_revision"]);
        assert_eq!(restored["amendment"], pending["amendment"]);
        assert_eq!(restored["draft"], pending["revised_draft"]);
    }
    fs::write(&indexed, b"replacement indexed photo")?;
    fs::write(&portable, b"replacement portable photo")?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        state()?["pending_draft"].is_null(),
        "Make kept the amendment after both indexed and portable copies opened with different bytes"
    );
    Ok(())
}

#[test]
fn a_reindexed_legacy_draft_can_be_archived_by_its_displayed_revision() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let index = root.join("asset-index.json");
    project::write(&index, &json!({"version":1,"assets":[]}))?;
    setup(root, None)?;
    let revision = retitle(root)?["draft_revision"].as_str().unwrap().to_owned();
    let state_file = root.join("state.json");
    let mut state = project::read(&state_file)?;
    let pending = state["pending_draft"].as_object_mut().unwrap();
    for field in ["design_documents","design_files","reviewed_edit_count","asset_index_present"] {
        pending.remove(field);
    }
    project::write(&state_file, &state)?;
    let handoff = root.join(state["pending_draft"]["report"]["draft_file"].as_str().unwrap());
    let original_bytes = fs::read(&handoff)?;
    let assets = root.join("assets");
    fs::create_dir_all(&assets)?;
    fs::write(assets.join("notes.txt"), "A newly indexed asset.")?;
    native(rw().args(["assets","index"]).arg(root), None, true)?;
    let result = make_for_review(root)?;
    ensure!(!result.status.success());
    let blocked: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(blocked["code"], "legacy_review_inputs", "No recovery offered: {blocked}");
    assert_eq!(blocked["draft_revision"], revision);
    let archive = |id: &str| rw().args(["film", "draft", "archive"]).arg(root)
        .args(["--reviewed-revision", id]).output();
    ensure!(!archive(&"a".repeat(64))?.status.success());
    ensure!(project::read(&state_file)?["pending_draft"] == state["pending_draft"]);
    let archived = archive(&revision)?;
    ensure!(archived.status.success(), "{}", String::from_utf8_lossy(&archived.stdout));
    let after = project::read(&state_file)?;
    assert!(after["pending_draft"].is_null());
    assert_eq!(after["archived_drafts"][&revision], state["pending_draft"]);
    assert_eq!(fs::read(handoff)?, original_bytes);
    assert!(!root.join("script.json").exists());
    Ok(())
}

#[test]
fn legacy_pending_amendment_survives_missing_index_and_detects_reindex() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let index = root.join("asset-index.json");
    project::write(&index, &json!({"version":1,"assets":[]}))?;
    setup(root, None)?;
    let receipt = retitle(root)?;
    ensure!(receipt["changed"] == true);
    // Pending reviews saved before index presence was recorded have the same amendment format.
    let state_file = root.join("state.json");
    let mut legacy = project::read(&state_file)?;
    legacy["pending_draft"]
        .as_object_mut()
        .unwrap()
        .remove("asset_index_present");
    project::write(&state_file, &legacy)?;
    let pending = &legacy["pending_draft"];
    let offline = root.join("offline-index.json");
    fs::rename(&index, &offline)?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        project::read(&state_file)?["pending_draft"] == *pending,
        "A missing index discarded the legacy amendment"
    );
    fs::rename(&offline, &index)?;
    let restored = make_for_review(root)?;
    ensure!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stdout)
    );
    let restored: Value = serde_json::from_slice(&restored.stdout)?;
    assert_eq!(restored["draft_revision"], receipt["draft_revision"]);
    assert_eq!(restored["draft"], pending["revised_draft"]);

    let photo = root.join("assets/new.jpg");
    fs::create_dir_all(photo.parent().unwrap())?;
    fs::write(
        &photo,
        include_bytes!("../../rw-agents/mcp-sdk/tests/pixel.jpg"),
    )?;
    let row = json!({"file":"assets/new.jpg","id":project::file_hash(&photo)?,"kind":"photo","width":1,"height":1});
    project::write(&index, &json!({"version":1,"assets":[row]}))?;
    ensure!(!make_for_review(root)?.status.success());
    ensure!(
        project::read(&state_file)?["pending_draft"].is_null(),
        "A readable changed index still requires a new draft"
    );
    Ok(())
}

#[test]
fn revise_a_pending_draft_over_stdio_and_replay_after_approval() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let proposal = setup(root, None)?;
    // Start from a legacy review of a film that never had an asset index.
    let state_file = root.join("state.json");
    let mut legacy = project::read(&state_file)?;
    legacy["pending_draft"]
        .as_object_mut()
        .unwrap()
        .remove("asset_index_present");
    project::write(&state_file, &legacy)?;
    let source = root.join("handoffs/draft-81.json");
    let original_bytes = fs::read(&source)?;
    let call = |req: &Value| {
        native(
            rw().args(["director-tool", "--project"]).arg(root),
            Some(req),
            true,
        )
    };
    let state = |args: Value| call(&request("read", "film_state", args));
    let review = || {
        native(
            rw().args(["film", "review"])
                .arg(root)
                .args(["--stage", "script"]),
            None,
            true,
        )
    };
    let approve = |revision: &Value, success: bool| {
        native(
            rw().args(["edit", "approve_stage", "--project"])
                .arg(root)
                .arg("--args")
                .arg(json!({"stage":"script","draft_revision":revision}).to_string()),
            None,
            success,
        )
    };
    let unpublished = || {
        for file in [
            "script.json",
            "film.json",
            "design/style.json",
            "design/brand.json",
        ] {
            assert!(!root.join(file).exists(), "{file} appeared before approval");
        }
    };

    let original = review()?;
    assert_eq!(original["draft"], proposal);
    let r0 = &original["draft_revision"];
    let published = state(json!({}))?;
    assert_eq!(published["data"]["pending_draft"], true, "{published}");
    assert_eq!(published["draft_revision"], *r0);
    assert!(
        published["data"]["scenes"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let page = state(json!({"view":"pending","limit":1}))?;
    assert_eq!(page["revision"], published["revision"]);
    assert_eq!(page["draft_revision"], *r0);
    assert_eq!(page["data"]["aspect_ratio"], "9:16");
    assert_eq!(page["data"]["scenes"].as_array().unwrap().len(), 1);
    assert_eq!(page["data"]["scenes"][0]["id"], "opening");
    assert_eq!(page["data"]["next_offset"], 1);
    let last = state(json!({"view":"pending","offset":1,"limit":1}))?;
    assert_eq!(last["data"]["scenes"][0]["id"], "closing");
    let layer = state(json!({"view":"pending","scene_id":"opening","offset":1,"limit":1}))?;
    assert_eq!(
        layer["data"]["scene"]["layers"],
        json!([proposal["script"]["scenes"][0]["layers"][1]])
    );
    for section in ["style", "brand"] {
        let design = state(json!({"view":"pending","section":section}))?;
        assert_eq!(design["data"]["value"], proposal[section], "{design}");
    }

    let mut first = revise("retitle", r0, "/script/title", "Revised title");
    first["host_manual"] = json!(true);
    assert_eq!(call(&first)?["code"], "confirmation_required");
    assert_eq!(review()?["draft_revision"], *r0);
    first["confirmed"] = json!(true);
    let saved = call(&first)?;
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["changed"], true);
    assert_eq!(saved["revision"], published["revision"]);
    let r1 = &saved["draft_revision"];
    assert!(r1.is_string() && r1 != r0);
    assert_eq!(review()?["draft"]["script"]["title"], "Revised title");
    assert_eq!(
        call(&revise("stale", r0, "/brand/name", "Outdated"))?["code"],
        "stale_draft_revision"
    );
    let invalid = revise(
        "invalid",
        r1,
        "/script/scenes/0/layers/0/kind",
        "unknown-layer",
    );
    assert_eq!(call(&invalid)?["code"], "invalid_draft");
    assert_eq!(review()?["draft_revision"], *r1);
    let conflict = revise("retitle", r0, "/script/title", "Different request");
    assert_eq!(call(&conflict)?["code"], "request_conflict");
    let second = call(&revise("rename-brand", r1, "/brand/name", "Arch Studio"))?;
    assert_eq!(second["ok"], true, "{second}");
    let r2 = &second["draft_revision"];
    assert!(r2.is_string() && r2 != r1);
    assert_eq!(call(&first)?, saved);
    assert_eq!(approve(r1, false)?["ok"], false);
    unpublished();
    assert_eq!(fs::read(&source)?, original_bytes);

    let final_review = review()?;
    let mut expected = proposal;
    expected["script"]["title"] = json!("Revised title");
    expected["brand"]["name"] = json!("Arch Studio");
    assert_eq!(final_review["draft"], expected);
    assert_eq!(final_review["draft_revision"], *r2);
    assert_eq!(approve(r2, true)?["ok"], true);
    assert_eq!(
        project::read(&root.join("script.json"))?,
        expected["script"]
    );
    assert_eq!(
        project::read(&root.join("design/style.json"))?,
        expected["style"]
    );
    assert_eq!(
        project::read(&root.join("design/brand.json"))?,
        expected["brand"]
    );
    assert_eq!(
        project::read(&root.join("film.json"))?["aspect_ratio"],
        "9:16"
    );
    assert_eq!(fs::read(source)?, original_bytes);
    assert_eq!(
        state(json!({"view":"pending"}))?["code"],
        "no_pending_draft"
    );
    assert_eq!(call(&first)?, saved);
    assert_eq!(call(&conflict)?["code"], "request_conflict");
    Ok(())
}
