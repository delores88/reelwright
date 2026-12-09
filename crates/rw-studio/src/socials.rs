//! The Socials view's data (docs/SOCIAL-SETUP.md §2, §4): the setup knowledge
//! base read at run time, each platform's guided checklist and the user's
//! progress through it.
//!
//! Account state is not kept here. Connected accounts, routes and expiry come
//! from [`crate::publish`] (the same desk Publish uses), so the Socials view and
//! Publish can never disagree about an account.
//!
//! The knowledge base is `kb/socials/` (`index.json`, then per platform
//! `playbook.md`, `manual.md`, `explainer.md`, `ui-notes.md`, `errors.md`,
//! `facts.json`, `changelog.md`). It is read from disk each time, so a newer
//! copy shows without a restart; a missing file is `None`, never an error.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// The platforms the Socials view sets up, in the order it lists them.
pub const PLATFORMS: [&str; 4] = ["youtube", "linkedin", "instagram", "tiktok"];

/// The knowledge-base files a platform may have, by the name `kb_read` takes.
pub const FILES: [(&str, &str); 7] = [
    ("playbook", "playbook.md"),
    ("manual", "manual.md"),
    ("explainer", "explainer.md"),
    ("ui-notes", "ui-notes.md"),
    ("errors", "errors.md"),
    ("changelog", "changelog.md"),
    ("facts", "facts.json"),
];

/// After this many days a platform's guide says it may be out of date (§4, staleness guard).
pub const STALE_DAYS: i64 = 45;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn valid_platform(p: &str) -> bool {
    PLATFORMS.contains(&p)
}

/// `%LOCALAPPDATA%\Reelwright\Setup`: setup chats, their workspaces, the
/// checklist and the list of stored items. Never a film folder.
pub fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("RW_SETUP_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("Reelwright").join("Setup"))
}

/* ------------------------------------------------------------ the knowledge base */

/// Where `kb/socials` is: `RW_SOCIALS_KB`, else beside the app, else (a
/// development build) the nearest folder above the app that has one.
pub fn kb_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RW_SOCIALS_KB").map(PathBuf::from) {
        return dir.is_dir().then_some(dir);
    }
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(6)
        .map(|d| d.join("kb").join("socials"))
        .find(|d| d.is_dir())
}

fn read_text(path: &Path) -> Option<String> {
    // Guides are small; a runaway file is not shown.
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// One knowledge-base file, by platform and `FILES` name. `platform` "" reads
/// the top level (`README.md` as "readme", `index.json` as "index").
pub fn kb_file(kb: &Path, platform: &str, file: &str) -> Result<Option<String>> {
    if platform.is_empty() {
        let name = match file {
            "readme" | "README.md" => "README.md",
            "index" | "index.json" => "index.json",
            _ => anyhow::bail!("At the top of the knowledge base, read \"readme\" or \"index\"."),
        };
        return Ok(read_text(&kb.join(name)));
    }
    ensure!(valid_platform(platform), "Choose youtube, linkedin, instagram or tiktok.");
    let name = FILES
        .iter()
        .find(|(k, n)| *k == file || *n == file)
        .map(|(_, n)| *n)
        .with_context(|| format!("Read one of: {}.", FILES.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")))?;
    Ok(read_text(&kb.join(platform).join(name)))
}

/// The date a platform's knowledge was last verified, from `index.json` (or its `facts.json`).
pub fn verified_at(kb: &Path, platform: &str) -> Option<String> {
    let index: Value = read_text(&kb.join("index.json")).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let from_index = match &index["platforms"] {
        Value::Array(list) => list.iter().find(|p| p["id"] == platform || p["platform"] == platform || p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(platform))).cloned(),
        Value::Object(map) => map.get(platform).cloned(),
        _ => None,
    };
    let found = from_index.as_ref().and_then(|p| p["verified_at"].as_str().map(str::to_owned));
    found.or_else(|| {
        let facts: Value = read_text(&kb.join(platform).join("facts.json")).and_then(|t| serde_json::from_str(&t).ok())?;
        let list = facts.as_array().cloned().or_else(|| facts["facts"].as_array().cloned())?;
        list.iter().filter_map(|f| f["verified_at"].as_str()).max().map(str::to_owned)
    })
}

/// Days since a `YYYY-MM-DD` date (None when it cannot be read).
fn days_since(date: &str, now_ms: u64) -> Option<i64> {
    let mut it = date.get(..10)?.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(now_ms as i64 / 86_400_000 - days)
}

/// Who does a checklist step (§2): Claude or Codex, the user, or the app itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    Agent,
    You,
    App,
}

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    /// "1", "2", ...: what `checklist_set` names.
    pub id: String,
    pub text: String,
    pub who: Option<Who>,
}

/// A step's tag, wherever the playbook put it: `[you]`, `(agent)`, `` `app` ``,
/// `**you**`, `you:` at the start, or "— you" at the end. Returns the tag and the text without it.
fn tagged(text: &str) -> (Option<Who>, String) {
    let lower = text.to_lowercase();
    for (word, who) in [("agent", Who::Agent), ("you", Who::You), ("app", Who::App)] {
        let forms = [format!("[{word}]"), format!("({word})"), format!("`{word}`"), format!("**{word}**"), format!("_{word}_"), format!("**{word}:**"), format!("{{{word}}}")];
        for form in &forms {
            if let Some(at) = lower.find(form.as_str()) {
                let rest = format!("{}{}", &text[..at], &text[at + form.len()..]);
                return (Some(who), tidy(&rest));
            }
        }
        for prefix in [format!("{word}:"), format!("{word} -"), format!("{word} —")] {
            if lower.starts_with(&prefix) {
                return (Some(who), tidy(&text[prefix.len()..]));
            }
        }
        for suffix in [format!("— {word}"), format!("- {word}"), format!("· {word}")] {
            if lower.trim_end().ends_with(&suffix) {
                let cut = text.trim_end().len() - suffix.len();
                return (Some(who), tidy(&text[..cut]));
            }
        }
    }
    (None, tidy(text))
}

fn tidy(s: &str) -> String {
    s.trim().trim_matches(|c: char| c == ':' || c == '-' || c == '—' || c == '·').trim().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The checklist in a playbook: its numbered or bulleted steps (or step
/// headings). When any step carries an agent | you | app tag, only tagged
/// lines count, so notes and sub-bullets stay out of the checklist.
pub fn steps(playbook: &str) -> Vec<Step> {
    let mut found: Vec<(Option<Who>, String)> = Vec::new();
    let mut fenced = false;
    for line in playbook.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let indent = line.len() - t.len();
        let body = if let Some(h) = t.strip_prefix("### ").or_else(|| t.strip_prefix("#### ")) {
            Some(h)
        } else if indent <= 1 {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if digits > 0 && (t[digits..].starts_with(". ") || t[digits..].starts_with(") ")) {
                Some(&t[digits + 2..])
            } else {
                t.strip_prefix("- ").or_else(|| t.strip_prefix("* "))
            }
        } else {
            None
        };
        let Some(body) = body else { continue };
        let body = body.trim_start_matches("[ ] ").trim_start_matches("[x] ").trim_start_matches("[X] ");
        // "Step 3: ..." headings keep their words, not their number.
        let body = body.strip_prefix("Step ").map(|r| r.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches([':', '.', ' '])).unwrap_or(body);
        let (who, text) = tagged(body);
        if !text.is_empty() {
            found.push((who, text));
        }
    }
    let any_tag = found.iter().any(|(w, _)| w.is_some());
    found
        .into_iter()
        .filter(|(w, _)| !any_tag || w.is_some())
        .take(60)
        .enumerate()
        .map(|(i, (who, text))| Step { id: (i + 1).to_string(), text: text.chars().take(400).collect(), who })
        .collect()
}

/// One step's progress, as the user or a setup chat left it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    /// "todo", "doing", "done", "skipped" or "blocked".
    pub state: String,
    #[serde(default)]
    pub note: String,
    pub at_ms: u64,
}
type Checklist = BTreeMap<String, BTreeMap<String, Check>>;

fn checklist_path(root: &Path) -> PathBuf {
    root.join("checklist.json")
}
fn load_checklist(root: &Path) -> Checklist {
    read_text(&checklist_path(root)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Everything the Socials view shows for one platform's guides.
#[derive(Debug, Clone, Serialize)]
pub struct Guide {
    pub platform: String,
    /// Where the knowledge base was found (None: no copy on this computer).
    pub kb: Option<String>,
    pub playbook: Option<String>,
    pub manual: Option<String>,
    pub explainer: Option<String>,
    pub steps: Vec<Step>,
    pub checks: BTreeMap<String, Check>,
    pub verified_at: Option<String>,
    /// Verified more than [`STALE_DAYS`] ago (or never): "Instructions may be out of date".
    pub stale: bool,
}

pub fn guide(platform: &str) -> Result<Guide> {
    ensure!(valid_platform(platform), "Choose youtube, linkedin, instagram or tiktok.");
    let kb = kb_root();
    let read = |file: &str| kb.as_deref().and_then(|k| kb_file(k, platform, file).ok().flatten());
    let playbook = read("playbook");
    let verified_at = kb.as_deref().and_then(|k| verified_at(k, platform));
    let stale = verified_at.as_deref().and_then(|d| days_since(d, now_ms())).is_none_or(|d| d > STALE_DAYS);
    let checks = root().map(|r| load_checklist(&r).remove(platform).unwrap_or_default()).unwrap_or_default();
    Ok(Guide {
        platform: platform.to_owned(),
        kb: kb.as_ref().map(|k| k.display().to_string()),
        steps: playbook.as_deref().map(steps).unwrap_or_default(),
        playbook,
        manual: read("manual"),
        explainer: read("explainer"),
        checks,
        verified_at,
        stale,
    })
}

/// Tick a step (the user in the view, or `checklist_set` from a setup chat).
/// `step` is a step's id ("3"), or the start of its text.
pub fn set_check(root: &Path, platform: &str, step: &str, state: &str, note: &str) -> Result<String> {
    ensure!(valid_platform(platform), "Choose youtube, linkedin, instagram or tiktok.");
    ensure!(matches!(state, "todo" | "doing" | "done" | "skipped" | "blocked"), "A step's state is todo, doing, done, skipped or blocked.");
    ensure!(note.chars().count() <= 500, "Keep the note under 500 characters.");
    let step = step.trim();
    ensure!(!step.is_empty() && step.len() <= 400, "Name the step by its number.");
    let known = kb_root().and_then(|k| kb_file(&k, platform, "playbook").ok().flatten()).map(|p| steps(&p)).unwrap_or_default();
    let id = if known.is_empty() {
        step.to_owned()
    } else {
        let low = step.to_lowercase();
        known
            .iter()
            .find(|s| s.id == step || s.text.to_lowercase().starts_with(&low))
            .map(|s| s.id.clone())
            .with_context(|| format!("That is not a step of the {platform} checklist. Its steps are numbered 1 to {}.", known.len()))?
    };
    fs::create_dir_all(root)?;
    let mut all = load_checklist(root);
    all.entry(platform.to_owned()).or_default().insert(id.clone(), Check { state: state.to_owned(), note: note.trim().to_owned(), at_ms: now_ms() });
    rw_core::project::write(&checklist_path(root), &all)?;
    Ok(id)
}

/* ------------------------------------------------------------ setup chats (§3) */

/// A setup chat as the Socials view lists it. Setup chats are kept in
/// `Setup\chats.json` and work in `Setup\<id>\`, never in a film folder, so the
/// Library, Studio and Navigator (which read film folders and their
/// `film-sessions` journals) never list them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupChat {
    pub id: String,
    /// The platform it was started for ("Set up Instagram"); None for "Ask about setup".
    pub platform: Option<String>,
    pub title: String,
    /// The AI it was started with; a chat keeps one AI.
    pub provider: String,
    pub created_ms: u64,
    #[serde(default)]
    pub archived: bool,
    /// From the turn record: how many messages, and when it was last used.
    #[serde(default)]
    pub turns: usize,
    #[serde(default)]
    pub last_ms: u64,
}

fn index_path(root: &Path) -> PathBuf {
    root.join("chats.json")
}
fn load_index(root: &Path) -> Vec<SetupChat> {
    read_text(&index_path(root)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
fn save_index(root: &Path, chats: &[SetupChat]) -> Result<()> {
    fs::create_dir_all(root)?;
    rw_core::project::write(&index_path(root), &chats)
}

fn valid_id(id: &str) -> bool {
    id.starts_with("setup-") && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A setup chat's workspace: the provider's working folder.
pub fn workspace(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(valid_id(id), "That setup chat does not exist.");
    Ok(root.join(id))
}
/// A setup chat's turn record (the same format as film chats' turns.json).
pub fn journal(root: &Path, id: &str) -> Result<PathBuf> {
    Ok(workspace(root, id)?.join(".chat"))
}

/// The setup chats, newest first (archived ones included, marked).
pub fn list(root: &Path) -> Vec<SetupChat> {
    let mut chats = load_index(root);
    for c in &mut chats {
        if let Ok(dir) = journal(root, &c.id)
            && let Ok(st) = crate::harness::state(&dir)
        {
            c.turns = st.turns.len();
            c.last_ms = st.turns.iter().map(|t| t.started_ms).max().unwrap_or(c.created_ms);
        }
        c.last_ms = c.last_ms.max(c.created_ms);
    }
    chats.sort_by_key(|c| std::cmp::Reverse(c.last_ms));
    chats
}

fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(now_ms());
    h.write_u32(std::process::id());
    format!("setup-{:x}-{:06x}", now_ms(), h.finish() & 0xff_ffff)
}

/// Copy the knowledge base into a workspace as read-only files (the agent reads it; nobody edits the copy).
fn copy_kb(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        for entry in walk(to) {
            if let Ok(meta) = fs::metadata(&entry) {
                let mut perms = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = fs::set_permissions(&entry, perms);
            }
        }
        fs::remove_dir_all(to)?;
    }
    for entry in walk(from) {
        let rel = entry.strip_prefix(from)?;
        let dest = to.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&entry, &dest)?;
        let mut perms = fs::metadata(&dest)?.permissions();
        perms.set_readonly(true);
        fs::set_permissions(&dest, perms)?;
    }
    Ok(())
}
/// Files under a folder (no links followed), at most a few levels deep.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = todo.pop() {
        let Ok(entries) = fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && depth < 4 {
                todo.push((e.path(), depth + 1));
            } else if kind.is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

pub(crate) fn platform_name(p: &str) -> &'static str {
    match p {
        "youtube" => "YouTube",
        "linkedin" => "LinkedIn",
        "instagram" => "Instagram",
        "tiktok" => "TikTok",
        _ => "the platform",
    }
}

fn brief(platform: Option<&str>, kb: Option<&Path>) -> String {
    let mut s = String::from(
        "# Setup chat brief\n\nThis chat helps the user connect their social accounts to Reelwright. It is a setup chat, not a film chat: it works only in this folder.\n\n- `kb/`: a read-only copy of Reelwright's setup knowledge base. Start with `kb/README.md` and `kb/index.json`.\n- `work/`: your scratch folder.\n\nThe knowledge base is a starting point; the live site is the truth. Never type, paste or repeat a password, key, token or code, and never put one in the chat: raise a handoff card for the user instead, and use secret_capture_clipboard after clicking a site's own Copy button.\n",
    );
    match platform {
        Some(p) => {
            s.push_str(&format!(
                "\n## This chat: set up {name}\n\nFollow `kb/{p}/playbook.md` step by step and tick each step with checklist_set. If the user would rather do it by hand, `kb/{p}/manual.md` has the do-it-yourself steps and `kb/{p}/explainer.md` explains why.\n",
                name = platform_name(p)
            ));
            if let Some(playbook) = kb.and_then(|k| kb_file(k, p, "playbook").ok().flatten()) {
                s.push_str("\n### The playbook, as of this chat's start\n\n");
                s.push_str(&playbook);
                s.push('\n');
            } else {
                s.push_str("\nThere is no playbook for this platform yet: read the platform's own documentation and say what you found.\n");
            }
        }
        None => s.push_str("\n## This chat: questions about setup\n\nAnswer from the knowledge base first, then the platforms' own pages.\n"),
    }
    s
}

/// Start a setup chat: its workspace (README brief, a read-only copy of the
/// knowledge base, `work/`) and its row in `chats.json`.
pub fn create(root: &Path, platform: Option<&str>, provider: &str) -> Result<SetupChat> {
    ensure!(matches!(provider, "claude" | "codex"), "Choose Claude or Codex.");
    if let Some(p) = platform {
        ensure!(valid_platform(p), "Choose youtube, linkedin, instagram or tiktok.");
    }
    let id = new_id();
    let ws = workspace(root, &id)?;
    fs::create_dir_all(ws.join("work"))?;
    fs::create_dir_all(journal(root, &id)?)?;
    let kb = kb_root();
    if let Some(k) = &kb {
        copy_kb(k, &ws.join("kb"))?;
    }
    fs::write(ws.join("README.md"), brief(platform, kb.as_deref()))?;
    let chat = SetupChat {
        id,
        platform: platform.map(str::to_owned),
        title: platform.map(|p| format!("Set up {}", platform_name(p))).unwrap_or_else(|| "Ask about setup".into()),
        provider: provider.to_owned(),
        created_ms: now_ms(),
        archived: false,
        turns: 0,
        last_ms: now_ms(),
    };
    let mut all = load_index(root);
    all.push(chat.clone());
    save_index(root, &all)?;
    Ok(chat)
}

fn update(root: &Path, id: &str, change: impl FnOnce(&mut SetupChat)) -> Result<()> {
    let mut all = load_index(root);
    let chat = all.iter_mut().find(|c| c.id == id).context("That setup chat does not exist.")?;
    change(chat);
    save_index(root, &all)
}
pub fn rename(root: &Path, id: &str, title: &str) -> Result<()> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!title.is_empty() && title.chars().count() <= 80, "Use a name of 1 to 80 characters.");
    update(root, id, |c| c.title = title)
}
pub fn archive(root: &Path, id: &str, on: bool) -> Result<()> {
    update(root, id, |c| c.archived = on)
}
pub fn get(root: &Path, id: &str) -> Result<SetupChat> {
    load_index(root).into_iter().find(|c| c.id == id).context("That setup chat does not exist.")
}

/// A setup chat's workspace as the shared turn engine sees it.
pub(crate) struct SetupPlace {
    pub(crate) folder: PathBuf,
    pub(crate) platform: Option<String>,
    pub(crate) args: Vec<std::ffi::OsString>,
    /// This message's setup-channel token (`RW_SETUP_TOKEN`): only requests carrying it are answered.
    pub(crate) token: Option<String>,
}
impl crate::harness::Place for SetupPlace {
    fn folder(&self) -> &Path {
        &self.folder
    }
    fn opening(&self) -> &'static str {
        "Opening the setup workspace"
    }
    fn prepare(&mut self, req: &crate::harness::Request) -> Result<String> {
        // The knowledge base may have been updated since the chat started: refresh the copy.
        if let Some(k) = kb_root() {
            let _ = copy_kb(&k, &self.folder.join("kb"));
        }
        fs::create_dir_all(self.folder.join("work"))?;
        let attached = rw_agents::attachments::prepare(&self.folder, &req.attachments)?;
        Ok(format!(
            "Setup chat{}. Read README.md in this folder first.\nComposer attachments: {}\n\nUser:\n{}",
            self.platform.as_deref().map(|p| format!(" for {}", platform_name(p))).unwrap_or_default(),
            serde_json::to_string(&attached)?,
            req.text
        ))
    }
    fn args(&self) -> Vec<std::ffi::OsString> {
        let mut a: Vec<std::ffi::OsString> = vec!["--kind".into(), "setup".into()];
        a.extend(self.args.iter().cloned());
        a
    }
    fn env(&self) -> BTreeMap<std::ffi::OsString, std::ffi::OsString> {
        let mut env = rw_agents::harness::environment();
        if let Some(token) = &self.token {
            // The harness hands it to rw-agent-mcp's own environment only, never to the AI's shell.
            env.insert("RW_SETUP_TOKEN".into(), token.into());
        }
        env
    }
    fn redact(&self, event: &mut Value) {
        crate::setup_tools::redact_value(event);
    }
    fn redact_turn(&self, t: &mut crate::harness::Turn) {
        for field in [&mut t.text, &mut t.reply, &mut t.detail] {
            *field = crate::setup_tools::redact(field);
        }
    }
}

/// Send one message in a setup chat, with the same turn engine, record format,
/// modes, Stop and resume as a film chat. While it runs, the setup tools'
/// calls (rw-agent-mcp --setup-channel) are answered here through `host`.
pub fn send(root: &Path, id: &str, exe: &Path, mut req: crate::harness::Request, host: &dyn crate::setup_tools::Host, emit: impl Fn(Value)) -> Result<crate::harness::Turn> {
    let chat = get(root, id)?;
    ensure!(!chat.archived, "This setup chat is archived. Unarchive it to carry on.");
    ensure!(req.mode != "bypass", "Setup chats never run in Bypass. Choose Auto.");
    req.chat = String::new();
    // One channel per message, outside the workspace, readable by this user
    // only, and a random token every request through it must carry.
    let channel = tempfile::Builder::new().prefix("rw-setup-").tempdir()?;
    private_dir(channel.path())?;
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let mut place = SetupPlace {
        folder: workspace(root, id)?,
        platform: chat.platform.clone(),
        args: vec!["--setup-channel".into(), channel.path().as_os_str().to_owned()],
        token: Some(token.clone()),
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut clipboard = crate::setup_tools::WindowsClipboard;
            crate::setup_tools::serve(channel.path(), &token, root, &chat, host, &crate::setup_tools::Vault, &mut clipboard, &stop);
        });
        let result = crate::harness::run(&journal(root, id)?, exe, req, &mut place, emit);
        stop.store(true, std::sync::atomic::Ordering::Release);
        host.cancel(&chat.id);
        result
    })
}

/// Give `dir` a protected DACL that grants the current user full control and
/// no one else anything (files made inside inherit it).
fn private_dir(dir: &Path) -> Result<()> {
    use windows::{
        Win32::{
            Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
            Security::{
                Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
                DACL_SECURITY_INFORMATION, GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SetFileSecurityW, TOKEN_QUERY, TOKEN_USER, TokenUser,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        },
        core::{HSTRING, PWSTR},
    };
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let read = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len);
        let _ = CloseHandle(token);
        read?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
        let sddl = HSTRING::from(format!("D:P(A;OICI;FA;;;{})", sid.to_string().unwrap_or_default()));
        LocalFree(Some(HLOCAL(sid.0.cast())));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None)?;
        let set = SetFileSecurityW(&HSTRING::from(dir.as_os_str()), DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, sd);
        LocalFree(Some(HLOCAL(sd.0)));
        ensure!(set.as_bool(), "The setup channel could not be made private.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(chat: &str, text: &str, ms: u64) -> Value {
        json!({"turn":{"request_id":format!("r{ms}"),"chat":chat,"provider":"claude","text":text,"reply":"ok","status":"done","detail":"","started_ms":ms,"version":null,"artifacts":[]},"signature":"","session":null})
    }

    /// Setup chats live in their own store and workspace: a film's chat list
    /// never shows one, and the setup list never shows a film chat.
    #[test]
    fn setup_chats_stay_out_of_film_chat_lists() {
        let tmp = tempfile::tempdir().unwrap();
        let setup_root = tmp.path().join("Setup");
        let film_journal = tmp.path().join("film-sessions").join("film-1");
        fs::create_dir_all(&film_journal).unwrap();
        fs::write(film_journal.join("turns.json"), serde_json::to_vec(&json!([record("", "Make the launch ad", 1)])).unwrap()).unwrap();

        let chat = create(&setup_root, Some("instagram"), "claude").unwrap();
        let ws = workspace(&setup_root, &chat.id).unwrap();
        assert!(ws.starts_with(&setup_root) && ws.join("README.md").is_file() && ws.join("work").is_dir());
        let j = journal(&setup_root, &chat.id).unwrap();
        fs::write(j.join("turns.json"), serde_json::to_vec(&json!([record("", "Set me up on Instagram", 2)])).unwrap()).unwrap();

        // The film's chats: only its own.
        let film = crate::harness::state(&film_journal).unwrap();
        assert_eq!(film.chats.len(), 1);
        assert!(film.turns.iter().all(|t| t.text == "Make the launch ad"));

        // The setup chats: only the setup chat, with its message counted.
        let setup = list(&setup_root);
        assert_eq!(setup.len(), 1);
        assert_eq!((setup[0].id.as_str(), setup[0].turns, setup[0].title.as_str()), (chat.id.as_str(), 1, "Set up Instagram"));
        let st = crate::harness::state(&j).unwrap();
        assert!(st.turns.iter().all(|t| t.text == "Set me up on Instagram"));

        // A setup chat id can never name a film's folder or leave the setup store.
        assert!(workspace(&setup_root, "../film-sessions").is_err() && workspace(&setup_root, "film-1").is_err());
        archive(&setup_root, &chat.id, true).unwrap();
        assert!(list(&setup_root)[0].archived);
    }
}
