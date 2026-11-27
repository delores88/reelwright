//! Edit commands use the film engine's durable history and review gate.
use crate::{
    Result, StudioError, library,
    make::{self, ReviewStage},
    script,
    tools::Tools,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
};

fn run(rw: &Path, film: &Path, command: &str, args: &Value) -> Result<Value> {
    run_as(rw, film, command, args, None)
}
/// One `rw edit`; a refusal of a storyboard, voice, music or cut approval names that step.
fn run_as(rw: &Path, film: &Path, command: &str, args: &Value, stage: Option<ReviewStage>) -> Result<Value> {
    let mut call = Command::new(rw);
    call.arg("edit")
        .arg(command)
        .arg("--project")
        .arg(film)
        .arg("--args")
        .arg(args.to_string());
    make::hide(&mut call);
    let out = call
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            StudioError::new(
                "engine",
                "The film engine could not start",
                format!("Starting {} failed: {e}.", library::display(rw)),
                "Reinstall Reelwright, or check engine.json.",
            )
        })?;
    let last = String::from_utf8_lossy(&out.stdout)
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<Value>(l).ok())
        .unwrap_or(Value::Null);
    if out.status.success() && last["ok"] == true {
        return Ok(last);
    }
    let message = last["message"].as_str().unwrap_or("rw edit gave no answer");
    Err(match stage {
        Some(stage) => stage_error(stage, message),
        None => edit_error(message),
    })
}
/// Send one edit to the installed film engine.
pub fn rw_edit(rw: &Path, film: &Path, command: &str, args: &Value) -> Result<()> {
    run(rw, film, command, args).map(|_| ())
}
fn edit_error(message: &str) -> StudioError {
    let m = message.to_ascii_lowercase();
    if m.contains("another film operation is using this project") {
        return StudioError::new(
            "busy",
            "The film is being made right now",
            "Edits wait until the engine has finished with this film's folder.",
            "Stop the job in the Jobs dock, or wait for it to finish, then try again.",
        );
    }
    if m.contains("sentence ids missing") {
        return StudioError::new(
            "script",
            "This script has not been checked yet",
            "Lines get their ids the first time the film is made.",
            "Make the film once (it stops for review before voicing), then edit the line.",
        );
    }
    // rw-core's approve_stage compares the reviewed revision with script.json under the film lock.
    if m.contains("changed after review") || m.contains("requires reviewed_script_sha256") {
        return StudioError::new(
            "script",
            "The script changed after you reviewed it",
            "It was edited after this review was shown, so approving it would voice lines you have not seen.",
            "Read the script again as it is now, then approve it.",
        );
    }
    if m.contains("not awaiting review") {
        return StudioError::new(
            "script",
            "The script is not waiting for review",
            "It changed after it stopped for review, or it was already approved.",
            "Make the film again; it stops for review on the current script.",
        );
    }
    if m.contains("a film needs at least one scene") {
        return StudioError::new("script", "A film needs at least one scene", "Removing this scene would leave the film empty.", "Add another scene first, or change this one in Script review.");
    }
    if m.contains("unknown scene id") || m.contains("unknown scene_id") || m.contains("before_scene_id must identify") {
        return StudioError::new("script", "That scene is not in the script any more", "The script changed since the Scenes list was read.", "The list is read again now; try once more.");
    }
    if m.contains("choose a different target scene") {
        return StudioError::new("refused", "The scene is already there", "A scene cannot move before itself.", "Move it to another place.");
    }
    if m.contains("spell out numbers") || m.contains("requires narration") {
        return StudioError::new(
            "script",
            "Write the line as one whole sentence",
            "A narration line is one sentence that ends with a full stop, question mark or exclamation mark, with numbers written as words.",
            "Change the line and try again, for example: Count first, then order.",
        );
    }
    if m.contains("duplicate scene id") {
        return StudioError::new("script", "That scene id is taken", "Another scene already uses it.", "Try again; Reelwright picks a new id.");
    }
    if m.contains("make the narration before choosing a take") || m.contains("no reviewed take") || m.contains("spoken sentence changed") {
        return StudioError::new("voice", "This line's narration is not current", "The line changed, or it has not been voiced since, so its takes are not the ones the film uses.", "Make the film again to voice it, then pick a take.");
    }
    if m.contains("written sentence revision changed") {
        return StudioError::new("voice", "The line changed after its takes were shown", "Its words were edited after Voice review read them.", "Voice review is read again now; pick the take once more.");
    }
    if m.contains("not stored for the current voice") || m.contains("reviewed take does not match") || m.contains("different narrator") || m.contains("take audio") {
        return StudioError::new("voice", "That take is not one this film can use", "It was recorded with other narrator settings, or its file changed or is missing.", "Pick another take, or make the film again for new takes.");
    }
    make::engine_error("edit", message)
}

/// A refused approval of the storyboard, voice, music or cut, naming that step.
fn stage_error(stage: ReviewStage, message: &str) -> StudioError {
    let m = message.to_ascii_lowercase();
    let what = stage.words();
    let upper = format!("{}{}", what[..1].to_uppercase(), &what[1..]);
    if m.contains("another film operation is using this project") {
        return edit_error(message);
    }
    if m.contains("changed after review") {
        return StudioError::new(
            "review",
            format!("{upper} changed after you reviewed it"),
            format!("The film's files for {what} are not the ones this review showed, so approving would pass something you have not seen."),
            "The review is read again now; look at it once more, then approve.",
        );
    }
    if m.contains("has not been presented") || m.contains("run make with this review set to stop or notify") {
        return StudioError::new("review", format!("{upper} has not stopped for review"), format!("The film was not made with {what} set to stop or tell you, so there is nothing to approve."), "Set it in Film > Review settings, then make the film.");
    }
    if m.contains("take selection or pronunciation dictionary changed") {
        return StudioError::new("review", "A take or pronunciation changed since this review", "A different take or dictionary is chosen, so the narration on review is not what the film will use.", "Make the film again to hear it, then review the voice.");
    }
    if m.contains("make the film again") || m.contains("must finish before this review") {
        return StudioError::new("review", format!("{upper} is out of date"), format!("The film changed since {what} was made, so this review no longer matches it."), "Make the film again; it stops here with the new version.");
    }
    if m.contains("requires a user") {
        return StudioError::new("refused", "Only you can approve this", "Approvals come from your click, never from a session.", "Click Approve in the review.");
    }
    make::engine_error("edit", message)
}
pub fn set_line(rw: &Path, film: &Path, scene: &str, sentence: &str, text: &str) -> Result<()> {
    let text = script::check_line(text)?;
    rw_edit(
        rw,
        film,
        "set_sentence_text",
        &json!({"scene_id":scene,"sentence_id":sentence,"text":text}),
    )
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Approved {
    Approved,
    /// Older receipts can include this value when a separate review make was required.
    Refreshed,
    Already,
}
/// Approve the script the user saw. `reviewed_script_sha256` is the revision
/// that came with the review on screen ([`script::ScriptReview`]), kept as it
/// was; rw-core's `approve_stage` compares it with script.json under the film
/// lock and refuses a script that changed after it was shown. This is the
/// only approval: there is no approval by stage alone.
pub fn approve_reviewed(
    tools: &Tools,
    film: &Path,
    reviewed_script_sha256: &str,
) -> Result<Approved> {
    let g = script::gate(film);
    match g.state {
        "none" => {
            return Err(StudioError::new(
                "script",
                "There is no script yet",
                "The writer has not finished a script for this film.",
                "Make the film; it stops here when the script is ready.",
            ));
        }
        _ => {}
    }
    if g.brief_changed {
        return Err(StudioError::new(
            "script",
            "The brief changed after this script was written",
            "Approving it would voice a script that no longer matches the brief.",
            "Make the film again for a new script, or put the brief back the way it was.",
        ));
    }
    let report = run(
        &tools.rw,
        film,
        "approve_stage",
        &json!({"stage":"script", "reviewed_script_sha256":reviewed_script_sha256}),
    )?;
    Ok(if report["changed"] == false {
        Approved::Already
    } else {
        Approved::Approved
    })
}
/// Approve a pending v2 first draft exactly as the review showed it
/// (crate::draft): `draft_revision` is the engine's, passed on unchanged.
/// rw-core rechecks it under the film lock, then publishes script.json, the
/// shape and the design as one film edit; a stale draft is refused.
pub fn approve_draft(rw: &Path, film: &Path, draft_revision: &str) -> Result<Approved> {
    let report = run(rw, film, "approve_stage", &crate::draft::approval_args(draft_revision)?)?;
    Ok(if report["changed"] == false { Approved::Already } else { Approved::Approved })
}
/// Archive exactly the pending legacy review shown on the recovery card. The state write
/// preserves its handoff and any amendment and runs entirely under the normal film lock.
pub fn archive_legacy_review(film: &Path, revision: &str) -> Result<()> {
    if revision.len() != 64 || !revision.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(StudioError::refused("That is not a saved draft revision."));
    }
    let mut p = rw_core::project::Project::open(film).map_err(|e| edit_error(&e.to_string()))?;
    if p.state.pending_draft.as_ref().and_then(|v| v["draft_revision"].as_str()) != Some(revision) {
        return Err(StudioError::new("stale_review", "The older draft changed",
            "The saved review has changed since this card appeared.", "Check the current review."));
    }
    rw_core::draft::archive_legacy(&mut p, revision).map_err(|e| StudioError::new(
        "review", "The older review could not be archived", e.to_string(), "Check the current review."))
}

/// Approve the storyboard, voice, music or cut exactly as the engine presented
/// it: `revision` is the one the film engine reported with that review (from
/// `rw film make`'s stop or notice, or `rw film review`), passed on unchanged.
/// rw-core compares it with the film's files under the film lock and refuses a
/// stale one. The interface then makes the film again to go on.
pub fn approve_stage(rw: &Path, film: &Path, stage: ReviewStage, revision: &str) -> Result<Approved> {
    if revision.len() != 64 || !revision.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(StudioError::refused("That is not a revision the film engine reported."));
    }
    let report = run_as(rw, film, "approve_stage", &json!({"stage": stage.id(), "reviewed_revision": revision}), Some(stage))?;
    Ok(if report["changed"] == false { Approved::Already } else { Approved::Approved })
}

/// A scene the Scenes dock adds: a statement with the user's one narration
/// line (also on screen, its last words highlighted), with the first scene id
/// (`s01`, `s02`, ...) the script does not use. rw-core checks it like any
/// written scene; the film voices and renders it at the next make.
pub fn new_scene(script: &Value, line: &str) -> Result<Value> {
    let line = script::check_line(line)?;
    let taken: Vec<String> = script["scenes"].as_array().into_iter().flatten().filter_map(|s| s["id"].as_str()).map(str::to_ascii_lowercase).collect();
    let id = (1..1000).map(|n| format!("s{n:02}")).find(|id| !taken.contains(id)).ok_or_else(|| StudioError::refused("The film has too many scenes to add another."))?;
    // The statement's text holds at most 110 characters: a longer line is cut at a word.
    let mut text = line.clone();
    if text.chars().count() > 110 {
        let mut cut = String::new();
        for w in line.split_whitespace() {
            if cut.chars().count() + w.chars().count() + 1 > 106 {
                break;
            }
            if !cut.is_empty() {
                cut.push(' ');
            }
            cut.push_str(w);
        }
        text = format!("{cut}...");
    }
    let words: Vec<&str> = text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).collect();
    let highlight = words[words.len().saturating_sub(2)..].join(" ").trim_end_matches(|c: char| !c.is_alphanumeric()).to_owned();
    Ok(json!({"id": id, "template": "statement", "params": {"text": text, "highlight": highlight}, "narration": [line]}))
}

/// Add a scene before `before` (or at the end) through rw-core's `add_scene`. Returns its id.
pub fn add_scene(rw: &Path, film: &Path, before: Option<&str>, line: &str) -> Result<String> {
    if let Some(b) = before {
        crate::review::check_scene(b)?;
    }
    let script = script::read_json(&film.join("script.json"))
        .ok_or_else(|| StudioError::new("script", "There is no script yet", "The writer has not finished a script for this film.", "Make the film; scenes can be added once the script is written."))?;
    let scene = new_scene(&script, line)?;
    let id = scene["id"].as_str().unwrap_or_default().to_owned();
    rw_edit(rw, film, "add_scene", &json!({"scene": scene, "before_scene_id": before}))?;
    Ok(id)
}

/// Move a scene before `before` (or to the end) through rw-core's `move_scene`. It keeps its id.
pub fn move_scene(rw: &Path, film: &Path, scene: &str, before: Option<&str>) -> Result<()> {
    crate::review::check_scene(scene)?;
    if let Some(b) = before {
        crate::review::check_scene(b)?;
    }
    rw_edit(rw, film, "move_scene", &json!({"scene_id": scene, "before_scene_id": before}))
}

/// Remove a scene through rw-core's `remove_scene`; Undo puts it back where it was.
pub fn remove_scene(rw: &Path, film: &Path, scene: &str) -> Result<()> {
    crate::review::check_scene(scene)?;
    rw_edit(rw, film, "remove_scene", &json!({"scene_id": scene}))
}

/// Use another stored take for one line (rw-core `take_pick`): the scene and
/// sentence ids, the written line's revision as Voice review showed it
/// (`AudioLine::written_sha256`) and the take's seed. rw-core checks that the
/// take belongs to this sentence and narrator; the film uses it at the next make.
pub fn take_pick(rw: &Path, film: &Path, scene: &str, sentence: &str, written_sha256: &str, seed: u64) -> Result<()> {
    crate::review::check_scene(scene)?;
    let plain = !sentence.is_empty() && sentence.len() <= 128 && sentence.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c));
    if !plain || written_sha256.len() != 64 || !written_sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(StudioError::refused("That is not one of the film's lines."));
    }
    rw_edit(rw, film, "take_pick", &json!({"scene_id": scene, "sentence_id": sentence, "written_sha256": written_sha256, "seed": seed}))
}

/// Choose which brand kit dictionary this film uses (rw-core
/// `select_pronunciation_dictionary`), or none (`None`). Only the project's or
/// the shared brand kit's existing file can be chosen, never another path. The
/// film uses it at the next make; the engine keeps the choice in the history,
/// so Undo takes it back.
pub fn select_dictionary(rw: &Path, film: &Path, root: &Path, choice: Option<&str>) -> Result<()> {
    let path = match choice {
        None => Value::Null,
        Some(wanted) => {
            let found = crate::review::dictionary_choices(root, film)
                .into_iter()
                .map(|(_, p)| p)
                .find(|p| crate::review::same_file(&library::display(p), wanted) && p.is_file());
            let Some(found) = found else {
                return Err(StudioError::new("refused", "That is not one of the brand kit dictionaries", "Only this project's brand kit dictionary or the shared one can be used, and only once a pronunciation has been saved in it.", "Save a pronunciation first, then choose the dictionary."));
            };
            json!(library::display(&found))
        }
    };
    rw_edit(rw, film, "select_pronunciation_dictionary", &json!({"path": path}))
}

/// What the film engine presented for a storyboard, voice, music or cut review
/// (`rw film review DIR --stage STAGE`): its stage, revision and content exactly
/// as reported, and whether that revision is already approved.
#[derive(Debug, Clone, Serialize)]
pub struct Presented {
    pub stage: ReviewStage,
    pub revision: String,
    pub approved: bool,
    pub content: Value,
}

/// Reopen the latest stop or notice for a step (`rw film review`). Nothing is
/// recomputed here: the revision and content are the engine's.
pub fn presented(rw: &Path, film: &Path, stage: ReviewStage) -> Result<Presented> {
    let mut call = Command::new(rw);
    call.arg("film").arg("review").arg(film).arg("--stage").arg(stage.id());
    make::hide(&mut call);
    let out = call.stdout(Stdio::piped()).stderr(Stdio::null()).output().map_err(|e| {
        StudioError::new("engine", "The film engine could not start", format!("Starting {} failed: {e}.", library::display(rw)), "Reinstall Reelwright, or check engine.json.")
    })?;
    let last = String::from_utf8_lossy(&out.stdout).lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()).unwrap_or(Value::Null);
    presented_from(stage, out.status.success(), &last)
}

fn presented_from(stage: ReviewStage, success: bool, row: &Value) -> Result<Presented> {
    if success && row["ok"] == true && row["stage"] == stage.id() {
        if let Some(revision) = row["revision"].as_str() {
            return Ok(Presented { stage, revision: revision.to_owned(), approved: row["approved"] == true, content: row["content"].clone() });
        }
    }
    Err(stage_error(stage, row["message"].as_str().unwrap_or("rw film review gave no answer")))
}

#[derive(Debug, Clone, Serialize)]
pub struct UndoState {
    pub undo: Option<String>,
    pub redo: Option<String>,
}
fn describe(entry: &Value) -> String {
    match entry["command"].as_str() {
        Some("set_sentence_text") => format!(
            "change to line {}",
            entry
                .pointer("/args/sentence_id")
                .and_then(Value::as_str)
                .unwrap_or("a line")
        ),
        Some("set_scene_params") => format!(
            "change to scene {}",
            entry
                .pointer("/args/scene_id")
                .and_then(Value::as_str)
                .unwrap_or("")
        ),
        Some("approve_stage") => format!("{} approval", stage_name(entry)),
        Some("unapprove_stage") => format!("{} review", stage_name(entry)),
        Some("add_scene") => format!("new scene {}", arg(entry, "/args/scene/id")),
        Some("remove_scene") => format!("removal of scene {}", arg(entry, "/args/scene_id")),
        Some("move_scene") => format!("move of scene {}", arg(entry, "/args/scene_id")),
        Some("take_pick") => format!("take for line {}", arg(entry, "/args/sentence_id")),
        Some("select_pronunciation_dictionary") => "pronunciation dictionary choice".into(),
        Some(name) => name.to_owned(),
        None => "edit".into(),
    }
}
/// Which step an approval entry is for. Entries made before the stage argument are script approvals.
fn stage_name(entry: &Value) -> &str {
    match entry.pointer("/args/stage").and_then(Value::as_str) {
        Some(s @ ("storyboard" | "voice" | "music" | "cut")) => s,
        _ => "script",
    }
}
fn arg<'a>(entry: &'a Value, pointer: &str) -> &'a str {
    entry.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}
/// Who made a history entry: you, or the Director (S10 records `actor` and the
/// session's provider in `origin`). Undo and Redo say it with every step.
fn who(entry: &Value) -> &'static str {
    match entry["actor"].as_str() {
        Some("director") => {}
        // Ambiguous or damaged older history: never claim the user made it.
        Some("unknown") => return "(author not recorded)",
        // A second opinion's line the user applied (rw_studio::opinion::apply): the user's edit, with the reviewer named.
        _ => {
            return match entry.pointer("/args/suggested_by").and_then(Value::as_str) {
                Some("claude") => "suggested by Claude, applied by you",
                Some("codex") => "suggested by Codex, applied by you",
                _ => "by you",
            };
        }
    }
    match entry.pointer("/origin/provider").and_then(Value::as_str) {
        Some("claude") => "by the Director (Claude)",
        Some("codex") => "by the Director (Codex)",
        _ => "by the Director",
    }
}
pub fn undo_state(film: &Path) -> UndoState {
    let state = rw_core::history(film).unwrap_or_default();
    UndoState {
        undo: state.undo.map(|e| format!("Undo {} · {}", describe(&e), who(&e))),
        redo: state.redo.map(|e| format!("Redo {} · {}", describe(&e), who(&e))),
    }
}
/// Undo or Redo, said as the edit it takes back or puts again and who made it.
/// The words come from the row the engine returns for this very call
/// (`undone` / `redone`, the committed journal row the step acted on, even for
/// a replay after other edits). The journal records the step itself as the
/// inverse command, which would read backwards, so `entry` is not used, and
/// the history is not read beforehand: another edit could land in between.
fn step(rw: &Path, film: &Path, cmd: &str) -> Result<Option<String>> {
    let report = run(rw, film, cmd, &json!({}))?;
    Ok(said_from(cmd, &report))
}
/// What a step's report says it did; None when nothing was on the stack (no
/// source row in the report).
fn said_from(cmd: &str, report: &Value) -> Option<String> {
    let source = &report[if cmd == "undo" { "undone" } else { "redone" }];
    source.is_object().then(|| said(cmd, source))
}
fn said(cmd: &str, entry: &Value) -> String {
    format!("{} the {} · {}", if cmd == "undo" { "Undid" } else { "Redid" }, describe(entry), who(entry))
}
/// Reopen an approved script for review (rw-core `unapprove_stage`), through the journal.
pub fn unapprove(rw: &Path, film: &Path) -> Result<bool> {
    let report = run(rw, film, "unapprove_stage", &json!({"stage": "script"}))?;
    Ok(report["changed"] != false)
}
pub fn undo(rw: &Path, film: &Path) -> Result<Option<String>> {
    step(rw, film, "undo")
}
pub fn redo(rw: &Path, film: &Path) -> Result<Option<String>> {
    step(rw, film, "redo")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Undo and Redo name the step an approval was for; only script approvals say "script".
    /// Only a brand kit dictionary that exists can be chosen; nothing reaches the engine otherwise.
    #[test]
    fn only_a_brand_kit_dictionary_can_be_chosen() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rw-dict-{}-{nanos}", std::process::id()));
        let film = root.join("Retail").join("Film");
        std::fs::create_dir_all(&film).unwrap();
        let rw = std::path::Path::new(r"Z:\no\such\rw.exe");
        let own = crate::review::dictionary_path(&root, &film);
        // Not saved yet, another folder's file, a traversal: refused before the engine is started.
        for wanted in [library::display(&own), r"C:\Windows\win.ini".to_owned(), format!(r"{}\..\x.json", library::display(&own))] {
            let e = select_dictionary(rw, &film, &root, Some(&wanted)).unwrap_err();
            assert_eq!(e.title, "That is not one of the brand kit dictionaries", "{wanted}");
        }
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "{}").unwrap();
        // Now allowed: the engine is reached (and here, not found).
        let e = select_dictionary(rw, &film, &root, Some(&library::display(&own))).unwrap_err();
        assert_eq!(e.title, "The film engine could not start");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_names_each_step_and_scene_edit() {
        let say = |e: Value| describe(&e);
        assert_eq!(say(json!({"command":"approve_stage","args":{"stage":"script","reviewed_script_sha256":"a"}})), "script approval");
        assert_eq!(say(json!({"command":"approve_stage","args":{}})), "script approval", "older entries had no stage");
        for stage in ["storyboard", "voice", "music", "cut"] {
            assert_eq!(say(json!({"command":"approve_stage","args":{"stage":stage,"reviewed_revision":"r"}})), format!("{stage} approval"));
            assert_eq!(say(json!({"command":"unapprove_stage","args":{"stage":stage,"reviewed_revision":"r"}})), format!("{stage} review"));
        }
        assert_eq!(say(json!({"command":"add_scene","args":{"scene":{"id":"s07"},"before_scene_id":null}})), "new scene s07");
        assert_eq!(say(json!({"command":"move_scene","args":{"scene_id":"s03","before_scene_id":"s01"}})), "move of scene s03");
        assert_eq!(say(json!({"command":"remove_scene","args":{"scene_id":"s02"}})), "removal of scene s02");
        assert_eq!(say(json!({"command":"take_pick","args":{"scene_id":"s01","sentence_id":"s01-n002","seed":107}})), "take for line s01-n002");
        // Who made each edit (S10: the Director's entries carry actor and origin).
        let director = json!({"command":"remove_scene","args":{"scene_id":"s04"},"actor":"director","origin":{"provider":"codex","session_id":"x","turn_id":"t"}});
        assert_eq!(said("undo", &director), "Undid the removal of scene s04 · by the Director (Codex)");
        let mine = json!({"command":"add_scene","args":{"scene":{"id":"s26"}},"actor":"user"});
        assert_eq!(said("redo", &mine), "Redid the new scene s26 · by you");
        assert_eq!(who(&json!({"command":"undo","actor":"director","origin":{}})), "by the Director");
        let applied = json!({"command":"set_sentence_text","args":{"scene_id":"s01","sentence_id":"s01-n001","suggested_by":"codex","applied_by":"you"},"actor":"user"});
        assert_eq!(said("undo", &applied), "Undid the change to line s01-n001 · suggested by Codex, applied by you");
        // The words come from the row the call returned, not from `entry` (the inverse) or a pre-read.
        let report = json!({"changed":true,"entry":{"command":"remove_scene","history_action":"undo","source_entry":3},"undone":director});
        assert_eq!(said_from("undo", &report).as_deref(), Some("Undid the removal of scene s04 · by the Director (Codex)"));
        let redo = json!({"changed":true,"entry":{"command":"remove_scene"},"redone":mine});
        assert_eq!(said_from("redo", &redo).as_deref(), Some("Redid the new scene s26 · by you"));
        assert_eq!(said_from("undo", &redo), None, "a redo report says nothing about an undo");
        assert_eq!(said_from("undo", &json!({"changed":false})), None, "an empty stack has no source");
        // A storyboard refusal names the storyboard, not the script.
        let e = stage_error(ReviewStage::Storyboard, "artifacts changed after review; reopen the review");
        assert_eq!(e.title, "The storyboard changed after you reviewed it");
        assert_eq!(stage_error(ReviewStage::Cut, "run make with this review set to stop or notify first").title, "The cut has not stopped for review");
        assert_eq!(stage_error(ReviewStage::Voice, "take selection or pronunciation dictionary changed; make the film again before reviewing").title, "A take or pronunciation changed since this review");
    }

    /// The engine's own report of a presented review is kept as it came.
    #[test]
    fn a_presented_review_is_the_engines_own() {
        let rev = "7".repeat(64);
        let content = json!({"mix":"narration_only","music_tracks":[],"narration":{"scenes":[]}});
        let row = json!({"ok":true,"stage":"music","revision":rev,"approved":false,"content":content});
        let p = presented_from(ReviewStage::Music, true, &row).unwrap();
        assert_eq!((p.revision.as_str(), p.approved, &p.content), (rev.as_str(), false, &content));
        assert!(presented_from(ReviewStage::Voice, true, &row).is_err(), "another step's review is not this one");
        let refused = json!({"ok":false,"code":"film_error","message":"review artifacts changed; make the film again"});
        assert_eq!(presented_from(ReviewStage::Music, false, &refused).unwrap_err().title, "The music is out of date");
    }

    /// A new scene is a valid statement scene with the first free id.
    #[test]
    fn a_new_scene_gets_a_free_id_and_a_valid_statement() {
        let script = json!({"title":"T","scenes":[{"id":"s01"},{"id":"S02"},{"id":"s04"}]});
        let scene = new_scene(&script, "  Count first,   then order. ").unwrap();
        assert_eq!(scene["id"], "s03");
        assert_eq!(scene["narration"], json!(["Count first, then order."]));
        assert_eq!(scene["params"], json!({"text":"Count first, then order.","highlight":"then order"}));
        let long = "Every branch counts the hooks before it opens, and every empty hook is a part that sold yesterday and must come back today.";
        let s = new_scene(&script, long).unwrap();
        let text = s["params"]["text"].as_str().unwrap();
        assert!(text.chars().count() <= 110 && text.ends_with("...") && long.starts_with(text.trim_end_matches("...")), "{text}");
        assert!(text.contains(s["params"]["highlight"].as_str().unwrap()));
        assert!(new_scene(&script, "   ").is_err());
    }

    #[test]
    fn a_stale_or_missing_revision_gets_its_own_card() {
        for message in ["script changed after review; reopen the script before approving", "approval requires reviewed_script_sha256 from the displayed script"] {
            let e = edit_error(message);
            assert_eq!((e.kind, e.title.as_str()), ("script", "The script changed after you reviewed it"), "{message}");
        }
    }

    /// Finding 4, natively (opt-in: RW_TEST_RW_EXE names rw.exe; the run in
    /// spikes/ui-fixes used the integrated set film-protocol-1-e671ae572f9dbb2b).
    /// A scratch film stopped at script review: a missing revision and a stale
    /// one are refused, a second editor's change after the review was shown is
    /// refused, and the revision the review shows now is approved.
    #[test]
    fn rw_core_approves_only_the_revision_that_was_shown() {
        let Some(rw) = std::env::var_os("RW_TEST_RW_EXE").map(PathBuf::from) else {
            println!("skipped: RW_TEST_RW_EXE is not set");
            return;
        };
        let film = std::env::temp_dir().join(format!("rw-approve-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())).join("Film");
        std::fs::create_dir_all(&film).unwrap();
        std::fs::write(film.join("brief.md"), "A one-scene film about the morning count.\n").unwrap();
        let script = json!({"title": "Morning Count", "scenes": [{"id": "s01", "template": "statement", "params": {"text": "Count first, then order.", "highlight": "Count first", "caption": "Every branch, every morning"}, "narration": ["Every morning starts with the count."]}]});
        std::fs::write(film.join("script.json"), serde_json::to_vec_pretty(&script).unwrap()).unwrap();
        let brief = script::file_sha256(&film.join("brief.md")).unwrap();
        let state = json!({"stages": {"script": {"status": "awaiting_review", "inputs": brief, "outputs": script::digest(&script)}}, "settings": {"script_review": {"value": "stop"}}});
        std::fs::write(film.join("state.json"), serde_json::to_vec_pretty(&state).unwrap()).unwrap();
        let tools = Tools { rw: rw.clone(), agents: PathBuf::new(), voice: PathBuf::new(), motion: PathBuf::new(), ffmpeg: PathBuf::new(), weights: PathBuf::new(), anchor: PathBuf::new(), codex: None, claude: None };
        let shown = script::review_dir(&film).unwrap().reviewed_script_sha256.expect("the review carries its revision");
        assert_eq!(script::gate(&film).state, "review");

        let missing = rw_edit(&rw, &film, "approve_stage", &json!({"stage": "script"})).unwrap_err();
        assert_eq!(missing.title, "The script changed after you reviewed it", "no revision: {missing:?}");
        let stale = approve_reviewed(&tools, &film, &"0".repeat(64)).unwrap_err();
        assert_eq!(stale.title, "The script changed after you reviewed it", "a stale revision: {stale:?}");

        // A second editor changes the line after the first saw the review.
        let mut edited = script.clone();
        edited["scenes"][0]["narration"][0] = json!("Every morning starts with the count, and nothing else.");
        std::fs::write(film.join("script.json"), serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
        let raced = approve_reviewed(&tools, &film, &shown).unwrap_err();
        assert_eq!(raced.title, "The script changed after you reviewed it", "the first editor's view is refused");
        assert_ne!(script::gate(&film).state, "approved");

        // The review is read again; what it shows now is approved.
        let now = script::review_dir(&film).unwrap();
        assert_eq!(now.scenes[0].lines[0].text, "Every morning starts with the count, and nothing else.");
        let approved = approve_reviewed(&tools, &film, now.reviewed_script_sha256.as_deref().unwrap()).unwrap();
        assert_eq!(approved, Approved::Approved);
        assert_eq!(script::gate(&film).state, "approved");
        println!("missing: {}; stale: {}; raced: {}; shown now: {approved:?}", missing.title, stale.title, raced.title);
        let _ = std::fs::remove_dir_all(film.parent().unwrap());
    }
}
