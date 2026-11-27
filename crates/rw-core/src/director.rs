//! Commands exposed to an admitted Director turn. The host owns the film and
//! session identity. Only the normal project editor writes script or history.
use crate::project::{self, Project};
use anyhow::{Context, Result, ensure};
use rw_agents::session::director_tools::{COMMANDS, MAX_FRAME, validate_args};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
mod composition;
pub(crate) use composition::{finish_format, finish_library_apply};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub protocol: u32,
    pub provider: String,
    pub session_id: String,
    pub turn_id: String,
    pub call_id: String,
    pub command: String,
    pub args: Value,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub ask_before_large_changes: bool,
    #[serde(default)]
    pub host_manual: bool,
    #[serde(default)]
    pub library: Option<PathBuf>,
    #[serde(default)]
    pub attachment: Option<rw_agents::attachments::Attachment>,
    #[serde(default)]
    pub poster_output: Option<PathBuf>,
    #[serde(default)]
    pub base_revision: Option<String>,
}

impl Call {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(self.protocol == 1, "unsupported Director tool protocol");
        ensure!(
            matches!(self.provider.as_str(), "claude" | "codex"),
            "unknown provider"
        );
        for id in [&self.session_id, &self.turn_id, &self.call_id] {
            ensure!(
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                "invalid Director request identity"
            );
        }
        ensure!(self.args.is_object(), "tool arguments must be an object");
        Ok(())
    }

    pub(crate) fn origin(&self) -> Value {
        json!({"provider":self.provider, "session_id":self.session_id, "turn_id":self.turn_id})
    }

    fn request_id(&self, film_id: &str) -> Result<String> {
        Ok(format!(
            "director-{}",
            project::digest(&json!([film_id, self.origin(), self.call_id]))?
        ))
    }
}

pub(crate) fn revision(p: &Project, script: &Value, film_id: &str) -> Result<String> {
    revision_for_format(p, script, film_id, crate::format::current(p)?.aspect_ratio)
}

fn revision_for_format(p: &Project, script: &Value, film_id: &str, aspect: &str) -> Result<String> {
    let design = crate::design::revision_inputs(p)?;
    revision_from_design(p, script, film_id, design.digest_input(aspect))
}

pub(crate) fn revision_from_design(
    p: &Project,
    script: &Value,
    film_id: &str,
    design: Value,
) -> Result<String> {
    // Regenerating narration can change the ensemble offered for this script
    // even when its text and saved setting values have stayed the same.
    let voice = p.state.stages.get("voice").map(|stage| {
        json!([
            stage.status,
            stage.inputs,
            stage.outputs,
            stage.report.get("picks")
        ])
    });
    project::digest(&json!([
        "director-view-v2",
        p.dir,
        film_id,
        script,
        p.state.settings,
        p.state.music_assets,
        voice,
        p.journal_cursor()?,
        design
    ]))
}

fn fields(args: &Value, allowed: &[&str]) -> Result<()> {
    ensure!(
        args.as_object()
            .context("expected an object")?
            .keys()
            .all(|k| allowed.contains(&k.as_str())),
        "unsupported argument"
    );
    Ok(())
}

pub(crate) fn page(args: &Value, default_limit: usize) -> Result<(usize, usize)> {
    let number = |key: &str, default: usize| -> Result<usize> {
        match args.get(key) {
            None => Ok(default),
            Some(value) => Ok(usize::try_from(
                value.as_u64().context("expected a page number")?,
            )?),
        }
    };
    let limit = number("limit", default_limit)?;
    ensure!(
        (1..=64).contains(&limit),
        "page limit must be between 1 and 64"
    );
    Ok((number("offset", 0)?, limit))
}

fn history_row(row: &Value) -> Value {
    // Inverses and settings in native history can include private host paths.
    // The provider needs the action, its author and the affected stable ids.
    let command = row["command"]
        .as_str()
        .filter(|c| {
            COMMANDS.contains(c)
                || matches!(
                    *c,
                    "approve_stage" | "unapprove_stage" | "select_pronunciation_dictionary"
                )
        })
        .unwrap_or("other");
    let actor = match row["actor"].as_str() {
        Some("director") => "director",
        Some("user") => "user",
        _ => "unknown",
    };
    let mut public = json!({"command":command,"actor":actor});
    if actor == "director" && matches!(row["origin"]["provider"].as_str(), Some("claude" | "codex"))
    {
        public["provider"] = row["origin"]["provider"].clone();
    }
    for key in ["scene_id", "sentence_id", "stage"] {
        if let Some(value) = row["args"][key].as_str() {
            public[key] = json!(value);
        }
    }
    if command == "add_scene"
        && let Some(id) = row["args"]["scene"]["id"].as_str()
    {
        public["scene_id"] = json!(id);
    }
    if let Some(action @ ("undo" | "redo")) = row["history_action"].as_str() {
        public["history_action"] = json!(action);
    }
    public
}

fn state_page(p: &Project, script: &Value, args: &Value, manual: bool) -> Result<Value> {
    fields(args, &["offset", "limit", "scene_id", "view"])?;
    let (offset, limit) = page(args, 8)?;
    if script.is_null() {
        return Ok(
            json!({"version":null,"scenes":[],"scene_count":0,"next_offset":null,"manual":manual}),
        );
    }
    if script["version"] == 2 {
        return composition::state(script, args, offset, limit, manual);
    }
    let rows = script["scenes"].as_array().context("missing scenes")?;
    let selected = args
        .get("scene_id")
        .map(|v| v.as_str().context("invalid scene id"))
        .transpose()?;
    let mut scenes = Vec::new();
    if let Some(selected) = selected {
        let scene = rows
            .iter()
            .find(|row| row["id"] == selected)
            .context("unknown scene id")?;
        let lines = scene["narration"].as_array().context("missing narration")?;
        let mut detail = scene.clone();
        detail["narration"] = json!(lines.iter().skip(offset).take(limit).collect::<Vec<_>>());
        detail["sentence_ids"] = json!(
            scene["sentence_ids"]
                .as_array()
                .context("missing sentence ids")?
                .iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>()
        );
        let written_revisions = lines
            .iter()
            .skip(offset)
            .take(limit)
            .map(project::digest)
            .collect::<Result<Vec<_>>>()?;
        let selected_takes = p
            .state
            .settings
            .get("voice_takes")
            .map(|v| &v["value"][selected]);
        let takes = detail["sentence_ids"]
            .as_array()
            .context("missing sentence ids")?
            .iter()
            .zip(&written_revisions)
            .map(|(id, written)| {
                let choice = selected_takes.and_then(|v| v.get(id.as_str()?));
                choice
                    .filter(|c| c["written_sha256"].as_str() == Some(written.as_str()))
                    .and_then(|c| c["seed"].as_u64())
            })
            .collect::<Vec<_>>();
        let candidates = crate::voice_edits::candidate_seeds(
            p,
            selected,
            offset,
            detail["narration"]
                .as_array()
                .context("missing narration")?,
            &takes,
        );
        let next = offset.saturating_add(limit);
        return Ok(
            json!({"scene":detail,"written_sha256":written_revisions,"selected_seeds":candidates.selected,
                "candidate_seeds":candidates.seeds,"candidate_seeds_truncated":candidates.truncated,
                "sentence_count":lines.len(),"next_offset":(next<lines.len()).then_some(next)}),
        );
    }
    for scene in rows.iter().skip(offset).take(limit) {
        scenes.push(json!({"id":scene["id"],"template":scene["template"],
            "sentence_count":scene["narration"].as_array().map(Vec::len)}));
    }
    let next = offset.saturating_add(limit);
    Ok(
        json!({"title":script["title"],"scenes":scenes,"scene_count":rows.len(),
        "next_offset":(next<rows.len()).then_some(next),
        "manual":manual}),
    )
}

fn history_page(p: &Project, args: &Value) -> Result<Value> {
    fields(args, &["offset", "limit"])?;
    let (offset, limit) = page(args, 16)?;
    let entries: Vec<Value> = p
        .state
        .history
        .iter()
        .rev()
        .skip(offset)
        .take(limit)
        .map(history_row)
        .collect();
    let next = offset.saturating_add(limit);
    Ok(json!({"entries":entries,"total":p.state.history.len(),
        "next_offset":(next<p.state.history.len()).then_some(next)}))
}

fn refusal(code: &str, message: &str) -> Value {
    json!({"ok":false,"code":code,"message":message})
}

fn film_state(
    p: &Project,
    mut script: Value,
    args: &Value,
    revision: &str,
    manual: bool,
) -> Result<Value> {
    let pending = p.state.pending_draft.as_ref();
    let mut receipt = json!({"ok":true,"command":"film_state","revision":revision});
    if let Some(pending) = pending {
        receipt["draft_revision"] = pending["draft_revision"].clone();
    }
    let mut data = if args["view"] == "pending" {
        if pending.is_none() {
            return Ok(refusal("no_pending_draft", "There is no draft waiting for review."));
        }
        let review = crate::draft::review(p)?;
        let draft = &review["draft"];
        let (offset, limit) = page(args, 8)?;
        let mut data = if let Some(section) = args["section"].as_str() {
            pending_design_page(section, &draft[section], offset, limit)?
        } else {
            composition::state(&draft["script"], args, offset, limit, manual)?
        };
        data["aspect_ratio"] = draft["aspect_ratio"].clone();
        if let Some(issues) = review["layout_issues"].as_array() {
            data["layout_issue_count"] = json!(issues.len());
            data["layout_issues"] = json!(issues.iter().skip(offset).take(limit.min(8)).collect::<Vec<_>>());
            let next = offset.saturating_add(limit.min(8));
            data["next_layout_offset"] = json!((next < issues.len()).then_some(next));
        }
        data
    } else {
        if !script.is_null() && script["version"] != 2 {
            project::assign_ids(&mut script)?;
        }
        state_page(p, &script, args, manual)?
    };
    if pending.is_some() {
        data["pending_draft"] = json!(true);
    }
    receipt["data"] = data;
    Ok(receipt)
}

/// A large proposed brand can contain an SVG and both stings. Return its JSON
/// in UTF-8-safe pages so the Director can read it through a bounded MCP frame.
fn pending_design_page(section: &str, value: &Value, offset: usize, limit: usize) -> Result<Value> {
    const CHUNK_CHARS: usize = 2048;
    let encoded = serde_json::to_string(value)?;
    if encoded.len() < MAX_FRAME / 4 {
        return Ok(json!({"section":section,"value":value,"next_offset":null}));
    }
    let mut chars = encoded
        .chars()
        .skip(offset.saturating_mul(CHUNK_CHARS))
        .peekable();
    let count = limit.min(4);
    let fragment: String = chars.by_ref().take(count * CHUNK_CHARS).collect();
    let next = chars.peek().map(|_| offset.saturating_add(count));
    Ok(json!({"section":section,"encoding":"json","fragment":fragment,"offset":offset,"next_offset":next}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paged_pending_design_reassembles_unicode_json_within_the_mcp_frame() -> Result<()> {
        let design = json!({"svg": "🌒\n".repeat(20_000)});
        let mut collected = String::new();
        let mut offset = 0;
        loop {
            let page = pending_design_page("brand", &design, offset, 64)?;
            assert!(serde_json::to_vec(&page)?.len() < MAX_FRAME - 1024);
            collected.push_str(page["fragment"].as_str().unwrap());
            let Some(next) = page["next_offset"].as_u64() else { break };
            assert!(next as usize > offset);
            offset = next as usize;
        }
        assert_eq!(serde_json::from_str::<Value>(&collected)?, design);
        Ok(())
    }
}

fn writable(command: &str) -> bool {
    matches!(
        command,
        "set_sentence_text"
            | "set_scene_params"
            | "add_scene"
            | "move_scene"
            | "remove_scene"
            | "take_pick"
            | "replace_composition"
            | "upgrade_scenes"
            | "replace_scene"
            | "put_layer"
            | "move_layer"
            | "remove_layer"
            | "insert_sting"
            | "set_style"
            | "set_brand"
    )
}

fn is_manual(p: &Project) -> bool {
    p.state
        .settings
        .get("mode")
        .is_some_and(|s| s["value"] == "manual")
}

enum Admission {
    Ready,
    Confirm(Value),
    Unavailable,
}

/// A bounded preview of a scene the user is asked to add, restore or remove:
/// its first lines and its on-screen parameters. Never the journal row itself.
fn scene_preview(scene: &Value) -> Value {
    const LINES: usize = 8;
    const CHARS: usize = 240;
    const PARAMS: usize = 1200;
    let lines = scene["narration"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let narration: Vec<String> = lines
        .iter()
        .take(LINES)
        .map(|line| {
            let text = line.as_str().unwrap_or_default();
            if text.chars().count() > CHARS {
                format!("{}\u{2026}", text.chars().take(CHARS).collect::<String>())
            } else {
                text.to_owned()
            }
        })
        .collect();
    let mut preview = json!({"narration":narration,"sentence_count":lines.len()});
    match serde_json::to_string(&scene["params"]) {
        Ok(text) if text.len() <= PARAMS => preview["params"] = scene["params"].clone(),
        _ => preview["params_truncated"] = json!(true),
    }
    preview
}

/// The user's pinned take that rewriting this line would stop using: the voice
/// plan selects a take only while its written-line digest still matches.
fn dormant_pin(
    p: &Project,
    script: &Value,
    effective: &str,
    args: &Value,
) -> Result<Option<Value>> {
    if effective != "set_sentence_text" {
        return Ok(None);
    }
    let Some(takes) = p
        .state
        .settings
        .get("voice_takes")
        .filter(|s| s["pinned"] == true)
    else {
        return Ok(None);
    };
    let (Some(scene_id), Some(sentence_id)) =
        (args["scene_id"].as_str(), args["sentence_id"].as_str())
    else {
        return Ok(None);
    };
    let Some(choice) = takes["value"][scene_id].get(sentence_id) else {
        return Ok(None);
    };
    // A legacy script gains stable sentence ids only with its first edit.
    let mut ids = script.clone();
    if ids["version"] != 2 {
        project::assign_ids(&mut ids)?;
    }
    let Some(scene) = ids["scenes"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == scene_id))
    else {
        return Ok(None);
    };
    let Some(at) = scene["sentence_ids"]
        .as_array()
        .and_then(|list| list.iter().position(|id| id == sentence_id))
    else {
        return Ok(None);
    };
    let line = &scene["narration"][at];
    let active = choice["written_sha256"].as_str() == Some(project::digest(line)?.as_str());
    let rewrites = args.get("text").is_some_and(|text| text != line);
    Ok((active && rewrites).then(|| json!({"seed":choice["seed"]})))
}

/// Only expose the film content and stable identifiers involved in the proposed
/// edit. Journal inverses also contain host-only metadata and paths.
fn confirmation_target(command: &str, args: &Value, script: &Value) -> Value {
    let mut target = json!({"command":command});
    if command == "add_scene" {
        target["scene_id"] = args["scene"]["id"].clone();
        target["template"] = args["scene"]["template"].clone();
        target["preview"] = scene_preview(&args["scene"]);
    }
    if command == "remove_scene"
        && let Some(scene) = script["scenes"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == args["scene_id"]))
    {
        target["template"] = scene["template"].clone();
        target["preview"] = scene_preview(scene);
    }
    for key in ["scene_id", "sentence_id", "before_scene_id", "text", "seed"] {
        if let Some(value) = args.get(key) {
            target[key] = value.clone();
        }
    }
    if command == "set_scene_params" {
        target["params"] = args["params"].clone();
    }
    target
}

fn permission(
    p: &Project,
    script: &Value,
    command: &str,
    args: &Value,
    ask_before_large_changes: bool,
    manual: bool,
) -> Result<Admission> {
    let action = if matches!(command, "undo" | "redo") {
        let cursor = p.journal_cursor()?;
        let entry = if command == "undo" {
            cursor.undo
        } else {
            cursor.redo
        };
        let Some(entry) = entry else {
            return Ok(Admission::Ready);
        };
        if !entry["command"].as_str().is_some_and(writable) {
            return Ok(Admission::Unavailable);
        }
        crate::history::inverse(&entry).context("missing inverse")?
    } else {
        json!({"command":command,"args":args})
    };
    let effective = action["command"].as_str().context("missing action")?;
    if !writable(effective) {
        return Ok(Admission::Unavailable);
    }
    let pinned = effective == "take_pick"
        && p.state
            .settings
            .get("voice_takes")
            .is_some_and(|s| s["pinned"] == true);
    // Rewriting a line whose take the user pinned would leave that pin dormant.
    let dormant = dormant_pin(p, script, effective, &action["args"])?;
    let structural = matches!(
        effective,
        "remove_scene"
            | "add_scene"
            | "move_scene"
            | "replace_composition"
            | "upgrade_scenes"
            | "replace_scene"
            | "insert_sting"
            | "set_style"
            | "set_brand"
    );
    Ok(
        if manual
            || pinned
            || dormant.is_some()
            || matches!(effective, "remove_scene" | "remove_layer")
            || (ask_before_large_changes && structural)
        {
            let mut target = confirmation_target(effective, &action["args"], script);
            if let Some(take) = dormant {
                target["pinned_take"] = take;
            }
            Admission::Confirm(target)
        } else {
            Admission::Ready
        },
    )
}

fn mutation_reply(
    p: &Project,
    command: &str,
    report: crate::EditReport,
    film_id: &str,
) -> Result<Value> {
    let script = crate::design::optional_json(&p.dir.join("script.json"))?.unwrap_or_default();
    let revision = revision(p, &script, film_id)?;
    let mut reply = json!({"ok":true, "command":command, "changed":report.changed, "replayed":report.replayed,
        "revision":revision, "entry":report.entry.as_ref().map(history_row)});
    if let Some(entry) = report.undone.as_ref() {
        reply["undone"] = history_row(entry);
    }
    if let Some(entry) = report.redone.as_ref() {
        reply["redone"] = history_row(entry);
    }
    Ok(reply)
}

fn run(
    call: Call,
    dir: &Path,
    production: impl FnOnce(&mut Project, &str, &Value) -> Result<Value>,
) -> Result<Value> {
    call.validate()?;
    if !COMMANDS.contains(&call.command.as_str()) {
        return Ok(refusal(
            "command_unavailable",
            "This film operation requires the user in Reelwright.",
        ));
    }
    validate_args(&call.command, &call.args)?;
    let library_grant = matches!(
        call.command.as_str(),
        "list_looks"
            | "get_look"
            | "list_brands"
            | "get_brand"
            | "save_brand"
            | "save_look"
            | "apply_brand"
            | "apply_look"
    )
    .then(|| {
        let path = call.library.as_deref().context("Select the film library.")?;
        crate::dirs::disk::ProjectDir::root(path, false)
    })
    .transpose()?;
    let unavailable = || refusal("film_unavailable", "The film is busy or could not be opened.");
    let mut p = match Project::lock_state(dir) {
        Ok(p) => p,
        Err(_) => return Ok(unavailable()),
    };
    let film_id = rw_agents::session::director_tools::folder_identity(&p.dir)?;
    let request = call.request_id(&film_id)?;
    // Recovery can publish a pending receipt. A previously committed one only
    // needs locked state, even if the current script or index cannot be read.
    if composition::record(&p, &request).is_none() && p.finish_open().is_err() {
        return Ok(unavailable());
    }
    if let Some(record) = composition::record(&p, &request) {
        return composition::replay(record, &call);
    }
    let library = library_grant
        .as_ref()
        .map(|grant| studio_library::design::Catalog::for_root(grant.path()))
        .transpose()?;
    let script = crate::design::optional_json(&p.dir.join("script.json"))?.unwrap_or_default();
    let current = revision(&p, &script, &film_id)?;
    let manual = is_manual(&p) || call.host_manual;
    if crate::writer_tool::READS.contains(&call.command.as_str()) {
        return crate::writer_tool::read(&p, &call, &current, library.as_ref());
    }
    let v2_edit = script["version"] == 2
        && (crate::scene_edits::composed(&call.command)
            || matches!(call.command.as_str(), "undo" | "redo"));
    if composition::handles(&call.command) || v2_edit {
        return composition::perform(
            &mut p,
            &call,
            &film_id,
            request,
            &current,
            library.as_ref(),
            production,
        );
    }
    if call.command == "search_music" {
        return Ok(
            match crate::music::search(
                call.args["query"].as_str().context("missing music query")?,
                10,
            ) {
                Ok(data) => {
                    json!({"ok":true,"command":call.command,"revision":current,"data":data})
                }
                Err(_) => refusal(
                    "music_search_failed",
                    "The music search was unavailable. Try again later.",
                ),
            },
        );
    }
    if matches!(call.command.as_str(), "film_state" | "film_history") {
        if call.command == "film_history" {
            let data = history_page(&p, &call.args)?;
            return Ok(json!({"ok":true,"command":"film_history","revision":current,"data":data}));
        }
        return film_state(&p, script, &call.args, &current, manual);
    }
    let origin = call.origin();
    let mut args = call.args;
    let reviewed = args
        .as_object_mut()
        .context("expected arguments")?
        .remove("reviewed_revision")
        .and_then(|value| value.as_str().map(str::to_owned))
        .context("missing displayed revision")?;
    match p.director_replay(&request, &call.command, &args, &origin, &reviewed) {
        Ok(Some(report)) => return mutation_reply(&p, &call.command, report, &film_id),
        Ok(None) => {}
        Err(_) => {
            return Ok(refusal(
                "request_conflict",
                "This Director invocation already has a different recorded edit.",
            ));
        }
    }
    if reviewed != current {
        return Ok(refusal(
            "stale_revision",
            "The film changed. Read its current revision before editing.",
        ));
    }
    if call.command == "get_music" {
        let id = args["id"].as_str().context("missing Openverse audio ID")?;
        if manual && !call.confirmed {
            let mut reply = refusal(
                "confirmation_required",
                "Manual mode requires confirmation to add this recording.",
            );
            reply["target"] = json!({"command":"get_music","openverse_id":id});
            return Ok(reply);
        }
        return Ok(match crate::music::acquire(&mut p, id) {
            Ok(asset) => json!({"ok":true,"command":call.command,"asset":asset,
                "revision":revision(&p,&script,&film_id)?,"provider_notice":crate::music::OPENVERSE_NOTICE}),
            Err(_) => refusal(
                "music_import_failed",
                "The source, license or audio could not be verified. Choose another result or use manual import.",
            ),
        });
    }
    match permission(
        &p,
        &script,
        &call.command,
        &args,
        call.ask_before_large_changes,
        manual,
    )? {
        Admission::Unavailable => {
            return Ok(refusal(
                "command_unavailable",
                "This history action belongs to the user in Reelwright.",
            ));
        }
        Admission::Confirm(target) if !call.confirmed => {
            let mut reply = refusal(
                "confirmation_required",
                "This edit needs confirmation under the current film settings.",
            );
            reply["target"] = target;
            return Ok(reply);
        }
        _ => {}
    }
    match p.edit_as_director(&call.command, args, &origin, &request, &reviewed) {
        Ok(report) => mutation_reply(&p, &call.command, report, &film_id),
        Err(e) if e.downcast_ref::<crate::scenes::Invalid>().is_some() => Err(e),
        Err(_) => Ok(refusal(
            "edit_refused",
            "The film editor refused this change. Check the current scene, sentence, template or recorded take.",
        )),
    }
}

/// The local host supplies the selected path outside the serialized model arguments.
/// On this boundary recoverable failures have typed JSON responses with no host paths.
pub fn dispatch(dir: &Path, input: impl Read) -> Value {
    dispatch_with(dir, input, |_, _, _| {
        anyhow::bail!("The production engine is unavailable.")
    })
}
pub fn dispatch_with(
    dir: &Path,
    input: impl Read,
    production: impl FnOnce(&mut Project, &str, &Value) -> Result<Value>,
) -> Value {
    envelope(input, |call| run(call, dir, production))
}
pub(crate) fn envelope(input: impl Read, action: impl FnOnce(Call) -> Result<Value>) -> Value {
    let parsed = || -> Result<Call> {
        let mut bytes = Vec::new();
        input.take(MAX_FRAME as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_FRAME, "oversized call");
        Ok(serde_json::from_slice(&bytes)?)
    };
    let result = parsed().and_then(action).unwrap_or_else(|e| {
        if let Some(error) = e.downcast_ref::<crate::draft::Invalid>() {
            return error.reply();
        }
        if let Some(error) = e.downcast_ref::<crate::scenes::Invalid>() {
            return error.reply();
        }
        refusal(
            "invalid_request",
            "The film tool request or saved film data could not be validated.",
        )
    });
    if serde_json::to_vec(&result).is_ok_and(|bytes| bytes.len() <= MAX_FRAME - 1024) {
        result
    } else {
        refusal(
            "page_too_large",
            "Request fewer scenes or sentences at once.",
        )
    }
}
