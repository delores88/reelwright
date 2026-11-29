//! A separate, resumable Director conversation per film. A turn is persisted
//! before contacting a provider and keeps its own cancellation and question state.
use crate::disk;
use crate::{
    attachments::{self, Attachment},
    film::{Question, SessionOptions, provider_executable},
    session::{Claude, Codex, InputHandler, NeedsSignIn},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    /// Client-generated, stable on retry. Unique within this film.
    pub request_id: String,
    pub provider: String,
    pub text: String,
    #[serde(default)]
    pub options: SessionOptions,
    #[serde(default)]
    pub attachments: Vec<PathBuf>,
}
/// A window-owned interaction setting captured when the host admits the turn.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    Manual,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exchange {
    pub id: String,
    #[serde(flatten)]
    pub question: Question,
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Value>,
    /// Set only when the native editor returned an outcome for this particular Apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<EditResult>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EditResult {
    Applied,
    Unchanged,
    Refused { message: String },
}

impl EditResult {
    fn from_receipt(receipt: &Value) -> Option<Self> {
        if receipt["ok"] == false {
            return Some(Self::Refused { message: receipt["message"].as_str()?.to_owned() });
        }
        receipt["changed"].as_bool().map(|changed| if changed { Self::Applied } else { Self::Unchanged })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Turn {
    #[serde(default)]
    pub manual: bool,
    pub request_id: String,
    /// The proposal displayed by the host when the user asked for changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_draft_revision: Option<String>,
    pub provider: String,
    pub status: String,
    pub started_ms: u64,
    pub text: String,
    pub reply: Option<String>,
    pub attachments: Vec<Attachment>,
    pub options: SessionOptions,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tokens: Option<u64>,
    pub questions: Vec<Exchange>,
    pub sign_in_reason: Option<String>,
    #[serde(flatten)]
    pub provider_limit: Option<crate::session::LimitFields>,
    pub error: Option<String>,
    /// Film edits the editor confirmed during this turn, in order. They stay
    /// in the film's journal even when the turn later fails or is stopped.
    #[serde(default)]
    pub edits: Vec<Value>,
}
impl Turn {
    // An unanswered exchange is actionable only while its turn is waiting.
    // Keep answered exchanges as history, including after Stop or process loss.
    fn retire_unanswered(&mut self) {
        if self.status != "awaiting_user" {
            self.questions.retain(|question| question.answer.is_some());
        }
    }
}
/// At most this many edit receipts are kept on one turn.
const MAX_TURN_EDITS: usize = 256;
/// The parts of an editor receipt the window needs to say what changed. The
/// editor's history rows already omit host paths and inverses.
fn edit_summary(call_id: &str, command: &str, receipt: &Value) -> Value {
    let mut summary = json!({"call_id":call_id,"command":command});
    if matches!(command, "asset_add" | "asset_remove") {
        for key in ["added", "removed", "index_updated", "receipt_saved", "message"] {
            if let Some(value) = receipt.get(key) {
                summary[key] = value.clone();
            }
        }
    }
    if command == "revise_pending_draft"
        && let Some(revision) = receipt["draft_revision"].as_str()
        && revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit())
    {
        summary["draft_revision"] = json!(revision);
    }
    for key in ["entry", "undone", "redone"] {
        if let Some(row) = receipt.get(key).filter(|v| v.is_object()) {
            summary[key] = row.clone();
        }
    }
    summary
}
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    turn: Turn,
    // The provider session ID is never taken from an IPC request.
    #[serde(default)]
    native_session: Option<String>,
    request_digest: String,
    /// If a process stops between dispatch and its receipt, the tool identity
    /// remains available to reconcile against the native film journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_native: Option<Value>,
}
fn active(status: &str) -> bool {
    matches!(
        status,
        "preparing" | "running" | "awaiting_user" | "stopping"
    )
}
fn id_ok(id: &str) -> Result<()> {
    ensure!(
        (1..=100).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid Director request ID"
    );
    Ok(())
}
#[derive(Serialize)]
pub struct RecordIssue {
    pub file: String,
    pub message: String,
}
struct Records {
    rows: Vec<Saved>,
    issues: Vec<RecordIssue>,
}
#[derive(Debug)]
struct StopRequested;
impl std::fmt::Display for StopRequested {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Director stop requested")
    }
}
impl std::error::Error for StopRequested {}
struct Store {
    dir: disk::ProjectDir,
    root: disk::ProjectDir,
}
impl Store {
    fn open(project: &Path) -> Result<Self> {
        fn open_child(
            parent: &disk::ProjectDir,
            name: &std::ffi::OsStr,
            create: bool,
        ) -> Result<disk::ProjectDir> {
            match parent.anchored_child(name) {
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    parent.sub(Path::new(name), create)?.for_publish()
                }
                result => result,
            }
        }
        let project = std::path::absolute(project)?;
        let parent =
            disk::ProjectDir::root(project.parent().context("film needs a parent")?, false)?;
        let leaf = project.file_name().context("film needs a folder name")?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let open = || -> Result<Self> {
                let root = open_child(&parent, leaf, false)?;
                let dir = open_child(&root, std::ffi::OsStr::new("director"), true)?;
                Ok(Self { dir, root })
            };
            match open() {
                Err(error)
                    if Instant::now() < deadline
                        && error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33))) =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                result => return result,
            }
        }
    }
    fn file(&self, id: &str) -> Result<PathBuf> {
        id_ok(id)?;
        Ok(self
            .dir
            .path()
            .join(format!("turn-{}.json", hex::encode(id))))
    }
    fn lock(&self, name: &str) -> Result<File> {
        disk::project_regular(&self.dir.path().join(name), true, false, true)
    }
    fn transaction<T>(&self, act: impl FnOnce() -> Result<T>) -> Result<T> {
        let lock = self.lock("history.lock")?;
        lock.lock()?;
        act()
    }
    fn read(&self, id: &str) -> Result<Saved> {
        let mut data = Vec::new();
        disk::project_snapshot(&self.file(id)?)?
            .take(4_194_305)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= 4_194_304, "oversized Director history entry");
        let mut record: Saved = serde_json::from_slice(&data)?;
        ensure!(
            record.turn.request_id == id,
            "Director history identity differs"
        );
        // Older terminal receipts could still contain the last open question.
        record.turn.retire_unanswered();
        Ok(record)
    }
    fn current(&self, id: &str) -> Result<Saved> {
        self.transaction(|| self.read(id))
    }
    fn save(&self, r: &Saved) -> Result<()> {
        let bytes = serde_json::to_vec(r)?;
        ensure!(bytes.len() <= 4_194_304, "Director turn is too large");
        crate::replace(&self.file(&r.turn.request_id)?, &bytes)
    }
    fn edit<T>(&self, id: &str, update: impl FnOnce(&mut Saved) -> Result<T>) -> Result<T> {
        self.transaction(|| {
            let mut r = self.read(id)?;
            let result = update(&mut r)?;
            self.save(&r)?;
            Ok(result)
        })
    }
    fn records(&self, idle: bool) -> Result<Records> {
        let mut rows = Vec::new();
        let mut issues = Vec::new();
        for entry in fs::read_dir(self.dir.path())? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let folded = name.to_ascii_lowercase();
            let Some(encoded) = folded
                .strip_prefix("turn-")
                .and_then(|s| s.strip_suffix(".json"))
            else {
                continue;
            };
            let read = (|| -> Result<Saved> {
                let id =
                    String::from_utf8(hex::decode(encoded).context("invalid encoded request ID")?)?;
                id_ok(&id)?;
                ensure!(
                    name == format!("turn-{}.json", hex::encode(&id)),
                    "noncanonical turn filename"
                );
                let mut r = self.read(&id)?;
                ensure!(
                    matches!(r.turn.provider.as_str(), "claude" | "codex"),
                    "unknown recorded provider"
                );
                if idle && active(&r.turn.status) {
                    r.turn.status = "interrupted".into();
                    r.turn.retire_unanswered();
                    self.save(&r)?;
                }
                Ok(r)
            })();
            match read {
                Ok(r) => rows.push(r),
                Err(error) => issues.push(RecordIssue {
                    file: name.into_owned(),
                    message: format!("{error:#}").chars().take(300).collect(),
                }),
            }
        }
        rows.sort_by(|a, b| {
            (a.turn.started_ms, &a.turn.request_id).cmp(&(b.turn.started_ms, &b.turn.request_id))
        });
        issues.sort_by(|a, b| a.file.cmp(&b.file));
        Ok(Records { rows, issues })
    }
    fn current_records(&self) -> Result<Records> {
        let run = self.lock("turn.lock")?;
        let idle = match run.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(e) => return Err(e.into()),
        };
        self.records(idle)
    }
    fn snapshot(&self) -> Result<Records> {
        self.transaction(|| self.current_records())
    }
    fn edit_named(
        &self,
        id: &str,
        update: impl FnOnce(&mut Saved) -> Result<Turn>,
    ) -> Result<Turn> {
        id_ok(id)?;
        self.transaction(|| {
            let mut record = self
                .current_records()?
                .rows
                .into_iter()
                .find(|r| r.turn.request_id == id)
                .context("unknown or damaged Director request ID")?;
            let turn = update(&mut record)?;
            self.save(&record)?;
            Ok(turn)
        })
    }
}
#[derive(Serialize)]
pub struct History {
    pub turns: Vec<Turn>,
    pub diagnostics: Vec<RecordIssue>,
}
pub fn history_with_diagnostics(project: &Path) -> Result<History> {
    let records = Store::open(project)?.snapshot()?;
    Ok(History {
        turns: records.rows.into_iter().map(|r| r.turn).collect(),
        diagnostics: records.issues,
    })
}
pub fn history(project: &Path) -> Result<Vec<Turn>> {
    Ok(history_with_diagnostics(project)?.turns)
}
pub fn usage(project: &Path) -> Result<Value> {
    let snapshot = history_with_diagnostics(project)?;
    let mut totals = std::collections::BTreeMap::<String, (u64, u64, u64)>::new();
    for turn in snapshot.turns {
        if turn.status != "done" {
            continue;
        }
        let row = totals.entry(turn.provider).or_default();
        row.0 += 1;
        if let Some(tokens) = turn.tokens {
            row.1 = row.1.saturating_add(tokens)
        } else {
            row.2 += 1;
        }
    }
    Ok(
        json!({"unit":"provider_reported_tokens","diagnostics":snapshot.diagnostics,"providers":totals.into_iter().map(|(id,(turns,tokens,unknown))|json!({"provider":id,"completed_turns":turns,"reported_tokens":tokens,"turns_without_usage":unknown})).collect::<Vec<_>>()}),
    )
}

pub fn stop(project: &Path, id: &str) -> Result<Turn> {
    let s = Store::open(project)?;
    s.edit_named(id, |r| {
        ensure!(
            active(&r.turn.status),
            "the named Director turn is no longer running"
        );
        r.turn.status = "stopping".into();
        r.turn.retire_unanswered();
        Ok(r.turn.clone())
    })
}
/// The window switched between Auto and Manual while this turn runs. Every
/// later edit reads the stored mode when the host admits the invocation.
pub fn set_mode(project: &Path, id: &str, mode: Mode) -> Result<Turn> {
    let s = Store::open(project)?;
    s.edit_named(id, |r| {
        ensure!(
            active(&r.turn.status),
            "the named Director turn is no longer running"
        );
        r.turn.manual = mode == Mode::Manual;
        Ok(r.turn.clone())
    })
}
pub fn answer(project: &Path, id: &str, question: &str, text: &str) -> Result<Turn> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 8192,
        "invalid Director answer"
    );
    let s = Store::open(project)?;
    s.edit_named(id, |r| {
        let q = r
            .turn
            .questions
            .iter_mut()
            .find(|q| q.id == question)
            .context("unknown Director question")?;
        if let Some(prior) = &q.answer {
            ensure!(prior == text, "a different answer was already given");
            return Ok(r.turn.clone());
        }
        ensure!(
            r.turn.status == "awaiting_user",
            "Director question is not awaiting an answer"
        );
        ensure!(
            q.question.allow_text || q.question.options.iter().any(|v| v == text),
            "choose one of the offered answers"
        );
        q.answer = Some(text.into());
        r.turn.status = "running".into();
        Ok(r.turn.clone())
    })
}
struct Handler<'a> {
    editor: Option<std::sync::Arc<crate::session::director_tools::Editor>>,
    store: &'a Store,
    id: &'a str,
    emit: &'a mut dyn FnMut(Value),
    context: Option<String>,
    library: Option<&'a Path>,
    reviewed_draft_revision: Option<&'a str>,
    revised: bool,
}
impl InputHandler for Handler<'_> {
    fn library(&self) -> Option<&Path> {
        self.library
    }
    fn stage(&self) -> &'static str {
        "director"
    }
    /// A Director turn builds and renders whole films, so it gets the long budget; the
    /// user's Stop ends it sooner. (The 180 s default is for short script stages.)
    fn provider_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(2 * 60 * 60)
    }
    fn draft_director(&self) -> bool {
        self.reviewed_draft_revision.is_some()
    }
    fn previous_context(&self) -> Option<&str> {
        self.context.as_deref()
    }
    fn check_running(&mut self) -> Result<()> {
        if self.store.current(self.id)?.turn.status == "stopping" {
            return Err(StopRequested.into());
        }
        Ok(())
    }
    fn started(&mut self, session: &str) -> Result<()> {
        self.store.edit(self.id, |r| {
            if r.turn.status == "stopping" {
                return Err(StopRequested.into());
            }
            r.turn.status = "running".into();
            r.native_session = Some(session.into());
            Ok(())
        })
    }
    fn director_call_scoped(
        &mut self,
        native: &str,
        call: &crate::session::director_tools::Call,
        host: crate::session::director_tools::ToolHost<'_>,
    ) -> Result<Value> {
        let refusal = |code, message| json!({"ok":false,"code":code,"message":message});
        if let Some(revision) = self.reviewed_draft_revision {
            if !crate::session::director_tools::draft_command(&call.command) {
                return Ok(refusal("draft_scope", "This turn can edit only the reviewed pending proposal."));
            }
            if call.command == "revise_pending_draft" {
                if call.args["reviewed_draft_revision"].as_str() != Some(revision) {
                    return Ok(refusal("stale_draft_revision", "The requested revision differs from the proposal the user reviewed. Ask the user to review the current proposal before starting a new edit."));
                }
                if self.revised {
                    return Ok(refusal("draft_already_revised", "The revised proposal is ready for review. Further changes require a new request."));
                }
            }
        }
        let bound = |record: &Saved| -> Result<()> {
            if record.turn.status == "stopping" {
                return Err(StopRequested.into());
            }
            ensure!(
                record.turn.status == "running" && record.native_session.as_deref() == Some(native),
                "Director turn no longer admits film edits"
            );
            Ok(())
        };
        let store = self.store;
        let turn_id = self.id;
        let Some(editor) = self.editor.clone() else {
            return Ok(refusal(
                "editor_unavailable",
                "The installed film editor is unavailable.",
            ));
        };
        let execute = |question_id: Option<&str>, emit: &mut dyn FnMut(Value)| -> Result<Value> {
            use sha2::{Digest, Sha256};
            let request = store.edit(turn_id, |r| {
                bound(r)?;
                let mut request=json!({"protocol":1,"provider":r.turn.provider,"session_id":native,
                    "turn_id":r.turn.request_id,"call_id":call.id,"command":call.command,"args":call.args,"confirmed":question_id.is_some(),
                    "ask_before_large_changes":r.turn.options.behavior=="ask_before_large_changes", "host_manual":r.turn.manual});
                host.bind(&mut request);
                r.pending_native=Some(json!({"call_id":call.id,"command":call.command,
                    "request_sha256":format!("{:x}",Sha256::digest(serde_json::to_vec(&request)?))}));
                Ok(request)
            })?;
            // The history lock is free during native work. Stop can change
            // the durable state while a renderer, decoder or mixer is waiting.
            let receipt = match editor.execute(store.root.path(), request, &mut || {
                bound(&store.current(turn_id)?)
            }) {
                Ok(receipt) => receipt,
                Err(error) if error.downcast_ref::<StopRequested>().is_some() => return Err(error),
                Err(_) => {
                    return Ok(refusal(
                        "editor_unavailable",
                        "The film editor did not return a valid receipt. Read the current film state before retrying.",
                    ));
                }
            };
            let result = question_id.and_then(|_| EditResult::from_receipt(&receipt));
            let record = store.transaction(|| {
                let mut r = store.read(turn_id)?;
                ensure!(
                    r.native_session.as_deref() == Some(native)
                        && r.pending_native
                            .as_ref()
                            .is_some_and(|p| p["call_id"] == call.id),
                    "Director tool admission changed."
                );
                r.pending_native = None;
                if let Some(qid) = question_id {
                    let exchange = r.turn.questions.iter_mut().find(|q| q.id == qid && q.answer.as_deref() == Some("Apply this edit"))
                        .context("Director authorization changed before its editor result was saved.")?;
                    exchange.result = result.clone();
                }
                if receipt["ok"] == true
                    && receipt["changed"] == true
                    && r.turn.edits.len() < MAX_TURN_EDITS
                    && !r
                        .turn
                        .edits
                        .iter()
                        .any(|e| e["call_id"] == call.id.as_str())
                {
                    r.turn
                        .edits
                        .push(edit_summary(&call.id, &call.command, &receipt));
                }
                // The journal already holds the commit if the host receipt
                // succeeded. Preserve that audit even if Stop won the race.
                store.save(&r).context("Could not save the Director's tool receipt. Review the film before retrying the turn.")?;
                Ok(r)
            })?;
            if let (Some(qid), Some(result)) = (question_id, result) {
                emit(json!({"event":"director_edit_result","stage":"director","request_id":turn_id,
                    "question_id":qid,"result":result}));
            }
            bound(&record)?;
            if receipt["receipt_saved"] == false {
                anyhow::bail!("{}", receipt["message"].as_str().unwrap_or(
                    "The film could not save its receipt. Review the film before another edit."
                ));
            }
            Ok(receipt)
        };
        let receipt = execute(None, self.emit)?;
        if receipt["code"] != "confirmation_required" {
            self.revised |= call.command == "revise_pending_draft" && receipt["ok"] == true && receipt["changed"] == true;
            return Ok(receipt);
        }
        let reason = receipt["message"]
            .as_str()
            .unwrap_or("This change needs your direction.");
        let Some(target) = receipt.get("target").filter(|t| {
            t["command"]
                .as_str()
                .is_some_and(|c| crate::session::director_tools::COMMANDS.contains(&c))
        }) else {
            return Ok(refusal(
                "confirmation_unavailable",
                "The editor could not identify the target of this change.",
            ));
        };
        let details =
            serde_json::to_string_pretty(&json!({"target":target,"requested":call.args}))?;
        if details.len() + reason.len() > 7000 {
            return Ok(refusal(
                "confirmation_too_large",
                "Choose a smaller edit so the complete proposed change can be shown.",
            ));
        }
        let (qid, permit) = self.ask_for(
            Question {
                text: format!(
                    "{reason}\nApply {} to this film?\n{}",
                    call.command, details
                ),
                source: "film_edit_confirmation".into(),
                options: vec!["Apply this edit".into(), "Keep the film unchanged".into()],
                allow_text: false,
                scene_id: target["scene_id"]
                    .as_str()
                    .or_else(|| call.args["scene_id"].as_str())
                    .map(str::to_owned),
            },
            Some(target.clone()),
        )?;
        if permit != "Apply this edit" {
            return Ok(refusal("user_declined", "The user declined this edit."));
        }
        // Confirm precisely the proposal above. Its original reviewed revision
        // stays in place if another writer changes the film while we were asking.
        let receipt = execute(Some(&qid), self.emit)?;
        self.revised |= call.command == "revise_pending_draft" && receipt["ok"] == true && receipt["changed"] == true;
        Ok(receipt)
    }
    fn ask(&mut self, question: Question) -> Result<String> {
        self.ask_for(question, None).map(|(_, answer)| answer)
    }
}

impl Handler<'_> {
    fn ask_for(&mut self, question: Question, target: Option<Value>) -> Result<(String, String)> {
        let (id, event) = self.store.edit(self.id, |record| {
            let turn = &mut record.turn;
            if turn.status == "stopping" {
                return Err(StopRequested.into());
            }
            ensure!(turn.status == "running", "Director turn is not running");
            ensure!(
                turn.questions.len() < 64,
                "too many questions in one message"
            );
            let id = format!("{}-q{}", self.id, turn.questions.len() + 1);
            let mut event = json!({
                "event": "NeedsAnswer",
                "status": "awaiting_user",
                "stage": "director",
                "request_id": self.id,
                "question_id": id,
                "provider": turn.provider,
                "scene_id": question.scene_id,
                "question": question.text,
                "options": question.options,
                "allow_text": question.allow_text,
                "source": question.source,
            });
            if let Some(t) = &target {
                event["target"] = t.clone();
            }
            turn.questions.push(Exchange {
                id: id.clone(),
                target,
                question,
                answer: None,
                result: None,
            });
            turn.status = "awaiting_user".into();
            Ok((id, event))
        })?;
        (self.emit)(event);
        loop {
            let t = self.store.current(self.id)?.turn;
            if t.status == "stopping" {
                return Err(StopRequested.into());
            }
            if let Some(answer) = t.questions.iter().find(|q| q.id == id).and_then(|q| q.answer.clone()) {
                return Ok((id, answer));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}
fn carried_context(rows: &[Saved], provider: &str) -> Option<String> {
    // Four turns with at most 160 scalar values per message. Even JSON-escaped
    // control characters must fit the same 8 KiB budget. Attachments and local
    // provider IDs never enter this fallback.
    let mut turns = Vec::new();
    for saved in rows
        .iter()
        .rev()
        .filter(|r| r.turn.provider == provider && r.turn.status == "done")
        .take(4)
    {
        if let Some(reply) = &saved.turn.reply {
            turns.push(json!({"user":saved.turn.text.chars().take(160).collect::<String>(),"assistant":reply.chars().take(160).collect::<String>()}));
        }
    }
    turns.reverse();
    if turns.is_empty() {
        return None;
    }
    let text = serde_json::to_string(&turns).ok()?;
    (text.len() <= 8192).then_some(text)
}
pub fn send(project: &Path, req: Send, emit: impl FnMut(Value)) -> Result<Turn> {
    send_with_mode(project, req, Mode::Auto, emit)
}

pub fn send_with_mode(
    project: &Path,
    req: Send,
    mode: Mode,
    emit: impl FnMut(Value),
) -> Result<Turn> {
    send_with_library(project, req, mode, None, emit)
}

/// The native host supplies the selected Library independently of model arguments and film location.
pub fn send_with_library(
    project: &Path,
    req: Send,
    mode: Mode,
    library: Option<&Path>,
    emit: impl FnMut(Value),
) -> Result<Turn> {
    send_scoped(project, req, mode, library, None, emit)
}

/// Admit one revision-bound proposal rewrite from the host's displayed review.
pub fn send_for_draft(
    project: &Path,
    req: Send,
    mode: Mode,
    library: Option<&Path>,
    reviewed_draft_revision: &str,
    emit: impl FnMut(Value),
) -> Result<Turn> {
    ensure!(reviewed_draft_revision.len() == 64 && reviewed_draft_revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Provide the draft_revision displayed in the proposal review.");
    send_scoped(project, req, mode, library, Some(reviewed_draft_revision), emit)
}

fn send_scoped(
    project: &Path,
    req: Send,
    mode: Mode,
    library: Option<&Path>,
    reviewed_draft_revision: Option<&str>,
    mut emit: impl FnMut(Value),
) -> Result<Turn> {
    use sha2::{Digest, Sha256};
    id_ok(&req.request_id)?;
    ensure!(
        matches!(req.provider.as_str(), "codex" | "claude"),
        "unknown Director provider"
    );
    ensure!(
        !req.text.trim().is_empty() && req.text.len() <= 64 * 1024,
        "Director message must contain 1 to 65536 bytes"
    );
    ensure!(req.attachments.len() <= 16, "too many attachments");
    for s in [req.options.model.as_deref(), req.options.effort.as_deref()]
        .into_iter()
        .flatten()
    {
        ensure!(
            !s.is_empty() && s.len() <= 180 && !s.chars().any(char::is_control),
            "invalid provider selection"
        );
    }
    // Keep the original digest for old/Auto clients. A Manual turn cannot be
    // replayed as an Auto turn, or vice versa, under the same request ID.
    let library = library
        .map(|p| disk::ProjectDir::root(p, false))
        .transpose()?;
    let admission_bytes = if let Some(dir) = &library {
        serde_json::to_vec(&(
            crate::session::director_tools::folder_identity(dir.path())?,
            mode,
            &req,
        ))?
    } else if mode == Mode::Manual {
        serde_json::to_vec(&("manual", &req))?
    } else {
        serde_json::to_vec(&req)?
    };
    let mut digest = format!("{:x}", Sha256::digest(admission_bytes));
    if let Some(revision) = reviewed_draft_revision {
        digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&("pending_draft", revision, digest))?));
    }
    let s = Store::open(project)?;
    let run_lock = s.lock("turn.lock")?;
    let id = &req.request_id;
    let admission = s.transaction(|| {
        let held = match run_lock.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(e) => return Err(e.into()),
        };
        let records = s.records(held)?;
        if let Some(saved) = records.rows.iter().find(|r| r.turn.request_id == *id) {
            ensure!(
                saved.request_digest == digest,
                "request ID already belongs to a different Director message"
            );
            return Ok((Some(saved.turn.clone()), None, None, records.issues));
        }
        // A corrupt canonical file still reserves its own request ID. Never
        // silently overwrite a damaged receipt while admitting an unrelated one.
        ensure!(
            !s.file(id)?.try_exists()?,
            "the named Director receipt is damaged"
        );
        ensure!(held, "another Director message is running for this film");
        let previous = records
            .rows
            .iter()
            .rev()
            .find(|r| r.turn.provider == req.provider && r.turn.status == "done"
                && r.turn.reviewed_draft_revision.is_some() == reviewed_draft_revision.is_some())
            .and_then(|r| r.native_session.clone());
        let context = carried_context(&records.rows, &req.provider);
        let turn = Turn {
            manual: mode == Mode::Manual,
            request_id: id.clone(),
            reviewed_draft_revision: reviewed_draft_revision.map(str::to_owned),
            provider: req.provider.clone(),
            status: "preparing".into(),
            started_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
            text: req.text.clone(),
            reply: None,
            attachments: Vec::new(),
            options: req.options.clone(),
            model: None,
            effort: None,
            tokens: None,
            questions: Vec::new(),
            sign_in_reason: None,
            provider_limit: None,
            error: None,
            edits: Vec::new(),
        };
        s.save(&Saved {
            turn,
            native_session: None,
            request_digest: digest,
            pending_native: None,
        })?;
        Ok((None, previous, context, records.issues))
    })?;
    if let Some(turn) = admission.0 {
        return Ok(turn);
    }
    emit(
        json!({"event":"director_started","stage":"director","status":"preparing","request_id":id,"provider":req.provider}),
    );
    if !admission.3.is_empty() {
        emit(json!({"event":"director_history_diagnostics","diagnostics":admission.3}));
    }
    let mut handler = Handler {
        editor: None,
        store: &s,
        id,
        context: admission.2,
        library: library.as_ref().map(|l| l.path()),
        reviewed_draft_revision,
        revised: false,
        emit: &mut emit,
    };
    let run = (|| -> Result<_> {
        let files = attachments::prepare_checked(s.root.path(), &req.attachments, &mut || {
            handler.check_running()
        })?;
        handler.check_running()?;
        s.edit(id, |r| {
            if r.turn.status == "stopping" {
                return Err(StopRequested.into());
            }
            r.turn.attachments = files.clone();
            Ok(())
        })?;
        handler.check_running()?;
        let exe = provider_executable(&req.provider)?;
        let engine = std::env::var_os("RW_AGENT_MCP_EXE")
            .map(PathBuf::from)
            .unwrap_or(std::env::current_exe()?.with_file_name("rw-agent-mcp.exe"));
        handler.editor = crate::session::director_tools::Editor::beside_engine(&engine)
            .ok()
            .map(std::sync::Arc::new);
        let scope = reviewed_draft_revision.map(|revision| format!("The user opened Ask for changes from proposal {revision}. Only that revision is authorized in this turn. Use one revise_pending_draft call for the requested changes. If the proposal has changed, ask the user to review it and open a new request.\n")).unwrap_or_default();
        let prompt = format!(
            "You are the Director for this film. Use film_state first and pass its revision with published film edits. For a change to a proposal awaiting approval, read film_state with view pending. Inspect its scenes or select the style or brand section as needed. Use revise_pending_draft with the draft_revision of the version the user reviewed. Preserve the approved film and leave the edited proposal awaiting approval. If that draft revision is stale, read the latest proposal, explain the change, and ask the user to confirm the requested edit against that version. Inspect indexed assets, their posters and timed words when choosing media. Use ordinary layers and keyframes for style and animation requests. A brand can include a new SVG logo and intro or outro scenes. Use the Library tools for named looks and brands and include the revision from the current Library read. Re-read after a stale revision. Report an edit after the engine confirms it. Use ask_user for a blocking production decision. Reply in plain language.\n{scope}User message:\n{}",
            req.text
        );
        let end = Instant::now() + Duration::from_secs(180);
        if req.provider == "claude" {
            Claude {
                executable: exe,
                engine,
            }
            .converse(
                &prompt,
                end,
                &req.options,
                admission.1.as_deref(),
                &files,
                s.root.path(),
                &mut handler,
            )
        } else {
            Codex {
                executable: exe,
                engine,
            }
            .converse(
                &prompt,
                end,
                &req.options,
                admission.1.as_deref(),
                &files,
                s.root.path(),
                &mut handler,
            )
        }
    })();
    s.edit(id, |r| {
        match run {
            Ok(_) if r.turn.status == "stopping" => {
                r.turn.status = "stopped".into();
            }
            Err(ref e) if e.downcast_ref::<StopRequested>().is_some() => {
                r.turn.status = "stopped".into();
            }
            Ok(out) => {
                r.turn.status = "done".into();
                r.turn.reply = Some(
                    out.artifact
                        .as_str()
                        .context("missing Director reply")?
                        .to_owned(),
                );
                r.turn.tokens = out.tokens;
                r.turn.model = out.model;
                r.turn.effort = out.effort;
            }
            Err(error) => {
                if let Some(limit) = error.downcast_ref::<crate::session::ProviderLimit>() {
                    r.turn.status = "provider_limit".into();
                    r.turn.provider_limit = Some(limit.fields.clone());
                } else if let Some(sign) = error.downcast_ref::<NeedsSignIn>() {
                    r.turn.status = "needs_sign_in".into();
                    r.turn.sign_in_reason = serde_json::to_value(sign.state)?
                        .as_str()
                        .map(str::to_owned);
                } else {
                    r.turn.status = "failed".into();
                    r.turn.error = Some(format!("{error:#}").chars().take(1200).collect());
                }
            }
        }
        r.turn.retire_unanswered();
        Ok(r.turn.clone())
    })
}
pub fn cli(args: &[OsString]) -> Result<()> {
    let [action, flag, project, options @ ..] = args else {
        bail!("expected director ACTION --project DIR [--library LIBRARY] [--draft-revision SHA256]");
    };
    ensure!(flag == "--project", "expected --project");
    let mut library = None;
    let mut draft_revision = None;
    for option in options.chunks(2) {
        let [key, value] = option else { bail!("missing Director option value"); };
        match key.to_str() {
            Some("--library") if action == "send" && library.is_none() => library = Some(Path::new(value)),
            Some("--draft-revision") if action == "send" && draft_revision.is_none() => {
                draft_revision = Some(value.to_str().context("invalid proposal revision")?);
            }
            _ => bail!("unexpected or repeated Director option"),
        }
    }
    let project = Path::new(project);
    let input = || -> Result<Value> {
        let mut b = Vec::new();
        std::io::stdin().lock().take(262145).read_to_end(&mut b)?;
        ensure!(b.len() <= 262144, "oversized director request");
        Ok(serde_json::from_slice(&b)?)
    };
    let data = match action.to_str() {
        Some("history") => {
            let snapshot = history_with_diagnostics(project)?;
            println!(
                "{}",
                json!({"ok":true,"stage":"director","data":snapshot.turns,"diagnostics":snapshot.diagnostics})
            );
            return Ok(());
        }
        Some("usage") => usage(project)?,
        Some("send") => {
            let mut v = input()?;
            let mode = v
                .as_object_mut()
                .context("expected Director send request")?
                .remove("mode")
                .map(serde_json::from_value::<Mode>)
                .transpose()?
                .unwrap_or_default();
            let req = serde_json::from_value(v)?;
            let emit = |event: Value| {
                println!("{event}");
                let _ = std::io::stdout().flush();
            };
            json!(match draft_revision {
                Some(revision) => send_for_draft(project, req, mode, library, revision, emit)?,
                None => send_with_library(project, req, mode, library, emit)?,
            })
        }
        Some(a @ ("answer" | "stop" | "mode")) => {
            let v = input()?;
            let id = v["request_id"].as_str().context("missing request_id")?;
            if a == "stop" {
                json!(stop(project, id)?)
            } else if a == "mode" {
                json!(set_mode(
                    project,
                    id,
                    serde_json::from_value(v["mode"].clone()).context("missing mode")?
                )?)
            } else {
                json!(answer(
                    project,
                    id,
                    v["question_id"].as_str().context("missing question_id")?,
                    v["answer"].as_str().context("missing answer")?
                )?)
            }
        }
        _ => bail!("unknown Director operation"),
    };
    println!("{}", json!({"ok":true,"stage":"director","data":data}));
    Ok(())
}
