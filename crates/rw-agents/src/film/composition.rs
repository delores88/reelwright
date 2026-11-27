use super::*;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    pub path: PathBuf,
    identity: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Composition {
    pub base_revision: String,
    pub library: Option<Library>,
}

impl Composition {
    pub fn new(revision: &str, library: Option<PathBuf>) -> Result<Self> {
        ensure!(
            !revision.is_empty()
                && revision.len() <= 256
                && !revision.chars().any(char::is_control),
            "Choose a valid film revision."
        );
        let library = library
            .map(|path| -> Result<Library> {
                ensure!(path.is_absolute(), "Select a library by absolute path.");
                let selected = disk::ProjectDir::root(&path, false)?;
                let path = selected.path().canonicalize()?;
                let identity = session::director_tools::folder_identity(&path)?;
                Ok(Library { path, identity })
            })
            .transpose()?;
        Ok(Self {
            base_revision: revision.into(),
            library,
        })
    }

    pub fn library_matches(&self) -> Result<bool> {
        let Some(library) = &self.library else {
            return Ok(true);
        };
        let selected = disk::ProjectDir::root(&library.path, false)?;
        Ok(session::director_tools::folder_identity(selected.path())? == library.identity)
    }
}

pub(super) fn prompt(project: &Path, record: &Record, previous: Option<Value>) -> Result<String> {
    let metadata = existing(&project.join("film.json"))?
        .map(|s| serde_json::from_str::<Value>(&s))
        .transpose()?
        .unwrap_or_default();
    let inputs = json!({
        "brief":record.brief, "previous_script":previous, "questions_and_answers":record.questions,
        "selected_aspect_ratio":metadata.get("aspect_ratio").or_else(|| metadata.pointer("/short/aspect_ratio"))
            .and_then(Value::as_str).unwrap_or("16:9"),
        "library_selected":record.composition.as_ref().is_some_and(|c| c.library.is_some()),
        "behavior":record.options.behavior, "draft_schema":composition_schema()?,
    });
    Ok(format!(
        "{}\n{inputs}",
        include_str!("composition-prompt.txt")
    ))
}

fn document(draft: &FilmDraft, record: &Record) -> Result<Vec<u8>> {
    let base = &record
        .composition
        .as_ref()
        .context("Missing composition revision.")?
        .base_revision;
    Ok(serde_json::to_vec(&json!({
        "base_revision":base, "brief_sha256":hex::encode(Sha256::digest(record.brief.as_bytes())),
        "draft":draft.script
    }))?)
}

pub(super) fn candidate_hash(draft: &FilmDraft, record: &Record) -> Result<String> {
    Ok(hex::encode(Sha256::digest(document(draft, record)?)))
}

fn handoff_name(record: &Record) -> String {
    format!("draft-{}.json", record.run)
}

pub(super) fn validate_candidate_checked(
    project: &Path,
    record: &Record,
    candidate: &Value,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Value> {
    let composition = record
        .composition
        .as_ref()
        .context("Missing composition revision.")?;
    validate_envelope_shape(candidate)?;
    let checked = session::director_tools::writer_checked(
        project,
        &record.provider,
        &composition.base_revision,
        "validate_scenes",
        &json!({"draft":candidate}),
        check,
    )?;
    if checked["ok"] != true {
        let diagnostics = checked["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .take(6)
            .filter_map(|e| {
                Some(format!(
                    "{}: {}",
                    e["path"].as_str()?,
                    e["message"].as_str()?
                ))
            })
            .collect::<Vec<_>>();
        anyhow::bail!(
            "{}",
            if diagnostics.is_empty() {
                checked["message"]
                    .as_str()
                    .unwrap_or("The draft failed the film's validation.")
                    .to_owned()
            } else {
                diagnostics.join("\n")
            }
        );
    }
    Ok(checked)
}

pub(super) fn publish(
    project: &Path,
    provider: &str,
    draft: &FilmDraft,
    saved: &Record,
) -> Result<Value> {
    publish_with_validation(project, provider, draft, saved, validate_candidate_checked)
}

/// Validation committed before the writer saved its completion checkpoint.
/// Make may finish that publication while it still holds the coordinator lock.
pub(super) fn recover_committed(
    project: &Path,
    record: &Record,
    draft: &FilmDraft,
    saved: &Record,
) -> Result<Option<Value>> {
    let hash = candidate_hash(draft, record)?;
    if binding::verified_publication(project, record, &hash)?.is_none() {
        return Ok(None);
    }
    // Publication rechecks the host grant before writing. Never invoke the
    // native validator under this lock, even if that grant becomes unavailable.
    publish_with_validation(project, &record.provider, draft, saved, |_, _, _, _| {
        anyhow::bail!("The writer's saved validation receipt is missing.")
    })
    .map(Some)
}

pub(super) fn verify_journal(record: &Record, draft: &FilmDraft, saved: &Record) -> Result<()> {
    ensure!(
        record.run == saved.run
            && record.run == draft.run
            && record.provider == draft.provider
            && record.provider == saved.provider
            && record.session_id == saved.session_id
            && record.composition == saved.composition
            && record.brief == draft.brief
            && record.brief == saved.brief
            && record.base_script == draft.base_script,
        "Draft and writer request do not match."
    );
    Ok(())
}

fn publish_with_validation(
    project: &Path,
    provider: &str,
    draft: &FilmDraft,
    saved: &Record,
    validate: impl FnOnce(&Path, &Record, &Value, &mut dyn FnMut() -> Result<()>) -> Result<Value>,
) -> Result<Value> {
    let mut record =
        Record::read(project)?.context("Missing writer request for this composition.")?;
    binding::verify(project, &mut record)?;
    verify_journal(&record, draft, saved)?;
    if provider != record.provider {
        return archive_conflict(project, record.run, "provider changed");
    }
    let bytes = document(draft, &record)?;
    let hash = hex::encode(Sha256::digest(&bytes));
    let publication = binding::verified_publication(project, &record, &hash)?;
    if let Some(reason) = record.input_conflict(project)? {
        return archive_conflict(project, record.run, reason);
    }
    let validation = match publication {
        Some(saved) => saved,
        None => {
            let stop = binding::stop_file(project, record.run)?;
            if record.status == "failed" {
                // Explicit recovery after an unconfirmed validator exit. A Stop
                // from that failed attempt cannot confirm termination on retry.
                retire_stop(&stop)?;
                record.status = "running".into();
                record.save(project)?;
            }
            if stop.try_exists()? {
                return finish_cancellation(project, &mut record);
            }
            let result = validate(project, &record, &draft.script, &mut || {
                ensure!(!stop.try_exists()?, "The selected writer was stopped.");
                Ok(())
            });
            if let Err(error) = &result {
                if error.is::<session::UnconfirmedExit>() {
                    record.status = "failed".into();
                    record.save(project)?;
                    retire_stop(&stop)?;
                } else if stop.try_exists()? {
                    return finish_cancellation(project, &mut record);
                }
            }
            let result = result?;
            let receipt = binding::Publication {
                draft_revision: result["draft_revision"]
                    .as_str()
                    .context("Missing validated draft revision.")?
                    .into(),
                scene_count: result["scene_count"]
                    .as_u64()
                    .context("Missing validated draft scene count.")?,
            };
            if !binding::begin_publication(project, &record, &hash, &receipt)? {
                return finish_cancellation(project, &mut record);
            }
            receipt
        }
    };

    let root = disk::ProjectDir::root(project, false)?;
    let directory = root.sub(Path::new("handoffs"), true)?.for_publish()?;
    let name = handoff_name(&record);
    let path = directory.path().join(&name);
    match existing_bounded(&path, 2 * 1024 * 1024)? {
        Some(old) => ensure!(
            old.as_bytes() == bytes,
            "The staged composition was changed."
        ),
        None => replace(&path, &bytes)?,
    }
    drop(directory);
    drop(root);
    let report = json!({"ok":true,"stage":"script","status":"draft_ready","done":1,"total":1,
        "draft_file":format!("handoffs/{name}"),"draft_sha256":hash,"draft_revision":validation.draft_revision,
        "provider":provider,"session_id":record.session_id,"model":saved.model,"effort":saved.effort,
        "tokens":draft.tokens,"attempts":draft.attempts,"request_id":record.run.to_string(),"scenes":validation.scene_count});
    record.status = "done".into();
    record.model = saved.model.clone();
    record.effort = saved.effort.clone();
    record.result = Some(report.clone());
    binding::mark_completed(project, record.run)?;
    record.save(project)?;
    fs::remove_file(project.join(FILM_PENDING))?;
    Ok(report)
}

pub(super) fn completed(project: &Path, record: &Record) -> Result<Value> {
    record.verify_inputs(project)?;
    let report = record
        .result
        .as_ref()
        .context("Missing composition receipt.")?;
    let name = handoff_name(record);
    ensure!(
        report["draft_file"] == format!("handoffs/{name}")
            && report["status"] == "draft_ready"
            && report["session_id"] == json!(record.session_id)
            && report["provider"] == record.provider
            && binding::completed(project, record)?,
        "The writer's completion receipt changed."
    );
    let directory = disk::ProjectDir::root(project, false)?.sub(Path::new("handoffs"), false)?;
    let raw = read_bounded(&directory.path().join(name), 2 * 1024 * 1024)?;
    let hash = hex::encode(Sha256::digest(raw.as_bytes()));
    if let Some(receipt) = binding::verified_publication(project, record, &hash)? {
        ensure!(
            report["draft_revision"] == receipt.draft_revision
                && report["scenes"] == receipt.scene_count,
            "The writer's validation receipt changed."
        );
    }
    ensure!(
        report["draft_sha256"] == hash,
        "The staged composition differs from its receipt."
    );
    Ok(report.clone())
}
