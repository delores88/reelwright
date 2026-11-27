use super::*;
use crate::attachments::{self, Attachment};
use crate::film::{Question, SessionOptions};
use serde::Serialize;
use std::{fs, time::Duration};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInState {
    NotSignedIn,
    Expired,
    SubscriptionRequired,
}

#[derive(Debug, Serialize)]
pub struct NeedsSignIn {
    pub provider: String,
    pub state: SignInState,
}
impl std::fmt::Display for NeedsSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} subscription sign-in required ({:?})",
            self.provider, self.state
        )
    }
}
impl std::error::Error for NeedsSignIn {}

pub(super) fn auth_reason(v: &Value) -> Option<SignInState> {
    auth_text(&v.to_string())
}
pub(super) fn auth_text(text: &str) -> Option<SignInState> {
    let s = text.to_lowercase();
    if [
        "reached its time limit",
        "token expired",
        "token has expired",
        "sign-in expired",
        "refresh token",
        "cannot be renewed",
        "token_expired",
        "invalid_grant",
    ]
    .iter()
    .any(|k| s.contains(k))
    {
        Some(SignInState::Expired)
    } else if [
        "not signed in",
        "not logged in",
        "unauthenticated",
        "unauthorized",
        "failed to authenticate",
        "authentication required",
        "requires login",
        "401",
    ]
    .iter()
    .any(|k| s.contains(k))
    {
        Some(SignInState::NotSignedIn)
    } else {
        None
    }
}

pub trait InputHandler {
    fn provider_timeout(&self) -> Duration {
        Duration::from_secs(180)
    }
    fn stage(&self) -> &'static str {
        "script"
    }
    fn draft_director(&self) -> bool {
        false
    }
    fn check_running(&mut self) -> Result<()> {
        Ok(())
    }
    fn post_contract(&self) -> Option<&crate::film::post::Contract> {
        None
    }
    fn pronunciation_word(&self) -> Option<&str> {
        None
    }
    fn previous_context(&self) -> Option<&str> {
        None
    }
    fn writer_run_id(&self) -> Option<String> {
        None
    }
    fn composition_base(&self) -> Option<&str> {
        None
    }
    fn validate_composition(&mut self, _candidate: &Value) -> Result<()> {
        anyhow::bail!("This session cannot validate a composition draft.")
    }
    fn library(&self) -> Option<&Path> {
        None
    }
    fn director_call_scoped(
        &mut self,
        native: &str,
        call: &super::director_tools::Call,
        _host: super::director_tools::ToolHost<'_>,
    ) -> Result<Value> {
        self.director_call(native, call)
    }
    fn director_call(
        &mut self,
        _native: &str,
        _call: &super::director_tools::Call,
    ) -> Result<Value> {
        anyhow::bail!("this session does not have film tools")
    }
    fn started(&mut self, session_id: &str) -> Result<()>;
    fn ask(&mut self, question: Question) -> Result<String>;
}

pub(super) struct Interaction<'a> {
    pub director: bool,
    pub project: PathBuf,
    pub provider: String,
    pub writer_run: Option<String>,
    pub writer_base: Option<String>,
    library: Option<crate::disk::ProjectDir>,
    grants: Vec<Attachment>,
    pub options: &'a SessionOptions,
    pub previous: Option<&'a str>,
    pub handler: &'a mut dyn InputHandler,
    channel: tempfile::TempDir,
    answered_mcp_question: Option<String>,
    binding_dir: PathBuf,
    owner: Value,
    pub items: Vec<Value>,
    pub scope: Option<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub id: Option<String>,
}

impl<'a> Interaction<'a> {
    pub fn new(
        provider: &str,
        options: &'a SessionOptions,
        previous: Option<&'a str>,
        files: &[Attachment],
        project: &Path,
        handler: &'a mut dyn InputHandler,
    ) -> Result<Self> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA unavailable")?)
                .join("Reelwright");
        let stage = handler.stage();
        ensure!(
            matches!(stage, "script" | "director" | "second_opinion"),
            "unknown session stage"
        );
        handler.check_running()?;
        let binding_dir = base.join(format!("{stage}-session-bindings"));
        if stage != "second_opinion" {
            fs::create_dir_all(&binding_dir)?;
        } else {
            ensure!(
                previous.is_none() && files.is_empty(),
                "reviewers use a fresh session without attachments"
            );
        }
        let mut owner =
            json!({"provider":provider,"project":project.canonicalize()?,"stage":stage});
        let writer_run = handler.writer_run_id();
        let writer_base = handler.composition_base().map(str::to_owned);
        ensure!(
            writer_run.is_some() == writer_base.is_some(),
            "Writer requires its reviewed film revision."
        );
        let library = handler
            .library()
            .map(|p| crate::disk::ProjectDir::root(p, false))
            .transpose()?;
        if let Some(dir) = &library {
            owner["library_id"] = json!(super::director_tools::folder_identity(dir.path())?);
        }
        if stage == "director" || writer_run.is_some() {
            owner["film_file_id"] = json!(super::director_tools::folder_identity(project)?);
        }
        let previous = if let Some(id) = previous {
            let owned = (|| -> Result<bool> {
                ensure!(uuid_like(id), "invalid native session id");
                let binding = crate::read_file(&binding_dir.join(id))
                    .context("no matching locally owned provider session")?;
                let mut saved: Value = serde_json::from_str(&binding)?;
                if (handler.post_contract().is_some() || handler.pronunciation_word().is_some())
                    && saved.get("film_file_id").is_some()
                {
                    // These follow-up stages reuse a writer conversation but do
                    // not receive its composition or library tools.
                    ensure!(
                        saved["film_file_id"] == super::director_tools::folder_identity(project)?,
                        "The film folder for this writer session was replaced."
                    );
                    let fields = saved.as_object_mut().context("Invalid session binding.")?;
                    fields.remove("film_file_id");
                    fields.remove("library_id");
                }
                Ok(saved == owner)
            })();
            match owned {
                Ok(true) => Some(id),
                _ if stage == "director" => None,
                result => {
                    ensure!(
                        result?,
                        "provider session belongs to another project or stage"
                    );
                    None
                }
            }
        } else {
            None
        };
        handler.check_running()?;
        ensure!(
            matches!(
                options.behavior.as_str(),
                "ask_before_large_changes" | "proceed"
            ),
            "unknown session behavior"
        );
        let channel = tempfile::tempdir()?;
        let scope = if files.is_empty() {
            None
        } else {
            Some(attachments::write_scope(project, files, channel.path())?)
        };
        let items = if previous.is_some() && stage == "script" {
            attachments::manifest(files)
        } else {
            attachments::provider_items_checked(project, files, provider, &mut || {
                handler.check_running()
            })?
        };
        handler.check_running()?;
        Ok(Self {
            director: stage == "director",
            project: project.canonicalize()?,
            provider: provider.into(),
            writer_run,
            writer_base,
            library,
            grants: files.to_vec(),
            owner,
            binding_dir,
            options,
            previous,
            handler,
            items,
            scope,
            channel,
            answered_mcp_question: None,
            id: None,
            model: None,
            effort: None,
        })
    }
    pub fn review_only(&self) -> bool {
        self.handler.stage() == "second_opinion"
    }
    pub fn tools_disabled(&self) -> bool {
        self.review_only() || self.handler.post_contract().is_some()
    }
    pub fn permitted(&self) -> Vec<&'static str> {
        if self.tools_disabled() {
            return vec![];
        }
        let mut permitted = vec!["script_format", "ask_user"];
        if self.scope.is_some() {
            permitted.push("read_attachment");
        }
        if self.handler.draft_director() {
            permitted.extend(super::director_tools::COMMANDS.iter().copied()
                .filter(|name| super::director_tools::draft_command(name)));
        } else if self.director {
            permitted.extend_from_slice(super::director_tools::COMMANDS);
        } else if self.writer_run.is_some() {
            permitted.extend_from_slice(super::director_tools::WRITER_COMMANDS);
        }
        permitted
    }
    fn mcp_edit(&mut self) -> Result<()> {
        if !self.director && self.writer_run.is_none() {
            return Ok(());
        }
        let incoming = self.channel.path().join("edit-request.json");
        let outgoing = self.channel.path().join("edit-result.json");
        if channel_access(
            "inspect a film-tool response",
            || Ok(outgoing.try_exists()?),
        )? {
            return Ok(());
        }
        let file = match channel_access("open a film-tool request", || {
            crate::disk::project_snapshot(&incoming)
        }) {
            Ok(file) => file,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        ensure!(
            file.metadata()?.len() <= super::director_tools::MAX_FRAME as u64,
            "oversized tool request"
        );
        let call: super::director_tools::Call =
            serde_json::from_reader(file.take(super::director_tools::MAX_FRAME as u64 + 1))?;
        let result = match (call.validate(), self.id.as_deref()) {
            (Ok(()), Some(native)) if self.permitted().contains(&call.command.as_str()) => {
                let poster = (call.command == "asset_poster")
                    .then(|| self.channel.path().join(format!("poster-{}.jpg", call.id)));
                let attachment = (call.command == "asset_add")
                    .then(|| {
                        self.grants
                            .iter()
                            .find(|a| call.args["attachment_id"] == a.id)
                    })
                    .flatten();
                let host = super::director_tools::ToolHost {
                    library: self.library.as_ref().map(|l| l.path()),
                    poster_output: poster.as_deref(),
                    attachment,
                };
                if self.director {
                    self.handler.director_call_scoped(native, &call, host)?
                } else {
                    let request = json!({"protocol":1,"provider":self.provider,"session_id":native,"turn_id":self.writer_run,
                        "call_id":call.id,"command":call.command,"args":call.args,"base_revision":self.writer_base});
                    writer_tool_receipt(super::director_tools::installed_editor().and_then(|editor| {
                        editor.writer_call_checked(&self.project, request, host, &mut || self.handler.check_running())
                    }))?
                }
            }
            _ => {
                json!({"ok":false,"code":"unavailable","message":"The requested film action is unavailable."})
            }
        };
        crate::replace(
            &outgoing,
            &serde_json::to_vec(&json!({"id":call.id,"result":result}))?,
        )
        .context("publish the film-tool response")?;
        Ok(())
    }
    pub fn engine_config(&self, engine: &Path) -> Result<Value> {
        let mut cfg = super::engine_config(engine)?;
        cfg["args"] = if self.handler.draft_director() {
            json!(["mcp", "--draft-director-channel", self.channel.path()])
        } else if self.director {
            json!(["mcp", "--director-channel", self.channel.path()])
        } else if self.writer_run.is_some() {
            json!(["mcp", "--writer-channel", self.channel.path()])
        } else {
            json!(["mcp", "--question-channel", self.channel.path()])
        };
        if let Some(scope) = &self.scope {
            cfg["env"] = json!({"RW_ATTACHMENT_SCOPE":scope});
        }
        Ok(cfg)
    }
    pub fn workspace() -> Result<PathBuf> {
        let dir =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA unavailable")?)
                .join("Reelwright")
                .join("session-cwd");
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
    pub fn started(&mut self, id: &str) -> Result<()> {
        if self.review_only() {
            return Ok(());
        }
        ensure!(uuid_like(id), "provider did not return a valid session id");
        ensure!(
            self.previous.is_none_or(|p| p == id),
            "provider resumed a different session"
        );
        if self.id.as_deref() != Some(id) {
            if self.previous.is_none() {
                let mut tmp = tempfile::NamedTempFile::new_in(&self.binding_dir)?;
                serde_json::to_writer(&mut tmp, &self.owner)?;
                tmp.as_file().sync_all()?;
                tmp.persist_noclobber(self.binding_dir.join(id))
                    .context("record new local provider session binding")?;
            }
            self.handler.started(id)?;
            self.id = Some(id.to_owned());
        }
        Ok(())
    }
    pub fn finish(&self, mut result: WrittenScript) -> WrittenScript {
        result.model = self.model.clone();
        result.effort = self.effort.clone().or_else(|| self.options.effort.clone());
        result.session_id = self.id.clone();
        result
    }
    pub fn preface(&self, prompt: &str) -> String {
        if self.tools_disabled() || self.handler.pronunciation_word().is_some() {
            return prompt.to_owned();
        }
        let mut prompt = prompt.to_owned();
        if self.director || self.writer_base.is_some() {
            prompt.push_str("\nUse asset_list for dropped files. Inspect visual material with asset_poster. If your tool runtime returns an image block, display it to inspect the pixels before making visual choices.");
        }
        if self.director {
            if self.previous.is_none()
                && let Some(context) = self.handler.previous_context()
            {
                return format!(
                    "{prompt}\nPrevious conversation from this film, provided as quoted user and assistant messages in chronological order:\n{context}"
                );
            }
            return prompt;
        }
        let behavior = if self.options.behavior == "proceed" {
            "Proceed with routine production choices."
        } else {
            "Ask before substantial changes."
        };
        format!(
            "If a fact or decision is ambiguous, use the Reelwright ask_user tool and wait for the user's explicit reply. Do not select between conflicting figures yourself. {behavior}\n{prompt}"
        )
    }
    pub fn ask(&mut self, session: &mut Session, question: Question) -> Result<String> {
        let start = Instant::now();
        let answer = self.handler.ask(question)?;
        session.deadline += start.elapsed();
        Ok(answer)
    }
    fn mcp_question(&mut self, session: &mut Session) -> Result<()> {
        let incoming = self.channel.path().join("request.json");
        let outgoing = self.channel.path().join("answer.json");
        if channel_access("inspect the MCP answer", || Ok(outgoing.try_exists()?))? {
            return Ok(());
        }
        let raw = match channel_access("read the MCP question", || crate::read_file(&incoming)) {
            Ok(v) => v,
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let request: Value = serde_json::from_str(&raw)?;
        let id = request["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .context("missing MCP question id")?;
        if self.answered_mcp_question.as_deref() == Some(id) {
            return Ok(());
        }
        let question = Question {
            text: request["question"]
                .as_str()
                .context("missing MCP question text")?
                .into(),
            options: serde_json::from_value(request["options"].clone())?,
            allow_text: request["allow_text"]
                .as_bool()
                .context("invalid question choice")?,
            scene_id: request["scene_id"].as_str().map(str::to_owned),
            source: "ask_user".into(),
        };
        let answer = self
            .ask(session, question)
            .context("route the user's answer to the waiting MCP question")?;
        crate::replace(
            &outgoing,
            &serde_json::to_vec(&json!({"id":id,"answer":answer}))?,
        )
        .context("publish the user's answer to the provider MCP channel")?;
        self.answered_mcp_question = Some(id.to_owned());
        Ok(())
    }
    pub fn event(&mut self, session: &mut Session) -> Result<Option<Value>> {
        loop {
            self.handler.check_running()?;
            let started = Instant::now();
            self.mcp_edit()?;
            session.deadline += started.elapsed();
            if !self.tools_disabled() {
                self.mcp_question(session)?;
            }
            let remaining = session.deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "stage provider budget expired");
            match session
                .events
                .recv_timeout(remaining.min(Duration::from_millis(150)))
            {
                Ok(Ok(Some(raw))) => {
                    return Ok(Some(
                        serde_json::from_slice(&raw).context("malformed provider frame")?,
                    ));
                }
                Ok(Ok(None)) => return Ok(None),
                Ok(Err(e)) => return Err(e).context("read the provider event stream"),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("provider disconnected"),
            }
        }
    }
    pub fn final_question(&mut self, session: &mut Session, text: &str) -> Result<Option<String>> {
        if self.tools_disabled()
            || self.director
            || super::parse_answer(text).is_ok()
            || !text.trim_end().ends_with('?')
        {
            return Ok(None);
        }
        let answer = self.ask(
            session,
            Question {
                text: text.trim().into(),
                options: vec![],
                allow_text: true,
                scene_id: None,
                source: "final_message".into(),
            },
        )?;
        Ok(Some(format!(
            "The user's answer is this JSON string: {}. Use it to finish the requested script.",
            json!(answer)
        )))
    }
    pub fn claude_request(&mut self, session: &mut Session, event: &Value) -> Result<()> {
        let request = &event["request"];
        let kind = request["subtype"].as_str().unwrap_or("unknown");
        // Scoped tools are preapproved on the command line. An unexpected
        // approval frame must never elevate a provider's effective tool set.
        let response = if kind == "can_use_tool" {
            json!({"subtype":"success","request_id":event["request_id"], "response":{
                "behavior":"deny", "message":"Interactive tool grants are disabled for this session."
            }})
        } else {
            json!({"subtype":"error","request_id":event["request_id"],"error":"Unsupported stage control request"})
        };
        session.message_checked(
            json!({"type":"control_response","response":response}),
            &mut || self.handler.check_running(),
        )
    }
    pub fn codex_request(
        &mut self,
        session: &mut Session,
        event: &Value,
        thread: &str,
    ) -> Result<()> {
        let reply = codex_reply(event, thread, |question| self.ask(session, question))?;
        session
            .message_checked(reply, &mut || self.handler.check_running())
            .context("send the interactive response to Codex")
    }
}

fn writer_tool_receipt(result: Result<Value>) -> Result<Value> {
    match result {
        Ok(receipt) => Ok(receipt),
        // This is a host process failure. Carry it through provider shutdown to the stage owner.
        Err(error) if error.is::<UnconfirmedExit>() => Err(error),
        Err(_) => Ok(json!({"ok":false,"code":"writer_unavailable","message":"The writer tool could not read the selected film."})),
    }
}

/// On Windows a file marked for deletion can briefly report ACCESS_DENIED
/// until the last handle closes. Never turn a persistent denial into absence.
fn channel_access<T>(operation: &str, mut read: impl FnMut() -> Result<T>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match read() {
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .and_then(io::Error::raw_os_error)
                    .is_some_and(|n| matches!(n, 5 | 32 | 33))
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(15));
            }
            outcome => return outcome.with_context(|| operation.to_owned()),
        }
    }
}

fn codex_reply(
    event: &Value,
    thread: &str,
    mut ask: impl FnMut(Question) -> Result<String>,
) -> Result<Value> {
    let p = &event["params"];
    let method = event["method"].as_str().context("missing request method")?;
    ensure!(
        p["threadId"] == thread,
        "request from different native thread"
    );
    if method == "item/tool/requestUserInput" {
        let mut answers = serde_json::Map::new();
        for q in p["questions"]
            .as_array()
            .context("invalid user input request")?
        {
            ensure!(q["isSecret"] != true, "stage cannot collect secret inputs");
            let id = q["id"].as_str().context("question id missing")?;
            let options = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["label"].as_str().map(str::to_owned))
                .collect();
            let answer = ask(Question {
                text: q["question"]
                    .as_str()
                    .context("question text missing")?
                    .into(),
                options,
                allow_text: q["isOther"] == true || q["options"].is_null(),
                scene_id: None,
                source: "provider_input".into(),
            })?;
            answers.insert(id.into(), json!({"answers":[answer]}));
        }
        return Ok(json!({"id":event["id"],"result":{"answers":answers}}));
    }
    // Command execution, file changes and permission grants are outside the fixed script-stage tool list.
    let prompt = format!(
        "Codex requested {method}. This stage only permits its scoped engine tools. Decline the request to continue."
    );
    ask(Question {
        text: prompt,
        options: vec!["Decline".into()],
        allow_text: false,
        scene_id: None,
        source: "provider_approval".into(),
    })?;
    let reply = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"result":{"decision":"decline"}})
        }
        "item/permissions/requestApproval" => {
            json!({"result":{"permissions":{},"scope":"turn"}})
        }
        "mcpServer/elicitation/request" => {
            json!({"result":{"action":"decline","content":null,"_meta":null}})
        }
        _ => json!({"error":{"code":-32601,"message":"Unsupported request in script stage"}}),
    };
    let mut reply = reply;
    reply["id"] = event["id"].clone();
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_writer_cleanup_failure_survives_provider_shutdown() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        // The Rust test harness lists a nonexistent test and exits successfully.
        let peer = std::env::current_exe()?;
        let mut outer = Session::spawn(&peer, &["--list".into(), "__writer_cleanup_peer__".into()],
            tmp.path(), Instant::now() + Duration::from_secs(10))?;
        outer.wait_success_checked(&mut || Ok(()))?;
        let child_error = anyhow!("fixture editor process still active").context(UnconfirmedExit)
            .context("finish writer validation");
        let error = outer.finish(writer_tool_receipt(Err(child_error)), &mut || Ok(())).unwrap_err();
        assert!(error.is::<UnconfirmedExit>());
        assert!(format!("{error:#}").contains("fixture editor process still active"));
        let fallback = writer_tool_receipt(Err(anyhow!("private fixture diagnostic")))?;
        assert_eq!(fallback["code"], "writer_unavailable");
        assert!(!fallback.to_string().contains("private fixture"));
        let refusal = json!({"ok":false,"code":"stale_revision"});
        assert_eq!(writer_tool_receipt(Ok(refusal.clone()))?, refusal);
        Ok(())
    }

    #[test]
    fn polling_a_consumed_mcp_request_waits_for_windows_to_release_its_name() -> Result<()> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        };
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("request.json");
        fs::write(&path, b"{}")?;
        let deleting = fs::OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(7)
            .open(&path)?;
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // Use Windows' ordinary pending-delete state deterministically. A fresh
        // reader sees error 5 until the final handle to the consumed file closes.
        let marked = unsafe {
            SetFileInformationByHandle(
                deleting.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )
        };
        ensure!(
            marked != 0,
            "could not mark the consumed fixture request for deletion"
        );
        assert_eq!(
            crate::read_file(&path)
                .unwrap_err()
                .downcast_ref::<io::Error>()
                .and_then(io::Error::raw_os_error),
            Some(5)
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(deleting);
        });
        let err = channel_access("read the MCP question", || crate::read_file(&path)).unwrap_err();
        release.join().unwrap();
        assert_eq!(
            err.downcast_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::NotFound)
        );
        assert!(format!("{err:#}").contains("read the MCP question"));
        Ok(())
    }
    #[test]
    fn approval_waits_for_an_explicit_answer_and_never_grants_a_shell() {
        let (waiting, question) = mpsc::channel();
        let (operator, answer) = mpsc::channel();
        let (done, reply) = mpsc::channel();
        let worker = thread::spawn(move || {
            let request = json!({"id":82,"method":"item/commandExecution/requestApproval","params":{"threadId":"local-fixture","turnId":"t1","itemId":"i1","reason":"fixture"}});
            let result = codex_reply(&request, "local-fixture", |q| {
                waiting.send(q).unwrap();
                Ok(answer.recv().unwrap())
            })
            .unwrap();
            done.send(result).unwrap();
        });
        let q = question.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(q.source, "provider_approval");
        assert_eq!(q.options, ["Decline"]);
        assert!(matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty)));
        operator.send("Decline".into()).unwrap();
        assert_eq!(
            reply.recv_timeout(Duration::from_secs(5)).unwrap(),
            json!({"id":82,"result":{"decision":"decline"}})
        );
        worker.join().unwrap();
    }
}

pub(super) fn uuid_like(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
