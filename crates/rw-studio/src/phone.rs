//! Phone access (0.5.1): a film's chats can be used from the user's phone through each AI's own
//! remote access, and what the chat did there joins the chat in Reelwright.
//!
//! - Claude: Reelwright runs Claude Code's Remote Control (`claude remote-control --session-id
//!   <the chat's session>`) in the film's folder while the chat is on the phone. The chat shows in
//!   the Claude app (Code) and on claude.ai/code. Closing Reelwright ends it.
//! - Codex: Reelwright's Codex chats are ordinary Codex threads on this PC, so a phone paired with
//!   the Codex app on this PC (Codex's own Remote access) lists them, named after the chat.
//!
//! Either way, `sync` reads the AI's own transcript of each chat and keeps the messages sent from
//! outside Reelwright as the chat's turns. Reelwright never touches either program's sign-in,
//! pairing or folder trust.
use crate::{
    harness::{self, Outside},
    library,
};
use anyhow::{Context, Result, bail, ensure};
use rw_agents::OwnedProcess;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Remote Control runs in its own kill-on-close job, so closing Reelwright ends phone access too.
struct Live {
    child: OwnedProcess,
    since_ms: u64,
}
static PHONE: LazyLock<Mutex<HashMap<(PathBuf, String), Live>>> = LazyLock::new(Mutex::default);
/// Transcripts already read, by path and change time, so a refresh reads only what changed.
static SEEN: LazyLock<Mutex<HashMap<PathBuf, SystemTime>>> = LazyLock::new(Mutex::default);
static CODEX_PATHS: LazyLock<Mutex<HashMap<String, PathBuf>>> = LazyLock::new(Mutex::default);

#[derive(Serialize)]
pub struct PhoneChat {
    pub chat: String,
    pub since_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

/// The folder the chat's sessions run in (the app's turns use the plain path, never `\\?\`).
fn folder(film: &Path) -> PathBuf {
    PathBuf::from(library::display(film))
}

/// Claude Code keeps a session's transcript in ~/.claude/projects/<folder with every other
/// character turned into '-'>/<session>.jsonl.
fn claude_transcript(folder: &Path, session: &str) -> Option<PathBuf> {
    let projects = home()?.join(".claude").join("projects");
    let encoded: String = folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let direct = projects.join(&encoded).join(format!("{session}.jsonl"));
    if direct.is_file() {
        return Some(direct);
    }
    fs::read_dir(&projects).ok()?.flatten().map(|e| e.path().join(format!("{session}.jsonl"))).find(|p| p.is_file())
}

/// Codex keeps a thread's transcript in ~/.codex/sessions/YYYY/MM/DD/rollout-<time>-<thread>.jsonl.
fn codex_transcript(session: &str) -> Option<PathBuf> {
    if let Some(p) = CODEX_PATHS.lock().unwrap().get(session).filter(|p| p.is_file()) {
        return Some(p.clone());
    }
    let tail = format!("-{session}.jsonl");
    let root = home()?.join(".codex");
    let mut stack = vec![root.join("sessions"), root.join("archived_sessions")];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&tail)) {
                CODEX_PATHS.lock().unwrap().insert(session.to_owned(), p.clone());
                return Some(p);
            }
        }
    }
    None
}

/// "2026-11-27T16:11:18.853Z" as milliseconds since 1970.
fn iso_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let ms = if b.get(19) == Some(&b'.') { s.get(20..23).and_then(|f| f.parse::<i64>().ok()).unwrap_or(0) } else { 0 };
    // Days from the civil date (the standard days-from-civil method).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(((days * 24 + hh) * 60 + mm) * 60 * 1000 + ss * 1000 + ms).ok()
}

/// A message Reelwright itself sent (its turns open with the film guide or the film's tool list),
/// or one the AI's program added (context, reminders, commands).
fn ours(text: &str) -> bool {
    let t = text.trim_start();
    t.is_empty()
        || t.starts_with('<')
        || t.starts_with("Film tools and example argument lists:")
        || t.starts_with("You are directing this film in its project folder.")
        || t.starts_with("Caveat:")
        || t.starts_with("[Request interrupted")
        || t.starts_with("# AGENTS.md")
}

fn texts(content: &Value, kinds: &[&str]) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|p| p["type"].as_str().is_some_and(|k| kinds.contains(&k)))
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// Messages sent from outside Reelwright, each with the AI's last answer to it.
fn outside(provider: &str, path: &Path) -> Vec<Outside> {
    let Ok(f) = File::open(path) else { return Vec::new() };
    let mut out: Vec<Outside> = Vec::new();
    let mut open = false; // the latest message is an outside one
    for (i, line) in BufReader::new(f).lines().map_while(Result::ok).enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let at = v["timestamp"].as_str().and_then(iso_ms).unwrap_or(0);
        let (role, text, key) = if provider == "codex" {
            let p = &v["payload"];
            if v["type"] != "response_item" || p["type"] != "message" {
                continue;
            }
            match p["role"].as_str() {
                Some("user") => ("user", texts(&p["content"], &["input_text"]), format!("codex-{i}")),
                Some("assistant") => ("assistant", texts(&p["content"], &["output_text"]), String::new()),
                _ => continue,
            }
        } else {
            if v["isMeta"] == true || v["isSidechain"] == true || v["isCompactSummary"] == true {
                continue;
            }
            match v["type"].as_str() {
                // A tool result is a "user" line too; it has no text part, so it is skipped below.
                Some("user") => ("user", texts(&v["message"]["content"], &["text"]), format!("claude-{}", v["uuid"].as_str().unwrap_or(&i.to_string()))),
                Some("assistant") => ("assistant", texts(&v["message"]["content"], &["text"]), String::new()),
                _ => continue,
            }
        };
        if text.trim().is_empty() {
            continue;
        }
        if role == "user" {
            open = !ours(&text);
            if open {
                out.push(Outside { key, text, reply: String::new(), at_ms: at });
            }
        } else if open && let Some(last) = out.last_mut() {
            // The AI's latest words to the message are its answer (earlier ones were progress notes).
            last.reply = text;
        }
    }
    out
}

/// Bring each chat's outside messages into the chat. Cheap when nothing changed. Returns how many are new.
pub fn sync(dir: &Path, film: &Path) -> usize {
    let mut added = 0;
    for (chat, provider, session) in harness::chat_sessions(dir) {
        let path = if provider == "codex" { codex_transcript(&session) } else { claude_transcript(&folder(film), &session) };
        let Some(path) = path else { continue };
        let Ok(modified) = fs::metadata(&path).and_then(|m| m.modified()) else { continue };
        if SEEN.lock().unwrap().get(&path) == Some(&modified) {
            continue;
        }
        let items = outside(&provider, &path);
        match harness::import_outside(dir, &chat, &session, items) {
            Ok(n) => {
                added += n;
                // Read again next time when a message was running (the import waits for it).
                if !harness::is_running(dir) {
                    SEEN.lock().unwrap().insert(path, modified);
                }
            }
            Err(_) => continue,
        }
    }
    added
}

/// Hand a film's Claude chat to the phone (Claude Code's Remote Control).
/// `tools_env` is the film's tool kit (ffmpeg, Blender), the same the app's own turns get.
pub fn start(dir: &Path, film: &Path, chat: &str, title: &str, tools_env: &BTreeMap<String, String>) -> Result<()> {
    let key = (dir.to_path_buf(), chat.to_owned());
    if let Some(l) = PHONE.lock().unwrap().get_mut(&key)
        && matches!(l.child.try_wait(), Ok(None))
    {
        return Ok(());
    }
    ensure!(!harness::is_running(dir), "A message is running in this film. It goes to the phone when it finishes.");
    let (provider, session) = harness::session_of(dir, chat).context("This chat has no Claude session yet. Send it a message first.")?;
    ensure!(provider == "claude", "Codex chats are on your phone already when it's paired with the Codex app on this PC.");
    let exe = rw_agents::film::provider_executable("claude")?;
    let name = format!("Reelwright · {}", title.chars().filter(|c| !c.is_control()).take(60).collect::<String>());
    fs::create_dir_all(dir)?;
    let log = dir.join("phone.log");
    let out = File::create(&log)?;
    let at = folder(film);
    let mut env = rw_agents::harness::environment();
    env.extend(tools_env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
    let args: Vec<OsString> = ["remote-control", "--session-id", &session, "--name", &name, "--permission-mode", "bypassPermissions"]
        .into_iter()
        .map(Into::into)
        .collect();
    let mut child = OwnedProcess::spawn(&exe, &args, &at, &env).context("Claude Code could not be started")?;
    for stream in [child.stdout.take(), child.stderr.take()].into_iter().flatten() {
        let mut to = out.try_clone()?;
        let mut from = stream;
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut from, &mut to);
        });
    }
    std::thread::sleep(Duration::from_secs(5));
    if let Some(code) = child.try_wait()? {
        let mut said = String::new();
        let _ = File::open(&log).and_then(|mut f| f.read_to_string(&mut said));
        let low = said.to_lowercase();
        if low.contains("not trusted") || low.contains("trust dialog") {
            bail!("trust: Claude Code hasn't been told to trust this film's folder yet.");
        }
        bail!("Claude's Remote Control stopped (code {code}): {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail"));
    }
    PHONE.lock().unwrap().insert(key, Live { child, since_ms: now_ms() });
    Ok(())
}

/// What Remote Control printed for the chat (its link to the session), when it is on the phone.
pub fn link(dir: &Path) -> Option<String> {
    let mut said = String::new();
    File::open(dir.join("phone.log")).ok()?.read_to_string(&mut said).ok()?;
    said.split_whitespace().find(|w| w.starts_with("https://")).map(|w| w.trim_end_matches(['.', ',', ')']).to_owned())
}

/// The film's chats that are on the phone now.
pub fn list(dir: &Path) -> Vec<PhoneChat> {
    let mut all = PHONE.lock().unwrap();
    all.retain(|_, l| matches!(l.child.try_wait(), Ok(None)));
    all.iter().filter(|((d, _), _)| d == dir).map(|((_, c), l)| PhoneChat { chat: c.clone(), since_ms: l.since_ms }).collect()
}

/// Take a chat back: stop Remote Control and bring the phone's messages into the chat. Returns how many.
pub fn stop(dir: &Path, film: &Path, chat: &str) -> Result<usize> {
    let live = PHONE.lock().unwrap().remove(&(dir.to_path_buf(), chat.to_owned()));
    if let Some(mut live) = live {
        let _ = live.child.terminate();
        std::thread::sleep(Duration::from_millis(300));
    }
    Ok(sync(dir, film))
}

/// Open Claude Code in a terminal in the Library folder (Claude Code's trust covers the folders
/// inside it, so every film there) or, for a film kept elsewhere, the film's own folder, so the user
/// can answer Claude Code's trust question once. Reelwright never answers it.
pub fn open_trust(film: &Path, library_root: &Path) -> Result<()> {
    let exe = rw_agents::film::provider_executable("claude")?;
    let (f, root) = (folder(film), folder(library_root));
    let at = if f.starts_with(&root) { root } else { f };
    let script = format!(
        "Set-Location -LiteralPath '{}'; Write-Host 'Answer Claude Code''s question about this folder. If you trust it, type /exit and close this window.'; & '{}'",
        at.display().to_string().replace('\'', "''"),
        exe.display().to_string().replace('\'', "''")
    );
    Command::new("cmd").args(["/c", "start", "Trust this film for Claude Code", "powershell", "-NoExit", "-Command", &script]).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_time_and_outside_messages() {
        assert_eq!(iso_ms("1970-01-01T00:00:01.250Z"), Some(1250));
        assert_eq!(iso_ms("2026-11-27T16:11:18.853Z"), Some(1_795_795_878_853));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.jsonl");
        let lines = [
            r#"{"type":"user","uuid":"a","timestamp":"2026-11-27T10:00:00.000Z","message":{"content":"Film tools and example argument lists: {}"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T10:00:05.000Z","message":{"content":[{"type":"text","text":"Rendered."}]}}"#,
            r#"{"type":"user","uuid":"b","timestamp":"2026-11-27T11:00:00.000Z","message":{"content":"Make the music quieter"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T11:00:02.000Z","message":{"content":[{"type":"text","text":"Lowering it."}]}}"#,
            r#"{"type":"user","uuid":"t","timestamp":"2026-11-27T11:00:03.000Z","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T11:00:09.000Z","message":{"content":[{"type":"text","text":"Done: music at -18 dB."}]}}"#,
        ];
        fs::write(&p, lines.join("\n")).unwrap();
        let got = outside("claude", &p);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].key, "claude-b");
        assert_eq!(got[0].text, "Make the music quieter");
        assert_eq!(got[0].reply, "Done: music at -18 dB.");
        let q = dir.path().join("x.jsonl");
        let lines = [
            r#"{"timestamp":"2026-11-27T10:00:00.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"You are directing this film in its project folder. Go."}]}}"#,
            r#"{"timestamp":"2026-11-27T12:00:00.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Is the render done?"}]}}"#,
            r#"{"timestamp":"2026-11-27T12:00:04.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Yes, out/cut.mp4."}]}}"#,
        ];
        fs::write(&q, lines.join("\n")).unwrap();
        let got = outside("codex", &q);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].text.as_str(), got[0].reply.as_str()), ("Is the render done?", "Yes, out/cut.mp4."));
    }
}

#[cfg(test)]
mod real {
    /// RW_TRANSCRIPT=<path> RW_PROVIDER=claude|codex cargo test -p rw-studio real_transcript -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_transcript() {
        let p = std::env::var("RW_TRANSCRIPT").unwrap();
        let got = super::outside(&std::env::var("RW_PROVIDER").unwrap(), std::path::Path::new(&p));
        println!("outside messages: {}", got.len());
        for o in got.iter().take(5) {
            println!("- {} | {} | reply {} chars", o.key, o.text.chars().take(60).collect::<String>(), o.reply.len());
        }
    }
}
