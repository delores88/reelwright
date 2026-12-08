//! `rw film make` as a job the Studio can watch and stop.
//!
//! The engine prints one JSON line per step on stdout (docs/SLICE.md, and the
//! shapes recorded in `spikes/s9-core`): the writer's start, the narrator's
//! lines and scene joins, the renderer's frames, scene_done and
//! scene_skipped, the film join, and one final `{"ok": ...}` record. A
//! [`Tracker`] folds those lines into a [`JobView`]: the stage in plain
//! words, each scene's voice and render state, the fraction done and a finish
//! time. The finish time comes from rates measured in this run once there are
//! any, and from the S9 timings on this laptop before that.
//!
//! **Stop** kills `rw.exe`. rw-core puts itself and every child (the writer,
//! the narrator, motion, ffmpeg) in one Windows job object that is closed
//! when `rw.exe` dies, so the whole tree stops (S9 kill test). Finished
//! scenes stay finished; the next make skips them. Stop reports what
//! happened: the job says `cancelled` only when Windows ended `rw.exe`, a
//! refused kill comes back as an error and the job keeps running, and a make
//! that had already finished keeps its own result. The watcher never holds
//! the process while it waits for the exit, so Stop is never kept waiting.
//!
//! **The composer's choices for the writer** ([`Writer`]: model, effort,
//! behavior and attached files) go to `rw film make --model --effort
//! --behavior --attach`, which passes them to `rw-agents stage script` when it
//! writes a new script (spikes/s9-sidecar-contract). Before that landed, this
//! module ran the writer on its own first; [`command`] is the one place that
//! builds the call either way.

use crate::{StudioError, library, script, tools::Tools};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Which AI writes the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
}
impl Provider {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }
}

/// Whether the film waits for a review, announces a revision and continues, or skips the checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    Stop,
    Notify,
    Skip,
}
impl Review {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stop" => Some(Self::Stop),
            "notify" => Some(Self::Notify),
            "skip" => Some(Self::Skip),
            _ => None,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Notify => "notify",
            Self::Skip => "skip",
        }
    }
}

/// Omitted choices preserve each film's stored policy; new films skip these four gates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ReviewPolicies {
    pub storyboard: Option<Review>,
    pub voice: Option<Review>,
    pub music: Option<Review>,
    pub cut: Option<Review>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewStage {
    Storyboard,
    Voice,
    Music,
    Cut,
}
impl ReviewStage {
    pub const ALL: [Self; 4] = [Self::Storyboard, Self::Voice, Self::Music, Self::Cut];
    pub fn id(self) -> &'static str {
        match self {
            Self::Storyboard => "storyboard",
            Self::Voice => "voice",
            Self::Music => "music",
            Self::Cut => "cut",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|x| x.id() == s)
    }
    /// The step's name in a sentence: "the storyboard", "the voice", "the music", "the cut".
    pub fn words(self) -> &'static str {
        match self {
            Self::Storyboard => "the storyboard",
            Self::Voice => "the voice",
            Self::Music => "the music",
            Self::Cut => "the cut",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    AwaitingReview,
    ReviewAvailable,
}

/// The revision and artifact descriptors actually presented by the film engine.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct StageReview {
    pub stage: ReviewStage,
    pub status: ReviewStatus,
    pub revision: String,
    pub content: Value,
}

#[derive(Debug, Clone)]
pub struct Request {
    /// A film folder already checked to be inside the Library.
    pub film: PathBuf,
    pub provider: Provider,
    pub review: Review,
    /// The composer's choices for the script stage.
    pub writer: Writer,
}

/// What the composer chose for the writer: the model and its effort (both
/// named as the provider names them; none for Auto), how it behaves, and the
/// files the user attached.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Writer {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Omitted on resume so the writer retains the original request's time limit.
    pub script_timeout_seconds: Option<u32>,
    /// `ask` (ask before big changes; the default) or `do` (just do it).
    pub behavior: Option<String>,
    pub attach: Vec<PathBuf>,
    /// The Library folder the first writer may use for saved looks and brands. The host sets it
    /// from the Library screen's folder; the composer can never supply it.
    #[serde(skip)]
    pub library: Option<PathBuf>,
    /// The paused writer request a card's Try again resumes (`--resume-request`). rw-core checks it
    /// again under the film's lock and refuses a stale one before anything changes. Host-set only.
    #[serde(skip)]
    pub resume_request: Option<String>,
    /// The completed writer request named by a detached answer receipt. The host sets it.
    #[serde(skip)]
    pub continue_request: Option<String>,
    /// The user explicitly retried saving that completed draft for review. Host-set only.
    #[serde(skip)]
    pub retry_save: bool,
    /// This run's captions when the host has not saved them to film.json yet: a resume saves the
    /// choice only once the engine has admitted the request ([`keep_captions_after`]). Host-set only.
    #[serde(skip)]
    pub captions: Option<crate::film02::Captions>,
}
impl Writer {
    /// rw-agents' name for the behavior.
    pub fn behavior_id(&self) -> &'static str {
        match self.behavior.as_deref() {
            Some("do" | "proceed") => "proceed",
            _ => "ask_before_large_changes",
        }
    }
    /// Nothing the plain `rw film make` would not do anyway.
    pub fn is_default(&self) -> bool {
        self.model.is_none() && self.effort.is_none() && self.script_timeout_seconds.is_none() && self.behavior_id() == "ask_before_large_changes" && self.attach.is_empty()
    }
    /// The model, effort and behavior are short plain words; the files exist.
    pub fn check(&self) -> Result<(), StudioError> {
        if let Some(id) = &self.continue_request {
            if !request_id_ok(id) || self.resume_request.is_some() {
                return Err(StudioError::refused("The finished writer receipt does not identify one request."));
            }
        }
        if self.script_timeout_seconds == Some(0) {
            return Err(StudioError::refused("Give the writer at least one second."));
        }
        for v in [&self.model, &self.effort].into_iter().flatten() {
            if v.is_empty() || v.len() > 180 || v.chars().any(char::is_control) {
                return Err(StudioError::refused("That model or effort is not one the provider offers."));
            }
        }
        if self.attach.len() > 32 {
            return Err(StudioError::new("refused", "Too many files", "The writer takes up to 32 files at a time.", "Remove some of the attached files, then make the film again."));
        }
        for f in &self.attach {
            if !f.is_absolute() || !f.is_file() {
                return Err(StudioError::new("refused", "An attached file is missing", format!("{} is not there any more.", library::display(f)), "Remove it from the composer and attach it again."));
            }
        }
        Ok(())
    }
}

/// One scene's work in this run.
#[derive(Debug, Clone, Serialize)]
pub struct SceneWork {
    pub id: String,
    /// `waiting`, `voiced` (a new take) or `reused` (an existing take).
    pub voice: &'static str,
    /// `waiting`, `rendering`, `rendered` or `skipped` (inputs unchanged).
    pub render: &'static str,
    pub frames_done: u64,
    pub frames: u64,
}

/// A job as the Jobs dock, the status bar, the time strip and the chat show it.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub id: String,
    pub film: String,
    pub film_name: String,
    pub kind: &'static str,
    pub provider: Provider,
    pub review: Review,
    /// Latest presented artifact for each production checkpoint in this run.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub stage_reviews: BTreeMap<ReviewStage, StageReview>,
    /// `running`, `done`, `awaiting_review`, `awaiting_user` (the writer asked
    /// a question), `needs_sign_in`, `provider_limit` (the plan's usage
    /// limit, see `limit`), `request_changed` (a resume found its request
    /// changed since it paused; nothing ran), `failed` or `cancelled`.
    pub state: &'static str,
    /// `starting`, `script`, `preparing`, `voice`, `render`, `join`, `finished`.
    pub stage: &'static str,
    /// What is happening, in plain words.
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writer_progress: Option<WriterProgress>,
    /// 0 to 1, by expected time.
    pub fraction: f64,
    pub started_ms: u64,
    pub updated_ms: u64,
    /// When it should finish (Unix ms), while running.
    pub finish_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    pub seconds: f64,
    pub scenes: Vec<SceneWork>,
    pub lines_total: u32,
    pub lines_done: u32,
    pub takes_voiced: u32,
    pub takes_reused: u32,
    pub rendered: Vec<String>,
    pub skipped: Vec<String>,
    pub device: Option<String>,
    pub tokens: Option<u64>,
    /// The finished film and its length, when made.
    pub output: Option<String>,
    pub duration: Option<f64>,
    /// Seconds each stage took, from the engine's own report.
    pub stage_seconds: BTreeMap<String, f64>,
    pub error: Option<StudioError>,
    /// A warning when this run's captions could not be saved for future makes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_save_error: Option<StudioError>,
    /// Exact blocked legacy review named by the engine. Archiving it is a separate user action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_draft_revision: Option<String>,
    /// The writer's open question (rw-agents `NeedsAnswer`), as the engine sent it.
    pub question: Option<Value>,
    /// The provider that needs a sign-in before the script can be written.
    pub sign_in: Option<String>,
    /// Why: `not_signed_in`, `expired` or `subscription_required` (rw-agents `NeedsSignIn`).
    pub sign_in_reason: Option<String>,
    /// The stopped writer request (rw-agents `request_id`, a decimal string kept as text):
    /// the sign-in card's Switch provider and Cancel act on exactly this request.
    pub sign_in_request: Option<String>,
    /// The writer stopped at its provider's plan limit (0.3.1 `provider_limit`):
    /// which plan, when it resets, and the paused request Try again and the
    /// other provider act on. Not an error and not a sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<UsageLimit>,
    /// The writer's model and effort as the composer chose them (none for Auto),
    /// and the names of the files sent to it.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub attachments: Vec<String>,
    /// The raw progress log, in the film's `.reelwright\logs` folder.
    pub log: Option<String>,
    /// The paused writer request this make resumes (a card's Try again), so a stale card can say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_request: Option<String>,
    /// The exact completed handoff this job consumes. Studio can retry saving its review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continue_request: Option<String>,
    /// Reopening this draft after a save failure must not trigger a fresh second opinion.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub retry_save: bool,
    /// The engine took this run past the writer's locked admission: always for a plain make; for a
    /// resume, once a record names the resumed request (or a later step, or the make's own result).
    pub admitted: bool,
}

/// A writer paused at its plan's usage limit, as the card shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageLimit {
    /// `claude` or `codex`.
    pub provider: String,
    /// When the plan resets (UTC RFC 3339), when the provider said.
    pub resets_at: Option<String>,
    /// The provider's own words for the reset (a clock or date) when it gave no absolute time.
    pub reset_hint: Option<String>,
    /// The paused writer request (a decimal id).
    pub request_id: Option<String>,
}

/// The engine's `provider_limit` record as a [`UsageLimit`]: `None` for any
/// other record. Only a plain UTC time and a short printable hint are kept.
pub fn usage_limit(row: &Value, fallback_provider: &str) -> Option<UsageLimit> {
    let s = |k: &str| row.get(k).and_then(Value::as_str);
    if s("status") != Some("provider_limit") && s("code") != Some("usage_limit_exceeded") {
        return None;
    }
    let provider = s("provider").filter(|p| matches!(*p, "claude" | "codex")).unwrap_or(fallback_provider).to_owned();
    let resets_at = s("resets_at")
        .filter(|t| (20..=35).contains(&t.len()) && t.as_bytes()[10] == b'T' && t.bytes().all(|b| b.is_ascii_digit() || b"-:.TZ+".contains(&b)))
        .map(str::to_owned);
    let reset_hint = s("reset_hint")
        .map(str::trim)
        .filter(|h| resets_at.is_none() && !h.is_empty() && h.chars().count() <= 60 && !h.chars().any(char::is_control))
        .map(str::to_owned);
    let request_id = s("request_id").filter(|id| request_id_ok(id)).map(str::to_owned);
    Some(UsageLimit { provider, resets_at, reset_hint, request_id })
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct WriterProgress {
    pub request_id: String,
    #[serde(default)]
    pub elapsed_s: u64,
    pub budget_seconds: u32,
}

// Rough costs on the development laptop (spikes/s9-core): used until this run has measured its own.
const SCRIPT_S: f64 = 14.0;
const PREPARE_S: f64 = 2.0;
/// rw hashes the 1 GB voice model once per film before the first narration (about 3 s, release build).
const HASH_S: f64 = 4.0;
const VOICE_LOAD_S: f64 = 3.0;
const VOICE_LINE_S: f64 = 8.0;
const RENDER_FPS: f64 = 90.0;
const RENDER_START_S: f64 = 1.5;
const JOIN_S: f64 = 1.0;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Folds the engine's progress lines into a [`JobView`].
pub struct Tracker {
    pub view: JobView,
    film: PathBuf,
    deferred_captions: Option<crate::film02::Captions>,
    t0: Instant,
    stage_t0: Instant,
    script_mtime: Option<SystemTime>,
    /// Lines and frames this run expects, before the engine says.
    est_lines: u32,
    est_frames: u64,
    hash_needed: bool,
    voice_first: Option<Instant>,
    voice_new_done: u32,
    render_first: Option<(Instant, u64)>,
    frames_total: u64,
    frames_done: u64,
}

impl Tracker {
    pub fn new(id: String, req: &Request) -> Self {
        let film = req.film.clone();
        let est = script::estimate_work(&film);
        let started = now_ms();
        let view = JobView {
            id,
            film: library::display(&film),
            film_name: film.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            kind: "make",
            provider: req.provider,
            review: req.review,
            stage_reviews: BTreeMap::new(),
            state: "running",
            stage: "starting",
            text: "Starting".into(),
            writer_progress: None,
            fraction: 0.0,
            started_ms: started,
            updated_ms: started,
            finish_ms: None,
            finished_ms: None,
            seconds: 0.0,
            scenes: est.scenes.iter().map(|id| SceneWork { id: id.clone(), voice: "waiting", render: "waiting", frames_done: 0, frames: 0 }).collect(),
            lines_total: est.lines,
            lines_done: 0,
            takes_voiced: 0,
            takes_reused: 0,
            rendered: Vec::new(),
            skipped: Vec::new(),
            device: None,
            tokens: None,
            output: None,
            duration: None,
            stage_seconds: BTreeMap::new(),
            error: None,
            caption_save_error: None,
            legacy_draft_revision: None,
            question: None,
            sign_in: None,
            sign_in_reason: None,
            sign_in_request: None,
            limit: None,
            model: req.writer.model.clone(),
            effort: req.writer.effort.clone(),
            attachments: req.writer.attach.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect(),
            log: None,
            resume_request: req.writer.resume_request.clone(),
            continue_request: req.writer.continue_request.clone(),
            retry_save: req.writer.retry_save,
            admitted: req.writer.resume_request.is_none(),
        };
        let mut t = Self {
            view,
            deferred_captions: req.writer.resume_request.as_ref().and(req.writer.captions),
            script_mtime: fs::metadata(film.join("script.json")).and_then(|m| m.modified()).ok(),
            film,
            t0: Instant::now(),
            stage_t0: Instant::now(),
            est_lines: est.lines.max(if est.scenes.is_empty() { 3 } else { 1 }),
            est_frames: est.frames.max(600),
            hash_needed: est.hash_needed,
            voice_first: None,
            voice_new_done: 0,
            render_first: None,
            frames_total: 0,
            frames_done: 0,
        };
        t.update_eta();
        t
    }

    fn enter(&mut self, stage: &'static str) {
        if self.view.stage != stage {
            self.view.writer_progress = None;
            self.view.stage = stage;
            self.stage_t0 = Instant::now();
        }
    }

    fn scene(&mut self, id: &str) -> &mut SceneWork {
        if let Some(i) = self.view.scenes.iter().position(|s| s.id == id) {
            return &mut self.view.scenes[i];
        }
        self.view.scenes.push(SceneWork { id: id.to_owned(), voice: "waiting", render: "waiting", frames_done: 0, frames: 0 });
        self.view.scenes.last_mut().unwrap()
    }

    /// Fold one progress line. Returns true when the view changed.
    pub fn line(&mut self, row: &Value) -> bool {
        let s = |k: &str| row.get(k).and_then(Value::as_str);
        let n = |k: &str| row.get(k).and_then(Value::as_u64);
        // A resume is admitted once the engine reports the resumed request itself, a later step, or
        // its own successful result. A stale card's only record is the refusal.
        if !self.view.admitted && row.get("ok").and_then(Value::as_bool) != Some(false) {
            let named = self.view.resume_request.as_deref().is_some_and(|id| s("request_id") == Some(id));
            let later = s("stage").is_some_and(|st| st != "script");
            self.view.admitted = named || later || row.get("ok").and_then(Value::as_bool) == Some(true);
        }
        if s("event") == Some("stage_review") {
            if let Ok(review) = serde_json::from_value::<StageReview>(row.clone()) {
                let notify = review.status == ReviewStatus::ReviewAvailable;
                self.view.stage_reviews.insert(review.stage, review);
                if notify {
                    self.view.updated_ms = now_ms();
                    return true;
                }
            } else if s("status") == Some("review_available") {
                return false;
            }
        }
        // rw-agents switch-provider: the old request is closed and a fresh session on the
        // other provider starts writing. The line carries "ok", but the job goes on.
        if s("event") == Some("ProviderSwitched") {
            if let Some(p) = row.pointer("/previous/new_provider").and_then(Value::as_str).and_then(Provider::parse) {
                self.view.provider = p;
            }
            self.enter("script");
            self.view.sign_in = None;
            self.view.sign_in_reason = None;
            self.view.sign_in_request = None;
            self.view.limit = None;
            self.view.text = format!("Writing the script with {} (a fresh session)", self.view.provider.name());
            self.update_eta();
            return true;
        }
        if let Some(ok) = row.get("ok").and_then(Value::as_bool) {
            self.finish(ok, row);
            return true;
        }
        match (s("stage"), s("event")) {
            (Some("script"), event) if event == Some("writer_progress")
                || (event.is_none() && s("status") == Some("running") && s("request_id").is_some()) => {
                if self.view.state != "running" || self.view.question.is_some()
                    || (event.is_some() && (s("status") != Some("writing") || n("elapsed_s").is_none())) {
                    return false;
                }
                let Ok(progress) = serde_json::from_value::<WriterProgress>(row.clone()) else { return false };
                if !request_id_ok(&progress.request_id) || progress.budget_seconds == 0 {
                    return false;
                }
                self.enter("script");
                self.view.text = if event.is_some() {
                    format!("Still writing with {} ({}s elapsed, {}s limit)",
                        self.view.provider.name(), progress.elapsed_s, progress.budget_seconds)
                } else {
                    format!("Writing the script with {} ({}s limit)", self.view.provider.name(), progress.budget_seconds)
                };
                self.view.writer_progress = Some(progress);
            }
            (_, Some("NeedsAnswer")) => {
                self.view.writer_progress = None;
                self.view.question = Some(row.clone());
                self.view.text = format!("The writer asks: {}", s("question").unwrap_or("a question"));
            }
            (_, Some("answer_received")) => {
                self.view.question = None;
                self.view.text = format!("Writing the script with {}", self.view.provider.name());
            }
            // rw-core reports the script finished (or reused) before the review stop and the narrator.
            (Some("script"), _) if n("total").is_some_and(|t| t > 0) && n("done") == n("total") => {
                let reused = row.get("reused").and_then(Value::as_bool).unwrap_or(false);
                if self.view.stage == "script" {
                    let sec = self.stage_t0.elapsed().as_secs_f64();
                    self.view.stage_seconds.entry("script".into()).or_insert((sec * 1000.0).round() / 1000.0);
                }
                self.view.question = None;
                if let Ok(Some(ids)) = script::scene_ids(&self.film) {
                    let est = script::estimate_work(&self.film);
                    self.est_lines = est.lines.max(1);
                    self.est_frames = est.frames.max(60);
                    for id in ids {
                        self.scene(&id);
                    }
                }
                self.script_mtime = fs::metadata(self.film.join("script.json")).and_then(|m| m.modified()).ok();
                self.enter("preparing");
                self.view.text = if reused { "The script is unchanged".into() } else { "Wrote the script".into() };
            }
            (Some("script"), _) => {
                self.enter("script");
                self.view.text = format!("Writing the script with {}", self.view.provider.name());
            }
            // Before the narrator: rw-core checks the voice model (a machine-wide cache makes it quick).
            (Some("voice"), _) if s("phase") == Some("fingerprint") => {
                self.enter("preparing");
                self.view.lines_total = n("total").unwrap_or(self.view.lines_total as u64) as u32;
                self.view.text = "Checking the voice model".into();
            }
            (Some("voice"), _) if s("phase") == Some("model_fingerprinted") => {
                self.enter("preparing");
                self.hash_needed = false;
                self.view.text = if s("model_cache") == Some("hit") { "Voice model checked (already known on this computer)".into() } else { "Voice model checked".into() };
            }
            (Some("voice"), _) if n("done") == Some(0) && row.get("scene").is_none() => {
                self.enter("voice");
                self.view.lines_total = n("total").unwrap_or(0) as u32;
                self.est_lines = self.view.lines_total.max(1);
                if let Ok(Some(ids)) = script::scene_ids(&self.film) {
                    for id in ids {
                        self.scene(&id);
                    }
                }
                self.view.text = "Loading the narrator".into();
            }
            (Some("load"), _) => {
                self.voice_first = Some(Instant::now());
                self.view.text = format!("Voicing line 1 of {}", self.view.lines_total.max(1));
            }
            (Some("voice"), _) => {
                self.enter("voice");
                let done = n("done").unwrap_or(0) as u32;
                let total = n("total").unwrap_or(self.view.lines_total as u64) as u32;
                let reused = row.get("reused").and_then(Value::as_bool).unwrap_or(false);
                self.view.lines_done = done;
                self.view.lines_total = total;
                if reused {
                    self.view.takes_reused += 1;
                } else {
                    self.view.takes_voiced += 1;
                    self.voice_new_done += 1;
                }
                if let Some(scene) = s("scene") {
                    let w = self.scene(scene);
                    // A scene with any new take is voiced again.
                    if w.voice != "voiced" {
                        w.voice = if reused { "reused" } else { "voiced" };
                    }
                }
                self.view.text = if done >= total { "Voiced every line".into() } else { format!("Voicing line {} of {}", done + 1, total) };
            }
            (Some("join"), _) if row.get("wav").is_some() => {
                // The narrator joining one scene's takes: part of the voice stage.
            }
            (Some("render"), Some("start")) => {
                self.enter("render");
                self.frames_total = n("total").unwrap_or(0);
                self.frames_done = 0;
                for w in &mut self.view.scenes {
                    w.render = "waiting";
                }
                let to = n("to_render").unwrap_or(0);
                self.view.text = if to == 0 { "Every scene is unchanged".into() } else { format!("Rendering {to} scene{}", if to == 1 { "" } else { "s" }) };
            }
            (Some("render"), Some("device")) => {
                self.view.device = s("device").map(str::to_owned);
            }
            (Some("render"), Some("scene_skipped")) => {
                if let Some(scene) = s("scene") {
                    self.scene(scene).render = "skipped";
                    if !self.view.skipped.iter().any(|x| x == scene) {
                        self.view.skipped.push(scene.to_owned());
                    }
                }
            }
            (Some("render"), Some("scene_done")) => {
                self.frames_done = n("done").unwrap_or(self.frames_done);
                if let Some(scene) = s("scene") {
                    let frames = n("frames").unwrap_or(0);
                    let w = self.scene(scene);
                    w.render = "rendered";
                    w.frames = frames;
                    w.frames_done = frames;
                    if !self.view.rendered.iter().any(|x| x == scene) {
                        self.view.rendered.push(scene.to_owned());
                    }
                }
                self.view.text = format!("Rendered {} of {} frames", self.frames_done, self.frames_total);
            }
            (Some("render"), _) => {
                self.enter("render");
                let done = n("done").unwrap_or(self.frames_done);
                if self.render_first.is_none() {
                    self.render_first = Some((Instant::now(), done));
                }
                self.frames_done = done;
                if let Some(t) = n("total") {
                    self.frames_total = t;
                }
                if let Some(scene) = s("scene") {
                    let w = self.scene(scene);
                    w.render = "rendering";
                    let i = self.view.scenes.iter().position(|w| w.id == scene).unwrap_or(0);
                    self.view.text = format!("Rendering scene {} of {} · frame {} of {}", i + 1, self.view.scenes.len(), self.frames_done, self.frames_total);
                }
            }
            (Some("join"), _) => {
                self.enter("join");
                self.view.text = "Joining the scenes and the narration".into();
            }
            _ => return false,
        }
        self.update_eta();
        true
    }

    /// Called about once a second: notices a finished script before the
    /// engine says so, and moves the finish time on.
    pub fn tick(&mut self) {
        if self.view.state != "running" {
            return;
        }
        if self.view.kind == "switch" {
            // A provider switch only writes the script; there is no narrator to get ready.
            self.update_eta();
            return;
        }
        if self.view.writer_progress.is_none() && matches!(self.view.stage, "starting" | "script") {
            let now = fs::metadata(self.film.join("script.json")).and_then(|m| m.modified()).ok();
            let wrote = now.is_some() && now != self.script_mtime;
            if wrote || (self.view.stage == "starting" && self.stage_t0.elapsed().as_secs_f64() > 1.5) {
                if wrote {
                    if let Ok(Some(ids)) = script::scene_ids(&self.film) {
                        let est = script::estimate_work(&self.film);
                        self.est_lines = est.lines.max(1);
                        self.est_frames = est.frames.max(60);
                        for id in ids {
                            self.scene(&id);
                        }
                    }
                }
                self.enter("preparing");
                self.view.text = if self.hash_needed { "Getting the narrator ready (first time for this film)".into() } else { "Getting the narrator ready".into() };
            }
        }
        self.update_eta();
    }

    fn remaining(&self) -> f64 {
        let in_stage = self.stage_t0.elapsed().as_secs_f64();
        let voice_all = VOICE_LOAD_S + self.est_lines as f64 * VOICE_LINE_S;
        let render_all = RENDER_START_S + self.est_frames as f64 / RENDER_FPS;
        let prep = PREPARE_S + if self.hash_needed { HASH_S } else { 0.0 };
        if self.view.kind == "switch" {
            return (SCRIPT_S - in_stage).max(2.0);
        }
        match self.view.stage {
            "starting" => SCRIPT_S + prep + voice_all + render_all + JOIN_S,
            "script" => (SCRIPT_S - in_stage).max(2.0) + prep + voice_all + render_all + JOIN_S,
            "preparing" => (prep - in_stage).max(1.0) + voice_all + render_all + JOIN_S,
            "voice" => {
                let left = self.view.lines_total.saturating_sub(self.view.lines_done) as f64;
                let rate = match (self.voice_first, self.voice_new_done) {
                    (Some(t), n) if n > 0 => t.elapsed().as_secs_f64() / n as f64,
                    _ => VOICE_LINE_S,
                };
                let load = if self.voice_first.is_none() { VOICE_LOAD_S } else { 0.0 };
                load + left * rate + render_all + JOIN_S
            }
            "render" => {
                let left = self.frames_total.saturating_sub(self.frames_done) as f64;
                let fps = match self.render_first {
                    Some((t, f0)) if self.frames_done > f0 && t.elapsed().as_secs_f64() > 0.2 => (self.frames_done - f0) as f64 / t.elapsed().as_secs_f64(),
                    _ => RENDER_FPS,
                };
                left / fps.max(1.0) + JOIN_S
            }
            "join" => (JOIN_S - in_stage).max(0.3),
            _ => 0.0,
        }
    }

    fn update_eta(&mut self) {
        let elapsed = self.t0.elapsed().as_secs_f64();
        self.view.seconds = (elapsed * 1000.0).round() / 1000.0;
        self.view.updated_ms = now_ms();
        if self.view.state == "running" {
            // A provider deadline is a limit, not a prediction of when the draft will arrive.
            if self.view.writer_progress.is_some() {
                self.view.finish_ms = None;
                return;
            }
            let left = self.remaining();
            self.view.fraction = (elapsed / (elapsed + left).max(0.001)).clamp(0.0, 0.99);
            self.view.finish_ms = Some(self.view.updated_ms + (left * 1000.0) as u64);
        }
    }

    fn finish(&mut self, ok: bool, row: &Value) {
        self.view.writer_progress = None;
        self.view.finished_ms = Some(now_ms());
        self.view.finish_ms = None;
        self.view.seconds = (self.t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
        if let Some(limit) = usage_limit(row, self.view.provider.id()) {
            // A plan limit pauses the writer: a calm card with the reset time, Try again and the other provider.
            self.view.fraction = 1.0;
            self.view.stage = "finished";
            self.view.state = "provider_limit";
            self.view.text = format!("Your {} plan's usage limit is reached", if limit.provider == "claude" { "Claude" } else { "Codex" });
            self.view.limit = Some(limit);
            self.view.question = None;
            self.view.error = None;
            return;
        }
        if !ok && row["code"] == "legacy_review_inputs"
            && let Some(revision) = row["draft_revision"].as_str()
                .filter(|r| r.len() == 64 && r.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            self.view.state = "legacy_review";
            self.view.stage = "script";
            self.view.fraction = 1.0;
            self.view.legacy_draft_revision = Some(revision.to_owned());
            self.view.text = "The saved draft needs its original inputs".into();
            self.view.question = None;
            self.view.error = None;
            return;
        }
        if !ok && row.get("code").and_then(Value::as_str) == Some("stale_writer_request") {
            // The request can change before admission or after the admitted child returns.
            self.view.fraction = 1.0;
            self.view.stage = "finished";
            self.view.state = "request_changed";
            self.view.text = if self.view.admitted {
                "The writer accepted the retry before its request changed"
            } else {
                "This request changed since it paused; start it again"
            }.into();
            self.view.question = None;
            self.view.error = None;
            return;
        }
        if !ok && (row.get("code").and_then(Value::as_str) == Some("needs_sign_in") || row.get("event").and_then(Value::as_str) == Some("NeedsSignIn")) {
            // The legacy failure route: the same sign-in state as the paused one.
            self.signed_out(row);
            return;
        }
        if !ok {
            self.view.state = "failed";
            self.view.stage = "finished";
            let message = row.get("message").and_then(Value::as_str).unwrap_or("");
            let err = if self.view.kind == "switch" { request_error(message) } else { engine_error(row.get("code").and_then(Value::as_str).unwrap_or(""), message) };
            self.view.text = err.title.clone();
            self.view.error = Some(err);
            return;
        }
        if let Some(stages) = row.get("stages").and_then(Value::as_object) {
            for (name, st) in stages {
                if let Some(sec) = st.get("seconds").and_then(Value::as_f64) {
                    self.view.stage_seconds.insert(name.clone(), sec);
                }
            }
            if let Some(t) = stages.get("script").and_then(|s| s.pointer("/report/tokens")).and_then(Value::as_u64) {
                self.view.tokens = Some(t);
            }
            if let Some(r) = stages.get("render").and_then(|s| s.get("report")) {
                if let Some(list) = r.get("rendered").and_then(Value::as_array) {
                    self.view.rendered = list.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                }
                if let Some(list) = r.get("scenes_skipped").and_then(Value::as_array) {
                    self.view.skipped = list.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                }
                if let Some(d) = r.get("device").and_then(Value::as_str) {
                    self.view.device = Some(d.to_owned());
                }
            }
        }
        self.view.fraction = 1.0;
        self.view.stage = "finished";
        match row.get("status").and_then(Value::as_str) {
            Some("cancelled") => {
                self.view.state = "cancelled";
                self.view.question = None;
                self.view.text = "Stopped writing the script".into();
            }
            Some("awaiting_review") => {
                self.view.state = "awaiting_review";
                if let Some(stage) = self.view.stage_reviews.keys().find(|s| Some(s.id()) == row["stage"].as_str()) {
                    self.view.stage = stage.id();
                    self.view.text.clear();
                } else if row["stage"].as_str().is_none_or(|s| s == "script") {
                    self.view.stage = "script";
                    self.view.text = "Script ready for your review".into();
                } else {
                    self.view.text.clear();
                }
            }
            Some("awaiting_user") => {
                self.view.state = "awaiting_user";
                self.view.question = Some(row.clone());
                self.view.text = format!("The writer asks: {}", row.get("question").and_then(Value::as_str).unwrap_or("a question"));
            }
            Some("needs_sign_in") => self.signed_out(row),
            // A provider switch ends when the new session has written the script; making the film carries on.
            _ if self.view.kind == "switch" => {
                self.view.state = "done";
                self.view.stage = "finished";
                if let Some(t) = row.get("tokens").and_then(Value::as_u64) {
                    self.view.tokens = Some(t);
                }
                self.view.text = format!("{} wrote the script", self.view.provider.name());
            }
            _ => {
                self.view.state = "done";
                self.view.output = row.get("film").and_then(Value::as_str).map(|p| library::display(Path::new(p)));
                self.view.duration = row.get("duration").and_then(Value::as_f64);
                let (r, k) = (self.view.rendered.len(), self.view.skipped.len());
                self.view.text = match (r, k) {
                    (0, _) => "Made the film; every scene was unchanged".into(),
                    (r, 0) => format!("Made the film · rendered {r} scene{}", if r == 1 { "" } else { "s" }),
                    (r, k) => format!("Made the film · rendered {r} scene{}, kept {k}", if r == 1 { "" } else { "s" }),
                };
            }
        }
    }

    /// The job could not go on (a check between the writer and the film engine failed).
    pub fn failed(&mut self, err: StudioError) {
        self.view.writer_progress = None;
        self.view.finished_ms = Some(now_ms());
        self.view.finish_ms = None;
        self.view.stage = "finished";
        self.view.state = "failed";
        self.view.text = err.title.clone();
        self.view.error = Some(err);
    }

    fn signed_out(&mut self, row: &Value) {
        let p = row.get("provider").and_then(Value::as_str).filter(|p| matches!(*p, "claude" | "codex")).unwrap_or(self.view.provider.id()).to_owned();
        self.view.fraction = 1.0;
        self.view.stage = "finished";
        self.view.state = "needs_sign_in";
        self.view.text = format!("Sign in to {} to write the script", if p == "claude" { "Claude" } else { "Codex" });
        self.view.sign_in = Some(p);
        self.view.sign_in_reason = Some(
            match row.get("reason").and_then(Value::as_str) {
                Some(r @ ("expired" | "subscription_required" | "not_signed_in")) => r,
                _ => "not_signed_in",
            }
            .to_owned(),
        );
        self.view.sign_in_request = row.get("request_id").and_then(Value::as_str).filter(|id| request_id_ok(id)).map(str::to_owned);
        self.view.question = None;
    }

    /// The process ended without a final record, or was stopped. A final
    /// record the engine already gave stands, even if Stop came after it.
    pub fn ended(&mut self, cancelled: bool, exit: Option<i32>, stderr_tail: &str) {
        if self.view.state != "running" {
            return;
        }
        self.view.writer_progress = None;
        self.view.finished_ms = Some(now_ms());
        self.view.finish_ms = None;
        self.view.stage = "finished";
        self.view.seconds = (self.t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
        if cancelled {
            self.view.state = "cancelled";
            self.view.text = if self.view.kind == "switch" {
                format!("Stopped the {} session before it finished the script.", self.view.provider.name())
            } else {
                "Stopped. Finished scenes are kept; making it again carries on from there.".into()
            };
            self.view.error = None;
            return;
        }
        self.view.state = "failed";
        let detail = if stderr_tail.trim().is_empty() {
            format!("rw.exe ended (exit {}) without saying why.", exit.map_or("unknown".to_owned(), |c| c.to_string()))
        } else {
            format!("rw.exe ended (exit {}): {}", exit.map_or("unknown".to_owned(), |c| c.to_string()), clip(stderr_tail.trim(), 400))
        };
        let err = StudioError::new("engine", "The film engine stopped unexpectedly", detail, "Make the film again; finished scenes are kept. If it keeps happening, the log is in the film's .reelwright\\logs folder.");
        self.view.text = err.title.clone();
        self.view.error = Some(err);
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}...", s.chars().take(n).collect::<String>()) }
}

/// An engine failure as a card: what happened, why, and what to do.
pub fn engine_error(code: &str, message: &str) -> StudioError {
    if let Some(e) = crate::film02::caption_error(message) {
        return e;
    }
    let m = message.to_ascii_lowercase();
    if code == "draft_review_read_failed" {
        return StudioError::new("draft_review_save_failed", "The film could not read the completed draft",
            "Reelwright could not verify the handoff for this review.",
            "Restore access to the film folder, close any program holding its handoff open, and retry saving the review.");
    }
    if code == "draft_review_save_failed" {
        return StudioError::new("draft_review_save_failed", "The film could not save the draft review",
            "The writer's completed draft is in the film's handoffs folder. Reelwright could not update state.json.",
            "Check that the film folder is writable and has space, and close any program holding state.json open.");
    }
    if code == "stale_writer_handoff" {
        return StudioError::new("stale_request", "The finished writer request changed", "The finished request or its film inputs changed before the draft could continue.", "Open Script review and check the film before requesting another draft.");
    }
    if code == "stale_writer_request" || m.contains("no longer waiting for a retry") {
        return moved_on();
    }
    if m.contains("stage provider budget expired") {
        return StudioError::new("writer_timeout", "The writer reached its time limit", clip(message, 400), "Give the writer more time: in the composer, open the menu that reads Ask before big changes (or Just do it) and choose a longer Writing time limit, up to 60 minutes. Then make the film again. For a long film or many files, a shorter first draft also helps.");
    }
    if m.contains("another film operation is using this project") || m.contains("script stage already running") {
        return StudioError::new("busy", "This film is busy", "Another run is already using this film's folder.", "Wait for it to finish, or stop it in the Jobs dock.");
    }
    if code == "usage_limit_exceeded" || m.contains("usage limit reached") {
        return StudioError::new("usage_limit", "The AI plan's usage limit is reached", "The writer stopped at the limit of the plan it runs on. Nothing is wrong with the film.", "Try again once the plan resets, or choose the other AI in the composer.");
    }
    if code == "needs_sign_in" || m.contains("needs_sign_in") || m.contains("not signed in") {
        return StudioError::new("sign_in", "Sign in to write the script", "The AI chosen for the script is not signed in on this computer.", "Sign in to Claude (or Codex), or choose the other one in the composer, then make the film again.");
    }
    if m.contains("codex.exe not found") {
        return StudioError::new("engine", "Codex is not installed on this computer", "The script is written by Codex, and the Codex CLI was not found.", "Install the Codex app and sign in, or choose a Claude model in the composer.");
    }
    if m.contains("claude.exe not found") {
        return StudioError::new("engine", "Claude Code is not installed on this computer", "The script is written by Claude, and Claude Code was not found.", "Install the Claude app and sign in, or choose a Codex model in the composer.");
    }
    if m.contains("brief.md is empty") {
        return StudioError::new("brief", "The brief is empty", "There is nothing to write a script from yet.", "Say what the film is for in the brief, then make it again.");
    }
    if m.contains("selected model is unavailable") {
        return StudioError::new("engine", "That model is not available to your account", clip(message, 300), "Choose another model in the composer, or Auto, then make the film again.");
    }
    if m.contains("does not support effort") {
        return StudioError::new("engine", "That model does not offer this effort", clip(message, 300), "Choose one of the efforts the composer lists for this model, then make the film again.");
    }
    if m.contains("cannot replace settings or attachments") || m.contains("a different script request is already pending") {
        return StudioError::new("busy", "The writer is still on the earlier request", "A script request with other choices is paused (a question or a sign-in), and rw-agents keeps it until it ends.", "Answer the writer's question or sign in, then make the film again. To start over, make it with the same choices it began with.");
    }
    if code == "script_failed" || code == "stage_failed" || m.starts_with("script:") {
        return StudioError::new("engine", "The writer could not finish the script", clip(message, 400), "Make the film again. If the brief asks for something the templates cannot show, change the brief.");
    }
    if code == "usage" {
        return StudioError::new("engine", "Reelwright and its film engine do not match", clip(message, 300), "Reinstall Reelwright so the app and the engine are the same version.");
    }
    StudioError::new("engine", "The film could not be made", clip(message, 400), "Make it again; finished scenes are kept. If it keeps failing, the log is in the film's .reelwright\\logs folder.")
}

/// Stops a running make from any thread.
#[derive(Clone)]
pub struct Stopper {
    child: Arc<Mutex<Child>>,
    /// Set only once Windows has ended `rw.exe` at Stop's request.
    flag: Arc<AtomicBool>,
}

/// What Stop did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stopped {
    /// Windows ended `rw.exe` (and with it the job object's whole tree).
    Stopped,
    /// `rw.exe` had already exited; the make keeps its own result.
    AlreadyFinished,
}

/// Stop's answer from the kill's result and whether the process has exited since.
fn stop_outcome(kill: std::io::Result<()>, exited: bool, pid: u32) -> Result<Stopped, StudioError> {
    match kill {
        Ok(()) => Ok(Stopped::Stopped),
        Err(_) if exited => Ok(Stopped::AlreadyFinished),
        Err(e) => Err(StudioError::new(
            "engine",
            "The film engine could not be stopped",
            format!("Windows did not end rw.exe (process {pid}): {e}. The job is still running."),
            "Press Stop again. If it keeps running, end rw.exe in Task Manager; finished scenes are kept.",
        )),
    }
}

impl Stopper {
    /// End `rw.exe` and say what happened. The process lock is held only for
    /// the check and the kill, never while waiting, and the job is marked
    /// stopped under the same lock, so the watcher cannot see the exit first.
    pub fn stop(&self) -> Result<Stopped, StudioError> {
        let mut c = self.child.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(c.try_wait(), Ok(Some(_))) {
            return Ok(Stopped::AlreadyFinished);
        }
        let kill = c.kill();
        let exited = kill.is_err() && matches!(c.try_wait(), Ok(Some(_)));
        let outcome = stop_outcome(kill, exited, c.id());
        if outcome == Ok(Stopped::Stopped) {
            self.flag.store(true, Ordering::Release);
        }
        outcome
    }
    pub fn stopped(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
    /// The process id of `rw.exe`, for checks.
    pub fn pid(&self) -> Option<u32> {
        self.child.lock().ok().map(|c| c.id())
    }
    /// Wait for `rw.exe` to exit without holding its lock in between, so Stop
    /// can always reach it. Returns the exit code.
    fn wait(&self) -> Option<i32> {
        loop {
            {
                let mut c = self.child.lock().unwrap_or_else(|p| p.into_inner());
                match c.try_wait() {
                    Ok(Some(status)) => return status.code(),
                    Ok(None) => {}
                    Err(_) => return None,
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
}

/// A started make: watch it with [`Running::run`].
pub struct Running {
    tracker: Arc<Mutex<Tracker>>,
    stopper: Stopper,
    stdout: Option<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
    log: Option<fs::File>,
}

/// The command line for `rw film make`, as rw-core's `Make` arguments.
pub fn command(tools: &Tools, req: &Request) -> Command {
    command_with_reviews(tools, req, &ReviewPolicies::default())
}

pub fn command_with_reviews(tools: &Tools, req: &Request, reviews: &ReviewPolicies) -> Command {
    let mut cmd = Command::new(&tools.rw);
    cmd.arg("film")
        .arg("make")
        .arg(&req.film)
        .arg("--provider")
        .arg(req.provider.id())
        .arg("--agents")
        .arg(&tools.agents)
        .arg("--voice")
        .arg(&tools.voice)
        .arg("--motion")
        .arg(&tools.motion)
        .arg("--ffmpeg")
        .arg(&tools.ffmpeg)
        .arg("--weights")
        .arg(&tools.weights)
        .arg("--anchor")
        .arg(&tools.anchor)
        .arg("--review-script")
        .arg(req.review.id());
    for (flag, policy) in [
        ("--review-storyboard", reviews.storyboard),
        ("--review-voice", reviews.voice),
        ("--review-music", reviews.music),
        ("--review-cut", reviews.cut),
    ] {
        if let Some(policy) = policy {
            cmd.arg(flag).arg(policy.id());
        }
    }
    // The composer's choices for the writer. Auto passes no model or effort; the default
    // behavior is not passed, so a paused request keeps the choices it began with.
    if let Some(m) = &req.writer.model {
        cmd.arg("--model").arg(m);
        if let Some(e) = &req.writer.effort {
            cmd.arg("--effort").arg(e);
        }
    }
    if req.writer.behavior_id() != "ask_before_large_changes" {
        cmd.arg("--behavior").arg(req.writer.behavior_id());
    }
    if let Some(seconds) = req.writer.script_timeout_seconds {
        cmd.arg("--script-timeout-seconds").arg(seconds.to_string());
    }
    if let Some(library) = &req.writer.library {
        cmd.arg("--library").arg(library);
    }
    for f in &req.writer.attach {
        cmd.arg("--attach").arg(f);
    }
    // A card's Try again: exactly the paused request it names, checked again at the locked stage admission.
    if let Some(id) = req.writer.resume_request.as_deref().filter(|id| request_id_ok(id)) {
        cmd.arg("--resume-request").arg(id);
    }
    if let Some(id) = &req.writer.continue_request {
        cmd.arg("--continue-request").arg(id);
    }
    // The film's captions choice (Look dock), kept in its film.json (or this run's, not yet saved); off passes nothing.
    let captions = req.writer.captions.unwrap_or_else(|| crate::film02::stored_captions(&req.film));
    if captions != crate::film02::Captions::Off {
        cmd.arg("--captions").arg(captions.id());
    }
    provider_env(tools, &mut cmd);
    hide(&mut cmd);
    cmd
}

/// The provider CLIs and the writer's engine tool, for the writer's own process.
pub(crate) fn provider_env(tools: &Tools, cmd: &mut Command) {
    if let Some(codex) = &tools.codex {
        cmd.env("RW_CODEX_EXE", codex);
    }
    if let Some(claude) = &tools.claude {
        cmd.env("RW_CLAUDE_EXE", claude);
    }
    // The writer's engine tool (rw-agent-mcp.exe) sits beside rw-agents.exe.
    let mcp = tools.agents.with_file_name("rw-agent-mcp.exe");
    if std::env::var_os("RW_AGENT_MCP_EXE").is_none() && mcp.is_file() {
        cmd.env("RW_AGENT_MCP_EXE", mcp);
    }
}

/// Route an answer to the writer's open question (`rw-agents answer`). With
/// a make running, the waiting writer takes it and carries on; with none, the
/// writer resumes inside this call and finishes the script (then make the
/// film again to go on).
pub fn answer(tools: &Tools, film: &Path, question_id: &str, text: &str) -> Result<Value, StudioError> {
    answer_then(tools, film, question_id, text, |_| {})
}

/// [`answer`], streamed: when the resumed writer asks another question, that
/// question comes back at once (`status: "awaiting_user"`, the engine's
/// `NeedsAnswer` fields) while the writer keeps waiting for it. Everything it
/// says after that (another question, then its final record, read as
/// [`answer`] reads one) goes to `later`, on a thread that also waits for it to exit.
pub fn answer_then(tools: &Tools, film: &Path, question_id: &str, text: &str, mut later: impl FnMut(Result<Value, StudioError>) + Send + 'static) -> Result<Value, StudioError> {
    let id_ok = question_id.len() <= 64
        && question_id.split_once("-q").is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()));
    if !id_ok {
        return Err(StudioError::refused("That is not one of the writer's questions."));
    }
    let text = text.trim();
    if text.is_empty() || text.len() > 8192 {
        return Err(StudioError::new("refused", "Say the answer in a few words", "An answer is 1 to 8,192 characters.", "Type the answer, or pick one of the writer's choices."));
    }
    let mut cmd = Command::new(&tools.agents);
    cmd.args(["answer", "--project"]).arg(film).arg("--question-id").arg(question_id).arg("--answer").arg(text);
    provider_env(tools, &mut cmd);
    hide(&mut cmd);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| {
        StudioError::new("engine", "The writer could not be reached", format!("Starting {} failed: {e}.", library::display(&tools.agents)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let tail = Arc::new(Mutex::new(String::new()));
    let drain = child.stderr.take().map(|mut err| {
        let tail = tail.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            if let Ok(mut t) = tail.lock() {
                *t = String::from_utf8_lossy(&buf[buf.len().saturating_sub(8192)..]).trim().to_owned();
            }
        })
    });
    let mut reader = child.stdout.take().map(BufReader::new);
    let mut last = None;
    let answered = question_id.to_owned();
    // The resumed writer's records up to its end, or up to a new question it waits on.
    let read = move |reader: &mut Option<BufReader<std::process::ChildStdout>>, last: &mut Option<Value>| -> Option<Value> {
        let r = reader.as_mut()?;
        let mut line = Vec::new();
        loop {
            line.clear();
            match r.by_ref().take(4 * 1024 * 1024).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            let Ok(row) = serde_json::from_slice::<Value>(&line) else { continue };
            if row.get("event").and_then(Value::as_str) == Some("NeedsAnswer")
                && row.get("question_id").and_then(Value::as_str).is_some_and(|q| q != answered && q.len() <= 64)
            {
                let mut asked = row;
                asked["ok"] = Value::Bool(true);
                asked["status"] = Value::from("awaiting_user");
                return Some(asked);
            }
            if row.get("ok").is_some() {
                *last = Some(row);
            }
        }
    };
    let finish = move |child: &mut Child, drain: Option<std::thread::JoinHandle<()>>, last: Option<Value>, tail: &Mutex<String>| {
        let _ = child.wait();
        if let Some(d) = drain {
            let _ = d.join();
        }
        let stderr = tail.lock().map(|t| t.clone()).unwrap_or_default();
        settle_answer(last, &stderr)
    };
    match read(&mut reader, &mut last) {
        None => finish(&mut child, drain, last, &tail),
        Some(asked) => {
            // The writer waits on a new question: the card shows it now, and the rest arrives later.
            std::thread::spawn(move || {
                let mut last = None;
                while let Some(next) = read(&mut reader, &mut last) {
                    later(Ok(next));
                }
                later(finish(&mut child, drain, last, &tail));
            });
            Ok(asked)
        }
    }
}

/// The resumed writer's final record as the answer's result (or its refusal in plain words).
fn settle_answer(row: Option<Value>, stderr: &str) -> Result<Value, StudioError> {
    match row {
        // A paused writer (its plan's usage limit) takes the answer and waits: the card shows when it resets.
        Some(mut r) if r.get("ok").and_then(Value::as_bool) == Some(true) => {
            if let Some(limit) = usage_limit(&r, "claude") {
                r["limit"] = serde_json::to_value(limit).unwrap_or(Value::Null);
            }
            Ok(r)
        }
        other => {
            let message = other.as_ref().and_then(|r| r.get("message").and_then(Value::as_str).map(str::to_owned)).unwrap_or_else(|| stderr.trim().to_owned());
            let m = message.to_ascii_lowercase();
            Err(if m.contains("select one of the question") {
                StudioError::new("refused", "Pick one of the writer's choices", "This question takes one of its listed answers.", "Click one of the choices on the card.")
            } else if m.contains("no longer waiting") || m.contains("waiting for a different question") || m.contains("unknown question") {
                StudioError::new("refused", "The writer is no longer waiting for this answer", "The question was answered or the request ended.", "Make the film again if it stopped.")
            } else if m.contains("different answer") {
                StudioError::new("refused", "This question already has an answer", "A different answer was given first.", "Make the film again to carry on with that answer.")
            } else {
                engine_error(other.as_ref().and_then(|r| r.get("code").and_then(Value::as_str)).unwrap_or("stage_failed"), &message)
            })
        }
    }
}

/// The writer request rw-agents keeps for a film (its `.rw-script-session.json`), as far as a resume needs it.
#[derive(serde::Deserialize)]
struct KeptRequest {
    run: u128,
    provider: String,
    status: String,
}

/// A usage-limit or sign-in card's Try again names the paused request it shows. It resumes only
/// when that request is still the film's writer request, paused on the same provider; otherwise
/// nothing is started and the card says why. The resume itself passes no writer choices, so
/// rw-agents keeps the request's own model, effort, behavior, files and time limit.
pub fn check_resume(film: &Path, expected: &str, provider: Provider) -> Result<(), StudioError> {
    if !request_id_ok(expected) {
        return Err(StudioError::refused("That is not one of the writer's requests."));
    }
    let path = film.join(".rw-script-session.json");
    let kept: KeptRequest = match std::fs::metadata(&path) {
        Ok(m) if m.len() <= 64 * 1024 * 1024 => {
            let raw = std::fs::read(&path).map_err(|e| StudioError::io("Reading the paused script request", &e))?;
            serde_json::from_slice(&raw).map_err(|_| StudioError::refused("The saved writer request could not be read. Check the film and try again."))?
        }
        Ok(_) => return Err(StudioError::refused("The saved writer request is too large to read.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(moved_on()),
        Err(e) => return Err(StudioError::io("Reading the paused script request", &e)),
    };
    if kept.run.to_string() != expected {
        return Err(moved_on());
    }
    if !matches!(kept.status.as_str(), "provider_limit" | "needs_sign_in") {
        return Err(StudioError::new(
            "stale_request",
            "That script request is no longer paused",
            "It finished or was closed, so nothing was sent.",
            "Make the film again if you still need a script.",
        ));
    }
    if kept.provider != provider.id() {
        return Err(StudioError::new(
            "stale_request",
            "That script request is paused on the other provider",
            "Try again resumes it where it began, so nothing was sent.",
            "Use the card's other button to move it, or make the film again.",
        ));
    }
    Ok(())
}

/// A card's request is no longer the film's paused writer request: nothing was sent.
fn moved_on() -> StudioError {
    StudioError::new(
        "stale_request",
        "This card is for an earlier script request",
        "The film's writer has moved on since this card appeared, so nothing was sent.",
        "Use the newest card in the chat, or make the film again.",
    )
}

/// After a resumed make: the Look dock's captions choice is saved in film.json only when the engine
/// admitted the resumed request, so a stale card changes nothing. Returns whether it was saved.
pub fn keep_captions_after(view: &JobView, film: &Path, captions: &str) -> Result<bool, StudioError> {
    if !view.admitted {
        return Ok(false);
    }
    crate::film02::save_captions(film, captions)
}

/// rw-agents' request ids are decimal strings (kept as text so no digit is lost).
pub fn request_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|c| c.is_ascii_digit())
}

/// The last JSON line a short rw-agents call printed, with its stderr for the card.
pub(crate) fn agents_call(tools: &Tools, args: &[&std::ffi::OsStr]) -> Result<(Option<Value>, String), StudioError> {
    let mut cmd = Command::new(&tools.agents);
    cmd.args(args);
    provider_env(tools, &mut cmd);
    hide(&mut cmd);
    let out = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output().map_err(|e| {
        StudioError::new("engine", "The writer could not be reached", format!("Starting {} failed: {e}.", library::display(&tools.agents)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let row = String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok());
    Ok((row, String::from_utf8_lossy(&out.stderr).trim().to_owned()))
}

/// A refused request change, in the card's words.
fn request_error(message: &str) -> StudioError {
    let m = message.to_ascii_lowercase();
    if m.contains("writer request changed") || m.contains("no writer request") {
        return StudioError::new("refused", "The writer's request changed", "This card is for an earlier request; the writer has started another since.", "Make the film again to see where the script stands.");
    }
    if m.contains("no longer pending") {
        return StudioError::new("refused", "That request already ended", "The writer finished, failed or was cancelled before this click.", "Make the film again to see where the script stands.");
    }
    if m.contains("choose a different writer provider") {
        return StudioError::new("refused", "That is the same writer", "The request is already with this provider.", "Choose the other provider, or sign in and try again.");
    }
    if m.contains("pending publication") {
        return StudioError::new("busy", "The writer is saving a finished script", "A script the writer finished is still being saved to the film.", "Make the film again; it carries on with that script.");
    }
    engine_error("stage_failed", message)
}

/// Close the stopped writer request the sign-in card shows (`rw-agents cancel`):
/// only that exact request; a newer one is refused. Nothing is sent to a provider.
pub fn cancel_writer(tools: &Tools, film: &Path, request_id: &str) -> Result<Value, StudioError> {
    if !request_id_ok(request_id) {
        return Err(StudioError::refused("That is not one of the writer's requests."));
    }
    let (row, stderr) = agents_call(tools, &["cancel".as_ref(), "--project".as_ref(), film.as_os_str(), "--request-id".as_ref(), request_id.as_ref()])?;
    match row {
        Some(r) if r["ok"] == true && r["event"] == "RequestCancelled" => Ok(r),
        other => Err(request_error(other.as_ref().and_then(|r| r["message"].as_str()).unwrap_or(&stderr))),
    }
}

/// The sign-in card's Switch provider: `rw-agents switch-provider` moves the
/// stopped request to the other provider, which starts a fresh session with
/// the same verified brief (its own defaults, no attachment grant) and writes
/// the script. It runs as a job like a make, so its question, a new sign-in
/// and Stop all work the same way; when it is done, making the film carries on.
pub fn start_switch(tools: &Tools, req: &Request, request_id: &str, id: String) -> Result<Running, StudioError> {
    if !request_id_ok(request_id) {
        return Err(StudioError::refused("That is not one of the writer's requests."));
    }
    let mut cmd = Command::new(&tools.agents);
    cmd.arg("switch-provider").arg("--project").arg(&req.film).arg("--request-id").arg(request_id).arg("--provider").arg(req.provider.id());
    provider_env(tools, &mut cmd);
    hide(&mut cmd);
    let mut child = spawn(cmd, &tools.agents)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut tracker = Tracker::new(id, req);
    tracker.view.kind = "switch";
    tracker.enter("script");
    tracker.view.text = format!("Switching the writer to {}", req.provider.name());
    let logs = req.film.join(".reelwright").join("logs");
    let log = fs::create_dir_all(&logs).ok().and_then(|_| {
        let path = logs.join(format!("switch-{}.jsonl", tracker.view.started_ms));
        tracker.view.log = Some(library::display(&path));
        fs::File::create(path).ok()
    });
    Ok(Running {
        tracker: Arc::new(Mutex::new(tracker)),
        stopper: Stopper { child: Arc::new(Mutex::new(child)), flag: Arc::new(AtomicBool::new(false)) },
        stdout,
        stderr,
        log,
    })
}

/// No console window, no keyboard focus, no stdin.
pub fn hide(cmd: &mut Command) {
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn spawn(mut cmd: Command, exe: &Path) -> Result<Child, StudioError> {
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StudioError::new("engine", "The film engine could not start", format!("Starting {} failed: {e}.", library::display(exe)), "Reinstall Reelwright, or check engine.json."))
}

/// Start making one film: `rw film make`, or the writer with the composer's
/// choices first and then `rw film make` (see the module notes). This is the
/// one function the app and the harness call either way.
pub fn start(tools: &Tools, req: &Request, id: String) -> Result<Running, StudioError> {
    start_with_reviews(tools, req, id, &ReviewPolicies::default())
}

/// Start the same native Make job with the user's optional policies for produced artifacts.
pub fn start_with_reviews(
    tools: &Tools,
    req: &Request,
    id: String,
    reviews: &ReviewPolicies,
) -> Result<Running, StudioError> {
    req.writer.check()?;
    let mut child = spawn(command_with_reviews(tools, req, reviews), &tools.rw)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut tracker = Tracker::new(id.clone(), req);
    let logs = req.film.join(".reelwright").join("logs");
    let log = fs::create_dir_all(&logs).ok().and_then(|_| {
        let path = logs.join(format!("make-{}.jsonl", tracker.view.started_ms));
        tracker.view.log = Some(library::display(&path));
        fs::File::create(path).ok()
    });
    Ok(Running {
        tracker: Arc::new(Mutex::new(tracker)),
        stopper: Stopper { child: Arc::new(Mutex::new(child)), flag: Arc::new(AtomicBool::new(false)) },
        stdout,
        stderr,
        log,
    })
}

impl Running {
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }
    pub fn view(&self) -> JobView {
        self.tracker.lock().map(|t| t.view.clone()).unwrap_or_else(|p| p.into_inner().view.clone())
    }
    /// A handle a timer thread can [`Tracker::tick`] once a second.
    pub fn tracker(&self) -> Arc<Mutex<Tracker>> {
        self.tracker.clone()
    }

    /// Read progress to the end. `on` sees the view after every change.
    /// Returns the final view.
    pub fn run(mut self, mut on: impl FnMut(&JobView)) -> JobView {
        let (_, exit, tail) = self.follow(&mut on, false);
        let view = {
            let mut t = self.tracker.lock().unwrap_or_else(|p| p.into_inner());
            t.ended(self.stopper.stopped(), exit, &tail);
            if let Some(captions) = t.deferred_captions.take() {
                t.view.caption_save_error = keep_captions_after(&t.view, &t.film, captions.id()).err();
            }
            t.view.clone()
        };
        on(&view);
        view
    }

    /// Read one process's progress to its end. In the writer phase its final
    /// record is returned instead of ending the job.
    fn follow(&mut self, on: &mut impl FnMut(&JobView), writer: bool) -> (Option<Value>, Option<i32>, String) {
        let tail = Arc::new(Mutex::new(String::new()));
        let drain = self.stderr.take().map(|mut err| {
            let tail = tail.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut t) = tail.lock() {
                        t.push_str(&String::from_utf8_lossy(&buf[..n]));
                        let len = t.len();
                        if len > 4096 {
                            let cut = t.char_indices().map(|(i, _)| i).find(|&i| i >= len - 4096).unwrap_or(0);
                            t.drain(..cut);
                        }
                    }
                }
            })
        });
        let mut last = None;
        if let Some(out) = self.stdout.take() {
            let mut reader = BufReader::new(out);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.by_ref().take(4 * 1024 * 1024).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if let Some(log) = self.log.as_mut() {
                    let _ = log.write_all(&line);
                }
                let Ok(row) = serde_json::from_slice::<Value>(&line) else { continue };
                if writer && row.get("ok").is_some() {
                    last = Some(row);
                    continue;
                }
                let view = {
                    let Ok(mut t) = self.tracker.lock() else { break };
                    if !t.line(&row) {
                        continue;
                    }
                    t.view.clone()
                };
                // The final view is delivered by run() after the process exits and
                // releases the film lock, so its caption setting can settle first.
                if view.state == "running" { on(&view); }
            }
        }
        let exit = self.stopper.wait();
        if let Some(d) = drain {
            let _ = d.join();
        }
        let tail = tail.lock().map(|t| t.clone()).unwrap_or_default();
        (last, exit, tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn progress_lines_become_a_view() {
        let dir = std::env::temp_dir().join(format!("rw-make-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let req = Request { film: dir.clone(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("j1".into(), &req);
        assert_eq!(t.view.stage, "starting");
        assert!(t.view.finish_ms.is_some());
        t.line(&json!({"done":0,"provider":"codex","stage":"script","total":1,"will_run_session":true}));
        assert_eq!(t.view.stage, "script");
        assert_eq!(t.view.text, "Writing the script with Codex");
        t.line(&json!({"stage":"script","done":1,"total":1,"reused":true}));
        assert_eq!((t.view.stage, t.view.text.as_str()), ("preparing", "The script is unchanged"));
        t.line(&json!({"stage":"voice","phase":"fingerprint","done":0,"total":3}));
        assert_eq!(t.view.text, "Checking the voice model");
        t.line(&json!({"stage":"voice","phase":"model_fingerprinted","done":0,"total":3,"model_cache":"hit","model_bytes_hashed":0,"model_sha256":"x"}));
        assert!(t.view.text.contains("already known"));
        t.line(&json!({"done":0,"stage":"voice","total":3}));
        t.line(&json!({"backend":"cpu","seconds":0.4,"stage":"load"}));
        t.line(&json!({"done":1,"reused":true,"scene":"s01","sentence":1,"stage":"voice","total":3}));
        t.line(&json!({"changed":false,"scene":"s01","seconds":2.98,"stage":"join","wav":"x"}));
        t.line(&json!({"done":2,"reused":false,"scene":"s02","sentence":1,"stage":"voice","total":3}));
        assert_eq!(t.view.stage, "voice", "a narrator's scene join is not the film join");
        assert_eq!((t.view.takes_reused, t.view.takes_voiced), (1, 1));
        t.line(&json!({"done":0,"event":"start","scenes":3,"stage":"render","to_render":1,"total":256}));
        t.line(&json!({"event":"scene_skipped","reason":"inputs unchanged","scene":"s01","stage":"render"}));
        t.line(&json!({"done":120,"scene":"s02","stage":"render","total":256}));
        assert_eq!(t.view.scenes.iter().find(|s| s.id == "s02").unwrap().render, "rendering");
        t.line(&json!({"done":256,"event":"scene_done","frames":256,"scene":"s02","stage":"render","total":256}));
        t.line(&json!({"event":"scene_skipped","reason":"inputs unchanged","scene":"s03","stage":"render"}));
        t.line(&json!({"done":0,"stage":"join","total":1}));
        assert_eq!(t.view.stage, "join");
        t.line(&json!({"ok":true,"status":"done","film":"C:\\f\\out\\film.mp4","duration":11.23,"seconds":16.9,
            "stages":{"render":{"seconds":2.5,"skipped":false,"report":{"rendered":["s02"],"scenes_skipped":["s01","s03"]}},"script":{"seconds":0.01,"skipped":true,"report":{"tokens":7170}}}}));
        assert_eq!(t.view.state, "done");
        assert_eq!(t.view.rendered, vec!["s02"]);
        assert_eq!(t.view.skipped, vec!["s01", "s03"]);
        assert_eq!(t.view.tokens, Some(7170));
        assert_eq!(t.view.text, "Made the film · rendered 1 scene, kept 2");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn review_stop_and_failures() {
        let dir = std::env::temp_dir().join(format!("rw-make2-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let req = Request { film: dir.clone(), provider: Provider::Claude, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("j2".into(), &req);
        t.line(&json!({"ok":true,"status":"awaiting_review","stage":"script","next_stage":"voice","stages":{"script":{"seconds":8.7,"report":{"tokens":7170}}}}));
        assert_eq!(t.view.state, "awaiting_review");
        let mut t = Tracker::new("j3".into(), &req);
        t.line(&json!({"ok":false,"code":"film_error","message":"another film operation is using this project"}));
        assert_eq!(t.view.state, "failed");
        assert_eq!(t.view.error.as_ref().unwrap().title, "This film is busy");
        let mut t = Tracker::new("j4".into(), &req);
        t.ended(true, Some(1), "");
        assert_eq!(t.view.state, "cancelled");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn optional_review_policies_and_host_receipts() {
        let scratch = tempfile::tempdir().unwrap();
        let req = Request {
            film: scratch.path().to_owned(), provider: Provider::Codex, review: Review::Skip,
            writer: Writer::default(),
        };
        let tools = Tools {
            rw: "rw.exe".into(), agents: "agents".into(), voice: "voice".into(), motion: "motion".into(),
            ffmpeg: "ffmpeg".into(), weights: "weights".into(), anchor: "anchor".into(), codex: None, claude: None,
        };
        let old: ReviewPolicies = serde_json::from_value(json!({})).unwrap();
        assert_eq!(old, ReviewPolicies::default());
        assert!(!command(&tools, &req).get_args().any(|a| a == "--review-cut"));
        let policies: ReviewPolicies = serde_json::from_value(json!({
            "storyboard":"notify","voice":"skip","music":"notify","cut":"stop"
        })).unwrap();
        let args: Vec<_> = command_with_reviews(&tools, &req, &policies).get_args()
            .map(|a| a.to_string_lossy().into_owned()).collect();
        for pair in [["--review-storyboard","notify"],["--review-voice","skip"],["--review-music","notify"],["--review-cut","stop"]] {
            assert!(args.windows(2).any(|w| w == pair));
        }

        let mut tracker = Tracker::new("gates".into(), &req);
        let soundtrack = json!({"mix":"narration_only","music_tracks":[]});
        let film = json!({"film":{"path":"out/film.mp4"}});
        assert!(tracker.line(&json!({"ok":true,"event":"stage_review","stage":"music","status":"review_available",
            "revision":"1".repeat(64),"content":soundtrack})));
        assert_eq!(tracker.view.state, "running");
        assert!(tracker.view.finished_ms.is_none());
        assert_eq!(tracker.view.stage_reviews[&ReviewStage::Music].content,soundtrack);
        assert!(tracker.line(&json!({"ok":true,"event":"stage_review","stage":"cut","status":"awaiting_review",
            "revision":"2".repeat(64),"content":film})));
        tracker.ended(false, Some(0), "");
        assert_eq!((tracker.view.state,tracker.view.stage),("awaiting_review","cut"));
        let receipt=&tracker.view.stage_reviews[&ReviewStage::Cut];
        assert_eq!(receipt.revision,"2".repeat(64));
        assert_eq!(receipt.content,film);
        let wire=serde_json::to_value(&tracker.view).unwrap();
        assert_eq!(wire["stage_reviews"]["cut"]["status"],"awaiting_review");
        assert_eq!(wire["stage_reviews"]["music"]["content"],soundtrack);
    }

    #[test]
    fn questions_and_sign_in_states() {
        let dir = std::env::temp_dir().join(format!("rw-make3-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let req = Request { film: dir.clone(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("q".into(), &req);
        t.line(&json!({"event":"NeedsAnswer","status":"awaiting_user","provider":"codex","stage":"script","question_id":"17-q1","scene_id":null,"question":"Which figure?","options":["Nine","Twelve"],"allow_text":true,"source":"ask_user"}));
        assert_eq!(t.view.state, "running", "the job keeps running while the writer waits");
        assert_eq!(t.view.question.as_ref().unwrap()["question_id"], "17-q1");
        t.line(&json!({"stage":"script","event":"answer_received","status":"running","question_id":"17-q1"}));
        assert!(t.view.question.is_none());
        // The paused route and the legacy failure route both give the reason.
        let mut t = Tracker::new("s1".into(), &req);
        t.line(&json!({"ok":true,"status":"needs_sign_in","event":"NeedsSignIn","stage":"script","provider":"codex","reason":"expired"}));
        assert_eq!((t.view.state, t.view.sign_in.as_deref(), t.view.sign_in_reason.as_deref()), ("needs_sign_in", Some("codex"), Some("expired")));
        let mut t = Tracker::new("s2".into(), &req);
        t.line(&json!({"ok":false,"code":"needs_sign_in","event":"NeedsSignIn","provider":"claude","reason":"subscription_required"}));
        assert_eq!((t.view.state, t.view.sign_in.as_deref(), t.view.sign_in_reason.as_deref()), ("needs_sign_in", Some("claude"), Some("subscription_required")));
        // The stopped request's id comes with the card, as a string with every digit.
        let mut t = Tracker::new("s3".into(), &req);
        t.line(&json!({"ok":true,"status":"needs_sign_in","event":"NeedsSignIn","stage":"script","provider":"claude","reason":"not_signed_in","request_id":"1764100000123456789"}));
        assert_eq!(t.view.sign_in_request.as_deref(), Some("1764100000123456789"));
        assert_eq!(serde_json::to_value(&t.view).unwrap()["sign_in_request"], "1764100000123456789");
        let mut t = Tracker::new("s4".into(), &req);
        t.line(&json!({"ok":true,"status":"needs_sign_in","provider":"claude","request_id":"12; rm"}));
        assert!(t.view.sign_in_request.is_none(), "only a decimal id is kept");
        let _ = fs::remove_dir_all(dir);
    }

    /// 0.3.1: a writer stopped by its plan's usage limit pauses as `provider_limit`,
    /// with the reset time and the paused request; never a sign-in, never "made".
    #[test]
    fn usage_limit_pauses_with_its_reset_time() {
        let dir = std::env::temp_dir().join(format!("rw-make-limit-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let req = Request { film: dir.clone(), provider: Provider::Claude, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("l1".into(), &req);
        t.line(&json!({"ok":true,"stage":"script","status":"provider_limit","event":"provider_limit","code":"usage_limit_exceeded","provider":"claude","request_id":"1764100000123456789","resets_at":"2026-12-02T23:33:00Z"}));
        assert_eq!(t.view.state, "provider_limit");
        assert!(t.view.sign_in.is_none() && t.view.error.is_none() && t.view.output.is_none());
        assert_eq!(t.view.limit, Some(UsageLimit { provider: "claude".into(), resets_at: Some("2026-12-02T23:33:00Z".into()), reset_hint: None, request_id: Some("1764100000123456789".into()) }));
        assert_eq!(t.view.text, "Your Claude plan's usage limit is reached");
        let v = serde_json::to_value(&t.view).unwrap();
        assert_eq!((v["state"].as_str(), v["limit"]["resets_at"].as_str()), (Some("provider_limit"), Some("2026-12-02T23:33:00Z")));
        // A local clock only when no absolute time; neither is fine.
        let hint = usage_limit(&json!({"status":"provider_limit","provider":"codex","resets_at":null,"reset_hint":"7 PM","request_id":"12"}), "claude").unwrap();
        assert_eq!((hint.provider.as_str(), hint.resets_at, hint.reset_hint.as_deref()), ("codex", None, Some("7 PM")));
        let none = usage_limit(&json!({"ok":false,"code":"usage_limit_exceeded","provider":"x","resets_at":"soon\n","reset_hint":"a\u{7}b","request_id":"1; rm"}), "codex").unwrap();
        assert_eq!(none, UsageLimit { provider: "codex".into(), resets_at: None, reset_hint: None, request_id: None });
        assert!(usage_limit(&json!({"ok":true,"status":"needs_sign_in"}), "codex").is_none());
        // The provider switch job pauses the same way.
        let mut s = Tracker::new("l2".into(), &req);
        s.view.kind = "switch";
        s.line(&json!({"ok":true,"stage":"script","status":"provider_limit","event":"provider_limit","code":"usage_limit_exceeded","provider":"claude","request_id":"77","resets_at":null}));
        assert_eq!((s.view.state, s.view.limit.as_ref().map(|l| l.request_id.as_deref())), ("provider_limit", Some(Some("77"))));
        assert_eq!(engine_error("usage_limit_exceeded", "").kind, "usage_limit");
        assert!(engine_error("", "stage provider budget expired").fix.contains("Writing time limit"));
        let _ = fs::remove_dir_all(dir);
    }

    /// The composer's Writing time limit (5, 15, 30 or 60 minutes) reaches `rw film make`
    /// as `--script-timeout-seconds`; the default and a resume pass none.
    #[test]
    fn writing_time_limit_reaches_rw_film_make() {
        let dir = std::env::temp_dir().join(format!("rw-make-budget-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let tools = Tools {
            rw: "C:/rw.exe".into(), agents: "C:/bin/rw-agents.exe".into(), voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None,
        };
        for (json, want) in [(r#"{"script_timeout_seconds":300}"#, Some("300")), (r#"{"script_timeout_seconds":1800}"#, Some("1800")), (r#"{"script_timeout_seconds":3600}"#, Some("3600")), (r#"{"script_timeout_seconds":null}"#, None), ("{}", None)] {
            let writer: Writer = serde_json::from_str(json).unwrap();
            assert!(writer.check().is_ok());
            let req = Request { film: dir.clone(), provider: Provider::Claude, review: Review::Stop, writer };
            let args: Vec<String> = command(&tools, &req).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            let got = args.windows(2).find(|w| w[0] == "--script-timeout-seconds").map(|w| w[1].clone());
            assert_eq!(got.as_deref(), want, "{json}");
        }
        let zero: Writer = serde_json::from_str(r#"{"script_timeout_seconds":0}"#).unwrap();
        assert!(zero.check().is_err());
        let _ = fs::remove_dir_all(dir);
    }

    /// rw-agents switch-provider as a job: the switch line carries "ok" but the job goes on;
    /// the new provider may ask or need a sign-in; it ends when the script is written.
    #[test]
    fn a_provider_switch_is_followed_to_the_written_script() {
        let dir = tempfile::tempdir().unwrap();
        let req = Request { film: dir.path().to_owned(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("sw".into(), &req);
        t.view.kind = "switch";
        t.line(&json!({"ok":true,"stage":"script","event":"ProviderSwitched","previous":{"request_id":"11","provider":"claude","new_provider":"codex","new_request_id":"12"}}));
        assert_eq!((t.view.state, t.view.stage, t.view.provider), ("running", "script", Provider::Codex));
        assert!(t.view.text.contains("Codex"));
        t.line(&json!({"event":"NeedsAnswer","status":"awaiting_user","provider":"codex","stage":"script","request_id":"12","question_id":"12-q1","question":"Which figure?","options":["Nine"],"allow_text":true,"source":"ask_user"}));
        assert_eq!(t.view.question.as_ref().unwrap()["question_id"], "12-q1");
        t.line(&json!({"ok":true,"stage":"script","status":"done","done":1,"total":1,"provider":"codex","tokens":9120,"request_id":"12","switched_from":{"request_id":"11"}}));
        assert_eq!((t.view.state, t.view.text.as_str(), t.view.tokens), ("done", "Codex wrote the script", Some(9120)));
        assert!(t.view.output.is_none(), "no film was made by the switch");
        let mut t = Tracker::new("sw2".into(), &req);
        t.view.kind = "switch";
        t.line(&json!({"ok":false,"code":"stage_failed","message":"writer request changed; refresh the current request"}));
        assert_eq!((t.view.state, t.view.error.as_ref().unwrap().title.as_str()), ("failed", "The writer's request changed"));
        let mut t = Tracker::new("sw3".into(), &req);
        t.view.kind = "switch";
        t.ended(true, Some(1), "");
        assert!(t.view.text.contains("Stopped the Codex session"));
        let tools = Tools { rw: "rw".into(), agents: "agents".into(), voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None };
        assert!(start_switch(&tools, &req, "not-a-number", "x".into()).is_err());
        assert!(cancel_writer(&tools, dir.path(), "").is_err());
    }

    #[test]
    fn writer_progress_survives_ticks_and_both_stop_paths() {
        let dir = tempfile::tempdir().unwrap();
        let req = Request { film: dir.path().to_owned(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let event = json!({"stage":"script","event":"writer_progress","status":"writing","request_id":"42","elapsed_s":182,"budget_seconds":900});
        let mut t = Tracker::new("heartbeat".into(), &req);
        let started = json!({"stage":"script","status":"running","done":0,"total":1,"request_id":"42","budget_seconds":900});
        assert!(t.line(&started));
        assert_eq!(t.view.writer_progress.as_ref().unwrap().elapsed_s,0);
        assert!(t.line(&event));
        t.tick();
        assert_eq!((t.view.stage,t.view.state),("script","running"));
        assert_eq!(t.view.text, "Still writing with Codex (182s elapsed, 900s limit)");
        assert!(t.view.finish_ms.is_none());
        let view = serde_json::to_value(&t.view).unwrap();
        assert_eq!(view["writer_progress"]["request_id"],"42");
        t.line(&json!({"event":"NeedsAnswer","stage":"script","question":"Which duration?"}));
        assert!(!t.line(&event));
        assert!(t.view.question.is_some() && t.view.writer_progress.is_none());
        t.line(&json!({"stage":"script","event":"answer_received"}));
        assert!(t.line(&event));
        t.line(&json!({"ok":true,"stage":"script","event":"RequestCancelled","status":"cancelled","request_id":"42"}));
        assert_eq!(t.view.state,"cancelled");
        assert!(t.view.writer_progress.is_none());
        let mut t = Tracker::new("studio-stop".into(), &req);
        t.line(&event);
        t.ended(true, None, "");
        assert_eq!(t.view.state,"cancelled");
        assert!(t.view.writer_progress.is_none());
    }

    #[test]
    fn the_composers_choices_go_to_rw_film_make() {
        let dir = std::env::temp_dir().join(format!("rw-make4-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let tools = Tools {
            rw: "C:/rw.exe".into(), agents: "C:/bin/rw-agents.exe".into(), voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None,
        };
        let args = |req: &Request| -> Vec<String> { command(&tools, req).get_args().map(|a| a.to_string_lossy().into_owned()).collect() };
        let mut req = Request { film: dir.clone(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let plain = args(&req);
        assert!(!plain.iter().any(|a| matches!(a.as_str(), "--model" | "--effort" | "--behavior" | "--attach")), "Auto and Ask pass nothing");
        assert!(!plain.iter().any(|a| a == "--library"), "no library unless the host found one");
        req.writer = Writer { model: Some("gpt-6.1-sol".into()), effort: Some("medium".into()), behavior: Some("do".into()), attach: vec![dir.join("note.txt")], script_timeout_seconds:Some(1234), library: Some(dir.join("Library")), ..Writer::default() };
        let full = args(&req);
        assert!(full.windows(2).any(|w| w[0] == "--library" && w[1].ends_with("Library")), "the first writer gets the selected library");
        let from_composer: Writer = serde_json::from_str(r#"{"library":"C:\\Elsewhere"}"#).unwrap();
        assert!(from_composer.library.is_none(), "the composer cannot choose the library");
        assert!(full.windows(2).any(|w| w == ["--model", "gpt-6.1-sol"]) && full.windows(2).any(|w| w == ["--effort", "medium"]));
        assert!(full.windows(2).any(|w| w == ["--behavior", "proceed"]));
        assert!(full.windows(2).any(|w| w == ["--script-timeout-seconds", "1234"]));
        assert!(!plain.iter().any(|a| a == "--script-timeout-seconds"));
        assert!(full.windows(2).any(|w| w[0] == "--attach" && w[1].ends_with("note.txt")));
        req.writer.model = None;
        assert!(!args(&req).iter().any(|a| a == "--effort"), "no effort without a chosen model");
        assert!(req.writer.check().is_err(), "a missing file is refused before the engine starts");
        assert!(answer(&tools, &dir, "not-an-id", "x").is_err());
        // Captions: off passes nothing; the film's stored choice goes as --captions.
        assert!(!plain.iter().any(|a| a == "--captions"), "captions are off unless chosen");
        crate::film02::set_captions(&dir, "both").unwrap();
        assert!(args(&req).windows(2).any(|w| w == ["--captions", "both"]));
        crate::film02::set_captions(&dir, "export").unwrap();
        assert!(args(&req).windows(2).any(|w| w == ["--captions", "export"]));
        crate::film02::set_captions(&dir, "off").unwrap();
        assert!(!args(&req).iter().any(|a| a == "--captions"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_switched_request_carries_on_with_exactly_its_own_options() {
        // The window's make after a provider switch (app/src/shell/actions.ts SWITCHED_WRITER). rw-agents
        // gives the switched request the default options, no files and its own time limit, so this make
        // passes none of them: the engine then hands the written draft to review instead of starting a
        // second writer request for options that differ (rw-agents film.rs, the completed-request match).
        let dir = std::env::temp_dir().join(format!("rw-make-switched-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let tools = Tools {
            rw: "C:/rw.exe".into(), agents: "C:/bin/rw-agents.exe".into(), voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None,
        };
        let writer: Writer = serde_json::from_str(r#"{"model":null,"effort":null,"behavior":"ask","attach":[],"script_timeout_seconds":null}"#).unwrap();
        assert!(writer.is_default());
        let req = Request { film: dir.clone(), provider: Provider::Codex, review: Review::Stop, writer };
        let args: Vec<String> = command(&tools, &req).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(
            !args.iter().any(|a| matches!(a.as_str(), "--model" | "--effort" | "--behavior" | "--attach" | "--script-timeout-seconds")),
            "a switched request's make passes no writer options: {args:?}"
        );
        assert!(args.windows(2).any(|w| w == ["--provider", "codex"]), "it carries on with the provider that took the request over");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_review_result_keeps_the_revision_for_explicit_archive() {
        let dir = tempfile::tempdir().unwrap();
        let req = Request { film: dir.path().to_owned(), provider: Provider::Codex, review: Review::Stop,
            writer: Writer::default() };
        let rev = "a".repeat(64);
        let mut tracker = Tracker::new("recovery".into(), &req);
        tracker.line(&json!({"ok":false,"code":"legacy_review_inputs","draft_revision":rev}));
        tracker.ended(false, Some(1), "");
        let view = serde_json::to_value(&tracker.view).unwrap();
        assert_eq!(view["state"], "legacy_review");
        assert_eq!(view["legacy_draft_revision"], rev);
        assert!(view["error"].is_null());
    }

    #[test]
    fn completed_review_failure_keeps_the_exact_request_and_distinguishes_a_stale_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let id = "1764100000123456789";
        let mut req = Request { film: dir.path().to_owned(), provider: Provider::Codex, review: Review::Stop,
            writer: Writer { continue_request: Some(id.to_owned()), ..Writer::default() } };
        let first = serde_json::to_value(Tracker::new("first".into(), &req).view).unwrap();
        assert!(first.get("retry_save").is_none());
        req.writer.retry_save = true;
        for (code, kind) in [("draft_review_save_failed", "draft_review_save_failed"), ("stale_writer_handoff", "stale_request")] {
            let mut tracker = Tracker::new("review-save".into(), &req);
            tracker.line(&json!({"ok":false, "code":code, "message":"The saved review could not be opened"}));
            tracker.ended(false, Some(1), "");
            let view = serde_json::to_value(&tracker.view).unwrap();
            assert_eq!(view["state"], "failed");
            assert_eq!(view["provider"], "codex");
            assert_eq!(view["continue_request"], id, "Studio needs the exact completed request from the failed job");
            assert_eq!(view["retry_save"], true, "The job must identify a save-only retry even after a window reload");
            assert_eq!(view["error"]["kind"], kind);
        }
    }

    /// A process standing in for rw.exe: Windows' ping, with no output pipe.
    fn ping(count: u32) -> Child {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("PING.EXE");
        let mut cmd = Command::new(exe);
        cmd.args(["-n", &count.to_string(), "127.0.0.1"]).stdout(Stdio::null()).stderr(Stdio::null());
        hide(&mut cmd);
        cmd.spawn().unwrap()
    }
    fn running_with(child: Child, film: &Path) -> Running {
        let req = Request { film: film.to_path_buf(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        Running {
            tracker: Arc::new(Mutex::new(Tracker::new("stop".into(), &req))),
            stopper: Stopper { child: Arc::new(Mutex::new(child)), flag: Arc::new(AtomicBool::new(false)) },
            stdout: None,
            stderr: None,
            log: None,
        }
    }

    #[test]
    fn terminal_job_settles_deferred_captions_even_when_saving_fails() {
        use std::os::windows::process::CommandExt;
        for blocked in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let film = dir.path();
            let req = Request { film: film.to_owned(), provider: Provider::Codex, review: Review::Stop,
                writer: Writer { resume_request: Some("71".into()), captions: Some(crate::film02::Captions::Both), ..Writer::default() } };
            let lock = fs::File::create(film.join(".rw-film.lock")).unwrap();
            if blocked { lock.try_lock().unwrap(); }
            let mut cmd = Command::new("cmd.exe");
            hide(&mut cmd);
            let mut child = cmd.raw_arg(r#"/d /c echo {"ok":true,"film":"out/movie.mp4"}"#)
                .stdout(Stdio::piped()).spawn().unwrap();
            let stdout = child.stdout.take();
            let mut running = running_with(child, film);
            running.stdout = stdout;
            running.tracker = Arc::new(Mutex::new(Tracker::new("caption-test".into(), &req)));
            let mut terminal = 0;
            running.run(|view| {
                if view.state == "running" { return; }
                terminal += 1;
                assert_eq!(view.state, "done");
                assert!(view.output.is_some());
                let warning = serde_json::to_value(view).unwrap()["caption_save_error"].clone();
                assert_eq!(warning.is_object(), blocked, "caption write outcome at first terminal view");
                assert_eq!(crate::film02::stored_captions(film).id(), if blocked { "off" } else { "both" },
                    "terminal view was published before the captions write settled");
            });
            assert_eq!(terminal, 1);
        }
    }

    /// Finding 6: with rw.exe's output already closed, the watcher waits for
    /// the exit. Before the fix it waited holding the process lock, so Stop
    /// blocked until the process ended by itself (60 s here). Now Stop gets
    /// through at once, reports that Windows ended the process, and the job
    /// says cancelled.
    #[test]
    fn stop_reaches_a_process_whose_output_has_closed() {
        let dir = std::env::temp_dir().join(format!("rw-stop-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let running = running_with(ping(60), &dir);
        let stopper = running.stopper();
        let watcher = std::thread::spawn(move || running.run(|_| {}));
        std::thread::sleep(std::time::Duration::from_millis(400));
        let t = Instant::now();
        assert_eq!(stopper.stop(), Ok(Stopped::Stopped));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "Stop was kept waiting {:?}", t.elapsed());
        let view = watcher.join().unwrap();
        assert_eq!(view.state, "cancelled");
        assert!(stopper.stopped());
        let _ = fs::remove_dir_all(dir);
    }

    /// Stop after rw.exe already exited is not reported as a cancel, and a
    /// final record the engine gave stands over a late Stop.
    #[test]
    fn a_finished_make_keeps_its_own_result() {
        let dir = std::env::temp_dir().join(format!("rw-stop2-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let running = running_with(ping(1), &dir);
        let stopper = running.stopper();
        let view = running.run(|_| {});
        assert_eq!(view.state, "failed", "no final record: the engine stopped without saying why");
        assert_eq!(stopper.stop(), Ok(Stopped::AlreadyFinished));
        assert!(!stopper.stopped(), "not marked as stopped");
        let req = Request { film: dir.clone(), provider: Provider::Codex, review: Review::Stop, writer: Writer::default() };
        let mut t = Tracker::new("done".into(), &req);
        t.line(&json!({"ok":true,"film":"C:/x/out/film.mp4","duration":9.6,"stages":{}}));
        assert_eq!(t.view.state, "done");
        t.ended(true, Some(1), "");
        assert_eq!(t.view.state, "done", "the made film is not reported as cancelled");
        let _ = fs::remove_dir_all(dir);
    }

    /// A kill Windows refuses is reported, and the job is not marked stopped.
    #[test]
    fn a_refused_kill_is_reported() {
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let err = stop_outcome(Err(denied()), false, 4242).unwrap_err();
        assert_eq!(err.title, "The film engine could not be stopped");
        assert!(err.detail.contains("4242") && err.detail.contains("still running"));
        assert_eq!(stop_outcome(Err(denied()), true, 1), Ok(Stopped::AlreadyFinished));
        assert_eq!(stop_outcome(Ok(()), false, 1), Ok(Stopped::Stopped));
    }

    /// 0.3.1 review: Try again resumes exactly the paused request its card names, on its own provider.
    #[test]
    fn a_resume_names_the_paused_request() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let film = std::env::temp_dir().join(format!("rw-resume-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&film).unwrap();
        let record = |run: &str, provider: &str, status: &str| {
            std::fs::write(film.join(".rw-script-session.json"), format!(r#"{{"run":{run},"provider":"{provider}","stage":"script","status":"{status}","options":{{}},"attachments":[],"questions":[]}}"#)).unwrap()
        };
        let id = "1764100000123456789012";
        assert!(check_resume(&film, id, Provider::Claude).unwrap_err().title.contains("earlier script request"), "no request at all");
        record(id, "claude", "provider_limit");
        assert!(check_resume(&film, id, Provider::Claude).is_ok());
        record(id, "claude", "needs_sign_in");
        assert!(check_resume(&film, id, Provider::Claude).is_ok());
        assert!(check_resume(&film, id, Provider::Codex).unwrap_err().title.contains("other provider"));
        record("1764100000123456789013", "claude", "provider_limit");
        assert!(check_resume(&film, id, Provider::Claude).unwrap_err().title.contains("earlier script request"), "a newer request is paused");
        record(id, "claude", "done");
        assert!(check_resume(&film, id, Provider::Claude).unwrap_err().title.contains("no longer paused"));
        assert!(check_resume(&film, "12; rm", Provider::Claude).is_err());
        let _ = std::fs::remove_dir_all(film);
    }

    /// 0.3.1 round 3: Try again carries its request ID to Make (`--resume-request`), where rw-core
    /// checks it at the locked stage admission; the run's captions go as a flag, not a film.json write.
    #[test]
    fn a_resume_carries_its_request_to_make() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Tools { rw: "rw".into(), agents: "agents".into(), voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None };
        let args = |writer: Writer| -> Vec<String> {
            let req = Request { film: dir.path().to_owned(), provider: Provider::Claude, review: Review::Stop, writer };
            command(&tools, &req).get_args().map(|a| a.to_string_lossy().into_owned()).collect()
        };
        let id = "1764100000123456789";
        let resumed = args(Writer { resume_request: Some(id.into()), captions: Some(crate::film02::Captions::Both), ..Writer::default() });
        let at = resumed.iter().position(|a| a == "--resume-request").expect("the request ID goes to Make");
        assert_eq!(resumed[at + 1], id, "as the decimal string the card shows");
        assert_eq!(resumed.iter().filter(|a| *a == "--resume-request").count(), 1);
        let c = resumed.iter().position(|a| a == "--captions").expect("the run's captions");
        assert_eq!(resumed[c + 1], "both");
        assert!(!dir.path().join("film.json").exists(), "building the command writes nothing");
        for writer in [Writer::default(), Writer { resume_request: Some("12; rm".into()), ..Writer::default() }] {
            let plain = args(writer);
            assert!(!plain.iter().any(|a| a == "--resume-request"), "{plain:?}");
            assert!(!plain.iter().any(|a| a == "--captions"), "off passes nothing");
        }
        let completed = |request: &str| Writer { continue_request: Some(request.into()), ..Writer::default() };
        let handoff = args(completed(id));
        assert!(handoff.windows(2).any(|p| p == ["--continue-request", id]));
        assert!(!handoff.iter().any(|a| a == "--resume-request"));
        assert!(completed("").check().is_err());
        assert!(Writer { resume_request: Some(id.into()), ..completed(id) }.check().is_err());
        // The composer cannot name a request or captions of its own.
        let from_composer: Writer = serde_json::from_str(r#"{"resume_request":"77","continue_request":"88","retry_save":true,"captions":"both"}"#).unwrap();
        assert!(from_composer.resume_request.is_none() && from_composer.continue_request.is_none() && from_composer.captions.is_none());
        assert!(!from_composer.retry_save);
    }

    /// 0.3.1 round 3: a stale card refused at Make's locked admission says so in the card's words,
    /// and the deferred captions choice is not saved; an admitted resume saves it after the run.
    #[test]
    fn a_stale_resume_changes_nothing_and_an_admitted_one_keeps_its_captions() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let resumed = |id: &str| Request { film: film.to_owned(), provider: Provider::Claude, review: Review::Stop, writer: Writer { resume_request: Some(id.into()), ..Writer::default() } };
        let mut stale = Tracker::new("j".into(), &resumed("41"));
        assert!(!stale.view.admitted && stale.view.resume_request.as_deref() == Some("41"));
        stale.line(&json!({"ok":false,"code":"stale_writer_request","message":"This writer request is no longer waiting for a retry. Refresh the film."}));
        // A plain outcome, not a failure: no error card.
        assert_eq!((stale.view.state, stale.view.text.as_str(), stale.view.error.is_none()), ("request_changed", "This request changed since it paused; start it again", true));
        stale.ended(false, Some(1), "");
        assert_eq!(stale.view.state, "request_changed", "the nonzero exit does not turn it into a failure");
        assert!(!stale.view.admitted);
        // Elsewhere (an answer's refusal), the same code reads as the stale card.
        let e = engine_error("stale_writer_request", "This writer request is no longer waiting for a retry. Refresh the film.");
        assert!(e.kind == "stale_request" && e.title.contains("earlier script request") && e.detail.contains("nothing was sent"), "{e:?}");
        assert!(!keep_captions_after(&stale.view, film, "both").unwrap());
        assert!(!film.join("film.json").exists(), "a stale card leaves film.json alone");
        // A record from another request does not admit this one; the resumed request's own does.
        let mut ok = Tracker::new("k".into(), &resumed("42"));
        ok.line(&json!({"stage":"script","status":"running","request_id":"43"}));
        assert!(!ok.view.admitted);
        ok.line(&json!({"stage":"script","status":"running","done":0,"total":1,"request_id":"42","budget_seconds":900}));
        assert!(ok.view.admitted);
        ok.line(&json!({"ok":false,"code":"stale_writer_request"}));
        assert_eq!(ok.view.state, "request_changed");
        assert_eq!(serde_json::to_value(&ok.view).unwrap()["admitted"], true);
        assert!(ok.view.text.contains("accepted the retry"));
        assert!(keep_captions_after(&ok.view, film, "both").unwrap());
        assert_eq!(crate::film02::stored_captions(film), crate::film02::Captions::Both);
        assert!(!keep_captions_after(&ok.view, film, "both").unwrap(), "already saved");
        // A later step or Make's own result also shows admission; a plain make is admitted from the start.
        let mut later = Tracker::new("l".into(), &resumed("44"));
        later.line(&json!({"stage":"voice","done":0,"total":3}));
        assert!(later.view.admitted);
        let mut done = Tracker::new("m".into(), &resumed("45"));
        done.line(&json!({"ok":true,"status":"done","stages":{}}));
        assert!(done.view.admitted);
        let plain = Request { film: film.to_owned(), provider: Provider::Claude, review: Review::Stop, writer: Writer::default() };
        assert!(Tracker::new("n".into(), &plain).view.admitted);
    }

    /// 0.3.1 round 3: a detached writer that asks again after an answer: the new question comes
    /// back at once (the writer waits for it), and its final record arrives afterwards.
    #[cfg(windows)]
    #[test]
    fn a_detached_follow_up_question_comes_back_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let fake = dir.path().join("agents.cmd");
        let script = [
            "@echo off".to_owned(),
            r#"echo {"stage":"script","event":"answer_received","question_id":"12-q1"}"#.to_owned(),
            r#"echo {"event":"NeedsAnswer","status":"awaiting_user","provider":"codex","stage":"script","request_id":"12","question_id":"12-q2","question":"Which logo?","options":["Round"],"allow_text":true,"source":"ask_user"}"#.to_owned(),
            ":w".to_owned(),
            format!(r#"if not exist "{}" (ping -n 2 127.0.0.1 >nul & goto w)"#, go.display()),
            r#"echo {"ok":true,"status":"done","stage":"script","provider":"codex","request_id":"12"}"#.to_owned(),
        ];
        std::fs::write(&fake, script.join("\r\n") + "\r\n").unwrap();
        let tools = Tools { rw: "rw".into(), agents: fake, voice: "v".into(), motion: "m".into(), ffmpeg: "f".into(), weights: "w".into(), anchor: "a".into(), codex: None, claude: None };
        let (tx, rx) = std::sync::mpsc::channel();
        let asked = answer_then(&tools, dir.path(), "12-q1", "Nine", move |r| {
            let _ = tx.send(r);
        })
        .unwrap();
        assert_eq!((asked["status"].as_str(), asked["question_id"].as_str(), asked["ok"].as_bool()), (Some("awaiting_user"), Some("12-q2"), Some(true)), "{asked}");
        assert!(rx.try_recv().is_err(), "the writer is still waiting");
        std::fs::write(&go, b"").unwrap();
        let last = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the final record").unwrap();
        assert_eq!((last["status"].as_str(), last["request_id"].as_str()), (Some("done"), Some("12")));
        // A writer that just finishes answers within the call, as before.
        let once = dir.path().join("once.cmd");
        std::fs::write(&once, "@echo off\r\necho {\"ok\":true,\"status\":\"done\",\"stage\":\"script\",\"provider\":\"codex\",\"request_id\":\"12\"}\r\n").unwrap();
        let tools = Tools { agents: once, ..tools };
        assert_eq!(answer(&tools, dir.path(), "12-q1", "Nine").unwrap()["status"], "done");
    }
}

