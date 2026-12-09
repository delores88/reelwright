//! Sign in to Claude Code or Codex from Reelwright, with no terminal (0.8.3).
//!
//! The app starts the provider's own sign-in as a child process: the program
//! and environment its sessions use (`film::provider_executable`, the session
//! environment without a host's variables), running `claude auth login
//! --claudeai` or `codex login`. The program opens the browser itself and
//! prints the page's address, which the app offers as "Open the page again".
//! When the browser can't call Claude Code back, it waits for the code the
//! page shows; the app writes the user's own paste to its input.
//!
//! Meanwhile the program's own status (`claude auth status`, `codex login
//! status`) is asked every two seconds, and signed in ends the wait. One
//! sign-in at a time ([`Slot`]). Cancel, the time limit and the app's exit
//! stop the program: it runs in a kill-on-close job that what it starts (the
//! browser) leaves, so the browser stays open.
//!
//! Nothing here asks for, keeps or logs a password, a code or a token. The
//! program's output is read for its address and prompt, in memory, for this
//! sign-in only; a pasted code goes to the program's input and nowhere else,
//! and is wiped once written. The page's address carries the sign-in's state,
//! so it stays here too: the window is only told there is one ([`View::page`]).
use crate::windows_job::OwnedProcess;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Where a sign-in is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The program is starting its sign-in; there is no page yet.
    Starting,
    /// The program opened its sign-in page in the browser and waits for it.
    Waiting,
    /// A pasted code went to the program, which is checking it.
    Checking,
    /// The program's own status says signed in.
    SignedIn,
    /// The program stopped without signing in (`why` says how).
    Stopped,
    /// Nobody approved the page within the time limit; the program was stopped.
    TimedOut,
    /// The user cancelled; the program was stopped.
    Cancelled,
}

/// How a sign-in stopped without signing in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The program never showed a sign-in page.
    NoPage,
    /// The program ended after a pasted code.
    CodeRefused,
    /// The program ended.
    Ended,
}

/// A sign-in as the window shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub provider: &'static str,
    pub phase: Phase,
    pub why: Option<Why>,
    /// The program printed its sign-in page (the provider's own https page), so "Open the page again" works. The
    /// address itself stays here: it carries the sign-in's state, so it is never sent to the window or printed.
    pub page: bool,
    /// The program takes a code pasted from the page (Claude Code does; Codex doesn't).
    pub can_paste: bool,
    /// How many pasted codes the program turned down while it went on waiting.
    pub refused: u32,
    /// The program's own words about the last code it turned down, when they are plain words.
    pub said: Option<String>,
    /// The time limit for the whole sign-in, in seconds.
    pub limit_seconds: u64,
}

impl View {
    /// Still waiting: starting, at the page, or checking a code.
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Waiting | Phase::Checking)
    }
}

/// The provider's program and the commands for its own sign-in and status.
pub struct Cli {
    provider: &'static str,
    exe: PathBuf,
    login: Vec<OsString>,
    status: Vec<OsString>,
    env: BTreeMap<OsString, OsString>,
}

/// Each provider's own sign-in and status commands.
fn commands(provider: &str) -> Result<(&'static str, &'static [&'static str], &'static [&'static str])> {
    Ok(match provider {
        "claude" => ("claude", &["auth", "login", "--claudeai"], &["--restricted", "auth", "status"]),
        "codex" => ("codex", &["login"], &["login", "status"]),
        _ => bail!("unknown provider"),
    })
}

impl Cli {
    /// `claude` or `codex`, found the way the sessions find it, in the sessions' environment.
    pub fn of(provider: &str) -> Result<Self> {
        let (provider, login, status) = commands(provider)?;
        let os = |args: &[&str]| args.iter().map(OsString::from).collect();
        Ok(Self {
            provider,
            exe: crate::film::provider_executable(provider)?,
            login: os(login),
            status: os(status),
            env: crate::session::subscription_environment(),
        })
    }
}

/// How long each part of a sign-in may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For the program to show its sign-in page.
    pub page: Duration,
    /// For the whole sign-in; then the program is stopped.
    pub total: Duration,
    /// How often the program's status is asked.
    pub poll: Duration,
    /// For one status answer.
    pub status: Duration,
    /// For the program to finish by itself once its status says signed in.
    pub finish: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            page: Duration::from_secs(90),
            total: Duration::from_secs(10 * 60),
            poll: Duration::from_secs(2),
            status: Duration::from_secs(30),
            finish: Duration::from_secs(20),
        }
    }
}

/// What a program printed that is kept, at most (its address and prompt come first).
const HEARD_LIMIT: usize = 64 * 1024;

struct State {
    view: View,
    child: Option<OwnedProcess>,
    input: Option<File>,
    heard: String,
    /// The sign-in page the program printed (only for "Open the page again").
    url: Option<String>,
    /// Error output since a code was pasted, up to its next line end.
    line: String,
    pasted: bool,
    /// When the status said signed in while the program still ran.
    signed_at: Option<Instant>,
}

impl State {
    fn hear(&mut self, text: &str, errors: bool) {
        if self.heard.len() < HEARD_LIMIT {
            self.heard.push_str(text);
        }
        if self.url.is_none()
            && let Some(url) = page_address(&self.heard, self.view.provider)
        {
            self.url = Some(url);
            self.view.page = true;
            if self.view.phase == Phase::Starting {
                self.view.phase = Phase::Waiting;
            }
        }
        if self.view.provider == "claude" && !self.view.can_paste && self.heard.contains("Paste code here") {
            self.view.can_paste = true;
        }
        if !(errors && self.pasted) {
            return;
        }
        self.line.push_str(text);
        while let Some(end) = self.line.find('\n') {
            let line: String = self.line.drain(..=end).collect();
            if self.view.phase == Phase::Checking && !line.trim().is_empty() {
                self.view.refused += 1;
                self.view.said = plain(&line);
                self.view.phase = Phase::Waiting;
            }
        }
        if self.line.len() > 4096 {
            self.line.clear();
        }
    }
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.terminate();
        }
        self.input = None;
    }
    fn end(&mut self, phase: Phase, why: Option<Why>) {
        self.view.phase = phase;
        self.view.why = why;
    }
}

struct Shared {
    cli: Cli,
    limits: Limits,
    started: Instant,
    dir: tempfile::TempDir,
    state: Mutex<State>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn read(&self, mut stream: File, errors: bool) {
        let mut block = [0u8; 4096];
        while let Ok(n) = stream.read(&mut block) {
            if n == 0 {
                break;
            }
            self.lock().hear(&String::from_utf8_lossy(&block[..n]), errors);
        }
    }
    /// The program's end, the time limits, and its finish once signed in.
    fn watch(&self) {
        loop {
            thread::sleep(Duration::from_millis(100));
            let mut st = self.lock();
            let Some(child) = st.child.as_mut() else { return };
            match child.try_wait() {
                Ok(Some(code)) => {
                    st.child = None;
                    st.input = None;
                    if !st.view.active() {
                        return;
                    }
                    if code == 0 {
                        drop(st);
                        let signed = status(&self.cli, self.dir.path(), self.limits.status) == Some(true);
                        let mut st = self.lock();
                        if st.view.active() {
                            if signed { st.end(Phase::SignedIn, None) } else { st.end(Phase::Stopped, Some(Why::Ended)) }
                        }
                        return;
                    }
                    let why = if st.pasted {
                        Why::CodeRefused
                    } else if st.url.is_none() {
                        Why::NoPage
                    } else {
                        Why::Ended
                    };
                    st.end(Phase::Stopped, Some(why));
                    return;
                }
                Ok(None) => {}
                Err(_) => {
                    st.kill();
                    st.end(Phase::Stopped, Some(Why::Ended));
                    return;
                }
            }
            let now = Instant::now();
            if let Some(at) = st.signed_at {
                if now >= at + self.limits.finish {
                    st.kill();
                    return;
                }
            } else if now >= self.started + self.limits.total {
                st.kill();
                st.end(Phase::TimedOut, None);
                return;
            } else if st.view.phase == Phase::Starting && now >= self.started + self.limits.page {
                st.kill();
                st.end(Phase::Stopped, Some(Why::NoPage));
                return;
            }
        }
    }
    /// Ask the program's status every `poll` while the sign-in waits.
    fn poll(&self) {
        // Signed in already when this sign-in began (a stored sign-in the provider no longer takes: the
        // expired case Sign in is offered for), the status can't tell this sign-in's approval from that
        // one. Only the program's own finish counts then: exit 0 and the status (watch).
        if status(&self.cli, self.dir.path(), self.limits.status) == Some(true) {
            return;
        }
        loop {
            let next = Instant::now() + self.limits.poll;
            while Instant::now() < next {
                thread::sleep(Duration::from_millis(50));
                if !self.lock().view.active() {
                    return;
                }
            }
            let signed = status(&self.cli, self.dir.path(), self.limits.status);
            let mut st = self.lock();
            if !st.view.active() {
                return;
            }
            if signed == Some(true) {
                st.end(Phase::SignedIn, None);
                if st.child.is_some() {
                    st.signed_at = Some(Instant::now());
                }
                return;
            }
        }
    }
}

/// One sign-in: its program, and what the window shows of it.
pub struct Login {
    shared: Arc<Shared>,
}

impl Login {
    /// Start the program's sign-in. It opens the browser itself.
    pub fn start(cli: Cli, limits: Limits) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut child = OwnedProcess::spawn_releasing_children(&cli.exe, &cli.login, dir.path(), &cli.env)?;
        let input = child.stdin.take();
        let out = child.stdout.take().context("sign-in output")?;
        let err = child.stderr.take().context("sign-in error output")?;
        let view = View {
            provider: cli.provider,
            phase: Phase::Starting,
            why: None,
            page: false,
            can_paste: false,
            refused: 0,
            said: None,
            limit_seconds: limits.total.as_secs(),
        };
        let state = State { view, child: Some(child), input, heard: String::new(), url: None, line: String::new(), pasted: false, signed_at: None };
        let shared = Arc::new(Shared { cli, limits, started: Instant::now(), dir, state: Mutex::new(state) });
        for (stream, errors) in [(out, false), (err, true)] {
            let s = shared.clone();
            thread::spawn(move || s.read(stream, errors));
        }
        let s = shared.clone();
        thread::spawn(move || s.watch());
        let s = shared.clone();
        thread::spawn(move || s.poll());
        Ok(Self { shared })
    }
    pub fn view(&self) -> View {
        self.shared.lock().view.clone()
    }
    /// The program is still running (waiting, or finishing after it signed in).
    pub fn running(&self) -> bool {
        self.shared.lock().child.is_some()
    }
    /// The user's own paste of the code the page shows, written to the program's input. The code is wiped from
    /// memory once written, and never kept, printed or put in an error.
    pub fn paste(&self, code: String) -> Result<View> {
        let code = Zeroizing::new(code);
        let trimmed = code.trim();
        ensure!(!trimmed.is_empty() && trimmed.len() <= 1024 && !trimmed.chars().any(char::is_control), "not a code");
        let mut line = Zeroizing::new(Vec::with_capacity(trimmed.len() + 1));
        line.extend_from_slice(trimmed.as_bytes());
        line.push(b'\n');
        let mut input = {
            let mut st = self.shared.lock();
            ensure!(st.view.can_paste && matches!(st.view.phase, Phase::Waiting | Phase::Checking), "not waiting for a code");
            st.input.take().context("the sign-in has ended")?
        };
        // Written without the lock, so the program's output is still read meanwhile.
        let wrote = input.write_all(&line).and_then(|_| input.flush());
        drop((line, code));
        let mut st = self.shared.lock();
        if st.child.is_some() {
            st.input = Some(input);
        }
        wrote.context("the sign-in has ended")?;
        if st.view.active() {
            st.pasted = true;
            st.view.phase = Phase::Checking;
            st.view.said = None;
        }
        Ok(st.view.clone())
    }
    /// The sign-in page, while the sign-in waits.
    pub fn page(&self) -> Option<String> {
        let st = self.shared.lock();
        st.view.active().then(|| st.url.clone()).flatten()
    }
    /// Stop a sign-in that is still waiting. One that has signed in finishes by itself.
    pub fn cancel(&self) -> View {
        let mut st = self.shared.lock();
        if st.view.active() {
            st.kill();
            st.end(Phase::Cancelled, None);
        }
        st.view.clone()
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let mut st = self.shared.lock();
        st.kill();
        if st.view.active() {
            st.end(Phase::Cancelled, None);
        }
    }
}

/// Another provider's sign-in is still running.
#[derive(Debug)]
pub struct Busy {
    pub provider: &'static str,
}

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the {} sign-in is still open", self.provider)
    }
}

impl std::error::Error for Busy {}

/// The one sign-in the app runs at a time.
#[derive(Default)]
pub struct Slot(Mutex<Option<Login>>);

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Option<Login>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Start `provider`'s sign-in with the program `cli` gives, or the one already running for it.
    /// Another provider's running sign-in refuses it ([`Busy`]).
    pub fn start(&self, provider: &str, cli: impl FnOnce() -> Result<Cli>, limits: Limits) -> Result<View> {
        let mut current = self.lock();
        if let Some(login) = current.as_ref()
            && login.running()
        {
            let view = login.view();
            if view.provider == provider {
                return Ok(view);
            }
            return Err(Busy { provider: view.provider }.into());
        }
        let login = Login::start(cli()?, limits)?;
        let view = login.view();
        *current = Some(login);
        Ok(view)
    }
    pub fn view(&self) -> Option<View> {
        self.lock().as_ref().map(Login::view)
    }
    pub fn paste(&self, code: String) -> Result<View> {
        self.lock().as_ref().context("no sign-in is open")?.paste(code)
    }
    pub fn cancel(&self) -> Option<View> {
        self.lock().as_ref().map(Login::cancel)
    }
    /// The sign-in page of the sign-in that is waiting.
    pub fn page(&self) -> Option<String> {
        self.lock().as_ref().and_then(Login::page)
    }
}

/// The program's status: signed in with the provider's subscription, not, or no answer.
fn status(cli: &Cli, dir: &Path, limit: Duration) -> Option<bool> {
    let mut child = OwnedProcess::spawn(&cli.exe, &cli.status, dir, &cli.env).ok()?;
    drop(child.stdin.take());
    let collect = |stream: Option<File>| {
        thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(stream) = stream {
                let _ = stream.take(HEARD_LIMIT as u64).read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let (out, err) = (collect(child.stdout.take()), collect(child.stderr.take()));
    let end = Instant::now() + limit;
    let code = loop {
        match child.try_wait() {
            Ok(Some(code)) => break code,
            Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.terminate();
                return None;
            }
        }
    };
    let (out, err) = (out.join().ok()?, err.join().ok()?);
    match cli.provider {
        "claude" => claude_signed_in(&out),
        _ => Some(codex_signed_in(code, &format!("{out}\n{err}"))),
    }
}

/// `claude auth status` prints JSON: signed in with a Claude plan, as the sessions require.
fn claude_signed_in(out: &str) -> Option<bool> {
    let (start, end) = (out.find('{')?, out.rfind('}')?);
    let status: Value = serde_json::from_str(out.get(start..=end)?).ok()?;
    Some(status["loggedIn"] == true && status["authMethod"] == "claude.ai")
}

/// `codex login status` says "Logged in using ChatGPT" and succeeds.
fn codex_signed_in(code: i32, text: &str) -> bool {
    code == 0 && text.contains("Logged in using ChatGPT")
}

/// Text without terminal escapes (colours, and links, whose address is printed again as text).
fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The first whole https address in `text` on the provider's own sites.
fn page_address(text: &str, provider: &str) -> Option<String> {
    let text = strip_escapes(text);
    let domains: &[&str] = match provider {
        "claude" => &["claude.ai", "claude.com", "anthropic.com"],
        "codex" => &["openai.com", "chatgpt.com"],
        _ => &[],
    };
    text.match_indices("https://").find_map(|(at, _)| {
        let rest = &text[at..];
        let end = rest.find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '`'))?;
        let url = &rest[..end];
        let host = url["https://".len()..].split(['/', '?', '#']).next()?.to_ascii_lowercase();
        let own = !host.is_empty()
            && !host.contains(['@', ':'])
            && domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")));
        (own && url.len() <= 4096).then(|| url.to_string())
    })
}

/// A program's line in plain words: no escapes, short, and nothing as long as a code or a token.
fn plain(line: &str) -> Option<String> {
    let line = strip_escapes(line).trim().to_string();
    let short = !line.is_empty() && line.chars().count() <= 240 && line.split_whitespace().all(|w| w.chars().count() <= 24);
    (short && !line.chars().any(char::is_control)).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const URL: &str = "https://claude.ai/oauth/authorize?code=true&state=page-state-7f3a";
    const CODEX_URL: &str = "https://auth.openai.com/oauth/authorize?state=page-state-7f3a";
    /// What must never be printed, logged or kept: the code, and the page's state.
    const SECRETS: [&str; 3] = ["fixture-code", "fixture-state", "page-state-7f3a"];
    const CODE: &str = "fixture-code#fixture-state";
    const SHORT: &str = "That doesn't look like the full code. Copy all of it, including the # in the middle.";

    /// The fake program is this test binary running only `fake_cli` (or `fake_status`), told what to do by RW_FAKE_LOGIN.
    fn fake(mode: &str, provider: &'static str, dir: &Path) -> Cli {
        let mut env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        env.insert("RW_FAKE_LOGIN".into(), mode.into());
        env.insert("RW_FAKE_DIR".into(), dir.into());
        env.insert("RW_FAKE_PROVIDER".into(), provider.into());
        let run = |test: &str| [test, "--exact", "--nocapture", "--test-threads=1"].map(OsString::from).to_vec();
        Cli { provider, exe: std::env::current_exe().unwrap(), login: run("login::tests::fake_cli"), status: run("login::tests::fake_status"), env }
    }

    fn quick() -> Limits {
        Limits { page: Duration::from_secs(20), total: Duration::from_secs(60), poll: Duration::from_millis(200), status: Duration::from_secs(20), finish: Duration::from_secs(2) }
    }

    fn forever() -> ! {
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }

    /// A Claude Code or Codex stand-in. Without RW_FAKE_LOGIN (an ordinary test run) it does nothing.
    #[test]
    fn fake_cli() {
        let Ok(mode) = std::env::var("RW_FAKE_LOGIN") else { return };
        let dir = PathBuf::from(std::env::var_os("RW_FAKE_DIR").unwrap());
        if mode == "sleeper" {
            // The browser a sign-in opened.
            fs::write(dir.join("browser.pid"), std::process::id().to_string()).unwrap();
            forever();
        }
        fs::write(dir.join("cli.pid"), std::process::id().to_string()).unwrap();
        let signed = || fs::write(dir.join("status.json"), "signed in").unwrap();
        if mode == "silent" {
            forever();
        }
        if std::env::var("RW_FAKE_PROVIDER").as_deref() == Ok("codex") {
            eprint!("Starting local login server on http://localhost:1455.\nIf your browser did not open, navigate to this URL to authenticate:\n\n{CODEX_URL}\n\n");
        } else {
            // As Claude Code prints it: the address as a terminal link, then as text, and the prompt with no line end.
            let mut out = std::io::stdout();
            write!(out, "Opening browser to sign in…\nIf the browser didn't open, visit:\n\x1b]8;;{URL}\x07{URL}\x1b]8;;\x07\nPaste code here if prompted > ").unwrap();
            out.flush().unwrap();
        }
        match mode.as_str() {
            "approve" | "approve-later" => {
                thread::sleep(Duration::from_millis(if mode == "approve" { 1500 } else { 4000 }));
                signed();
                println!("Login successful.");
                std::process::exit(0);
            }
            "elsewhere" => {
                thread::sleep(Duration::from_millis(1500));
                signed();
                forever();
            }
            "ends" => std::process::exit(1),
            "paste" => {
                for line in std::io::stdin().lines() {
                    if line.unwrap().trim() == CODE {
                        signed();
                        println!("Login successful.");
                        std::process::exit(0);
                    }
                    eprintln!("{SHORT}");
                }
                std::process::exit(1);
            }
            "refuse" => {
                let _ = std::io::stdin().lines().next();
                eprintln!("Couldn't log in: the server turned the code down");
                std::process::exit(1);
            }
            "browser" => {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["login::tests::fake_cli", "--exact", "--nocapture", "--test-threads=1"])
                    .env("RW_FAKE_LOGIN", "sleeper")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                forever();
            }
            _ => forever(),
        }
    }

    /// `claude auth status` (JSON) or `codex login status`, from the fake's status file.
    #[test]
    fn fake_status() {
        let Ok(_) = std::env::var("RW_FAKE_LOGIN") else { return };
        let signed = PathBuf::from(std::env::var_os("RW_FAKE_DIR").unwrap()).join("status.json").exists();
        if std::env::var("RW_FAKE_PROVIDER").as_deref() == Ok("codex") {
            eprintln!("{}", if signed { "Logged in using ChatGPT" } else { "Not logged in" });
        } else {
            println!("{{\n  \"loggedIn\": {signed},\n  \"authMethod\": \"{}\",\n  \"apiProvider\": \"firstParty\"\n}}", if signed { "claude.ai" } else { "none" });
        }
        std::process::exit(if signed { 0 } else { 1 });
    }

    fn wait_for(login: &Login, what: impl Fn(&View) -> bool, seconds: u64) -> View {
        let end = Instant::now() + Duration::from_secs(seconds);
        loop {
            let view = login.view();
            if what(&view) || Instant::now() > end {
                return view;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn pid(dir: &Path, name: &str) -> u32 {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(pid) = fs::read_to_string(dir.join(name)).ok().and_then(|s| s.trim().parse().ok()) {
                return pid;
            }
            assert!(Instant::now() < end, "{name} was not written");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn alive(pid: u32) -> bool {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_TIMEOUT},
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                return false;
            }
            let running = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
            CloseHandle(handle);
            running
        }
    }

    /// Gone within a few seconds (a stopped job's processes end at once, but not in the same instant).
    fn gone(pid: u32) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while alive(pid) {
            if Instant::now() > end {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// The sign-in notices its program has ended (it looks every 100 ms).
    fn settles(login: &Login) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while login.running() && Instant::now() < end {
            thread::sleep(Duration::from_millis(20));
        }
        !login.running()
    }

    /// Ends a stand-in process at the end of a test, whatever happened.
    struct EndOnDrop(u32);
    impl Drop for EndOnDrop {
        fn drop(&mut self) {
            use windows_sys::Win32::{
                Foundation::CloseHandle,
                System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
            };
            unsafe {
                let handle = OpenProcess(PROCESS_TERMINATE, 0, self.0);
                if !handle.is_null() {
                    TerminateProcess(handle, 1);
                    CloseHandle(handle);
                }
            }
        }
    }

    #[test]
    fn the_page_approved_in_the_browser_signs_in() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("approve", "claude", dir.path()), quick()).unwrap();
        let view = wait_for(&login, |v| v.phase != Phase::Starting, 20);
        assert_eq!(view.phase, Phase::Waiting);
        assert!(view.page);
        assert_eq!(login.page().as_deref(), Some(URL), "the address the program printed, not its terminal link");
        assert!(view.can_paste);
        let view = wait_for(&login, |v| !v.active(), 30);
        assert_eq!((view.phase, view.why), (Phase::SignedIn, None));
        let cli = pid(dir.path(), "cli.pid");
        assert!(gone(cli), "the program finished");
        assert!(settles(&login), "the sign-in saw it finish");
    }

    #[test]
    fn a_pasted_code_goes_to_the_program_and_its_answer_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("paste", "claude", dir.path()), quick()).unwrap();
        assert_eq!(wait_for(&login, |v| v.can_paste, 20).phase, Phase::Waiting);
        assert!(login.paste("  \n ".into()).is_err() && login.paste("one\ntwo".into()).is_err());
        assert_eq!(login.paste("fixture-code".into()).unwrap().phase, Phase::Checking);
        let view = wait_for(&login, |v| v.refused == 1, 20);
        assert_eq!((view.phase, view.said.as_deref()), (Phase::Waiting, Some(SHORT)), "the program's own words, and it waits for another");
        assert_eq!(login.paste(format!("  {CODE}  ")).unwrap().phase, Phase::Checking);
        let view = wait_for(&login, |v| !v.active(), 30);
        assert_eq!(view.phase, Phase::SignedIn);
        assert!(!format!("{view:?}").contains("fixture-code"), "a code is not kept");
    }

    /// A sign-in with a pasted code, in a process of its own, printing everything the window and the app are given
    /// (each view as sent and as debugged, each answer and error): what it printed holds no code and no page state.
    #[test]
    fn a_pasted_code_and_the_page_leave_no_trace() {
        let dir = tempfile::tempdir().unwrap();
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["login::tests::a_sign_in_with_a_code_printing_all_it_gives", "--exact", "--nocapture", "--test-threads=1"])
            .env("RW_TRACE_DIR", dir.path())
            .output()
            .unwrap();
        let printed = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
        assert!(run.status.success() && printed.contains("signed in with a code"), "the sign-in didn't finish:
{printed}");
        for secret in SECRETS {
            assert!(!printed.contains(secret), "{secret} was printed");
        }
    }

    /// Run only by `a_pasted_code_and_the_page_leave_no_trace`, in a process of its own.
    #[test]
    fn a_sign_in_with_a_code_printing_all_it_gives() {
        let Some(dir) = std::env::var_os("RW_TRACE_DIR") else { return };
        let login = Login::start(fake("paste", "claude", Path::new(&dir)), quick()).unwrap();
        let show = |what: &str, v: &View| println!("{what}: {} {v:?}", serde_json::to_string(v).unwrap());
        show("waiting", &wait_for(&login, |v| v.can_paste, 20));
        match login.paste("fixture-code".into()) {
            Ok(v) => show("pasted", &v),
            Err(e) => println!("{e:#} {e:?}"),
        }
        show("turned down", &wait_for(&login, |v| v.refused == 1, 20));
        show("pasted", &login.paste(format!(" {CODE} ")).unwrap());
        let end = wait_for(&login, |v| !v.active(), 30);
        show("end", &end);
        assert_eq!(end.phase, Phase::SignedIn);
        let after = login.paste(CODE.into()).unwrap_err();
        eprintln!("{after:#} {after:?}");
        println!("signed in with a code");
    }

    #[test]
    fn a_code_the_program_refuses_ends_the_sign_in_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("refuse", "claude", dir.path()), quick()).unwrap();
        wait_for(&login, |v| v.can_paste, 20);
        login.paste(CODE.into()).unwrap();
        let view = wait_for(&login, |v| !v.active(), 20);
        assert_eq!((view.phase, view.why), (Phase::Stopped, Some(Why::CodeRefused)));
        assert!(!format!("{view:?}").contains("fixture-code"), "a code is not kept");
    }

    #[test]
    fn a_page_nobody_approves_stops_at_the_time_limit() {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits { total: Duration::from_secs(3), ..quick() };
        let login = Login::start(fake("never", "claude", dir.path()), limits).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        assert_eq!(wait_for(&login, |v| v.phase != Phase::Starting, 20).phase, Phase::Waiting);
        let view = wait_for(&login, |v| !v.active(), 20);
        assert_eq!((view.phase, view.limit_seconds), (Phase::TimedOut, 3));
        assert!(gone(cli), "the program was stopped");
        assert!(settles(&login));
    }

    #[test]
    fn cancel_stops_the_program_and_leaves_the_browser_open() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("browser", "claude", dir.path()), quick()).unwrap();
        let (cli, browser) = (pid(dir.path(), "cli.pid"), pid(dir.path(), "browser.pid"));
        let (_end_cli, _end_browser) = (EndOnDrop(cli), EndOnDrop(browser));
        assert_eq!(wait_for(&login, |v| v.phase != Phase::Starting, 20).phase, Phase::Waiting);
        assert_eq!(login.cancel().phase, Phase::Cancelled);
        assert!(gone(cli), "Cancel stopped the program");
        assert!(alive(browser), "the browser it opened stays open");
        assert!(!login.running() && login.paste(CODE.into()).is_err());
    }

    #[test]
    fn closing_the_app_stops_a_waiting_program() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("never", "claude", dir.path()), quick()).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        wait_for(&login, |v| v.phase != Phase::Starting, 20);
        drop(login);
        assert!(gone(cli));
    }

    #[test]
    fn signed_in_another_way_ends_the_wait_and_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("elsewhere", "claude", dir.path()), quick()).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        assert_eq!(wait_for(&login, |v| !v.active(), 30).phase, Phase::SignedIn);
        assert!(login.running(), "given time to finish by itself");
        let end = Instant::now() + Duration::from_secs(10);
        while login.running() && Instant::now() < end {
            thread::sleep(Duration::from_millis(50));
        }
        assert!(!login.running() && gone(cli), "then stopped");
        assert_eq!(login.view().phase, Phase::SignedIn);
    }

    #[test]
    fn a_program_that_shows_no_page_or_ends_stops_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits { page: Duration::from_secs(2), ..quick() };
        let login = Login::start(fake("silent", "claude", dir.path()), limits).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        let view = wait_for(&login, |v| !v.active(), 20);
        assert_eq!((view.phase, view.why, view.page, login.page()), (Phase::Stopped, Some(Why::NoPage), false, None));
        assert!(gone(cli));
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("ends", "claude", dir.path()), quick()).unwrap();
        let view = wait_for(&login, |v| !v.active(), 20);
        assert_eq!((view.phase, view.why), (Phase::Stopped, Some(Why::Ended)));
    }

    #[test]
    fn codex_signs_in_with_its_own_page_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login::start(fake("approve", "codex", dir.path()), quick()).unwrap();
        let view = wait_for(&login, |v| v.phase != Phase::Starting, 20);
        assert_eq!(login.page().as_deref(), Some(CODEX_URL), "the https page, not the local server");
        assert!(!view.can_paste && login.paste(CODE.into()).is_err(), "Codex takes no pasted code");
        assert_eq!(wait_for(&login, |v| !v.active(), 30).phase, Phase::SignedIn);
    }

    /// The status says signed in before the sign-in starts, as it does for a stored sign-in the provider no
    /// longer takes (a run that failed with an expired token), and nobody approves the page: the sign-in keeps
    /// waiting, and its program keeps running (before, the first status ended it as signed in, and its program
    /// was stopped 20 s later, mid-approval).
    fn a_stale_sign_in_with_nothing_approved_keeps_waiting(provider: &'static str) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("status.json"), "signed in").unwrap();
        let login = Login::start(fake("never", provider, dir.path()), quick()).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        wait_for(&login, |v| v.phase != Phase::Starting, 20);
        thread::sleep(Duration::from_secs(4));
        let v = login.view();
        assert!(v.active(), "{provider}: nothing was approved, yet the sign-in ended as {:?}", v.phase);
        assert!(login.running() && alive(cli), "{provider}: the program was stopped while the sign-in waited");
    }
    #[test]
    fn a_stale_claude_sign_in_with_nothing_approved_keeps_waiting() {
        a_stale_sign_in_with_nothing_approved_keeps_waiting("claude");
    }
    #[test]
    fn a_stale_codex_sign_in_with_nothing_approved_keeps_waiting() {
        a_stale_sign_in_with_nothing_approved_keeps_waiting("codex");
    }
    /// The same stale status, then the page is approved: signed in once the program finishes, not before.
    #[test]
    fn a_stale_sign_in_then_approved_is_signed_in_once_its_program_finishes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("status.json"), "signed in").unwrap();
        let login = Login::start(fake("approve-later", "claude", dir.path()), quick()).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        let v = wait_for(&login, |v| !v.active(), 30);
        let running = login.running();
        assert_eq!(v.phase, Phase::SignedIn, "approved in the browser, and the program finished");
        assert!(!running, "said signed in while the program was still waiting for the approval");
        assert!(settles(&login));
    }

    #[test]
    fn one_sign_in_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let slot = Slot::default();
        assert!(slot.view().is_none() && slot.cancel().is_none() && slot.page().is_none());
        let first = slot.start("claude", || Ok(fake("never", "claude", dir.path())), quick()).unwrap();
        let cli = pid(dir.path(), "cli.pid");
        let _end = EndOnDrop(cli);
        assert_eq!(first.provider, "claude");
        let started_again = slot.start("claude", || panic!("a second program started"), quick()).unwrap();
        assert_eq!(started_again.provider, "claude");
        let other = slot.start("codex", || panic!("a second program started"), quick()).unwrap_err();
        assert_eq!(other.downcast_ref::<Busy>().map(|b| b.provider), Some("claude"));
        let end = Instant::now() + Duration::from_secs(20);
        while slot.page().is_none() && Instant::now() < end {
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(slot.page().as_deref(), Some(URL));
        assert_eq!(slot.cancel().unwrap().phase, Phase::Cancelled);
        assert!(gone(cli) && slot.page().is_none());
        let codex = tempfile::tempdir().unwrap();
        let next = slot.start("codex", || Ok(fake("approve", "codex", codex.path())), quick()).unwrap();
        assert_eq!(next.provider, "codex");
    }

    #[test]
    fn each_provider_runs_its_own_sign_in_and_status() {
        assert_eq!(commands("claude").unwrap(), ("claude", &["auth", "login", "--claudeai"][..], &["--restricted", "auth", "status"][..]));
        assert_eq!(commands("codex").unwrap(), ("codex", &["login"][..], &["login", "status"][..]));
        assert!(commands("other").is_err());
        assert_eq!(claude_signed_in("{\"loggedIn\": true, \"authMethod\": \"claude.ai\"}"), Some(true));
        assert_eq!(claude_signed_in("warning first\n{\"loggedIn\": false, \"authMethod\": \"none\"}\n"), Some(false));
        assert_eq!(claude_signed_in("{\"loggedIn\": true, \"authMethod\": \"console\"}"), Some(false), "the sessions need a Claude plan");
        assert_eq!(claude_signed_in("no status"), None);
        assert!(codex_signed_in(0, "Logged in using ChatGPT\n"));
        assert!(!codex_signed_in(0, "Logged in using an API key - sk-...") && !codex_signed_in(1, "Not logged in"));
    }

    #[test]
    fn the_page_is_the_providers_own() {
        let link = format!("Visit:\n\x1b]8;;{URL}\x07{URL}\x1b]8;;\x07\n");
        assert_eq!(page_address(&link, "claude").as_deref(), Some(URL));
        assert_eq!(page_address("https://claude.ai/oauth/auth", "claude"), None, "half an address, still arriving");
        assert_eq!(page_address(&format!("http://localhost:1455 then {CODEX_URL}\n"), "codex").as_deref(), Some(CODEX_URL));
        assert_eq!(page_address(&format!("{CODEX_URL}\n"), "claude"), None);
        for other in ["https://claude.ai.example.com/x\n", "https://claude.ai@example.com/x\n", "https://example.com/?https\n", "https://claude.ai:8443/x\n"] {
            assert_eq!(page_address(other, "claude"), None, "{other}");
        }
        assert_eq!(page_address("https://platform.claude.com/oauth/code\n", "claude").as_deref(), Some("https://platform.claude.com/oauth/code"));
        assert_eq!(plain("\x1b[31mThat code is not from this sign-in.\x1b[0m\n").as_deref(), Some("That code is not from this sign-in."));
        assert_eq!(plain("Invalid code abcdefghijklmnopqrstuvwxyz0123456789#state"), None, "nothing as long as a code");
    }
}
