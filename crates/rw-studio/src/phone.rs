//! Phone access. Claude chats run live (crate::live, 0.5.2): each is an interactive Claude Code
//! session with Remote Control on, so it's in the Claude app (Code) and on claude.ai/code while
//! Reelwright is open, including while a message is running. "Continue on your phone" brings an
//! older chat live without sending anything. Codex chats are Codex threads on this PC, so a phone
//! paired with the Codex app lists them, named after the chat.
//!
//! `sync` reads the AI's own transcript of each chat and keeps the messages sent from outside
//! Reelwright as the chat's turns. Reelwright never touches either program's sign-in, pairing or
//! folder trust.
use crate::{
    harness::{self, Outside},
    library, live,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

/// Transcripts already read, by path and change time, so a refresh reads only what changed.
static SEEN: LazyLock<Mutex<HashMap<PathBuf, SystemTime>>> = LazyLock::new(Mutex::default);
static CODEX_PATHS: LazyLock<Mutex<HashMap<String, PathBuf>>> = LazyLock::new(Mutex::default);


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
        // A long message typed into a live session can be kept as a paste marker.
        || t.starts_with("[Pasted text")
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

/// A Claude tool call as a history step: the command it ran, the file it read or wrote, the
/// pattern it searched for; the tool's name when there is nothing more to say (as the app's own
/// messages record them, rw-agents harness/claude.rs).
fn claude_step(part: &Value) -> (String, String) {
    let tool = part["name"].as_str().unwrap_or("Tool");
    let input = &part["input"];
    let what = match tool {
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => input["file_path"].as_str().or(input["notebook_path"].as_str()),
        "Glob" | "Grep" => input["pattern"].as_str(),
        _ => input["command"].as_str(),
    };
    (tool.to_owned(), what.filter(|s| !s.trim().is_empty()).unwrap_or(tool).to_owned())
}

/// A Codex tool call as a history step: a shell call's command (the script of `bash -lc`), or
/// the tool's name.
fn codex_step(p: &Value) -> Option<(String, String)> {
    let command = |c: &Value| match c {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            // ["bash", "-lc", "<script>"]: the script is what ran.
            match parts.as_slice() {
                [_, flag, script] if flag.starts_with('-') => Some((*script).to_owned()),
                [] => None,
                _ => Some(parts.join(" ")),
            }
        }
        _ => None,
    };
    match p["type"].as_str()? {
        "function_call" => {
            let name = p["name"].as_str().unwrap_or("Tool");
            let args: Value = p["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
            Some((name.to_owned(), command(&args["command"]).or_else(|| command(&args["cmd"])).unwrap_or_else(|| name.to_owned())))
        }
        "local_shell_call" => Some(("commandExecution".to_owned(), command(&p["action"]["command"]).unwrap_or_else(|| "shell".to_owned()))),
        "custom_tool_call" => {
            let name = p["name"].as_str().unwrap_or("Tool");
            Some((name.to_owned(), name.to_owned()))
        }
        _ => None,
    }
}

/// Whether one of the film's chats is working outside Reelwright right now: its AI session's
/// own transcript was written within `within`, and after `since` when that is given (the end of
/// the last message sent in Reelwright, whose own last lines are not outside work). With no
/// message running in Reelwright, that is a message sent to the chat from the phone or the web.
pub fn working_outside(dir: &Path, film: &Path, within: Duration, since: Option<SystemTime>) -> bool {
    harness::chat_sessions(dir).into_iter().any(|(_, provider, session)| {
        let path = if provider == "codex" { codex_transcript(&session) } else { claude_transcript(&folder(film), &session) };
        let written = path.and_then(|p| fs::metadata(p).ok()).and_then(|m| m.modified().ok());
        written.is_some_and(|t| t.elapsed().is_ok_and(|age| age <= within) && since.is_none_or(|s| t > s))
    })
}

/// Messages sent from outside Reelwright, each with the AI's last answer to it and the steps
/// it took for it.
fn outside(provider: &str, path: &Path) -> Vec<Outside> {
    let Ok(f) = File::open(path) else { return Vec::new() };
    let mut out: Vec<Outside> = Vec::new();
    let mut open = false; // the latest message is an outside one
    for (i, line) in BufReader::new(f).lines().map_while(Result::ok).enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let at = v["timestamp"].as_str().and_then(iso_ms).unwrap_or(0);
        let (role, text, key) = if provider == "codex" {
            let p = &v["payload"];
            if v["type"] == "response_item"
                && open
                && let Some(step) = codex_step(p)
                && let Some(last) = out.last_mut()
            {
                last.steps.push(step);
            }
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
            if v["type"] == "assistant"
                && open
                && let Some(last) = out.last_mut()
            {
                last.steps.extend(v["message"]["content"].as_array().into_iter().flatten().filter(|p| p["type"] == "tool_use").map(claude_step));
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
                out.push(Outside { key, text, reply: String::new(), at_ms: at, steps: Vec::new() });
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

/// Bring a film's Claude chat live on the phone without sending anything. Returns its link.
/// `tools_env` is the film's tool kit (ffmpeg, Blender), the same the app's own turns get.
pub fn start(dir: &Path, film: &Path, chat: &str, title: &str, tools_env: &BTreeMap<String, String>) -> Result<Option<String>> {
    let (provider, session) = harness::session_of(dir, chat).context("This chat has no Claude session yet. Send it a message first.")?;
    ensure!(provider == "claude", "Codex chats are on your phone already when it's paired with the Codex app on this PC.");
    let mut env = rw_agents::harness::environment();
    env.extend(tools_env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
    live::go_live(&live::Start { dir, film, chat, title, resume: Some(&session), model: None, effort: None, env })
}

/// The film's chats that are live on the phone now.
pub fn list(dir: &Path) -> Vec<live::LiveChat> {
    live::list(dir)
}

/// Take a chat off the phone (its live session closes) and keep what it did there. Returns how many phone messages are new.
pub fn stop(dir: &Path, film: &Path, chat: &str) -> Result<usize> {
    if live::close(dir, chat) {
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
        assert!(got[0].steps.is_empty());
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

    /// r1: a message sent to the film's chat from the phone keeps its steps too (the commands it
    /// ran, the files it wrote), read from the AI's own transcript; Reelwright's own messages
    /// and their steps are not taken twice.
    #[test]
    fn an_outside_message_keeps_its_steps() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.jsonl");
        let lines = [
            r#"{"type":"user","uuid":"a","timestamp":"2026-11-27T10:00:00.000Z","message":{"content":"Film tools and example argument lists: {}"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T10:00:05.000Z","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"rw assets index ."}}]}}"#,
            r#"{"type":"user","uuid":"b","timestamp":"2026-11-27T11:00:00.000Z","message":{"content":"Drop the second passage"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T11:00:02.000Z","message":{"content":[{"type":"text","text":"Cutting."},{"type":"tool_use","name":"Bash","input":{"command":"rw timeline cut . --source assets/talk.wav --keep s1 --keep s3 --replace"}}]}}"#,
            r#"{"type":"user","uuid":"t","timestamp":"2026-11-27T11:00:03.000Z","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T11:00:04.000Z","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"edit/timeline.json","old_string":"a","new_string":"b"}}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-27T11:00:09.000Z","message":{"content":[{"type":"text","text":"Done."}]}}"#,
        ];
        fs::write(&p, lines.join("\n")).unwrap();
        let got = outside("claude", &p);
        assert_eq!(got.len(), 1);
        let steps: Vec<(&str, &str)> = got[0].steps.iter().map(|(t, a)| (t.as_str(), a.as_str())).collect();
        assert_eq!(steps, [("Bash", "rw timeline cut . --source assets/talk.wav --keep s1 --keep s3 --replace"), ("Edit", "edit/timeline.json")]);
        let q = dir.path().join("x.jsonl");
        let lines = [
            r#"{"timestamp":"2026-11-27T12:00:00.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Check the joins"}]}}"#,
            r#"{"timestamp":"2026-11-27T12:00:01.000Z","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"rw timeline joins .\"]}"}}"#,
            r#"{"timestamp":"2026-11-27T12:00:02.000Z","type":"response_item","payload":{"type":"function_call_output","output":"{}"}}"#,
            r#"{"timestamp":"2026-11-27T12:00:03.000Z","type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"*** Begin Patch"}}"#,
            r#"{"timestamp":"2026-11-27T12:00:04.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"All clean."}]}}"#,
        ];
        fs::write(&q, lines.join("\n")).unwrap();
        let got = outside("codex", &q);
        let steps: Vec<(&str, &str)> = got[0].steps.iter().map(|(t, a)| (t.as_str(), a.as_str())).collect();
        assert_eq!(steps, [("shell", "rw timeline joins ."), ("apply_patch", "apply_patch")]);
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
