use super::*;
fn script() -> Value {
    if scenario() == "composed" {
        return json!({"aspect_ratio":"9:16","brand":null,"style":null,"script":{
            "version":2,"title":"Lamp","scenes":[{"id":"s01","timing":{"kind":"silent","duration_ms":1200},
            "layers":[{"id":"ground","kind":"shape","shape":"rect","fill":"#222222"}]}]}});
    }
    json!({"title":"Lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"sentence_ids":["lamp-line"],"narration":["The lamp shines."]}]})
}
fn scenario() -> String {
    env::var("RW_OPINION_SCENARIO").unwrap()
}
fn answer(prompt: &str, provider: &str) -> Result<Value> {
    let data: Value = serde_json::from_str(prompt.split_once('\n').context("missing snapshot")?.1)?;
    ensure!(
        data.as_object().is_some_and(|o| o.len() == 3)
            && data["schema"] == rw_agents::opinion::snapshot_schema(&script())?
            && data["script"] == script()
            && data["brief"] == "Describe the synthetic lamp.",
        "unexpected provider input"
    );
    ensure!(
        provider == env::var("RW_OPINION_REVIEWER")?,
        "the writer received a review turn"
    );
    let marker = std::path::PathBuf::from(env::var_os("RW_OPINION_MARKER").unwrap());
    ensure!(
        env::current_dir()?.canonicalize()? != marker.parent().unwrap().canonicalize()?,
        "provider ran in film folder"
    );
    fs::write(&marker, provider)?;
    if scenario() == "composed" {
        ensure!(data["schema"]["properties"]["script"]["$ref"] == "#/$defs/filmComposition");
        return Ok(
            json!({"verdict":"revise","findings":[{"line":{"scene_id":"s01"},"issue":"Show the lamp within the scene.","severity":"suggestion"}]}),
        );
    }
    let sentence = if scenario() == "bad_target" {
        "no-such-line"
    } else {
        "lamp-line"
    };
    Ok(
        json!({"verdict":"revise","findings":[{"line":{"scene_id":"s01","sentence_id":sentence},"issue":"Name the light.","severity":"suggestion","suggested_text":"The amber lamp shines."}]}),
    )
}
pub(super) fn fixture(mode: &str) -> Result<()> {
    keys_absent()?;
    let args = env::args().collect::<Vec<_>>();
    let offline = |who: &str| scenario() == format!("signed_out_{who}");
    match mode {
        "--restricted" => emit(json!({"loggedIn":!offline("claude"),"authMethod":"claude.ai"})),
        "-p" => {
            ensure!(
                args.windows(2).any(|w| w == ["--tools", ""])
                    && args
                        .windows(2)
                        .any(|w| w == ["--mcp-config", r#"{"mcpServers":{}}"#])
                    && args.iter().any(|v| v == "--no-session-persistence"),
                "review Claude had tools or persistence"
            );
            if scenario() == "stop" {
                // Simulate a responding sign-in probe followed by a CLI wedged before reading its first snapshot.
                fs::write(env::var_os("RW_OPINION_MARKER").unwrap(), "ready")?;
                thread::sleep(Duration::from_secs(8));
                return Ok(());
            }
            let line = io::stdin()
                .lock()
                .lines()
                .next()
                .context("no review prompt")??;
            let msg: Value = serde_json::from_str(&line)?;
            let text = answer(
                msg["message"]["content"][0]["text"].as_str().unwrap(),
                "claude",
            )?;
            emit(json!({"type":"result","subtype":"success","result":text.to_string()}));
        }
        "--no-daemon" => {
            for line in io::stdin().lock().lines() {
                let m: Value = serde_json::from_str(&line?)?;
                if m.get("id").is_none() {
                    continue;
                }
                let value = match m["method"].as_str() {
                    Some("initialize") => json!({}),
                    Some("account/read") => {
                        if offline("codex") {
                            json!({"account":null})
                        } else {
                            json!({"account":{"type":"chatgpt"}})
                        }
                    }
                    Some("mcpServerStatus/list") => json!({"data":[],"nextCursor":null}),
                    Some("thread/start") => {
                        ensure!(
                            m["params"]["ephemeral"] == true
                                && m["params"]["sandbox"] == "read-only"
                                && m["params"]["approvalPolicy"] == "never"
                                && args
                                    .iter()
                                    .any(|s| s == "mcp_servers.reelwright.enabled=false")
                                && args.iter().any(|s| s == "features.shell_tool=false"),
                            "unsafe review thread"
                        );
                        json!({"thread":{"id":"fixture-review"}})
                    }
                    Some("turn/start") => {
                        ensure!(m["params"]["input"].as_array().unwrap().len() == 1);
                        let reply =
                            answer(m["params"]["input"][0]["text"].as_str().unwrap(), "codex")?;
                        emit(json!({"id":m["id"],"result":{"turn":{"id":"turn"}}}));
                        emit(
                            json!({"method":"item/completed","params":{"threadId":"fixture-review","turnId":"turn","item":{"type":"agentMessage","text":reply.to_string()}}}),
                        );
                        emit(
                            json!({"method":"turn/completed","params":{"threadId":"fixture-review","turn":{"id":"turn","status":"completed"}}}),
                        );
                        continue;
                    }
                    _ => anyhow::bail!("unexpected fixture command"),
                };
                emit(json!({"id":m["id"],"result":value}));
            }
        }
        _ => anyhow::bail!("unexpected fixture operation"),
    }
    Ok(())
}
pub(super) fn turn() -> Result<()> {
    let writer = env::args().nth(2).unwrap();
    let mode = scenario();
    let check = || {
        if mode == "stop" {
            if let Ok(age) = fs::metadata(env::var_os("RW_OPINION_MARKER").unwrap())
                .and_then(|m| m.modified())
                .and_then(|t| t.elapsed().map_err(io::Error::other))
            {
                ensure!(age < Duration::from_millis(350), "operator stopped");
            }
        }
        Ok(())
    };
    let brief = if mode == "stop" {
        "synthetic lamp ".repeat(7000)
    } else {
        "Describe the synthetic lamp.".to_owned()
    };
    let reply = rw_agents::opinion::review(&writer, &brief, &script(), check);
    if mode == "stop" {
        let age = fs::metadata(env::var_os("RW_OPINION_MARKER").unwrap())?
            .modified()?
            .elapsed()?;
        ensure!(
            age < Duration::from_secs(4),
            "Stop left the review blocked on the provider input pipe for {age:?}"
        );
    }
    if let Some(who) = mode.strip_prefix("signed_out_") {
        let e = reply.unwrap_err();
        let sign = e
            .downcast_ref::<rw_agents::session::NeedsSignIn>()
            .context("missing typed sign-in error")?;
        ensure!(sign.provider == who);
        return Ok(());
    }
    if mode == "bad_target" || mode == "stop" {
        ensure!(reply.is_err(), "expected refusal");
        return Ok(());
    }
    if mode == "composed" {
        ensure!(reply?.findings[0].line.scene_id == "s01");
    } else {
        ensure!(reply?.findings[0].line.sentence_id.as_deref() == Some("lamp-line"));
    }
    Ok(())
}
pub(super) fn acceptance() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let exe = env::current_exe()?;
    for (writer, reviewer, mode) in [
        ("claude", "codex", "ok"),
        ("claude", "codex", "composed"),
        ("codex", "claude", "ok"),
        ("claude", "codex", "signed_out_claude"),
        ("codex", "claude", "signed_out_claude"),
        ("codex", "claude", "signed_out_codex"),
        ("claude", "codex", "signed_out_codex"),
        ("claude", "codex", "bad_target"),
        ("codex", "claude", "stop"),
    ] {
        let marker = tmp.path().join(format!("{writer}-{mode}"));
        let result = Command::new(&exe)
            .arg("--second-opinion-turn")
            .arg(writer)
            .env("RW_CLAUDE_EXE", &exe)
            .env("RW_CODEX_EXE", &exe)
            .env("RW_FIXTURE_SCOPE", "second_opinion")
            .env("RW_OPINION_REVIEWER", reviewer)
            .env("RW_OPINION_SCENARIO", mode)
            .env("RW_OPINION_MARKER", &marker)
            .env("LOCALAPPDATA", tmp.path())
            .output()?;
        ensure!(
            result.status.success(),
            "review scenario {writer}/{mode}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            marker.exists() != mode.starts_with("signed_out"),
            "incorrect model call count"
        );
        println!("PASS second opinion writer={writer} reviewer={reviewer} fixture={mode}");
    }
    Ok(())
}
