//! Native commands for composition and library authoring. The host supplies the
//! project, library and selected attachment independently from model arguments.
use super::{Call, Project, refusal};
use crate::{assets, design, project, writer_tool};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use studio_library::design::Catalog;

pub(super) fn state(
    script: &Value,
    args: &Value,
    offset: usize,
    limit: usize,
    manual: bool,
) -> Result<Value> {
    let rows = script["scenes"].as_array().context("Missing scenes.")?;
    let next = offset.saturating_add(limit);
    if let Some(selected) = args["scene_id"].as_str() {
        let mut scene = rows
            .iter()
            .find(|s| s["id"] == selected)
            .context("Unknown scene.")?
            .clone();
        let mut total = 0;
        let mut counts = json!({});
        for field in ["layers", "narration", "sentence_ids"] {
            if let Some(array) = scene.get_mut(field).and_then(Value::as_array_mut) {
                total = total.max(array.len());
                counts[field] = json!(array.len());
                *array = array.iter().skip(offset).take(limit).cloned().collect();
            }
        }
        return Ok(
            json!({"version":2,"scene":scene,"counts":counts,"next_offset":(next<total).then_some(next),"manual":manual}),
        );
    }
    let scenes=rows.iter().skip(offset).take(limit).map(|s|json!({"id":s["id"],"timing":s["timing"],
        "layer_count":s["layers"].as_array().map(Vec::len),"sentence_count":s["narration"].as_array().map_or(0,Vec::len)})).collect::<Vec<_>>();
    Ok(
        json!({"version":2,"title":script["title"],"scenes":scenes,"scene_count":rows.len(),"next_offset":(next<rows.len()).then_some(next),"manual":manual}),
    )
}

pub(super) fn handles(command: &str) -> bool {
    matches!(
        command,
        "asset_index"
            | "asset_add"
            | "asset_remove"
            | "replace_composition"
            | "revise_pending_draft"
            | "upgrade_scenes"
            | "replace_scene"
            | "put_layer"
            | "move_layer"
            | "remove_layer"
            | "insert_sting"
            | "set_style"
            | "save_look"
            | "apply_look"
            | "save_brand"
            | "apply_brand"
            | "set_format"
            | "set_mix"
            | "mix_preview"
            | "render_film"
    )
}

fn asset_edit(p: &Project, call: &Call) -> Result<Value> {
    let exe = std::env::current_exe()?.with_file_name("ffmpeg.exe");
    let ffmpeg = exe.is_file().then_some(exe.as_path());
    let _pin = ffmpeg
        .map(|exe| crate::dirs::pin_sidecar(exe, "ffmpeg"))
        .transpose()?;
    let a = &call.args;
    let previous = design::optional_json(&p.dir.join("asset-index.json"))?;
    let result = match call.command.as_str() {
        "asset_index" => assets::index(p, ffmpeg)?,
        "asset_remove" => assets::remove(
            p,
            a["file"].as_str().context("Choose an indexed file.")?,
            a["expected_id"].as_str().context("Specify its asset id.")?,
            ffmpeg,
        )?,
        _ => {
            let grant = call
                .attachment
                .as_ref()
                .context("The user has not granted this attachment.")?;
            ensure!(
                a["attachment_id"] == grant.id,
                "Choose an attachment from this turn."
            );
            assets::add_granted(p, grant, ffmpeg)?
        }
    };
    let changed = result["file_changed"] == true || previous.as_ref() != result.get("index");
    let mut reply = json!({"ok":true, "changed":changed});
    match call.command.as_str() {
        "asset_add" => reply["added"] = result["file_changed"].clone(),
        "asset_remove" => reply["removed"] = result["file_changed"].clone(),
        _ => (),
    }
    if result["index_updated"] == false {
        reply["index_updated"] = json!(false);
        reply["message"] = result["message"].clone();
    } else {
        reply["asset_count"] = json!(result["index"]["assets"].as_array().map(Vec::len));
    }
    Ok(reply)
}

fn edit(
    p: &mut Project,
    call: &Call,
    film_id: &str,
    command: &str,
    mut args: Value,
    request: &str,
    reviewed: &str,
) -> Result<Value> {
    args.as_object_mut()
        .context("Expected edit arguments.")?
        .remove("reviewed_revision");
    let report = p.edit_as_director(command, args, &call.origin(), request, reviewed)?;
    super::mutation_reply(p, &call.command, report, film_id)
}

/// Finish the catalog-facing receipt for a journaled film edit before another
/// operation can advance the film revision after a restart.
pub(crate) fn finish_library_apply(p: &mut Project) -> Result<()> {
    let Some(op) = p.state.other.get("pending_library_apply").cloned() else {
        return Ok(());
    };
    let field = |k: &str| {
        op[k]
            .as_str()
            .context("Incomplete library application receipt.")
    };
    let request = field("request")?;
    if let Some(mut report) = p.director_replay(
        request,
        field("edit")?,
        &op["args"],
        &op["origin"],
        field("reviewed")?,
    )? {
        report.changed = report.entry.is_some();
        report.replayed = false;
        let mut reply = super::mutation_reply(p, field("command")?, report, field("film_id")?)?;
        reply["id"] = op["id"].clone();
        reply["library_revision"] = op["library_revision"].clone();
        p.state
            .other
            .entry("director_operations".into())
            .or_insert_with(|| json!({}))[request] = json!({"digest":op["digest"],"reply":reply});
    }
    // A missing inner receipt after finish_edit means the edit did not commit.
    p.state.other.remove("pending_library_apply");
    p.save()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FormatChange {
    request: String,
    checksum: String,
    reviewed: String,
    revision: String,
    aspect: String,
}

/// Save the exact reply revision before changing film.json. A film editor can
/// be the first caller after a restart, well before the Director retries.
fn stage_format(
    p: &mut Project,
    film_id: &str,
    request: &str,
    checksum: &str,
    reviewed: &str,
    aspect: &str,
) -> Result<()> {
    crate::format::describe(aspect)?;
    let script = design::optional_json(&p.dir.join("script.json"))?.unwrap_or_default();
    crate::format::check_layout(p,&script,aspect)?;
    let change = FormatChange {
        request: request.into(),
        checksum: checksum.into(),
        reviewed: reviewed.into(),
        revision: super::revision_for_format(p, &script, film_id, aspect)?,
        aspect: aspect.into(),
    };
    p.state.other.insert(
        "pending_director_format".into(),
        serde_json::to_value(change)?,
    );
    p.save()
}

pub(crate) fn finish_format(p: &mut Project) -> Result<Option<Value>> {
    let Some(pending) = p.state.other.get("pending_director_format") else {
        return Ok(None);
    };
    let change: FormatChange = serde_json::from_value(pending.clone())?;
    let mut reply = crate::format::describe(&change.aspect)?;
    let metadata = design::optional_json(&p.dir.join("film.json"))?.unwrap_or_default();
    // If film.json already contains the requested selection, keep its original
    // reply even when another editor has since changed the script.
    if metadata["aspect_ratio"] != change.aspect {
        if design::revision(p)? == change.reviewed {
            crate::format::inspect_or_set(p, Some(&change.aspect))?;
        } else {
            reply = refusal(
                "stale_revision",
                "The film changed. Read the current film revision before editing.",
            );
        }
    }
    if reply["ok"] == true {
        reply["command"] = json!("set_format");
        reply["changed"] = json!(change.reviewed != change.revision);
        reply["revision"] = json!(change.revision);
    }
    p.state.other.remove("pending_director_format");
    p.state
        .other
        .entry("director_operations".into())
        .or_insert_with(|| json!({}))[change.request] =
        json!({"digest":change.checksum,"reply":reply});
    p.save()?;
    Ok(Some(reply))
}

fn operation_digest(call: &Call) -> Result<String> {
    let lib_id = call
        .library
        .as_deref()
        .map(rw_agents::session::director_tools::folder_identity)
        .transpose()?;
    project::digest(&json!([
        call.command,
        call.args,
        call.origin(),
        lib_id,
        call.attachment.as_ref().map(|a| &a.id)
    ]))
}

pub(super) fn record<'a>(p: &'a Project, request: &str) -> Option<&'a Value> {
    p.state.other.get("director_operations")?.get(request)
}

pub(super) fn replay(record: &Value, call: &Call) -> Result<Value> {
    Ok(if record["digest"] == operation_digest(call)? {
        record["reply"].clone()
    } else {
        refusal(
            "request_conflict",
            "This call id already belongs to a different operation.",
        )
    })
}

pub(super) fn perform(
    p: &mut Project,
    call: &Call,
    film_id: &str,
    request: String,
    current: &str,
    library: Option<&Catalog>,
    production: impl FnOnce(&mut Project, &str, &Value) -> Result<Value>,
) -> Result<Value> {
    let cmd = call.command.as_str();
    let checksum = operation_digest(call)?;
    let args = &call.args;
    let save = matches!(cmd, "save_look" | "save_brand");
    // Both revisions belong to the original save, including when the library
    // committed it before the film persisted the Director's receipt.
    let library_save_reply = |mut reply: Value| {
        reply["changed"] = json!(reply["library_revision"] != args["library_revision"]);
        reply
    };
    let catalog_key = project::digest(&json!(request))?;
    if let Some(cat) = library {
        match cat.saved_operation(&catalog_key, &checksum) {
            Ok(Some(reply)) => return Ok(library_save_reply(reply)),
            Ok(None) => (),
            Err(e) if e.is::<studio_library::design::OperationConflict>() => {
                return Ok(refusal("request_conflict", &e.to_string()));
            }
            Err(e) => return Err(e),
        }
    }
    let reviewed = args["reviewed_revision"].as_str().unwrap_or_default();
    if p.state
        .edit_receipts
        .contains_key(&format!("director:{request}"))
    {
        let mut normalized = args.clone();
        normalized
            .as_object_mut()
            .context("Expected edit arguments.")?
            .remove("reviewed_revision");
        match p.director_replay(&request, cmd, &normalized, &call.origin(), reviewed) {
            Ok(Some(report)) => return super::mutation_reply(p, cmd, report, film_id),
            _ => {
                return Ok(refusal(
                    "request_conflict",
                    "This call id already belongs to another edit.",
                ));
            }
        }
    }
    if cmd == "revise_pending_draft" {
        let Some(pending) = &p.state.pending_draft else {
            return Ok(refusal("no_pending_draft", "There is no draft waiting for review."));
        };
        if args["reviewed_draft_revision"] != pending["draft_revision"] {
            return Ok(refusal("stale_draft_revision", "This draft changed. Review the current proposal before editing."));
        }
    } else if !save && reviewed != current {
        return Ok(refusal(
            "stale_revision",
            "The film changed. Read the current film revision before editing.",
        ));
    }
    if let Some(cat) = library
        && args["library_revision"].as_str() != Some(cat.revision()?.as_str())
    {
        return Ok(refusal(
            "stale_library_revision",
            "The library changed. Read the current library revision.",
        ));
    }
    if super::writable(cmd) || matches!(cmd, "undo" | "redo") {
        let script = design::optional_json(&p.dir.join("script.json"))?.unwrap_or_default();
        match super::permission(
            p,
            &script,
            cmd,
            args,
            call.ask_before_large_changes,
            super::is_manual(p) || call.host_manual,
        )? {
            super::Admission::Unavailable => {
                return Ok(refusal(
                    "command_unavailable",
                    "This change needs the user in Reelwright.",
                ));
            }
            super::Admission::Confirm(target) if !call.confirmed => {
                let mut reply = refusal(
                    "confirmation_required",
                    "Confirm this edit under the current film settings.",
                );
                reply["target"] = target;
                return Ok(reply);
            }
            _ => (),
        }
    }
    let structural = matches!(
        cmd,
        "replace_composition"
            | "revise_pending_draft"
            | "upgrade_scenes"
            | "replace_scene"
            | "insert_sting"
            | "save_look"
            | "save_brand"
            | "apply_look"
            | "apply_brand"
            | "set_style"
            | "set_format"
            | "set_mix"
            | "add_scene"
            | "move_scene"
    );
    if !call.confirmed
        && (super::is_manual(p)
            || call.host_manual
            || matches!(cmd, "asset_remove" | "remove_layer" | "remove_scene")
            || (call.ask_before_large_changes && structural))
    {
        let mut reply = refusal(
            "confirmation_required",
            "Confirm this operation under the current film settings.",
        );
        let mut target = json!({"command":cmd});
        for key in [
            "scene_id",
            "layer_id",
            "file",
            "expected_id",
            "which",
            "id",
            "aspect_ratio",
            "reviewed_draft_revision",
            "attachment_id",
        ] {
            if let Some(value) = args.get(key) {
                target[key] = value.clone();
            }
        }
        reply["target"] = target;
        return Ok(reply);
    }
    let _mix_pins;
    let mut reply = match cmd {
        "revise_pending_draft" => crate::draft::revise(
            p,
            args["reviewed_draft_revision"]
                .as_str()
                .context("Review the pending draft first.")?,
            &args["edits"],
            &call.origin(),
        )?,
        "asset_index" | "asset_add" | "asset_remove" => asset_edit(p, call)?,
        "save_look" | "save_brand" | "apply_look" | "apply_brand" => {
            let cat = library.context("Select the film library.")?;
            let kind = writer_tool::kind(cmd);
            let (name, field, edit_cmd) = if cmd.ends_with("look") {
                ("look", "style", "set_style")
            } else {
                ("brand", "brand", "set_brand")
            };
            let rev = args["library_revision"]
                .as_str()
                .context("Read the library first.")?;
            if save {
                let value = &args[field];
                let prepared = design::definition::prepare(name, value, Some(&p.root))?;
                prepared.publish_library(cat)?;
                library_save_reply(cat.save_operation(
                    kind,
                    rev,
                    value,
                    &catalog_key,
                    &checksum,
                    json!({"ok":true,"command":cmd,"id":value["id"],"revision":current}),
                )?)
            } else {
                let id = args["id"].as_str().context("Choose a design.")?;
                let value = cat.get(kind, id)?;
                design::definition::prepare_catalog(name, &value, cat)?.publish_film(&p.root)?;
                let inner = json!({(field):value});
                p.state.other.insert("pending_library_apply".into(),json!({"request":request,"command":cmd,
                    "digest":checksum,"edit":edit_cmd,"args":inner,"origin":call.origin(),"reviewed":reviewed,
                    "film_id":film_id,"id":id,"library_revision":rev}));
                p.save()?;
                let mut reply = edit(p, call, film_id, edit_cmd, inner, &request, reviewed)?;
                reply["id"] = json!(id);
                reply["library_revision"] = json!(rev);
                reply
            }
        }
        "set_format" => {
            stage_format(
                p,
                film_id,
                &request,
                &checksum,
                reviewed,
                args["aspect_ratio"]
                    .as_str()
                    .context("Choose an aspect ratio.")?,
            )?;
            return finish_format(p)?.context("Missing format edit.");
        }
        "set_mix" => {
            let (pins, report) = crate::mix::prepare_configuration(
                p,
                Some(&serde_json::to_string(&args["settings"])?),
            )?;
            _mix_pins = pins;
            report
        }
        "mix_preview" | "render_film" => production(p, cmd, args)?,
        _ => edit(p, call, film_id, cmd, args.clone(), &request, reviewed)?,
    };
    if reply.get("ok") == Some(&Value::Bool(false)) {
        return Ok(reply);
    }
    reply["ok"] = json!(true);
    reply["command"] = json!(cmd);
    let asset_action = match cmd {
        "asset_add" if reply["added"] == true => Some("added"),
        "asset_remove" if reply["removed"] == true => Some("removed"),
        _ => None,
    };
    if cmd != "mix_preview" {
        match design::revision(p) {
            Ok(revision) => reply["revision"] = json!(revision),
            Err(error) => {
                let Some(action) = asset_action else { return Err(error) };
                reply["message"] = json!(format!("The asset was {action}. Restore access to the film, refresh the asset index and review the current revision before editing."));
            }
        }
    }
    let records = p
        .state
        .other
        .entry("director_operations".into())
        .or_insert_with(|| json!({}));
    records[request] = json!({"digest":checksum,"reply":reply});
    if matches!(cmd, "apply_brand" | "apply_look") {
        p.state.other.remove("pending_library_apply");
    }
    if let Err(error) = p.save() {
        let Some(action) = asset_action else { return Err(error) };
        // The caller can still journal the completed file change in its turn and
        // stop before another tool call. No film-side replay receipt exists.
        reply["receipt_saved"] = json!(false);
        reply["message"] = json!(format!("The asset was {action}, but the film could not save its receipt. Restore write access, refresh the asset index and review the film before another edit."));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn input(id: &str, cmd: &str, args: Value) -> Vec<u8> {
        serde_json::to_vec(
            &json!({"protocol":1,"provider":"codex","session_id":"local","turn_id":"turn",
            "call_id":id,"command":cmd,"args":args}),
        )
        .unwrap()
    }

    // Use the native mutation path with an isolated catalog state directory.
    fn catalog_mutation(p: &mut Project, cat: &Catalog, call: &Call) -> Result<Value> {
        let film_id = rw_agents::session::director_tools::folder_identity(&p.dir)?;
        let request = call.request_id(&film_id)?;
        if let Some(saved) = record(p, &request) {
            return replay(saved, call);
        }
        let revision = design::revision(p)?;
        perform(
            p,
            call,
            &film_id,
            request,
            &revision,
            Some(cat),
            |_, _, _| unreachable!("a catalog mutation cannot render"),
        )
    }

    #[test]
    fn interrupted_catalog_mutations_replay_after_film_and_library_edits() -> Result<()> {
        use studio_library::design::Kind;

        for command in ["save_look", "apply_look"] {
            let tmp = tempfile::tempdir()?;
            let film = tmp.path().join("film");
            let library = tmp.path().join("library");
            std::fs::create_dir(&film)?;
            std::fs::create_dir(&library)?;
            let cat = Catalog::open(&library, &tmp.path().join("library-state"))?;
            let script = json!({"version":2,"title":"Studio","scenes":[{"id":"s",
                "timing":{"kind":"silent","duration_ms":400},
                "layers":[{"id":"paper","kind":"shape","shape":"rect","fill":"#ffffff"}]}]});
            project::write(&film.join("script.json"), &script)?;
            let mut p = Project::open(&film)?;
            let film_id = rw_agents::session::director_tools::folder_identity(&p.dir)?;
            let reviewed = design::revision(&p)?;
            let mut look = cat.get(Kind::Look, "explainer")?;
            look["id"] = json!("day");
            look["name"] = json!("Day");
            let mut args = if command == "save_look" {
                json!({"style":look})
            } else {
                cat.save(Kind::Look, &cat.revision()?, &look)?;
                json!({"id":"day","reviewed_revision":reviewed})
            };
            args["library_revision"] = json!(cat.revision()?);
            let mut call: Call = serde_json::from_slice(&input("design", command, args))?;
            call.library = Some(library);
            call.confirmed = true;
            let request = call.request_id(&film_id)?;
            let original = catalog_mutation(&mut p, &cat, &call)?;
            assert_eq!(original["ok"], true, "{original}");
            assert_eq!(original["changed"], true, "{original}");

            // Re-create the interruption between committing the inner operation
            // and persisting the final film receipt. Reopen with the normal recovery path.
            let operations = p.state.other.get_mut("director_operations").unwrap();
            let record = operations
                .as_object_mut()
                .unwrap()
                .remove(&request)
                .unwrap();
            if command == "apply_look" {
                assert_eq!(original["entry"]["actor"], "director");
                p.state.other.insert("pending_library_apply".into(), json!({
                    "request":request,"command":command,"digest":record["digest"],"edit":"set_style",
                    "args":{"style":look},"origin":call.origin(),"reviewed":reviewed,
                    "film_id":film_id,"id":"day","library_revision":call.args["library_revision"]
                }));
            }
            p.save()?;
            drop(p);
            let mut p = Project::open(&film)?;
            assert!(!p.state.other.contains_key("pending_library_apply"));
            if command == "apply_look" {
                assert_eq!(
                    p.state.other["director_operations"][&request]["reply"],
                    original
                );
            }

            crate::format::inspect_or_set(&p, Some("9:16"))?;
            let revision = design::revision(&p)?;
            assert_ne!(original["revision"], revision);
            let mut later = look.clone();
            later["name"] = json!("A later design");
            let lib_revision = cat.save(Kind::Look, &cat.revision()?, &later)?;
            assert_ne!(original["library_revision"], lib_revision);

            assert_eq!(catalog_mutation(&mut p, &cat, &call)?, original);
            if command == "save_look" {
                call.args["style"]["name"] = json!("Overwrite");
            } else {
                call.args["id"] = json!("explainer");
            }
            let conflict = catalog_mutation(&mut p, &cat, &call)?;
            assert_eq!(conflict["code"], "request_conflict", "{conflict}");
            assert_eq!(design::revision(&p)?, revision);
            assert_eq!(cat.revision()?, lib_revision);
            assert_eq!(cat.get(Kind::Look, "day")?, later);
            if command == "save_look" {
                let mut noop: Call = serde_json::from_slice(&input(
                    "repeat-look", command, json!({"style":later,"library_revision":lib_revision})
                ))?;
                noop.library = call.library.clone();
                noop.confirmed = true;
                assert_eq!(catalog_mutation(&mut p, &cat, &noop)?["changed"], false);
            }
        }
        Ok(())
    }

    #[test]
    fn committed_format_and_mix_replay_without_reading_current_film_inputs() -> Result<()> {
        use std::{fs, os::windows::fs::OpenOptionsExt};

        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let invoke = |id: &str, cmd: &str, args: Value| {
            crate::director::dispatch(root, input(id, cmd, args).as_slice())
        };
        let mut revision = design::revision(&Project::open(root)?)?;
        let mut recorded = Vec::new();
        for (cmd, mut args) in [
            ("set_format", json!({"aspect_ratio":"9:16"})),
            ("set_mix", json!({"settings":{"narration":{"pan":0.5}}})),
        ] {
            args["reviewed_revision"] = json!(revision);
            let reply = invoke(cmd, cmd, args.clone());
            assert_eq!(reply["ok"], true, "{reply}");
            revision = reply["revision"].as_str().unwrap().to_owned();
            recorded.push((cmd, args, reply));
        }
        let state = fs::read(root.join("state.json"))?;
        let check = |fresh_code: &str| -> Result<()> {
            for (cmd, args, original) in &recorded {
                assert_eq!(&invoke(cmd, cmd, args.clone()), original);
                let mut changed = args.clone();
                if *cmd == "set_format" {
                    changed["aspect_ratio"] = json!("4:5");
                } else {
                    changed["settings"]["narration"]["pan"] = json!(-0.5);
                }
                assert_eq!(
                    invoke(cmd, cmd, changed.clone())["code"],
                    "request_conflict"
                );
                changed["reviewed_revision"] = json!(revision);
                assert_eq!(invoke("fresh", cmd, changed)["code"], fresh_code);
                let mut invalid = args.clone();
                invalid["unexpected"] = json!(true);
                assert_eq!(invoke(cmd, cmd, invalid)["code"], "invalid_request");
            }
            assert_eq!(fs::read(root.join("state.json"))?, state);
            Ok(())
        };

        let index = root.join("asset-index.json");
        fs::write(&index, "{")?;
        check("invalid_request")?;
        fs::remove_file(index)?;
        let _locked = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(root.join("script.json"))?;
        check("film_unavailable")
    }

    #[test]
    fn format_and_mix_recover_exact_director_receipts_at_publication_boundaries() -> Result<()> {
        for (command, after_format_write) in [
            ("set_format", false),
            ("set_format", true),
            ("set_mix", false),
        ] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let mut p = Project::open(root)?;
            let reviewed = design::revision(&p)?;
            let film_id = rw_agents::session::director_tools::folder_identity(&p.dir)?;
            let mut args = if command == "set_format" {
                json!({"aspect_ratio":"9:16"})
            } else {
                json!({"settings":{"narration":{"pan":0.5}}})
            };
            args["reviewed_revision"] = json!(reviewed);
            let bytes = input("operation", command, args.clone());
            let call: Call = serde_json::from_slice(&bytes)?;
            let request = call.request_id(&film_id)?;
            if command == "set_format" {
                stage_format(
                    &mut p,
                    &film_id,
                    &request,
                    &operation_digest(&call)?,
                    &reviewed,
                    "9:16",
                )?;
                if after_format_write {
                    crate::format::inspect_or_set(&p, Some("9:16"))?;
                    // A later external project input changes the visible revision after film.json landed.
                    project::write(
                        &root.join("asset-index.json"),
                        &json!({"version":1,"assets":[]}),
                    )?;
                }
            } else {
                // Simulate failure while calculating the reply, after the mixer validated
                // and updated its in-memory setting. Neither that setting nor its receipt
                // may become visible when the coordinator exits here.
                let index = root.join("asset-index.json");
                std::fs::write(&index, "incomplete index")?;
                assert!(
                    perform(
                        &mut p,
                        &call,
                        &film_id,
                        request.clone(),
                        &reviewed,
                        None,
                        |_, _, _| unreachable!()
                    )
                    .is_err()
                );
                assert!(p.state.settings.contains_key("music_mix"));
                std::fs::remove_file(index)?;
            }
            drop(p);
            let mut p = Project::open(root)?;
            let original = if command == "set_format" {
                assert_eq!(crate::format::current(&p)?.aspect_ratio, "9:16");
                assert!(!p.state.other.contains_key("pending_director_format"));
                let reply = p.state.other["director_operations"][&request]["reply"].clone();
                assert_eq!(reply["ok"], true);
                if after_format_write {
                    assert_ne!(reply["revision"], design::revision(&p)?);
                }
                reply
            } else {
                assert!(!p.state.settings.contains_key("music_mix"));
                assert_eq!(design::revision(&p)?, reviewed);
                drop(p);
                let reply = crate::director::dispatch(root, bytes.as_slice());
                assert_eq!(reply["ok"], true, "{reply}");
                p = Project::open(root)?;
                assert_eq!(p.state.settings["music_mix"], reply["settings"]);
                assert_eq!(
                    p.state.other["director_operations"][&request]["reply"],
                    reply
                );
                reply
            };
            assert_ne!(original["revision"], reviewed);
            crate::format::inspect_or_set(&p, Some("4:5"))?;
            let later = design::revision(&p)?;
            drop(p);
            assert_eq!(crate::director::dispatch(root, bytes.as_slice()), original);
            let stale = input("new-request", command, args.clone());
            assert_eq!(
                crate::director::dispatch(root, stale.as_slice())["code"],
                "stale_revision"
            );
            args["reviewed_revision"] = json!(later);
            let conflict = input("operation", command, args);
            assert_eq!(
                crate::director::dispatch(root, conflict.as_slice())["code"],
                "request_conflict"
            );
            assert_eq!(design::revision(&Project::open(root)?)?, later);
        }
        Ok(())
    }

    #[test]
    fn native_v2_edit_replays_original_revision_after_an_undo() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = json!({"version":2,"title":"Example","scenes":[{"id":"s","timing":{"kind":"silent","duration_ms":400},
            "layers":[{"id":"paper","kind":"shape","shape":"rect","fill":"#ffffff"}]}]});
        project::write(&dir.path().join("script.json"), &base)?;
        let call = |bytes: &[u8]| crate::director::dispatch(dir.path(), bytes);
        let view = call(&input("view", "film_state", json!({})));
        assert_eq!(view["data"]["scenes"][0]["layer_count"], 1, "{view}");
        let args = json!({"reviewed_revision":view["revision"],"scene_id":"s","layer":{"id":"heading","kind":"text","text":"Hello","style":"title"}});
        let add = input("insert", "put_layer", args);
        let first = call(&add);
        assert_eq!(first["entry"]["actor"], "director", "{first}");
        let detail = call(&input(
            "page",
            "film_state",
            json!({"scene_id":"s","offset":1,"limit":1}),
        ));
        assert_eq!(
            detail["data"]["scene"]["layers"][0]["text"], "Hello",
            "{detail}"
        );
        let undo = call(&input(
            "undo",
            "undo",
            json!({"reviewed_revision":first["revision"]}),
        ));
        assert_eq!(undo["ok"], true, "{undo}");
        assert_eq!(project::read(&dir.path().join("script.json"))?, base);
        assert_eq!(call(&add), first);
        Ok(())
    }

    #[test]
    fn preview_replay_keeps_music_revision_and_skips_encoding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let view = crate::director::dispatch(
            dir.path(),
            input("view", "film_state", json!({})).as_slice(),
        );
        let request = input(
            "preview",
            "mix_preview",
            json!({"reviewed_revision":view["revision"]}),
        );
        let runs = Cell::new(0);
        let send = |bytes: &[u8]| {
            crate::director::dispatch_with(dir.path(), bytes, |_, _, _| {
                runs.set(runs.get() + 1);
                Ok(json!({"ok":true,"revision":"music-gate","path":"out/preview.wav"}))
            })
        };
        let first = send(&request);
        assert_eq!(first["revision"], "music-gate", "{first}");
        assert_eq!(send(&request), first);
        let conflict = send(&input(
            "preview",
            "mix_preview",
            json!({"reviewed_revision":"1".repeat(64)}),
        ));
        assert_eq!(conflict["code"], "request_conflict");
        assert_eq!(runs.get(), 1);
        Ok(())
    }
}
