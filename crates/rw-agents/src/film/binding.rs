//! A portable film record cannot grant access to attachments or a native thread.
use super::*;
use crate::attachments::Attachment;

#[derive(Serialize, Deserialize, PartialEq)]
struct Selection {
    run: u128,
    provider: String,
    sha256: String,
    #[serde(default)]
    options: Option<SessionOptions>,
    session_id: Option<String>,
    #[serde(default)]
    inputs: Option<String>,
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    completed: Option<bool>,
    #[serde(default)]
    composed: bool,
    #[serde(default)]
    candidate: Option<String>,
    #[serde(default)]
    publication: Option<Publication>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    switch_chain: Option<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
pub(super) struct Publication {
    pub draft_revision: String,
    pub scene_count: u64,
}

pub(super) fn path(project: &Path) -> Result<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA unavailable")?)
        .join("Reelwright")
        .join("script-run-bindings");
    fs::create_dir_all(&base)?;
    use std::os::windows::ffi::OsStrExt;
    let mut hash = Sha256::new();
    for unit in project.canonicalize()?.as_os_str().encode_wide() {
        hash.update(unit.to_le_bytes());
    }
    Ok(base.join(hex::encode(hash.finalize())))
}

fn inputs(record: &Record) -> Result<String> {
    let bytes = match &record.composition {
        Some(composition) => {
            serde_json::to_vec(&(&record.brief, &record.base_script, composition))?
        }
        None => serde_json::to_vec(&(&record.brief, &record.base_script))?,
    };
    if let Some(budget) = record.script_timeout_seconds {
        return Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            bytes, budget,
        ))?)));
    }
    Ok(hex::encode(Sha256::digest(bytes)))
}
fn digest(files: &[Attachment]) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(files)?)))
}

pub(super) fn save(project: &Path, record: &Record) -> Result<()> {
    write_selection(project, record, false, None)
}

fn write_selection(
    project: &Path,
    record: &Record,
    cancelled: bool,
    switch_chain: Option<String>,
) -> Result<()> {
    let grant = Selection {
        run: record.run,
        provider: record.provider.clone(),
        sha256: digest(&record.attachments)?,
        options: Some(record.options.clone()),
        session_id: record.session_id.clone(),
        inputs: Some(inputs(record)?),
        cancelled,
        completed: Some(record.status == "done" && record.result.is_some()),
        composed: record.composition.is_some(),
        candidate: None,
        publication: None,
        switch_chain,
    };
    replace(&path(project)?, &serde_json::to_vec(&grant)?)
}

fn read_selection(project: &Path) -> Result<Option<Selection>> {
    existing(&path(project)?)?
        .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
        .transpose()
}

fn current(project: &Path) -> Result<Selection> {
    read_selection(project)?
        .context("missing local script selection; start a new stage and reselect the files")
}

/// A new native thread updates the current request's grant in place, preserving
/// its host-issued switch ancestry across session start and resume.
pub(super) fn bind_session(project: &Path, record: &Record, id: &str) -> Result<()> {
    let mut grant = current(project)?;
    ensure!(
        grant.run == record.run && grant.provider == record.provider && !grant.cancelled,
        "the selected writer request changed before session start"
    );
    if let Some(prior) = &grant.session_id {
        ensure!(prior == id, "provider resumed a different session");
        return Ok(());
    }
    grant.session_id = Some(id.to_owned());
    replace(&path(project)?, &serde_json::to_vec(&grant)?)
}

pub(super) fn stop_file(project: &Path, run: u128) -> Result<PathBuf> {
    Ok(path(project)?.with_extension(format!("{run}.stop")))
}

// Older hosts published the handoff just before marking their grant complete.
// If such a host crashed there, its matching artifact is already observable.
pub(super) fn previously_published(project: &Path, run: u128) -> Result<bool> {
    let grant = current(project)?;
    Ok(grant.run == run && visible_legacy_handoff(project, &grant)?)
}

fn visible_legacy_handoff(project: &Path, grant: &Selection) -> Result<bool> {
    if !grant.composed || grant.publication.is_some() {
        return Ok(false);
    }
    let Some(hash) = &grant.candidate else {
        return Ok(false);
    };
    let root = disk::ProjectDir::root(project, false)?;
    let directory = match root.sub(Path::new("handoffs"), false) {
        Ok(directory) => directory,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let path = directory.path().join(format!("draft-{}.json", grant.run));
    Ok(existing_bounded(&path, 2 * 1024 * 1024)?
        .is_some_and(|bytes| hex::encode(Sha256::digest(bytes.as_bytes())) == *hash))
}

// The stage lock is held throughout the provider turn, so Stop needs an
// independent lock for the short decision between cancellation and commit.
// The candidate and the winning commit live in the verified host selection.
fn publication_lock(project: &Path) -> Result<File> {
    let path = path(project)?.with_extension("publication.lock");
    let lock = disk::project_regular(&path, true, false, true)?;
    lock.lock()?;
    Ok(lock)
}

/// False means Stop won before the point of publication. A commit wins durably
/// before writing any portable handoff, including on a retry after a crash.
pub(super) fn begin_publication(
    project: &Path,
    record: &Record,
    hash: &str,
    receipt: &Publication,
) -> Result<bool> {
    let _lock = publication_lock(project)?;
    let mut grant = current(project)?;
    ensure!(
        grant.run == record.run
            && grant.provider == record.provider
            && grant.composed
            && grant.candidate.as_deref() == Some(hash),
        "The selected writer candidate changed."
    );
    if let Some(saved) = grant.publication {
        ensure!(
            saved == *receipt,
            "A different validation result is already being published."
        );
        return Ok(true);
    }
    if grant.cancelled || stop_file(project, record.run)?.try_exists()? {
        return Ok(false);
    }
    grant.publication = Some(receipt.clone());
    replace(&path(project)?, &serde_json::to_vec(&grant)?)?;
    Ok(true)
}

pub(super) fn request_stop(project: &Path, record: &Record) -> Result<()> {
    let _lock = publication_lock(project)?;
    let grant = current(project)?;
    ensure!(
        grant.run == record.run
            && grant.provider == record.provider
            && grant.publication.is_none()
            && !visible_legacy_handoff(project, &grant)?
            && grant.completed != Some(true),
        "This writer request is no longer active."
    );
    let path = stop_file(project, record.run)?;
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => {
            file.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e).context("request cancellation of the selected writer"),
    }
}

pub(super) fn is_cancelled(project: &Path, run: u128) -> Result<bool> {
    let grant = current(project)?;
    Ok(grant.run == run && grant.cancelled)
}

pub(super) fn can_resume(project: &Path, record: &Record) -> Result<bool> {
    let Some(grant) = read_selection(project)? else {
        return Ok(false);
    };
    Ok(grant.run == record.run && grant.provider == record.provider
        && !grant.cancelled && grant.completed != Some(true) && grant.publication.is_none()
        && pending_switch(project)?.is_none()
        && !stop_file(project, record.run)?.try_exists()?)
}

pub(super) fn seal_candidate(project: &Path, record: &Record, hash: &str) -> Result<()> {
    let mut grant = current(project)?;
    ensure!(
        grant.run == record.run
            && grant.composed
            && !grant.cancelled
            && grant.inputs.as_ref() == Some(&inputs(record)?),
        "Writer request changed while validating its draft."
    );
    grant.candidate = Some(hash.into());
    replace(&path(project)?, &serde_json::to_vec(&grant)?)
}

pub(super) fn verified_publication(
    project: &Path,
    record: &Record,
    hash: &str,
) -> Result<Option<Publication>> {
    let grant = current(project)?;
    ensure!(
        grant.run == record.run
            && grant.composed
            && !grant.cancelled
            && grant.candidate.as_deref() == Some(hash),
        "The draft differs from the locally recorded writer candidate."
    );
    Ok(grant.publication)
}

pub(super) fn verify_legacy_publication(project: &Path) -> Result<()> {
    if let Some(grant) = read_selection(project)? {
        ensure!(
            !grant.composed,
            "The composed writer can only return a draft for review."
        );
    }
    Ok(())
}

// Set the completion bit on the locally verified grant; no portable options
// or thread IDs are copied back into it during publication.
pub(super) fn mark_completed(project: &Path, run: u128) -> Result<()> {
    let mut grant = current(project)?;
    ensure!(
        grant.run == run && !grant.cancelled,
        "writer request no longer owns this completion"
    );
    grant.completed = Some(true);
    replace(&path(project)?, &serde_json::to_vec(&grant)?)
}
pub(super) fn completed(project: &Path, record: &Record) -> Result<bool> {
    let grant = current(project)?;
    Ok(grant.completed.unwrap_or_else(|| {
        record.result.as_ref().is_some_and(|r| {
            r["status"] == "done"
                && r["provider"] == record.provider
                && r["script_sha256"].as_str().is_some_and(|s| s.len() == 64)
        })
    }))
}

pub(super) fn verify(project: &Path, record: &mut Record) -> Result<()> {
    verify_grant(project, record, false)
}

pub(super) fn cancel(project: &Path, record: &mut Record) -> Result<()> {
    let _lock = publication_lock(project)?;
    let grant = current(project)?;
    ensure!(
        grant.publication.is_none()
            && !completed(project, record)?
            && !visible_legacy_handoff(project, &grant)?,
        "Writer publication has already started."
    );
    verify_grant(project, record, true)?;
    write_selection(project, record, true, None)
}

fn verify_grant(project: &Path, record: &mut Record, allow_cancelled: bool) -> Result<()> {
    let mut grant = current(project)?;
    ensure!(
        grant.run == record.run
            && grant.provider == record.provider
            && record.stage == "script"
            && grant.sha256 == digest(&record.attachments)?,
        "the recorded run or attachment selection differs from local consent"
    );
    ensure!(
        !grant.cancelled || allow_cancelled,
        "the locally bound writer request is already closed"
    );
    let current_inputs = inputs(record)?;
    ensure!(
        grant.composed == record.composition.is_some()
            && (grant.inputs.is_some() || record.script_timeout_seconds.is_none())
            && grant
                .inputs
                .as_ref()
                .is_none_or(|saved| saved == &current_inputs),
        "the recorded script inputs differ from the local request"
    );
    ensure!(
        record.session_id.is_none() || record.session_id == grant.session_id,
        "the recorded provider session differs from the local run"
    );
    ensure!(
        grant
            .options
            .as_ref()
            .is_none_or(|prior| prior == &record.options),
        "the recorded writer settings differ from local consent"
    );
    // A crash can occur after we save the native thread locally and before
    // the corresponding project checkpoint reaches disk.
    record.session_id = grant.session_id.clone();
    // Existing S3 runs already bound the attachment grant and native session.
    // Freeze their recorded picker settings on the first verified retry.
    if !grant.cancelled && (grant.options.is_none() || grant.inputs.is_none()) {
        grant.options = Some(record.options.clone());
        grant.inputs = Some(current_inputs);
        replace(&path(project)?, &serde_json::to_vec(&grant)?)?;
    }
    Ok(())
}

/// A switch spans two durable files. Record only the IDs, provider names and
/// input digest locally before replacing the consent and portable checkpoints.
#[derive(Serialize, Deserialize)]
struct Switch {
    from: u128,
    from_provider: String,
    to: u128,
    to_provider: String,
    inputs: String,
}

#[derive(Serialize, Deserialize)]
struct SwitchOrigin {
    run: u128,
    provider: String,
    chain: String,
}

pub(super) fn switched_from(
    project: &Path,
    record: &Record,
    from: u128,
    from_provider: &str,
) -> Result<bool> {
    let Some(grant) = read_selection(project)? else {
        return Ok(false);
    };
    let Some(chain) = grant.switch_chain else {
        return Ok(false);
    };
    if grant.run != record.run || grant.provider != record.provider || grant.cancelled {
        return Ok(false);
    }
    let origin = path(project)?.with_extension(format!("{from}.switch-origin"));
    let Some(raw) = existing(&origin)? else {
        return Ok(false);
    };
    let origin: SwitchOrigin = serde_json::from_str(&raw)?;
    Ok(origin.run == from && origin.provider == from_provider && origin.chain == chain)
}

fn pending_switch(project: &Path) -> Result<Option<Switch>> {
    if !project.join(questions::RECORD).try_exists()? {
        return Ok(None);
    }
    let file = path(project)?.with_extension("switch");
    existing(&file)?
        .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
        .transpose()
}
pub(super) fn switching_to(project: &Path) -> Result<Option<String>> {
    Ok(pending_switch(project)?.map(|s| s.to_provider))
}
pub(super) fn switch(project: &Path, prior: &mut Record, provider: &str) -> Result<Record> {
    verify(project, prior)?;
    ensure!(
        !completed(project, prior)?,
        "writer request has already completed"
    );
    prior.verify_inputs(project)?;
    let to = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos()
        .max(
            prior
                .run
                .checked_add(1)
                .context("writer request ID overflow")?,
        );
    let change = Switch {
        from: prior.run,
        from_provider: prior.provider.clone(),
        to,
        to_provider: provider.to_owned(),
        inputs: inputs(prior)?,
    };
    replace(
        &path(project)?.with_extension("switch"),
        &serde_json::to_vec(&change)?,
    )?;
    recover_switch(project)?.context("missing local provider switch")
}
pub(super) fn recover_switch(project: &Path) -> Result<Option<Record>> {
    let Some(change) = pending_switch(project)? else {
        return Ok(None);
    };
    let grant: Selection = serde_json::from_str(&read_file(&path(project)?)?)?;
    ensure!(
        !grant.cancelled
            && grant.completed != Some(true)
            && ((grant.run == change.from && grant.provider == change.from_provider)
                || (grant.run == change.to && grant.provider == change.to_provider)),
        "provider switch conflicts with local consent"
    );
    let existing = Record::read(project)?.context("provider switch missing its project request")?;
    ensure!(
        (existing.run == change.from && existing.provider == change.from_provider)
            || (existing.run == change.to && existing.provider == change.to_provider),
        "provider switch conflicts with the current request"
    );
    ensure!(
        inputs(&existing)? == change.inputs,
        "provider switch conflicts with the saved request inputs"
    );
    // Each actual switch records its source in the chain before installing
    // the destination grant. A surviving intent also proves its direct edge
    // when recovering an older grant that predates switch ancestry.
    let chain = match grant.switch_chain {
        Some(chain) => chain,
        None => hex::encode(Sha256::digest(serde_json::to_vec(&change)?)),
    };
    let origin = SwitchOrigin {
        run: change.from,
        provider: change.from_provider,
        chain: chain.clone(),
    };
    let origin_path = path(project)?.with_extension(format!("{}.switch-origin", origin.run));
    replace(&origin_path, &serde_json::to_vec(&origin)?)?;
    let next = Record {
        provider_limit: None,
        run: change.to,
        provider: change.to_provider,
        stage: "script".into(),
        status: "running".into(),
        session_id: None,
        brief: existing.brief,
        base_script: existing.base_script,
        composition: existing.composition,
        script_timeout_seconds: existing.script_timeout_seconds,
        options: SessionOptions::default(),
        model: None,
        effort: None,
        attachments: Vec::new(),
        questions: Vec::new(),
        result: None,
    };
    // The new record preserves the selected brief and script revision. A later
    // disk edit will be reported by check_inputs before any new provider turn.
    write_selection(project, &next, false, Some(chain))?;
    next.save(project)?;
    fs::remove_file(path(project)?.with_extension("switch"))?;
    Ok(Some(next))
}
