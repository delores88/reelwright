//! A writer proposes one envelope. Review and publish the exact script, format and design together.
mod patch;
use crate::{
    design::{self, Kind, definition},
    dirs::check_file_if_present,
    project::{self, Project},
    scenes,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fmt, fs,
    io::{Read, Seek},
    path::Path,
};

#[derive(Debug)]
pub struct Invalid {
    errors: Vec<Value>,
    readable_rows: Option<Vec<Value>>,
}
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            self.errors[0]["message"]
                .as_str()
                .unwrap_or("Invalid draft.")
        )
    }
}
impl std::error::Error for Invalid {}
impl Invalid {
    fn at(path: &str, error: impl fmt::Display) -> Self {
        Self {
            errors: vec![json!({"path":path,"message":error.to_string()})],
            readable_rows: None,
        }
    }
    fn with_source_evidence(mut self, bundle: &Value, sources: &scenes::Sources) -> anyhow::Error {
        let replaced = self.errors.iter().any(|issue| {
            issue["path"]
                .as_str()
                .and_then(|path| bundle.pointer(path))
                .and_then(Value::as_str)
                .is_some_and(|id| sources.all_aliases_replaced(id))
        });
        if replaced {
            self.readable_rows = Some(
                sources.rows.iter().chain(&sources.replaced_rows).cloned().collect()
            );
        }
        self.into()
    }
    pub fn reply(&self) -> Value {
        json!({"ok":false,"code":"invalid_draft","message":self.to_string(),"errors":self.errors})
    }
}

/// Readable film inputs differed from their bound digests.
#[derive(Debug)]
pub struct InputsChanged(&'static str);

impl fmt::Display for InputsChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for InputsChanged {}

#[derive(Debug)]
pub struct LegacyReviewInputs {
    pub revision: String,
}

impl LegacyReviewInputs {
    pub(crate) fn from_pending(pending: &Value) -> Result<Self> {
        let revision = pending["draft_revision"].as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("Invalid saved draft revision.")?.to_owned();
        Ok(Self { revision })
    }
}
impl fmt::Display for LegacyReviewInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("This older draft cannot confirm which inputs changed. Restore the reviewed files to resume it, or archive this review to work with the current inputs.")
    }
}
impl std::error::Error for LegacyReviewInputs {}

impl InputsChanged {
    fn compare(recorded: &Value, actual: &str, message: &'static str) -> Result<()> {
        let digest = recorded
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("The writer handoff has an invalid input digest.")?;
        ensure!(digest.eq_ignore_ascii_case(actual), Self(message));
        Ok(())
    }
}

pub fn base_revision(p: &Project) -> Result<String> {
    design::revision(p)
}

fn bundle(p: &Project) -> Result<Value> {
    let meta = design::optional_json(&p.dir.join("film.json"))?.unwrap_or_default();
    Ok(
        json!({"script":design::optional_json(&p.dir.join("script.json"))?,
        "style":design::snapshot(p,Kind::Look)?,"brand":design::snapshot(p,Kind::Brand)?,"aspect_ratio":meta["aspect_ratio"]}),
    )
}

struct Admitted {
    files: Vec<definition::Prepared>,
    _sources: scenes::Sources,
    layout_issues: Vec<Value>,
}

impl Admitted {
    fn require_safe_layout(&self) -> Result<()> {
        if self.layout_issues.is_empty() {
            Ok(())
        } else {
            Err(Invalid {
                errors: self.layout_issues.clone(),
                readable_rows: None,
            }.into())
        }
    }
}

fn admit(p: &Project, b: &Value) -> Result<Admitted> {
    let mut needed = HashSet::new();
    scenes::collect_hashes(b, &mut needed);
    let sources = scenes::Sources::resolve(&p.root, &needed)?;
    let mut files = Vec::new();
    for (key, kind) in [("style", "look"), ("brand", "brand")] {
        if !b[key].is_null() {
            let prepared = definition::prepare(kind, &b[key], Some(&p.root)).map_err(|e| {
                let message = format!("{e:#}");
                let (path, why) = message
                    .split_once(':')
                    .filter(|(path, _)| path.starts_with('/'))
                    .unwrap_or(("", &message));
                Invalid::at(&format!("/{key}{path}"), why.trim()).with_source_evidence(b, &sources)
            })?;
            files.push(prepared);
        }
    }
    let mut layout_issues = Vec::new();
    if !b["script"].is_null() {
        let issues = rw_agents::scene_v2::validate(
            &b["script"],
            &json!({"version":1,"assets":sources.rows}),
            b.get("style").filter(|v| !v.is_null()),
            b.get("brand").filter(|v| !v.is_null()),
        );
        if !issues.is_empty() {
            return Err(Invalid {
                errors: issues
                    .iter()
                    .map(|e| json!({"path":format!("/script{}",e.path),"message":e.message}))
                    .collect(),
                readable_rows: None,
            }
            .with_source_evidence(b, &sources));
        }
        let aspect = b["aspect_ratio"].as_str().unwrap_or(crate::format::current(p)?.aspect_ratio);
        layout_issues = scenes::layout::draft_checks(
            &p.dir, &sources.rows, &b["script"], b.get("style").filter(|s| !s.is_null()),
            b.get("brand").filter(|s| !s.is_null()), aspect, None,
        )?.into_iter().map(|issue| {
            json!({"path":format!("/script{}",issue.path),"message":issue.message})
        }).collect();
    }
    Ok(Admitted {
        files,
        _sources: sources,
        layout_issues,
    })
}

struct Checked {
    base: String,
    inputs: design::RevisionInputs,
    revision: String,
    before: Value,
    after: Value,
    admitted: Admitted,
}

struct ReviewBinding<'a> {
    expected: &'a Value,
    amendment: Option<&'a Value>,
}

impl Checked {
    fn new(p: &Project, draft: &Value) -> Result<Self> {
        Self::at_base(p, draft, design::revision_with_inputs(p)?, None)
    }

    fn at_base(
        p: &Project,
        draft: &Value,
        (base, inputs): (String, design::RevisionInputs),
        reviewed: Option<ReviewBinding<'_>>,
    ) -> Result<Self> {
        let fields = draft
            .as_object()
            .ok_or_else(|| Invalid::at("", "Supply a draft object."))?;
        for key in ["script", "aspect_ratio", "style", "brand"] {
            if !fields.contains_key(key) {
                return Err(
                    Invalid::at(&format!("/{key}"), "This draft field is required.").into(),
                );
            }
        }
        if fields.len() != 4 {
            return Err(Invalid::at(
                "",
                "Use only script, aspect_ratio, style and brand in a draft.",
            )
            .into());
        }
        if draft["script"]["version"] != 2 {
            return Err(Invalid::at("/script/version", "Choose scene version 2.").into());
        }
        if !matches!(
            draft["aspect_ratio"].as_str(),
            Some("16:9" | "9:16" | "1:1" | "4:5")
        ) {
            return Err(Invalid::at("/aspect_ratio", "Choose 16:9, 9:16, 1:1 or 4:5.").into());
        }
        let before = bundle(p)?;
        let mut after = draft.clone();
        for key in ["style", "brand"] {
            if after[key].is_null() {
                after[key] = before[key].clone();
            }
        }
        let brief_path = p.dir.join("brief.md");
        let brief = brief_path
            .try_exists()?
            .then(|| project::project_hash(&brief_path))
            .transpose()?;
        let revision_for = |rows: &[Value]| -> Result<String> {
            let mut hashes = rows.iter().map(project::digest).collect::<Result<Vec<_>>>()?;
            hashes.sort();
            project::digest(&json!(["writer-draft-v2", base, brief, draft, after, hashes]))
        };
        let admitted = match admit(p, &after) {
            Ok(admitted) => admitted,
            Err(error) => {
                if let Some(binding) = reviewed
                    && let Some(rows) = error
                        .downcast_ref::<Invalid>()
                        .and_then(|e| e.readable_rows.as_ref())
                {
                    // If a portable directory or its sidecar disappeared, the remaining
                    // rows cannot reproduce the proposal, even if all visible bytes changed.
                    let revision = revision_for(rows)?;
                    let bound = match binding.amendment {
                        Some(amendment) => amended_revision(&revision, amendment)?,
                        None => revision,
                    };
                    if *binding.expected == bound {
                        return Err(error.context(InputsChanged(
                            "A referenced asset changed. Review a fresh draft."
                        )));
                    }
                    return Err(error.context("Some reviewed asset copies could not be confirmed. Restore their files and metadata and retry."));
                }
                return Err(error);
            }
        };
        // Bound proposals from an earlier engine still need an inspectable,
        // revision-checked route to repair. New drafts and approval enforce layout.
        if reviewed.is_none() {
            admitted.require_safe_layout()?;
        }
        let revision = revision_for(&admitted._sources.rows)?;
        Ok(Self {
            base,
            inputs,
            revision,
            before,
            after,
            admitted,
        })
    }
    fn result(&self) -> Value {
        json!({"ok":true,"draft_revision":self.revision,"aspect_ratio":self.after["aspect_ratio"],
        "scene_count":self.after["script"]["scenes"].as_array().unwrap().len()})
    }
}

pub fn validate(folder: &Path, draft: &Value) -> Result<Value> {
    Project::inspect_writer(folder, |p| Ok(Checked::new(p, draft)?.result()))
}

pub fn validate_file(folder: &Path, input: &Path) -> Result<Value> {
    let value = design::file_input(input).map_err(|e| Invalid::at("", e))?;
    validate(folder, &value)
}

fn handoff(p: &Project, report: &Value) -> Result<(Value, fs::File)> {
    let relative = report["draft_file"]
        .as_str()
        .context("The writer did not identify its draft handoff.")?;
    let name = relative
        .strip_prefix("handoffs/")
        .filter(|v| {
            crate::assets::valid_component(v) && v.starts_with("draft-") && v.ends_with(".json")
        })
        .context("Invalid writer handoff path.")?;
    let folder = p.root.sub(Path::new("handoffs"), false)?;
    let (mut file, hash) = project::pin_hashed(&folder.path().join(name))?;
    ensure!(
        Some(hash.as_str()) == report["draft_sha256"].as_str(),
        "The writer handoff changed."
    );
    ensure!(
        file.metadata()?.len() <= 2 * 1024 * 1024,
        "The draft exceeds 2 MiB."
    );
    file.rewind()?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let envelope: Value = serde_json::from_str(&text)?;
    InputsChanged::compare(
        &envelope["brief_sha256"],
        &project::project_hash(&p.dir.join("brief.md"))?,
        "The brief changed. Review a fresh draft.",
    )?;
    Ok((envelope, file))
}

#[derive(Debug)]
pub struct UnsavedReview;
impl fmt::Display for UnsavedReview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The writer finished, but the film could not save the review in state.json.")
    }
}
impl std::error::Error for UnsavedReview {}

pub fn receive(p: &mut Project, report: &Value) -> Result<Value> {
    if let Some(pending) = &p.state.pending_draft {
        ensure!(
            pending["report"] == *report,
            "Another draft is waiting for review."
        );
        return Ok(Proposal::load(p, pending)?.summary());
    }
    let (handoff, _source_pin) = handoff(p, report)?;
    let checked = Checked::new(p, &handoff["draft"])?;
    ensure!(
        handoff["base_revision"] == checked.base,
        "The film changed while its writer was working."
    );
    if let Some(validated) = report.get("draft_revision") {
        ensure!(*validated == checked.revision, "The draft inputs changed since the writer validated its handoff.");
    }
    p.state.pending_draft = Some(json!({"report":report,"draft_revision":checked.revision,
        "asset_index_present":checked.inputs.index.is_some(), "design_files":checked.inputs.filenames(),
        "design_documents":checked.inputs.document_hashes()?, "reviewed_edit_count":p.state.history.len()}));
    let stage = p.state.stages.entry("script".into()).or_default();
    stage.status = "awaiting_review".into();
    stage.report = report.clone();
    p.save().context(UnsavedReview)?;
    Ok(checked.result())
}

/// Studio can display an existing review while the film coordinator holds its
/// mutation lock. Read from the same bounded and validated handoff as the CLI.
pub fn inspect_review(folder: &Path) -> Result<Option<Value>> {
    if design::optional_json(&folder.join("state.json"))?
        .is_none_or(|state| state["pending_draft"].is_null())
    {
        return Ok(None);
    }
    Project::inspect_writer(folder, |p| {
        p.state
            .pending_draft
            .as_ref()
            .map(|_| review(p))
            .transpose()
    })
}

struct Proposal {
    draft: Value,
    checked: Checked,
    revision: String,
    original_revision: String,
    brief: String,
    _source_pin: fs::File,
    _brief_pin: fs::File,
    _original_inputs: Option<Admitted>,
}

fn amended_revision(revision: &str, amendment: &Value) -> Result<String> {
    project::digest(&json!(["director-draft-v1", revision, amendment]))
}

impl Proposal {
    fn load(p: &Project, pending: &Value) -> Result<Self> {
        let (brief_pin, brief) = project::pin_hashed(&p.dir.join("brief.md"))?;
        let (mut source, source_pin) = handoff(p, &pending["report"])?;
        let mut draft = source["draft"].take();
        let (base, inputs) = design::revision_with_inputs(p)?;
        let base_check = InputsChanged::compare(
            &source["base_revision"],
            &base,
            "The film changed since the writer prepared its draft.",
        );
        if inputs.index.is_none() {
            // Older proposals did not record index presence. Their exact no-index base
            // can still be reviewed. A mismatch alone cannot establish what disappeared.
            if let Some(value) = pending.get("asset_index_present") {
                let was_present = value.as_bool().context("Invalid saved asset index presence.")?;
                ensure!(
                    !was_present,
                    "The asset index for this draft is unavailable. Restore it and retry."
                );
            } else if base_check.as_ref().is_err_and(|e| e.is::<InputsChanged>()) {
                anyhow::bail!(
                    "The saved draft's inputs could not be confirmed. Restore the reviewed inputs or rebuild the asset index and retry."
                );
            }
        }
        if let Err(error) = base_check {
            if error.is::<InputsChanged>() {
                inputs.confirm_pins(p, pending, &source["base_revision"])?;
            }
            return Err(error);
        }
        let original = pending
            .get("amendment")
            .map_or(&pending["draft_revision"], |a| &a["original_draft_revision"]);
        let mut checked = Checked::at_base(
            p, &draft, (base, inputs),
            Some(ReviewBinding { expected: original, amendment: None }),
        )?;
        let original_revision = checked.revision.clone();
        let mut original_inputs = None;
        let revision = if let Some(amendment) = pending.get("amendment") {
            ensure!(
                amendment["original_draft_revision"] == original_revision,
                "The original writer draft or its sources changed."
            );
            draft = pending
                .get("revised_draft")
                .context("Missing revised proposal.")?
                .clone();
            original_inputs = Some(checked.admitted);
            checked = Checked::at_base(
                p, &draft, design::revision_with_inputs(p)?,
                Some(ReviewBinding {
                    expected: &pending["draft_revision"], amendment: Some(amendment),
                }),
            )?;
            amended_revision(&checked.revision, amendment)?
        } else {
            ensure!(
                pending.get("revised_draft").is_none(),
                "Missing draft amendment details."
            );
            checked.revision.clone()
        };
        ensure!(
            pending["draft_revision"] == revision,
            "The draft, film or sources have changed. Request a fresh review."
        );
        Ok(Self {
            draft,
            checked,
            revision,
            original_revision,
            brief,
            _source_pin: source_pin,
            _brief_pin: brief_pin,
            _original_inputs: original_inputs,
        })
    }

    fn summary(&self) -> Value {
        let mut result = self.checked.result();
        result["draft_revision"] = json!(self.revision);
        result
    }
}

pub fn review(p: &Project) -> Result<Value> {
    let pending = p
        .state
        .pending_draft
        .as_ref()
        .context("No composed draft is waiting for review.")?;
    let proposal = Proposal::load(p, pending)?;
    let mut result = json!({"ok":true,"status":"awaiting_review","stage":"script","next_stage":"storyboard",
        "revision":proposal.revision,"draft_revision":proposal.revision,"draft":proposal.draft,"writer":pending["report"]});
    if !proposal.checked.admitted.layout_issues.is_empty() {
        result["layout_issues"] = json!(proposal.checked.admitted.layout_issues);
    }
    if let Some(amendment) = pending.get("amendment") {
        result["amendment"] = amendment.clone();
    }
    Ok(result)
}

/// Archive the exact, still-blocked review under the film lock when the user chooses new inputs.
pub fn archive_legacy(p: &mut Project, revision: &str) -> Result<()> {
    let pending = p.state.pending_draft.as_ref().context("There is no pending draft to archive.")?;
    ensure!(pending["draft_revision"] == revision, "The pending draft changed. Read the current review again.");
    let error = Proposal::load(p, pending).err();
    ensure!(error.as_ref().is_some_and(|e| e.is::<LegacyReviewInputs>()),
        "This draft no longer needs recovery. Open the current review.");
    let archive = p.state.other.entry("archived_drafts".into()).or_insert_with(|| json!({}))
        .as_object_mut().context("The film's draft archive could not be read.")?;
    // The untouched writer envelope stays in handoffs/. Keep the complete receipt
    // and any Director amendment in the same atomic state write that retires it.
    archive.insert(revision.to_owned(), pending.clone());
    p.state.pending_draft = None;
    if let Some(stage) = p.state.stages.get_mut("script") {
        stage.status = "stale".into();
    }
    p.save()
}

/// Caller holds the film lock and commits this proposal together with the Director's call receipt.
pub(crate) fn revise(
    p: &mut Project,
    expected: &str,
    edits: &Value,
    origin: &Value,
) -> Result<Value> {
    let Some(pending) = &p.state.pending_draft else {
        return Ok(
            json!({"ok":false,"code":"no_pending_draft","message":"No draft is waiting for review."}),
        );
    };
    let stale = || {
        json!({"ok":false,"code":"stale_draft_revision",
        "message":"The draft, brief or film inputs changed. Read the current proposal before editing."})
    };
    if pending["draft_revision"] != expected {
        return Ok(stale());
    }
    let Ok(current) = Proposal::load(p, pending) else {
        return Ok(stale());
    };
    let mut revised = current.draft.clone();
    patch::apply(&mut revised, edits)?;
    let changed = revised != current.draft;
    let mut result = current.summary();
    if changed {
        let checked = Checked::new(p, &revised).map_err(|error| {
            if error.is::<Invalid>() { error } else {
                Invalid::at("", "A file required by this proposal could not be verified. Review the film assets.").into()
            }
        })?;
        if checked.base != current.checked.base {
            return Ok(stale());
        }
        let amendment = json!({"actor":"director","origin":origin,"previous_draft_revision":expected,
            "original_draft_revision":current.original_revision});
        let revision = amended_revision(&checked.revision, &amendment)?;
        result = checked.result();
        result["draft_revision"] = json!(revision);
        let pending = p
            .state
            .pending_draft
            .as_mut()
            .expect("verified pending proposal");
        pending["amendment"] = amendment;
        pending["revised_draft"] = revised;
        pending["draft_revision"] = json!(revision);
        pending["asset_index_present"] = json!(checked.inputs.index.is_some());
        pending["design_files"] = json!(checked.inputs.filenames());
        pending["design_documents"] = checked.inputs.document_hashes()?;
        pending["reviewed_edit_count"] = json!(p.state.history.len());
    }
    result["changed"] = json!(changed);
    result["status"] = json!("awaiting_review");
    result["revision"] = result["draft_revision"].clone();
    result["previous_draft_revision"] = json!(expected);
    Ok(result)
}

pub fn approve(p: &mut Project, rev: &str) -> Result<crate::EditReport> {
    let pending = p
        .state
        .pending_draft
        .as_ref()
        .context("No draft is waiting for approval.")?;
    let proposal = Proposal::load(p, pending)?;
    ensure!(
        rev == proposal.revision,
        "The reviewed draft, film or its sources changed. Request a fresh review."
    );
    let checked = proposal.checked;
    checked.admitted.require_safe_layout()?;
    for files in &checked.admitted.files {
        files.publish_film(&p.root)?;
    }
    let mut writer = pending["report"].clone();
    if let Some(amendment) = pending.get("amendment") {
        writer["amendment"] = amendment.clone();
    }
    p.journal_approved_draft(checked.before, checked.after, rev, &proposal.brief, &writer)
}

pub(crate) fn current_bundle(p: &Project) -> Result<Value> {
    bundle(p)
}

fn write_optional(path: &Path, value: &Value) -> Result<()> {
    check_file_if_present(path)?;
    if value.is_null() {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    } else {
        project::write(path, value)?;
    }
    Ok(())
}

pub(crate) fn recover(p: &mut Project, entry: &Value) -> Result<()> {
    let (_brief_pin, current_brief) = project::pin_hashed(&p.dir.join("brief.md"))?;
    let approving = entry.get("history_action").is_none();
    if approving {
        let reviewed = match entry["reviewed_brief_sha256"].as_str() {
            Some(digest) => digest.to_owned(),
            None => handoff(p, &entry["writer"])?.0["brief_sha256"]
                .as_str()
                .context("Missing reviewed brief.")?
                .to_owned(),
        };
        ensure!(
            reviewed == current_brief,
            "The brief changed after this approval was recorded. Restore the reviewed brief to finish the pending edit."
        );
    }
    let after = &entry["args"]["bundle"];
    let before = &entry["inverse"]["args"]["bundle"];
    let current = bundle(p)?;
    for key in ["script", "style", "brand", "aspect_ratio"] {
        ensure!(
            after.get(key).is_some()
                && before.get(key).is_some()
                && (current[key] == before[key] || current[key] == after[key]),
            "The pending composition conflicts with a newer {key}."
        );
    }
    // A recovered undo may restore an unversioned film or the initial empty project.
    let mut validated = after.clone();
    if !after["script"].is_null() && after["script"].get("version").is_none() {
        project::validate(&after["script"])?;
        validated["script"] = Value::Null;
    }
    let admitted = admit(p, &validated)?;
    if approving {
        admitted.require_safe_layout()?;
    }
    for (key, file) in [("style", "style.json"), ("brand", "brand.json")] {
        if current[key] != after[key] {
            let design = p.root.sub(Path::new("design"), true)?.for_publish()?;
            write_optional(&design.path().join(file), &after[key])?;
        }
    }
    if current["aspect_ratio"] != after["aspect_ratio"] {
        let path = p.dir.join("film.json");
        let mut meta = design::optional_json(&path)?
            .filter(Value::is_object)
            .unwrap_or(json!({}));
        if after["aspect_ratio"].is_null() {
            meta.as_object_mut().unwrap().remove("aspect_ratio");
        } else {
            ensure!(
                matches!(
                    after["aspect_ratio"].as_str(),
                    Some("16:9" | "9:16" | "1:1" | "4:5")
                ),
                "Invalid composition aspect."
            );
            meta["aspect_ratio"] = after["aspect_ratio"].clone();
        }
        project::write(&path, &meta)?;
    }
    if current["script"] != after["script"] {
        write_optional(&p.dir.join("script.json"), &after["script"])?;
    }
    p.state.pending_draft = None;
    p.state.approved_script = None;
    p.state.approved_brief = None;
    if !after["script"].is_null() {
        let brief = if approving {
            current_brief
        } else {
            p.state
                .stages
                .get("script")
                .map(|s| s.inputs.clone())
                .unwrap_or_default()
        };
        let hash = project::digest(&after["script"])?;
        let stage = p.state.stages.entry("script".into()).or_default();
        stage.inputs = brief.clone();
        stage.outputs = hash.clone();
        stage.status = "done".into();
        if let Some(writer) = entry.get("writer") {
            stage.report = writer.clone();
        }
        if approving {
            p.state.approved_script = Some(hash);
            p.state.approved_brief = Some(brief);
        }
    } else {
        p.state.stages.remove("script");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal() -> Value {
        json!({"aspect_ratio":"9:16","style":null,
            "brand":{"version":1,"id":"arch","name":"Arch","palette":{"accent":"#AABB44"},
                "type":{"heading":{"bundled":"Inter SemiBold"},"body":{"bundled":"Source Serif 4 Regular"}},
                "logo":{"svg":"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'><circle cx='10' cy='10' r='5'/></svg>"},
                "intro":null,"outro":null},
            "script":{"version":2,"title":"A new mark","scenes":[{"id":"opening",
                "timing":{"kind":"silent","duration_ms":700},"layers":[{"kind":"logo","id":"identity","source":"brand"}]}]}})
    }

    fn stage(p: &mut Project, draft: &Value) -> Result<Value> {
        let dir = p.root.sub(Path::new("handoffs"), true)?.for_publish()?;
        let path = dir.path().join("draft-test.json");
        let brief = project::project_hash(&p.dir.join("brief.md"))?;
        project::write(
            &path,
            &json!({"draft":draft,"brief_sha256":brief,"base_revision":base_revision(p)?}),
        )?;
        let report = json!({"ok":true,"status":"draft_ready","draft_file":"handoffs/draft-test.json",
            "draft_sha256":project::project_hash(&path)?,"session_id":"test-session"});
        receive(p, &report)?;
        review(p)
    }

    #[test]
    fn complete_envelope_can_be_reviewed_before_first_script_and_undone() -> Result<()> {
        let film = tempfile::tempdir()?;
        let root = film.path();
        fs::write(root.join("brief.md"), "Create a mark.")?;
        project::write(&root.join("film.json"), &json!({"owner_note":"retain"}))?;
        let mut p = Project::open(root)?;
        let draft = proposal();
        let valid = validate(root, &draft)?;
        assert!(!root.join("script.json").exists());
        assert!(!root.join("design").exists());
        let reviewed = stage(&mut p, &draft)?;
        assert_eq!(reviewed["draft_revision"], valid["draft_revision"]);
        let rev = reviewed["draft_revision"].as_str().unwrap();
        assert!(approve(&mut p, "outdated").is_err());
        approve(&mut p, rev)?;
        assert_eq!(bundle(&p)?, draft);
        assert_eq!(
            project::read(&root.join("film.json"))?["owner_note"],
            "retain"
        );
        p.edit(
            "approve_stage",
            json!({"stage":"script","draft_revision":rev}),
        )?;
        assert_eq!(p.state.history.len(), 1);
        p.edit("undo", json!({}))?;
        assert!(!root.join("script.json").exists());
        assert!(!root.join("design/brand.json").exists());
        p.edit("redo", json!({}))?;
        assert_eq!(bundle(&p)?, draft);
        Ok(())
    }

    #[test]
    fn revised_draft_retains_inherited_design_and_writer_handoff_across_restart() -> Result<()> {
        let film = tempfile::tempdir()?;
        let root = film.path();
        fs::write(root.join("brief.md"), "Create a mark.")?;
        fs::create_dir(root.join("design"))?;
        let look: Value = serde_json::from_str(design::EXPLAINER)?;
        project::write(&root.join("design/style.json"), &look)?;
        let mut p = Project::open(root)?;
        let original = stage(&mut p, &proposal())?;
        let source = root.join("handoffs/draft-test.json");
        let handoff_bytes = fs::read(&source)?;
        let r0 = original["draft_revision"].as_str().unwrap();
        let origin = json!({"provider":"codex","session_id":"director","turn_id":"first"});
        let ops = json!([
            {"op":"remove","path":"/script/scenes/0/layers/0"},
            {"op":"add","path":"/script/scenes/0/layers/-","value":{"id":"card","kind":"text","style":"title","text":"Daybreak"}},
            {"op":"replace","path":"/aspect_ratio","value":"1:1"}
        ]);
        let updated = revise(&mut p, r0, &ops, &origin)?;
        let r1 = updated["draft_revision"].as_str().unwrap();
        assert_ne!(r1, r0);
        assert_eq!(updated["changed"], true);
        assert_eq!(
            project::read(&root.join("state.json"))?["pending_draft"]["draft_revision"],
            r0
        );
        let noop = revise(
            &mut p,
            r1,
            &json!([{"op":"replace","path":"/aspect_ratio","value":"1:1"}]),
            &origin,
        )?;
        assert_eq!(noop["changed"], false);
        assert_eq!(noop["draft_revision"], r1);
        assert!(approve(&mut p, r0).is_err());
        assert!(p.state.history.is_empty());
        p.save()?;
        drop(p);
        let reviewed = inspect_review(root)?.unwrap();
        assert_eq!(reviewed["writer"], original["writer"]);
        assert_eq!(reviewed["amendment"]["origin"], origin);
        assert_eq!(reviewed["amendment"]["previous_draft_revision"], r0);
        assert_eq!(reviewed["draft_revision"], r1);
        assert_eq!(
            reviewed["draft"]["script"]["scenes"][0]["layers"][0]["text"],
            "Daybreak"
        );
        assert!(reviewed["draft"]["style"].is_null());
        assert!(!root.join("script.json").exists());
        assert!(!root.join("design/brand.json").exists());
        assert!(!root.join("film.json").exists());
        let mut p = Project::open(root)?;
        assert_eq!(receive(&mut p, &original["writer"])?["draft_revision"], r1);
        approve(&mut p, r1)?;
        let mut expected = reviewed["draft"].clone();
        expected["style"] = look;
        assert_eq!(bundle(&p)?, expected);
        assert_eq!(fs::read(&source)?, handoff_bytes);
        assert_eq!(
            p.state.history[0]["writer"]["draft_sha256"],
            original["writer"]["draft_sha256"]
        );
        Ok(())
    }

    #[test]
    fn invalid_patch_and_changed_original_cannot_change_a_pending_proposal() -> Result<()> {
        let film = tempfile::tempdir()?;
        let root = film.path();
        fs::write(root.join("brief.md"), "Create a mark.")?;
        let mut p = Project::open(root)?;
        let original = stage(&mut p, &proposal())?;
        let r0 = original["draft_revision"].as_str().unwrap();
        let change = json!({"op":"replace","path":"/script/title","value":"Revised"});
        let origin = json!({"turn_id":"first"});
        let pending = p.state.pending_draft.clone();
        for illegal in [
            json!({"op":"add","path":"/report","value":{}}),
            json!({"op":"replace","path":"/script/weird~2field","value":0}),
            json!({"op":"remove","path":"/script/scenes/01"}),
            json!({"op":"remove","path":"/script/title","value":null}),
        ] {
            let error = revise(&mut p, r0, &json!([change, illegal]), &origin).unwrap_err();
            assert_eq!(
                error.downcast_ref::<Invalid>().unwrap().errors[0]["path"],
                "/edits/1"
            );
            assert_eq!(p.state.pending_draft, pending);
        }
        let updated = revise(&mut p, r0, &json!([change]), &origin)?;
        let r1 = updated["draft_revision"].as_str().unwrap();
        let reverted = revise(
            &mut p,
            r1,
            &json!([{"op":"replace","path":"/script/title","value":original["draft"]["script"]["title"]}]),
            &origin,
        )?;
        let r2 = reverted["draft_revision"].as_str().unwrap();
        assert_ne!(
            r2, r0,
            "returning to old wording must still require fresh approval"
        );
        assert_eq!(review(&p)?["draft"], original["draft"]);
        assert_eq!(review(&p)?["amendment"]["previous_draft_revision"], r1);
        fs::write(root.join("handoffs/draft-test.json"), "{}")?;
        assert!(review(&p).is_err());
        assert_eq!(
            revise(&mut p, r2, &json!([change]), &origin)?["code"],
            "stale_draft_revision"
        );
        assert!(approve(&mut p, r2).is_err());
        assert!(p.state.history.is_empty());
        assert!(!root.join("script.json").exists());
        Ok(())
    }

    #[test]
    fn changed_inputs_reject_approval_and_half_published_edits_finish_on_reopen() -> Result<()> {
        let film = tempfile::tempdir()?;
        let root = film.path();
        fs::write(root.join("brief.md"), "Create a mark.")?;
        let mut p = Project::open(root)?;
        let draft = proposal();
        let reviewed = stage(&mut p, &draft)?;
        fs::write(root.join("brief.md"), "Different brief.")?;
        assert!(approve(&mut p, reviewed["draft_revision"].as_str().unwrap()).is_err());
        assert!(!root.join("script.json").exists());
        fs::write(root.join("brief.md"), "Create a mark.")?;
        approve(&mut p, reviewed["draft_revision"].as_str().unwrap())?;
        let entry = p.state.history.pop().unwrap();
        p.state.pending_edit = Some(json!({"entry":entry}));
        fs::remove_file(root.join("script.json"))?;
        p.save()?;
        drop(p);
        fs::write(root.join("brief.md"), "A subsequent production brief.")?;
        assert!(Project::open(root).is_err());
        assert!(!root.join("script.json").exists());
        fs::write(root.join("brief.md"), "Create a mark.")?;
        let p = Project::open(root)?;
        assert_eq!(bundle(&p)?, draft);
        assert!(p.state.pending_edit.is_none());
        let mut invalid = draft;
        invalid["script"]["scenes"][0]["layers"][0]["kind"] = json!("missing");
        let e = validate(root, &invalid).unwrap_err();
        assert!(
            e.downcast_ref::<Invalid>().unwrap().errors[0]["path"]
                .as_str()
                .unwrap()
                .starts_with("/script/scenes/0/layers/0")
        );
        Ok(())
    }
}
