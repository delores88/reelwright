//! The real writer stage establishes local consent. The post command must resume that exact
//! conversation with only the selected text fields and without the writer's tools or attachments.
use super::*;

const REQUEST: &str = r#"{"youtube":["title","tags"],"linkedin":["description","hashtags"]}"#;
const FOREIGN: &str = "cccccccc-1234-4321-9012-123456789abc";

fn reply(items: &Value) -> Result<Value> {
    let items = items.as_array().context("missing provider input")?;
    ensure!(
        items.len() == 1 && items[0]["type"] == "text",
        "unexpected attachment or input type"
    );
    let prompt = items[0]["text"].as_str().context("missing prompt")?;
    let (_, data) = prompt
        .split_once("Quoted inputs: ")
        .context("missing post prompt")?;
    let inputs: Value = serde_json::from_str(data)?;
    let destinations = &inputs["destinations"];
    ensure!(destinations.as_object().is_some_and(|rows| rows.len() == 2));
    ensure!(destinations["youtube"]["fields"] == json!(["title", "tags"]));
    ensure!(destinations["linkedin"]["fields"] == json!(["description", "hashtags"]));
    ensure!(
        destinations["youtube"]["style"]
            .as_str()
            .is_some_and(|s| s.contains("searchable"))
    );
    ensure!(
        destinations["linkedin"]["style"]
            .as_str()
            .is_some_and(|s| s.contains("professional"))
    );
    ensure!(inputs["film"]["scenes"][0]["template"] == "title");
    Ok(
        json!({"youtube":{"title":"How the lamp works","tags":["lamp","optics"]},
        "linkedin":{"description":"A closer look at the lamp.","hashtags":["#Optics"]}}),
    )
}

pub(super) fn fixture(mode: &str) -> Result<()> {
    keys_absent()?;
    fs::write(
        env::var_os("RW_POST_PROBE").context("missing launch marker")?,
        mode,
    )?;
    let writer = env::var("RW_POST_WRITER")?;
    let returned = if env::var_os("RW_POST_FOREIGN").is_some() {
        FOREIGN
    } else {
        &writer
    };
    let args = env::args().collect::<Vec<_>>();
    match mode {
        "--restricted" => emit(json!({"loggedIn":true,"authMethod":"claude.ai"})),
        "-p" => {
            let flag = |name: &str| {
                args.windows(2)
                    .find(|w| w[0] == name)
                    .map(|w| w[1].as_str())
            };
            ensure!(
                flag("--resume") == Some(&writer),
                "Claude did not resume the writer"
            );
            ensure!(flag("--tools") == Some("") && flag("--allowedTools") == Some(""));
            ensure!(
                args.iter().any(|a| a == "--strict-mcp-config")
                    && flag("--mcp-config") == Some(r#"{"mcpServers":{}}"#)
            );
            let first = io::stdin()
                .lock()
                .lines()
                .next()
                .context("missing Claude turn")??;
            let msg: Value = serde_json::from_str(&first)?;
            let output = reply(&msg["message"]["content"])?;
            emit(
                json!({"type":"result","subtype":"success","session_id":returned,"result":output.to_string()}),
            );
        }
        "--no-daemon" => {
            ensure!(
                args.iter()
                    .any(|a| a == "mcp_servers.reelwright.enabled=false")
                    && args.iter().any(|a| a == "features.shell_tool=false")
                    && args.iter().any(|a| a == "web_search=\"disabled\"")
            );
            let mut resumed = false;
            for line in io::stdin().lock().lines() {
                let event: Value = serde_json::from_str(&line?)?;
                if event.get("id").is_none() {
                    continue;
                }
                let params = &event["params"];
                let out = match event["method"].as_str() {
                    Some("initialize") => json!({}),
                    Some("account/read") => json!({"account":{"type":"chatgpt"}}),
                    Some("mcpServerStatus/list") if params["threadId"].is_null() => {
                        json!({"data":[{"name":"fixture"}],"nextCursor":null})
                    }
                    Some("mcpServerStatus/list") => {
                        ensure!(resumed && params["threadId"] == writer);
                        json!({"data":[],"nextCursor":null})
                    }
                    Some("thread/resume") => {
                        ensure!(
                            params["threadId"] == writer
                                && params["config"]["mcp_servers.fixture.enabled"] == false
                                && params["sandbox"] == "read-only"
                                && params["approvalPolicy"] == "never"
                        );
                        resumed = true;
                        json!({"thread":{"id":returned}})
                    }
                    Some("turn/start") => {
                        ensure!(resumed && params["threadId"] == writer && returned == writer);
                        let output = reply(&params["input"])?;
                        emit(json!({"id":event["id"],"result":{"turn":{"id":"post"}}}));
                        emit(
                            json!({"method":"item/completed","params":{"threadId":writer,"turnId":"post",
                            "item":{"type":"agentMessage","text":output.to_string()}}}),
                        );
                        emit(
                            json!({"method":"turn/completed","params":{"threadId":writer,
                            "turn":{"id":"post","status":"completed"}}}),
                        );
                        continue;
                    }
                    other => anyhow::bail!("unexpected post request {other:?}"),
                };
                emit(json!({"id":event["id"],"result":out}));
            }
        }
        _ => anyhow::bail!("unexpected provider mode {mode}"),
    }
    Ok(())
}

fn terminal(cmd: &mut Command, success: bool) -> Result<Value> {
    let output = cmd.output()?;
    let stdout = std::str::from_utf8(&output.stdout)?;
    ensure!(
        output.status.success() == success,
        "{stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_str(
        stdout.lines().last().context("missing CLI result")?,
    )?)
}

pub(super) fn verify(rw: &Path) -> Result<()> {
    let rw = rw.canonicalize()?;
    let provider_exe = env::current_exe()?;
    for provider in ["claude", "codex"] {
        let temp = tempfile::tempdir()?;
        let project = temp.path().join("film");
        fs::create_dir(&project)?;
        fs::write(
            project.join("brief.md"),
            "Explain how Reelwright makes films.",
        )?;
        let command = |path: &Path| {
            let mut c = Command::new(path);
            c.env("LOCALAPPDATA", temp.path())
                .env("RW_CLAUDE_EXE", &provider_exe)
                .env("RW_CODEX_EXE", &provider_exe)
                .env("RW_AGENT_MCP_EXE", &provider_exe)
                .stdin(Stdio::null());
            c
        };
        let mut write = command(Path::new(ENGINE));
        write
            .args(["stage", "script", "--project"])
            .arg(&project)
            .args(["--provider", provider]);
        if provider == "claude" {
            let note = temp.path().join("lamp.txt");
            fs::write(&note, "A selected lamp.")?;
            write
                .env("RW_FIXTURE_SCOPE", "scoped_claude")
                .arg("--attach")
                .arg(note);
        } else {
            write.env("RW_FIXTURE_SCOPE", "slice3");
        }
        ensure!(terminal(&mut write, true)?["status"] == "done");
        let record_path = project.join(".rw-script-session.json");
        let original = fs::read(&record_path)?;
        let mut record: Value = serde_json::from_slice(&original)?;
        let writer = record["session_id"]
            .as_str()
            .context("writer did not bind a session")?
            .to_owned();
        let marker = temp.path().join("post-provider-started");
        let post = || {
            let mut cmd = command(&rw);
            cmd.args(["film", "post-text"])
                .arg(&project)
                .args(["--destinations", REQUEST])
                .env("RW_FIXTURE_SCOPE", "post_text")
                .env("RW_POST_PROBE", &marker)
                .env("RW_POST_WRITER", &writer);
            cmd
        };
        let result = terminal(&mut post(), true)?;
        ensure!(marker.exists() && result["ok"] == true && result["provider"] == provider);
        ensure!(result["writer_request_id"] == record["run"].to_string());
        ensure!(
            result["destinations"]
                == json!({
                    "youtube":{"title":"How the lamp works","tags":["lamp","optics"],"post_text":"","credits":[]},
                    "linkedin":{"description":"A closer look at the lamp.","hashtags":["#Optics"],
                        "post_text":"A closer look at the lamp.\n\n#Optics","credits":[]}
                })
        );
        let changed = terminal(post().env("RW_POST_FOREIGN", "1"), false)?;
        ensure!(
            changed["message"].as_str().is_some_and(
                |s| s.contains("different session") || s.contains("writer session changed")
            ),
            "{changed}"
        );
        ensure!(
            fs::read(&record_path)? == original,
            "post changed the writer record"
        );
        fs::remove_file(&marker)?;
        record["session_id"] = json!(FOREIGN);
        fs::write(&record_path, serde_json::to_vec(&record)?)?;
        let refused = terminal(&mut post(), false)?;
        ensure!(
            refused["message"]
                .as_str()
                .is_some_and(|s| s.contains("session differs from the local run"))
                && !marker.exists(),
            "modified portable session started a provider: {refused}"
        );
        println!(
            "PASS {provider}: locally bound writer resumed, selected fields and tool scope verified, foreign provider reply and changed portable session refused"
        );
    }
    Ok(())
}
