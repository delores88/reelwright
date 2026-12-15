//! Live Claude chats (0.5.2). Each film's Claude chat runs as an interactive Claude Code session
//! with Remote Control on, on an invisible terminal on this PC, so the chat is in the Claude app
//! (Code) and on claude.ai/code the whole time it's open, including while a message is running.
//!
//! Reelwright types the user's message into that session and follows Claude's own transcript of
//! it (~/.claude/projects/<folder>/<session>.jsonl) for the steps and the reply, which it reports
//! with the same events as the one-shot runner. The session stays open between messages, so the
//! phone can carry on; closing Reelwright closes it (kill-on-close job).
//!
//! Permissions: film chats run in Claude Code's Bypass Permissions mode once the user has accepted
//! Claude Code's own warning for it (Claude Code then keeps `skipDangerousModePermissionPrompt` in
//! the user's settings). Until then they run with edits accepted and the app's tools pre-approved
//! (`--allowedTools`), which needs no confirmation screen. Folder trust and that warning stay the
//! user's to answer; Reelwright never answers any of Claude Code's questions.
use crate::library;
use anyhow::{Context, Result, anyhow, bail, ensure};
use rw_agents::OwnedPty;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs::{self, File},
    hash::{BuildHasher, Hasher},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TOOLS: [&str; 7] = ["Bash", "PowerShell", "Read", "Edit", "Write", "Glob", "Grep"];
/// The most chats kept live at once; the one idle longest closes first.
const MAX_LIVE: usize = 6;

struct Chat {
    pty: OwnedPty,
    input: File,
    session: String,
    folder: PathBuf,
    /// The terminal's recent output, for readiness and for what Claude Code is asking.
    screen: Arc<Mutex<String>>,
    since_ms: u64,
    last_used: Instant,
}
type Shared = Arc<Mutex<Chat>>;
/// A live chat. Its screen and start time are readable while a message holds the chat itself.
#[derive(Clone)]
struct Entry {
    chat: Shared,
    screen: Arc<Mutex<String>>,
    since_ms: u64,
}
static CHATS: LazyLock<Mutex<HashMap<(PathBuf, String), Entry>>> = LazyLock::new(Mutex::default);

/// Alive, or busy with a message (and so alive).
fn entry_alive(e: &Entry) -> bool {
    match e.chat.try_lock() {
        Ok(mut c) => alive(&mut c),
        Err(_) => true,
    }
}

#[derive(Serialize, Clone)]
pub struct LiveChat {
    pub chat: String,
    pub since_ms: u64,
    pub link: Option<String>,
}

/// What a chat needs to go live.
pub struct Start<'a> {
    pub dir: &'a Path,
    pub film: &'a Path,
    pub chat: &'a str,
    pub title: &'a str,
    /// The chat's Claude session to continue, if it has one.
    pub resume: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub env: BTreeMap<OsString, OsString>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn new_session_id() -> String {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.write_u32(std::process::id());
    let a = h.finish();
    let mut h2 = std::collections::hash_map::RandomState::new().build_hasher();
    h2.write_u64(a ^ 0x9e37_79b9_7f4a_7c15);
    let b = h2.finish();
    let n = ((a as u128) << 64) | b as u128;
    let hex = format!("{n:032x}");
    // Version 4, variant 1.
    format!("{}-{}-4{}-{}{}-{}", &hex[0..8], &hex[8..12], &hex[13..16], ["8", "9", "a", "b"][(b as usize >> 3) & 3], &hex[17..20], &hex[20..32])
}

/// Claude Code's transcript of a session in a folder.
pub fn transcript(folder: &Path, session: &str) -> PathBuf {
    let home = home();
    let encoded: String = folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    home.join(".claude").join("projects").join(encoded).join(format!("{session}.jsonl"))
}

/// A film moved to another folder (Move to project): Claude Code finds a session by its folder, so
/// copy the film's Claude transcripts to the new folder's place, and its chats carry on there.
/// The originals stay. Returns how many were copied.
pub fn carry_sessions(old: &Path, new: &Path) -> usize {
    let (from, to) = (transcript(old, "x"), transcript(new, "x"));
    let (Some(from), Some(to)) = (from.parent(), to.parent()) else { return 0 };
    if from == to {
        return 0;
    }
    let Ok(entries) = fs::read_dir(from) else { return 0 };
    let _ = fs::create_dir_all(to);
    let mut n = 0;
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "jsonl") && let Some(name) = p.file_name() {
            let dest = to.join(name);
            if !dest.exists() && fs::copy(&p, &dest).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// The terminal's text without its control sequences.
fn plain(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            match it.next() {
                Some('[') => {
                    // CSI: parameters, then one final byte in @..~
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: up to BEL or ESC \
                    while let Some(d) = it.next() {
                        if d == '\u{7}' {
                            break;
                        }
                        if d == '\u{1b}' {
                            it.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

fn tail(screen: &Arc<Mutex<String>>, chars: usize) -> String {
    let s = plain(&screen.lock().unwrap());
    let n = s.chars().count();
    s.chars().skip(n.saturating_sub(chars)).collect()
}

/// The terminal's text in lower case with no spaces: the terminal draws spaces as cursor moves,
/// so words often reach us run together ("bypasspermissionson").
fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// Claude Code is showing its prompt and status line: it takes input now.
fn ready(screen: &str) -> bool {
    let q = squash(screen);
    screen.contains('❯') || ["bypasspermissionson", "accepteditson", "remote-controlisactive", "rcactive", "shift+tabtocycle"].iter().any(|w| q.contains(w))
}

/// Claude Code is working on a message (its status line offers Esc to interrupt).
fn busy(screen: &str) -> bool {
    squash(screen).contains("esctointerrupt")
}

/// Claude Code is showing a question that only the user can answer.
fn asking(screen: &str) -> Option<String> {
    let low = squash(screen);
    if low.contains("trustthefilesinthisfolder") || low.contains("doyoutrust") || low.contains("workspacenottrusted") {
        return Some("trust: Claude Code hasn't been told to trust this film's folder yet.".into());
    }
    if low.contains("entertoconfirm") {
        let lines: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let q = lines.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join(" ");
        return Some(format!("Claude Code is asking a question on this PC before it continues: {}", q.chars().take(300).collect::<String>()));
    }
    None
}

/// The link to the chat in the Claude app, from what Remote Control printed.
fn link_in(screen: &str) -> Option<String> {
    let i = screen.find("https://claude.ai/code/session_")?;
    let rest = &screen[i..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '\u{1b}' || c == '\u{7}' || c == '?').unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default()
}

/// The user has accepted Claude Code's Bypass Permissions warning (Claude Code remembers it).
pub fn bypass_accepted() -> bool {
    let read = |p: PathBuf| fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
    read(home().join(".claude").join("settings.json"))["skipDangerousModePermissionPrompt"] == true
        || read(home().join(".claude.json"))["bypassPermissionsModeAccepted"] == true
}

/// The keys a person presses to leave Claude Code: Escape (out of whatever prompt is open), then
/// /exit and Enter, with `pause` between them so each lands on its own.
fn type_exit(input: &mut impl Write, pause: Duration) {
    let _ = input.write_all(b"\x1b");
    let _ = input.flush();
    std::thread::sleep(pause);
    let _ = input.write_all(b"/exit");
    let _ = input.flush();
    std::thread::sleep(pause);
    let _ = input.write_all(b"\r");
    let _ = input.flush();
}

/// Leave Claude Code the way a person would (/exit), so its Remote Control session ends cleanly;
/// stop it outright if it hasn't left within a few seconds.
fn quit(c: &mut Chat) {
    type_exit(&mut c.input, Duration::from_millis(250));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        if !alive(c) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = c.pty.terminate();
}

/// Close every live chat (Reelwright is closing).
pub fn close_all() {
    let all: Vec<Entry> = CHATS.lock().unwrap().drain().map(|(_, e)| e).collect();
    let handles: Vec<_> = all
        .into_iter()
        .map(|e| {
            std::thread::spawn(move || {
                if let Ok(mut c) = e.chat.try_lock() {
                    quit(&mut c);
                }
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
}

fn alive(c: &mut Chat) -> bool {
    matches!(c.pty.try_wait(), Ok(None))
}

/// Start (or find) the chat's live session.
fn open(s: &Start) -> Result<Shared> {
    let key = (s.dir.to_path_buf(), s.chat.to_owned());
    let found = CHATS.lock().unwrap().get(&key).cloned();
    if let Some(e) = found {
        match e.chat.try_lock() {
            // Busy with a message: it's live.
            Err(_) => return Ok(Arc::clone(&e.chat)),
            Ok(mut g) => {
                if alive(&mut g) && s.resume.is_none_or(|r| r == g.session) {
                    g.last_used = Instant::now();
                    drop(g);
                    return Ok(Arc::clone(&e.chat));
                }
            }
        }
    }
    close(s.dir, s.chat);
    // Keep at most MAX_LIVE sessions: close the one idle longest.
    {
        let all: Vec<_> = CHATS.lock().unwrap().iter().map(|(k, e)| (k.clone(), e.clone())).collect();
        if all.len() >= MAX_LIVE {
            let oldest = all.iter().filter_map(|(k, e)| e.chat.try_lock().ok().map(|c| (k.clone(), c.last_used))).min_by_key(|(_, t)| *t).map(|(k, _)| k);
            if let Some((d, c)) = oldest {
                close(&d, &c);
            }
        }
    }
    let exe = rw_agents::film::provider_executable("claude")?;
    let folder = PathBuf::from(library::display(s.film));
    let session = s.resume.map(str::to_owned).unwrap_or_else(new_session_id);
    let name = format!("Reelwright · {}", s.title.chars().filter(|c| !c.is_control()).take(60).collect::<String>());
    let mut args: Vec<OsString> = vec!["--remote-control".into(), name.into()];
    if s.resume.is_some() {
        args.extend(["--resume".into(), session.clone().into()]);
    } else {
        args.extend(["--session-id".into(), session.clone().into()]);
    }
    let mode = if bypass_accepted() { "bypassPermissions" } else { "acceptEdits" };
    args.extend(["--permission-mode".into(), mode.into(), "--allowedTools".into()]);
    args.extend(TOOLS.iter().map(OsString::from));
    args.extend(
        ["--tools", &TOOLS.join(","), "--no-chrome", "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#, "--append-system-prompt", rw_agents::harness::GUIDE]
            .into_iter()
            .map(OsString::from),
    );
    for (flag, v) in [("--model", s.model), ("--effort", s.effort)] {
        if let Some(v) = v.filter(|v| !v.is_empty() && *v != "auto") {
            args.extend([flag.into(), v.into()]);
        }
    }
    let mut pty = OwnedPty::spawn(&exe, &args, &folder, &s.env, 200, 50).context("Claude Code could not be started")?;
    let input = pty.input.take().context("Missing terminal input.")?;
    let mut output = pty.output.take().context("Missing terminal output.")?;
    let screen = Arc::new(Mutex::new(String::new()));
    {
        let screen = Arc::clone(&screen);
        std::thread::spawn(move || {
            let mut buf = [0u8; 16384];
            loop {
                match output.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut s = screen.lock().unwrap();
                        s.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if s.len() > 256 * 1024 {
                            let cut = s.len() - 128 * 1024;
                            let cut = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
                            s.drain(..cut);
                        }
                    }
                }
            }
        });
    }
    let mut chat = Chat { pty, input, session, folder, screen, since_ms: now_ms(), last_used: Instant::now() };
    // Ready when Claude Code shows its prompt; stop at any question it asks first.
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let t = tail(&chat.screen, 4000);
        if let Some(q) = asking(&t) {
            let _ = chat.pty.terminate();
            bail!(q);
        }
        if !alive(&mut chat) {
            let last = t.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no detail").to_owned();
            if last.to_lowercase().contains("not trusted") {
                bail!("trust: Claude Code hasn't been told to trust this film's folder yet.");
            }
            bail!("Claude Code closed as it started: {last}");
        }
        if ready(&t) && start.elapsed() > Duration::from_secs(2) {
            break;
        }
        if start.elapsed() > Duration::from_secs(60) {
            let raw = chat.screen.lock().unwrap().len();
            let _ = chat.pty.terminate();
            bail!("Claude Code didn't start within a minute ({raw} bytes on its screen): {}", t.chars().rev().take(400).collect::<String>().chars().rev().collect::<String>());
        }
    }
    let (screen, since_ms) = (Arc::clone(&chat.screen), chat.since_ms);
    let shared = Arc::new(Mutex::new(chat));
    CHATS.lock().unwrap().insert(key, Entry { chat: Arc::clone(&shared), screen, since_ms });
    Ok(shared)
}

/// Close a chat's live session (it leaves the phone).
pub fn close(dir: &Path, chat: &str) -> bool {
    let e = CHATS.lock().unwrap().remove(&(dir.to_path_buf(), chat.to_owned()));
    if let Some(e) = e {
        // A message holding the chat sees its terminal end and stops.
        match e.chat.try_lock() {
            Ok(mut c) => quit(&mut c),
            Err(_) => {
                let chat = Arc::clone(&e.chat);
                std::thread::spawn(move || {
                    let _ = chat.lock().map(|mut c| quit(&mut c));
                });
            }
        }
        return true;
    }
    false
}

/// Put a chat on the phone without sending anything (it continues the chat's session).
pub fn go_live(s: &Start) -> Result<Option<String>> {
    open(s)?;
    let key = (s.dir.to_path_buf(), s.chat.to_owned());
    let Some(screen) = CHATS.lock().unwrap().get(&key).map(|e| Arc::clone(&e.screen)) else { return Ok(None) };
    // Remote Control prints the session's link once it has connected.
    for _ in 0..40 {
        if let Some(l) = link_in(&screen.lock().unwrap()) {
            return Ok(Some(l));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(None)
}

/// The film's chats that are live now.
pub fn list(dir: &Path) -> Vec<LiveChat> {
    let mut all = CHATS.lock().unwrap();
    all.retain(|_, e| entry_alive(e));
    all.iter()
        .filter(|((d, _), _)| d == dir)
        .map(|((_, chat), e)| LiveChat { chat: chat.clone(), since_ms: e.since_ms, link: link_in(&e.screen.lock().unwrap()) })
        .collect()
}

/// A tool step, in a few words ("Bash · ffmpeg -i ...").
fn action(name: &str, input: &Value) -> String {
    let s = match name {
        "Bash" | "PowerShell" => input["command"].as_str().unwrap_or(""),
        "Read" | "Edit" | "Write" => input["file_path"].as_str().unwrap_or(""),
        "Glob" | "Grep" => input["pattern"].as_str().unwrap_or(""),
        _ => "",
    };
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() { name.to_owned() } else { one.chars().take(400).collect() }
}

/// Send one message in the chat's live session and report it as the one-shot runner does:
/// session_started, activity, message, then completed (or error / provider_limit).
/// `stopped` is checked while it runs; when it turns true the message is interrupted.
pub fn turn(s: &Start, prompt: &str, stopped: &dyn Fn() -> bool, event: &mut dyn FnMut(Value) -> Result<()>) -> Result<()> {
    let shared = open(s)?;
    let mut c = shared.lock().unwrap();
    c.last_used = Instant::now();
    ensure!(
        !busy(&tail(&c.screen, 600)),
        "Claude is still working on a message sent from your phone. Send this when it finishes."
    );
    let path = transcript(&c.folder, &c.session);
    let mut offset = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let session = c.session.clone();
    event(json!({"event":"session_started","session_id":session}))?;
    // Bracketed paste keeps the message's line breaks inside one message; Enter sends it.
    let text = prompt.replace('\r', "");
    c.input.write_all(format!("\u{1b}[200~{text}\u{1b}[201~").as_bytes())?;
    c.input.flush()?;
    std::thread::sleep(Duration::from_millis(500));
    c.input.write_all(b"\r")?;
    c.input.flush()?;
    let mut pending = String::new();
    let mut quiet = Instant::now();
    let mut interrupted = false;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if stopped() && !interrupted {
            let _ = c.input.write_all(b"\x1b");
            let _ = c.input.flush();
            interrupted = true;
        }
        if !alive(&mut c) {
            let t = tail(&c.screen, 2000);
            let last = t.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no detail").to_owned();
            drop(c);
            close(s.dir, s.chat);
            bail!("Claude Code closed during the message: {last}");
        }
        let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len > offset {
            let mut f = File::open(&path)?;
            f.seek(SeekFrom::Start(offset))?;
            let mut chunk = String::new();
            f.take(len - offset).read_to_string(&mut chunk).ok();
            offset = len;
            quiet = Instant::now();
            pending.push_str(&chunk);
            while let Some(nl) = pending.find('\n') {
                let line: String = pending.drain(..=nl).collect();
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
                if v["type"] != "assistant" {
                    continue;
                }
                let m = &v["message"];
                if v["isApiErrorMessage"] == true {
                    let t = m["content"][0]["text"].as_str().unwrap_or("Claude reported an error.").to_owned();
                    if t.to_lowercase().contains("limit") {
                        event(json!({"event":"provider_limit","reset_hint":t}))?;
                    } else if let Some((code, words)) = rw_agents::harness::claude_model_refusal(&t, s.model) {
                        // The model itself refused (not one the account can use, or overloaded): said plainly,
                        // and the chat marks it unavailable for now (app/src/state/chat.ts).
                        event(json!({"event":"error","code":code,"message":words}))?;
                    } else {
                        event(json!({"event":"error","code":"provider","message":t}))?;
                    }
                    return Ok(());
                }
                for part in m["content"].as_array().into_iter().flatten() {
                    match part["type"].as_str() {
                        Some("tool_use") => {
                            let name = part["name"].as_str().unwrap_or("Tool");
                            event(json!({"event":"activity","tool":name,"action":action(name, &part["input"])}))?;
                        }
                        Some("text") => {
                            if let Some(t) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                event(json!({"event":"message","text":t}))?;
                            }
                        }
                        _ => {}
                    }
                }
                if m["stop_reason"] == "end_turn" {
                    event(json!({"event":"completed","session_id":session}))?;
                    return Ok(());
                }
            }
        }
        if interrupted {
            // Claude Code ends an interrupted message without an end_turn line once it's idle again.
            let t = tail(&c.screen, 600);
            if !busy(&t) && quiet.elapsed() > Duration::from_secs(2) {
                return Err(anyhow!("The turn was stopped."));
            }
            ensure!(quiet.elapsed() < Duration::from_secs(20), "The turn was stopped.");
        }
        // Waiting on a question in the terminal, with nothing written for a while.
        if quiet.elapsed() > Duration::from_secs(45)
            && let Some(q) = asking(&tail(&c.screen, 3000))
        {
            bail!(q);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_presses_escape_then_types_exit() {
        let mut keys = Vec::new();
        type_exit(&mut keys, Duration::ZERO);
        assert_eq!(keys, [&[0x1b][..], b"/exit", b"\r"].concat());
    }

    #[test]
    fn reads_the_terminal() {
        let id = new_session_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!("89ab".contains(&id[19..20]), "{id}");
        let raw = "\u{1b}[2K\u{1b}[1m❯\u{1b}[0m Try\u{1b}]8;id=x;https://claude.ai/code/session_01Y4?from=cli\u{1b}\\/rc active\u{1b}]8;;\u{1b}\\ ok\r\n";
        assert_eq!(plain(raw), "❯ Try/rc active ok\n");
        assert_eq!(link_in(raw).as_deref(), Some("https://claude.ai/code/session_01Y4"));
        assert!(asking("Do you trust the files in this folder?").unwrap().starts_with("trust:"));
        assert!(asking("❯ No, exit  Yes, I accept  Enter to confirm").is_some());
        assert!(asking("❯ Try \"refactor\"").is_none());
        // What Claude Code's status line looks like once its spaces are cursor moves.
        assert!(ready("──── ⏵⏵bypasspermissionson(shift+tabtocycle)·/rc/remote-controlisactive"));
        assert!(ready("⏵⏵ accept edits on (shift+tab to cycle)"));
        assert!(!ready("Starting…"));
        assert!(busy("✻Transmogrifying… · esctointerrupt") && busy("esc to interrupt"));
        assert!(asking("❯No,exitYes,IacceptEntertoconfirm·Esctocancel").is_some());
        assert_eq!(action("Bash", &json!({"command":"ffmpeg  -i a.mp4\n  out.mp4"})), "ffmpeg -i a.mp4 out.mp4");
    }
}

#[cfg(test)]
mod real {
    /// RW_LIVE_FOLDER=<a trusted film folder> cargo test -p rw-studio real_live_turn -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_live_turn() {
        let film = std::path::PathBuf::from(std::env::var("RW_LIVE_FOLDER").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let s = super::Start {
            dir: dir.path(),
            film: &film,
            chat: "probe",
            title: "test, ignore",
            resume: None,
            model: Some("haiku"),
            effort: None,
            env: rw_agents::harness::environment(),
        };
        let prompt = "Film tools and example argument lists: {}\nComposer attachments: []\n\nUser:\nRun `echo live-ok` with Bash, then reply with one short sentence.";
        let mut events = Vec::new();
        super::turn(&s, prompt, &|| false, &mut |e| {
            println!("event: {e}");
            events.push(e);
            Ok(())
        })
        .unwrap();
        assert!(events.iter().any(|e| e["event"] == "activity"), "no step");
        assert!(events.iter().any(|e| e["event"] == "completed"), "not completed");
        let live = super::list(dir.path());
        println!("live: {} link: {:?}", live.len(), live.first().and_then(|l| l.link.clone()));
        let session = events[0]["session_id"].as_str().unwrap().to_owned();
        let path = super::transcript(&std::path::PathBuf::from(crate::library::display(&film)), &session);
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            if v["type"] == "user" {
                println!("user line starts: {:?}", v["message"]["content"].to_string().chars().take(90).collect::<String>());
            }
        }
        let t = std::time::Instant::now();
        super::close(dir.path(), "probe");
        println!("closed in {:?}; still listed: {}", t.elapsed(), super::list(dir.path()).len());
    }
}
