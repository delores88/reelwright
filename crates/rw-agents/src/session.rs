use super::{Provider, SCRIPT_SCHEMA, windows_job::OwnedProcess};
use anyhow::{Context, Result, anyhow, ensure};
use interactive::Interaction;
use serde_json::{Value, json};
pub mod director_tools;
#[path = "harness/mod.rs"]
pub mod harness;
pub mod pixabay;
mod interactive;
mod provider_limit;
pub use interactive::{InputHandler, NeedsSignIn, SignInState};
pub use provider_limit::{LimitFields, ProviderLimit};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const LINE_LIMIT: u64 = 1024 * 1024;
const OUTPUT_LIMIT: u64 = 8 * LINE_LIMIT;

/// Variables a parent Claude Code, Claude Desktop or Agent SDK session sets for its own
/// children (session ids, messaging socket, host-managed sign-in refresh, entrypoint).
/// A provider that inherits them acts as that host's child. On Nov 26 2026 a script stage
/// started from inside a Claude Desktop session left Claude Code's sign-in file blanked.
/// Reelwright's provider is always a standalone, subscription-signed-in process. The
/// Git Bash path is a user setting Claude Code needs on Windows, so it stays.
fn host_session_variable(key: &str) -> bool {
    if key.starts_with("CODEX_") {
        return key != "CODEX_HOME";
    }
    key != "CLAUDE_CODE_GIT_BASH_PATH"
        && (matches!(key, "CLAUDECODE" | "CLAUDE_PID" | "CLAUDE_EFFORT")
            || key.starts_with("CLAUDE_CODE_")
            || key.starts_with("CLAUDE_AGENT_SDK_")
            || key.starts_with("CLAUDE_PREVIEW_")
            || key.starts_with("ANTHROPIC_"))
}

// Adapted from CodaClauda's subscription_environment; the filter never examines values.
pub(crate) fn subscription_environment() -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<_, _> = std::env::vars_os()
        .filter(|(key, _)| {
            let key = key.to_string_lossy().to_ascii_uppercase();
            !host_session_variable(&key)
                && !matches!(
                    key.as_str(),
                    "OPENAI_API_KEY"
                        | "CODEX_API_KEY"
                        | "ANTHROPIC_API_KEY"
                        | "ANTHROPIC_AUTH_TOKEN"
                        | "ANTHROPIC_BASE_URL"
                        | "OPENAI_BASE_URL"
                        | "CLAUDE_CODE_OAUTH_TOKEN"
                        | "CLAUDE_CODE_API_KEY_HELPER_TTL_MS"
                        | "CLAUDE_CODE_USE_BEDROCK"
                        | "CLAUDE_CODE_USE_VERTEX"
                        | "CLAUDE_CODE_USE_FOUNDRY"
                        | "CLAUDE_CODE_SIMPLE"
                        | "CLAUDE_CODE_SAFE_MODE"
                        | "CLAUDE_CODE_RESUME_INTERRUPTED_TURN"
                        | "CODACLAUDA_CAPABILITY"
                        | "CLAUDACODA_SESSION_CAPABILITY"
                        | "RW_ATTACHMENT_SCOPE"
                )
        })
        .collect();
    env.insert("DISABLE_AUTOUPDATER".into(), "1".into());
    env.insert("DISABLE_INSTALLATION_CHECKS".into(), "1".into());
    env
}

pub(crate) struct Session {
    child: OwnedProcess,
    input: Option<SyncSender<Vec<u8>>>,
    written: Receiver<io::Result<()>>,
    events: Receiver<Result<Option<Vec<u8>>>>,
    deadline: Instant,
    stderr_auth: Arc<Mutex<Option<SignInState>>>,
}

#[derive(Debug)]
pub(crate) struct UnconfirmedExit;

impl std::fmt::Display for UnconfirmedExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not confirm that the owned provider process tree stopped")
    }
}

impl Session {
    pub(crate) fn close_input(&mut self) {
        self.input.take();
    }
    pub(crate) fn spawn(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        deadline: Instant,
    ) -> Result<Self> {
        Self::spawn_bounded(exe, args, cwd, deadline, false)
    }
    fn spawn_bounded(
        exe: &Path,
        args: &[OsString],
        cwd: &Path,
        deadline: Instant,
        visual_tools: bool,
    ) -> Result<Self> {
        Self::spawn_environment(exe, args, cwd, deadline, visual_tools, &subscription_environment())
    }
    fn spawn_environment(
        exe: &Path, args: &[OsString], cwd: &Path, deadline: Instant, visual_tools: bool,
        environment: &BTreeMap<OsString, OsString>,
    ) -> Result<Self> {
        ensure!(
            exe.is_absolute()
                && exe.is_file()
                && exe
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "expected absolute native .exe path"
        );
        let mut child = OwnedProcess::spawn(exe, args, cwd, environment)?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stderr = child.stderr.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let stderr_auth = Arc::new(Mutex::new(None));
        let reason = stderr_auth.clone();
        thread::spawn(move || {
            // Keep only a classified sign-in state. Diagnostic text isn't logged or persisted.
            let mut block = [0u8; 2048];
            let mut tail = Vec::new();
            while let Ok(n) = stderr.read(&mut block) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&block[..n]);
                if let Some(state) = interactive::auth_text(&String::from_utf8_lossy(&tail))
                    && let Ok(mut current) = reason.lock()
                    && !matches!(*current, Some(SignInState::Expired))
                {
                    *current = Some(state);
                }
                let keep = tail.len().saturating_sub(120);
                tail.drain(..keep);
            }
        });
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(1);
        let (report, written) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for frame in writes {
                let result = stdin.write_all(&frame).and_then(|_| stdin.flush());
                let failed = result.is_err();
                if report.send(result).is_err() || failed {
                    break;
                }
            }
        });
        let (send, events) = mpsc::sync_channel(8);
        // Some provider versions echo the MCP image block in an item-completed
        // event. Allow one bounded base64 poster and its enclosing JSON.
        let line_limit = if visual_tools {
            director_tools::MAX_POSTER.div_ceil(3) as u64 * 4 + LINE_LIMIT
        } else {
            LINE_LIMIT
        };
        let output_limit = if visual_tools { 8 * line_limit } else { OUTPUT_LIMIT };
        thread::spawn(move || {
            let mut total = 0;
            loop {
                let mut frame = Vec::new();
                let result = (|| -> Result<_> {
                    let n = (&mut stdout)
                        .take(line_limit + 1)
                        .read_until(b'\n', &mut frame)? as u64;
                    if n == 0 {
                        return Ok(None);
                    }
                    total += n;
                    ensure!(
                        n <= line_limit && total <= output_limit,
                        "provider exceeded output budget"
                    );
                    Ok(Some(frame))
                })();
                let done = !matches!(result, Ok(Some(_)));
                if send.send(result).is_err() || done {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            written,
            events,
            deadline,
            stderr_auth,
        })
    }
    fn receive<T>(&self, rx: &Receiver<T>, check: &mut dyn FnMut() -> Result<()>) -> Result<T> {
        loop {
            check()?;
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "provider deadline");
            match rx.recv_timeout(remaining.min(std::time::Duration::from_millis(100))) {
                Ok(value) => return Ok(value),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("provider disconnected"),
            }
        }
    }
    pub(crate) fn send(&self, bytes: Vec<u8>) -> Result<()> {
        self.send_checked(bytes, &mut || Ok(()))
    }
    fn send_checked(&self, bytes: Vec<u8>, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        check()?;
        ensure!(Instant::now() < self.deadline, "stage write deadline");
        self.input
            .as_ref()
            .context("provider input closed")?
            .try_send(bytes)
            .map_err(|_| anyhow!("provider input unavailable"))?;
        self.receive(&self.written, check)??;
        Ok(())
    }
    pub(crate) fn message(&self, value: Value) -> Result<()> {
        self.message_checked(value, &mut || Ok(()))
    }
    fn message_checked(&self, value: Value, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        let mut raw = serde_json::to_vec(&value)?;
        raw.push(b'\n');
        self.send_checked(raw, check)
    }
    pub(crate) fn line(&self) -> Result<Option<Vec<u8>>> {
        self.line_checked(&mut || Ok(()))
    }
    fn line_checked(&self, check: &mut dyn FnMut() -> Result<()>) -> Result<Option<Vec<u8>>> {
        self.receive(&self.events, check)?
    }
    pub(crate) fn event(&self) -> Result<Value> {
        Ok(serde_json::from_slice(
            &self.line()?.context("provider closed before completion")?,
        )?)
    }
    fn rpc_checked(
        &self,
        id: u32,
        method: &str,
        params: Value,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        match self.rpc_reply_checked(id, method, params, check)? {
            Ok(result) => Ok(result),
            Err(_) => anyhow::bail!("app-server rejected {method}"),
        }
    }
    /// As `rpc_checked`, but a refusal from Codex (other than a limit or a sign-in) comes back as
    /// its error object, for the caller to put in words.
    fn rpc_reply_checked(
        &self,
        id: u32,
        method: &str,
        params: Value,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<std::result::Result<Value, Value>> {
        self.message_checked(json!({"id":id,"method":method,"params":params}), check)?;
        loop {
            let event: Value = serde_json::from_slice(
                &self
                    .line_checked(check)?
                    .context("provider closed before completion")?,
            )
            .context("malformed provider frame")?;
            ensure!(
                event.get("method").is_none() || event.get("id").is_none(),
                "unexpected app-server request; stage stopped"
            );
            if event["id"] == id {
                if let Some(error) = event.get("error") {
                    codex_error(error)?;
                    return Ok(Err(error.clone()));
                }
                return event
                    .get("result")
                    .cloned()
                    .context("missing app-server response")
                    .map(Ok);
            }
        }
    }
    /// The provider's exit code once it has exited (waiting up to 2 seconds for it), else None.
    pub(crate) fn exited(&mut self) -> Option<i32> {
        let until = Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match self.child.try_wait() {
                Ok(Some(code)) => return Some(code),
                Ok(None) if Instant::now() < until => thread::sleep(std::time::Duration::from_millis(50)),
                _ => return None,
            }
        }
    }
    pub(crate) fn rpc(&self, id: u32, method: &str, params: Value) -> Result<Value> {
        self.rpc_checked(id, method, params, &mut || Ok(()))
    }
    fn wait_success_checked(&mut self, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        loop {
            if let Some(code) = self.child.try_wait()? {
                ensure!(code == 0, "provider exited with code {code}");
                return Ok(());
            }
            check()?;
            ensure!(Instant::now() < self.deadline, "stage exit deadline");
            thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    fn finish<T>(&mut self, out: Result<T>, check: &mut dyn FnMut() -> Result<()>) -> Result<T> {
        self.close_input();
        let cause = match out {
            Ok(value) => match self.wait_success_checked(check) {
                Ok(()) => return Ok(value),
                Err(e) => e,
            },
            Err(cause) => cause,
        };
        if let Err(cleanup) = self.terminate_and_wait() {
            return Err(cleanup
                .context(format!("The provider session failed ({cause:#}) and cleanup failed"))
                .context(UnconfirmedExit));
        }
        Err(cause)
    }
    fn terminate_and_wait(&mut self) -> Result<()> {
        if self.child.idle()? {
            return Ok(());
        }
        self.child.terminate().context("terminate the owned provider process tree")?;
        let end = Instant::now() + std::time::Duration::from_secs(5);
        while !self.child.idle()? {
            ensure!(
                Instant::now() < end,
                "owned provider did not exit after termination"
            );
            thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(())
    }
}

fn codex_error(error: &Value) -> Result<()> {
    if let Some(limit) = ProviderLimit::error("codex", error) {
        return Err(limit.into());
    }
    if let Some(state) = interactive::auth_reason(error) {
        return Err(NeedsSignIn { provider: "codex".into(), state }.into());
    }
    Ok(())
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.terminate_and_wait();
    }
}

pub struct Claude {
    pub executable: PathBuf,
    pub engine: PathBuf,
}
pub struct Codex {
    pub executable: PathBuf,
    pub engine: PathBuf,
}

pub struct WrittenScript {
    pub artifact: Value,
    pub tokens: Option<u64>,
    pub attempts: u8,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub session_id: Option<String>,
}

enum ReplyKind {
    LegacyScript,
    SecondOpinion,
    PostText(crate::film::post::Contract),
    Film,
    Composition,
    Director,
    Pronunciation(String),
}

impl ReplyKind {
    fn for_turn(film: bool, input: Option<&Interaction<'_>>) -> Self {
        if let Some(i) = input {
            if let Some(contract) = i.handler.post_contract() { return Self::PostText(contract.clone()); }
            if i.review_only() {
                return Self::SecondOpinion;
            }
            if i.director {
                return Self::Director;
            }
            if i.writer_base.is_some() {
                return Self::Composition;
            }
            if let Some(word) = i.handler.pronunciation_word() {
                return Self::Pronunciation(word.to_owned());
            }
        }
        if film { Self::Film } else { Self::LegacyScript }
    }
}

// Validation feedback goes to another turn of the same isolated session. Provider
// failures are surfaced immediately; only an invalid artifact gets a second turn.
fn write_turns<'a,'b>(
    first: &str,
    kind: ReplyKind,
    input: &mut Option<&'a mut Interaction<'b>>,
    mut turn: impl FnMut(&str, &mut Option<&'a mut Interaction<'b>>) -> Result<(String, Option<u64>)>,
) -> Result<WrittenScript> {
    let mut message = first.to_owned();
    for attempt in 1..=2 {
        let (answer, tokens) = turn(&message, input)?;
        let checked = if matches!(kind, ReplyKind::Director) {
            ensure!(
                !answer.trim().is_empty(),
                "the Director returned an empty reply"
            );
            Ok(Value::String(answer))
        } else {
            parse_answer(&answer).and_then(|v| {
                match &kind {
                    ReplyKind::SecondOpinion => {
                        crate::opinion::Reply::parse(&v)?;
                    }
                    ReplyKind::PostText(contract) => contract.validate(&v)?,
                    ReplyKind::Film => super::film::validate(&v)?,
                    ReplyKind::Composition => {
                        super::film::validate_envelope_shape(&v)?;
                        input.as_deref_mut().context("Missing composition writer.")?
                            .handler.validate_composition(&v)?;
                    }
                    ReplyKind::Pronunciation(word) => {
                        super::film::check_candidates(word, &v)?;
                    }
                    _ => (),
                }
                Ok(v)
            })
        };
        match checked {
            Ok(artifact) => {
                return Ok(WrittenScript {
                    artifact,
                    tokens,
                    attempts: attempt,
                    model: None,
                    effort: None,
                    session_id: None,
                });
            }
            Err(e) if e.is::<UnconfirmedExit>() => return Err(e),
            Err(e)
                if matches!(kind, ReplyKind::Film | ReplyKind::Composition | ReplyKind::Pronunciation(_) | ReplyKind::PostText(_))
                    && attempt == 1 =>
            {
                let problem = format!("{e:#}").chars().take(2000).collect::<String>();
                let prefix = if matches!(kind, ReplyKind::PostText(_)) {
                    "The destination or field selection did not match the post request."
                } else if matches!(kind, ReplyKind::Pronunciation(_)) {
                    "The pronunciation validator rejected the candidates."
                } else {
                    "The local film validator rejected the last script."
                };
                message = format!(
                    "{prefix} Correct the following validation error and return the complete JSON object. Validation error: {problem}"
                );
            }
            Err(e) => return Err(e.context("script validation failed")),
        }
    }
    unreachable!("each final attempt returns")
}

fn engine_config(engine: &Path) -> Result<Value> {
    ensure!(
        engine.is_absolute()
            && engine.is_file()
            && engine
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
        "expected a native MCP engine"
    );
    Ok(json!({"command":engine,"args":["mcp"]}))
}

pub(crate) fn check_claude(exe: &Path, cwd: &Path, deadline: Instant) -> Result<()> {
    check_claude_checked(exe, cwd, deadline, &mut || Ok(()))
}
fn check_claude_checked(
    exe: &Path,
    cwd: &Path,
    deadline: Instant,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    check()?;
    let args = ["--restricted", "auth", "status"].map(OsString::from);
    let probe = Session::spawn(exe, &args, cwd, deadline)?;
    check_claude_status(probe, check)
}
fn check_claude_status(mut probe: Session, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    probe.close_input();
    let mut raw = Vec::new();
    while let Some(line) = probe.line_checked(check)? {
        raw.extend(line);
    }
    let status: Value = match serde_json::from_slice(&raw) {
        Ok(status) => status,
        Err(e) => {
            if let Some(state) = probe
                .stderr_auth
                .lock()
                .ok()
                .and_then(|v| *v)
                .or_else(|| interactive::auth_text(&String::from_utf8_lossy(&raw)))
            {
                return Err(NeedsSignIn {
                    provider: "claude".into(),
                    state,
                }
                .into());
            }
            return Err(anyhow!(e).context("provider subscription status unavailable"));
        }
    };
    if status["loggedIn"] != true || status["authMethod"] != "claude.ai" {
        let state = probe
            .stderr_auth
            .lock()
            .ok()
            .and_then(|v| *v)
            .or_else(|| interactive::auth_reason(&status))
            .unwrap_or(if status["loggedIn"] == true {
                SignInState::SubscriptionRequired
            } else {
                SignInState::NotSignedIn
            });
        return Err(NeedsSignIn {
            provider: "claude".into(),
            state,
        }
        .into());
    }
    probe.wait_success_checked(check)
}

/// How Reelwright starts Codex's `app-server` for the writer, the Director, the second opinion,
/// the sign-in check and the model menu: one routine, so they all start it the same way. (A film
/// chat starts it without `--no-daemon` and with its own start-up limits, harness/codex.rs.)
pub(crate) struct CodexStart<'a> {
    pub(crate) exe: &'a Path,
    /// Codex's arguments, `--no-daemon` first: the app-server alone, never a shared background Codex.
    pub(crate) args: &'a [OsString],
    pub(crate) cwd: &'a Path,
    pub(crate) deadline: Instant,
    pub(crate) visual_tools: bool,
}

impl CodexStart<'_> {
    pub(crate) fn spawn(&self) -> Result<Session> {
        Session::spawn_bounded(self.exe, self.args, self.cwd, self.deadline, self.visual_tools)
    }
    /// Codex's answer to `initialize`, in the session `spawn` gave. Codex 0.153 has no
    /// `--no-daemon` (its app-server never uses the shared daemon unless asked): it refuses the
    /// option and closes with exit code 2. It is then started again without the option, in
    /// `session`'s place, so the writer and the checks work on that Codex as the film chat does.
    pub(crate) fn initialize(
        &self,
        session: &mut Session,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let init = json!({"clientInfo":{"name":"reelwright","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}});
        if let Err(e) = session.rpc_checked(1, "initialize", init.clone(), check) {
            let Some(plain) = self
                .args
                .split_first()
                .filter(|(first, _)| first.as_os_str() == "--no-daemon")
                .map(|(_, rest)| rest)
            else {
                return Err(e);
            };
            if session.exited() != Some(2) {
                return Err(e);
            }
            *session =
                Session::spawn_bounded(self.exe, plain, self.cwd, self.deadline, self.visual_tools)?;
            session.rpc_checked(1, "initialize", init, check)?;
        }
        session.message_checked(json!({"method":"initialized"}), check)
    }
}

pub(crate) fn check_codex(session: &Session) -> Result<()> {
    check_codex_checked(session, &mut || Ok(()))
}
fn check_codex_checked(session: &Session, check: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    let account = session.rpc_checked(2, "account/read", json!({"refreshToken":false}), check)?;
    if account["account"]["type"] != "chatgpt" {
        let state = interactive::auth_reason(&account).unwrap_or(if account["account"].is_null() {
            SignInState::NotSignedIn
        } else {
            SignInState::SubscriptionRequired
        });
        return Err(NeedsSignIn {
            provider: "codex".into(),
            state,
        }
        .into());
    }
    Ok(())
}

/// Check the writer subscription without sending it a model turn. The other
/// subscription is checked by the reviewer's normal session startup.
pub fn check_writer(
    provider: &str,
    exe: &Path,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let cwd = tempfile::tempdir()?;
    let end = Instant::now() + Duration::from_secs(30);
    if provider == "claude" {
        return check_claude_checked(exe, cwd.path(), end, check);
    }
    let args = [
        "--no-daemon",
        "app-server",
        "--listen",
        "stdio://",
        "-c",
        "forced_login_method=\"chatgpt\"",
        "-c",
        "model_provider=\"openai\"",
    ]
    .map(OsString::from);
    let start = CodexStart { exe, args: &args, cwd: cwd.path(), deadline: end, visual_tools: false };
    let mut session = start.spawn()?;
    start.initialize(&mut session, check)?;
    check_codex_checked(&session, check)
}

impl Provider for Claude {
    fn name(&self) -> &'static str {
        "claude"
    }
    fn generate(&self, prompt: &str, deadline: Instant) -> Result<Value> {
        Ok(self.write_script(prompt, deadline, false)?.artifact)
    }
}

impl Claude {
    pub fn converse(
        &self,
        prompt: &str,
        deadline: Instant,
        options: &crate::film::SessionOptions,
        previous: Option<&str>,
        attachments: &[crate::attachments::Attachment],
        project: &Path,
        handler: &mut dyn InputHandler,
    ) -> Result<WrittenScript> {
        let mut input =
            Interaction::new("claude", options, previous, attachments, project, handler)?;
        let prompt = input.preface(prompt);
        let result = self.run_script(&prompt, deadline, true, Some(&mut input))?;
        Ok(input.finish(result))
    }
    pub fn write_script(
        &self,
        prompt: &str,
        deadline: Instant,
        film: bool,
    ) -> Result<WrittenScript> {
        self.run_script(prompt, deadline, film, None)
    }

    fn run_script(
        &self,
        prompt: &str,
        deadline: Instant,
        film: bool,
        mut input: Option<&mut Interaction<'_>>,
    ) -> Result<WrittenScript> {
        let temp = tempfile::tempdir()?;
        let review_only = input.as_ref().is_some_and(|i| i.review_only());
        let cwd = if input.is_some() && !review_only {
            Interaction::workspace()?
        } else {
            temp.path().into()
        };
        check_claude_checked(&self.executable, &cwd, deadline, &mut || {
            input_check(&mut input)
        })?;
        let mcp = if let Some(i) = input.as_ref().filter(|i| !i.tools_disabled()) {
            json!({"mcpServers":{"reelwright":i.engine_config(&self.engine)?}})
        } else if film {
            json!({"mcpServers":{}})
        } else {
            json!({"mcpServers":{"reelwright":engine_config(&self.engine)?}})
        }
        .to_string();
        let mut grants = match input.as_ref() {
            Some(i) => i.permitted(),
            None if film => Vec::new(),
            None => vec!["script_format"],
        };
        // Preserve Claude's historical writer-tool ordering for existing callers.
        if grants.first() == Some(&"script_format") {
            grants.rotate_left(1);
        }
        let allowed = grants
            .iter()
            .map(|tool| format!("mcp__reelwright__{tool}"))
            .collect::<Vec<_>>()
            .join(",");
        let visual_tools = grants.contains(&"asset_poster");
        let mut args = [
            "-p",
            "--restricted",
            "--strict-mcp-config",
            "--mcp-config",
            &mcp,
            "--tools",
            "",
            "--allowedTools",
            &allowed,
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--disable-slash-commands",
            "--no-chrome",
            "--output-format",
            "stream-json",
            "--verbose",
            "--max-turns",
            if visual_tools { "16" } else { "4" },
        ]
        .map(OsString::from)
        .to_vec();
        if let Some(i) = input.as_ref().filter(|_| !review_only) {
            if let Some(id) = i.previous {
                args.extend(["--resume", id].map(Into::into));
            }
            if let Some(m) = &i.options.model {
                args.extend(["--model".into(), OsString::from(m)]);
            }
            if let Some(e) = &i.options.effort {
                args.extend(["--effort".into(), OsString::from(e)]);
            }
        } else {
            args.push("--no-session-persistence".into());
        }
        if film {
            args.extend(["--input-format", "stream-json"].map(OsString::from));
        }
        let mut session = Session::spawn_bounded(&self.executable, &args, &cwd, deadline, visual_tools)?;
        let mut first = true;
        let reply = ReplyKind::for_turn(film, input.as_deref());
        let output = write_turns(prompt, reply, &mut input, |message, input| {
            let mut message = message.to_string();
            'turn: loop {
                if let Some(i) = input.as_deref_mut() {
                    i.handler.check_running()?;
                }
                if film {
                    let mut blocks = vec![json!({"type":"text","text":message})];
                    if first && let Some(i) = input.as_ref() {
                        blocks.extend(i.items.clone());
                    }
                    first = false;
                    session.message_checked(
                        json!({"type":"user","message":{"role":"user","content":blocks}}),
                        &mut || input_check(input),
                    )?;
                } else {
                    session.send(message.as_bytes().to_vec())?;
                    session.input.take();
                }
                let mut answer = None;
                let mut pending_limit: Option<ProviderLimit> = None;
                loop {
                    let event: Value = if let Some(i) = input.as_deref_mut() {
                        let Some(event) = i.event(&mut session)? else {
                            break;
                        };
                        if let Some(id) = event["session_id"].as_str() {
                            i.started(id)?;
                        }
                        if event["type"] == "system" && event["subtype"] == "init" {
                            i.model = event["model"].as_str().map(str::to_owned);
                            i.effort = event["effort"].as_str().map(str::to_owned);
                        }
                        if event["type"] == "control_request" {
                            i.claude_request(&mut session, &event)?;
                            continue;
                        }
                        event
                    } else {
                        let Some(raw) = session.line()? else { break };
                        serde_json::from_slice(&raw).context("malformed Claude frame")?
                    };
                    if let Some(limit) = ProviderLimit::claude(&event) {
                        if event["type"] == "assistant" {
                            pending_limit = Some(limit);
                            continue;
                        }
                        return Err(limit.fallback(pending_limit).into());
                    }
                    if event["type"] == "result" {
                        if event["is_error"] == true
                            && let Some(limit) = pending_limit.take()
                        {
                            return Err(limit.into());
                        }
                        if event["is_error"] == true
                            && let Some(state) = interactive::auth_reason(&event["result"])
                        {
                            return Err(NeedsSignIn {
                                provider: "claude".into(),
                                state,
                            }
                            .into());
                        }
                        ensure!(
                            event["subtype"] == "success" && event["is_error"] != true,
                            "Claude stage failed ({})",
                            claude_failure(&event)
                        );
                        ensure!(answer.is_none(), "duplicate Claude result");
                        let usage = &event["usage"];
                        let tokens = usage["input_tokens"]
                            .as_u64()
                            .zip(usage["output_tokens"].as_u64())
                            .map(|(input, output)| {
                                input
                                    + output
                                    + usage["cache_creation_input_tokens"].as_u64().unwrap_or(0)
                                    + usage["cache_read_input_tokens"].as_u64().unwrap_or(0)
                            });
                        let result = event["result"].as_str().context("missing Claude result")?;
                        if let Some(i) = input.as_deref_mut()
                            && let Some(next) = i.final_question(&mut session, result)?
                        {
                            message = next;
                            continue 'turn;
                        }
                        answer = Some((result.to_owned(), tokens));
                        if film {
                            break;
                        }
                    }
                }
                if answer.is_none() && let Some(limit) = pending_limit {
                    return Err(limit.into());
                }
                return answer.context("Claude did not return a final result");
            }
        });
        session.finish(output, &mut || input_check(&mut input))
    }
}

fn input_check(input: &mut Option<&mut Interaction<'_>>) -> Result<()> {
    if let Some(i) = input.as_deref_mut() {
        i.handler.check_running()?;
    }
    Ok(())
}
fn claude_failure(event: &Value) -> &'static str {
    match event["subtype"].as_str() {
        Some("error_max_turns") => return "turn budget",
        Some("error_max_budget_usd") => return "provider budget",
        _ => {}
    }
    let detail = event["result"].to_string().to_ascii_lowercase();
    for (needles, label) in [
        (
            &[
                "rate limit",
                "rate_limit",
                "usage limit",
                "hit your limit",
                "out of extra usage",
                "usage cap",
                "429",
            ][..],
            "provider throttling",
        ),
        (
            &[
                "not logged in",
                "authentication",
                "unauthorized",
                "401",
                "invalid api key",
            ][..],
            "provider authentication",
        ),
        (&["403", "permission denied"][..], "provider access denied"),
        (
            &["overloaded", "529", "503", "temporarily unavailable"][..],
            "provider unavailable",
        ),
        (
            &[
                "network",
                "connect",
                "socket",
                "unreachable",
                "timed out",
                "certificate",
            ][..],
            "provider connection",
        ),
        (
            &["model", "not found", "404"][..],
            "provider model unavailable",
        ),
    ] {
        if needles.iter().any(|n| detail.contains(n)) {
            return label;
        }
    }
    "provider reported an unsuccessful result"
}

fn parse_answer(text: &str) -> Result<Value> {
    let trimmed = text.trim();
    let contents = trimmed
        .strip_prefix("```json")
        .and_then(|body| body.strip_suffix("```"))
        .unwrap_or(trimmed);
    serde_json::from_str(contents.trim()).context("provider result is not a JSON artifact")
}

impl Provider for Codex {
    fn name(&self) -> &'static str {
        "codex"
    }
    fn generate(&self, prompt: &str, deadline: Instant) -> Result<Value> {
        Ok(self.write_script(prompt, deadline, false)?.artifact)
    }
}

fn check_mcp_scope(servers: &Value, permitted: &[&str]) -> Result<()> {
    ensure!(
        servers["nextCursor"].is_null(),
        "MCP scope mismatch: incomplete inventory"
    );
    let entries = servers["data"]
        .as_array()
        .context("missing MCP inventory")?;
    let mut engine_seen = false;
    for server in entries {
        if server["runtimeStatus"] == "disabled" {
            continue;
        }
        ensure!(
            !permitted.is_empty()
                && !engine_seen
                && server["name"] == "reelwright"
                && server["runtimeStatus"] == "connected"
                && server["pluginId"].is_null()
                && server["httpOrigin"].is_null()
                && server["environmentId"].is_null()
                && server["serverInfo"]["name"] == "rw-agent-mcp"
                && server["toolsError"].is_null(),
            "MCP scope mismatch: unexpected server or unconfirmed local engine; refusing model turn"
        );
        let catalog = server["tools"]
            .as_object()
            .context("MCP scope mismatch: missing tool catalog")?;
        ensure!(
            catalog.len() == permitted.len()
                && permitted
                    .iter()
                    .all(|name| catalog.get(*name).is_some_and(|tool| tool["name"] == *name)),
            "MCP scope mismatch: effective engine tools differ from this stage; refusing model turn"
        );
        engine_seen = true;
    }
    ensure!(
        engine_seen == !permitted.is_empty(),
        "MCP scope mismatch: missing local engine"
    );
    Ok(())
}

impl Codex {
    pub fn converse(
        &self,
        prompt: &str,
        deadline: Instant,
        options: &crate::film::SessionOptions,
        previous: Option<&str>,
        attachments: &[crate::attachments::Attachment],
        project: &Path,
        handler: &mut dyn InputHandler,
    ) -> Result<WrittenScript> {
        let mut input =
            Interaction::new("codex", options, previous, attachments, project, handler)?;
        let prompt = input.preface(prompt);
        let result = self.run_script(&prompt, deadline, true, Some(&mut input))?;
        Ok(input.finish(result))
    }
    pub fn write_script(
        &self,
        prompt: &str,
        deadline: Instant,
        film: bool,
    ) -> Result<WrittenScript> {
        self.run_script(prompt, deadline, film, None)
    }

    fn run_script(
        &self,
        prompt: &str,
        deadline: Instant,
        film: bool,
        mut input: Option<&mut Interaction<'_>>,
    ) -> Result<WrittenScript> {
        let temp = tempfile::tempdir()?;
        let review_only = input.as_ref().is_some_and(|i| i.review_only());
        let cwd = if input.is_some() && !review_only {
            Interaction::workspace()?
        } else {
            temp.path().into()
        };
        if !film || input.as_ref().is_some_and(|i| !i.tools_disabled()) {
            engine_config(&self.engine)?;
        }
        let mut args: Vec<_> = ["--no-daemon", "app-server", "--listen", "stdio://"]
            .map(OsString::from)
            .into();
        let mut config = vec![
            "forced_login_method=\"chatgpt\"".to_owned(),
            "model_provider=\"openai\"".into(),
            "approval_policy=\"never\"".into(),
            "sandbox_mode=\"read-only\"".into(),
            "web_search=\"disabled\"".into(),
            "project_doc_max_bytes=0".into(),
            "mcp_servers={}".into(),
            format!(
                "mcp_servers.reelwright.command={}",
                serde_json::to_string(&self.engine)?
            ),
            "mcp_servers.reelwright.args=[\"mcp\"]".into(),
            "mcp_servers.reelwright.required=true".into(),
            "mcp_servers.reelwright.enabled_tools=[\"script_format\"]".into(),
            "mcp_servers.reelwright.tools.script_format.approval_mode=\"approve\"".into(),
            "features.code_mode={enabled=true,excluded_tool_namespaces=[\"functions\"]}".into(),
            "features.code_mode_only=true".into(),
        ];
        let permitted = match input.as_ref() {
            Some(i) => i.permitted(),
            None if film => Vec::new(),
            None => vec!["script_format"],
        };
        if let Some(i) = input.as_ref().filter(|i| !i.tools_disabled()) {
            let spec = i.engine_config(&self.engine)?;
            config.push(format!("mcp_servers.reelwright.args={}", spec["args"]));
            config.push(format!(
                "mcp_servers.reelwright.enabled_tools={}",
                json!(permitted)
            ));
            config.push("mcp_servers.reelwright.tool_timeout_sec=604800".into());
            for tool in &permitted {
                config.push(format!(
                    "mcp_servers.reelwright.tools.{tool}.approval_mode=\"approve\""
                ));
            }
            if let Some(scope) = &i.scope {
                config.push(format!(
                    "mcp_servers.reelwright.env.RW_ATTACHMENT_SCOPE={}",
                    serde_json::to_string(scope)?
                ));
            }
            if let Some(e) = &i.options.effort {
                config.push(format!(
                    "model_reasoning_effort={}",
                    serde_json::to_string(e)?
                ));
            }
        } else if film {
            config.push("mcp_servers.reelwright.enabled=false".into());
            config.push("mcp_servers.reelwright.required=false".into());
        }
        for feature in [
            "shell_tool",
            "multi_agent",
            "multi_agent_v2",
            "plugins",
            "apps",
            "hooks",
            "goals",
            "memories",
            "remote_plugin",
            "skill_mcp_dependency_install",
            "skill_search",
            "view_image",
            "browser_use",
            "computer_use",
            "image_generation",
            "workspace_dependencies",
            "tool_suggest",
            "in_app_local_automation",
        ] {
            config.push(format!("features.{feature}=false"));
        }
        for item in config {
            args.extend([OsString::from("-c"), item.into()]);
        }
        input_check(&mut input)?;
        let visual_tools = input.as_ref().is_some_and(|i| i.permitted().contains(&"asset_poster"));
        let start = CodexStart { exe: &self.executable, args: &args, cwd: &cwd, deadline, visual_tools };
        let mut session = start.spawn()?;
        let result = (|| -> Result<WrittenScript> {
            start.initialize(&mut session, &mut || input_check(&mut input))?;
            check_codex_checked(&session, &mut || input_check(&mut input))?;
            // Local user/server configuration may declare extra MCP services. Override each one for
            // this thread without touching user configuration or inspecting endpoint credentials.
            let inventory = session.rpc_checked(
                7,
                "mcpServerStatus/list",
                json!({"detail":"toolsAndAuthOnly","limit":100}),
                &mut || input_check(&mut input),
            )?;
            ensure!(
                inventory["nextCursor"].is_null(),
                "MCP configuration too large to isolate"
            );
            let mut overrides = serde_json::Map::new();
            for entry in inventory["data"]
                .as_array()
                .context("missing MCP inventory")?
            {
                let name = entry["name"].as_str().context("invalid MCP server name")?;
                if permitted.is_empty() || name != "reelwright" {
                    ensure!(
                        !name.is_empty()
                            && name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                        "unsupported MCP server name"
                    );
                    overrides.insert(format!("mcp_servers.{name}.enabled"), json!(false));
                }
            }
            if !permitted.is_empty() {
                let spec = match input.as_ref() {
                    Some(i) => i.engine_config(&self.engine)?,
                    None => engine_config(&self.engine)?,
                };
                for key in ["command", "args", "env"] {
                    if let Some(value) = spec.get(key) {
                        overrides.insert(format!("mcp_servers.reelwright.{key}"), value.clone());
                    }
                }
                overrides.insert("mcp_servers.reelwright.enabled".into(), json!(true));
                overrides.insert(
                    "mcp_servers.reelwright.enabled_tools".into(),
                    json!(permitted),
                );
            }
            let director = input.as_ref().is_some_and(|i| i.director);
            let instructions = if input.as_ref().is_some_and(|i| i.handler.post_contract().is_some()) {
                "Draft destination-specific copy from the quoted film snapshot using the requested JSON fields."
            } else if review_only {
                "Review the supplied script snapshot and return only the requested findings JSON."
            } else if director {
                "You are the film Director. Discuss production choices with the user in plain language. Use ask_user when you need a blocking decision."
            } else if input.as_ref().is_some_and(|i| i.writer_run.is_some()) {
                "Compose an editable film from the brief and the indexed media. Inspect asset posters, use the requested silent, live-audio or narrated spans, and return the complete draft JSON."
            } else {
                "You write narration scripts. Use the supplied data and output contract. Return the requested JSON."
            };
            let mut setup = json!({"config":overrides,"cwd":cwd,"sandbox":"read-only","approvalPolicy":"never","baseInstructions":instructions});
            if let Some(m) = input.as_ref().and_then(|i| i.options.model.as_ref()) {
                setup["model"] = json!(m);
            }
            let method = if let Some(id) = input.as_ref().and_then(|i| i.previous) {
                setup["threadId"] = json!(id);
                "thread/resume"
            } else {
                setup["ephemeral"] = json!(input.is_none() || review_only);
                "thread/start"
            };
            let thread = session.rpc_checked(3, method, setup, &mut || input_check(&mut input))?;
            let tid = thread["thread"]["id"]
                .as_str()
                .context("missing thread ID")?;
            if let Some(i) = input.as_deref_mut() {
                i.started(tid)?;
                i.model = thread["model"].as_str().map(str::to_owned);
                i.effort = thread["reasoningEffort"].as_str().map(str::to_owned);
            }
            let servers = session.rpc_checked(
                4,
                "mcpServerStatus/list",
                json!({"threadId":tid,"detail":"full","limit":100}),
                &mut || input_check(&mut input),
            )?;
            check_mcp_scope(&servers, &permitted)?;
            let mut total_tokens = None;
            let mut first = true;
            let reply = ReplyKind::for_turn(film, input.as_deref());
            write_turns(prompt, reply, &mut input, |message, input| {
                let mut message = message.to_owned();
                'turn: loop {
                    if let Some(i) = input.as_deref_mut() {
                        i.handler.check_running()?;
                    }
                    let mut items = vec![json!({"type":"text","text":message})];
                    if first && let Some(i) = input.as_ref() {
                        items.extend(i.items.clone());
                    }
                    first = false;
                    let mut params = json!({"threadId":tid,"input":items});
                    if let Some(i) = input.as_ref() {
                        if let Some(m) = &i.options.model {
                            params["model"] = json!(m);
                        }
                        if let Some(e) = &i.options.effort {
                            params["effort"] = json!(e);
                        }
                    }
                    if !film {
                        params["outputSchema"] = serde_json::from_str(SCRIPT_SCHEMA)?;
                    }
                    let mut early_events = VecDeque::new();
                    let turn = if let Some(i) = input.as_deref_mut() {
                        session.message_checked(
                            json!({"id":5,"method":"turn/start","params":params}),
                            &mut || i.handler.check_running(),
                        )?;
                        loop {
                            let event = i
                                .event(&mut session)?
                                .context("provider closed before turn startup")?;
                            if event.get("method").is_some() && event.get("id").is_some() {
                                i.codex_request(&mut session, &event, tid)?;
                            } else if event["id"] == 5 {
                                if let Some(error) = event.get("error") {
                                    codex_error(error)?;
                                    anyhow::bail!(
                                        "provider rejected the selected model or turn configuration"
                                    );
                                }
                                break event["result"].clone();
                            } else {
                                early_events.push_back(event);
                            }
                        }
                    } else {
                        session.rpc(5, "turn/start", params)?
                    };
                    let turn_id = turn["turn"]["id"].as_str().context("missing turn ID")?;
                    let mut answer = None;
                    let mut pending_limit: Option<ProviderLimit> = None;
                    loop {
                        let event = if let Some(event) = early_events.pop_front() {
                            event
                        } else if let Some(i) = input.as_deref_mut() {
                            let Some(ev) = i.event(&mut session)? else {
                                if let Some(limit) = pending_limit { return Err(limit.into()); }
                                anyhow::bail!("provider closed before completion");
                            };
                            if ev.get("id").is_some() {
                                i.codex_request(&mut session, &ev, tid)?;
                                continue;
                            }
                            ev
                        } else {
                            let Some(raw) = session.line()? else {
                                if let Some(limit) = pending_limit { return Err(limit.into()); }
                                anyhow::bail!("provider closed before completion");
                            };
                            serde_json::from_slice(&raw).context("malformed provider frame")?
                        };
                        ensure!(
                            event.get("id").is_none(),
                            "unexpected app-server request; stage stopped"
                        );
                        let p = &event["params"];
                        if p["threadId"] != tid {
                            continue;
                        }
                        match event["method"].as_str() {
                            Some("error") if p["turnId"] == turn_id && p["willRetry"] != true => {
                                // Some versions follow the detailed notification with a generic
                                // failed turn. Use the terminal details when both carry a reset.
                                pending_limit = ProviderLimit::error("codex", &p["error"]).or(pending_limit);
                            }
                            Some("thread/tokenUsage/updated")
                                if !director || p["turnId"] == turn_id =>
                            {
                                let usage = if director {
                                    &p["tokenUsage"]["last"]
                                } else {
                                    &p["tokenUsage"]["total"]
                                };
                                total_tokens = usage["totalTokens"].as_u64().or(total_tokens);
                            }
                            Some("item/completed")
                                if p["turnId"] == turn_id
                                    && p["item"]["type"] == "agentMessage" =>
                            {
                                if p["item"]["phase"] != "commentary" {
                                    answer = p["item"]["text"].as_str().map(str::to_owned);
                                }
                            }
                            Some("turn/completed") if p["turn"]["id"] == turn_id => {
                                if p["turn"]["status"] != "completed" {
                                    let error = &p["turn"]["error"];
                                    if let Some(limit) = ProviderLimit::error("codex", error) {
                                        return Err(limit.fallback(pending_limit).into());
                                    }
                                    if let Some(limit) = pending_limit {
                                        return Err(limit.into());
                                    }
                                    codex_error(error)?;
                                    anyhow::bail!("Codex stage did not complete");
                                }
                                let text = answer.context("Codex did not return an artifact")?;
                                if let Some(i) = input.as_deref_mut()
                                    && let Some(next) = i.final_question(&mut session, &text)?
                                {
                                    message = next;
                                    continue 'turn;
                                }
                                return Ok((text, total_tokens));
                            }
                            _ => {}
                        }
                    }
                }
            })
        })();
        session.finish(result, &mut || input_check(&mut input))
    }
}

#[cfg(test)]
mod environment_tests {
    use super::host_session_variable;

    #[test]
    fn host_session_variables_never_reach_the_provider() {
        for key in [
            "CLAUDECODE",
            "CLAUDE_PID",
            "CLAUDE_EFFORT",
            "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
            "CLAUDE_CODE_MESSAGING_SOCKET",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_HOST_SESSION_ID",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_EXECPATH",
            "CODEX_THREAD_ID",
            "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
            "CLAUDE_CODE_ACCOUNT_UUID",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_AGENT_SDK_VERSION",
            "CLAUDE_PREVIEW_CLASSIFIER_FLOOR",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_MODEL",
        ] {
            assert!(host_session_variable(key), "{key} must be removed");
        }
        for key in [
            "CLAUDE_CODE_GIT_BASH_PATH",
            "CLAUDE_CONFIG_DIR",
            "USERPROFILE",
            "PATH",
            "HTTPS_PROXY",
            "CODEX_HOME",
        ] {
            assert!(!host_session_variable(key), "{key} must be kept");
        }
    }
}
