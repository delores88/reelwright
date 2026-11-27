mod coordinator;
mod resume_make;
mod composition;
mod director;
mod director_recovery;
mod opinion;
mod post_text;
mod provider_limit;
mod director_edits;
mod director_native_stop;
mod restart;
mod slice3;
mod switch_draft;
mod writer_budget;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ENGINE: &str = env!("CARGO_BIN_EXE_rw-agents");

fn keys_absent() -> Result<()> {
    ensure!(
        env::var_os("OPENAI_API_KEY").is_none() && env::var_os("ANTHROPIC_API_KEY").is_none(),
        "API key inherited"
    );
    Ok(())
}

fn emit(v: Value) {
    println!("{v}");
    io::stdout().flush().unwrap();
}

fn answer(prompt: &str) -> Result<Value> {
    let inputs: Value =
        serde_json::from_str(prompt.split_once('\n').context("missing stage data")?.1)?;
    if let Some(marker) = env::var_os("RW_FIXTURE_STARTED") {
        ensure!(
            inputs["previous_script"]["title"] == "From Claude",
            "missing last good file"
        );
        fs::write(marker, b"fixture turn started")?;
        thread::sleep(Duration::from_secs(60));
    }
    Ok(
        json!({"title":if env::args().nth(1).as_deref()==Some("-p") {"From Claude"} else {
        ensure!(inputs["previous_script"]["title"]=="From Claude" && inputs["handoff"].as_str().unwrap().contains("claude"),"missing file-only handoff");"From Codex"
    },"lines":["A synthetic narration line."]}),
    )
}

fn fixture(mode: &str) -> Result<()> {
    if env::var_os("RW_FIXTURE_SWITCH_DRAFT").is_some() {
        return switch_draft::provider(mode);
    }
    if let Ok(case) = env::var("RW_FIXTURE_LIMIT_CASE") {
        return provider_limit::provider(mode, &case);
    }
    if mode == "--no-daemon" && env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("composition") {
        return composition::provider();
    }
    if env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("post_text") {
        return post_text::fixture(mode);
    }
    if env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("second_opinion") { return opinion::fixture(mode); }
    if env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("director_edits") {
        return director_edits::provider(mode);
    }
    if mode == "--no-daemon"
        && let Some(log) = env::var_os("RW_DIRECTOR_TEST_LOG")
    {
        return director::provider(log.into());
    }
    if mode == "--no-daemon"
        && let Some(log) = env::var_os("RW_DIRECTOR_RECOVERY_LOG")
    {
        return director_recovery::provider(log.into());
    }
    keys_absent()?;
    let auth = env::var("RW_FIXTURE_AUTH_STATE").unwrap_or_default();
    match mode {
        "--restricted" if auth == "not_signed_in" => emit(json!({"loggedIn":false})),
        "--restricted" => emit(json!({"loggedIn":true,"authMethod":"claude.ai"})),
        "-p" if env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("slice3") => return slice3::claude(),
        "-p" if env::var("RW_FIXTURE_SCOPE").as_deref() == Ok("scoped_claude") => {
            return restart::claude_fixture();
        }
        "-p" => {
            let mut prompt = String::new();
            io::stdin().read_to_string(&mut prompt)?;
            if auth == "expired" {
                emit(
                    json!({"type":"result","subtype":"success","is_error":true,"result":"Failed to authenticate: this login reached its time limit and cannot be renewed."}),
                );
                return Ok(());
            }
            let script = answer(&prompt)?;
            emit(json!({"type":"result","subtype":"success","result":script.to_string()}));
        }
        "--no-daemon" => {
            let mode = env::var("RW_FIXTURE_SCOPE").unwrap_or_default();
            let interactive = matches!(
                mode.as_str(),
                "extra_tool" | "ask_user" | "restart" | "slice3"
            );
            let tid = if interactive {
                "12345678-1234-1234-1234-123456789abc"
            } else {
                "fresh-fixture"
            };
            let mut turns = 0;
            for line in io::stdin().lock().lines() {
                let frame: Value = serde_json::from_str(&line?)?;
                if frame.get("id").is_none() {
                    continue;
                }
                let result = match frame["method"].as_str().unwrap() {
                    "initialize" => json!({}),
                    "account/read" if auth == "expired" => {
                        emit(
                            json!({"id":frame["id"],"error":{"code":-32001,"message":"Token expired. Sign in again."}}),
                        );
                        continue;
                    }
                    "account/read" if auth == "not_signed_in" => json!({"account":null}),
                    "account/read" => json!({"account":{"type":"chatgpt"}}),
                    "model/list" if env::var_os("RW_FIXTURE_OLD_PICKER").is_some() => {
                        emit(
                            json!({"id":frame["id"],"error":{"code":-32601,"message":"Unknown method"}}),
                        );
                        continue;
                    }
                    "model/list" => {
                        json!({"data":[{"id":"fixture-model","displayName":"Fixture model","isDefault":true,
                        "supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}],"nextCursor":null})
                    }
                    "thread/resume" if mode == "restart" || mode == "slice3" => {
                        if let Some(path) = env::var_os("RW_SLICE3_RESUME") {
                            fs::write(path, frame["params"]["threadId"].as_str().unwrap())?;
                        }
                        ensure!(
                            frame["params"]["threadId"] == tid,
                            "wrong native thread on resume"
                        );
                        json!({"thread":{"id":tid}})
                    }
                    "thread/start" => {
                        ensure!(
                            frame["params"]["ephemeral"] == !interactive
                                && frame["params"]["sandbox"] == "read-only",
                            "unsafe thread"
                        );
                        if interactive {
                            ensure!(
                                frame["params"]["config"]["mcp_servers.reelwright.enabled_tools"]
                                    == if mode == "restart" {
                                        json!(["script_format", "ask_user", "read_attachment"])
                                    } else {
                                        json!(["script_format", "ask_user"])
                                    },
                                "wrong per-thread tool list"
                            );
                        }
                        json!({"thread":{"id":tid}})
                    }
                    "mcpServerStatus/list" => {
                        let mut tools = json!({"script_format":{"name":"script_format"}});
                        if interactive {
                            tools["ask_user"] = json!({"name":"ask_user"});
                        }
                        if mode == "restart"
                            && frame["params"]["detail"] == "full"
                            && let Some(marker) = env::var_os("RW_FIXTURE_PREFLIGHT_PAUSE")
                        {
                            fs::write(marker, b"thread created, initial input pending")?;
                            thread::sleep(Duration::from_secs(30));
                        }
                        if matches!(mode.as_str(), "extra_tool" | "restart") {
                            tools["read_attachment"] = json!({"name":"read_attachment"});
                        }
                        json!({"data":[{"name":"reelwright","runtimeStatus":"connected","serverInfo":{"name":"rw-agent-mcp"},"tools":tools}],"nextCursor":null})
                    }
                    "turn/start" => {
                        if let Some(marker) = env::var_os("RW_FIXTURE_MCP_MARKER") {
                            fs::write(marker, "turn/start")?;
                        }
                        turns += 1;
                        let prompt = frame["params"]["input"][0]["text"].as_str().unwrap();
                        let text = match mode.as_str() {
                            "extra_tool" | "no_tools" => {
                                anyhow::bail!("film fixture reached an unauthorized model turn")
                            }
                            "slice3" if env::var_os("RW_SLICE3_RESUME").is_some() => {
                                if turns == 1 {
                                    slice3::hold_suggestion()?;
                                    ensure!(
                                        prompt.contains("Reelwright")
                                            && frame["params"]["input"].as_array().unwrap().len()
                                                == 1
                                    );
                                    json!({"word":"wrong","candidates":["invalid"]}).to_string()
                                } else {
                                    ensure!(prompt.contains("pronunciation validator"));
                                    json!({"word":"Reelwright","candidates":["Reel right","Reel-rite","Rheel rite","Reel wright","Reel rye-t","Ril right"]}).to_string()
                                }
                            }
                            "slice3" => {
                                ensure!(
                                    prompt.contains("Reelwright makes films")
                                        && !prompt.contains("private-note")
                                        && frame["params"]["input"].as_array().unwrap().len() == 1
                                        && frame["params"].get("model").is_none()
                                        && frame["params"].get("effort").is_none(),
                                    "unexpected cross-provider input or picker setting"
                                );
                                json!({"title":"A lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["Reelwright makes films."]}]}).to_string()
                            }
                            "restart" => {
                                let id = env::var("RW_FIXTURE_PICKED_ID")?;
                                if env::var_os("RW_FIXTURE_CONFIRM_PICKER").is_some() {
                                    ensure!(
                                        frame["params"]["model"] == "fixture-model"
                                            && frame["params"]["effort"] == "high"
                                            && prompt.contains("Behavior for this stage: proceed"),
                                        "composer choices did not reach the provider turn"
                                    );
                                }
                                let items = frame["params"]["input"]
                                    .as_array()
                                    .context("missing first input")?;
                                ensure!(
                                    items.iter().any(|item| item["text"]
                                        .as_str()
                                        .is_some_and(|text| text.contains(&id))),
                                    "missing original attachment ID"
                                );
                                json!({"title":"Recovered lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]}).to_string()
                            }
                            "ask_user" if turns == 1 => "Which lamp color?".into(),
                            "ask_user" => {
                                ensure!(prompt.contains("Amber"), "missing user's explicit answer");
                                json!({"title":"Amber lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Amber"},"narration":["The amber lamp shines."]}]}).to_string()
                            }
                            _ => answer(prompt)?.to_string(),
                        };
                        emit(json!({"id":frame["id"],"result":{"turn":{"id":"one-turn"}}}));
                        emit(
                            json!({"method":"item/completed","params":{"threadId":tid,"turnId":"one-turn","item":{"type":"agentMessage","phase":"final_answer","text":text}}}),
                        );
                        emit(
                            json!({"method":"turn/completed","params":{"threadId":tid,"turn":{"id":"one-turn","status":"completed"}}}),
                        );
                        continue;
                    }
                    _ => anyhow::bail!("unexpected method"),
                };
                emit(json!({"id":frame["id"],"result":result}));
            }
        }
        _ => anyhow::bail!("unexpected fixture argument"),
    }
    Ok(())
}

fn run(provider: &str, project: &Path) -> Result<Command> {
    let mut cmd = Command::new(ENGINE);
    cmd.arg("run")
        .arg(provider)
        .arg(env::current_exe()?)
        .arg(project)
        .env("OPENAI_API_KEY", "fixture-sentinel")
        .env("ANTHROPIC_API_KEY", "fixture-sentinel");
    Ok(cmd)
}

fn mcp_round_trip(interactive: bool, attached: bool) -> Result<()> {
    let sdk = Path::new(ENGINE).with_file_name("rw-agent-mcp.exe");
    ensure!(
        sdk.is_file(),
        "build the sibling mcp-sdk executable before running the native acceptance fixture"
    );
    let fixture = tempfile::tempdir()?;
    let mut cmd = Command::new(sdk);
    cmd.arg("mcp").env_remove("RW_ATTACHMENT_SCOPE");
    if interactive {
        cmd.arg("--question-channel").arg(fixture.path());
    }
    if attached {
        let scope = fixture.path().join("scope.json");
        fs::write(
            &scope,
            serde_json::to_vec(&json!({"project":fixture.path(),"attachments":[]}))?,
        )?;
        cmd.env("RW_ATTACHMENT_SCOPE", scope);
    }
    let mut server = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut input = server.stdin.take().unwrap();
    let mut out = io::BufReader::new(server.stdout.take().unwrap()).lines();
    for msg in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"s3-fixture","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"script_format","arguments":{}}}),
    ] {
        writeln!(input, "{msg}")?;
        input.flush()?;
        if let Some(id) = msg.get("id") {
            let reply: Value = serde_json::from_str(&out.next().context("missing reply")??)?;
            ensure!(&reply["id"] == id && reply["error"].is_null());
            if id == 1 {
                ensure!(reply["result"]["serverInfo"]["name"] == "rw-agent-mcp");
            } else if id == 2 {
                let mut names = reply["result"]["tools"]
                    .as_array()
                    .context("missing tools")?
                    .iter()
                    .map(|t| t["name"].as_str().unwrap())
                    .collect::<Vec<_>>();
                names.sort();
                let expected: &[&str] = if attached {
                    &["ask_user", "read_attachment", "script_format"]
                } else if interactive {
                    &["ask_user", "script_format"]
                } else {
                    &["script_format"]
                };
                ensure!(names == expected, "unexpected SDK tools: {names:?}");
            }
            if id == 3 {
                let schema: Value =
                    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap())?;
                let expected = if interactive {
                    rw_agents::film::writer_schema()?
                } else {
                    serde_json::from_str(rw_agents::SCRIPT_SCHEMA)?
                };
                ensure!(schema == expected);
            }
        }
    }
    drop(input);
    ensure!(server.wait()?.success());
    println!(
        "PASS official rmcp exact tool catalog and script format (interactive={interactive}, attachments={attached})"
    );
    Ok(())
}

fn film_scope_refusal() -> Result<()> {
    let project = tempfile::tempdir()?;
    fs::write(project.path().join("brief.md"), "Write about a lamp.")?;
    let marker = project.path().join("model-turn");
    for mode in ["no_tools", "extra_tool"] {
        let mut cmd = if mode == "no_tools" {
            let mut cmd = Command::new(env::current_exe()?);
            cmd.arg("--tool-free-film");
            cmd
        } else {
            let mut cmd = Command::new(ENGINE);
            cmd.args(["stage", "script", "--provider", "codex", "--project"])
                .arg(project.path());
            cmd
        };
        let result = cmd
            .env("RW_CODEX_EXE", env::current_exe()?)
            .env("LOCALAPPDATA", project.path())
            .env("RW_FIXTURE_SCOPE", mode)
            .env("RW_FIXTURE_MCP_MARKER", &marker)
            .output()?;
        ensure!(!marker.exists(), "{mode}: reached turn/start");
        let details = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success() && details.contains("MCP scope mismatch"),
            "{mode}: missing MCP refusal: {details}"
        );
        println!("PASS {mode}: effective MCP refusal before turn/start");
    }
    Ok(())
}

fn interactive_film(stale_resume: bool) -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    fs::write(root.join("brief.md"), "Choose a lamp color.")?;
    let mut stage = Command::new(ENGINE)
        .args(["stage", "script", "--provider", "codex", "--project"])
        .arg(root)
        .env("LOCALAPPDATA", root)
        .env("RW_FIXTURE_SCOPE", "ask_user")
        .env("RW_CODEX_EXE", env::current_exe()?)
        .stdout(Stdio::piped())
        .spawn()?;
    let status = root.join(".rw-script-session.json");
    let deadline = Instant::now() + Duration::from_secs(15);
    let id = loop {
        if let Ok(raw) = fs::read(&status) {
            let record: Value = serde_json::from_slice(&raw)?;
            if record["status"] == "awaiting_user" {
                break record["questions"][0]["question_id"]
                    .as_str()
                    .context("missing question ID")?
                    .to_owned();
            }
        }
        if stage.try_wait()?.is_some() || Instant::now() >= deadline {
            let _ = stage.kill();
            let result = stage.wait_with_output()?;
            anyhow::bail!(
                "interactive stage did not ask: {}",
                String::from_utf8_lossy(&result.stdout)
            );
        }
        thread::sleep(Duration::from_millis(10));
    };
    let manual = b"{\"title\":\"Manual revision\"}";
    if stale_resume {
        stage.kill()?;
        stage.wait()?;
        fs::write(root.join("script.json"), manual)?;
    }
    let routed = Command::new(ENGINE)
        .args(["answer", "--project"])
        .arg(root)
        .args(["--question-id", &id, "--answer", "Amber"])
        .env("RW_CODEX_EXE", root.join("no-provider.exe"))
        .output()?;
    if stale_resume {
        ensure!(
            !routed.status.success()
                && String::from_utf8_lossy(&routed.stdout).contains("starting script changed"),
            "stale answer resumed a provider"
        );
        let record: Value = serde_json::from_slice(&fs::read(status)?)?;
        ensure!(
            record["status"] == "conflict"
                && record["questions"][0]["answer"].is_null()
                && fs::read(root.join("script.json"))? == manual
        );
        println!(
            "PASS orphaned question refuses resume on changed script; original question and manual file preserved"
        );
        return Ok(());
    }
    ensure!(
        routed.status.success(),
        "answer command failed: {}",
        String::from_utf8_lossy(&routed.stdout)
    );
    let done = stage.wait_with_output()?;
    ensure!(
        done.status.success(),
        "interactive stage failed: {}",
        String::from_utf8_lossy(&done.stdout)
    );
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(root.join("script.json"))?)?["title"]
            == "Amber lamp"
    );
    println!(
        "PASS exact interactive tool set admitted; final question routed and answered on original Codex fixture thread"
    );
    // Return of a prior question-session receipt must also match the current script bytes.
    fs::write(root.join("script.json"), "{\"title\":\"Manual revision\"}")?;
    let retry = Command::new(ENGINE)
        .args(["stage", "script", "--provider", "codex", "--project"])
        .arg(root)
        .env("RW_CODEX_EXE", root.join("no-provider.exe"))
        .output()?;
    ensure!(
        !retry.status.success()
            && String::from_utf8_lossy(&retry.stdout)
                .contains("completed receipt no longer matches"),
        "stale completion accepted"
    );
    println!("PASS completed question receipt rejected after manual script edit");
    Ok(())
}

fn film_recovery() -> Result<()> {
    let script = json!({"title":"Lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]});
    let intended = serde_json::to_vec_pretty(&script)?;
    let original = b"{\"title\":\"Newer script\"}";
    let prior = b"{\"title\":\"Older script\"}";
    for case in [
        "legacy",
        "changed brief",
        "changed provider",
        "created script",
        "changed previous script",
        "restart before publish",
        "restart over previous revision",
        "restart after publish",
    ] {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let brief = if case == "changed brief" {
            "New brief"
        } else {
            "Original brief"
        };
        fs::write(root.join("brief.md"), brief)?;
        let mut draft = json!({"run":7,"provider":"codex","script":script,"attempts":1,"tokens":null,"brief":"Original brief"});
        if matches!(
            case,
            "changed previous script" | "restart over previous revision"
        ) {
            draft["base_script"] = json!({"sha256":format!("{:x}", Sha256::digest(prior))});
        } else if case != "legacy" {
            draft["base_script"] = json!("missing");
        }
        let conflict = !case.starts_with("restart");
        let script_path = root.join("script.json");
        if matches!(
            case,
            "legacy" | "created script" | "changed previous script"
        ) {
            fs::write(&script_path, original)?;
        } else if case == "restart after publish" {
            fs::write(&script_path, &intended)?;
        } else if case == "restart over previous revision" {
            fs::write(&script_path, prior)?;
        }
        let before = fs::read(&script_path).ok();
        let bytes = serde_json::to_vec(&draft)?;
        let pending = root.join(".rw-film-script.pending.json");
        fs::write(&pending, &bytes)?;
        let provider = if case == "changed provider" {
            "claude"
        } else {
            "codex"
        };
        let result = Command::new(ENGINE)
            .args(["stage", "script", "--provider", provider, "--project"])
            .arg(root)
            .env("RW_CODEX_EXE", root.join("no-provider.exe"))
            .env("RW_CLAUDE_EXE", root.join("no-provider.exe"))
            .output()?;
        if conflict {
            ensure!(
                fs::read(&script_path).ok() == before,
                "{case}: active script changed"
            );
            ensure!(
                !result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("draft conflict"),
                "{case}: missing conflict"
            );
            ensure!(!root.join("handoffs").exists(), "{case}: published handoff");
            let archived = fs::read_dir(root)?
                .collect::<std::io::Result<Vec<_>>>()?
                .into_iter()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with(".rw-film-script.conflict-")
                })
                .collect::<Vec<_>>();
            ensure!(
                archived.len() == 1 && fs::read(archived[0].path())? == bytes && !pending.exists(),
                "{case}: conflict not preserved independently"
            );
        } else {
            ensure!(result.status.success(), "{case}: recovery failed");
            let report: Value = serde_json::from_slice(&result.stdout)?;
            ensure!(
                report["script_sha256"] == format!("{:x}", Sha256::digest(&intended)),
                "{case}: revision missing from report"
            );
            ensure!(
                fs::read(&script_path)? == intended
                    && !pending.exists()
                    && root.join("handoffs/script-7-codex.json").is_file(),
                "{case}: incomplete recovery"
            );
        }
        println!("PASS film writer {case}");
    }
    Ok(())
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some("--detached-handoff") => {
            let bin = env::args_os().nth(2).context("expected the engine binary directory")?;
            return switch_draft::detached_answer(Path::new(&bin));
        }
        Some("--resume-make") => {
            let bin = env::args_os().nth(2).context("expected the engine binary directory")?;
            return resume_make::verify(Path::new(&bin));
        }
        Some("stage") if env::var_os("RW_FIXTURE_REPLACE_AT_ADMISSION").is_some() => {
            if let Err(e) = resume_make::replace_before_admission() {
                emit(json!({"ok":false,"code":"fixture_error","message":format!("{e:#}")}));
                return Err(e);
            }
            return Ok(());
        }
        Some("stage") if env::var_os("RW_FIXTURE_CANCEL_AFTER_PAUSE").is_some() => {
            return resume_make::cancel_after_pause().inspect_err(|e| {
                emit(json!({"ok":false,"code":"fixture_error","message":format!("{e:#}")}));
            });
        }
        Some("--switch-draft-review") => {
            let bin = env::args_os().nth(2).context("expected the writer binary directory")?;
            return switch_draft::verify(Path::new(&bin));
        }
        Some("--provider-limit-adapters") => return provider_limit::verify(),
        Some("--writer-budget") => {
            let bin = env::args_os().nth(2).context("expected the writer binary directory")?;
            return writer_budget::verify(Path::new(&bin));
        }
        Some("--composition-writer") => {
            let bin = env::args_os().nth(2).context("expected the writer binary directory")?;
            let ffmpeg = env::args_os().nth(3).context("expected the FFmpeg executable")?;
            return composition::verify(Path::new(&bin), Path::new(&ffmpeg));
        }
        Some("--post-text") => {
            let rw = env::args_os().nth(2).context("expected the path to rw.exe")?;
            return post_text::verify(Path::new(&rw));
        }
        Some("--second-opinion") => return opinion::acceptance(),
        Some("--second-opinion-turn") => return opinion::turn(),
        Some("--slice3") => return slice3::acceptance(),
        Some("--tool-free-film") => {
            return rw_agents::session::Codex {
                executable: env::current_exe()?,
                engine: env::current_exe()?,
            }
            .write_script("A lamp.", Instant::now() + Duration::from_secs(15), true)
            .map(|_| ());
        }
        Some("--director-recovery") => return director_recovery::acceptance(),
        Some("--director") => return director::acceptance(),
        Some("--director-edits") => return director_edits::acceptance(),
        Some("--director-native-stop") => return director_native_stop::verify(),
        Some("director-tool") if env::var_os("RW_FIXTURE_STOP_ACTION").is_some() => return director_native_stop::editor(),
        Some("--deferred-publish") if env::var_os("RW_FIXTURE_STOP_ACTION").is_some() => return director_native_stop::publication(),
        Some("--coordinator-contract") => {
            return coordinator::verify(Path::new(
                &env::args_os()
                    .nth(2)
                    .context("expected release binary directory")?,
            ));
        }
        Some("--protocol-version") => {
            println!(
                "{}",
                json!({"ok":true,"sidecar":"rw-motion","film_protocol":0})
            );
            return Ok(());
        }
        Some("--film-scope") => return film_scope_refusal(),
        Some("--film-recovery") => return film_recovery(),
        _ => (),
    }
    if let Some(mode) = env::args()
        .nth(1)
        .filter(|a| matches!(a.as_str(), "-p" | "--restricted" | "--no-daemon"))
    {
        return fixture(&mode);
    }
    for (interactive, attached) in [(false, false), (true, false), (true, true)] {
        mcp_round_trip(interactive, attached)?;
    }
    slice3::acceptance()?;
    opinion::acceptance()?;
    film_scope_refusal()?;
    restart::before_first_input()?;
    restart::claude_permissions()?;
    director::acceptance()?;
    director_edits::acceptance()?;
    director_native_stop::verify()?;
    director_recovery::acceptance()?;
    interactive_film(false)?;
    interactive_film(true)?;
    film_recovery()?;
    let tmp = tempfile::tempdir()?;
    let p = tmp.path();
    let stage = p.join("stage.json");
    fs::write(
        &stage,
        br#"{"brief":"Explain evaporation.","timeout_seconds":20}"#,
    )?;
    for provider in ["claude", "codex"] {
        for reason in ["expired", "not_signed_in"] {
            let response = run(provider, p)?
                .env("RW_FIXTURE_AUTH_STATE", reason)
                .output()?;
            let event: Value = serde_json::from_slice(&response.stdout)?;
            ensure!(
                !response.status.success()
                    && event
                        == json!({"ok":false,"code":"needs_sign_in","event":"NeedsSignIn","provider":provider,"reason":reason})
            );
            println!(
                "PASS legacy rw-agents run: provider={provider} event=NeedsSignIn reason={reason}, exit={}",
                response.status.code().unwrap_or(-1)
            );
        }
    }
    ensure!(run("claude", p)?.status()?.success());
    println!("PASS Claude native protocol fixture with both seeded API keys removed");
    let old = fs::read(p.join("script.json"))?;
    let handoff = fs::read(p.join("handoff.md"))?;
    let marker = p.join("turn-started");
    let mut killed = run("codex", p)?
        .env("RW_FIXTURE_STARTED", &marker)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        ensure!(
            killed.try_wait()?.is_none() && Instant::now() < deadline,
            "fixture did not start"
        );
        thread::sleep(Duration::from_millis(10));
    }
    killed.kill()?;
    killed.wait()?;
    ensure!(fs::read(p.join("script.json"))? == old && fs::read(p.join("handoff.md"))? == handoff);
    println!(
        "PASS killed an owned stage process during its provider turn; script and handoff byte-identical"
    );
    ensure!(run("codex", p)?.status()?.success());
    let done: Value = serde_json::from_slice(&fs::read(p.join("script.json"))?)?;
    ensure!(done["title"] == "From Codex");
    println!(
        "PASS fresh Codex native protocol fixture consumed both checkpoint files; both seeded API keys absent"
    );
    Ok(())
}
