//! Drive the same Make → switch-provider → Make sequence used by Studio.
use super::*;

pub(super) fn provider(mode: &str) -> Result<()> {
    if mode != "-p" {
        // Codex hits its account limit on turn/start. Claude's auth probe succeeds.
        return provider_limit::provider(mode, "date");
    }
    let mut input = String::new();
    io::stdin().lock().read_line(&mut input)?;
    ensure!(serde_json::from_str::<Value>(&input)?["type"] == "user");
    let trace_path = env::var_os("RW_FIXTURE_LIMIT_TRACE").context("missing fixture trace")?;
    let mut trace = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&trace_path)?;
    writeln!(trace, "claude")?;
    let turn = fs::read_to_string(trace_path)?.lines().count();
    let argv: Vec<_> = env::args().collect();
    let session = argv.windows(2).find(|pair| pair[0] == "--resume")
        .map(|pair| pair[1].clone())
        .unwrap_or_else(|| format!("12345678-1234-4234-8234-{turn:012x}"));
    emit(json!({"type":"system","subtype":"init","session_id":session}));
    if env::var("RW_FIXTURE_SWITCH_DRAFT").as_deref() == Ok("detached-question") {
        emit(json!({"type":"result","subtype":"success","result":"Which color should the opening use?"}));
        // The test closes Make once the engine has persisted and reported the question.
        input.clear();
        io::stdin().lock().read_line(&mut input)?;
        return Ok(());
    }
    if env::var("RW_FIXTURE_SWITCH_DRAFT").as_deref() == Ok("claude_limit") {
        emit(
            json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1796254380}}),
        );
        return Ok(());
    }
    let draft = json!({"aspect_ratio":"16:9","style":null,"brand":null,
        "script":{"version":2,"title":"Daybreak","scenes":[{"id":"s",
            "timing":{"kind":"silent","duration_ms":400},
            "layers":[{"id":"paper","kind":"shape","shape":"rect","fill":"#eeeecc"}]}]}});
    emit(
        json!({"type":"result","subtype":"success","session_id":session,"result":draft.to_string()}),
    );
    Ok(())
}

fn terminal(cmd: &mut Command) -> Result<Value> {
    let out = cmd.output()?;
    let stdout = std::str::from_utf8(&out.stdout)?;
    ensure!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_str(
        stdout.lines().last().context("missing engine result")?,
    )?)
}

pub(super) fn detached_answer(bin: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let film = root.path().join("film");
    fs::create_dir(&film)?;
    let brief = film.join("brief.md");
    fs::write(&brief, "Make a silent card for Daybreak. Ask which color.")?;
    let trace = root.path().join("turns.log");
    let fixture = env::current_exe()?;
    let command = |binary: &str, mode: &str| {
        let mut cmd = Command::new(bin.join(binary));
        cmd.env("RW_CODEX_EXE", &fixture).env("RW_CLAUDE_EXE", &fixture)
            .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
            .env("LOCALAPPDATA", root.path().join("profile"))
            .env("RW_FIXTURE_SWITCH_DRAFT", mode)
            .env("RW_FIXTURE_LIMIT_TRACE", &trace);
        cmd
    };
    let make = |mode: &str| {
        let mut cmd = command("rw.exe", mode);
        cmd.args(["film","make"]).arg(&film).args(["--provider","claude","--agents"])
            .arg(bin.join("rw-agents.exe"));
        cmd
    };
    let mut first = make("detached-question").args(["--review-script","skip","--review-storyboard","stop","--review-cut","stop"])
        .stdout(Stdio::piped()).spawn()?;
    let output = io::BufReader::new(first.stdout.take().unwrap());
    let mut question = None;
    for line in output.lines() {
        let row: Value = serde_json::from_str(&line?)?;
        if row["event"] == "NeedsAnswer" {
            question = Some(row);
            first.kill()?;
            break;
        }
        ensure!(row["ok"] != false, "{row}");
    }
    first.wait()?;
    let question = question.context("the real writer did not ask its question")?;
    let id = question["request_id"].as_str().context("no request ID")?;
    let done = terminal(command("rw-agents.exe","complete").args(["answer","--project"]).arg(&film)
        .args(["--question-id",question["question_id"].as_str().unwrap(),"--answer","Amber"]))?;
    ensure!(done["status"] == "draft_ready" && done["request_id"] == id, "{done}");
    let checkpoint = film.join(".rw-script-session.json");
    let original = fs::read(&checkpoint)?;
    ensure!(serde_json::from_slice::<Value>(&original)?["questions"][0]["answer"] == "Amber");
    ensure!(fs::read_to_string(&trace)?.lines().count() == 2);
    // Studio's cut review selection changed while this writer was waiting.
    let resume = |request: &str| {
        let mut cmd = make("claude_limit");
        cmd.args(["--continue-request",request,"--review-script","skip","--review-cut","skip"]);
        cmd
    };
    let state_path = film.join("state.json");
    let before = fs::read(&state_path)?;
    let unchanged = || -> Result<()> {
        ensure!(fs::read(&state_path)? == before && fs::read(&checkpoint)? == original
            && fs::read_to_string(&trace)?.lines().count() == 2);
        Ok(())
    };
    let refuse = |id: &str| -> Result<()> {
        let output = resume(id).output()?;
        let refused: Value = serde_json::from_slice(&output.stdout)?;
        ensure!(!output.status.success() && refused["code"] == "stale_writer_handoff",
            "Expected a refused completed request, got {refused}");
        unchanged()
    };
    refuse("1")?;
    let initial_brief = fs::read(&brief)?;
    fs::write(&brief, "An intentional change after the writer finished.")?;
    refuse(id)?;
    fs::write(&brief, initial_brief)?;
    let handoff = film.join(done["draft_file"].as_str().unwrap());
    let bytes = fs::read(&handoff)?;
    fs::write(&handoff, b"{}")?;
    refuse(id)?;
    fs::write(&handoff, bytes)?;
    println!("PASS stale request, edited brief and altered handoff each stopped the continuation before a film write or provider turn");
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let _hold = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&state_path)?;
        let output = resume(id).output()?;
        let refused: Value = serde_json::from_slice(&output.stdout)?;
        ensure!(!output.status.success() && refused["code"] == "draft_review_save_failed",
            "Denied state replacement should report an unsaved review on a verified handoff: {refused}");
        unchanged()?;
    }
    println!("PASS a Windows-denied state write reported the unsaved review and kept the original handoff for retry");
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _hold = fs::OpenOptions::new().read(true).share_mode(0).open(&handoff)?;
        let output = resume(id).output()?;
        let refused: Value = serde_json::from_slice(&output.stdout)?;
        ensure!(!output.status.success() && refused["code"] == "draft_review_read_failed",
            "An unchanged but unreadable handoff must keep its review retry available: {refused}");
        unchanged()?;
    }
    println!("PASS a temporary read lock preserved the completed request for retry");
    let review = terminal(&mut resume(id))?;
    let turns = fs::read_to_string(&trace)?.lines().count();
    ensure!(turns == 2 && review["status"] == "awaiting_review" && review["writer"] == done,
        "Expected request {id} for review after two provider turns; observed {turns} turns and {review}");
    ensure!(fs::read(&checkpoint)? == original && !film.join("script.json").exists());
    let state: Value = serde_json::from_slice(&fs::read(film.join("state.json"))?)?;
    ensure!(state["settings"]["cut_review"]["value"] == "stop");
    let again = terminal(&mut resume(id))?;
    ensure!(again == review && fs::read(&checkpoint)? == original && fs::read_to_string(&trace)?.lines().count() == 2);
    println!("PASS detached writer answer retained its handoff, question history and review settings with zero new provider turns");
    // Repeat from the same completed writer with all of its original preferences.
    fs::write(&state_path, before)?;
    let next = terminal(make("claude_limit").args(["--continue-request",id,"--review-script","skip","--review-cut","stop"]))?;
    ensure!(next["status"] == "awaiting_review" && next["stage"] == "storyboard"
        && film.join("script.json").is_file() && fs::read_to_string(&trace)?.lines().count() == 2, "{next}");
    println!("PASS matching review preferences approved the same completed handoff and stopped at the original storyboard gate");
    Ok(())
}

pub(super) fn verify(bin: &Path) -> Result<()> {
    for case in [
        Case::Clean,
        Case::AfterCompletion,
        Case::AfterValidation,
        Case::UnrelatedRequest,
        Case::UnrelatedSwitch,
    ] {
        verify_case(bin, case)?;
    }
    Ok(())
}

#[derive(Copy, Clone, PartialEq)]
enum Case {
    Clean,
    AfterCompletion,
    AfterValidation,
    UnrelatedRequest,
    UnrelatedSwitch,
}

fn verify_case(bin: &Path, case: Case) -> Result<()> {
    let switch_back = case == Case::AfterCompletion;
    let unrelated = matches!(case, Case::UnrelatedRequest | Case::UnrelatedSwitch);
    let root = tempfile::tempdir()?;
    let film = root.path().join("film");
    let library = root.path().join("library");
    let trace = root.path().join("turns.log");
    let attachment = root.path().join("writer-note.txt");
    fs::create_dir(&film)?;
    fs::create_dir(&library)?;
    fs::write(&attachment, "A note for the first writer.")?;
    fs::write(
        film.join("brief.md"),
        "Make a silent title card for Daybreak.",
    )?;
    let fixture = env::current_exe()?;
    let command = |exe: &str| {
        let mut cmd = Command::new(bin.join(exe));
        cmd.env("RW_CODEX_EXE", &fixture)
            .env("RW_CLAUDE_EXE", &fixture)
            .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
            .env("LOCALAPPDATA", root.path().join("profile"))
            .env("RW_FIXTURE_SWITCH_DRAFT", "1")
            .env("RW_FIXTURE_LIMIT_TRACE", &trace);
        cmd
    };
    let make = |provider: Option<&str>, mode: &str| -> Result<Value> {
        let mut cmd = command("rw.exe");
        cmd.args(["film", "make"]).arg(&film);
        if let Some(provider) = provider {
            cmd.args(["--provider", provider]);
        }
        if case == Case::AfterValidation || unrelated {
            cmd.arg("--library").arg(&library);
        }
        terminal(
            cmd.env("RW_FIXTURE_SWITCH_DRAFT", mode)
                .args([
                    "--behavior",
                    "proceed",
                    "--review-script",
                    "stop",
                    "--agents",
                ])
                .arg(bin.join("rw-agents.exe"))
                .arg("--attach")
                .arg(&attachment),
        )
    };
    let first = if switch_back || unrelated {
        "claude"
    } else {
        "codex"
    };
    let limited = make(Some(first), "claude_limit")?;
    ensure!(
        limited["status"] == "provider_limit" && limited["provider"] == first,
        "{limited}"
    );
    let prior = limited["request_id"]
        .as_str()
        .context("missing limited request")?;
    let session = film.join(".rw-script-session.json");
    let original: Value = serde_json::from_slice(&fs::read(&session)?)?;
    ensure!(
        original["attachments"][0]["name"] == "writer-note.txt"
            && original["options"]["behavior"] == "proceed"
    );
    let switch = |id: &str, provider: &str| -> Result<Value> {
        terminal(
            command("rw-agents.exe")
                .args(["switch-provider", "--project"])
                .arg(&film)
                .args(["--request-id", id, "--provider", provider]),
        )
    };
    if unrelated {
        // Make's coordinator stays paused while these native commands operate
        // on the writer session. Only one side of the cancellation ever switches.
        let cancelled = if case == Case::UnrelatedRequest {
            let child = switch(prior, "codex")?;
            ensure!(
                child["status"] == "provider_limit"
                    && child["switched_from"]["request_id"] == prior
            );
            child
        } else {
            limited.clone()
        };
        let stopped = terminal(
            command("rw-agents.exe")
                .args(["cancel", "--project"])
                .arg(&film)
                .args([
                    "--request-id",
                    cancelled["request_id"]
                        .as_str()
                        .context("missing cancelled request ID")?,
                ]),
        )?;
        ensure!(
            stopped["status"] == "cancelled" && stopped["request_id"] == cancelled["request_id"]
        );
        let base = original["composition"]["base_revision"]
            .as_str()
            .context("missing original composition base")?;
        let independent_provider = if case == Case::UnrelatedSwitch {
            "codex"
        } else {
            "claude"
        };
        let independent = terminal(
            command("rw-agents.exe")
                .args(["stage", "script", "--project"])
                .arg(&film)
                .args([
                    "--provider",
                    independent_provider,
                    "--composition-base",
                    base,
                    "--library",
                ])
                .arg(&library),
        )?;
        ensure!(
            independent["request_id"] != prior
                && independent["request_id"] != cancelled["request_id"]
        );
        let candidate = if case == Case::UnrelatedSwitch {
            ensure!(independent["status"] == "provider_limit");
            let id = independent["request_id"]
                .as_str()
                .context("missing independent request ID")?;
            let child = switch(id, "claude")?;
            ensure!(child["switched_from"]["request_id"] == id);
            child
        } else {
            independent
        };
        let saved: Value = serde_json::from_slice(&fs::read(&session)?)?;
        ensure!(
            candidate["status"] == "draft_ready"
                && candidate["provider"] == "claude"
                && saved["result"]["request_id"] == candidate["request_id"]
                && saved["composition"] == original["composition"]
                && saved["options"]["behavior"] == "ask_before_large_changes"
                && saved["attachments"] == json!([])
        );
        let state: Value = serde_json::from_slice(&fs::read(film.join("state.json"))?)?;
        ensure!(state["stages"]["script"]["report"]["request_id"] == prior);
        let continuation = make(Some("claude"), "claude_limit")?;
        let trace = fs::read_to_string(&trace)?;
        ensure!(
            continuation["status"] == "provider_limit"
                && continuation["request_id"] != candidate["request_id"],
            "Make resumed paused request {prior} with an unrelated writer: status {}, independent request {}, review writer {}, provider trace {:?}",
            continuation["status"],
            candidate["request_id"],
            continuation["writer"]["request_id"],
            trace.lines().collect::<Vec<_>>()
        );
        let resumed: Value = serde_json::from_slice(&fs::read(&session)?)?;
        ensure!(
            trace.lines().collect::<Vec<_>>() == ["claude", "turn", "claude", "claude"]
                && resumed["options"] == original["options"]
                && resumed["attachments"] == original["attachments"]
                && !film.join("script.json").exists()
        );
        println!(
            "PASS Make honored the composer's settings and attachment after cancellation; the unrelated {} draft did not enter review",
            if case == Case::UnrelatedSwitch {
                "switched"
            } else {
                "ordinary"
            }
        );
        return Ok(());
    }
    let paused = if switch_back {
        switch(prior, "codex")?
    } else {
        limited.clone()
    };
    ensure!(paused["status"] == "provider_limit" && paused["provider"] == "codex");
    let prior = paused["request_id"]
        .as_str()
        .context("missing paused request")?;
    let switched = switch(prior, "claude")?;
    ensure!(
        switched["status"] == "draft_ready"
            && switched["switched_from"]["request_id"] == prior
            && switched["request_id"] != prior
            && switched["provider"] == "claude",
        "{switched}"
    );
    let saved = fs::read(&session)?;
    let record: Value = serde_json::from_slice(&saved)?;
    ensure!(
        record["options"]
            == json!({"model":null,"effort":null,"behavior":"ask_before_large_changes"})
            && record["attachments"] == json!([])
            && record["result"]["request_id"] == switched["request_id"]
    );
    let turns = || -> Result<Vec<String>> {
        Ok(fs::read_to_string(&trace)?
            .lines()
            .map(str::to_owned)
            .collect())
    };
    let expected = if switch_back {
        vec!["claude", "turn", "claude"]
    } else {
        vec!["turn", "claude"]
    };
    ensure!(turns()? == expected, "unexpected turns before continuation");
    let journal = film.join(".rw-film-script.pending.json");
    if case != Case::Clean {
        fs::remove_file(&attachment)?;
        let relative = switched["draft_file"]
            .as_str()
            .context("missing draft file")?;
        let handoff_path = film.join(relative);
        let handoff: Value = serde_json::from_slice(&fs::read(&handoff_path)?)?;
        let mut running = record.clone();
        running["status"] = json!("running");
        running["result"] = Value::Null;
        let mut pending = json!({
            "run":record["run"], "provider":record["provider"], "script":handoff["draft"],
            "attempts":switched["attempts"], "tokens":switched["tokens"], "brief":record["brief"],
            "base_script":record["base_script"], "record":running
        });
        let original = serde_json::to_vec(&pending)?;
        match case {
            Case::AfterCompletion => {
                // Crash after the completed record and before journal removal.
                pending["script"]["script"]["title"] = json!("Changed after completion");
                let altered = serde_json::to_vec(&pending)?;
                fs::write(&journal, &altered)?;
                let error = make(None, "complete").unwrap_err();
                ensure!(
                    error.to_string().contains("journal differs") && fs::read(&journal)? == altered
                );
                fs::write(&journal, original)?;
            }
            Case::AfterValidation => {
                // Crash after validation committed but before the first handoff write.
                let grant_dir = root.path().join("profile/Reelwright/script-run-bindings");
                let grant_path = fs::read_dir(grant_dir)?
                    .collect::<std::io::Result<Vec<_>>>()?
                    .into_iter()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_none())
                    .context("missing local writer grant")?;
                let mut grant: Value = serde_json::from_slice(&fs::read(&grant_path)?)?;
                ensure!(grant["publication"]["draft_revision"] == switched["draft_revision"]);
                grant["completed"] = json!(false);
                let committed = serde_json::to_vec(&grant)?;
                grant["publication"] = Value::Null;
                fs::write(&grant_path, serde_json::to_vec(&grant)?)?;
                fs::write(&session, serde_json::to_vec_pretty(&running)?)?;
                fs::write(&journal, &original)?;
                fs::remove_file(&handoff_path)?;
                ensure!(make(None, "complete").is_err());
                ensure!(
                    !handoff_path.exists()
                        && fs::read(&journal)? == original
                        && turns()? == expected
                );
                fs::write(&grant_path, committed)?;
                let offline = root.path().join("offline-library");
                fs::rename(&library, &offline)?;
                ensure!(make(None, "complete").is_err());
                ensure!(
                    !handoff_path.exists()
                        && fs::read(&journal)? == original
                        && turns()? == expected
                );
                fs::rename(offline, &library)?;
            }
            _ => unreachable!(),
        }
    }
    let review = make((!switch_back).then_some("claude"), "complete")?;
    let observed = turns()?;
    ensure!(
        observed == expected,
        "continuing Make launched another writer: {observed:?}"
    );
    ensure!(
        review["status"] == "awaiting_review"
            && review["writer"] == record["result"]
            && review["draft_revision"] == switched["draft_revision"]
            && fs::read(session)? == saved
            && !journal.exists()
            && !film.join("script.json").exists(),
        "wrong switched draft at review: {review}"
    );
    println!(
        "PASS {first} limited, {} fresh switch(es), Make awaiting review on the saved request with 0 continuation turns; observed {observed:?}, original attachment {}",
        if switch_back { 2 } else { 1 },
        match case {
            Case::Clean => "available",
            Case::AfterCompletion => "removed, post-completion journal retired",
            Case::AfterValidation =>
                "removed, committed journal recovered after library restoration",
            _ => unreachable!(),
        }
    );
    Ok(())
}
