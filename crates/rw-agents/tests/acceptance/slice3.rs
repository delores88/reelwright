use super::*;
use std::path::PathBuf;

struct Film {
    _temp: tempfile::TempDir,
    path: PathBuf,
    local: PathBuf,
}
impl Film {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("film");
        let local = temp.path().join("local");
        fs::create_dir(&path)?;
        fs::write(path.join("brief.md"), "Explain how Reelwright makes films.")?;
        Ok(Self {
            _temp: temp,
            path,
            local,
        })
    }
    fn command(&self, command: &str) -> Result<Command> {
        let mock = env::current_exe()?;
        let mut c = Command::new(ENGINE);
        c.arg(command)
            .env("RW_CLAUDE_EXE", &mock)
            .env("RW_CODEX_EXE", &mock)
            .env("RW_AGENT_MCP_EXE", &mock)
            .env("LOCALAPPDATA", &self.local)
            .env("RW_FIXTURE_SCOPE", "slice3")
            .stdin(Stdio::null());
        if command == "stage" {
            c.arg("script");
        }
        c.arg("--project").arg(&self.path);
        Ok(c)
    }
    fn result(&self, command: &mut Command, pass: bool) -> Result<Value> {
        let out = command.output()?;
        let stdout = String::from_utf8(out.stdout)?;
        ensure!(
            out.status.success() == pass,
            "{stdout} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_str(
            stdout.lines().last().context("missing JSON result")?,
        )?)
    }
    fn waiting(&self) -> Result<(Value, String, Vec<u8>)> {
        let selected = self.path.join("private-note.txt");
        fs::write(&selected, "only for original provider")?;
        let mut stage = self.command("stage")?;
        stage
            .args(["--provider", "claude", "--behavior", "proceed", "--attach"])
            .arg(selected)
            .env("RW_FIXTURE_AUTH_STATE", "not_signed_in");
        let gated = self.result(&mut stage, true)?;
        ensure!(gated["status"] == "needs_sign_in");
        let saved = fs::read(self.path.join(".rw-script-session.json"))?;
        let portable: Value = serde_json::from_slice(&saved)?;
        Ok((gated, portable["run"].to_string(), saved))
    }
    fn action(&self, cmd: &str, id: &str) -> Result<Command> {
        let mut c = self.command(cmd)?;
        c.args(["--request-id", id]);
        if cmd == "switch-provider" {
            c.args(["--provider", "codex"]);
        }
        Ok(c)
    }
}

pub(super) fn hold_suggestion() -> Result<()> {
    if let Some(marker) = env::var_os("RW_TEST_HELD_SUGGESTION") {
        fs::write(marker, std::process::id().to_string())?;
        thread::sleep(Duration::from_secs(3));
    }
    Ok(())
}

fn cancel_suggestion(film: &Film, provider: &str, writer: &str, previous: &str) -> Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    ensure!(previous != writer);
    let closed = film.result(&mut film.action("cancel", previous)?, false)?;
    ensure!(
        closed["message"]
            .as_str()
            .unwrap_or_default()
            .contains("already finished")
    );
    let mark = film.path.join("held-suggestion");
    let script = fs::read(film.path.join("script.json"))?;
    let state = fs::read(film.path.join(".rw-script-session.json"))?;
    let mut job = film
        .command("pronunciation")?
        .args(["--word", "Reelwright"])
        .env("RW_SLICE3_RESUME", film.path.join("held-resumed"))
        .env("RW_TEST_HELD_SUGGESTION", &mark)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut lines = io::BufReader::new(job.stdout.take().unwrap()).lines();
    let first: Value = serde_json::from_str(&lines.next().context("missing start line")??)?;
    ensure!(
        first["event"] == "PronunciationStarted" && first.get("ok").is_none(),
        "expected live pronunciation start before terminal output, got status={} event={} ok={}",
        first["status"],
        first["event"],
        first["ok"]
    );
    let id = first["request_id"]
        .as_str()
        .context("missing pronunciation request id")?;
    ensure!(
        id != writer
            && id.parse::<u128>().is_ok()
            && first["writer_request_id"] == writer
            && first["provider"] == provider
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    let pid = loop {
        if let Ok(raw) = fs::read_to_string(&mark)
            && let Ok(pid) = raw.parse::<u32>()
        {
            break pid;
        }
        ensure!(
            Instant::now() < deadline && job.try_wait()?.is_none(),
            "fake provider did not start"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    ensure!(!handle.is_null(), "fixture process unavailable");
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut foreign = Film::new()?;
    foreign.local = film.local.clone();
    ensure!(foreign.result(&mut foreign.action("cancel", id)?, false)?["ok"] == false);
    ensure!(film.result(&mut film.action("cancel", writer)?, false)?["ok"] == false);
    let stale = film.result(&mut film.action("cancel", previous)?, false)?;
    ensure!(
        stale["message"]
            .as_str()
            .unwrap_or_default()
            .contains("request changed")
    );
    let now = Instant::now();
    for _ in 0..2 {
        let ack = film.result(&mut film.action("cancel", id)?, true)?;
        ensure!(
            ack["stage"] == "pronunciation"
                && ack["status"] == "cancelled"
                && ack["request_id"] == id
        );
    }
    let terminal = lines.collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        terminal.len() == 1 && job.wait()?.success(),
        "unexpected cancellation terminal records: {terminal:?}"
    );
    let stopped: Value = serde_json::from_str(&terminal[0])?;
    ensure!(
        stopped["ok"] == true
            && stopped["status"] == "cancelled"
            && stopped["request_id"] == id
            && stopped["writer_request_id"] == writer
            && stopped.get("candidates").is_none()
    );
    ensure!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_OBJECT_0,
        "provider survived stop"
    );
    ensure!(
        fs::read(film.path.join("script.json"))? == script
            && fs::read(film.path.join(".rw-script-session.json"))? == state
    );
    println!(
        "PASS {provider} pronunciation: flushed distinct decimal request ID, repeated exact cancel acknowledged, foreign film, writer and superseded IDs refused, provider exited in {} ms, no candidates; script and writer record byte-identical",
        now.elapsed().as_millis()
    );
    let resumed = film.result(
        film.command("pronunciation")?
            .args(["--word", "Reelwright"])
            .env("RW_SLICE3_RESUME", film.path.join("after-cancel")),
        true,
    )?;
    ensure!(
        resumed["status"] == "done"
            && resumed["request_id"] != id
            && resumed["writer_request_id"] == writer
            && resumed["candidates"]
                .as_array()
                .is_some_and(|values| values.len() == 6)
    );
    println!(
        "PASS {provider}: fresh suggestion returned six spellings from the original writer after cancellation"
    );
    Ok(())
}

pub(super) fn acceptance() -> Result<()> {
    let film = Film::new()?;
    let (event, id, old) = film.waiting()?;
    ensure!(event["request_id"] == id);
    for cmd in ["cancel", "switch-provider"] {
        let refused = film.result(&mut film.action(cmd, "1")?, false)?;
        ensure!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("request changed")
        );
    }
    let held = rw_agents::film::lock_stage(&film.path)?;
    let busy = film.result(&mut film.action("cancel", &id)?, false)?;
    ensure!(
        busy["message"]
            .as_str()
            .unwrap()
            .contains("already running"),
        "busy said {busy}"
    );
    drop(held);
    let state = film.path.join(".rw-script-session.json");
    let mut forged: Value = serde_json::from_slice(&old)?;
    forged["attachments"] = json!([]);
    fs::write(&state, serde_json::to_vec(&forged)?)?;
    let denied = film.result(&mut film.action("switch-provider", &id)?, false)?;
    ensure!(
        denied["message"]
            .as_str()
            .unwrap()
            .contains("local consent")
    );
    fs::write(&state, &old)?;
    fs::write(film.path.join("brief.md"), "A different brief.")?;
    let conflict = film.result(&mut film.action("switch-provider", &id)?, false)?;
    ensure!(
        conflict["message"]
            .as_str()
            .unwrap()
            .contains("brief changed")
    );
    fs::write(
        film.path.join("brief.md"),
        "Explain how Reelwright makes films.",
    )?;
    let output = film.action("switch-provider", &id)?.output()?;
    ensure!(
        output.status.success(),
        "switch failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stream = String::from_utf8(output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()?;
    let (switched, progress) = stream.split_last().context("missing switch result")?;
    let changed = progress
        .iter()
        .find(|line| line["event"] == "ProviderSwitched")
        .context("missing switch progress")?;
    ensure!(
        changed["previous"]["request_id"] == id
            && changed["previous"]["new_request_id"] == switched["request_id"]
    );
    ensure!(
        progress.iter().all(|line| line.get("ok").is_none()),
        "nonterminal switch event carried ok: {changed}"
    );
    ensure!(switched["ok"] == true, "missing terminal success marker");
    println!(
        "PASS switch stream: {} progress records without ok, one terminal ok=true provider={} status={}",
        progress.len(),
        switched["provider"],
        switched["status"]
    );
    ensure!(
        switched["status"] == "done"
            && switched["provider"] == "codex"
            && switched["request_id"] != id
            && switched["switched_from"]["request_id"] == id
    );
    let after = fs::read(&state)?;
    let active: Value = serde_json::from_slice(&after)?;
    ensure!(
        active["attachments"] == json!([])
            && active["questions"] == json!([])
            && active["options"]["behavior"] == "ask_before_large_changes"
    );
    println!(
        "PASS sign-in switch kept the checked brief, started a new Codex request and native thread, with fresh settings and empty attachment grant"
    );
    let script = fs::read(film.path.join("script.json"))?;
    let resumed = film.path.join("mock-resumed");
    let result = film.result(
        film.command("pronunciation")?
            .args(["--word", "Reelwright"])
            .env("RW_SLICE3_RESUME", &resumed),
        true,
    )?;
    let candidates = result["candidates"]
        .as_array()
        .context("missing typed spellings")?;
    ensure!(
        result["word"] == "Reelwright"
            && result["attempts"] == 2
            && candidates.len() == 6
            && result["writer_request_id"] == switched["request_id"]
            && fs::read_to_string(&resumed)? == active["session_id"]
            && result["script_sha256"] == format!("{:x}", Sha256::digest(&script))
    );
    ensure!(fs::read(film.path.join("script.json"))? == script && fs::read(&state)? == after);
    cancel_suggestion(
        &film,
        "codex",
        switched["request_id"].as_str().unwrap(),
        result["request_id"]
            .as_str()
            .context("missing pronunciation result id")?,
    )?;
    let failed = film
        .command("pronunciation")?
        .args(["--word", "Reelwright"])
        .env("RW_CODEX_EXE", film.path.join("unavailable-fixture.exe"))
        .output()?;
    let rows = std::str::from_utf8(&failed.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()?;
    ensure!(
        !failed.status.success()
            && rows.len() == 2
            && rows[0]["event"] == "PronunciationStarted"
            && rows[1]["ok"] == false
            && rows[1]["request_id"] == rows[0]["request_id"]
            && rows[1]["stage"] == "pronunciation"
    );
    println!(
        "PASS unavailable fake executable returned one failed terminal with the same admitted pronunciation request ID"
    );
    let stale = film.result(
        film.command("pronunciation")?.args(["--word", "Absent"]),
        false,
    )?;
    ensure!(
        stale["message"]
            .as_str()
            .unwrap()
            .contains("no longer appears")
    );
    println!(
        "PASS six respellings from the exact locally bound writer thread, one validator retry, stale word refused, script and writer state byte-identical"
    );
    let cancelled = Film::new()?;
    let (_, id, old) = cancelled.waiting()?;
    for _ in 0..2 {
        let done = cancelled.result(&mut cancelled.action("cancel", &id)?, true)?;
        ensure!(done["event"] == "RequestCancelled" && done["request_id"] == id);
    }
    fs::write(cancelled.path.join(".rw-script-session.json"), old)?;
    let revoked = cancelled.result(
        cancelled.command("stage")?.args(["--provider", "claude"]),
        false,
    )?;
    ensure!(
        revoked["message"]
            .as_str()
            .unwrap()
            .contains("already closed")
    );
    ensure!(!cancelled.path.join("script.json").exists());
    println!(
        "PASS exact request cancelled twice, restored portable record could not resurrect its closed local grant; stale IDs, changed inputs and busy ownership refused"
    );
    let interrupted = Film::new()?;
    let mut child = interrupted
        .command("stage")?
        .args(["--provider", "codex"])
        .env("RW_FIXTURE_SCOPE", "ask_user")
        .stdout(Stdio::null())
        .spawn()?;
    let timeout = Instant::now() + Duration::from_secs(15);
    let waiting = loop {
        if let Ok(raw) = fs::read(interrupted.path.join(".rw-script-session.json"))
            && let Ok(snapshot) = serde_json::from_slice::<Value>(&raw)
            && snapshot["status"] == "awaiting_user"
        {
            break snapshot;
        }
        if child.try_wait()?.is_some() || Instant::now() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("mock did not reach the waiting question");
        }
        thread::sleep(Duration::from_millis(15));
    };
    child.kill()?;
    child.wait()?;
    let stopped_id = waiting["run"].to_string();
    let question = waiting["questions"][0]["question_id"]
        .as_str()
        .context("missing saved question id")?;
    let stopped = interrupted.result(&mut interrupted.action("cancel", &stopped_id)?, true)?;
    let late = interrupted.result(
        interrupted
            .command("answer")?
            .args(["--question-id", question, "--answer", "Amber"]),
        false,
    )?;
    ensure!(
        stopped["request_id"] == stopped_id
            && !interrupted.path.join("script.json").exists()
            && !interrupted
                .path
                .join(format!(".rw-answer-{question}.json"))
                .exists()
    );
    println!(
        "PASS cancelled an interrupted native thread at NeedsAnswer; a late answer could not resume it"
    );
    for published_grant in [false, true] {
        let cut = Film::new()?;
        let (_, old_id, _) = cut.waiting()?;
        let grant_file = fs::read_dir(cut.local.join("Reelwright/script-run-bindings"))?
            .next()
            .unwrap()?
            .path();
        let mut grant: Value = serde_json::from_slice(&fs::read(&grant_file)?)?;
        let next_id = 90007;
        let intent = json!({"from":old_id.parse::<u64>()?,"from_provider":"claude","to":next_id,"to_provider":"codex","inputs":grant["inputs"]});
        let journal = grant_file.with_extension("switch");
        fs::write(&journal, serde_json::to_vec(&intent)?)?;
        if published_grant {
            grant["run"] = json!(next_id);
            grant["provider"] = json!("codex");
            fs::write(&grant_file, serde_json::to_vec(&grant)?)?;
        }
        let done = cut.result(cut.command("stage")?.args(["--provider", "codex"]), true)?;
        ensure!(done["status"] == "done" && done["request_id"] == "90007" && !journal.exists());
    }
    println!(
        "PASS interrupted local switch checkpoints before and after grant replacement resumed the one preselected request ID"
    );
    let claude = Film::new()?;
    let svg = claude.path.join("logo.svg");
    fs::write(&svg, "<svg><title>Blue lamp</title></svg>")?;
    let selected = claude.result(
        claude
            .command("stage")?
            .args(["--provider", "claude", "--attach"])
            .arg(&svg),
        true,
    )?;
    ensure!(selected["status"] == "done");
    let answer = claude.result(
        claude
            .command("pronunciation")?
            .args(["--word", "Reelwright"]),
        true,
    )?;
    ensure!(
        answer["attempts"] == 1
            && answer["provider"] == "claude"
            && answer["candidates"].as_array().unwrap().len() == 6
    );
    println!(
        "PASS Claude received the SVG pinned reference and PNG fallback as text, then resumed the same writer session for six spellings without an attachment tool"
    );
    cancel_suggestion(
        &claude,
        "claude",
        selected["request_id"].as_str().unwrap(),
        answer["request_id"]
            .as_str()
            .context("missing pronunciation result id")?,
    )?;
    let legacy = Film::new()?;
    fs::write(legacy.path.join("script.json"), &script)?;
    let absent = legacy.result(
        legacy
            .command("pronunciation")?
            .args(["--word", "Reelwright"]),
        true,
    )?;
    ensure!(absent["status"] == "writer_unavailable" && absent.get("candidates").is_none());
    println!(
        "PASS legacy film without a writer grant returned writer_unavailable without a provider turn"
    );
    if let Some(path) = env::var_os("RW_SLICE3_RECEIPT") {
        let receipt = json!({"fixture_only":true,"sign_in":event,"provider_switch":switched["switched_from"],"new_stage_status":switched["status"],
            "new_options":active["options"],"new_attachments":active["attachments"],"new_questions":active["questions"],
            "cancelled":stopped,"late_answer":late,"closed_grant_replay":revoked,
            "codex_pronunciation":result,"claude_pronunciation":answer,"stale_word":stale,"legacy":absent,"busy":busy});
        fs::write(path, serde_json::to_vec_pretty(&receipt)?)?;
    }
    Ok(())
}

pub(super) fn claude() -> Result<()> {
    const ID: &str = "88888888-1234-4321-9012-123456789abc";
    let args = env::args().collect::<Vec<_>>();
    let flag = |key: &str| {
        args.windows(2)
            .find_map(|pair| (pair[0] == key).then_some(pair[1].as_str()))
    };
    let line = io::stdin()
        .lock()
        .lines()
        .next()
        .context("missing Claude input")??;
    let event: Value = serde_json::from_str(&line)?;
    let items = event["message"]["content"]
        .as_array()
        .context("missing Claude content")?;
    let output = if let Some(id) = flag("--resume") {
        hold_suggestion()?;
        ensure!(
            id == ID
                && items.len() == 1
                && items[0]["text"].as_str().unwrap().contains("Reelwright")
        );
        ensure!(!flag("--allowedTools").unwrap().contains("read_attachment"));
        json!({"word":"Reelwright","candidates":["Reel right","Reel-rite","Rheel rite","Reel wright","Reel rye-t","Ril right"]})
    } else {
        ensure!(items.len() == 2 && items[1]["type"] == "text");
        let note = items[1]["text"].as_str().unwrap();
        ensure!(note.contains("image/svg+xml") && note.contains("PNG") && !note.contains("<svg"));
        ensure!(flag("--allowedTools").unwrap().contains("read_attachment"));
        json!({"title":"Lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["Reelwright makes films."]}]})
    };
    emit(json!({"type":"result","subtype":"success","session_id":ID,"result":output.to_string()}));
    Ok(())
}
