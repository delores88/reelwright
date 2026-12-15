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
//! user's to answer: when Claude Code shows a question (its "Quick safety check" about the film's
//! folder, or any other), the film chat shows it as a card and types only the answer the user picks
//! there (0.9.2; 0.9.1 showed it as run-together text with no way to answer, so a new film's chat
//! never started). Reelwright never answers on its own and never pre-trusts a folder: Claude Code's
//! only lasting record of trust is its own ~/.claude.json, which every running Claude Code rewrites.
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

/// The terminal's recent output as it came (control sequences kept), for `question`.
fn raw_tail(screen: &Arc<Mutex<String>>, bytes: usize) -> String {
    let s = screen.lock().unwrap();
    let mut at = s.len().saturating_sub(bytes);
    while !s.is_char_boundary(at) {
        at += 1;
    }
    s[at..].to_owned()
}

/// Ask the user a question Claude Code shows, and type their answer. Returns false when they
/// chose not to answer (the chat stops). What the screen showed before goes, so the answered
/// question isn't read again.
fn answer(c: &mut Chat, q: &Question, ask: &mut Ask) -> Result<bool> {
    let pick = match ask(q) {
        // The trust card's "Trust this folder" is Claude Code's own yes, wherever it is in its list.
        Reply::Pick(_) if q.kind == "trust" => trust_yes(q).context("Claude Code's trust question has no yes to choose.")?,
        Reply::Pick(i) if i < q.options.len().max(1) => i,
        Reply::Pick(_) => bail!("That choice isn't one of the question's."),
        Reply::Cancel => return Ok(false),
    };
    c.screen.lock().unwrap().clear();
    c.input.write_all(&keys_for(q.focus, pick))?;
    c.input.flush()?;
    Ok(true)
}

/// How a chat asks the user a question Claude Code shows (and waits for the answer).
pub type Ask<'a> = dyn FnMut(&Question) -> Reply + 'a;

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

/// The terminal's text as it shows on screen: lines and spaces kept. The terminal sends spaces as
/// cursor moves ("Quick\x1b[1Csafety") and places lines by position, so this replays the moves on a
/// grid of `cols` columns instead of dropping them (which ran the words together).
fn render(raw: &str, cols: usize) -> String {
    let mut rows: Vec<Vec<char>> = vec![Vec::new()];
    let (mut r, mut c) = (0usize, 0usize);
    let mut it = raw.chars().peekable();
    let put = |rows: &mut Vec<Vec<char>>, r: usize, c: usize, ch: char| {
        while rows.len() <= r {
            rows.push(Vec::new());
        }
        let row = &mut rows[r];
        while row.len() <= c {
            row.push(' ');
        }
        row[c] = ch;
    };
    while let Some(ch) = it.next() {
        match ch {
            '\u{1b}' => match it.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut fin = ' ';
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            fin = d;
                            break;
                        }
                        params.push(d);
                    }
                    let nums: Vec<usize> = params.trim_start_matches('?').split(';').map(|p| p.parse().unwrap_or(0)).collect();
                    let n = nums.first().copied().unwrap_or(0).max(1);
                    match fin {
                        'C' => c += n,
                        'D' => c = c.saturating_sub(n),
                        'A' => r = r.saturating_sub(n),
                        'B' | 'E' => {
                            r += n;
                            if fin == 'E' {
                                c = 0;
                            }
                        }
                        'G' => c = n - 1,
                        'H' | 'f' => {
                            r = nums.first().copied().unwrap_or(1).max(1) - 1;
                            c = nums.get(1).copied().unwrap_or(1).max(1) - 1;
                        }
                        'X' => {
                            for k in 0..n {
                                if rows.get(r).is_some_and(|row| row.len() > c + k) {
                                    rows[r][c + k] = ' ';
                                }
                            }
                        }
                        'K' => {
                            if let Some(row) = rows.get_mut(r) {
                                match nums.first().copied().unwrap_or(0) {
                                    0 => row.truncate(c),
                                    1 => row.iter_mut().take(c + 1).for_each(|x| *x = ' '),
                                    _ => row.clear(),
                                }
                            }
                        }
                        'J' if nums.first().copied().unwrap_or(0) >= 2 => {
                            rows = vec![Vec::new()];
                            (r, c) = (0, 0);
                        }
                        'J' if nums.first().copied().unwrap_or(0) == 0 => {
                            if let Some(row) = rows.get_mut(r) {
                                row.truncate(c);
                            }
                            rows.truncate(r + 1);
                        }
                        _ => {}
                    }
                }
                Some(']') => {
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
            },
            '\r' => c = 0,
            '\n' => r += 1,
            '\u{8}' => c = c.saturating_sub(1),
            '\t' => c = (c / 8 + 1) * 8,
            ch if ch.is_control() => {}
            ch => {
                if c >= cols {
                    r += 1;
                    c = 0;
                }
                put(&mut rows, r, c, ch);
                c += 1;
            }
        }
    }
    rows.iter().map(|row| row.iter().collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

/// A question Claude Code shows in the terminal that only the user can answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Question {
    /// "trust" (may Claude Code work in this folder) or "other".
    pub kind: &'static str,
    /// What the screen says, as it shows (lines and spaces kept, borders left out).
    pub text: String,
    /// Its numbered choices, in order ("Yes, I trust this folder", "No, exit").
    pub options: Vec<String>,
    /// Which choice is picked now (the one Enter confirms), counted from 0.
    #[serde(skip)]
    pub focus: usize,
}

/// Claude Code's folder-trust question, by any of the words its versions have used: the older
/// "Do you trust the files in this folder?", 2.1's "Quick safety check: Is this a project you
/// created or one you trust?" with "Accessing workspace:", and the trust-a-folder choices.
fn is_trust(squashed: &str) -> bool {
    const SURE: [&str; 9] = [
        "trustthefilesinthisfolder",
        "doyoutrust",
        "workspacenottrusted",
        "quicksafetycheck",
        "oneyoutrust",
        "itrustthisfolder",
        "trustthisfolder",
        "trustthisproject",
        "workspacetrust",
    ];
    SURE.iter().any(|w| squashed.contains(w))
        || (squashed.contains("accessingworkspace") && squashed.contains("trust"))
        || (squashed.contains("trust") && (squashed.contains("folder") || squashed.contains("workspace") || squashed.contains("project")) && (squashed.contains("entertoconfirm") || squashed.contains("no,exit")))
}

/// A line drawn only with box characters (a dialog's border).
fn border(l: &str) -> bool {
    l.chars().all(|c| c.is_whitespace() || ('\u{2500}'..='\u{259f}').contains(&c) || "-=_|+".contains(c))
}

/// A choice's line: "❯ 1. Yes, I trust this folder" or "> No, exit" (the picked one) or
/// "    Yes, I trust this folder" → (picked, numbered, its words).
fn option_line(l: &str) -> (bool, bool, String) {
    let t = l.trim().trim_matches('│').trim();
    let picked = (t.starts_with('❯') || t.starts_with("> ")) && t.chars().nth(1).is_some_and(char::is_whitespace);
    let t = if picked { t.trim_start_matches(['❯', '>']).trim_start() } else { t };
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    match t.get(digits..).and_then(|r| r.strip_prefix('.')) {
        Some(rest) if digits > 0 && digits < 3 && rest.starts_with(' ') => (picked, true, rest.trim().to_owned()),
        _ => (picked, false, t.to_owned()),
    }
}

/// A question's choices and the one picked now: the block of lines around the picked one (Claude
/// Code 2.1's trust question has no numbers: "> No, exit" then "Yes, I trust this folder"), or
/// else every numbered line.
fn choices(lines: &[&str]) -> (Vec<String>, usize) {
    let real = |l: &str| !l.trim().is_empty() && !border(l);
    if let Some(at) = lines.iter().rposition(|l| option_line(l).0) {
        let mut top = at;
        while top > 0 && real(lines[top - 1]) && option_line(lines[top - 1]).1 == option_line(lines[at]).1 && option_line(lines[at]).1 {
            top -= 1;
        }
        let mut end = at;
        while end + 1 < lines.len() && real(lines[end + 1]) && !squash(lines[end + 1]).contains("entertoconfirm") {
            end += 1;
        }
        // Unnumbered: the block is the lines with no blank between them.
        if !option_line(lines[at]).1 {
            while top > 0 && real(lines[top - 1]) {
                top -= 1;
            }
        }
        let opts: Vec<String> = lines[top..=end].iter().filter(|l| real(l)).map(|l| option_line(l).2).collect();
        let focus = lines[top..=at].iter().filter(|l| real(l)).count() - 1;
        return (opts, focus);
    }
    let opts: Vec<String> = lines.iter().map(|l| option_line(l)).filter(|o| o.1).map(|o| o.2).collect();
    (opts, 0)
}

/// The question Claude Code is showing now, if any, read from the end of its screen.
fn question(raw: &str) -> Option<Question> {
    let screen = render(raw, 200);
    let low = squash(&screen);
    let trust = is_trust(&low);
    // The question is the last dialog on screen: from its top border (or the last 24 lines).
    let lines: Vec<&str> = screen.lines().collect();
    let (options, focus) = choices(&lines);
    let menu = low.contains("entertoconfirm") || (low.contains("esctocancel") && !options.is_empty());
    if !trust && !menu {
        return None;
    }
    let shown: Vec<String> = lines
        .iter()
        .map(|l| l.trim_end().trim_matches('│').trim_end())
        .filter(|l| !l.trim().is_empty() && !border(l))
        .map(|l| {
            // The common left margin goes; the rest of each line stays as shown.
            l.to_owned()
        })
        .collect();
    let keep: Vec<String> = shown.iter().rev().take(24).rev().cloned().collect();
    let margin = keep.iter().map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    let text = keep.iter().map(|l| l.get(margin..).unwrap_or(l).to_owned()).collect::<Vec<_>>().join("\n");
    Some(Question { kind: if trust { "trust" } else { "other" }, text, options, focus })
}

/// What the user answered to a question, from the app.
pub enum Reply {
    /// Pick this choice (counted from 0).
    Pick(usize),
    /// Leave the question unanswered: the chat stops here.
    Cancel,
}

/// The keys that pick choice `to` when `from` is picked now, then confirm it.
fn keys_for(from: usize, to: usize) -> Vec<u8> {
    let mut k = Vec::new();
    for _ in to..from {
        k.extend_from_slice(b"\x1b[A");
    }
    for _ in from..to {
        k.extend_from_slice(b"\x1b[B");
    }
    k.push(b'\r');
    k
}

/// The choice in a trust question that says yes.
fn trust_yes(q: &Question) -> Option<usize> {
    q.options.iter().position(|o| {
        let l = o.to_lowercase();
        l.starts_with("yes") || (l.contains("trust") && !l.starts_with("no"))
    })
}

/// Said when the user chose not to trust the film's folder.
pub const NOT_TRUSTED: &str = "Not trusted yet. Claude Code works in this film's folder only once you trust it; send a message again to be asked again.";

/// Claude Code is showing a question that only the user can answer (as text, for a chat with no
/// one to ask: the phone).
fn asking(screen: &str) -> Option<String> {
    let q = question(screen)?;
    if q.kind == "trust" {
        return Some("trust: Claude Code hasn't been told to trust this film's folder yet.".into());
    }
    Some(format!("Claude Code is asking a question on this PC before it continues:\n{}", q.text))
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
fn open(s: &Start, mut ask: Option<&mut Ask>) -> Result<Shared> {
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
        if let Some(q) = question(&raw_tail(&chat.screen, 64 * 1024)) {
            match ask.as_deref_mut() {
                // The user answers it in the app; then Claude Code carries on starting.
                Some(ask) => {
                    if !answer(&mut chat, &q, ask)? {
                        let _ = chat.pty.terminate();
                        bail!(if q.kind == "trust" { NOT_TRUSTED } else { "You didn't answer Claude Code's question, so the message wasn't sent." });
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                None => {
                    let _ = chat.pty.terminate();
                    bail!(asking(&raw_tail(&chat.screen, 64 * 1024)).unwrap_or_default());
                }
            }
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
    open(s, None)?;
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
pub fn turn(s: &Start, prompt: &str, stopped: &dyn Fn() -> bool, ask: &mut Ask, event: &mut dyn FnMut(Value) -> Result<()>) -> Result<()> {
    let shared = open(s, Some(&mut *ask))?;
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
            && let Some(q) = question(&raw_tail(&c.screen, 64 * 1024))
        {
            if !answer(&mut c, &q, ask)? {
                let _ = c.input.write_all(b"");
                let _ = c.input.flush();
                bail!("You didn't answer Claude Code's question, so this message stopped there.");
            }
            quiet = Instant::now();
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
        super::turn(&s, prompt, &|| false, &mut |_| super::Reply::Cancel, &mut |e| {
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

#[cfg(test)]
mod real_trust {
    /// The real Claude Code in a new film folder inside a temporary Library: its trust question comes
    /// to `ask` (the app's card), the yes is typed, and the message carries on. One one-word reply.
    /// cargo test -p rw-studio real_trust_then_reply -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_trust_then_reply() {
        let lib = tempfile::tempdir().unwrap();
        let film = lib.path().join("New project").join("Film A");
        std::fs::create_dir_all(&film).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let s = super::Start { dir: dir.path(), film: &film, chat: "trust", title: "test, ignore", resume: None, model: Some("haiku"), effort: None, env: rw_agents::harness::environment() };
        let mut asked = Vec::new();
        let mut events = Vec::new();
        let r = super::turn(
            &s,
            "Reply with the single word: ok",
            &|| false,
            &mut |q| {
                println!("asked ({}), choices {:?}:
{}", q.kind, q.options, q.text);
                asked.push(q.clone());
                // Trust: yes. Anything else: what Enter picks now (Claude Code's own default).
                super::Reply::Pick(q.focus)
            },
            &mut |e| {
                println!("event: {e}");
                events.push(e);
                Ok(())
            },
        );
        super::close(dir.path(), "trust");
        r.unwrap();
        // Claude Code may show a notice of its own after it (2.1.335 showed one about autocompaction).
        assert_eq!(asked.first().map(|q| q.kind), Some("trust"), "asked: {asked:?}");
        assert!(events.iter().any(|e| e["event"] == "completed"), "not completed");
    }
}

#[cfg(test)]
mod capture {
    /// Claude Code's first screen in a folder it hasn't been told to trust, raw, for the tests.
    /// Nothing is sent. RW_TRUST_DUMP=<file> cargo test -p rw-studio capture_trust_screen -- --ignored
    #[test]
    #[ignore]
    fn capture_trust_screen() {
        use std::io::Read;
        let lib = tempfile::tempdir().unwrap();
        let film = lib.path().join("New project").join("Film A");
        std::fs::create_dir_all(&film).unwrap();
        let exe = rw_agents::film::provider_executable("claude").unwrap();
        let args: Vec<std::ffi::OsString> = ["--permission-mode", "acceptEdits"].into_iter().map(Into::into).collect();
        let mut pty = rw_agents::OwnedPty::spawn(&exe, &args, &film, &rw_agents::harness::environment(), 200, 50).unwrap();
        let mut out = pty.output.take().unwrap();
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let b = std::sync::Arc::clone(&buf);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 16384];
            while let Ok(n) = out.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                b.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        });
        std::thread::sleep(std::time::Duration::from_secs(10));
        let _ = pty.terminate();
        std::fs::write(std::env::var("RW_TRUST_DUMP").unwrap(), &*buf.lock().unwrap()).unwrap();
    }
}

#[cfg(test)]
mod questions {
    use super::*;

    /// Claude Code 2.1.335's first screen in a folder it hasn't been told to trust, as its terminal
    /// sent it (captured by `capture_trust_screen`; the folder renamed). Spaces come as cursor moves.
    const TRUST_2_1: &str = "\u{1b}[?9001h\u{1b}[?1004h\u{1b}[?25l\u{1b}[2J\u{1b}[m\u{1b}[H\u{1b}]0;claude\u{7}\u{1b}[?25h\u{1b}[?25l\u{1b}[?2004h\u{1b}[?2031h\u{1b}[?1004h\u{1b}[38;2;255;193;7m\r\n────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\u{1b}[1m\u{1b}[3;2HAccessing\u{1b}[1Cworkspace:\u{1b}[m\u{1b}[1m\u{1b}[5;2HD:\\Library\\New\u{1b}[1Cproject\\Film\u{1b}[1CA\u{1b}[22m\u{1b}[7;2HQuick\u{1b}[1Csafety\u{1b}[1Ccheck:\u{1b}[1CIs\u{1b}[1Cthis\u{1b}[1Ca\u{1b}[1Cproject\u{1b}[1Cyou\u{1b}[1Ccreated\u{1b}[1Cor\u{1b}[1Cone\u{1b}[1Cyou\u{1b}[1Ctrust?\u{1b}[1C(Like\u{1b}[1Cyour\u{1b}[1Cown\u{1b}[1Ccode,\u{1b}[1Ca\u{1b}[1Cwell-known\u{1b}[1Copen\u{1b}[1Csource\u{1b}[1Cproject,\u{1b}[1Cor\u{1b}[1Cwork\u{1b}[1Cfrom\u{1b}[1Cyour\u{1b}[1Cteam).\u{1b}[1CIf\u{1b}[1Cnot,\u{1b}[1Ctake\u{1b}[1Ca\u{1b}[1Cmoment\u{1b}[1Cto\u{1b}[1Creview\u{1b}[1Cwhat's\u{1b}[1Cin\u{1b}[1Cthis\u{1b}[8;2Hfolder\u{1b}[1Cfirst.\u{1b}[10;2HClaude\u{1b}[1CCode'll\u{1b}[1Cbe\u{1b}[1Cable\u{1b}[1Cto\u{1b}[1Cread,\u{1b}[1Cedit,\u{1b}[1Cand\u{1b}[1Cexecute\u{1b}[1Cfiles\u{1b}[1Chere.\u{1b}[38;2;153;153;153m\u{1b}]8;id=u-1;https://code.claude.com/docs/en/security\u{1b}\\\u{1b}[12;2HSecurity guide\u{1b}[38;2;177;185;249m\u{1b}]8;;\u{1b}\\\u{1b}[14;2H>\u{1b}[1CNo,\u{1b}[1Cexit\u{1b}[m\u{1b}[15;4HYes,\u{1b}[1CI\u{1b}[1Ctrust\u{1b}[1Cthis\u{1b}[1Cfolder\u{1b}[38;2;153;153;153m\u{1b}[17;2HEnter\u{1b}[1Cto\u{1b}[1Cconfirm\u{1b}[1C·\u{1b}[1CEsc\u{1b}[1Cto\u{1b}[1Ccancel\u{1b}[m\u{1b}[>0q\u{1b}[?u\u{1b}]7501;?\u{7}";

    /// The older wording, in a box, with numbered choices.
    const TRUST_OLD: &str = "\u{1b}[2J\u{1b}[H╭────────────────────────────────────────────╮\r\n│\u{1b}[1CDo\u{1b}[1Cyou\u{1b}[1Ctrust\u{1b}[1Cthe\u{1b}[1Cfiles\u{1b}[1Cin\u{1b}[1Cthis\u{1b}[1Cfolder?\u{1b}[5C│\r\n│\u{1b}[1CD:\\Library\\Film\u{1b}[1CB\u{1b}[20C│\r\n│\u{1b}[44C│\r\n│\u{1b}[1C❯\u{1b}[1C1.\u{1b}[1CYes,\u{1b}[1Cproceed\u{1b}[25C│\r\n│\u{1b}[3C2.\u{1b}[1CNo,\u{1b}[1Cexit\u{1b}[28C│\r\n╰────────────────────────────────────────────╯\r\n\u{1b}[3CEnter\u{1b}[1Cto\u{1b}[1Cconfirm\u{1b}[1C·\u{1b}[1CEsc\u{1b}[1Cto\u{1b}[1Cexit\r\n";

    /// Some other question Claude Code asks first, positioned by row and column like 2.1's screens.
    const OTHER: &str = "\u{1b}[2J\u{1b}[H\u{1b}[3;2HWARNING:\u{1b}[1CClaude\u{1b}[1CCode\u{1b}[1Crunning\u{1b}[1Cin\u{1b}[1CBypass\u{1b}[1CPermissions\u{1b}[1Cmode\u{1b}[5;2HIn\u{1b}[1CBypass\u{1b}[1CPermissions\u{1b}[1Cmode,\u{1b}[2CClaude\u{1b}[1CCode\u{1b}[1Cwill\u{1b}[1Cnot\u{1b}[1Cask.\u{1b}[7;2H❯\u{1b}[1C1.\u{1b}[1CNo,\u{1b}[1Cexit\u{1b}[8;4H2.\u{1b}[1CYes,\u{1b}[1CI\u{1b}[1Caccept\u{1b}[10;2HEnter\u{1b}[1Cto\u{1b}[1Cconfirm\u{1b}[1C·\u{1b}[1CEsc\u{1b}[1Cto\u{1b}[1Ccancel";

    #[test]
    fn the_new_trust_wording_is_a_trust_question_with_its_choices() {
        let q = question(TRUST_2_1).expect("not seen as a question");
        assert_eq!(q.kind, "trust", "{q:?}");
        // Read as it shows: words apart, lines kept (it used to read "Isthisaprojectyoucrea").
        assert!(q.text.contains("Quick safety check: Is this a project you created or one you trust?"), "{}", q.text);
        assert!(q.text.contains("Accessing workspace:\n"), "{}", q.text);
        assert!(q.text.contains("D:\\Library\\New project\\Film A"), "{}", q.text);
        assert!(!q.text.contains('─'), "a border was kept: {}", q.text);
        assert_eq!(q.options, ["No, exit", "Yes, I trust this folder"]);
        assert_eq!(q.focus, 0);
        // Trust this folder: one down from "No, exit", then Enter.
        let yes = trust_yes(&q).unwrap();
        assert_eq!(yes, 1);
        assert_eq!(keys_for(q.focus, yes), b"\x1b[B\r");
        // The phone, which can't ask, still says it's the folder's trust.
        assert!(asking(TRUST_2_1).unwrap().starts_with("trust:"));
    }

    #[test]
    fn the_older_trust_wording_still_reads() {
        let q = question(TRUST_OLD).unwrap();
        assert_eq!(q.kind, "trust");
        assert!(q.text.contains("Do you trust the files in this folder?"), "{}", q.text);
        assert_eq!(q.options, ["Yes, proceed", "No, exit"]);
        assert_eq!(q.focus, 0);
        assert_eq!(keys_for(q.focus, trust_yes(&q).unwrap()), b"\r");
        assert!(asking("Do you trust the files in this folder?").unwrap().starts_with("trust:"));
    }

    #[test]
    fn trust_is_seen_by_other_words_too() {
        for s in [
            "Is this a project you created or one you trust?\n> No, exit\n  Yes, I trust this folder\nEnter to confirm",
            "Accessing workspace: D:\\Library\\X\nTrust this workspace?\nEnter to confirm",
            "Workspace not trusted. Run claude here first.",
            "Do you trust this folder?   ❯ 1. Yes  2. No",
        ] {
            assert_eq!(question(s).map(|q| q.kind), Some("trust"), "{s}");
        }
    }

    #[test]
    fn another_question_shows_as_on_screen_with_its_choices() {
        let q = question(OTHER).unwrap();
        assert_eq!(q.kind, "other");
        assert_eq!(
            q.text,
            "WARNING: Claude Code running in Bypass Permissions mode\nIn Bypass Permissions mode,  Claude Code will not ask.\n❯ 1. No, exit\n  2. Yes, I accept\nEnter to confirm · Esc to cancel"
        );
        assert_eq!(q.options, ["No, exit", "Yes, I accept"]);
        assert_eq!(keys_for(q.focus, 1), b"\x1b[B\r");
        assert_eq!(keys_for(1, 0), b"\x1b[A\r");
        assert!(asking(OTHER).unwrap().contains("\nIn Bypass Permissions mode,  Claude Code will not ask."));
    }

    #[test]
    fn its_prompt_and_its_work_are_no_question() {
        assert!(question("\u{1b}[2J\u{1b}[H────\r\n❯\u{1b}[1CTry\u{1b}[1C\"refactor\"\r\n────\r\n⏵⏵\u{1b}[1Caccept\u{1b}[1Cedits\u{1b}[1Con").is_none());
        assert!(question("✻ Transmogrifying… · esc to interrupt").is_none());
        assert!(question("I trust the folder structure is fine; the render is done.").is_none());
    }

    #[test]
    fn the_screen_keeps_spaces_and_lines() {
        assert_eq!(render("a\u{1b}[3Cb\r\nc\u{1b}[2;5Hd", 80), "a   b\nc   d");
        assert_eq!(render("abcdef\u{1b}[1;3H\u{1b}[K", 80), "ab");
        assert_eq!(render("x\u{1b}[2J\u{1b}[Hy", 80), "y");
    }
}
