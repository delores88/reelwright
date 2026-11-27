//! Native CLI protocol fixtures. Both executable overrides point to this test binary.
use super::*;

const THREAD: &str = "deaedead-1212-4121-8121-990099009900";
const UTC: &str = "2026-12-02T23:33:00Z";
const PRIVATE: &str = "fixture-upstream-support-id";
const HUMAN: &str = "Dec 2nd, 2026 4:33 PM";

fn script() -> Value {
    json!({"title":"Lamp","scenes":[{"id":"s","template":"title","params":{"title":"Lamp"},
        "narration":["The lamp shines."]}]})
}

fn count_turn() -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(env::var_os("RW_FIXTURE_LIMIT_TRACE").context("missing fixture trace")?)?;
    writeln!(f, "turn")?;
    Ok(())
}

pub(super) fn provider(mode: &str, case: &str) -> Result<()> {
    match mode {
        "--restricted" => emit(json!({"loggedIn":true,"authMethod":"claude.ai"})),
        "-p" => {
            if case == "warning" {
                let args: Vec<_> = env::args().collect();
                ensure!(
                    args.windows(2)
                        .any(|pair| pair[0] == "--resume" && pair[1] == THREAD),
                    "explicit retry must resume the original Claude thread"
                );
            }
            let mut input = String::new();
            io::stdin().lock().read_line(&mut input)?;
            ensure!(serde_json::from_str::<Value>(&input)?["type"] == "user");
            count_turn()?;
            let session = if case == "replacement" {
                "deaedead-1212-4121-8121-990099009901"
            } else {
                THREAD
            };
            emit(json!({"type":"system","subtype":"init","session_id":session}));
            if case == "question" {
                emit(json!({"type":"result","subtype":"success","result":"Which lamp color?"}));
                input.clear();
                io::stdin().lock().read_line(&mut input)?;
                let reply: Value = serde_json::from_str(&input)?;
                ensure!(
                    reply["message"]["content"][0]["text"]
                        .as_str()
                        .is_some_and(|s| s.contains("Amber"))
                );
                count_turn()?;
            }
            match case {
                "epoch" | "question" | "replacement" => emit(json!({"type":"rate_limit_event",
                    "rate_limit_info":{"status":"rejected","resetsAt":1796254380,"details":PRIVATE}})),
                "hint" => emit(json!({"type":"result","subtype":"success","is_error":true,
                    "result":format!("You've hit your usage limit. {PRIVATE}. Try again at {HUMAN}.")})),
                "warning" => {
                    emit(
                        json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1796254380}}),
                    );
                    emit(
                        json!({"type":"result","subtype":"success","is_error":false,"result":script().to_string()}),
                    );
                }
                _ => anyhow::bail!("unknown Claude fixture case"),
            }
        }
        "--no-daemon" => {
            let mut tools = json!({});
            for line in io::stdin().lock().lines() {
                let frame: Value = serde_json::from_str(&line?)?;
                if frame.get("id").is_none() {
                    continue;
                }
                let p = &frame["params"];
                let response = match frame["method"].as_str() {
                    Some("initialize") => json!({}),
                    Some("account/read") => json!({"account":{"type":"chatgpt"}}),
                    Some("thread/start" | "thread/resume") => {
                        ensure!(p["sandbox"] == "read-only");
                        ensure!((frame["method"] == "thread/resume") == (case == "retry"));
                        if case == "retry" {
                            ensure!(p["threadId"] == THREAD);
                        }
                        for tool in p["config"]["mcp_servers.reelwright.enabled_tools"]
                            .as_array()
                            .context("missing tool grant")?
                        {
                            tools[tool.as_str().context("invalid tool grant")?] =
                                json!({"name":tool});
                        }
                        json!({"thread":{"id":THREAD}})
                    }
                    Some("mcpServerStatus/list") => {
                        json!({"data":[{"name":"reelwright","runtimeStatus":"connected",
                        "serverInfo":{"name":"rw-agent-mcp"},"tools":tools}],"nextCursor":null})
                    }
                    Some("turn/start") => {
                        count_turn()?;
                        let turn = "usage-test";
                        emit(json!({"id":frame["id"],"result":{"turn":{"id":turn}}}));
                        let mut error =
                            json!({"message":PRIVATE,"codexErrorInfo":"usageLimitExceeded"});
                        if case == "date" {
                            error["data"] =
                                json!({"error":{"resets_at":"2026-12-02T16:33:00-07:00"}});
                        }
                        emit(
                            json!({"method":"error","params":{"threadId":THREAD,"turnId":turn,
                            "willRetry":case == "retry","error":error}}),
                        );
                        if case == "retry" {
                            emit(
                                json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":turn,
                                "item":{"type":"agentMessage","phase":"final_answer","text":script().to_string()}}}),
                            );
                            emit(
                                json!({"method":"turn/completed","params":{"threadId":THREAD,
                                "turn":{"id":turn,"status":"completed"}}}),
                            );
                        } else {
                            ensure!(matches!(case, "date" | "none"));
                            emit(
                                json!({"method":"turn/completed","params":{"threadId":THREAD,
                                "turn":{"id":turn,"status":"failed","error":{"message":"Turn failed"}}}}),
                            );
                        }
                        continue;
                    }
                    _ => anyhow::bail!("unexpected app-server method"),
                };
                emit(json!({"id":frame["id"],"result":response}));
            }
        }
        _ => anyhow::bail!("unexpected native fixture mode"),
    }
    Ok(())
}

fn command(film: &Path, case: &str) -> Result<Command> {
    let mock = env::current_exe()?;
    let mut cmd = Command::new(ENGINE);
    cmd.env("RW_CLAUDE_EXE", &mock)
        .env("RW_CODEX_EXE", &mock)
        .env(
            "RW_AGENT_MCP_EXE",
            Path::new(ENGINE).with_file_name("rw-agent-mcp.exe"),
        )
        .env("RW_FIXTURE_LIMIT_CASE", case)
        .env("RW_FIXTURE_LIMIT_TRACE", film.join("turns.log"))
        .env("LOCALAPPDATA", film.join("profile"));
    Ok(cmd)
}

fn host(film: &Path, provider: &str, case: &str, action: &str) -> Result<Value> {
    let mut cmd = command(film, case)?;
    if action == "stage" {
        cmd.args(["stage", "script", "--provider", provider]);
    } else {
        cmd.args(["director", action]);
    }
    let mut child = cmd
        .arg("--project")
        .arg(film)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if action == "send" {
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"request_id":"limited","provider":provider,
            "text":"Review the opening scene."})
        )?;
    }
    let out = child.wait_with_output()?;
    let stdout = String::from_utf8(out.stdout)?;
    ensure!(
        !stdout.contains(PRIVATE),
        "provider diagnostics escaped the adapter"
    );
    ensure!(out.status.success(), "host failed: {stdout}");
    let result: Value = serde_json::from_str(stdout.lines().last().context("missing result")?)?;
    ensure!(result["ok"] == true, "{result}");
    Ok(if action == "stage" {
        result
    } else {
        result["data"].clone()
    })
}

fn duplicate_answer(film: &Path) -> Result<()> {
    fs::create_dir(film)?;
    let brief = film.join("brief.md");
    fs::write(&brief, "Ask which lamp color to use.")?;
    let mut stage = command(film, "question")?
        .args(["stage", "script", "--provider", "claude", "--project"])
        .arg(film)
        .stdout(Stdio::piped())
        .spawn()?;
    let answer = |id: &str, text: &str| -> Result<std::process::Output> {
        Ok(command(film, "warning")?
            .args(["answer", "--project"])
            .arg(film)
            .args(["--question-id", id, "--answer", text])
            .output()?)
    };
    let mut id = None;
    let mut limited = Value::Null;
    for line in io::BufReader::new(stage.stdout.take().unwrap()).lines() {
        let event: Value = serde_json::from_str(&line?)?;
        if event["event"] == "NeedsAnswer" {
            let question = event["question_id"]
                .as_str()
                .context("missing question ID")?;
            let routed = answer(question, "Amber")?;
            if !routed.status.success() {
                let _ = stage.kill();
                stage.wait()?;
                anyhow::bail!(
                    "answer routing failed: {}",
                    String::from_utf8_lossy(&routed.stdout)
                );
            }
            ensure!(serde_json::from_slice::<Value>(&routed.stdout)?["status"] == "answer_routed");
            id = Some(question.to_owned());
        }
        if event["event"] == "provider_limit" {
            limited = event;
        }
    }
    ensure!(stage.wait()?.success() && limited["resets_at"] == UTC);
    let id = id.context("writer did not accept a question")?;
    let turns =
        || -> Result<usize> { Ok(fs::read_to_string(film.join("turns.log"))?.lines().count()) };
    ensure!(turns()? == 2);
    let session = film.join(".rw-script-session.json");
    let paused = fs::read(&session)?;
    for missing_brief in [false, true] {
        if missing_brief {
            fs::rename(&brief, film.join("brief-away.md"))?;
        }
        let duplicate = answer(&id, "Amber")?;
        let stdout = std::str::from_utf8(&duplicate.stdout)?;
        let replay: Value =
            serde_json::from_str(stdout.lines().last().context("empty answer response")?)?;
        ensure!(
            duplicate.status.success() && replay == limited && turns()? == 2,
            "duplicate answer returned {} after {} fixture turns; expected the saved provider_limit receipt after two turns",
            replay["status"],
            turns()?
        );
        let changed = answer(&id, "Blue")?;
        ensure!(
            !changed.status.success()
                && String::from_utf8_lossy(&changed.stdout).contains("different answer")
        );
        ensure!(
            turns()? == 2 && fs::read(&session)? == paused && !film.join("script.json").exists()
        );
    }
    fs::rename(film.join("brief-away.md"), &brief)?;
    let done = host(film, "claude", "warning", "stage")?;
    ensure!(
        done["status"] == "done"
            && done["request_id"] == limited["request_id"]
            && done["session_id"] == THREAD
            && turns()? == 3
    );
    println!(
        "PASS native writer question and limit used two fixture turns; duplicate answers replayed the same receipt with zero extra turns, conflicting answers were refused, explicit retry completed on turn three."
    );
    Ok(())
}

pub(super) fn verify() -> Result<()> {
    let root = tempfile::tempdir()?;
    for (provider, case, director, reset, hint) in [
        ("claude", "epoch", false, Some(UTC), None),
        ("claude", "hint", true, None, Some(HUMAN)),
        ("codex", "date", true, Some(UTC), None),
        ("codex", "none", false, None, None),
    ] {
        let film = root.path().join(case);
        fs::create_dir(&film)?;
        fs::write(film.join("brief.md"), "Show a lamp.")?;
        let action = if director { "send" } else { "stage" };
        let report = host(&film, provider, case, action)?;
        let session = film.join(".rw-script-session.json");
        let record = if director {
            let history = host(&film, provider, case, "history")?;
            ensure!(
                history == json!([report]),
                "Director history lost the limit receipt"
            );
            history[0].clone()
        } else {
            serde_json::from_slice(&fs::read(&session)?)?
        };
        for v in [&report, &record] {
            ensure!(
                v["provider"] == provider
                    && v["status"] == "provider_limit"
                    && v["event"] == "provider_limit"
                    && v["code"] == "usage_limit_exceeded"
                    && v.get("resets_at") == Some(&json!(reset))
                    && v.get("reset_hint") == hint.map(Value::from).as_ref()
                    && !v.to_string().contains(PRIVATE),
                "incorrect saved or returned limit: {v}"
            );
        }
        ensure!(
            fs::read_to_string(film.join("turns.log"))?.lines().count() == 1
                && !film.join("script.json").exists()
        );
        if director {
            ensure!(host(&film, provider, case, action)? == report);
            ensure!(
                fs::read_to_string(film.join("turns.log"))?.lines().count() == 1,
                "Director replay called a provider"
            );
        } else {
            let next = if provider == "claude" {
                "warning"
            } else {
                "retry"
            };
            let done = host(&film, provider, next, action)?;
            ensure!(
                done["status"] == "done"
                    && done["request_id"] == report["request_id"]
                    && done["session_id"] == THREAD
                    && fs::read_to_string(film.join("turns.log"))?.lines().count() == 2,
                "explicit retry did not resume its original writer: {done}"
            );
            let saved: Value = serde_json::from_slice(&fs::read(&session)?)?;
            ensure!(
                saved["status"] == "done"
                    && saved.get("resets_at").is_none()
                    && saved.get("code").is_none()
            );
        }
        println!(
            "PASS native {provider} {action} {case}: typed limit persisted, {}",
            if director {
                "replay did not launch a new turn"
            } else {
                "explicit retry completed on the original request"
            }
        );
    }
    duplicate_answer(&root.path().join("duplicate-answer"))?;
    bound_retry(&root.path().join("bound-retry"))
}

fn bound_retry(film: &Path) -> Result<()> {
    fs::create_dir(film)?;
    fs::write(film.join("brief.md"), "One desk lamp.")?;
    let session = film.join(".rw-script-session.json");
    let trace = film.join("turns.log");
    let retry = |provider: &str, id: &str, extra: &[&str]| -> Result<Value> {
        let out = command(film, "replacement")?
            .args(["stage", "script", "--project"])
            .arg(film)
            .args(["--provider", provider, "--resume-request", id])
            .args(extra)
            .output()?;
        let stdout = std::str::from_utf8(&out.stdout)?;
        let result: Value = serde_json::from_str(stdout.lines().last().context("missing retry receipt")?)?;
        ensure!(result["ok"] == out.status.success(), "{result}");
        Ok(result)
    };
    let stale = |result: Value| -> Result<()> {
        ensure!(result["ok"] == false && result["code"] == "stale_writer_request",
            "expected a refusal for the selected writer request, got {result}");
        Ok(())
    };

    stale(retry("claude", "1", &[])?)?;
    ensure!(!session.exists() && !trace.exists(), "an absent writer request was started");
    let original = host(film, "claude", "epoch", "stage")?;
    let first = original["request_id"].as_str().context("missing original writer ID")?;
    let paused = fs::read(&session)?;
    stale(retry("codex", first, &[])?)?;
    ensure!(retry("claude", first, &["--behavior", "proceed"])?["ok"] == false);
    ensure!(fs::read(&session)? == paused && fs::read_to_string(&trace)?.lines().count() == 1);
    ensure!(command(film, "epoch")?
        .args(["cancel", "--project"]).arg(film).args(["--request-id", first]).output()?.status.success());
    let cancelled = fs::read(&session)?;
    stale(retry("claude", first, &[])?)?;
    ensure!(fs::read(&session)? == cancelled);
    let replacement = host(film, "claude", "replacement", "stage")?;
    let second = replacement["request_id"].as_str().context("missing replacement writer ID")?;
    ensure!(second != first);
    let paused = fs::read(&session)?;
    stale(retry("claude", first, &[])?)?;
    ensure!(fs::read(&session)? == paused && fs::read_to_string(&trace)?.lines().count() == 2);
    let resumed = retry("claude", second, &[])?;
    ensure!(resumed == replacement && fs::read_to_string(&trace)?.lines().count() == 3);
    println!("PASS native locked retry refused absent, wrong-provider, cancelled and replaced requests, kept the saved options, and resumed only the selected replacement.");
    Ok(())
}
