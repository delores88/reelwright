//! Optional second opinion. Only the explicit Apply command edits the film.
use crate::{Result, StudioError, pin, script};
use anyhow::ensure;
use rw_agents::opinion::{self, Reply};
use rw_core::project::Project;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    path::Path,
    sync::Mutex,
};

pub struct Snapshot {
    film: pin::HeldDir,
    pub writer: String,
    pub provider: String,
    pub revision: String,
    brief: String,
    script: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub revision: String,
    pub writer: String,
    pub provider: String,
    pub verdict: opinion::Verdict,
    pub findings: Vec<opinion::Finding>,
}
impl Report {
    fn reply(&self) -> Reply {
        Reply {
            verdict: self.verdict.clone(),
            findings: self.findings.clone(),
        }
    }

    fn edit_args(&self, index: usize) -> Result<Value> {
        let finding = self
            .findings
            .get(index)
            .ok_or_else(|| problem("Unknown review finding."))?;
        let text = finding
            .suggested_text
            .as_deref()
            .ok_or_else(|| problem("This finding has no suggested text."))?;
        Ok(json!({
            "scene_id": finding.line.scene_id, "sentence_id": finding.line.sentence_id,
            "text": script::check_line(text)?, "suggested_by": self.provider, "applied_by": "you",
            "reviewed_revision": self.revision, "finding_index": index,
        }))
    }
}
#[derive(Debug, Serialize)]
pub struct Reviewed {
    pub result: Option<Report>,
    pub stale: bool,
}
fn problem(detail: &str) -> StudioError {
    StudioError::new(
        "review",
        "Script review unavailable",
        detail,
        "Open the current script and try again.",
    )
}
fn data<T>(r: anyhow::Result<T>) -> Result<T> {
    r.map_err(|_| problem("The film or its saved review could not be read or verified."))
}
fn limited(dir: &Path, name: &str, limit: u64) -> anyhow::Result<String> {
    let (file, meta) = pin::plain_file(&dir.join(name), true)?;
    ensure!(meta.len() <= limit, "file exceeds review limit");
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= limit, "file exceeds review limit");
    Ok(text)
}
fn read_script(dir: &Path) -> anyhow::Result<Value> {
    let raw = limited(dir, "script.json", 2 * 1024 * 1024)?;
    Ok(serde_json::from_str(raw.trim_start_matches('\u{feff}'))?)
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn name(revision: &str) -> String {
    format!("second-opinion-{revision}.json")
}

pub fn prepare(dir: &Path, enabled: bool) -> Result<Snapshot> {
    if !enabled {
        return Err(problem("A second opinion is turned off."));
    }
    let film = pin::plain_dir(dir).map_err(|e| StudioError::io("Opening the film", &e))?;
    let project = data(Project::open(film.path()))?;
    let brief = data(limited(film.path(), "brief.md", 128 * 1024))?;
    if project.state.pending_draft.is_some() {
        let review = data(rw_core::draft::review(&project))?;
        let writer = review["writer"]["provider"]
            .as_str()
            .ok_or_else(|| problem("This draft has no recorded writer."))?
            .to_owned();
        let provider = data(opinion::other(&writer))?.to_owned();
        let revision = review["draft_revision"]
            .as_str()
            .ok_or_else(|| problem("This draft has no review revision."))?
            .to_owned();
        return Ok(Snapshot {
            film,
            writer,
            provider,
            revision,
            brief,
            script: review["draft"].clone(),
        });
    }
    let stage = project
        .state
        .stages
        .get("script")
        .filter(|s| matches!(s.status.as_str(), "done" | "awaiting_review"))
        .ok_or_else(|| problem("The writer has not finished this script."))?;
    let writer = stage.report["provider"]
        .as_str()
        .ok_or_else(|| problem("This script has no recorded writer."))?
        .to_owned();
    let provider = data(opinion::other(&writer))?.to_owned();
    let script = data(read_script(film.path()))?;
    data(opinion::snapshot_schema(&script))?;
    let revision = script::digest(&script);
    use sha2::{Digest, Sha256};
    let brief_hash = format!("{:x}", Sha256::digest(brief.as_bytes()));
    if stage.inputs != brief_hash {
        return Err(problem("The brief changed after the writer finished."));
    }
    if project.state.approved_script.as_deref() == Some(&revision) {
        return Err(problem("This script has already been approved."));
    }
    Ok(Snapshot {
        film,
        writer,
        provider,
        revision,
        brief,
        script,
    })
}

#[derive(Default)]
pub struct Control(Mutex<Phase>);
#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Running,
    Stopped,
    Finished,
}
impl Control {
    /// Success guarantees that no result can subsequently be published by this job.
    pub fn stop(&self) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        if *state != Phase::Running {
            return false;
        }
        *state = Phase::Stopped;
        true
    }
    fn check(&self) -> anyhow::Result<()> {
        ensure!(
            self.0.lock().is_ok_and(|s| *s == Phase::Running),
            "review stopped"
        );
        Ok(())
    }
}
fn stopped() -> StudioError {
    StudioError::new(
        "stopped",
        "Review stopped",
        "The second opinion stopped.",
        "You can still review the script.",
    )
}
fn missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

fn handoffs(film: &pin::HeldDir, create: bool) -> std::io::Result<pin::HeldDir> {
    if create {
        match fs::create_dir(film.path().join("handoffs")) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            other => other?,
        }
    }
    pin::child_dir(film, OsStr::new("handoffs"))
}
fn load(dir: &Path, rev: &str) -> anyhow::Result<Report> {
    ensure!(hash(rev), "invalid revision");
    let raw = limited(dir, &name(rev), 128 * 1024)?;
    let report: Report = serde_json::from_str(&raw)?;
    ensure!(
        report.revision == rev && opinion::other(&report.writer)? == report.provider,
        "inconsistent review identity"
    );
    report.reply().validate()?;
    Ok(report)
}
fn save(snapshot: &Snapshot, reply: Reply, control: &Control) -> Result<()> {
    let script = snapshot.script.get("script").unwrap_or(&snapshot.script);
    data(reply.validate_targets(script))?;
    let stage = handoffs(&snapshot.film, true)
        .map_err(|e| StudioError::io("Opening the review folder", &e))?;
    let report = Report {
        revision: snapshot.revision.clone(),
        writer: snapshot.writer.clone(),
        provider: snapshot.provider.clone(),
        verdict: reply.verdict,
        findings: reply.findings,
    };
    let mut file = tempfile::NamedTempFile::new_in(stage.path())
        .map_err(|e| StudioError::io("Preparing the review", &e))?;
    serde_json::to_writer_pretty(&mut file, &report)
        .map_err(|_| problem("The review could not be saved."))?;
    file.write_all(b"\n")
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| StudioError::io("Saving the review", &e))?;
    let mut phase = control
        .0
        .lock()
        .map_err(|_| problem("The review job is unavailable."))?;
    if *phase != Phase::Running {
        return Err(stopped());
    }
    match file.persist_noclobber(stage.path().join(name(&snapshot.revision))) {
        Ok(_) => (),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            // Keep indexes from a displayed review stable across a retry or concurrent job.
            let existing = data(load(stage.path(), &snapshot.revision))?;
            data(existing.reply().validate_targets(script))?;
        }
        Err(e) => return Err(StudioError::io("Publishing the saved review", &e.error)),
    }
    *phase = Phase::Finished;
    Ok(())
}

pub fn run(snapshot: &Snapshot, control: &Control) -> Result<()> {
    let outcome = run_once(snapshot, control);
    if let Ok(mut phase) = control.0.lock() {
        if *phase == Phase::Stopped {
            return Err(stopped());
        }
        *phase = Phase::Finished;
    }
    outcome
}

fn run_once(snapshot: &Snapshot, control: &Control) -> Result<()> {
    let _owner = opinion::lock(snapshot.film.path()).map_err(|_| {
        StudioError::new(
            "busy",
            "A second opinion is already running",
            "The film could not admit another review.",
            "Read the review after the current job finishes.",
        )
    })?;
    let seen = read(snapshot.film.path(), Some(&snapshot.revision))?;
    if let Some(existing) = seen.result {
        if seen.stale {
            return Err(problem("The selected script has changed."));
        }
        return data(
            existing
                .reply()
                .validate_targets(snapshot.script.get("script").unwrap_or(&snapshot.script)),
        );
    }
    // Admission and the background thread are separate. A user may approve the
    // script, edit the brief or switch writers before the thread gets to run.
    let current = prepare(snapshot.film.path(), true)?;
    if current.revision != snapshot.revision
        || current.writer != snapshot.writer
        || current.brief != snapshot.brief
    {
        return Err(problem("The selected script has changed."));
    }
    drop(current);
    let reply = opinion::review(&snapshot.writer, &snapshot.brief, &snapshot.script, || {
        control.check()
    });
    match reply {
        Ok(reply) => save(snapshot, reply, control),
        Err(_) if control.check().is_err() => Err(stopped()),
        Err(e)
            if e.downcast_ref::<rw_agents::session::NeedsSignIn>()
                .is_some() =>
        {
            let sign = e.downcast_ref::<rw_agents::session::NeedsSignIn>().unwrap();
            Err(StudioError::new(
                "needs_sign_in",
                &sign.provider,
                serde_json::to_value(sign.state)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                "Sign in or continue with your own script review.",
            ))
        }
        Err(_) => Err(problem(
            "The reviewer could not return valid findings. You can still review the script.",
        )),
    }
}

#[derive(Default)]
struct ReviewHistory {
    edits: Vec<Value>,
    // Imported scripts can retain core-generated IDs after all line edits are undone.
    // Each pair comes from the transaction that first published those IDs.
    normalized_bases: Vec<(String, String)>,
}

impl ReviewHistory {
    fn from_state(dir: &Path, state: &rw_core::project::State) -> anyhow::Result<Self> {
        let normalized_bases = state
            .history
            .iter()
            .rev()
            .filter_map(|e| {
                let before = e["before_hash"].as_str()?;
                let normalized = e["normalized_hash"].as_str()?;
                (e["command"] == "set_sentence_text"
                    && e["actor"] == "user"
                    && e["args"]["reviewed_revision"] == before)
                    .then(|| (before.to_owned(), normalized.to_owned()))
            })
            .collect();
        // Undo removes the original from this suffix. Redo restores its attribution.
        let mut active = rw_core::active_script_edits(dir, state)?.peekable();
        let revision = active
            .peek()
            .and_then(|e| e["args"]["reviewed_revision"].as_str())
            .filter(|rev| hash(rev))
            .map(str::to_owned);
        let edits = match revision {
            Some(rev) => active
                .take_while(|e| e["args"]["reviewed_revision"] == rev)
                .collect(),
            None => Vec::new(),
        };
        Ok(Self {
            normalized_bases,
            edits,
        })
    }

    fn matches_base(&self, revision: &str, digest: &str) -> bool {
        revision == digest
            || self
                .normalized_bases
                .iter()
                .any(|(raw, normalized)| raw == revision && normalized == digest)
    }

    fn current_report(&self, digest: &str) -> Option<&str> {
        self.normalized_bases
            .iter()
            .find(|(_, normalized)| normalized == digest)
            .map(|(raw, _)| raw.as_str())
            .or_else(|| self.edits.first()?["args"]["reviewed_revision"].as_str())
    }
}

fn narration_line<'a>(script: &'a mut Value, line: &opinion::Line) -> Option<&'a mut Value> {
    let scene = script
        .get_mut("scenes")?
        .as_array_mut()?
        .iter_mut()
        .find(|s| s["id"] == line.scene_id)?;
    let id = line.sentence_id.as_deref()?;
    let index = scene["sentence_ids"]
        .as_array()?
        .iter()
        .position(|v| v == id)?;
    scene.get_mut("narration")?.get_mut(index)
}

// Undo the report's attributed line edits on a private copy. Recovering the entire
// reviewed digest also checks everything outside the findings, including hand edits.
fn applied_findings(
    report: &Report,
    current: &Value,
    digest: &str,
    history: &ReviewHistory,
) -> Option<Vec<usize>> {
    if history.matches_base(&report.revision, digest) {
        return Some(Vec::new());
    }
    let mut prior = current.clone();
    let mut applied = Vec::new();
    for e in history.edits.iter().take(report.findings.len()) {
        let args = &e["args"];
        let index = usize::try_from(args["finding_index"].as_u64()?).ok()?;
        let f = report.findings.get(index)?;
        let inverse = &e["inverse"];
        if e["command"] != "set_sentence_text"
            || e["actor"] != "user"
            || *args != report.edit_args(index).ok()?
            || inverse["command"] != e["command"]
            || inverse["args"]["scene_id"] != args["scene_id"]
            || inverse["args"]["sentence_id"] != args["sentence_id"]
        {
            return None;
        }
        let line = narration_line(&mut prior, &f.line)?;
        if *line != args["text"] {
            return None;
        }
        *line = json!(inverse["args"]["text"].as_str()?);
        applied.push(index);
        let digest = script::digest(&prior);
        if history.matches_base(&report.revision, &digest) {
            return Some(applied);
        }
    }
    None
}

fn saved_review_history(dir: &Path) -> anyhow::Result<ReviewHistory> {
    // Readers can inspect the last committed cursor while the film writer holds the lock.
    let state = match rw_core::project::read(&dir.join("state.json")) {
        Ok(value) => serde_json::from_value(value)?,
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(missing) => {
            return Ok(ReviewHistory::default());
        }
        Err(e) => return Err(e),
    };
    ReviewHistory::from_state(dir, &state)
}

pub fn read(dir: &Path, revision: Option<&str>) -> Result<Reviewed> {
    if revision.is_some_and(|r| !hash(r)) {
        return Err(problem("Invalid review revision."));
    }
    let film = pin::plain_dir(dir).map_err(|e| StudioError::io("Opening the film", &e))?;
    let none = || Reviewed {
        result: None,
        stale: false,
    };
    let folder = match handoffs(&film, false) {
        Ok(d) => d,
        Err(e) if missing(&e) => return Ok(none()),
        Err(e) => return Err(StudioError::io("Opening the review folder", &e)),
    };
    if let Some(review) = data(rw_core::draft::inspect_review(film.path()))? {
        let current = review["draft_revision"]
            .as_str()
            .ok_or_else(|| problem("Missing draft revision."))?;
        let requested = revision.unwrap_or(current);
        return match load(folder.path(), requested) {
            Ok(report) => Ok(Reviewed {
                result: Some(report),
                stale: requested != current,
            }),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(missing) => Ok(none()),
            Err(_) => Err(problem("The saved draft review is unreadable.")),
        };
    }
    let current = match read_script(film.path()) {
        Ok(s) => Some(s),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(missing) => None,
        Err(_) => return Err(problem("The current script is unreadable.")),
    };
    let digest = current.as_ref().map(script::digest);
    if let Some(rev) = revision.or(digest.as_deref()) {
        match load(folder.path(), rev) {
            Ok(report) if digest.as_deref() == Some(rev) => {
                return Ok(Reviewed {
                    result: Some(report),
                    stale: false,
                });
            }
            Ok(report) => {
                let applies = match current.as_ref().zip(digest.as_deref()) {
                    Some((script, digest)) => applied_findings(
                        &report,
                        script,
                        digest,
                        &data(saved_review_history(film.path()))?,
                    )
                    .is_some(),
                    None => false,
                };
                return Ok(Reviewed {
                    result: Some(report),
                    stale: !applies,
                });
            }
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(missing) => (),
            Err(_) => return Err(problem("The saved review is unreadable.")),
        }
    }
    if revision.is_some() {
        return Ok(none());
    }
    if let Some((script, digest)) = current.as_ref().zip(digest.as_deref()) {
        let history = data(saved_review_history(film.path()))?;
        if let Some(rev) = history.current_report(digest) {
            match load(folder.path(), rev) {
                Ok(report) if applied_findings(&report, script, digest, &history).is_some() => {
                    return Ok(Reviewed {
                        result: Some(report),
                        stale: false,
                    });
                }
                Ok(_) => (),
                Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(missing) => (),
                Err(_) => return Err(problem("The saved review is unreadable.")),
            }
        }
    }
    // Inspect filenames and times only. Open one selected file via the checked handle.
    let mut latest = None;
    for e in
        fs::read_dir(folder.path()).map_err(|e| StudioError::io("Finding the saved review", &e))?
    {
        let e = e.map_err(|e| StudioError::io("Finding the saved review", &e))?;
        let filename = e.file_name();
        let Some(rev) = filename
            .to_str()
            .and_then(|n| n.strip_prefix("second-opinion-")?.strip_suffix(".json"))
            .filter(|r| hash(r))
        else {
            continue;
        };
        let time = fs::symlink_metadata(e.path())
            .and_then(|m| m.modified())
            .map_err(|e| StudioError::io("Finding the latest review", &e))?;
        let candidate = (time, rev.to_owned());
        if latest.as_ref().is_none_or(|old| &candidate > old) {
            latest = Some(candidate)
        }
    }
    let Some((_, rev)) = latest else {
        return Ok(none());
    };
    Ok(Reviewed {
        result: Some(data(load(folder.path(), &rev))?),
        stale: true,
    })
}

pub fn apply(dir: &Path, revision: &str, finding_index: usize) -> Result<script::ScriptReview> {
    if !hash(revision) {
        return Err(problem("Invalid review revision."));
    }
    let film = pin::plain_dir(dir).map_err(|e| StudioError::io("Opening the film", &e))?;
    let mut project = data(Project::open(film.path()))?;
    if project.state.pending_draft.is_some() {
        return Err(problem(
            "This composition is waiting for approval. Request a revised draft to incorporate this finding.",
        ));
    }
    let current = data(read_script(film.path()))?;
    let folder =
        handoffs(&film, false).map_err(|e| StudioError::io("Opening the review folder", &e))?;
    let report = data(load(folder.path(), revision))?;
    let digest = script::digest(&current);
    let applied = if digest == revision {
        Vec::new()
    } else {
        let history = data(ReviewHistory::from_state(film.path(), &project.state))?;
        applied_findings(&report, &current, &digest, &history).ok_or_else(|| {
            StudioError::new(
                "stale",
                "The script changed",
                "This suggestion belongs to an earlier script.",
                "Request a new second opinion.",
            )
        })?
    };
    data(report.reply().validate_targets(&current))?;
    let args = report.edit_args(finding_index)?;
    let finding = &report.findings[finding_index];
    if applied.iter().any(|i| {
        let earlier = &report.findings[*i].line;
        earlier.scene_id == finding.line.scene_id && earlier.sentence_id == finding.line.sentence_id
    }) {
        return Err(StudioError::new(
            "stale",
            "This line already changed",
            "You already applied a suggestion to this line.",
            "Undo that edit to choose another suggestion.",
        ));
    }
    // The same user command as script_set_line, executed under the very same project
    // lock that checked the revision. rw-core journals the args, actor, undo and receipt.
    let edit = data(project.edit("set_sentence_text", args))?;
    if !edit.changed {
        return Err(problem("The line already has the suggested text."));
    }
    drop(project);
    script::review_dir(film.path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn film(writer: &str) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("brief.md"), "Describe the lamp.").unwrap();
        let mut script = json!({"title":"Lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]});
        rw_core::project::assign_ids(&mut script).unwrap();
        rw_core::project::write(&dir.path().join("script.json"), &script).unwrap();
        let state = json!({"stages":{"script":{"status":"awaiting_review","inputs":script::file_sha256(&dir.path().join("brief.md")).unwrap(),
            "outputs":script::digest(&script),"report":{"provider":writer}}}});
        rw_core::project::write(&dir.path().join("state.json"), &state).unwrap();
        dir
    }
    fn reply(text: &str) -> Reply {
        serde_json::from_value(json!({"verdict":"revise","findings":[{"line":{"scene_id":"s01","sentence_id":"s01-n001"},
            "severity":"suggestion","issue":"Make the light specific.","suggested_text":text}]})).unwrap()
    }
    #[test]
    fn pending_composition_opinion_reviews_the_exact_draft_without_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("brief.md"), "Review this silent gallery.").unwrap();
        let mut project = Project::open(root).unwrap();
        let base = rw_core::draft::base_revision(&project).unwrap();
        let draft = json!({"script":{"version":2,"title":"Gallery","scenes":[{"id":"opening",
            "timing":{"kind":"silent","duration_ms":1600},"layers":[{"id":"ground","kind":"shape","shape":"rect","fill":"#112233"}]}]},
            "aspect_ratio":"9:16","style":null,"brand":null});
        let handoff = root.join("handoffs/draft-1.json");
        fs::create_dir(root.join("handoffs")).unwrap();
        rw_core::project::write(
            &handoff,
            &json!({"draft":draft,"base_revision":base,
            "brief_sha256":script::file_sha256(&root.join("brief.md")).unwrap()}),
        )
        .unwrap();
        let receipt = rw_core::draft::receive(
            &mut project,
            &json!({"provider":"codex","draft_file":"handoffs/draft-1.json",
            "draft_sha256":script::file_sha256(&handoff).unwrap()}),
        )
        .unwrap();
        drop(project);
        let snapshot = prepare(root, true).unwrap();
        assert_eq!(snapshot.script, draft);
        assert_eq!(snapshot.revision, receipt["draft_revision"]);
        let review: Reply = serde_json::from_value(
            json!({"verdict":"revise","findings":[{"line":{"scene_id":"opening"},
            "issue":"Put an image behind the opening text.","severity":"suggestion"}]}),
        )
        .unwrap();
        save(&snapshot, review, &Control::default()).unwrap();
        let result = read(root, None).unwrap();
        assert!(!result.stale);
        assert_eq!(result.result.unwrap().revision, snapshot.revision);
        assert!(apply(root, &snapshot.revision, 0).is_err());
        assert!(!root.join("script.json").exists());
        assert!(!root.join("film.json").exists());
        assert!(rw_core::draft::inspect_review(root).unwrap().is_some());
    }
    #[test]
    fn only_an_explicit_apply_changes_a_line_and_attributes_the_user_edit() {
        let d = film("claude");
        assert!(prepare(d.path(), false).is_err());
        assert!(!d.path().join("handoffs").exists());
        let s = prepare(d.path(), true).unwrap();
        assert_eq!(s.provider, "codex");
        assert!(read(d.path(), None).unwrap().result.is_none());
        let bytes = fs::read(d.path().join("script.json")).unwrap();
        let control = Control::default();
        save(&s, reply("The amber lamp shines."), &control).unwrap();
        assert!(!control.stop());
        assert_eq!(fs::read(d.path().join("script.json")).unwrap(), bytes);
        // A retry reuses the immutable record before starting a real provider.
        run(&s, &Control::default()).unwrap();
        let displayed = read(d.path(), None).unwrap();
        assert!(!displayed.stale);
        assert_eq!(displayed.result.unwrap().revision, s.revision);
        let view = apply(d.path(), &s.revision, 0).unwrap();
        assert_eq!(view.scenes[0].lines[0].text, "The amber lamp shines.");
        let state = script::read_json(&d.path().join("state.json")).unwrap();
        let entry = &state["history"][0];
        assert_eq!(entry["actor"], "user");
        assert_eq!(entry["args"]["suggested_by"], "codex");
        assert_eq!(entry["args"]["applied_by"], "you");
        assert_eq!(entry["args"]["reviewed_revision"], s.revision);
        assert!(!read(d.path(), None).unwrap().stale);
        assert!(!read(d.path(), Some(&s.revision)).unwrap().stale);
        assert_eq!(apply(d.path(), &s.revision, 0).unwrap_err().kind, "stale");
        assert_eq!(
            read_script(d.path()).unwrap()["scenes"][0]["narration"][0],
            "The amber lamp shines."
        );
        rw_core::edit(d.path(), "undo", json!({})).unwrap();
        assert_eq!(
            read_script(d.path()).unwrap()["scenes"][0]["narration"][0],
            "The lamp shines."
        );
    }
    #[test]
    fn independent_findings_share_a_review_and_undo_individually() {
        let d = film("claude");
        let path = d.path();
        let mut script = read_script(path).unwrap();
        script["scenes"][0]["narration"] = json!(["The lamp shines.", "The shade is blue."]);
        script["scenes"][0]["sentence_ids"] = json!(["s01-n001", "s01-n002"]);
        rw_core::project::write(&path.join("script.json"), &script).unwrap();
        let s = prepare(path, true).unwrap();
        let mut suggestions = reply("The amber lamp shines.");
        let mut other = reply("The shade is cobalt.").findings.remove(0);
        other.line.sentence_id = Some("s01-n002".into());
        suggestions.findings.push(other);
        suggestions
            .findings
            .push(reply("The lamp is glowing.").findings.remove(0));
        save(&s, suggestions, &Control::default()).unwrap();

        apply(path, &s.revision, 0).unwrap();
        let view = apply(path, &s.revision, 1)
            .expect("the first Apply leaves independent findings available");
        assert_eq!(view.scenes[0].lines[0].text, "The amber lamp shines.");
        assert_eq!(view.scenes[0].lines[1].text, "The shade is cobalt.");
        for revision in [None, Some(s.revision.as_str())] {
            let read = read(path, revision).unwrap();
            assert_eq!(read.result.unwrap().revision, s.revision);
            assert!(!read.stale);
        }
        assert!(apply(path, &s.revision, 0).is_err());
        assert!(apply(path, &s.revision, 2).is_err());
        assert_eq!(rw_core::history(path).unwrap().entries, 2);
        let undo = rw_core::edit(path, "undo", json!({})).unwrap();
        assert_eq!(undo.undone.unwrap()["args"]["finding_index"], 1);
        assert_eq!(
            read_script(path).unwrap()["scenes"][0]["narration"],
            json!(["The amber lamp shines.", "The shade is blue."])
        );
        assert!(!read(path, None).unwrap().stale);
        rw_core::edit(path, "redo", json!({})).unwrap();
        assert!(apply(path, &s.revision, 1).is_err());
        assert!(!read(path, None).unwrap().stale);
        rw_core::edit(path, "undo", json!({})).unwrap();
        rw_core::edit(path, "undo", json!({})).unwrap();
        assert_eq!(read_script(path).unwrap(), script);
        apply(path, &s.revision, 2).unwrap();

        rw_core::edit(
            path,
            "set_sentence_text",
            json!({"scene_id":"s01","sentence_id":"s01-n002","text":"A hand edit."}),
        )
        .unwrap();
        assert!(read(path, None).unwrap().stale);
        assert_eq!(apply(path, &s.revision, 1).unwrap_err().kind, "stale");
        rw_core::edit(path, "undo", json!({})).unwrap();
        assert!(!read(path, None).unwrap().stale);
        let mut outside = read_script(path).unwrap();
        outside["title"] = json!("A different film");
        rw_core::project::write(&path.join("script.json"), &outside).unwrap();
        assert!(read(path, None).unwrap().stale);
        assert_eq!(apply(path, &s.revision, 1).unwrap_err().kind, "stale");
        assert_eq!(read_script(path).unwrap(), outside);
    }

    #[test]
    fn selects_the_applicable_legacy_review_before_a_newer_unrelated_report() {
        let d = film("claude");
        let path = d.path();
        let s = prepare(path, true).unwrap();
        save(&s, reply("The amber lamp shines."), &Control::default()).unwrap();
        let folder = path.join("handoffs");
        fs::File::options()
            .write(true)
            .open(folder.join(name(&s.revision)))
            .unwrap()
            .set_modified(
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100000),
            )
            .unwrap();
        let mut script = read_script(path).unwrap();
        script["title"] = json!("Other");
        rw_core::project::write(&path.join("script.json"), &script).unwrap();
        let other = prepare(path, true).unwrap();
        save(&other, reply("The lamp is glowing."), &Control::default()).unwrap();
        rw_core::project::write(&path.join("script.json"), &s.script).unwrap();

        // A pre-multi-Apply film has the old immutable report and ordinary attributed line edit.
        let mut state = rw_core::project::read(&path.join("state.json")).unwrap();
        state["history"] = json!([{"command":"set_sentence_text","actor":"user",
            "args":{"scene_id":"s01","sentence_id":"s01-n001","text":"The amber lamp shines.",
                "suggested_by":"codex","applied_by":"you","reviewed_revision":s.revision,"finding_index":0},
            "inverse":{"command":"set_sentence_text","args":{"scene_id":"s01","sentence_id":"s01-n001","text":"The lamp shines."}}}]);
        rw_core::project::write(&path.join("state.json"), &state).unwrap();
        script = s.script.clone();
        script["scenes"][0]["narration"][0] = json!("The amber lamp shines.");
        rw_core::project::write(&path.join("script.json"), &script).unwrap();
        {
            let _writer = Project::open(path).unwrap();
            let read = read(path, None).unwrap();
            assert!(!read.stale);
            assert_eq!(read.result.unwrap().revision, s.revision);
        }
        assert!(read(path, Some(&other.revision)).unwrap().stale);
        let exact = prepare(path, true).unwrap();
        save(&exact, reply("The lantern glows."), &Control::default()).unwrap();
        assert_eq!(
            read(path, None).unwrap().result.unwrap().revision,
            exact.revision
        );

        rw_core::edit(path, "undo", json!({})).unwrap();
        rw_core::edit(
            path,
            "set_sentence_text",
            json!({"scene_id":"s01","sentence_id":"s01-n001","text":"The amber lamp shines."}),
        )
        .unwrap();
        assert!(read(path, Some(&s.revision)).unwrap().stale);
        assert!(apply(path, &s.revision, 0).is_err());
    }

    #[test]
    fn first_apply_can_publish_missing_element_ids_on_an_imported_film() {
        let d = film("claude");
        let path = d.path();
        let mut script = read_script(path).unwrap();
        script["scenes"][0]
            .as_object_mut()
            .unwrap()
            .remove("element_ids");
        script["scenes"][0]["narration"] = json!(["The lamp shines.", "The shade is blue."]);
        script["scenes"][0]["sentence_ids"] = json!(["s01-n001", "s01-n002"]);
        rw_core::project::write(&path.join("script.json"), &script).unwrap();
        let s = prepare(path, true).unwrap();
        let mut suggestions = reply("The amber lamp shines.");
        let mut other = reply("The shade is cobalt.").findings.remove(0);
        other.line.sentence_id = Some("s01-n002".into());
        suggestions.findings.push(other);
        save(&s, suggestions, &Control::default()).unwrap();
        apply(path, &s.revision, 0).unwrap();
        assert!(!read(path, None).unwrap().stale);
        apply(path, &s.revision, 1).unwrap();
        assert!(!read(path, None).unwrap().stale);
        rw_core::edit(path, "undo", json!({})).unwrap();
        rw_core::edit(path, "undo", json!({})).unwrap();
        assert!(
            !read(path, None).unwrap().stale,
            "Undo kept only the generated element IDs"
        );
        let clean = read_script(path).unwrap();
        let mut unrelated = clean.clone();
        unrelated["title"] = json!("Changed outside review");
        rw_core::project::write(&path.join("script.json"), &unrelated).unwrap();
        assert!(read(path, None).unwrap().stale);
        assert!(read(path, Some(&s.revision)).unwrap().stale);
        assert_eq!(apply(path, &s.revision, 1).unwrap_err().kind, "stale");
        assert_eq!(read_script(path).unwrap(), unrelated);
        rw_core::project::write(&path.join("script.json"), &clean).unwrap();
        apply(path, &s.revision, 1).unwrap();
        apply(path, &s.revision, 0).unwrap();
    }

    #[test]
    fn stopped_or_invalid_reviews_cannot_publish_or_replace_an_existing_finding() {
        let d = film("codex");
        let s = prepare(d.path(), true).unwrap();
        assert_eq!(s.provider, "claude");
        let stopped = Control::default();
        assert!(stopped.stop());
        assert_eq!(
            save(&s, reply("The amber lamp shines."), &stopped)
                .unwrap_err()
                .kind,
            "stopped"
        );
        let mut invalid = reply("The amber lamp shines.");
        invalid.findings[0].line.sentence_id = Some("unknown".into());
        assert!(save(&s, invalid, &Control::default()).is_err());
        assert!(read(d.path(), None).unwrap().result.is_none());
        save(&s, reply("The first lamp shines."), &Control::default()).unwrap();
        save(&s, reply("Another lamp shines."), &Control::default()).unwrap();
        assert_eq!(
            read(d.path(), None).unwrap().result.unwrap().findings[0]
                .suggested_text
                .as_deref(),
            Some("The first lamp shines.")
        );
        assert!(apply(d.path(), &s.revision, 1).is_err());
        assert!(read(d.path(), Some("../state")).is_err());
        let _held = opinion::lock(d.path()).unwrap();
        assert_eq!(run(&s, &Control::default()).unwrap_err().kind, "busy");
    }
    #[test]
    fn refuses_a_new_turn_after_script_or_brief_changes_and_after_approval() {
        let d = film("claude");
        let s = prepare(d.path(), true).unwrap();
        rw_core::edit(
            d.path(),
            "set_sentence_text",
            json!({"scene_id":"s01","sentence_id":"s01-n001","text":"The blue lamp shines."}),
        )
        .unwrap();
        // Stale snapshot refusal precedes any provider discovery.
        assert!(run(&s, &Control::default()).is_err());
        assert!(read(d.path(), None).unwrap().result.is_none());
        let d = film("codex");
        fs::write(d.path().join("brief.md"), "Updated brief.").unwrap();
        assert!(prepare(d.path(), true).is_err());
        let d = film("codex");
        let snapshot = prepare(d.path(), true).unwrap();
        let rev = &snapshot.revision;
        let mut state = script::read_json(&d.path().join("state.json")).unwrap();
        state["approved_script"] = json!(rev);
        rw_core::project::write(&d.path().join("state.json"), &state).unwrap();
        assert!(prepare(d.path(), true).is_err());
        let error = run(&snapshot, &Control::default()).unwrap_err();
        assert!(error.detail.contains("approved"));
    }
}
