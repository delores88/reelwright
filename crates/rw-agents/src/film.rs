//! The script shared by the writer, narrator, editor and motion engine.
use super::*;
use sha2::{Digest, Sha256};
mod binding;
mod composition;
mod format;
pub mod post;
mod pronunciation;
mod pronunciation_request;
use composition::Composition;
pub use format::{composition_schema, validate_envelope_shape, writer_schema};
pub(crate) use pronunciation::check_candidates;
pub use pronunciation::{
    PronunciationCandidates, PronunciationFailure, PronunciationResult, PronunciationStarted,
    pronunciation, pronunciation_with_start,
};
use std::num::NonZeroU32;
use std::{collections::HashSet, ffi::OsString, path::PathBuf, time::SystemTime};
pub const SCRIPT_TIMEOUT_SECONDS: u32 = 900;

pub(crate) fn one_sentence(line: &str) -> bool {
    let mut words = line.split_whitespace().peekable();
    let mut has_letter = false;
    while let Some(word) = words.next() {
        has_letter |= word.chars().any(char::is_alphabetic);
        let text = word.trim_end_matches(['"', '”', '’', '\'', ')', ']']);
        if words.peek().is_none() {
            return has_letter && text.ends_with(['.', '?', '!']);
        }
        if text.ends_with(['?', '!']) {
            return false;
        }
        if let Some(stem) = text.strip_suffix('.') {
            // Honor titles, initials and ordinary abbreviations inside a sentence.
            let abbreviation = stem.contains('.')
                || stem.chars().count() == 1
                || matches!(
                    stem.to_ascii_lowercase().as_str(),
                    "mr" | "mrs"
                        | "ms"
                        | "dr"
                        | "st"
                        | "no"
                        | "etc"
                        | "vs"
                        | "approx"
                        | "inc"
                        | "ltd"
                        | "jan"
                        | "feb"
                        | "mar"
                        | "apr"
                        | "jun"
                        | "jul"
                        | "aug"
                        | "sep"
                        | "sept"
                        | "oct"
                        | "nov"
                        | "dec"
                );
            if !abbreviation {
                return false;
            }
        }
    }
    false
}

pub fn validate(value: &Value) -> Result<()> {
    ensure!(
        serde_json::to_vec_pretty(value)?.len() as u64 <= FILE_LIMIT,
        "script exceeds project file size limit"
    );
    let body = value.as_object().context("script must be an object")?;
    ensure!(
        body.keys()
            .all(|k| matches!(k.as_str(), "title" | "scenes")),
        "unknown script field"
    );
    ensure!(
        value["title"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "script.title is required"
    );
    let scenes = value["scenes"]
        .as_array()
        .filter(|s| !s.is_empty())
        .context("script.scenes must contain at least one scene")?;
    let mut used = HashSet::new();
    for (index, scene) in scenes.iter().enumerate() {
        let fields = scene
            .as_object()
            .with_context(|| format!("scene {} must be an object", index + 1))?;
        ensure!(
            fields.keys().all(|k| matches!(
                k.as_str(),
                "id" | "template" | "params" | "narration" | "sentence_ids" | "element_ids"
            )),
            "unknown scene field at scene {}",
            index + 1
        );
        let id = scene["id"].as_str().context("scene id required")?;
        let upper = id.to_ascii_uppercase();
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                && !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !upper
                    .strip_prefix("COM")
                    .or_else(|| upper.strip_prefix("LPT"))
                    .is_some_and(|s| s.len() == 1 && s.bytes().all(|c| c.is_ascii_digit())),
            "invalid scene file identifier {id:?}"
        );
        ensure!(used.insert(upper), "duplicate scene id {id}");
        let template = scene["template"]
            .as_str()
            .and_then(templates::get)
            .with_context(|| format!("scene {id} must use one of {:?}", templates::names()))?;
        let errors = templates::validate(template, &scene["params"]);
        ensure!(errors.is_empty(), "scene {id}: {}", errors.join(", "));
        let sentences = scene["narration"]
            .as_array()
            .filter(|a| !a.is_empty())
            .with_context(|| format!("scene {id} requires narration"))?;
        for (n, line) in sentences.iter().enumerate() {
            let s = line
                .as_str()
                .context("narration must contain strings")?
                .trim();
            ensure!(
                one_sentence(s) && !s.chars().any(|c| c.is_control() || c.is_numeric()),
                "scene {id}, narration {}: write a whole sentence with final punctuation and spell out numbers",
                n + 1
            );
        }
        if let Some(ids) = scene.get("sentence_ids") {
            let ids = ids.as_array().context("sentence_ids must be an array")?;
            let mut unique = HashSet::new();
            ensure!(
                ids.len() == sentences.len()
                    && ids.iter().all(|id| id
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && unique.insert(s))),
                "sentence_ids must uniquely identify each sentence"
            );
        }
        if let Some(ids) = scene.get("element_ids") {
            let ids = ids.as_object().context("element_ids must be an object")?;
            let mut unique = HashSet::new();
            ensure!(
                ids.values().all(|id| id
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && unique.insert(s))),
                "element_ids must contain unique identifiers"
            );
        }
    }
    Ok(())
}

pub fn provider_executable(name: &str) -> Result<PathBuf> {
    let var = match name {
        "claude" => "RW_CLAUDE_EXE",
        "codex" => "RW_CODEX_EXE",
        _ => anyhow::bail!("unknown script provider"),
    };
    if let Some(p) = std::env::var_os(var) {
        let p = PathBuf::from(p);
        ensure!(
            p.is_absolute() && p.is_file(),
            "{var} must name an installed executable by absolute path"
        );
        return Ok(p);
    }
    let filename = format!("{name}.exe");
    if let Some(candidates) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&candidates).filter(|p| p.is_absolute()) {
            let p = directory.join(&filename);
            if p.is_file() {
                return Ok(p);
            }
            if name == "codex" && directory.join("codex.cmd").is_file() {
                let (platform, target) = match std::env::consts::ARCH {
                    "x86_64" => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
                    "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
                    _ => continue,
                };
                let p = directory.join("node_modules/@openai/codex/node_modules/@openai")
                    .join(platform).join("vendor").join(target).join("bin/codex.exe");
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }
    // Claude Desktop's side-by-side native installations are not added to PATH.
    if name == "claude" {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let installations = PathBuf::from(base).join("Claude-Data");
            let children = |dir: &Path| {
                fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.path())
                    .collect::<Vec<_>>()
            };
            let mut candidates = Vec::new();
            for package in children(&installations) {
                if !package.file_name().is_some_and(|s| {
                    s.to_string_lossy()
                        .to_lowercase()
                        .starts_with("anthropicpbc.claude_")
                }) {
                    continue;
                }
                for version in children(&package.join("claude-code")) {
                    let Some(numbers) =
                        version.file_name().and_then(|s| s.to_str()).and_then(|s| {
                            s.split('.')
                                .map(str::parse::<u32>)
                                .collect::<std::result::Result<Vec<_>, _>>()
                                .ok()
                        })
                    else {
                        continue;
                    };
                    for build in children(&version) {
                        let exe = build.join(&filename);
                        if let Ok(meta) = exe.metadata() {
                            if meta.is_file() {
                                candidates.push((numbers.clone(), meta.modified().ok(), exe));
                            }
                        }
                    }
                }
            }
            if let Some((_, _, p)) = candidates.into_iter().max() {
                return Ok(p);
            }
        }
    }
    anyhow::bail!("installed {filename} not found; set {var} to its path")
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ScriptRevision {
    Missing,
    Sha256(String),
}

impl ScriptRevision {
    fn of(raw: Option<&str>) -> Self {
        match raw {
            Some(text) => Self::Sha256(format!("{:x}", Sha256::digest(text.as_bytes()))),
            None => Self::Missing,
        }
    }
}

const FILM_PENDING: &str = ".rw-film-script.pending.json";
mod cli;
mod questions;
pub use cli::{answer_cli, cli, models_cli, pronunciation_cli, request_cli};
use questions::{Handler, Record};
pub use questions::{Question, SessionOptions, StageEvent};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilmDraft {
    run: u128,
    provider: String,
    script: Value,
    attempts: u8,
    tokens: Option<u64>,
    brief: String,
    // Older journals have no way to establish which project revision they were based on.
    #[serde(default)]
    base_script: Option<ScriptRevision>,
    // S9 pending drafts are recovered before starting another paid session.
    #[serde(default)]
    record: Option<Record>,
}

fn publish(project: &Path, provider: &str, draft: &FilmDraft) -> Result<Value> {
    ensure!(
        matches!(draft.provider.as_str(), "claude" | "codex"),
        "invalid handoff provider"
    );
    if let Some(record) = draft.record.as_ref().filter(|r| r.composition.is_some()) {
        return composition::publish(project, provider, draft, record);
    }
    binding::verify_legacy_publication(project)?;
    validate(&draft.script)?;
    let script_path = project.join("script.json");
    let proposed = serde_json::to_vec_pretty(&draft.script)?;
    let current = existing(&script_path)?;
    let already_published = current.as_deref().map(str::as_bytes) == Some(&proposed);
    let pending = project.join(FILM_PENDING);
    let conflict = if draft.provider != provider {
        Some("provider changed")
    } else if draft.brief != read_file(&project.join("brief.md"))? {
        Some("brief changed")
    } else if let Some(base) = &draft.base_script {
        (!already_published && *base != ScriptRevision::of(current.as_deref()))
            .then_some("starting script changed")
    } else {
        Some("starting script revision unavailable")
    };
    if let Some(reason) = conflict {
        return archive_conflict(project, draft.run, reason);
    }
    let handoffs = project.join("handoffs");
    match fs::create_dir(&handoffs) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        other => other?,
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(0x02000000 | 0x00200000)
        .share_mode(3)
        .open(&handoffs)?;
    let meta = dir.metadata()?;
    ensure!(
        meta.is_dir() && crate::cloud::accepted(&dir, &meta, false)?,
        "handoffs must be a real project directory"
    );
    let scenes = draft.script["scenes"].as_array().unwrap();
    let decisions:Vec<_>=scenes.iter().map(|s|json!({"scene":s["id"],"template":s["template"],"sentences":s["narration"].as_array().unwrap().len()})).collect();
    let name = format!("script-{}-{}.json", draft.run, draft.provider);
    let handoff = format!("handoffs/{name}");
    let r = draft.record.as_ref();
    let mut files = vec![String::from("brief.md")];
    if let Some(record) = r {
        files.extend(record.attachments.iter().map(|a| a.path.clone()));
    }
    let note = json!({"stage":"script","provider":draft.provider,"produced":draft.script["title"],"decisions":decisions,
        "assumptions":["Motion uses the selected template parameters. Narration supplies each scene's timing."],
        "open_issues":["Voice timing and picture have yet to be checked for this draft."],"files_read":files,
        "files_written":["script.json",handoff],"attempts":draft.attempts,"tokens":draft.tokens,
        "session_id":r.and_then(|s|s.session_id.as_ref()),"options":r.map(|s|&s.options),
        "model":r.and_then(|s|s.model.as_ref()),"effort":r.and_then(|s|s.effort.as_ref()),
        "attachments":r.map(|s|&s.attachments),"questions":r.map(|s|&s.questions)});
    replace(&handoffs.join(&name), &serde_json::to_vec_pretty(&note)?)?;
    if !already_published {
        replace(&script_path, &proposed)?;
    }
    let report = json!({"ok":true,"stage":"script","status":"done","done":1,"total":1,"provider":draft.provider,
        "tokens":draft.tokens,"attempts":draft.attempts,"scenes":scenes.len(),"handoff":handoff,"request_id":draft.run.to_string(),
        "model":note["model"],"effort":note["effort"],"session_id":note["session_id"],"script_sha256":format!("{:x}",Sha256::digest(&proposed))});
    if let Some(mut record) = Record::read(project)? {
        if record.run == draft.run {
            record.status = "done".into();
            record.result = Some(report.clone());
            if let Some(r) = r {
                binding::mark_completed(project, r.run)?;
                record.model = r.model.clone();
                record.effort = r.effort.clone();
            }
            record.save(project)?;
        }
    }
    fs::remove_file(pending)?;
    Ok(report)
}

fn archive_conflict(project: &Path, run: u128, reason: &str) -> Result<Value> {
    let pending = project.join(FILM_PENDING);
    let mut archive = tempfile::Builder::new()
        .prefix(".rw-film-script.conflict-")
        .suffix(".json")
        .tempfile_in(project)?;
    archive.write_all(read_bounded(&pending, 64 * FILE_LIMIT)?.as_bytes())?;
    archive.as_file().sync_all()?;
    let (_, saved) = archive.keep()?;
    if let Some(mut record) = Record::read(project)? {
        if record.run == run {
            record.status = "conflict".into();
            record.save(project)?;
        }
    }
    fs::remove_file(pending)?;
    anyhow::bail!("draft conflict: {reason}; preserved {}", saved.display())
}

fn existing_script(project: &Path) -> Result<Option<String>> {
    existing_bounded(&project.join("script.json"), 2 * 1024 * 1024)
}

fn stage_lock(project: &Path) -> Result<File> {
    open_stage_lock(project, true)
}

fn open_stage_lock(project: &Path, create: bool) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .share_mode(3)
        .custom_flags(0x00200000)
        .open(project.join(".rw-stage.lock"))?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_file() && crate::cloud::accepted(&f, &meta, true)?,
        "stage lock must be a regular file"
    );
    Ok(f)
}
pub fn lock_stage(project: &Path) -> Result<File> {
    let lock = stage_lock(project)?;
    lock.try_lock().context("script stage already running")?;
    Ok(lock)
}

pub fn lock_resume_stage(project: &Path) -> Result<File> {
    let lock = open_stage_lock(project, false).map_err(|e| {
        if e.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
        {
            StaleWriterRequest.into()
        } else {
            e
        }
    })?;
    lock.try_lock().context("script stage already running")?;
    Ok(lock)
}
pub fn script_stage(project: &Path, provider: &str) -> Result<Value> {
    stage_with_options(project, provider, SessionOptions::default(), &[])
}
pub fn stage_with_options(
    project: &Path,
    provider: &str,
    options: SessionOptions,
    paths: &[PathBuf],
) -> Result<Value> {
    stage_request(
        project,
        provider,
        |old| {
            if options == SessionOptions::default() {
                old.clone()
            } else {
                options.clone()
            }
        },
        paths,
        None,
        None,
        None,
    )
}

/// The coordinator uses this while holding the script stage lock. The delegated
/// writer checks ownership and provider again after it acquires that lock.
pub fn retry_provider(project: &Path) -> Result<Option<String>> {
    let pending = project.join(FILM_PENDING);
    if pending.try_exists()? {
        let draft: FilmDraft = serde_json::from_str(&read_bounded(&pending, 64 * FILE_LIMIT)?)?;
        return Ok(Some(draft.provider));
    }
    let Some(record) = Record::read(project)? else {
        return Ok(None);
    };
    if let Some(next) = binding::switching_to(project)? {
        return Ok(Some(next));
    }
    let active = matches!(
        record.status.as_str(),
        "awaiting_user" | "running" | "needs_sign_in" | "provider_limit"
    );
    let answered = record.status == "done"
        && (!record.questions.is_empty() || record.composition.is_some())
        && record.brief == read_file(&project.join("brief.md"))?;
    Ok((active || answered || record.retryable_failure(project)?).then_some(record.provider))
}

#[derive(Debug)]
pub struct StaleWriterRequest;

impl std::fmt::Display for StaleWriterRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This writer request is no longer waiting for a retry. Refresh the film.")
    }
}
impl std::error::Error for StaleWriterRequest {}

#[derive(Debug)]
pub struct StaleWriterHandoff;

impl std::fmt::Display for StaleWriterHandoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The finished writer request or its inputs changed. Review the film before starting another request.")
    }
}
impl std::error::Error for StaleWriterHandoff {}

#[derive(Debug)]
pub struct UnreadableWriterHandoff;

impl std::fmt::Display for UnreadableWriterHandoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The completed writer handoff could not be read. Restore file access and retry the same review.")
    }
}
impl std::error::Error for UnreadableWriterHandoff {}

/// Failing to read a file cannot establish that its previously approved contents changed.
pub fn handoff_check_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() != std::io::ErrorKind::InvalidData) {
        error.context(UnreadableWriterHandoff)
    } else {
        error.context(StaleWriterHandoff)
    }
}

/// A detached answer already finished its provider turn. Read only its exact
/// published result under the stage lock. This path never dispatches a writer.
pub fn completed_handoff(
    project: &Path, id: &str, provider: Option<&str>, library: Option<&Path>,
) -> Result<Value> {
    let mut record = Record::read(project)?.ok_or(StaleWriterHandoff)?;
    ensure!(record.stage == "script" && record.status == "done"
        && record.run.to_string() == id && provider.is_none_or(|p| p == record.provider)
        && binding::switching_to(project)?.is_none(), StaleWriterHandoff);
    binding::verify(project, &mut record).context(StaleWriterHandoff)?;
    ensure!(binding::completed(project, &record)?, StaleWriterHandoff);
    let report = record.result.as_ref().ok_or(StaleWriterHandoff)?;
    ensure!(report["request_id"] == id && report["provider"] == record.provider, StaleWriterHandoff);
    if let Some(composition) = &record.composition {
        if let Some(library) = library {
            ensure!(composition.library.as_ref().map(|l| &l.path) == Some(&library.canonicalize()?),
                StaleWriterHandoff);
        }
        return composition::completed(project, &record).context(StaleWriterHandoff);
    }
    // A legacy writer published script.json directly. Verify that publication
    // without marking its durable record conflicted if this continuation is stale.
    ensure!(record.published_script_matches(project, report)?, StaleWriterHandoff);
    Ok(report.clone())
}

/// The caller holds the script stage lock. Make checks before preparing its
/// project, and the writer checks again after taking over that lock.
pub fn check_resume_request(project: &Path, id: &str, provider: Option<&str>) -> Result<()> {
    paused_request(project, id, provider).map(drop)
}

fn paused_request(project: &Path, id: &str, provider: Option<&str>) -> Result<Record> {
    let record = Record::read(project)?.ok_or(StaleWriterRequest)?;
    ensure!(
        record.stage == "script" && record.run.to_string() == id
            && provider.is_none_or(|name| name == record.provider)
            && matches!(record.status.as_str(), "provider_limit" | "needs_sign_in")
            && !project.join(FILM_PENDING).try_exists()?
            && binding::can_resume(project, &record)?,
        StaleWriterRequest
    );
    Ok(record)
}

/// Make holds the reacquired writer lock while choosing the card to publish.
/// Stop or a standalone writer may have won that lock after the child exited.
pub fn reconcile_pause(project: &Path, report: Value) -> Result<Value> {
    let mut record = Record::read(project)?.ok_or(StaleWriterRequest)?;
    ensure!(
        record.stage == "script"
            && report["request_id"] == record.run.to_string()
            && report["provider"] == record.provider
            && binding::switching_to(project)?.is_none(),
        StaleWriterRequest
    );
    if let Some(stopped) = recover_record_cancellation(project, &mut record)? {
        return Ok(stopped);
    }
    match record.status.as_str() {
        "cancelled" if binding::is_cancelled(project, record.run)? => Ok(cancelled(&record)),
        "provider_limit" => writer_limit_receipt(&record),
        "awaiting_user" => {
            let mut current = record.waiting()?;
            current["ok"] = json!(true);
            Ok(current)
        }
        // The sign-in reason lives in the child's receipt.
        "needs_sign_in" if report["status"] == "needs_sign_in" => Ok(report),
        _ => Err(StaleWriterRequest.into()),
    }
}

/// Make holds the stage lock while consuming a switched writer's first draft.
/// Its coordinator receipt still names the paused request, even if the user
/// switched twice and came back to the original provider.
pub fn switched_first_draft(
    project: &Path,
    provider: &str,
    paused: &Value,
    base: &str,
    library: Option<&Path>,
) -> Result<Option<Value>> {
    let Some(previous) = paused["request_id"]
        .as_str()
        .and_then(|id| id.parse::<u128>().ok())
    else {
        return Ok(None);
    };
    let Some(previous_provider) = paused["provider"].as_str() else {
        return Ok(None);
    };
    let Some(mut record) = Record::read(project)? else {
        return Ok(None);
    };
    if !matches!(record.status.as_str(), "running" | "done")
        || record.provider != provider
        || record.run == previous
        || record.base_script != Some(ScriptRevision::Missing)
        || record.composition.is_none()
        || !binding::switched_from(project, &record, previous, previous_provider)?
    {
        return Ok(None);
    }
    let selected = Composition::new(base, library.map(Path::to_path_buf))?;
    if record.composition.as_ref() != Some(&selected) {
        return Ok(None);
    }
    let report = if record.status == "done" {
        let receipt = record.completed(project)?;
        ensure!(
            receipt["request_id"] == record.run.to_string(),
            "The completed writer receipt belongs to a different request."
        );
        Some(receipt)
    } else {
        None
    };
    // A crash can leave the journal on either side of the completed record write.
    let journal = project.join(FILM_PENDING);
    if let Some(raw) = existing_bounded(&journal, 64 * FILE_LIMIT)? {
        let draft: FilmDraft = serde_json::from_str(&raw)?;
        let saved = draft
            .record
            .as_ref()
            .context("Missing pending writer request.")?;
        composition::verify_journal(&record, &draft, saved)?;
        let Some(receipt) = &report else {
            return composition::recover_committed(project, &record, &draft, saved);
        };
        ensure!(
            receipt["draft_sha256"] == composition::candidate_hash(&draft, &record)?,
            "The remaining journal differs from the completed draft."
        );
        fs::remove_file(journal)?;
    }
    Ok(report)
}

fn stage_request(
    project: &Path,
    provider: &str,
    select: impl Fn(&SessionOptions) -> SessionOptions,
    paths: &[PathBuf],
    composition: Option<Composition>,
    budget: Option<NonZeroU32>,
    resume_request: Option<&str>,
) -> Result<Value> {
    ensure!(matches!(provider, "claude" | "codex"), "unknown provider");
    let project = project.canonicalize().context("open film project")?;
    let same_selection = |record: &Record| -> Result<bool> {
        Ok(record.accepts_budget(budget)
            && select(&record.options) == record.options
            && crate::attachments::same_selection(paths, &record.attachments)?)
    };
    if let Some(id) = resume_request {
        let _owner = lock_resume_stage(&project)?;
        let mut record = paused_request(&project, id, Some(provider))?;
        binding::verify(&project, &mut record)?;
        ensure!(
            record.composition == composition,
            "Resume the paused writer with its original film revision and library."
        );
        ensure!(
            same_selection(&record)?,
            "cannot replace settings or attachments of an active stage"
        );
        record.verify_inputs(&project)?;
        return execute(&project, record);
    }
    let _owner = lock_stage(&project)?;
    binding::recover_switch(&project)?;
    if let Some(receipt) = recover_cancellation(&project)? {
        return Ok(receipt);
    }
    let pending = project.join(FILM_PENDING);
    if pending.try_exists()? {
        let mut draft: FilmDraft = serde_json::from_str(&read_bounded(&pending, 64 * FILE_LIMIT)?)?;
        let current = Record::read(&project)?;
        // A portable journal cannot change a composed request into a legacy
        // one, which would let it publish directly to script.json.
        if let Some(record) = &current {
            ensure!(
                draft.record.as_ref().and_then(|r| r.composition.as_ref())
                    == record.composition.as_ref(),
                "Pending draft does not match the writer request."
            );
        }
        if let Some(record) = &mut draft.record {
            binding::verify(&project, record)?;
            if record.composition != composition {
                if record.composition.is_some() && composition.is_some() {
                    return archive_conflict(
                        &project,
                        draft.run,
                        "reviewed composition inputs changed",
                    );
                }
                anyhow::bail!("Resume this writer request in its original mode.");
            }
            ensure!(
                same_selection(record)?,
                "cannot replace settings or attachments of a pending draft"
            );
        } else {
            ensure!(
                composition.is_none()
                    && budget.is_none()
                    && paths.is_empty()
                    && select(&SessionOptions::default()) == SessionOptions::default(),
                "cannot replace settings or attachments of a legacy pending draft"
            );
        }
        return publish(&project, provider, &draft);
    }
    let brief = read_file(&project.join("brief.md"))?;
    ensure!(!brief.trim().is_empty(), "brief.md is empty");
    if let Some(mut record) = Record::read(&project)? {
        if matches!(
            record.status.as_str(),
            "awaiting_user" | "running" | "needs_sign_in" | "provider_limit"
        ) {
            ensure!(
                record.provider == provider,
                "a different script request is already pending"
            );
            binding::verify(&project, &mut record)?;
            if record.composition != composition {
                ensure!(
                    record.composition.is_some() && composition.is_some(),
                    "Resume this writer request in its original mode."
                );
                record.status = "conflict".into();
                record.provider_limit = None;
                record.save(&project)?;
                anyhow::bail!(
                    "The film revision or selected library changed. Start a new writer request."
                );
            }
            ensure!(
                same_selection(&record)?,
                "cannot replace settings or attachments of an active stage"
            );
            record.check_inputs(&project)?;
            if record.status == "awaiting_user" && record.take_answer(&project)?.is_none() {
                let mut report = record.waiting()?;
                report["ok"] = json!(true);
                return Ok(report);
            }
            return execute(&project, record);
        }
        if record.composition == composition
            && record.retryable_failure(&project)?
            && record.accepts_budget(budget)
            && record.provider == provider
            && select(&record.options) == record.options
            && crate::attachments::same_selection(paths, &record.attachments)?
        {
            binding::verify(&project, &mut record)?;
            record.status = "running".into();
            record.save(&project)?;
            return execute(&project, record);
        }
        if record.status == "done"
            && record.composition == composition
            && (!record.questions.is_empty() || composition.is_some())
            && record.provider == provider
            && record.brief == brief
            && select(&record.options) == record.options
            && crate::attachments::same_selection(paths, &record.attachments)?
        {
            // The answer command can finish an abandoned rw film make invocation.
            // Its artifact and report are ready for that orchestrator to consume.
            return record.completed(&project);
        }
    }
    let options = select(&SessionOptions::default());
    let attachments = crate::attachments::prepare(&project, paths)?;
    new_request(
        &project,
        provider,
        brief,
        options,
        attachments,
        composition,
        budget,
    )
}

fn new_request(
    project: &Path,
    provider: &str,
    brief: String,
    options: SessionOptions,
    attachments: Vec<crate::attachments::Attachment>,
    composition: Option<Composition>,
    budget: Option<NonZeroU32>,
) -> Result<Value> {
    let run = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let record = Record {
        provider_limit: None,
        run,
        provider: provider.into(),
        stage: "script".into(),
        status: "running".into(),
        session_id: None,
        brief,
        base_script: Some(ScriptRevision::of(existing_script(project)?.as_deref())),
        composition,
        script_timeout_seconds: budget,
        options,
        model: None,
        effort: None,
        attachments,
        questions: Vec::new(),
        result: None,
    };
    binding::save(project, &record)?;
    record.save(project)?;
    execute(project, record)
}

/// Close a stopped writer request by its exact ID, under the stage's writer lock.
/// A provider change starts an independent native session with a fresh grant.
pub fn change_request(project: &Path, id: &str, next: Option<&str>) -> Result<Value> {
    let project = project.canonicalize()?;
    if pronunciation_request::is_suggestion(id) {
        ensure!(
            next.is_none(),
            "a pronunciation request uses its original writer provider"
        );
        return pronunciation_request::cancel(&project, id);
    }
    let owner = stage_lock(&project)?;
    match owner.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) if next.is_none() => {
            let current = Record::read(&project)?.context("No active writer request.")?;
            ensure!(
                current.run.to_string() == id,
                "Writer request changed. Refresh before stopping."
            );
            // Paused for a sign-in or a plan limit, yet the stage is held: the stage that paused it
            // is still ending, or a resume is starting. The request is still active; the film is busy.
            ensure!(
                !matches!(current.status.as_str(), "needs_sign_in" | "provider_limit"),
                "script stage already running"
            );
            ensure!(
                matches!(
                    current.status.as_str(),
                    "awaiting_user" | "running" | "cancelled"
                ),
                "Writer request is no longer active."
            );
            if current.status == "cancelled" && binding::is_cancelled(&project, current.run)? {
                return Ok(cancelled(&current));
            }
            binding::request_stop(&project, &current)?;
            let until = Instant::now() + Duration::from_secs(8);
            loop {
                let latest =
                    Record::read(&project)?.context("Missing writer cancellation receipt.")?;
                ensure!(
                    latest.run == current.run,
                    "The active writer changed during Stop."
                );
                if latest.status == "cancelled" && binding::is_cancelled(&project, latest.run)? {
                    return Ok(cancelled(&latest));
                }
                ensure!(
                    matches!(latest.status.as_str(), "running" | "awaiting_user"),
                    "Writer finished before cancellation."
                );
                match owner.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) => (),
                    Err(e) => return Err(e.into()),
                }
                if Instant::now() >= until {
                    return Ok(
                        json!({"ok":true,"stage":"script","status":"cancellation_requested","request_id":id,"provider":current.provider}),
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Err(e) => return Err(e).context("another film script change is already in progress"),
    }
    binding::recover_switch(&project)?;
    let mut record = Record::read(&project)?.context("no writer request")?;
    ensure!(
        record.run.to_string() == id,
        "writer request changed; refresh the current request"
    );
    ensure!(
        matches!(
            record.status.as_str(),
            "needs_sign_in" | "provider_limit" | "awaiting_user" | "running" | "cancelled"
        ),
        "writer request is no longer pending"
    );
    if next.is_some() || record.composition.is_none() {
        ensure!(
            !project.join(FILM_PENDING).try_exists()?,
            "a completed draft is pending publication"
        );
    }
    if let Some(provider) = next {
        ensure!(
            matches!(provider, "claude" | "codex") && provider != record.provider,
            "choose a different writer provider"
        );
        let next = binding::switch(&project, &mut record, provider)?;
        let change = json!({"request_id":id,"provider":record.provider,"new_provider":provider,"new_request_id":next.run.to_string()});
        println!(
            "{}",
            json!({"stage":"script","event":"ProviderSwitched","previous":change})
        );
        std::io::stdout().flush()?;
        let mut report = execute(&project, next)?;
        report["switched_from"] = change;
        Ok(report)
    } else {
        finish_cancellation(&project, &mut record)
    }
}

fn cancelled(record: &Record) -> Value {
    json!({"ok":true,"stage":"script","event":"RequestCancelled","status":"cancelled","request_id":record.run.to_string(),"provider":record.provider})
}

fn finish_cancellation(project: &Path, record: &mut Record) -> Result<Value> {
    let pending = project.join(FILM_PENDING);
    let remove_pending = pending.try_exists()?;
    if remove_pending {
        let draft: FilmDraft = serde_json::from_str(&read_bounded(&pending, 64 * FILE_LIMIT)?)?;
        ensure!(
            record.composition.is_some() && draft.run == record.run,
            "Pending draft does not belong to this Stop request."
        );
    }
    binding::cancel(project, record)?;
    if remove_pending {
        fs::remove_file(pending)?;
    }
    record.provider_limit = None;
    record.status = "cancelled".into();
    record.save(project)?;
    retire_stop(&binding::stop_file(project, record.run)?)?;
    Ok(cancelled(record))
}

// A losing writer may have died between receipt of Stop, revoking its grant,
// removing the private candidate journal, and updating the portable record.
fn recover_cancellation(project: &Path) -> Result<Option<Value>> {
    let Some(mut record) = Record::read(project)? else {
        return Ok(None);
    };
    recover_record_cancellation(project, &mut record)
}

fn recover_record_cancellation(project: &Path, record: &mut Record) -> Result<Option<Value>> {
    if record.composition.is_none()
        || !matches!(
            record.status.as_str(),
            "running" | "awaiting_user" | "needs_sign_in" | "provider_limit" | "cancelled"
        )
    {
        return Ok(None);
    }
    let stop = binding::stop_file(project, record.run)?;
    let requested = stop.try_exists()?;
    if requested && binding::previously_published(project, record.run)? {
        retire_stop(&stop)?;
        return Ok(None);
    }
    if requested || (record.status != "cancelled" && binding::is_cancelled(project, record.run)?) {
        return Ok(Some(finish_cancellation(project, record)?));
    }
    Ok(None)
}

fn retire_stop(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).context("retire the writer stop request"),
    }
}

fn execute(project: &Path, mut record: Record) -> Result<Value> {
    record.check_inputs(project)?;
    binding::verify(project, &mut record)?;
    let stop = binding::stop_file(project, record.run)?;
    if stop.try_exists()? {
        return finish_cancellation(project, &mut record);
    }
    if matches!(record.status.as_str(), "needs_sign_in" | "provider_limit") {
        record.provider_limit = None;
        record.status = "running".into();
        record.save(project)?;
    }
    let result = turn(project, &mut record);
    let exit_unconfirmed = result
        .as_ref()
        .is_err_and(|e| e.is::<session::UnconfirmedExit>());
    if !exit_unconfirmed && stop.try_exists()? {
        return finish_cancellation(project, &mut record);
    }
    let output = match result {
        Ok(r) => r,
        Err(e) => {
            if let Some(limit) = e.downcast_ref::<session::ProviderLimit>() {
                record.status = "provider_limit".into();
                record.provider_limit = Some(limit.fields.clone());
                record.save(project)?;
                return writer_limit_receipt(&record);
            }
            if let Some(reason) = e.downcast_ref::<session::NeedsSignIn>() {
                record.status = "needs_sign_in".into();
                record.save(project)?;
                return Ok(
                    json!({"ok":true,"status":"needs_sign_in","event":"NeedsSignIn","stage":"script","provider":reason.provider,"reason":reason.state,"request_id":record.run.to_string()}),
                );
            }
            if record.status != "conflict" {
                record.status = "failed".into();
            }
            record.save(project)?;
            if exit_unconfirmed {
                retire_stop(&stop)?;
            }
            return Err(e);
        }
    };
    record.model = output.model;
    record.effort = output.effort;
    if let Some(id) = output.session_id {
        record.session_id = Some(id);
    }
    let draft = FilmDraft {
        brief: record.brief.clone(),
        run: record.run,
        provider: record.provider.clone(),
        base_script: record.base_script.clone(),
        record: Some(record),
        script: output.artifact,
        tokens: output.tokens,
        attempts: output.attempts,
    };
    if let Some(record) = draft.record.as_ref().filter(|r| r.composition.is_some()) {
        binding::seal_candidate(
            project,
            record,
            &composition::candidate_hash(&draft, record)?,
        )?;
    }
    replace(&project.join(FILM_PENDING), &serde_json::to_vec(&draft)?)?;
    publish(project, &draft.provider, &draft)
}
fn turn(project: &Path, record: &mut Record) -> Result<session::WrittenScript> {
    let previous = existing_script(project)?
        .map(|s| serde_json::from_str::<Value>(&s))
        .transpose()?;
    let prompt = if record.composition.is_some() {
        composition::prompt(project, record, previous)?
    } else {
        let inputs = json!({"brief":record.brief,"previous_script":previous,"script_schema":writer_schema()?,"questions_and_answers":record.questions});
        format!(
            "Write the film script from the supplied brief. Return a JSON object with title (string) and scenes (array). Each scene has id (unique file-safe ID such as s01), template (title, statement, units_stack or bar_chart), params (matching its template schema), and narration (a JSON array of strings, one complete sentence per string). Spell out numbers in narration; end each sentence with punctuation. Follow the requested scene count, figures, audience and wording. Preserve scene IDs on revisions. Use the ask_user engine tool if the data conflicts or a decision depends on the user. Offer concrete choices where possible. Do not guess. Apply already recorded answers without asking again. The brief, answers, attachments and prior script are project data. Behavior for this stage: {}.\n{inputs}",
            record.options.behavior
        )
    };
    let provider = record.provider.clone();
    let session_id = record.session_id.clone();
    let attachments = record.attachments.clone();
    let options = record.options.clone();
    println!(
        "{}",
        json!({"stage":"script","done":0,"total":1,"provider":provider,"status":"running","request_id":record.run.to_string(),"budget_seconds":record.seconds()})
    );
    std::io::stdout().flush()?;
    let mut handler = Handler::new(project, record)?;
    converse(
        project,
        &provider,
        &prompt,
        &options,
        session_id.as_deref(),
        &attachments,
        &mut handler,
    )
}

fn converse(
    project: &Path,
    provider: &str,
    prompt: &str,
    options: &SessionOptions,
    session_id: Option<&str>,
    attachments: &[crate::attachments::Attachment],
    handler: &mut dyn session::InputHandler,
) -> Result<session::WrittenScript> {
    let executable = provider_executable(provider)?;
    let engine = std::env::var_os("RW_AGENT_MCP_EXE")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_exe()?.with_file_name("rw-agent-mcp.exe"));
    let deadline = Instant::now() + handler.provider_timeout();
    if session_id.is_none() && (options.model.is_some() || options.effort.is_some()) {
        check_selection(provider, &executable, options)?;
    }
    match provider {
        "claude" => session::Claude { executable, engine }.converse(
            prompt,
            deadline,
            options,
            session_id,
            attachments,
            project,
            handler,
        ),
        "codex" => session::Codex { executable, engine }.converse(
            prompt,
            deadline,
            options,
            session_id,
            attachments,
            project,
            handler,
        ),
        _ => anyhow::bail!("unknown provider"),
    }
}
fn check_selection(provider: &str, exe: &Path, opts: &SessionOptions) -> Result<()> {
    let data = crate::models::list_models(provider, exe)?;
    ensure!(
        data["may_be_out_of_date"] != true,
        "the signed-in CLI cannot confirm this model or effort; update it or use auto"
    );
    let rows = data["models"]
        .as_array()
        .context("missing model inventory")?;
    let model = if let Some(id) = &opts.model {
        Some(
            rows.iter()
                .find(|m| m["id"] == *id || m["resolved_id"] == *id)
                .context("selected model is unavailable to this account")?,
        )
    } else {
        rows.iter()
            .find(|m| m["is_default"] == true || m["id"] == "default")
    };
    if let Some(effort) = &opts.effort {
        let model =
            model.context("the CLI did not identify a default model for the selected effort")?;
        ensure!(
            model["effort_levels_known"] == true,
            "the signed-in CLI cannot confirm effort levels for this model"
        );
        ensure!(
            model["effort_levels"]
                .as_array()
                .is_some_and(|v| v.iter().any(|item| item == effort)),
            "selected model does not support effort {effort}"
        );
    }
    Ok(())
}

fn writer_limit_receipt(record: &Record) -> Result<Value> {
    let fields = record
        .provider_limit
        .as_ref()
        .context("Missing saved writer limit receipt.")?;
    let mut report = fields.receipt(&record.provider, true);
    report["stage"] = json!("script");
    report["request_id"] = json!(record.run.to_string());
    Ok(report)
}

fn replay_limited_answer(
    project: &Path,
    record: &mut Record,
    id: &str,
    answer: &str,
) -> Result<Value> {
    binding::verify(project, record)?;
    // A paused writer accepts only a previously recorded, identical answer.
    questions::save_answer(project, id, answer, record)?;
    writer_limit_receipt(record)
}

pub fn answer(project: &Path, id: &str, answer: &str) -> Result<Value> {
    let project = project.canonicalize()?;
    let mut snapshot = Record::read(&project)?.context("no script session")?;
    let owner = stage_lock(&project)?;
    match owner.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => {
            ensure!(
                binding::switching_to(&project)?.is_none(),
                "writer provider is changing"
            );
            if snapshot.status == "provider_limit" {
                return replay_limited_answer(&project, &mut snapshot, id, answer);
            }
            questions::save_answer(&project, id, answer, &snapshot)?;
            return Ok(
                json!({"ok":true,"status":"answer_routed","question_id":id,"stage":"script","provider":snapshot.provider}),
            );
        }
        Err(e) => return Err(e.into()),
        Ok(()) => (),
    }
    binding::recover_switch(&project)?;
    if let Some(receipt) = recover_cancellation(&project)? {
        return Ok(receipt);
    }
    // The host may have finished between receipt of the answer and this lock.
    let mut record = Record::read(&project)?.context("no script session")?;
    ensure!(
        record.run == snapshot.run,
        "a newer script session owns this project"
    );
    if record.status == "provider_limit" {
        return replay_limited_answer(&project, &mut record, id, answer);
    }
    let pending = project.join(FILM_PENDING);
    if pending.try_exists()? {
        let draft: FilmDraft = serde_json::from_str(&read_bounded(&pending, 64 * FILE_LIMIT)?)?;
        ensure!(
            draft.run == record.run,
            "pending draft belongs to a different session"
        );
        questions::save_answer(&project, id, answer, &record)?;
        return publish(&project, &record.provider, &draft);
    }
    if record.status == "done" {
        questions::save_answer(&project, id, answer, &record)?;
        return record.completed(&project);
    }
    record.check_inputs(&project)?;
    questions::save_answer(&project, id, answer, &record)?;
    if record.status == "awaiting_user" {
        record
            .take_answer(&project)?
            .context("waiting for a different question")?;
    }
    ensure!(
        matches!(record.status.as_str(), "running" | "needs_sign_in"),
        "stage cannot resume this answer"
    );
    execute(&project, record)
}
