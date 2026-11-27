//! Help > Send a report (opt-in, 0.1.1): a small diagnostics file in the
//! DeloresAI Marketplace's private-report format, which the person reads in
//! full before anything leaves the PC, and then attaches themselves.
//!
//! The format is the Marketplace's own (DeloresAI `packages/contracts/src/
//! diagnostics.ts` and `docs/publishing/private-workflow-reports.md`): one
//! JSON object with a `schema` label of 1 to 128 printable ASCII characters,
//! UTF-8, at most 1 MiB, 64 levels and 50,000 values, under a plain filename
//! ending `.json`. Its upload route (`POST /api/v1/apps/{slug}/reports`)
//! needs a signed-in, verified DeloresAI account (a web session with CSRF, or
//! a desktop bearer session), and the Marketplace asks apps to offer the
//! browser link instead of collecting Marketplace credentials or uploading
//! by themselves. Reelwright has no Marketplace sign-in, so it saves the file
//! where the person chooses and opens `REPORT_PAGE`; the person attaches it
//! there. Reelwright itself sends nothing.
//!
//! What goes in is built field by field from an allow list: the app and
//! Windows versions, whether Claude Code and Codex are found and signed in,
//! the engine's readiness, this session's film jobs (states, steps, counts,
//! timings, error kinds and titles) with the structured fields of their
//! recent log lines, and the status bar's recent notices. Never in it: film
//! content (briefs, scripts, narration, questions and answers, attachments,
//! output paths), sign-ins, tokens or cookies, account names or emails.
//! Every string then passes `Redactor`, which replaces anything that looks
//! like a credential, a link's path and query, an email, a folder under a
//! user profile, the Windows user and computer names, and the names of the
//! person's films and projects. The bundle is capped at `BUNDLE_MAX_BYTES`.
use crate::jobs::FilmJobs;
use regex::Regex;
use rw_studio::StudioError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

type StudioResult<T> = Result<T, StudioError>;

/// The bundle's schema label (inert: the Marketplace never fetches or runs it).
pub const SCHEMA: &str = "reelwright.diagnostics.v1";
/// The Marketplace's limit for one report (`DIAGNOSTIC_MAX_BYTES`).
pub const MARKETPLACE_MAX_BYTES: usize = 1024 * 1024;
/// Reelwright's own, far below it: a report stays small enough to read.
pub const BUNDLE_MAX_BYTES: usize = 256 * 1024;
/// The Marketplace's private report page for Reelwright (sign-in there).
pub const REPORT_PAGE: &str = "https://deloresai.com/apps/reelwright/reports";

const MAX_JOBS: usize = 10;
const MAX_LOG_LINES: usize = 40;
const LOG_TAIL_BYTES: u64 = 64 * 1024;
const MAX_NOTICES: usize = 40;
const MAX_NAMES: usize = 500;
const NOTICE_CHARS: usize = 300;
const FIELD_CHARS: usize = 160;

/* ------------------------------------------------------------------ redaction */

static COOKIE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(set-cookie|cookie)\s*[:=]\s*[^\r\n]*").unwrap());
static BEARER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}").unwrap());
static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b([a-z0-9_.-]*(?:token|secret|passw(?:or)?d|pwd|api[_-]?key|apikey|credential|cookie|session[_-]?id|authorization|auth[_-]?code|code[_-]?verifier|client[_-]?secret|signature)[a-z0-9_.-]*)(\s*["']?\s*[:=]\s*["']?)([^\s"'&;,})\]]+)"#).unwrap()
});
static KNOWN_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}|sk-ant-[A-Za-z0-9_-]{8,}|sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|ya29\.[A-Za-z0-9._-]{10,}|1//[A-Za-z0-9._-]{20,}|AIza[0-9A-Za-z_-]{30,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})").unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(https?|wss?|file)://([A-Za-z0-9.-]*)(:\d+)?([^\s<>]*)").unwrap());
static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}").unwrap());
static PROFILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\b[A-Z]:[\\/]+(?:Users|Documents and Settings)[\\/]+[^\\/\r\n"'<>|:*?]+"#).unwrap());
static LONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_+=-]{24,}").unwrap());

/// What each kind of replacement is called in the dialog.
pub const KINDS: [(&str, &str); 6] = [
    ("secret", "things that look like a key, token, password or cookie"),
    ("link", "web links (only the site is kept)"),
    ("email", "email addresses"),
    ("profile", "folders under a user folder (shown as %USERPROFILE%)"),
    ("identity", "your Windows user and computer names"),
    ("name", "film and project names"),
];

/// Replaces anything private in a string, and counts what it replaced.
pub struct Redactor {
    profiles: Vec<String>,
    user: Option<Regex>,
    computer: Option<Regex>,
    names: Vec<(Regex, &'static str)>,
    pub counts: BTreeMap<&'static str, usize>,
}

/// A case-insensitive match of `value` as a whole word (a boundary is asked
/// for only where the name starts or ends with a letter or digit).
fn word(value: &str) -> Option<Regex> {
    let v = value.trim();
    if v.chars().count() < 3 {
        return None;
    }
    let edge = |c: Option<char>| if c.is_some_and(|c| c.is_alphanumeric() || c == '_') { r"\b" } else { "" };
    Regex::new(&format!("(?i){}{}{}", edge(v.chars().next()), regex::escape(v), edge(v.chars().last()))).ok()
}

impl Redactor {
    /// `profiles`: this user's profile folders; `user`, `computer`: the Windows
    /// names; `names`: the person's film and project names (labelled).
    pub fn new(profiles: Vec<String>, user: Option<String>, computer: Option<String>, names: Vec<(String, &'static str)>) -> Self {
        let mut profiles: Vec<String> = profiles.into_iter().map(|p| p.trim_end_matches(['\\', '/']).to_owned()).filter(|p| p.len() >= 3).collect();
        // Both separators, longest first.
        profiles.extend(profiles.clone().into_iter().map(|p| p.replace('\\', "/")));
        profiles.sort_by_key(|p| std::cmp::Reverse(p.len()));
        profiles.dedup();
        let mut names: Vec<(String, &'static str)> = names.into_iter().filter(|(n, _)| n.trim().chars().count() >= 3).take(MAX_NAMES).collect();
        names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        names.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
        Self {
            profiles,
            user: user.as_deref().and_then(word),
            computer: computer.as_deref().and_then(word),
            names: names.iter().filter_map(|(n, label)| word(n).map(|r| (r, *label))).collect(),
            counts: BTreeMap::new(),
        }
    }
    /// This computer's own values (USERPROFILE, USERNAME, COMPUTERNAME).
    pub fn for_this_pc(names: Vec<(String, &'static str)>) -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let profiles = [var("USERPROFILE"), var("HOME"), var("LOCALAPPDATA").and_then(|l| Path::new(&l).parent().and_then(Path::parent).map(|p| p.display().to_string()))].into_iter().flatten().collect();
        Self::new(profiles, var("USERNAME"), var("COMPUTERNAME"), names)
    }
    fn swap(&mut self, kind: &'static str, text: String, re: &Regex, with: &str) -> String {
        let n = re.find_iter(&text).count();
        if n == 0 {
            return text;
        }
        *self.counts.entry(kind).or_default() += n;
        re.replace_all(&text, with).into_owned()
    }
    /// The string with everything private replaced, cut to `max` characters.
    pub fn text(&mut self, raw: &str, max: usize) -> String {
        // Control characters other than tab and newline go first (the Marketplace refuses none, but a report stays plain text).
        let mut s: String = raw.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
        s = self.swap("secret", s, &COOKIE, "$1: <redacted>");
        s = self.swap("secret", s, &BEARER, "$1 <redacted>");
        s = self.swap("secret", s, &KNOWN_TOKEN, "<redacted>");
        s = self.swap("secret", s, &SECRET_FIELD, "$1$2<redacted>");
        // A link keeps its site; its path and query (codes, ids, names) go.
        let links = URL.captures_iter(&s).filter(|c| !c[4].is_empty()).count();
        if links > 0 {
            *self.counts.entry("link").or_default() += links;
            s = URL.replace_all(&s, |c: &regex::Captures| format!("{}://{}{}{}", &c[1], &c[2], c.get(3).map_or("", |m| m.as_str()), if c[4].is_empty() { "" } else { "/…" })).into_owned();
        }
        s = self.swap("email", s, &EMAIL, "<email>");
        // This user's profile folder first (it may not be under C:\Users), then any profile folder.
        for p in self.profiles.clone() {
            if let Ok(re) = Regex::new(&format!("(?i){}", regex::escape(&p))) {
                s = self.swap("profile", s, &re, "%USERPROFILE%");
            }
        }
        s = self.swap("profile", s, &PROFILE, "%USERPROFILE%");
        // Long random-looking runs (a token without a known prefix, an account id); a hex digest stays.
        let mut long = 0;
        s = LONG
            .replace_all(&s, |c: &regex::Captures| {
                let t = &c[0];
                let digit = t.chars().any(|c| c.is_ascii_digit());
                let alpha = t.chars().any(|c| c.is_ascii_alphabetic());
                let hex = t.chars().all(|c| c.is_ascii_hexdigit());
                if digit && alpha && !hex {
                    long += 1;
                    "<redacted>".to_owned()
                } else {
                    t.to_owned()
                }
            })
            .into_owned();
        if long > 0 {
            *self.counts.entry("secret").or_default() += long;
        }
        for (re, label) in self.names.clone() {
            s = self.swap("name", s, &re, label);
        }
        if let Some(re) = self.user.clone() {
            s = self.swap("identity", s, &re, "<user>");
        }
        if let Some(re) = self.computer.clone() {
            s = self.swap("identity", s, &re, "<computer>");
        }
        clip(&s, max)
    }
    /// Every string inside `value`, replaced in place (keys are the app's own).
    pub fn value(&mut self, value: &mut Value, max: usize) {
        match value {
            Value::String(s) => *s = self.text(s, max),
            Value::Array(items) => items.iter_mut().for_each(|v| self.value(v, max)),
            Value::Object(map) => map.values_mut().for_each(|v| self.value(v, max)),
            _ => {}
        }
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/* ------------------------------------------------------------------ what goes in */

/// A film job as the report keeps it: its state, step, counts, timings and
/// error kind and title. The film, its name, the status text (it may quote
/// the writer's question), the question, outputs, attachments and log path stay out.
pub fn job_summary(view: &Value) -> Value {
    const KEEP: [&str; 21] = [
        "kind", "provider", "review", "state", "stage", "fraction", "started_ms", "finished_ms", "seconds", "lines_total", "lines_done", "takes_voiced", "takes_reused", "device", "tokens",
        "duration", "stage_seconds", "sign_in", "sign_in_reason", "model", "effort",
    ];
    let mut out = Map::new();
    for k in KEEP {
        if let Some(v) = view.get(k).filter(|v| !v.is_null()) {
            if v.is_object() && k != "stage_seconds" {
                continue;
            }
            out.insert(k.into(), v.clone());
        }
    }
    if let Some(scenes) = view.get("scenes").and_then(Value::as_array) {
        let count = |key: &str, values: &[&str]| scenes.iter().filter(|s| s.get(key).and_then(Value::as_str).is_some_and(|v| values.contains(&v))).count();
        out.insert("scenes".into(), json!({"total": scenes.len(), "voiced": count("voice", &["voiced", "reused"]), "rendered": count("render", &["rendered", "skipped"])}));
    }
    if let Some(e) = view.get("error").filter(|e| e.is_object()) {
        out.insert("error".into(), json!({"kind": e.get("kind").cloned().unwrap_or(Value::Null), "title": e.get("title").cloned().unwrap_or(Value::Null)}));
    }
    if let Some(attached) = view.get("attachments").and_then(Value::as_array) {
        out.insert("attachments".into(), json!(attached.len()));
    }
    Value::Object(out)
}

/// The keys a film job's log line may keep (`rw film make` progress events):
/// steps, states, counts, timings, provider, model and effort, codes. Free
/// text, ids, paths, digests, narration and questions stay out.
const LOG_KEYS: [&str; 34] = [
    "event", "stage", "status", "ok", "done", "total", "provider", "model", "effort", "tokens", "seconds", "attempts", "scenes", "next_stage", "code", "reason", "reused", "skipped", "will_run_session",
    "kind", "state", "frames", "frames_done", "fraction", "device", "exit_code", "elapsed_s", "takes", "stages", "report", "lines", "duration", "cancelled", "timed_out",
];
/// Step names, which appear as keys inside `stages`.
const STEP_KEYS: [&str; 10] = ["script", "storyboard", "voice", "music", "cut", "render", "join", "preparing", "pronunciation", "director"];

fn allowed(value: &Value, depth: usize) -> Option<Value> {
    match value {
        Value::Object(map) if depth < 6 => {
            let kept: Map<String, Value> = map
                .iter()
                .filter(|(k, _)| LOG_KEYS.contains(&k.as_str()) || STEP_KEYS.contains(&k.as_str()))
                .filter_map(|(k, v)| allowed(v, depth + 1).map(|v| (k.clone(), v)))
                .collect();
            (!kept.is_empty()).then_some(Value::Object(kept))
        }
        // Arrays may hold narration or names: a count only.
        Value::Array(items) => Some(json!({"count": items.len()})),
        Value::String(s) => Some(Value::String(clip(s, 60))),
        Value::Object(_) => None,
        other => Some(other.clone()),
    }
}

/// One line of a job's log, reduced to its allowed fields (None for a line that keeps nothing).
pub fn log_line(raw: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    value.is_object().then(|| allowed(&value, 0)).flatten()
}

/// The last lines of a job's log file: at most `LOG_TAIL_BYTES` read from its end.
fn log_tail(path: &Path) -> Vec<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.take(LOG_TAIL_BYTES).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    // A read that starts mid-file drops its partial first line.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let kept: Vec<Value> = lines.iter().filter_map(|l| log_line(l)).collect();
    kept[kept.len().saturating_sub(MAX_LOG_LINES)..].to_vec()
}

/// What the window adds: its recent notices, what it shows for the AI
/// programs and the engine, and the names to keep out of the report.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ClientPart {
    pub notices: Vec<Notice>,
    pub providers: Vec<ClientProvider>,
    pub programs: Vec<ClientProgram>,
    pub engine: Option<ClientEngine>,
    pub view: Option<String>,
    pub mode: Option<String>,
    /// The person's film names and project names (kept out, never put in).
    pub films: Vec<String>,
    pub projects: Vec<String>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Notice {
    pub at: Option<u64>,
    pub text: String,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ClientProvider {
    pub id: String,
    pub signed_in: bool,
    pub source: String,
    pub models: usize,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ClientProgram {
    pub id: String,
    pub found: bool,
    pub version: Option<String>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ClientEngine {
    pub ready: Option<bool>,
    pub missing: Vec<String>,
}

/// What the host knows about itself.
pub struct HostPart {
    pub version: String,
    pub os: String,
    pub created: String,
    pub jobs: Vec<(Value, Vec<Value>)>,
}

const PROVIDERS: [&str; 2] = ["claude", "codex"];
fn one_of(value: Option<&str>, allowed: &[&str]) -> Value {
    value.filter(|v| allowed.contains(v)).map_or(Value::Null, |v| json!(v))
}

/// The bundle, redacted and bounded, as the pretty JSON text that is shown and saved.
pub fn build(host: HostPart, client: &ClientPart, redactor: &mut Redactor) -> (String, Value) {
    build_within(host, client, redactor, BUNDLE_MAX_BYTES)
}
fn build_within(host: HostPart, client: &ClientPart, redactor: &mut Redactor, limit: usize) -> (String, Value) {
    let providers: Vec<Value> = PROVIDERS
        .iter()
        .map(|id| {
            let p = client.providers.iter().find(|p| p.id == *id);
            let prog = client.programs.iter().find(|p| p.id == *id);
            json!({
                "id": id,
                "program_found": prog.map(|p| p.found),
                "program_version": prog.and_then(|p| p.version.clone()).map(|v| clip(&v, 40)),
                "signed_in": p.map(|p| p.signed_in),
                "state": p.map(|p| clip(&p.source, 80)),
                "models": p.map(|p| p.models),
            })
        })
        .collect();
    let signed = |id: &str| client.providers.iter().any(|p| p.id == id && p.signed_in);
    let default = if signed("claude") || !signed("codex") { "claude" } else { "codex" };
    let jobs: Vec<Value> = host
        .jobs
        .iter()
        .take(MAX_JOBS)
        .map(|(view, log)| {
            let mut j = job_summary(view);
            if let Value::Object(m) = &mut j {
                m.insert("log".into(), Value::Array(log[log.len().saturating_sub(MAX_LOG_LINES)..].to_vec()));
            }
            j
        })
        .collect();
    let notices: Vec<Value> = client.notices.iter().rev().take(MAX_NOTICES).rev().map(|n| json!({"at": n.at, "text": n.text})).collect();
    let mut bundle = json!({
        "schema": SCHEMA,
        "app": {"name": "Reelwright", "version": host.version, "build": if cfg!(debug_assertions) { "debug" } else { "release" }},
        "created": host.created,
        "os": {"family": "windows", "version": host.os, "arch": std::env::consts::ARCH},
        "ai": {"default_writer": default, "providers": providers},
        "engine": client.engine.as_ref().map(|e| json!({"ready": e.ready, "missing": e.missing.iter().take(20).map(|m| clip(m, 60)).collect::<Vec<_>>()})),
        "window": {"view": one_of(client.view.as_deref(), &["studio", "library", "machines"]), "mode": one_of(client.mode.as_deref(), &["auto", "manual"])},
        "jobs": jobs,
        "notices": notices,
    });
    // Every string is redacted (the schema label is the app's own and stays exactly as it is).
    if let Value::Object(m) = &mut bundle {
        for (k, v) in m.iter_mut() {
            if k != "schema" {
                redactor.value(v, if k == "notices" { NOTICE_CHARS } else { FIELD_CHARS });
            }
        }
    }
    // Bounded: drop the oldest notices, then the oldest log lines, then whole jobs, until it fits.
    loop {
        let text = serde_json::to_string_pretty(&bundle).unwrap_or_default();
        if text.len() <= limit {
            return (text, bundle);
        }
        let notices = bundle["notices"].as_array_mut().filter(|n| !n.is_empty());
        if let Some(n) = notices {
            n.remove(0);
            continue;
        }
        let longest = bundle["jobs"].as_array_mut().and_then(|jobs| jobs.iter_mut().filter_map(|j| j["log"].as_array_mut()).filter(|l| !l.is_empty()).max_by_key(|l| l.len()));
        if let Some(log) = longest {
            log.remove(0);
            continue;
        }
        if let Some(jobs) = bundle["jobs"].as_array_mut().filter(|j| !j.is_empty()) {
            jobs.pop();
            continue;
        }
        return (text, bundle);
    }
}

/// The Marketplace's own checks on a report (`inspectDiagnosticContent`):
/// a JSON object with a printable-ASCII schema label, at most 1 MiB, 64
/// levels and 50,000 values.
pub fn inspect(content: &str) -> Result<String, String> {
    if content.len() > MARKETPLACE_MAX_BYTES {
        return Err("larger than 1 MiB".into());
    }
    let value: Value = serde_json::from_str(content).map_err(|_| "not valid JSON".to_owned())?;
    let schema = value.as_object().and_then(|m| m.get("schema")).and_then(Value::as_str).ok_or("no schema label")?;
    if schema.is_empty() || schema.len() > 128 || !schema.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("schema label is not 1 to 128 printable characters".into());
    }
    let mut pending = vec![(&value, 0usize)];
    let mut nodes = 0usize;
    while let Some((v, depth)) = pending.pop() {
        nodes += 1;
        if nodes > 50_000 || depth > 64 {
            return Err("more than 64 levels or 50,000 values".into());
        }
        match v {
            Value::Object(m) => pending.extend(m.values().map(|c| (c, depth + 1))),
            Value::Array(a) => pending.extend(a.iter().map(|c| (c, depth + 1))),
            _ => {}
        }
    }
    Ok(schema.to_owned())
}

/// The Marketplace's filename rule: letters, digits, `_` and `-`, dot-separated, ending `.json`, at most 100 characters.
pub fn valid_filename(name: &str) -> bool {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]*(?:\.[A-Za-z0-9_-]+)*\.json$").unwrap());
    name.len() <= 100 && NAME.is_match(name)
}

/// Windows' own version numbers (RtlGetVersion: not affected by compatibility shims).
pub fn os_version() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Info {
            size: u32,
            major: u32,
            minor: u32,
            build: u32,
            platform: u32,
            csd: [u16; 128],
        }
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn RtlGetVersion(info: *mut Info) -> i32;
        }
        let mut info = Info { size: std::mem::size_of::<Info>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
        // SAFETY: the structure is OSVERSIONINFOW, sized as the call requires.
        if unsafe { RtlGetVersion(&mut info) } == 0 {
            return format!("{}.{}.{}", info.major, info.minor, info.build);
        }
    }
    "unknown".into()
}

/* ------------------------------------------------------------------ commands */

/// The report this window prepared last (only that one can be saved), and where it was saved.
#[derive(Default)]
pub struct Reports {
    prepared: Mutex<Option<(String, String, String)>>,
    saved: Mutex<Option<PathBuf>>,
}

#[derive(Serialize)]
pub struct Prepared {
    /// Names the prepared report for Save (a new one replaces it).
    pub token: String,
    /// Exactly what is saved, byte for byte.
    pub content: String,
    pub bytes: usize,
    pub limit: usize,
    pub filename: String,
    pub schema: String,
    /// What was replaced, in words, with how many.
    pub replaced: Vec<(String, usize)>,
    pub page: &'static str,
}

#[derive(Serialize)]
pub struct Saved {
    pub path: String,
    pub name: String,
    /// False when the browser could not be opened (the page address is shown instead).
    pub page_opened: bool,
}

fn unavailable() -> StudioError {
    StudioError::new("local", "The report could not be prepared", "A background task stopped unexpectedly.", "Close the dialog and try again.")
}

/// Gather the report and show it: nothing is written or sent.
#[tauri::command]
pub async fn report_prepare(app: tauri::AppHandle, client: ClientPart, reports: tauri::State<'_, Reports>, jobs: tauri::State<'_, FilmJobs>) -> StudioResult<Prepared> {
    let views = jobs.views();
    let version = app.package_info().version.to_string();
    let (content, filename, replaced) = crate::studio::blocking(move || {
        let mut names: Vec<(String, &'static str)> = client.films.iter().map(|n| (n.clone(), "<film>")).chain(client.projects.iter().map(|n| (n.clone(), "<project>"))).collect();
        let mut jobs = Vec::new();
        for v in views.iter().take(MAX_JOBS) {
            names.push((v.film_name.clone(), "<film>"));
            if let Some(name) = Path::new(&v.film).file_name() {
                names.push((name.to_string_lossy().into_owned(), "<film>"));
            }
            let value = serde_json::to_value(v).unwrap_or(Value::Null);
            let log = v.log.as_deref().map(|p| log_tail(Path::new(p))).unwrap_or_default();
            jobs.push((value, log));
        }
        let mut redactor = Redactor::for_this_pc(names);
        let now = chrono::Utc::now();
        let host = HostPart { version, os: os_version(), created: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(), jobs };
        let (content, _) = build(host, &client, &mut redactor);
        inspect(&content).map_err(|why| StudioError::new("local", "The report could not be prepared", format!("It would not pass the Marketplace's checks: {why}."), "Try again."))?;
        let filename = format!("reelwright-report-{}.json", now.format("%Y%m%d-%H%M%S"));
        let replaced = KINDS.iter().filter_map(|(k, words)| redactor.counts.get(k).map(|n| ((*words).to_owned(), *n))).collect::<Vec<_>>();
        Ok((content, filename, replaced))
    })
    .await?;
    let token = format!("{:x}", sha2_digest(&content));
    *reports.prepared.lock().map_err(|_| unavailable())? = Some((token.clone(), content.clone(), filename.clone()));
    Ok(Prepared { token, bytes: content.len(), limit: MARKETPLACE_MAX_BYTES, content, filename, schema: SCHEMA.into(), replaced, page: REPORT_PAGE })
}

fn sha2_digest(content: &str) -> impl std::fmt::LowerHex {
    use sha2::{Digest, Sha256};
    Sha256::digest(content.as_bytes())
}

/// Save the prepared report (the one shown, unchanged) where the person
/// chooses, then open the Marketplace's report page. None when they cancel.
#[tauri::command]
pub async fn report_save(app: tauri::AppHandle, token: String, reports: tauri::State<'_, Reports>) -> StudioResult<Option<Saved>> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;
    let (content, filename) = {
        let prepared = reports.prepared.lock().map_err(|_| unavailable())?;
        match prepared.as_ref() {
            Some((t, content, filename)) if *t == token => (content.clone(), filename.clone()),
            _ => return Err(StudioError::new("stale", "That report is no longer the one shown", "A newer report was prepared after it.", "Look at the report shown now, then save it.")),
        }
    };
    let dialog = app.dialog().clone();
    let downloads = app.path().download_dir().ok();
    let chosen = crate::studio::blocking(move || {
        let mut picker = dialog.file().set_title("Save the report").set_file_name(&filename).add_filter("Report", &["json"]);
        if let Some(dir) = downloads.filter(|d| d.is_dir()) {
            picker = picker.set_directory(dir);
        }
        let Some(path) = picker.blocking_save_file() else { return Ok(None) };
        let path = path.into_path().map_err(|_| StudioError::new("local", "That place cannot be used", "Choose a folder on this computer.", "Save it again."))?;
        let mut path = path;
        // The Marketplace takes a plain name ending .json: the name the person typed is kept when it is one.
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !valid_filename(&name) {
            path.set_file_name(&filename);
        }
        std::fs::write(&path, content.as_bytes()).map_err(|e| StudioError::io("Saving the report", &e))?;
        Ok(Some(path))
    })
    .await?;
    let Some(path) = chosen else { return Ok(None) };
    *reports.saved.lock().map_err(|_| unavailable())? = Some(path.clone());
    let page_opened = open_page().is_ok();
    Ok(Some(Saved { name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), path: path.display().to_string(), page_opened }))
}

/// Open the Marketplace's report page for Reelwright (that fixed address only).
#[tauri::command]
pub async fn report_open_page() -> StudioResult<()> {
    open_page().map_err(|_| StudioError::new("local", "The browser could not be opened", format!("Open {REPORT_PAGE} in your browser."), "Then attach the saved report there."))
}

/// Show the saved report selected in Explorer (only the file this window saved).
#[tauri::command]
pub async fn report_show_file(reports: tauri::State<'_, Reports>) -> StudioResult<()> {
    let saved = reports.saved.lock().map_err(|_| unavailable())?.clone();
    let Some(path) = saved.filter(|p| p.is_file()) else {
        return Err(StudioError::new("missing", "The saved report is not there any more", "It was moved or deleted after it was saved.", "Save it again."));
    };
    let mut explorer = std::process::Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    explorer.spawn().map(|_| ()).map_err(|e| StudioError::io("Opening Explorer", &e))
}

fn open_page() -> Result<(), String> {
    // Tests never open a browser.
    #[cfg(test)]
    {
        Ok(())
    }
    #[cfg(all(windows, not(test)))]
    {
        crate::update_helper::win::open(REPORT_PAGE).map_err(|e| e.to_string())
    }
    #[cfg(all(not(windows), not(test)))]
    {
        Err("Windows only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc() -> Redactor {
        Redactor::new(
            vec![r"C:\Users\Robin".into(), r"D:\Profiles\robin.k".into()],
            Some("Robin".into()),
            Some("STUDIOPC".into()),
            vec![("Shelf Reset Basics".into(), "<film>"), ("Retail".into(), "<project>"), ("Four Stops".into(), "<film>")],
        )
    }

    #[test]
    fn credentials_tokens_and_cookies_are_replaced() {
        let mut r = pc();
        // Each fake credential is put together at run time, so no secret scanner (the Marketplace's Gitleaks
        // included) mistakes this source for a leak. None of them is real.
        let j = |parts: &[&str]| parts.concat();
        let cases = [
            j(&["Authorization: Bearer ", "abcDEF1234", "567890xyz"]),
            j(&["cookie: delores_session=", "AbC123; delores_csrf=", "zz9"]),
            j(&["Set-Cookie: sid=", "31d0ef; Path=/; HttpOnly"]),
            j(&["tok", "en=", "sk-ant-api03-", "AAAAbbbbCCCC1111"]),
            j(&["key ", "sk-", "proj-ABCDEFGHIJKLMNOP1234"]),
            j(&[r#"{"access_tok"#, r#"en":""#, "ya29.", "a0AfH6SMBx-very-secret-value", r#"","refresh_tok"#, r#"en":""#, "1//", "0gLzPq-abcdefghijklmnopqrst", r#""}"#]),
            j(&["ghp_", "0123456789abcdefABCDEF0123456789abcd and ", "github_pat_", "11ABCDEFG0123456789_abcdefghijklmnop"]),
            j(&["jwt ", "eyJhbGciOiJIUzI1NiJ9", ".", "eyJzdWIiOiIxMjM0NTY3ODkwIn0", ".", "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"]),
            j(&["client_sec", "ret: ", "GOCSPX-", "abcdefghijklmnop; pass", "word=", "hunter2hunter2"]),
            j(&["AIza", "SyA-1234567890abcdefghijklmnopqrstu"]),
            j(&["an account id ", "fb90758e-a7c3-4889-922a-6c7c27bd40aa", " in a line"]),
            j(&["api_k", "ey = \"", "q8Wd2Ld9xP0aZ3", "\""]),
        ];
        let secrets = ["abcDEF1234567890xyz", "AbC123", "31d0ef", "sk-ant-", "proj-ABCDEFGHIJKLMNOP1234", "ya29.", "1//0gL", "ghp_0123", "github_pat_11", "eyJhbGci", "GOCSPX", "hunter2", "AIzaSy", "fb90758e-a7c3", "q8Wd2Ld9xP0aZ3", "zz9"];
        for case in &cases {
            let out = r.text(case, 1000);
            for s in secrets {
                assert!(!out.contains(s), "{s} left in {out:?} (from {case:?})");
            }
            assert!(out.contains("<redacted>"), "{out:?}");
        }
        assert!(r.counts["secret"] >= cases.len());
    }

    #[test]
    fn digests_counts_and_plain_words_are_kept() {
        let mut r = pc();
        let digest = "800815910dcc53d024cf306000c3f88e482351f4c3bdf9e513c79a99b950f4da";
        let line = format!("script {digest} took 9.296 s with gpt-6.2-sol, 7301 tokens, request 1795603993136855100");
        assert_eq!(r.text(&line, 1000), line);
        assert!(r.counts.is_empty());
    }

    #[test]
    fn profile_folders_user_and_computer_names_are_replaced() {
        let mut r = pc();
        let out = r.text(r"C:\Users\Robin\Videos\Reelwright\a.mp4 and c:/users/robin/AppData/x and C:\Users\Alice Smith\Desktop and D:\Profiles\robin.k\film", 1000);
        assert_eq!(out, r"%USERPROFILE%\Videos\Reelwright\a.mp4 and %USERPROFILE%/AppData/x and %USERPROFILE%\Desktop and %USERPROFILE%\film");
        let out = r.text("Robin's laptop STUDIOPC failed; robin again", 1000);
        assert_eq!(out, "<user>'s laptop <computer> failed; <user> again");
        assert!(r.counts["profile"] >= 4 && r.counts["identity"] == 3);
    }

    #[test]
    fn links_keep_only_their_site_and_emails_go() {
        let mut r = pc();
        let out = r.text("see https://deloresai.com/native-updates/abc123?code=XYZ&state=1 or mail someone@example.com; host https://huggingface.co", 1000);
        assert_eq!(out, "see https://deloresai.com/… or mail <email>; host https://huggingface.co");
        assert_eq!((r.counts["link"], r.counts["email"]), (1, 1));
    }

    #[test]
    fn film_and_project_names_are_replaced_and_long_text_is_cut() {
        let mut r = pc();
        let out = r.text("Shelf Reset Basics was moved to Retail; four stops is next", 1000);
        assert_eq!(out, "<film> was moved to <project>; <film> is next");
        let long = "x".repeat(1000);
        assert_eq!(r.text(&long, 50).chars().count(), 50);
    }

    #[test]
    fn a_job_keeps_states_and_counts_but_never_film_content() {
        let view = json!({
            "id": "make-1", "film": r"C:\Users\Robin\Videos\Reelwright\Retail\Shelf Reset Basics", "film_name": "Shelf Reset Basics",
            "kind": "make", "provider": "claude", "review": "stop", "state": "awaiting_user", "stage": "script",
            "text": "The writer asks: which revenue figure, nine or twelve thousand?", "fraction": 0.2, "started_ms": 1, "finished_ms": null, "seconds": 3.5,
            "scenes": [{"id": "s01", "voice": "voiced", "render": "rendered"}, {"id": "s02", "voice": "waiting", "render": "waiting"}],
            "lines_total": 4, "lines_done": 1, "tokens": 13800, "output": r"C:\Users\Robin\Videos\film.mp4", "attachments": ["contract.pdf"],
            "question": {"question": "Which revenue figure?", "options": ["$9,000", "$12,000"]}, "log": r"C:\Users\Robin\x.jsonl",
            "error": {"kind": "engine", "title": "The film engine stopped", "detail": r"stderr from C:\Users\Robin\secret", "fix": "Make it again"},
            "stage_seconds": {"script": 3.5}, "model": "opus", "effort": "high"
        });
        let job = job_summary(&view);
        let text = job.to_string();
        for absent in ["Everything", "revenue", "film.mp4", "contract.pdf", "Which", "x.jsonl", "stderr", "make-1"] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }
        assert_eq!(job["scenes"], json!({"total": 2, "voiced": 1, "rendered": 1}));
        assert_eq!(job["error"], json!({"kind": "engine", "title": "The film engine stopped"}));
        assert_eq!((job["state"].as_str(), job["tokens"].as_u64(), job["attachments"].as_u64()), (Some("awaiting_user"), Some(13800), Some(1)));
    }

    #[test]
    fn log_lines_keep_only_structured_fields() {
        let raw = r#"{"message":"Approve the script to start narration.","next_stage":"voice","ok":true,"stage":"script","stages":{"script":{"report":{"attempts":1,"done":1,"effort":"medium","handoff":"handoffs/script-1795603993136855100-codex.json","model":"gpt-6.2-sol","ok":true,"provider":"codex","request_id":"1795603993136855100","scenes":3,"script_sha256":"800815910dcc53d024cf306000c3f88e482351f4c3bdf9e513c79a99b950f4da","session_id":"01a21256-9a6e-76e1-b42c-244af4827122","stage":"script","status":"done","tokens":7301,"total":1},"seconds":9.296,"skipped":false}},"status":"awaiting_review"}"#;
        let line = log_line(raw).unwrap();
        let text = line.to_string();
        for absent in ["Approve", "handoff", "request_id", "session_id", "script_sha256", "01a21256"] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }
        assert_eq!(line["stages"]["script"]["report"]["tokens"], json!(7301));
        assert_eq!(line["status"], json!("awaiting_review"));
        // Narration and a question are free text: never kept.
        let q = log_line(r#"{"event":"NeedsAnswer","question":"Which figure?","options":["a","b"],"narration":["Line one."]}"#).unwrap();
        assert_eq!(q, json!({"event": "NeedsAnswer"}));
        assert!(log_line("not json").is_none() && log_line(r#"{"brief":"secret plan"}"#).is_none());
    }

    fn host(jobs: Vec<(Value, Vec<Value>)>) -> HostPart {
        HostPart { version: "0.1.0".into(), os: "10.0.26300".into(), created: "2026-11-26T05:00:00Z".into(), jobs }
    }

    #[test]
    fn the_bundle_passes_the_marketplace_checks_and_names_claude_as_the_default() {
        let client = ClientPart {
            notices: vec![Notice { at: Some(1), text: r"Shelf Reset Basics was saved in C:\Users\Robin\Videos (token=abcd1234efgh)".into() }],
            providers: vec![
                ClientProvider { id: "claude".into(), signed_in: true, source: "Claude Code model catalog".into(), models: 14 },
                ClientProvider { id: "codex".into(), signed_in: true, source: "Codex CLI model catalog".into(), models: 10 },
            ],
            programs: vec![ClientProgram { id: "claude".into(), found: true, version: Some("2.1.330".into()) }],
            view: Some("studio".into()),
            mode: Some("<script>".into()),
            ..Default::default()
        };
        let mut r = pc();
        let (text, bundle) = build(host(vec![]), &client, &mut r);
        assert_eq!(inspect(&text).unwrap(), SCHEMA);
        assert_eq!(bundle["ai"]["default_writer"], json!("claude"));
        assert_eq!(bundle["ai"]["providers"][0]["program_version"], json!("2.1.330"));
        assert_eq!(bundle["window"]["mode"], Value::Null, "only known values");
        let notice = bundle["notices"][0]["text"].as_str().unwrap();
        assert_eq!(notice, r"<film> was saved in %USERPROFILE%\Videos (token=<redacted>)");
        assert!(!text.contains("Robin") && !text.contains("abcd1234efgh"));
        // Codex is the default writer only while Claude is not signed in.
        let codex_only = ClientPart { providers: vec![ClientProvider { id: "codex".into(), signed_in: true, ..Default::default() }], ..Default::default() };
        assert_eq!(build(host(vec![]), &codex_only, &mut pc()).1["ai"]["default_writer"], json!("codex"));
    }

    #[test]
    fn a_huge_input_is_bounded_well_under_the_marketplace_limit() {
        let notices = (0..10_000).map(|i| Notice { at: Some(i), text: format!("{i} {}", "word ".repeat(200)) }).collect();
        let client = ClientPart { notices, ..Default::default() };
        let line = json!({"stage": "voice", "done": 1, "total": 2, "event": "x".repeat(50)});
        let jobs = (0..50).map(|_| (json!({"state": "running", "stage": "voice"}), vec![line.clone(); 5000])).collect();
        let (text, bundle) = build(host(jobs), &client, &mut pc());
        assert!(text.len() <= BUNDLE_MAX_BYTES && text.len() < MARKETPLACE_MAX_BYTES);
        assert_eq!(inspect(&text).unwrap(), SCHEMA);
        assert!(bundle["jobs"].as_array().unwrap().len() <= MAX_JOBS);
        assert!(bundle["jobs"].as_array().unwrap().iter().all(|j| j["log"].as_array().unwrap().len() <= MAX_LOG_LINES));
        assert!(bundle["notices"].as_array().unwrap().len() <= MAX_NOTICES);
        // Over the cap, the oldest notices go first, then the oldest log lines, then whole jobs.
        let client = ClientPart { notices: (0..40).map(|i| Notice { at: Some(i), text: "n".repeat(250) }).collect(), ..Default::default() };
        let jobs = (0..3).map(|_| (json!({"state": "failed"}), vec![json!({"stage": "voice", "done": 1}); 40])).collect();
        let (small, bundle) = build_within(host(jobs), &client, &mut pc(), 4096);
        assert!(small.len() <= 4096, "{}", small.len());
        assert_eq!(inspect(&small).unwrap(), SCHEMA);
        assert!(bundle["notices"].as_array().unwrap().is_empty());
        assert_eq!(bundle["app"]["name"], json!("Reelwright"));
    }

    #[test]
    fn the_marketplace_checks_refuse_what_its_intake_refuses() {
        assert!(inspect("[]").is_err() && inspect(r#"{"schema":""}"#).is_err() && inspect(r#"{"schema":"has space"}"#).is_err());
        assert!(inspect(&format!(r#"{{"schema":"a","x":"{}"}}"#, "y".repeat(MARKETPLACE_MAX_BYTES))).is_err());
        let deep = format!(r#"{{"schema":"a","x":{}1{}}}"#, "[".repeat(70), "]".repeat(70));
        assert!(inspect(&deep).is_err());
        assert!(valid_filename("reelwright-report-20261126-050000.json"));
        for bad in ["../x.json", "x.txt", ".json", "a..json", "a b.json", &format!("{}.json", "a".repeat(100))] {
            assert!(!valid_filename(bad), "{bad}");
        }
    }

    #[test]
    fn the_report_page_is_the_marketplace_page_for_reelwright() {
        assert_eq!(REPORT_PAGE, "https://deloresai.com/apps/reelwright/reports");
        assert!(SCHEMA.bytes().all(|b| (0x21..=0x7e).contains(&b)));
    }
}
