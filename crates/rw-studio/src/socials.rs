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
