use crate::dirs::disk;
use crate::project::{self, Project, State, digest};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::ErrorKind, path::Path};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Stacks {
    seen: usize,
    undo: Vec<usize>,
    redo: Vec<usize>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Receipt {
    digest: String,
    entry: Option<usize>,
}

#[derive(Clone, Copy)]
struct DirectorRequest<'a> {
    identity: &'a Value,
    id: &'a str,
    reviewed_revision: &'a str,
}

impl DirectorRequest<'_> {
    fn receipt_key(self) -> String {
        // Native user request IDs have never allowed a colon. Keep those IDs
        // and their historical digests unchanged.
        format!("director:{}", self.id)
    }

    fn checksum(self, command: &str, args: &Value) -> Result<String> {
        digest(&json!([
            "director-edit-v1",
            command,
            args,
            self.identity,
            self.reviewed_revision
        ]))
    }
}

/// The original edits that Undo and Redo will take back or restore.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct HistoryView {
    pub entries: usize,
    pub undo: Option<Value>,
    pub redo: Option<Value>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct EditReport {
    pub changed: bool,
    pub replayed: bool,
    pub entry: Option<Value>,
    /// The original edit this committed Undo took back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undone: Option<Value>,
    /// The original edit this committed Redo restored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redone: Option<Value>,
    pub history: HistoryView,
}
pub(crate) fn inverse(entry: &Value) -> Option<Value> {
    entry.get("inverse").cloned().or_else(|| {
        // Older approvals recorded their script digest but had no inverse.
        (entry["command"] == "approve_stage" && entry["script_hash"].is_string())
            .then(|| json!({"command":"unapprove_stage","args":{"stage":"script"}}))
    })
}

fn source_index(history: &[Value], index: usize) -> Option<usize> {
    let row = history.get(index)?;
    let source = usize::try_from(row["source_entry"].as_u64()?).ok()?;
    let previous = history.get(..index)?.get(source)?;
    match previous.get("history_action") {
        None if previous.get("source_entry").is_none() => {}
        Some(step)
            if matches!(
                (row["history_action"].as_str(), step.as_str()),
                (Some("undo"), Some("redo")) | (Some("redo"), Some("undo"))
            ) => {}
        _ => return None,
    }
    let legacy;
    let action = match previous.get("inverse") {
        Some(action) => action,
        None => {
            legacy = inverse(previous)?;
            &legacy
        }
    };
    (action["command"] == row["command"] && action["args"] == row["args"]).then_some(source)
}

fn unattributed(action: &Value) -> Value {
    json!({"command":action["command"],"args":action["args"],"actor":"unknown"})
}

fn original_edit(history: &[Value], mut index: usize, mut from_redo: bool) -> Option<Value> {
    // Each cursor operation journals the inverse and links to its predecessor.
    // Follow only earlier rows so arbitrarily many cycles need no recursion.
    let row = loop {
        let row = history.get(index)?;
        match row["history_action"].as_str() {
            Some(action @ ("undo" | "redo")) => {
                let Some(source) = source_index(history, index) else {
                    // A broken modern link cannot identify the original actor.
                    return if action == "undo" {
                        inverse(row).as_ref().map(unattributed)
                    } else {
                        Some(unattributed(row))
                    };
                };
                index = source;
                from_redo = action == "redo";
            }
            _ if row.get("history_action").is_some() || row.get("source_entry").is_some() => {
                return if from_redo {
                    inverse(row).as_ref().map(unattributed)
                } else {
                    Some(unattributed(row))
                };
            }
            _ => break row,
        }
    };
    if !from_redo {
        return Some(row.clone());
    }

    // Imported Studio redo cursors can point to an unlabelled inverse, with
    // neither a source index nor an original actor. Attribute it only when a
    // single preceding edit matches both sides of that inverse pair.
    let action = inverse(row)?;
    let mut matches = history[..index].iter().filter(|candidate| {
        let undo = &candidate["inverse"];
        candidate.get("history_action").is_none()
            && candidate.get("source_entry").is_none()
            && candidate["command"] == action["command"]
            && candidate["args"] == action["args"]
            && undo["command"] == row["command"]
            && undo["args"] == row["args"]
    });
    if let Some(only) = matches.next()
        && matches.next().is_none()
    {
        return Some(only.clone());
    }
    Some(unattributed(&action))
}
impl Stacks {
    fn load(dir: &disk::ProjectDir, state: &State) -> Result<Self> {
        let mut stacks = if let Some(saved) = &state.edit_stacks {
            saved.clone()
        } else {
            // Import the native Studio's old index stacks once. Entries created by
            // its Undo already have inverse actions in the shared audit history.
            let base = dir.path().join(".reelwright");
            match std::fs::symlink_metadata(&base) {
                Err(e) if e.kind() == ErrorKind::NotFound => Self::default(),
                other => {
                    other?;
                    let held = dir.sub(Path::new(".reelwright"), false)?;
                    let file = held.path().join("undo.json");
                    match std::fs::symlink_metadata(&file) {
                        Err(e) if e.kind() == ErrorKind::NotFound => Self::default(),
                        item => {
                            item?;
                            serde_json::from_value(project::read(&file)?)
                                .context("invalid legacy edit cursor; history was preserved")?
                        }
                    }
                }
            }
        };
        ensure!(
            stacks.seen <= state.history.len()
                && stacks
                    .undo
                    .iter()
                    .chain(&stacks.redo)
                    .all(|i| *i < stacks.seen && state.history.get(*i).and_then(inverse).is_some()),
            "edit cursor does not match the stored history"
        );
        for (index, e) in state.history.iter().enumerate().skip(stacks.seen) {
            if inverse(e).is_some() {
                stacks.undo.push(index);
                stacks.redo.clear();
            }
        }
        stacks.seen = state.history.len();
        Ok(stacks)
    }
    fn view(&self, state: &State) -> HistoryView {
        HistoryView {
            entries: state.history.len(),
            undo: self
                .undo
                .last()
                .and_then(|i| original_edit(&state.history, *i, false)),
            redo: self
                .redo
                .last()
                .and_then(|i| original_edit(&state.history, *i, true)),
        }
    }
    fn journal_cursor(&self, state: &State) -> HistoryView {
        HistoryView {
            entries: state.history.len(),
            undo: self.undo.last().map(|i| state.history[*i].clone()),
            redo: self.redo.last().map(|i| state.history[*i].clone()),
        }
    }
    fn advance(&mut self, command: &str, index: usize) {
        match command {
            "undo" => {
                self.undo.pop();
                self.redo.push(index);
            }
            "redo" => {
                self.redo.pop();
                self.undo.push(index);
            }
            _ => {
                self.undo.push(index);
                self.redo.clear();
            }
        }
        self.seen = index + 1;
    }
}
/// Script edits still on the Undo stack, newest first, with original attribution after Redo.
pub fn active_script_edits<'a>(
    dir: &Path,
    state: &'a State,
) -> Result<impl Iterator<Item = Value> + 'a> {
    let root = disk::ProjectDir::root(dir, false)?;
    let stacks = Stacks::load(&root, state)?;
    Ok(stacks.undo.into_iter().rev().filter_map(|index| {
        let command = state.history[index]["command"].as_str()?;
        if matches!(command, "approve_stage" | "unapprove_stage")
            || crate::voice_edits::supported(command)
            || crate::design::kind_for_edit(command).is_some()
        {
            return None;
        }
        original_edit(&state.history, index, false)
    }))
}
/// Read the last committed edit cursor without acquiring the film writer lock.
pub fn history(dir: &Path) -> Result<HistoryView> {
    let root = disk::ProjectDir::root(dir, false)?;
    let f = root.path().join("state.json");
    let state: State = match std::fs::symlink_metadata(&f) {
        Err(e) if e.kind() == ErrorKind::NotFound => State::default(),
        item => {
            item?;
            serde_json::from_value(project::read(&f)?)?
        }
    };
    Ok(Stacks::load(&root, &state)?.view(&state))
}
/// Apply a local edit. An optional `request_id` in args binds retries to one request.
pub fn edit(dir: &Path, command: &str, args: Value) -> Result<EditReport> {
    if command == "history" {
        return Ok(EditReport {
            changed: false,
            replayed: false,
            entry: None,
            undone: None,
            redone: None,
            history: history(dir)?,
        });
    }
    Project::open(dir)?.edit(command, args)
}

fn scene<'a>(script: &'a mut Value, args: &Value) -> Result<&'a mut Value> {
    let id = args["scene_id"].as_str().context("scene_id is required")?;
    script["scenes"]
        .as_array_mut()
        .context("script has no scenes")?
        .iter_mut()
        .find(|s| s["id"] == id)
        .context("unknown scene_id")
}
fn sentence_index(scene: &Value, args: &Value) -> Result<usize> {
    let id = args["sentence_id"]
        .as_str()
        .context("sentence_id is required")?;
    scene["sentence_ids"]
        .as_array()
        .context("sentence ids missing; run film make")?
        .iter()
        .position(|v| v == id)
        .context("unknown sentence_id")
}
fn change_script(script: &mut Value, command: &str, args: &Value) -> Result<Value> {
    if crate::scene_edits::supported(command) {
        return crate::scene_edits::apply(script, command, args);
    }
    let row = scene(script, args)?;
    let inverse = match command {
        "set_sentence_text" => {
            let text = args["text"].as_str().context("text is required")?;
            let idx = sentence_index(row, args)?;
            let old = row["narration"][idx].clone();
            row["narration"][idx] = json!(text);
            json!({"scene_id":args["scene_id"],"sentence_id":args["sentence_id"],"text":old})
        }
        "set_scene_params" => {
            ensure!(args["params"].is_object(), "params must be an object");
            let old = json!({"scene_id":args["scene_id"],"params":row["params"],"element_ids":row["element_ids"]});
            row["params"] = args["params"].clone();
            if let Some(ids) = args.get("element_ids").filter(|v| !v.is_null()) {
                ensure!(ids.is_object(), "element_ids must be an object");
                row["element_ids"] = ids.clone();
            }
            old
        }
        _ => bail!("unknown edit command {command}"),
    };
    project::assign_ids(script)?;
    project::validate(script)?;
    Ok(json!({"command":command,"args":inverse}))
}
/// Ignore unrelated hand edits. Refuse to undo over a newer change to this same field.
fn check_script_target(script: &mut Value, entry: &Value) -> Result<()> {
    let args = &entry["args"];
    let command = entry["command"].as_str().context("invalid edit command")?;
    if crate::scene_edits::supported(command) {
        ensure!(
            entry["scene_state"] == crate::scene_edits::snapshot(script, command, args)?,
            "scene order or content changed since the edit; current film preserved"
        );
        return Ok(());
    }
    let row = scene(script, args)?;
    let matches = match entry["command"].as_str() {
        Some("set_sentence_text") => row["narration"][sentence_index(row, args)?] == args["text"],
        Some("set_scene_params") => {
            row["params"] == args["params"]
                && entry
                    .get("applied_element_ids")
                    .is_none_or(|ids| ids == &row["element_ids"])
        }
        _ => false,
    };
    ensure!(
        matches,
        "the edited field changed since this history entry; your current edit was preserved"
    );
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct ReviewState {
    approved_script: Option<String>,
    #[serde(default)]
    approved_brief: Option<String>,
    status: String,
    outputs: String,
}
impl ReviewState {
    fn current(state: &State) -> Result<Self> {
        let gate = state
            .stages
            .get("script")
            .context("no script review is available")?;
        Ok(Self {
            approved_script: state.approved_script.clone(),
            approved_brief: state.approved_brief.clone(),
            status: gate.status.clone(),
            outputs: gate.outputs.clone(),
        })
    }
    fn apply(&self, state: &mut State) {
        let gate = state
            .stages
            .get_mut("script")
            .expect("validated script gate");
        gate.status = self.status.clone();
        gate.outputs = self.outputs.clone();
        state.approved_script = self.approved_script.clone();
        state.approved_brief = self.approved_brief.clone();
    }
}
impl Project {
    pub(crate) fn journal_approved_draft(&mut self,before:Value,after:Value,revision:&str,brief:&str,writer:&Value)->Result<EditReport> {
        let mut stacks=Stacks::load(&self.root,&self.state)?;
        let index=self.state.history.len();
        let entry=json!({"command":"apply_draft_bundle","actor":"user","args":{"bundle":after},
            "inverse":{"command":"apply_draft_bundle","args":{"bundle":before}},"draft_revision":revision,"reviewed_brief_sha256":brief,"writer":writer});
        stacks.advance("apply_draft_bundle",index);
        self.state.pending_edit=Some(json!({"entry":entry,"stacks":stacks}));
        self.save()?;
        self.finish_edit()?;
        Ok(self.report(&stacks,true,false,Some(index)))
    }
    fn report(
        &self,
        stacks: &Stacks,
        changed: bool,
        replayed: bool,
        entry: Option<usize>,
    ) -> EditReport {
        // The receipt identifies the committed step, even if a retry arrives after
        // another edit moves the cursor. Both rows come from this locked project.
        let recorded = entry.map(|i| &self.state.history[i]);
        let (undone, redone) = match recorded.and_then(|e| e["history_action"].as_str()) {
            Some("undo") => (
                entry.and_then(|i| original_edit(&self.state.history, i, true)),
                None,
            ),
            Some("redo") => (
                None,
                entry.and_then(|i| original_edit(&self.state.history, i, false)),
            ),
            _ => (None, None),
        };
        EditReport {
            changed,
            replayed,
            entry: recorded.cloned(),
            undone,
            redone,
            history: stacks.view(&self.state),
        }
    }
    fn review(
        &mut self,
        script: &Value,
        command: &str,
        args: &Value,
        prior: Option<&Value>,
        prior_index: Option<usize>,
    ) -> Result<Option<Value>> {
        let before = ReviewState::current(&self.state)?;
        ensure!(
            matches!(before.status.as_str(), "done" | "awaiting_review"),
            "current script is not awaiting review; the script stage must have completed"
        );
        let brief = project::project_hash(&self.dir.join("brief.md"))?;
        let gate = &self.state.stages["script"];
        ensure!(
            gate.inputs == brief,
            "the brief changed since this script was written; make the film again"
        );
        let hash = digest(script)?;
        if prior.is_none() && command == "approve_stage" {
            let reviewed = args["reviewed_script_sha256"]
                .as_str()
                .context("approval requires reviewed_script_sha256 from the displayed script")?;
            ensure!(
                reviewed == hash,
                "script changed after review; reopen the script before approving"
            );
        }
        let mut normalized = script.clone();
        project::assign_ids(&mut normalized)?;
        let normalized_hash = digest(&normalized)?;
        if let Some(e) = prior {
            ensure!(
                (e["script_hash"] == hash || e["normalized_hash"] == hash)
                    && e.get("brief_hash").is_none_or(|b| b == &brief),
                "script or brief changed since this approval; current review was preserved"
            );
            if let Some(after) = e.get("review_after") {
                ensure!(
                    after["approved_script"] == json!(before.approved_script)
                        || (after["approved_script"] == e["script_hash"]
                            && e["normalized_hash"] == hash
                            && before.approved_script.as_deref() == Some(&hash)),
                    "script approval changed since this history entry"
                );
            }
        }
        let mut after: ReviewState =
            if let Some(previous) = prior.and_then(|e| e.get("review_before")) {
                serde_json::from_value(previous.clone())?
            } else if command == "approve_stage" {
                ReviewState {
                    approved_script: Some(hash.clone()),
                    approved_brief: Some(brief.clone()),
                    status: "done".into(),
                    outputs: hash.clone(),
                }
            } else {
                ReviewState {
                    approved_script: None,
                    approved_brief: None,
                    status: "awaiting_review".into(),
                    outputs: hash.clone(),
                }
            };
        // Migrated approvals predate the full review snapshot. Preserve the prior
        // approved revision when undoing one of these on its original review gate.
        if let Some(e) = prior {
            if e.get("review_before").is_none() && e["command"] == "approve_stage" {
                if let Some(index) = prior_index {
                    for earlier in self.state.history[..index].iter().rev() {
                        if earlier["args"]["stage"]
                            .as_str()
                            .is_some_and(|stage| stage != "script")
                        {
                            continue;
                        }
                        match earlier["command"].as_str() {
                            Some("approve_stage" | "unapprove_stage")
                                if earlier.get("review_after").is_some() =>
                            {
                                after.approved_script = serde_json::from_value(
                                    earlier["review_after"]["approved_script"].clone(),
                                )?;
                                break;
                            }
                            Some("approve_stage") => {
                                after.approved_script =
                                    earlier["script_hash"].as_str().map(str::to_owned);
                                break;
                            }
                            Some("unapprove_stage") => break,
                            _ => (),
                        }
                    }
                }
            }
            if e["normalized_hash"] == hash
                && after.approved_script.as_deref() == e["script_hash"].as_str()
            {
                after.approved_script = Some(hash.clone());
                if after.outputs == e["script_hash"] {
                    after.outputs = hash.clone();
                }
            }
        }
        if before == after {
            return Ok(None);
        }
        let reverse = if before.approved_script.as_deref() == Some(&hash) {
            "approve_stage"
        } else {
            "unapprove_stage"
        };
        let entry = json!({"command":command,"args":args,"actor":"user","inverse":{"command":reverse,"args":{"stage":"script"}},
            "script_hash":hash,"normalized_hash":normalized_hash,"brief_hash":brief,"review_before":before,"review_after":after});
        after.apply(&mut self.state);
        Ok(Some(entry))
    }
    pub(crate) fn finish_edit(&mut self) -> Result<()> {
        let Some(tx) = self.state.pending_edit.clone() else {
            return Ok(());
        };
        let idx = self.state.history.len();
        let entry = &tx["entry"];
        let design_kind = entry["command"]
            .as_str()
            .and_then(crate::design::kind_for_edit);
        let bundle_edit=entry["command"]=="apply_draft_bundle";
        if design_kind.is_none() && !bundle_edit {
            let current = self.script()?;
            let baseline = if entry.get("history_action").is_some() { &tx["script"] } else { &current };
            crate::scenes::validate_project_change(self, baseline, &tx["script"])
                .context("invalid pending film script; the edit journal was preserved")?;
        }
        ensure!(
            matches!(
                entry["command"].as_str(),
                Some(
                    "set_sentence_text"
                        | "set_scene_params"
                        | "add_scene"
                        | "move_scene"
                        | "remove_scene"
                        | "set_style"
                        | "set_brand"
                        | "replace_composition"
                        | "upgrade_scenes" | "replace_scene" | "put_layer"
                        | "move_layer" | "remove_layer" | "insert_sting"
                        | "apply_draft_bundle"
                )
            ) && entry["args"].is_object()
                && inverse(entry).is_some(),
            "invalid pending edit history; the journal was preserved"
        );
        let next_stacks = tx
            .get("stacks")
            .map(|v| serde_json::from_value::<Stacks>(v.clone()))
            .transpose()?;
        if let Some(stacks) = &next_stacks {
            ensure!(
                stacks.seen == idx + 1 && stacks.undo.iter().chain(&stacks.redo).all(|i| *i <= idx),
                "invalid pending edit cursor; the journal was preserved"
            );
        }
        let next_receipt = if let Some(id) = tx["request_id"].as_str() {
            Some((
                id.to_owned(),
                Receipt {
                    digest: tx["request_digest"]
                        .as_str()
                        .context("invalid edit receipt")?
                        .into(),
                    entry: Some(idx),
                },
            ))
        } else {
            None
        };
        if bundle_edit {
            crate::draft::recover(self,entry)?;
        } else if let Some(kind) = design_kind {
            crate::design::finish_edit(self, kind, entry)?;
        } else {
            let script = self.script()?;
            let current = digest(&script)?;
            let wanted = digest(&tx["script"])?;
            if current != wanted {
                if let Some(before) = tx.get("before_hash") {
                    ensure!(
                        before == &current,
                        "pending film edit conflicts with a newer script; current script and journal were preserved"
                    );
                } else {
                    // Older pending edits have no digest. Derive the intended result by
                    // replaying their original operation on today's script before publication.
                    let mut rebuilt = script;
                    let e = &tx["entry"];
                    let inv = &e["inverse"];
                    if inv["command"].is_string() {
                        check_script_target(&mut rebuilt, inv)
                            .context("legacy pending edit conflicts with the script")?;
                    }
                    change_script(
                        &mut rebuilt,
                        e["command"].as_str().context("invalid legacy edit")?,
                        &e["args"],
                    )?;
                    ensure!(
                        digest(&rebuilt)? == wanted,
                        "legacy pending edit conflicts with a newer script"
                    );
                }
                project::write(&self.dir.join("script.json"), &tx["script"])?;
            }
        }
        self.state.history.push(entry.clone());
        if let Some(stacks) = next_stacks {
            self.state.edit_stacks = Some(stacks);
        }
        if let Some((id, receipt)) = next_receipt {
            self.state.edit_receipts.insert(id, receipt);
        }
        self.state.pending_edit = None;
        self.save()
    }
    pub(crate) fn journal_cursor(&self) -> Result<HistoryView> {
        Ok(Stacks::load(&self.root, &self.state)?.journal_cursor(&self.state))
    }

    fn replay(&self, stacks: &Stacks, key: &str, checksum: &str) -> Result<Option<EditReport>> {
        let Some(receipt) = self.state.edit_receipts.get(key) else {
            return Ok(None);
        };
        ensure!(
            receipt.digest == checksum,
            "edit request_id already belongs to a different request"
        );
        ensure!(
            receipt.entry.is_none_or(|i| i < self.state.history.len()),
            "invalid history receipt"
        );
        Ok(Some(self.report(stacks, false, true, receipt.entry)))
    }

    pub(crate) fn director_replay(
        &self,
        request_id: &str,
        command: &str,
        args: &Value,
        identity: &Value,
        reviewed_revision: &str,
    ) -> Result<Option<EditReport>> {
        let request = DirectorRequest {
            id: request_id,
            identity,
            reviewed_revision,
        };
        self.replay(
            &Stacks::load(&self.root, &self.state)?,
            &request.receipt_key(),
            &request.checksum(command, args)?,
        )
    }

    pub(crate) fn edit_as_director(
        &mut self,
        command: &str,
        args: Value,
        identity: &Value,
        request_id: &str,
        reviewed_revision: &str,
    ) -> Result<EditReport> {
        self.edit_with_origin(
            command,
            args,
            Some(DirectorRequest {
                id: request_id,
                identity,
                reviewed_revision,
            }),
            None,
        )
    }

    pub fn edit(&mut self, command: &str, args: Value) -> Result<EditReport> {
        if command=="approve_stage" && args["stage"]=="script" {
            let rev=args["draft_revision"].as_str().or_else(||args["reviewed_revision"].as_str());
            if self.state.pending_draft.is_some(){
                return crate::draft::approve(self,rev.context("Approve the displayed draft revision.")?);
            }
            if let Some(rev)=rev && let Some(i)=self.state.history.iter().position(|row|row["draft_revision"]==rev && row["command"]=="apply_draft_bundle"){
                return Ok(self.report(&Stacks::load(&self.root,&self.state)?,false,true,Some(i)));
            }
        }
        self.edit_with_origin(command, args, None, None)
    }

    pub(crate) fn upgrade_composition(&mut self, args:Value, legacy_ids:Value) -> Result<EditReport> {
        self.edit_with_origin("replace_composition", args, None, Some(legacy_ids))
    }

    fn edit_with_origin(
        &mut self,
        command: &str,
        mut args: Value,
        director: Option<DirectorRequest<'_>>,
        legacy_ids: Option<Value>,
    ) -> Result<EditReport> {
        ensure!(
            matches!(
                command,
                "undo"
                    | "redo"
                    | "approve_stage"
                    | "unapprove_stage"
                    | "set_sentence_text"
                    | "set_scene_params"
                    | "add_scene"
                    | "move_scene"
                    | "remove_scene"
                    | "take_pick"
                    | "select_pronunciation_dictionary"
                    | "set_style"
                    | "set_brand"
                    | "replace_composition"
                    | "upgrade_scenes" | "replace_scene" | "put_layer"
                    | "move_layer" | "remove_layer" | "insert_sting"
            ),
            "unknown edit command {command}"
        );
        let options = args
            .as_object_mut()
            .context("edit args must be an object")?;
        ensure!(
            director.is_none() || !options.contains_key("request_id"),
            "the Director request ID belongs to the host"
        );
        let user_id = options
            .remove("request_id")
            .map(|v| {
                let s = v.as_str().context("request_id must be a string")?;
                ensure!(
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
                    "invalid edit request_id"
                );
                Ok::<_, anyhow::Error>(s.to_owned())
            })
            .transpose()?;
        let (request, checksum) = match director {
            Some(request) => (
                Some(request.receipt_key()),
                request.checksum(command, &args)?,
            ),
            None => (user_id, digest(&json!([command, args]))?),
        };
        let mut stacks = Stacks::load(&self.root, &self.state)?;
        if let Some(id) = &request
            && let Some(reply) = self.replay(&stacks, id, &checksum)?
        {
            return Ok(reply);
        }
        let from = match command {
            "undo" => stacks.undo.last().copied(),
            "redo" => stacks.redo.last().copied(),
            _ => None,
        };
        if matches!(command, "undo" | "redo") && from.is_none() {
            self.no_change(&stacks, request, checksum)?;
            return Ok(self.report(&stacks, false, false, None));
        }
        let prior = from.map(|i| self.state.history[i].clone());
        let mut action = if let Some(e) = &prior {
            inverse(e).context("history entry has no inverse")?
        } else {
            json!({"command":command,"args":args})
        };
        if prior.is_none() && let Some(request) = director &&
            (crate::design::kind_for_edit(command).is_some() || command == "replace_composition" || crate::scene_edits::composed(command)) {
            action["args"]["reviewed_revision"]=json!(request.reviewed_revision);
        }
        let actual = action["command"]
            .as_str()
            .context("invalid edit command in history")?;
        let args = &action["args"];
        let design_kind = crate::design::kind_for_edit(actual);
        let mut script = if design_kind.is_some() || actual=="apply_draft_bundle" {
            Value::Null
        } else {
            let script = self.script()?;
            if actual == "replace_composition" || crate::scene_edits::composed(actual) {
                crate::scenes::validate_project_change(self, &script, &script)?;
            } else {
                crate::scenes::validate_project_script(self, &script)?;
            }
            script
        };
        let before = digest(&script)?;
        let is_review = matches!(actual, "approve_stage" | "unapprove_stage");
        ensure!(
            director.is_none() || !(is_review || actual == "select_pronunciation_dictionary"),
            "film approvals and dictionary selection require a user"
        );
        let mut review_pins = crate::review::Pins::default();
        let mut voice_pins = crate::voice_edits::Pins::default();
        let is_voice_edit = crate::voice_edits::supported(actual);
        let entry = if actual == "apply_draft_bundle" {
            let current=crate::draft::current_bundle(self)?;
            ensure!(prior.as_ref().is_some_and(|e|e["args"]["bundle"]==current),"The film changed after this draft was applied.");
            Some(json!({"command":actual,"args":args,"inverse":{"command":actual,"args":{"bundle":current}},"actor":"user"}))
        } else if actual == "replace_composition" {
            if let Some(previous) = &prior {
                ensure!(previous["args"]["script"] == script || previous["after_script_sha256"]==before, "The composition changed after this edit.");
            } else {
                ensure!(args["reviewed_revision"].as_str() == Some(&crate::design::revision(self)?), "Review the current film revision before replacing the composition.");
                ensure!(args["script"]["version"] == 2, "Choose a v2 composition.");
            }
            let next = args.get("script").context("Provide the complete composition.")?;
            // Replaying an exact journaled composition may restore a pre-guard layout.
            let baseline = if prior.is_some() { next } else { &script };
            crate::scenes::validate_project_change(self, baseline, next)?;
            if *next == script { None } else {
                let old = std::mem::replace(&mut script,next.clone());
                let mut entry=json!({"command":actual,"args":{"script":script},"actor":"user",
                    "inverse":{"command":actual,"args":{"script":old}}});
                if let Some(ids)=legacy_ids.or_else(||prior.as_ref().and_then(|e| e.get("legacy_ids")).cloned()) {
                    entry["legacy_ids"]=ids;
                }
                Some(entry)
            }
        } else if (script["version"] == 2 || actual=="upgrade_scenes") && crate::scene_edits::composed(actual) {
            ensure!(args["reviewed_revision"].as_str()==Some(&crate::design::revision(self)?), "Read the current film revision before editing the scene.");
            let old = script.clone();
            let ids = crate::scene_edits::compose(self, &mut script, actual, args)?;
            crate::scenes::validate_project_change(self, &old, &script)?;
            if script==old { None } else {
                let mut entry=json!({"command":actual,"args":args,"actor":"user","after_script_sha256":digest(&script)?,
                    "inverse":{"command":"replace_composition","args":{"script":old}}});
                if let Some(ids)=ids {entry["legacy_ids"]=ids;}
                Some(entry)
            }
        } else if let Some(kind) = design_kind {
            crate::design::prepare_edit(self, kind, args, prior.as_ref())?
        } else if is_voice_edit {
            crate::voice_edits::apply(
                self,
                &script,
                actual,
                args,
                prior.as_ref(),
                director.is_some(),
                &mut voice_pins,
            )?
        } else if is_review && args["stage"] != "script" {
            crate::review::apply(self, actual, args, prior.as_ref(), &mut review_pins)?
        } else if is_review {
            self.review(&script, actual, args, prior.as_ref(), from)?
        } else {
            let comparison = if let Some(e) = &prior {
                check_script_target(&mut script, e)?;
                before.clone()
            } else if project::assign_ids(&mut script)? {
                // Match the IDs shown for an imported script. Keep the actual
                // on-disk hash in the transaction, and publish IDs only alongside
                // a change to the requested script content.
                digest(&script)?
            } else {
                before.clone()
            };
            let inv = change_script(&mut script, actual, args)?;
            if digest(&script)? == comparison {
                None
            } else {
                let mut e = json!({"command":actual,"args":args,"inverse":inv,"actor":"user"});
                if comparison != before
                    && actual == "set_sentence_text"
                    && args["reviewed_revision"].is_string()
                {
                    // A review may predate the automatic IDs published with its first edit.
                    // Reversing the line alone cannot reproduce that pre-normalization digest.
                    e["before_hash"] = json!(before);
                    e["normalized_hash"] = json!(comparison);
                }
                if crate::scene_edits::supported(actual) {
                    e["scene_state"] = crate::scene_edits::snapshot(&script, actual, args)?;
                }
                if actual == "set_scene_params" {
                    e["applied_element_ids"] = scene(&mut script, args)?["element_ids"].clone();
                }
                Some(e)
            }
        };
        let Some(mut entry) = entry else {
            self.no_change(&stacks, request, checksum)?;
            return Ok(self.report(&stacks, false, false, None));
        };
        let index = self.state.history.len();
        if let Some(i) = from {
            entry["history_action"] = json!(command);
            entry["source_entry"] = json!(i);
        }
        if let Some(request) = director {
            entry["actor"] = json!("director");
            entry["origin"] = request.identity.clone();
            entry["request_id"] = json!(request.id);
            entry["reviewed_revision"] = json!(request.reviewed_revision);
        } else if let Some(id) = &request {
            entry["request_id"] = json!(id);
        }
        stacks.advance(command, index);
        if is_review || is_voice_edit {
            self.state.history.push(entry);
            self.state.edit_stacks = Some(stacks.clone());
            if let Some(id) = request {
                self.state.edit_receipts.insert(
                    id,
                    Receipt {
                        digest: checksum,
                        entry: Some(index),
                    },
                );
            }
            self.save()?;
        } else {
            self.state.pending_edit = Some(
                json!({"before_hash":before,"script":script,"entry":entry,"stacks":stacks,"request_id":request,"request_digest":checksum}),
            );
            self.save()?;
            self.finish_edit()?;
        }
        Ok(self.report(&stacks, true, false, Some(index)))
    }
    fn no_change(&mut self, stacks: &Stacks, id: Option<String>, digest: String) -> Result<()> {
        if let Some(id) = id {
            self.state.edit_receipts.insert(
                id,
                Receipt {
                    digest,
                    entry: None,
                },
            );
            self.state.edit_stacks = Some(stacks.clone());
            self.save()?;
        }
        Ok(())
    }
}
