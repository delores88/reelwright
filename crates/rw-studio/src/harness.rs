//! Studio owns the turn, its process tree, and the association between a film and
//! the native provider thread. Providers work in the ordinary film directory.
use crate::{finishing::Toolkit, library};
use anyhow::{Context, Result, bail, ensure};
use rw_agents::OwnedProcess;
pub use rw_core::creative_artifacts;
pub use rw_core::creative_files::{Candidate, Version, candidates, versions};
use rw_core::{creative_artifacts::Inventory, creative_files, project};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub use studio_library::windows_ops::folder_id as film_id;

#[derive(Serialize)]
pub struct Request {
    pub request_id: String,
    /// The film's chat this message belongs to ("" is the film's first chat). One AI per chat.
    pub chat: String,
    pub provider: String,
    pub text: String,
    pub mode: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub behavior: Option<String>,
    pub attachments: Vec<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    pub request_id: String,
    /// The chat it belongs to; turns from before 0.4.2 are the film's first chat ("").
    #[serde(default)]
    pub chat: String,
    pub provider: String,
    pub text: String,
    pub reply: String,
    pub status: String,
    pub detail: String,
    pub started_ms: u64,
    pub version: Option<String>,
    pub artifacts: Vec<String>,
    /// What the AI did, in order (0.9.2): each tool call, command and file it wrote, kept in the
    /// film's history so the chat shows them after the message ends and after a restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// One plain line for what this message changed in the edit (`edit/timeline.json`), when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
}

/// One step of a message: the tool and what it did ("Bash", "rw timeline cut ..."), as the AI's
/// own session reported it.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Step {
    pub tool: String,
    pub action: String,
}

/// The most steps one message keeps, and the longest a step's words are kept: a history line
/// says what ran, it is not a copy of it (r1: 1000 steps of 4000 characters made one chatty
/// message 4 MB of history, and every later message and every read of the chat slower).
const MAX_STEPS: usize = 300;
const MAX_STEP_CHARS: usize = 300;
/// The most the film's whole history keeps of steps, in characters: past it the oldest
/// messages' steps go, each leaving one line that says so.
const MAX_STEPS_TOTAL: usize = 1_000_000;
/// The tool name of the line that stands for steps not kept.
const MORE: &str = "More";
/// What a key-like value becomes in a kept step.
const HIDDEN: &str = "[hidden]";

/// Something that happened in the film outside its chats, kept in its chat history (0.9.2):
/// "Timeline changed outside the chat" when another program wrote the edit.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Note {
    pub at_ms: u64,
    pub text: String,
}
/// The most notes a film keeps (the oldest go).
const MAX_NOTES: usize = 200;
/// A chat whose own session wrote its transcript this recently is taken to be working (on a
/// message sent from the phone or the web when none is running in Reelwright).
const OUTSIDE_WORK: std::time::Duration = std::time::Duration::from_secs(90);
/// A transcript written no later than this after a message sent in Reelwright ended still
/// counts as that message's own (the clocks of two files a moment apart).
const OUTSIDE_AFTER: std::time::Duration = std::time::Duration::from_secs(2);
/// Written (empty) in the film's chat folder each time a message sent in Reelwright ends.
const MESSAGE_ENDED: &str = "message-ended";
/// How the note starts for a change to the edit made while such a chat was working.
pub const OUTSIDE_CHAT_NOTE: &str = "Timeline changed while this film's chat was working on a message sent outside Reelwright (your phone or the web)";

#[derive(Serialize, Deserialize)]
struct Record {
    turn: Turn,
    signature: String,
    session: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Approval {
    request_id: String,
    tool: String,
    command: String,
}

#[derive(Clone, Serialize)]
pub struct Active {
    request_id: String,
    chat: String,
    activity: String,
    reply: String,
    approvals: Vec<Approval>,
}
/// One of the film's chats: locked to the AI that answered it (the last one, for chats from before 0.4.2).
#[derive(Clone, Serialize)]
pub struct Chat {
    pub id: String,
    pub provider: String,
    pub title: String,
    pub turns: usize,
    pub last_ms: u64,
}
#[derive(Serialize)]
pub struct State {
    pub turns: Vec<Turn>,
    pub active: Option<Active>,
    pub chats: Vec<Chat>,
    /// What happened in the film outside its chats, oldest first; every chat shows them in time order.
    pub notes: Vec<Note>,
}

fn valid_chat(id: &str) -> bool {
    id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn names(dir: &Path) -> HashMap<String, String> {
    File::open(dir.join("chat-names.json"))
        .ok()
        .and_then(|f| serde_json::from_reader(BufReader::new(f)).ok())
        .unwrap_or_default()
}

/// The film's chats, most recent first. A chat's title is the name the user gave it, or its first message.
pub fn chats(dir: &Path, turns: &[Turn]) -> Vec<Chat> {
    let named = names(dir);
    let mut out: Vec<Chat> = Vec::new();
    for t in turns {
        match out.iter_mut().find(|c| c.id == t.chat) {
            Some(c) => {
                c.provider = t.provider.clone();
                c.turns += 1;
                c.last_ms = c.last_ms.max(t.started_ms);
            }
            None => {
                // The first line the user typed (not the tray's standing-preferences line on top).
                let first = t
                    .text
                    .lines()
                    .map(str::trim)
                    .find(|l| {
                        !l.is_empty() && !l.starts_with("Standing preferences from the tool tray")
                    })
                    .unwrap_or("")
                    .trim_start_matches(['#', '*', '-', ' '])
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut title: String = first.chars().take(48).collect();
                if first.chars().count() > 48 {
                    title.push('…');
                }
                out.push(Chat {
                    id: t.chat.clone(),
                    provider: t.provider.clone(),
                    title,
                    turns: 1,
                    last_ms: t.started_ms,
                })
            }
        }
    }
    for c in &mut out {
        if let Some(n) = named.get(&c.id).filter(|n| !n.trim().is_empty()) {
            c.title = n.clone();
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.last_ms));
    out
}

/// Name one of the film's chats (an empty name goes back to its first message).
pub fn rename(dir: &Path, chat: &str, name: &str) -> Result<()> {
    ensure!(valid_chat(chat), "That chat does not exist.");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(name.chars().count() <= 80, "Use a name of up to 80 characters.");
    let mut all = names(dir);
    if name.is_empty() {
        all.remove(chat);
    } else {
        all.insert(chat.to_owned(), name);
    }
    fs::create_dir_all(dir)?;
    project::write(&dir.join("chat-names.json"), &all)
}

struct Running {
    view: Active,
    stopped: bool,
    child: Option<OwnedProcess>,
    /// The user's answer to a question Claude Code showed in a live chat: its ID and the choice
    /// (None: they chose not to answer).
    reply: Option<(String, Option<usize>)>,
}
type Live = Arc<Mutex<Running>>;
static RUNNING: LazyLock<Mutex<HashMap<PathBuf, Live>>> = LazyLock::new(Mutex::default);

fn lock(dir: &Path) -> Result<File> {
    fs::create_dir_all(dir)?;
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("active.lock"))?;
    f.try_lock()
        .context("Another Studio turn or restore is using this film.")?;
    Ok(f)
}

fn history(dir: &Path) -> Result<Vec<Record>> {
    match File::open(dir.join("turns.json")) {
        Ok(f) => Ok(serde_json::from_reader(BufReader::new(f)).context("Read film conversation")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn save(dir: &Path, records: &[Record]) -> Result<()> {
    project::write(&dir.join("turns.json"), &records)
}

pub fn baseline(dir: &Path, film: &Path) -> Result<Inventory> {
    fs::create_dir_all(dir)?;
    let path = dir.join("baseline.json");
    match File::open(&path) {
        Ok(f) => return Ok(serde_json::from_reader(BufReader::new(f))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let inventory = creative_artifacts::inventory(film)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(temp.as_file_mut(), &inventory)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok(inventory),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
        }
        Err(e) => Err(e.error.into()),
    }
}

/// A message is running in this film now.
pub fn is_running(dir: &Path) -> bool {
    running(dir).is_some()
}

/// The provider and session of a chat's latest turn (phone access continues that session).
pub fn session_of(dir: &Path, chat: &str) -> Option<(String, String)> {
    history(dir).ok()?.into_iter().rev().find(|r| r.turn.chat == chat && r.session.is_some()).map(|r| (r.turn.provider, r.session.unwrap()))
}

/// Delete a chat from the film for good: its messages and its name. Refused while a message runs
/// in the film. The AI's own copy of the conversation (Claude Code's or Codex's) is left alone.
/// Returns how many messages went.
pub fn delete_chat(dir: &Path, chat: &str) -> Result<usize> {
    ensure!(valid_chat(chat), "That chat does not exist.");
    let _lock = lock(dir).context("A message is running in this film. Delete the chat when it has finished.")?;
    let mut records = history(dir)?;
    let before = records.len();
    records.retain(|r| r.turn.chat != chat);
    let gone = before - records.len();
    ensure!(gone > 0, "That chat has no messages here.");
    save(dir, &records)?;
    let _ = rename(dir, chat, "");
    crate::live::close(dir, chat);
    Ok(gone)
}

/// Each chat's AI and its latest session, for reading what the chat did outside Reelwright.
pub fn chat_sessions(dir: &Path) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for r in history(dir).unwrap_or_default().into_iter().rev() {
        if let Some(session) = r.session
            && !out.iter().any(|(c, _, _)| *c == r.turn.chat)
        {
            out.push((r.turn.chat, r.turn.provider, session));
        }
    }
    out
}

/// A message a chat had outside Reelwright (on the phone), read from the AI's own transcript.
pub struct Outside {
    /// Stable for the message (the transcript's own ID or position), so it joins the chat once.
    pub key: String,
    pub text: String,
    pub reply: String,
    pub at_ms: u64,
    /// What the AI did for the message, in order, as its transcript has it: (tool, command or file).
    pub steps: Vec<(String, String)>,
}

/// Keep a chat's outside messages as its own turns, in time order; a reply that grew since is updated.
/// Returns how many are new. Skipped (Ok(0)) while a message runs in this film.
pub fn import_outside(dir: &Path, chat: &str, session: &str, items: Vec<Outside>) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let Ok(_lock) = lock(dir) else { return Ok(0) };
    let mut records = history(dir)?;
    let Some(provider) = records.iter().rev().find(|r| r.turn.chat == chat).map(|r| r.turn.provider.clone()) else { return Ok(0) };
    let (mut added, mut changed) = (0, false);
    for it in items {
        let id = format!("phone-{}", it.key);
        // The same record of its steps as a message sent in Reelwright gets (r1: they were dropped).
        let mut steps = Vec::new();
        for (tool, action) in &it.steps {
            keep_step(&mut steps, tool, action);
        }
        if let Some(r) = records.iter_mut().find(|r| r.turn.request_id == id) {
            if r.turn.reply != it.reply {
                r.turn.reply = it.reply;
                changed = true;
            }
            if r.turn.steps != steps {
                r.turn.steps = steps;
                changed = true;
            }
            continue;
        }
        let at = records.iter().position(|r| r.turn.started_ms > it.at_ms).unwrap_or(records.len());
        records.insert(at, Record {
            turn: Turn {
                request_id: id,
                chat: chat.to_owned(),
                provider: provider.clone(),
                text: it.text,
                reply: it.reply,
                status: "done".into(),
                detail: "On your phone".into(),
                started_ms: it.at_ms,
                version: None,
                artifacts: Vec::new(),
                steps,
                edit: None,
            },
            signature: String::new(),
            session: Some(session.to_owned()),
        });
        added += 1;
    }
    if added > 0 || changed {
        save(dir, &records)?;
    }
    Ok(added)
}

/// Whether a setting's or option's name says its value is a secret (`API_KEY`, `--token`,
/// `password`, `Authorization`). Names that only hold "key" as part of a word (ffmpeg's
/// `keyint`, `colorkey`, `-force_key_frames`) are not.
fn secret_name(name: &str) -> bool {
    let n = name.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
    ["token", "secret", "password", "passwd", "credential", "authorization", "apikey"].iter().any(|w| n.contains(w))
        || n == "key"
        || n == "auth"
        || ["_key", "-key", "_auth", "-auth"].iter().any(|e| n.ends_with(e))
}

/// Whether a word is a key by its shape: a known key prefix, or 40 or more letters and digits
/// with nothing between them, in both cases, four digits or more (a file's hash, all one case,
/// is not; nor is a path or a name with dots, dashes or underscores).
fn looks_like_key(w: &str) -> bool {
    let n = w.len();
    let of = |ok: fn(char) -> bool| w.chars().all(ok);
    let known = ["sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-"].iter().any(|p| w.starts_with(p)) && n >= 12
        || (w.starts_with("AKIA") && n >= 20 && of(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        || (w.starts_with("AIza") && n >= 30)
        || (w.starts_with("eyJ") && n >= 40 && w.matches('.').count() >= 2);
    known
        || (n >= 40
            && of(|c| c.is_ascii_alphanumeric())
            && w.chars().filter(char::is_ascii_digit).count() >= 4
            && w.chars().any(|c| c.is_ascii_lowercase())
            && w.chars().any(|c| c.is_ascii_uppercase()))
}

/// One line with its key-like values hidden: the value of a setting or option whose name says
/// secret (`API_KEY=...`, `--token ...`, `Authorization: Bearer ...`), and any word shaped like
/// a key. The names stay, so the history still says what ran.
fn hide_keys(line: &str) -> String {
    let quote = |c: char| matches!(c, '"' | '\'');
    let scheme = |w: &str| w.eq_ignore_ascii_case("bearer") || w.eq_ignore_ascii_case("basic");
    let mut out = String::with_capacity(line.len());
    let mut hide_next = false;
    for part in line.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        let space = &part[word.len()..];
        let bare = word.trim_matches(quote);
        if word.is_empty() {
            out.push_str(part);
            continue;
        }
        if hide_next {
            if scheme(bare) {
                out.push_str(part);
                continue;
            }
            hide_next = false;
            if !bare.starts_with("--") {
                out.push_str(HIDDEN);
                out.push_str(space);
                continue;
            }
        }
        match word.find(['=', ':']) {
            Some(at) if secret_name(&word[..at]) => {
                let value = &word[at + 1..];
                out.push_str(&word[..=at]);
                if value.trim_matches(quote).is_empty() || scheme(value.trim_matches(quote)) {
                    out.push_str(value);
                    hide_next = true;
                } else {
                    out.push_str(HIDDEN);
                }
                out.push_str(space);
                continue;
            }
            None if (bare.starts_with('-') && secret_name(bare)) || scheme(bare) => {
                hide_next = true;
                out.push_str(part);
                continue;
            }
            _ => {}
        }
        // A key by its shape, wherever it sits in the word.
        let mut piece = String::new();
        for c in word.chars() {
            if matches!(c, '=' | ':' | ',' | ';' | '"' | '\'' | '(' | ')') {
                out.push_str(if looks_like_key(&piece) { HIDDEN } else { &piece });
                piece.clear();
                out.push(c);
            } else {
                piece.push(c);
            }
        }
        out.push_str(if looks_like_key(&piece) { HIDDEN } else { &piece });
        out.push_str(space);
    }
    out
}

/// A step's words as the history keeps them: its first line (a heredoc's file text and the rest
/// of a long script are counted, not copied), key-like values hidden, MAX_STEP_CHARS at most.
fn step_words(action: &str) -> String {
    let clean: String = action.chars().filter(|c| !c.is_control() || *c == '\n').collect();
    let mut lines = clean.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = hide_keys(lines.next().unwrap_or(""));
    let more = lines.count();
    let mut out: String = first.chars().take(MAX_STEP_CHARS).collect();
    if first.chars().count() > MAX_STEP_CHARS {
        out.push('…');
    }
    if more > 0 {
        out.push_str(&format!(" (+{more} more line{})", if more == 1 { "" } else { "s" }));
    }
    out
}

fn more_words(n: usize) -> String {
    format!("{n} more step{} not kept in the history", if n == 1 { "" } else { "s" })
}

/// Keep a step in the message's history; the same step again (a provider repeating it) is none.
/// Past MAX_STEPS the last line counts the steps that came after.
fn keep_step(steps: &mut Vec<Step>, tool: &str, action: &str) {
    let action = step_words(action);
    let tool: String = tool.chars().filter(|c| !c.is_control()).take(80).collect();
    if steps.last().is_some_and(|s| s.tool == tool && s.action == action) {
        return;
    }
    if steps.len() > MAX_STEPS {
        let last = steps.last_mut().expect("the line that counts");
        let n = last.action.split(' ').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        last.action = more_words(n + 1);
    } else if steps.len() == MAX_STEPS {
        steps.push(Step { tool: MORE.into(), action: more_words(1) });
    } else {
        steps.push(Step { tool, action });
    }
}

/// Keep the film's whole history of steps under MAX_STEPS_TOTAL: the oldest messages' steps go
/// first, each leaving one line that says so. The newest message keeps its own.
fn trim_steps(records: &mut [Record]) {
    let size = |t: &Turn| t.steps.iter().map(|s| s.tool.len() + s.action.len() + 24).sum::<usize>();
    let mut total: usize = records.iter().map(|r| size(&r.turn)).sum();
    let older = records.len().saturating_sub(1);
    for r in &mut records[..older] {
        if total <= MAX_STEPS_TOTAL {
            break;
        }
        let n = r.turn.steps.len();
        if n <= 1 {
            continue;
        }
        total -= size(&r.turn);
        r.turn.steps = vec![Step { tool: MORE.into(), action: format!("{n} steps of this older message are no longer kept in the history") }];
        total += size(&r.turn);
    }
}

fn running(dir: &Path) -> Option<Live> {
    RUNNING.lock().unwrap().get(dir).cloned()
}
struct Lease<'a>(&'a Path);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        RUNNING.lock().unwrap().remove(self.0);
    }
}

fn interrupted(t: &mut Turn) {
    if t.status == "running" {
        t.status = "interrupted".into();
        t.detail = "Studio closed before this turn finished.".into();
    }
}

pub fn state(dir: &Path) -> Result<State> {
    let active = running(dir).map(|s| s.lock().unwrap().view.clone());
    let mut turns: Vec<_> = history(dir)?.into_iter().map(|r| r.turn).collect();
    if active.is_none() && lock(dir).is_ok() {
        for t in &mut turns {
            interrupted(t);
        }
    }
    let chats = chats(dir, &turns);
    Ok(State {
        turns,
        active,
        chats,
        notes: notes(dir),
    })
}

/* ------------------------------------------------------------ the edit seen from the chat (0.9.2) */

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The film's notes, oldest first.
pub fn notes(dir: &Path) -> Vec<Note> {
    File::open(dir.join("notes.json")).ok().and_then(|f| serde_json::from_reader(BufReader::new(f)).ok()).unwrap_or_default()
}

fn add_note(dir: &Path, text: String) -> Result<()> {
    let mut all = notes(dir);
    all.push(Note { at_ms: now_ms(), text });
    let extra = all.len().saturating_sub(MAX_NOTES);
    all.drain(..extra);
    fs::create_dir_all(dir)?;
    project::write(&dir.join("notes.json"), &all)
}

/// The edit as the film's chat history last accounted for it: after a chat's message, a save in
/// the Studio's own docks, or a change already noted. `edit-seen.json` holds its revision and bytes.
#[derive(Serialize, Deserialize)]
struct Seen {
    revision: String,
    /// The file as it was (text), so the next change can be described; None: there was no edit.
    text: Option<String>,
}

fn edit_bytes(film: &Path) -> Option<Vec<u8>> {
    fs::read(crate::timeline::file(film)).ok()
}

fn seen(dir: &Path) -> Option<Seen> {
    File::open(dir.join("edit-seen.json")).ok().and_then(|f| serde_json::from_reader(BufReader::new(f)).ok())
}

fn remember_edit(dir: &Path, bytes: Option<&[u8]>) -> Result<()> {
    let s = Seen {
        revision: bytes.map(crate::timeline::revision_of).unwrap_or_default(),
        text: bytes.map(|b| String::from_utf8_lossy(b).into_owned()),
    };
    fs::create_dir_all(dir)?;
    project::write(&dir.join("edit-seen.json"), &s)
}

/// The Studio itself wrote the edit (a save, Undo, a new edit, an import, a transcript cut): it's
/// the user's own change in Reelwright, so it isn't "outside the chat". Call after the write.
pub fn edit_written_by_studio(dir: &Path, film: &Path) {
    let _ = remember_edit(dir, edit_bytes(film).as_deref());
}

/// When the edit changed since the film's chat history last accounted for it, and no message is
/// running in the film (a message's own changes are its own), note "Timeline changed outside the
/// chat" with what changed, and return that line. The first look at a film only remembers it.
pub fn note_outside_edit(dir: &Path, film: &Path) -> Option<String> {
    if is_running(dir) {
        return None;
    }
    let _lock = lock(dir).ok()?;
    outside_edit(dir, film)
}

/// `note_outside_edit` with the film's lock already held (and a message not yet running).
fn outside_edit(dir: &Path, film: &Path) -> Option<String> {
    let now = edit_bytes(film);
    let revision = now.as_deref().map(crate::timeline::revision_of).unwrap_or_default();
    let Some(was) = seen(dir) else {
        let _ = remember_edit(dir, now.as_deref());
        return None;
    };
    if was.revision == revision {
        return None;
    }
    // A file being written right now (not an edit yet) is looked at again next time.
    if now.as_deref().is_some_and(|b| crate::timeline::parse(b).is_err()) {
        return None;
    }
    let what = crate::timeline::describe::describe_bytes(was.text.as_deref().map(str::as_bytes), now.as_deref());
    // No message sent in Reelwright is running, but one of the film's chats may be working on a
    // message sent to it from the phone or the web: its own session's transcript was just written.
    // That change is the chat's, as far as can be told, and the note says so (r1: it said "outside
    // the chat" for the chat's own phone-driven work).
    // Written since the last message sent in Reelwright ended, that is: the lines that message
    // left in the transcript are its own, not outside work.
    let since = fs::metadata(dir.join(MESSAGE_ENDED)).and_then(|m| m.modified()).ok().map(|t| t + OUTSIDE_AFTER);
    let line = if crate::phone::working_outside(dir, film, OUTSIDE_WORK, since) {
        format!("{OUTSIDE_CHAT_NOTE}: {what}")
    } else {
        format!("Timeline changed outside the chat: {what}")
    };
    add_note(dir, line.clone()).ok()?;
    let _ = remember_edit(dir, now.as_deref());
    Some(line)
}

pub fn restore(dir: &Path, film: &Path, turn: &str) -> Result<Version> {
    let _lease = lock(dir)?;
    creative_files::restore(film, turn)
}

pub fn stop(dir: &Path, id: &str) -> Result<()> {
    let live = running(dir).context("This turn has already ended.")?;
    let mut live = live.lock().unwrap();
    ensure!(live.view.request_id == id, "That turn has already ended.");
    live.stopped = true;
    if let Some(child) = &mut live.child {
        child.terminate()?;
    }
    Ok(())
}

fn write_input(child: &mut OwnedProcess, data: Value) -> Result<()> {
    let mut input = child
        .stdin
        .as_mut()
        .context("The session input is closed.")?;
    serde_json::to_writer(&mut input, &data)?;
    input.write_all(b"\n")?;
    input.flush()?;
    Ok(())
}

pub fn answer(dir: &Path, id: &str, approval: &str, allow: bool) -> Result<()> {
    let live = running(dir).context("This turn has already ended.")?;
    let mut live = live.lock().unwrap();
    ensure!(
        !live.stopped && live.view.request_id == id,
        "That turn has already ended."
    );
    let index = live
        .view
        .approvals
        .iter()
        .position(|a| a.request_id == approval)
        .context("This command is no longer awaiting approval.")?;
    write_input(
        live.child.as_mut().context("The session has ended.")?,
        json!({"type":"approval","request_id":approval,"allow":allow}),
    )?;
    live.view.approvals.remove(index);
    Ok(())
}

/// The user's answer to a question Claude Code showed in a live chat (`question` event): the
/// choice, counted from 0, or None to leave it unanswered.
pub fn answer_live(dir: &Path, id: &str, question: &str, choice: Option<usize>) -> Result<()> {
    let live = running(dir).context("This turn has already ended.")?;
    let mut live = live.lock().unwrap();
    ensure!(!live.stopped && live.view.request_id == id, "That turn has already ended.");
    live.reply = Some((question.to_owned(), choice));
    Ok(())
}

struct Protocol {
    session: Option<String>,
    completed: bool,
    failure: Option<(String, String)>,
}
impl Protocol {
    fn event(&mut self, live: &Live, e: &Value) -> Result<()> {
        let val =
            |key: &str| -> Result<&str> { e[key].as_str().context("Incomplete provider event.") };
        let mut live = live.lock().unwrap();
        ensure!(
            !self.completed && self.failure.is_none(),
            "Unexpected event after the end of the turn."
        );
        match val("event")? {
            "session_started" => {
                let id = val("session_id")?;
                ensure!(
                    !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control),
                    "Invalid provider conversation."
                );
                ensure!(
                    self.session.as_deref().is_none_or(|prev| prev == id),
                    "Unexpected provider conversation."
                );
                self.session = Some(id.to_owned());
            }
            "activity" => live.view.activity = format!("{} · {}", val("tool")?, val("action")?),
            "message" => {
                let text = val("text")?;
                ensure!(
                    live.view.reply.len() + text.len() <= 8 * 1024 * 1024,
                    "The reply exceeded 8 MiB."
                );
                // Separate messages, so "...the sheet." and "I made..." never run together.
                if !live.view.reply.is_empty() && !text.starts_with(char::is_whitespace) {
                    live.view.reply.push_str("

");
                }
                live.view.reply.push_str(text);
            }
            "approval_request" => {
                let id = val("request_id")?;
                ensure!(
                    !id.is_empty() && !live.view.approvals.iter().any(|a| a.request_id == id),
                    "Invalid approval ID."
                );
                live.view.approvals.push(Approval {
                    request_id: id.into(),
                    tool: val("tool")?.into(),
                    command: val("command")?.into(),
                });
            }
            "completed" => {
                ensure!(
                    self.session.as_deref() == Some(val("session_id")?)
                        && live.view.approvals.is_empty(),
                    "Incomplete provider conversation."
                );
                self.completed = true;
            }
            "provider_limit" => {
                let detail = e["resets_at"]
                    .as_str()
                    .or(e["reset_hint"].as_str())
                    .unwrap_or("The provider reported a usage limit.");
                self.failure = Some(("provider_limit".into(), detail.into()));
            }
            "error" => self.failure = Some((val("code")?.into(), val("message")?.into())),
            _ => bail!("Unrecognized provider event."),
        }
        Ok(())
    }
}

fn drain(child: &mut OwnedProcess) -> Result<i32> {
    let start = Instant::now();
    loop {
        if let Some(code) = child.try_wait()? {
            if !child.idle()? {
                child.terminate()?;
            }
            return Ok(code);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "The provider did not exit after closing its stream."
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[allow(clippy::too_many_arguments)]
fn perform(
    live: &Live,
    exe: &Path,
    args: &[OsString],
    film: &Path,
    env: &std::collections::BTreeMap<OsString, OsString>,
    prompt: String,
    protocol: &mut Protocol,
    provider: &str,
    redact: &dyn Fn(&mut Value),
    mut emit: impl FnMut(&Value) -> Result<()>,
) -> Result<()> {
    let stdout = {
        let mut live = live.lock().unwrap();
        ensure!(!live.stopped, "The turn was stopped.");
        let mut child = OwnedProcess::spawn(exe, args, film, env)?;
        let output = child.stdout.take().context("Missing session output.")?;
        // The adapter's stderr is diagnostic. Drain it without recording provider content.
        let mut err = child
            .stderr
            .take()
            .context("Missing session diagnostic stream.")?;
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut err, &mut std::io::sink());
        });
        write_input(&mut child, json!({"type":"prompt","text":prompt}))?;
        live.child = Some(child);
        output
    };
    let mut stream = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let bytes = (&mut stream)
            .take(1024 * 1024 + 1)
            .read_until(b'\n', &mut line)?;
        if bytes == 0 {
            break;
        }
        ensure!(bytes <= 1024 * 1024, "Provider event exceeded 1 MiB.");
        let mut event: Value = serde_json::from_slice(&line).context("Invalid provider event.")?;
        redact(&mut event);
        ensure!(
            event["provider"] == provider,
            "Received an event for a different provider."
        );
        protocol.event(live, &event)?;
        emit(&event)?;
    }
    // Stop can still terminate a process that closed stdout but has not exited.
    let mut child = live
        .lock()
        .unwrap()
        .child
        .take()
        .context("The session process has ended.")?;
    let code = drain(&mut child)?;
    ensure!(
        protocol.failure.is_some() || (code == 0 && protocol.completed),
        "The provider ended before confirming this turn."
    );
    Ok(())
}

/// What differs between where a chat works: a film folder (film chats) or a
/// setup workspace (`crate::socials` setup chats). The turn itself, its record
/// format, Stop, approvals and resume are the same for both.
pub(crate) trait Place {
    /// The folder the provider works in (its working directory).
    fn folder(&self) -> &Path;
    /// The words on the running line before the provider answers.
    fn opening(&self) -> &'static str;
    /// Get the folder ready and return the prompt for this message.
    fn prepare(&mut self, req: &Request) -> Result<String>;
    /// Harness options beyond provider, mode, folder, resume, model, effort and title.
    fn args(&self) -> Vec<OsString> {
        Vec::new()
    }
    fn env(&self) -> std::collections::BTreeMap<OsString, OsString>;
    /// A film whose Claude chats run live (crate::live); setup chats never do.
    fn live_film(&self) -> Option<&Path> {
        None
    }
    /// After the provider has finished: what the turn made.
    fn finish(&mut self, _turn: &mut Turn) {}
    /// Hide stored secrets in an event before it is recorded or shown (setup chats).
    fn redact(&self, _event: &mut Value) {}
    /// Hide stored secrets in a turn record before it is saved.
    fn redact_turn(&self, _turn: &mut Turn) {}
}

struct FilmPlace<'a> {
    dir: &'a Path,
    film: &'a Path,
    ordinary: PathBuf,
    kit: &'a Toolkit,
    before: Option<Inventory>,
    /// The edit's file as the message began (None: no edit).
    edit_before: Option<Vec<u8>>,
}
impl Place for FilmPlace<'_> {
    fn folder(&self) -> &Path {
        &self.ordinary
    }
    fn opening(&self) -> &'static str {
        "Opening film"
    }
    fn prepare(&mut self, req: &Request) -> Result<String> {
        let film = self.film;
        creative_files::prepare(film)?;
        let _ = baseline(self.dir, film)?;
        let attached = rw_agents::attachments::prepare(film, &req.attachments)?;
        self.before = Some(creative_artifacts::inventory(film)?);
        // A change someone else made since the history last saw the edit is theirs, noted now,
        // not this message's.
        let _ = outside_edit(self.dir, film);
        self.edit_before = edit_bytes(film);
        Ok(format!(
            "Film tools and example argument lists: {}\nComposer attachments: {}\nComposer preference: {}\nFor deliverables, optionally write out/artifacts.json with an artifacts array containing project-relative path and title in display order. Other generated files are also visible in Studio.\n\nUser:\n{}",
            serde_json::to_string(self.kit)?,
            serde_json::to_string(&attached)?,
            req.behavior
                .as_deref()
                .unwrap_or("ask_before_large_changes"),
            req.text
        ))
    }
    fn env(&self) -> std::collections::BTreeMap<OsString, OsString> {
        let mut env = rw_agents::harness::environment();
        env.extend(self.kit.env.iter().map(|(k, v)| (k.into(), v.into())));
        env
    }
    fn live_film(&self) -> Option<&Path> {
        Some(self.film)
    }
    fn finish(&mut self, t: &mut Turn) {
        let film = self.film;
        // What the message did to the edit, in one line; the history accounts for the edit from here.
        let after = edit_bytes(film);
        let rev = |b: &Option<Vec<u8>>| b.as_deref().map(crate::timeline::revision_of).unwrap_or_default();
        if rev(&self.edit_before) != rev(&after) {
            t.edit = Some(crate::timeline::describe::describe_bytes(self.edit_before.as_deref(), after.as_deref()));
        }
        let _ = remember_edit(self.dir, after.as_deref());
        let _ = fs::write(self.dir.join(MESSAGE_ENDED), b"");
        let Some(before) = self.before.take() else { return };
        match creative_artifacts::list(film, &before) {
            Ok(items) => {
                t.artifacts = items
                    .into_iter()
                    .filter(|a| a.changed)
                    .map(|a| a.path)
                    .collect()
            }
            Err(e) => t
                .detail
                .push_str(&format!(" Could not list changed artifacts: {e}")),
        }
        match creative_files::snapshot(film, &t.request_id) {
            Ok(v) => t.version = Some(v.turn_id),
            Err(e) => {
                if t.status == "done" {
                    t.status = "failed".into();
                }
                t.detail
                    .push_str(&format!(" Could not save the output version: {e}"));
            }
        }
    }
}

pub fn send(
    dir: &Path,
    film: &Path,
    exe: &Path,
    kit: &Toolkit,
    req: Request,
    emit: impl Fn(Value),
) -> Result<Turn> {
    // The chat converts log footage with the same LUTs the Studio uses (the GUIDE names them).
    for log in [crate::logfootage::Log::Slog3Cine, crate::logfootage::Log::Slog3] {
        let _ = crate::logfootage::lut_file(&film.join("work").join(".luts"), log);
    }
    let mut place = FilmPlace { dir, film, ordinary: PathBuf::from(library::display(film)), kit, before: None, edit_before: None };
    run(dir, exe, req, &mut place, emit)
}

/// One message in a chat, wherever it works: the shared turn engine.
pub(crate) fn run(
    dir: &Path,
    exe: &Path,
    req: Request,
    place: &mut dyn Place,
    emit: impl Fn(Value),
) -> Result<Turn> {
    ensure!(
        matches!(req.provider.as_str(), "codex" | "claude")
            && matches!(req.mode.as_str(), "auto" | "manual" | "bypass"),
        "Choose a provider and an approval mode."
    );
    ensure!(
        !req.text.trim().is_empty() && req.text.len() <= 64 * 1024,
        "Enter a prompt of up to 64 KiB."
    );
    ensure!(
        !req.request_id.is_empty()
            && req.request_id.len() <= 128
            && req
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "Invalid request ID."
    );
    ensure!(valid_chat(&req.chat), "That chat does not exist.");
    let ordinary = place.folder().to_path_buf();
    let _lock = lock(dir)?;
    let mut records = history(dir)?;
    let signature = format!("{:x}", Sha256::digest(serde_json::to_vec(&req)?));
    for r in &mut records {
        interrupted(&mut r.turn);
    }
    if let Some(old) = records.iter().find(|r| r.turn.request_id == req.request_id) {
        ensure!(
            old.signature == signature,
            "That request ID belongs to a different message."
        );
        return Ok(old.turn.clone());
    }
    // One AI per chat: the conversation is that AI's own, so another AI starts a chat of its own.
    if let Some(last) = records.iter().rev().find(|r| r.turn.chat == req.chat) {
        let name = |p: &str| if p == "codex" { "Codex" } else { "Claude" };
        ensure!(
            last.turn.provider == req.provider,
            "This chat uses {}. Start a new {} chat to use {}.",
            name(&last.turn.provider),
            name(&req.provider),
            name(&req.provider)
        );
    }
    let resume = records
        .iter()
        .rev()
        .find(|r| r.turn.chat == req.chat && r.turn.provider == req.provider && r.session.is_some())
        .and_then(|r| r.session.clone());
    let started_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let turn = Turn {
        request_id: req.request_id.clone(),
        chat: req.chat.clone(),
        provider: req.provider.clone(),
        text: req.text.clone(),
        reply: String::new(),
        status: "running".into(),
        detail: String::new(),
        started_ms,
        version: None,
        artifacts: Vec::new(),
        steps: Vec::new(),
        edit: None,
    };
    let live = Arc::new(Mutex::new(Running {
        view: Active {
            request_id: req.request_id.clone(),
            chat: req.chat.clone(),
            activity: place.opening().into(),
            reply: String::new(),
            approvals: vec![],
        },
        stopped: false,
        child: None,
        reply: None,
    }));
    RUNNING
        .lock()
        .unwrap()
        .insert(dir.into(), Arc::clone(&live));
    let _lease = Lease(dir);
    let prompt = place.prepare(&req)?;
    let mut args: Vec<OsString> = [
        "harness",
        "--provider",
        &req.provider,
        "--mode",
        &req.mode,
        "--film",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    args.push(ordinary.as_os_str().to_owned());
    for (flag, value) in [
        ("--resume", resume.as_ref()),
        ("--model", req.model.as_ref()),
        ("--effort", req.effort.as_ref()),
    ] {
        if let Some(v) = value.filter(|v| !v.is_empty() && *v != "auto") {
            args.extend([flag.into(), v.into()]);
        }
    }
    let title = {
        let turns: Vec<Turn> = records.iter().map(|r| r.turn.clone()).chain(std::iter::once(turn.clone())).collect();
        chats(dir, &turns).into_iter().find(|c| c.id == req.chat).map(|c| c.title).filter(|t| !t.trim().is_empty())
    };
    if let Some(title) = &title {
        args.extend(["--title".into(), title.clone().into()]);
    }
    args.extend(place.args());
    let env = place.env();
    let mut turn = turn;
    place.redact_turn(&mut turn);
    records.push(Record {
        turn,
        signature,
        session: None,
    });
    save(dir, &records)?;
    let index = records.len() - 1;
    let mut protocol = Protocol {
        session: resume.clone(),
        completed: false,
        failure: None,
    };
    let mut on_event = |e: &Value| -> Result<()> {
        if e["event"] == "session_started" {
            records[index].session = e["session_id"].as_str().map(String::from);
            save(dir, &records)?;
        }
        if e["event"] == "activity" {
            keep_step(&mut records[index].turn.steps, e["tool"].as_str().unwrap_or(""), e["action"].as_str().unwrap_or(""));
        }
        emit(e.clone());
        Ok(())
    };
    // Claude chats run live (0.5.2): an interactive Claude Code session with Remote Control on, so
    // the chat is on the user's phone while it works. RW_LIVE_CLAUDE=0 uses the one-shot runner.
    let live_film = place.live_film().map(Path::to_path_buf).filter(|_| req.provider == "claude" && req.mode == "bypass" && std::env::var_os("RW_LIVE_CLAUDE").is_none_or(|v| v != "0"));
    let result = if let Some(film) = &live_film {
        let start = crate::live::Start {
            dir,
            film,
            chat: &req.chat,
            title: title.as_deref().unwrap_or("Film chat"),
            resume: resume.as_deref(),
            model: req.model.as_deref(),
            effort: req.effort.as_deref(),
            env: env.clone(),
        };
        let stopped = || live.lock().unwrap().stopped;
        // A question Claude Code shows (its folder trust, or any other): a card in the chat, and the
        // chat waits for the user's answer there (Stop ends the wait).
        let mut asked = 0usize;
        let rid = req.request_id.clone();
        let mut ask = |q: &crate::live::Question| -> crate::live::Reply {
            asked += 1;
            let id = format!("live-{asked}");
            live.lock().unwrap().reply = None;
            emit(json!({"event":"question","id":id,"kind":q.kind,"text":q.text,"options":q.options,"folder":ordinary.display().to_string(),"request":rid}));
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let mut l = live.lock().unwrap();
                if l.stopped {
                    return crate::live::Reply::Cancel;
                }
                if let Some((qid, choice)) = l.reply.take() {
                    if qid == id {
                        return choice.map_or(crate::live::Reply::Cancel, crate::live::Reply::Pick);
                    }
                }
            }
        };
        crate::live::turn(&start, &prompt, &stopped, &mut ask, &mut |e| {
            protocol.event(&live, &e)?;
            on_event(&e)
        })
        .and_then(|()| {
            ensure!(protocol.failure.is_some() || protocol.completed, "The film session ended without finishing its reply.");
            Ok(())
        })
    } else {
        perform(&live, exe, &args, &ordinary, &env, prompt, &mut protocol, &req.provider, &|e| place.redact(e), &mut on_event)
    };
    let mut l = live.lock().unwrap();
    // On protocol errors dispose of the adapter and descendants before reading outputs.
    if let Some(mut child) = l.child.take() {
        child.terminate()?;
        drain(&mut child)?;
    }
    let t = &mut records[index].turn;
    t.reply = std::mem::take(&mut l.view.reply);
    (t.status, t.detail) = if l.stopped {
        ("stopped".into(), "The turn was stopped.".into())
    } else if let Some(failure) = protocol.failure {
        failure
    } else if let Err(e) = result {
        ("failed".into(), e.to_string())
    } else {
        ("done".into(), String::new())
    };
    drop(l);
    place.finish(t);
    place.redact_turn(t);
    let result = t.clone();
    trim_steps(&mut records);
    save(dir, &records)?;
    drop(_lease);
    emit(json!({"event":"finished","provider":req.provider,"turn":result}));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(chat: &str, provider: &str, text: &str, ms: u64) -> Turn {
        Turn {
            request_id: format!("r{ms}"),
            chat: chat.into(),
            provider: provider.into(),
            text: text.into(),
            reply: String::new(),
            status: "done".into(),
            detail: String::new(),
            started_ms: ms,
            version: None,
            artifacts: vec![],
            steps: vec![],
            edit: None,
        }
    }

    #[test]
    fn chats_keep_one_ai_each_and_list_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let turns = [
            turn("", "codex", "Standing preferences from the tool tray: vertical\n\nMake the launch ad", 1),
            turn("", "claude", "Carry on", 2),
            turn("c1", "codex", "## Try a darker grade on the maze shot please, with more contrast in the blacks", 3),
        ];
        let list = chats(dir.path(), &turns);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].id.as_str(), list[0].provider.as_str(), list[0].turns), ("c1", "codex", 1));
        assert!(list[0].title.starts_with("Try a darker grade") && list[0].title.ends_with('…'), "{}", list[0].title);
        // A chat from before 0.4.2 that both AIs answered is locked to the last one.
        assert_eq!((list[1].id.as_str(), list[1].provider.as_str(), list[1].turns), ("", "claude", 2));
        assert_eq!(list[1].title, "Make the launch ad");
        rename(dir.path(), "", "Launch ad").unwrap();
        assert_eq!(chats(dir.path(), &turns)[1].title, "Launch ad");
        rename(dir.path(), "", " ").unwrap();
        assert_eq!(chats(dir.path(), &turns)[1].title, "Make the launch ad");
        assert!(rename(dir.path(), "../x", "No").is_err());
    }

    #[test]
    fn a_deleted_chat_is_gone_and_the_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let rec = |t: Turn| Record { turn: t, signature: String::new(), session: None };
        save(dir.path(), &[rec(turn("", "claude", "Old", 1)), rec(turn("c2", "claude", "Keep", 2)), rec(turn("", "claude", "Old again", 3))]).unwrap();
        assert_eq!(delete_chat(dir.path(), "").unwrap(), 2);
        let h = history(dir.path()).unwrap();
        assert_eq!(h.iter().map(|r| r.turn.text.as_str()).collect::<Vec<_>>(), ["Keep"]);
        assert!(delete_chat(dir.path(), "").is_err());
        assert!(delete_chat(dir.path(), "../x").is_err());
    }

    #[test]
    fn phone_messages_join_their_chat_once_in_time_order() {
        let dir = tempfile::tempdir().unwrap();
        let rec = |t: Turn| Record { turn: t, signature: String::new(), session: Some("s1".into()) };
        save(dir.path(), &[rec(turn("c1", "claude", "Make the ad", 100)), rec(turn("c1", "claude", "Shorter", 300))]).unwrap();
        assert_eq!(chat_sessions(dir.path()), vec![("c1".to_owned(), "claude".to_owned(), "s1".to_owned())]);
        let out = |reply: &str| vec![Outside { key: "claude-u1".into(), text: "Is it done?".into(), reply: reply.into(), at_ms: 200, steps: vec![] }];
        assert_eq!(import_outside(dir.path(), "c1", "s1", out("Rendering")).unwrap(), 1);
        // Read again: nothing new, and the answer that grew is kept.
        assert_eq!(import_outside(dir.path(), "c1", "s1", out("Yes: out/ad.mp4")).unwrap(), 0);
        let h = history(dir.path()).unwrap();
        let texts: Vec<_> = h.iter().map(|r| r.turn.text.as_str()).collect();
        assert_eq!(texts, ["Make the ad", "Is it done?", "Shorter"]);
        assert_eq!((h[1].turn.reply.as_str(), h[1].turn.provider.as_str(), h[1].turn.chat.as_str()), ("Yes: out/ad.mp4", "claude", "c1"));
        // A chat with no turns of its own takes none.
        assert_eq!(import_outside(dir.path(), "c9", "s9", out("x")).unwrap(), 0);
    }

    /// r1: a message sent from the phone keeps its steps as one sent in Reelwright does, and
    /// steps that came since the last read join it.
    #[test]
    fn a_phone_message_keeps_its_steps() {
        let dir = tempfile::tempdir().unwrap();
        let rec = |t: Turn| Record { turn: t, signature: String::new(), session: Some("s1".into()) };
        save(dir.path(), &[rec(turn("c1", "claude", "Make the ad", 100))]).unwrap();
        let out = |steps: &[(&str, &str)]| vec![Outside { key: "claude-u1".into(), text: "Drop passage 2".into(), reply: "Done".into(), at_ms: 200, steps: steps.iter().map(|(t, a)| (t.to_string(), a.to_string())).collect() }];
        assert_eq!(import_outside(dir.path(), "c1", "s1", out(&[("Bash", "rw timeline cut . --source a.mp4 --keep s1 --replace")])).unwrap(), 1);
        assert_eq!(import_outside(dir.path(), "c1", "s1", out(&[("Bash", "rw timeline cut . --source a.mp4 --keep s1 --replace"), ("Bash", "API_TOKEN=sk-live-abcdef012345 rw timeline joins .")])).unwrap(), 0);
        let h = history(dir.path()).unwrap();
        let steps: Vec<_> = h[1].turn.steps.iter().map(|s| (s.tool.as_str(), s.action.as_str())).collect();
        assert_eq!(steps, [("Bash", "rw timeline cut . --source a.mp4 --keep s1 --replace"), ("Bash", "API_TOKEN=[hidden] rw timeline joins .")]);
    }

    /// r1: a history line says what ran; it is not a copy of it. One line of a command, a few
    /// hundred characters, a few hundred steps a message, and no key kept.
    #[test]
    fn a_step_is_kept_short_and_without_keys() {
        let script = "print('a line of a script written through a heredoc')\n".repeat(120);
        let mut steps = Vec::new();
        for i in 0..1500 {
            keep_step(&mut steps, "Bash", &format!("export SERVICE_API_TOKEN=sk-live-PROBE{i:04} && cat > work/step{i}.py <<'EOF'\n{script}EOF"));
        }
        assert_eq!(steps.len(), MAX_STEPS + 1);
        assert_eq!(steps[0].action, "export SERVICE_API_TOKEN=[hidden] && cat > work/step0.py <<'EOF' (+121 more lines)");
        assert_eq!(steps[MAX_STEPS], Step { tool: MORE.into(), action: "1200 more steps not kept in the history".into() });
        let kept: usize = steps.iter().map(|s| s.action.len()).sum();
        assert!(kept < 40_000, "{kept} characters of steps kept for one message");
        assert!(!steps.iter().any(|s| s.action.contains("sk-live") || s.action.contains("print(")), "a key or a file's text was kept");
        // A long single line is cut.
        let mut one = Vec::new();
        keep_step(&mut one, "Bash", &"x".repeat(6000));
        assert_eq!(one[0].action.chars().count(), MAX_STEP_CHARS + 1);
        // Keys by name and by shape; what a film's commands really hold is left alone.
        for (said, kept) in [
            ("curl -H \"Authorization: Bearer abc.def.ghi\" https://example.com", "curl -H \"Authorization: Bearer [hidden] https://example.com"),
            ("tool --api-key abcd1234 --out x.json", "tool --api-key [hidden] --out x.json"),
            ("tool --password=hunter2secret", "tool --password=[hidden]"),
            ("gh auth login --with-token ghp_abcdefghijklmnopqrstuvwxyz0123456789", "gh auth login --with-token [hidden]"),
            ("echo sk-ant-api03-abcdefghij", "echo [hidden]"),
            ("echo aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6kL9nP2r", "echo [hidden]"),
            ("ffmpeg -i assets/raw/A001.mp4 -force_key_frames expr:gte(t,2) -x264-params keyint=48 -vf colorkey=0x00FF00:0.1 -metadata author=Someone out/cut.mp4", "ffmpeg -i assets/raw/A001.mp4 -force_key_frames expr:gte(t,2) -x264-params keyint=48 -vf colorkey=0x00FF00:0.1 -metadata author=Someone out/cut.mp4"),
            ("rw timeline cut . --source assets/talk.wav --keep \"text:So the first ... the end.\" --replace", "rw timeline cut . --source assets/talk.wav --keep \"text:So the first ... the end.\" --replace"),
            ("sha256sum 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 C:\\Users\\x\\Films\\One\\out\\cut.mp4", "sha256sum 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 C:\\Users\\x\\Films\\One\\out\\cut.mp4"),
        ] {
            assert_eq!(step_words(said), kept);
        }
    }

    /// r1: the whole history's steps stay under a cap, the oldest messages giving theirs up first.
    #[test]
    fn the_oldest_messages_give_up_their_steps_first() {
        let rec = |ms: u64| {
            let mut t = turn("c1", "claude", "Go", ms);
            for i in 0..MAX_STEPS {
                keep_step(&mut t.steps, "Bash", &format!("{i} {}", "y".repeat(MAX_STEP_CHARS)));
            }
            Record { turn: t, signature: String::new(), session: None }
        };
        let mut records: Vec<Record> = (0..20).map(rec).collect();
        let size = |r: &[Record]| r.iter().flat_map(|r| &r.turn.steps).map(|s| s.action.len()).sum::<usize>();
        assert!(size(&records) > MAX_STEPS_TOTAL);
        trim_steps(&mut records);
        assert!(size(&records) <= MAX_STEPS_TOTAL, "{}", size(&records));
        assert_eq!(records[0].turn.steps, [Step { tool: MORE.into(), action: format!("{MAX_STEPS} steps of this older message are no longer kept in the history") }]);
        assert_eq!(records[19].turn.steps.len(), MAX_STEPS, "the newest message lost steps");
    }
}
