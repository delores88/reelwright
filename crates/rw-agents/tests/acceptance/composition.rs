//! A deterministic native-provider fixture. Asset reads, poster transport,
//! validation, durable handoff and review are all real application processes.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

struct Sdk {
    child: std::process::Child,
    input: std::process::ChildStdin,
    output: io::Lines<io::BufReader<std::process::ChildStdout>>,
    next_id: u32,
}

impl Sdk {
    fn start() -> Result<Self> {
        let setting = |key: &str| -> Result<Value> {
            let prefix = format!("mcp_servers.reelwright.{key}=");
            let raw = env::args()
                .filter_map(|s| s.strip_prefix(&prefix).map(str::to_owned))
                .last()
                .context("missing writer MCP configuration")?;
            Ok(serde_json::from_str(&raw)?)
        };
        let program = setting("command")?;
        let args = setting("args")?;
        ensure!(args[1] == "--writer-channel");
        let mut child = Command::new(program.as_str().context("missing SDK path")?)
            .args(args.as_array().unwrap().iter().map(|v| v.as_str().unwrap()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut rpc = Self {
            input: child.stdin.take().unwrap(),
            output: io::BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
            next_id: 1,
        };
        let hello = rpc.call(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"writer-acceptance","version":"1"}}),
        )?;
        ensure!(hello["serverInfo"]["name"] == "rw-agent-mcp");
        writeln!(
            rpc.input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        rpc.input.flush()?;
        Ok(rpc)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(
            self.input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )?;
        self.input.flush()?;
        loop {
            let reply: Value = serde_json::from_str(&self.output.next().context("SDK closed")??)?;
            if reply.get("id").is_some() {
                ensure!(
                    reply["id"] == id && reply["error"].is_null(),
                    "SDK call failed: {reply}"
                );
                return Ok(reply["result"].clone());
            }
        }
    }
    fn tool(&mut self, name: &str, args: Value) -> Result<Value> {
        let reply = self.call("tools/call", json!({"name":name,"arguments":args}))?;
        ensure!(reply["isError"] != true, "{name}: {reply}");
        Ok(reply["content"][0].clone())
    }
    fn json(&mut self, name: &str, args: Value) -> Result<Value> {
        let content = self.tool(name, args)?;
        Ok(serde_json::from_str(
            content["text"].as_str().context("missing tool text")?,
        )?)
    }
}

pub(super) fn provider() -> Result<()> {
    let mut sdk = Sdk::start()?;
    let catalog = sdk.call("tools/list", json!({}))?;
    let mut tools = serde_json::Map::new();
    for row in catalog["tools"]
        .as_array()
        .context("missing tool catalog")?
    {
        tools.insert(row["name"].as_str().unwrap().to_owned(), row.clone());
    }
    ensure!(
        tools.contains_key("asset_poster")
            && tools.contains_key("validate_scenes")
            && !tools.contains_key("replace_composition")
            && !tools.contains_key("read_attachment")
    );
    let native = "15151515-1515-4151-8151-151515151515";
    let mut attempt = 0;
    let mut candidate = Value::Null;
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line?)?;
        if frame.get("id").is_none() {
            continue;
        }
        let result = match frame["method"].as_str().unwrap() {
            "initialize" => json!({}),
            "account/read" => json!({"account":{"type":"chatgpt"}}),
            "mcpServerStatus/list" => {
                json!({"data":[{"name":"reelwright","runtimeStatus":"connected",
                "serverInfo":{"name":"rw-agent-mcp"},"tools":tools}],"nextCursor":null})
            }
            "thread/start" => {
                ensure!(
                    frame["params"]["ephemeral"] == false
                        && frame["params"]["sandbox"] == "read-only"
                );
                json!({"thread":{"id":native}})
            }
            "turn/start" => {
                attempt += 1;
                let turn = format!("turn-{attempt}");
                emit(json!({"id":frame["id"],"result":{"turn":{"id":turn}}}));
                let prompt = frame["params"]["input"][0]["text"].as_str().unwrap();
                let mut reply;
                if let Ok(mode) = env::var("RW_FIXTURE_WRITER_BUDGET") {
                    ensure!(attempt == 1, "the slow writer unexpectedly started another turn");
                    ensure!(sdk.json("script_format", json!({}))? == rw_agents::film::composition_schema()?);
                    reply = super::writer_budget::turn(&mode, sdk.child.id())?;
                    ensure!(sdk.json("validate_scenes", json!({"draft":reply}))?["ok"] == true);
                } else if attempt == 1 {
                    ensure!(
                        prompt.contains("Use my dropped photo") && prompt.contains("asset_poster")
                    );
                    let schema = sdk.json("script_format", json!({}))?;
                    ensure!(schema == rw_agents::film::composition_schema()?);
                    for (question, choice) in [
                        ("Which aspect first?", "9:16 vertical first"),
                        ("Which title?", "Gallery"),
                    ] {
                        let answered = sdk.tool(
                            "ask_user",
                            json!({"question":question,"options":[choice],"allow_text":false}),
                        )?;
                        ensure!(
                            answered["text"] == choice,
                            "The SDK did not return the external answer: {answered}"
                        );
                    }
                    let assets = sdk.json("asset_list", json!({}))?;
                    let row = &assets["items"][0];
                    ensure!(
                        row["file"] == "assets/photo.jpg"
                            && row["kind"] == "photo"
                            && row["has_poster"] == true,
                        "missing indexed drop: {assets}"
                    );
                    let image = sdk.tool("asset_poster", json!({"id":row["id"]}))?;
                    ensure!(image["type"] == "image" && image["mimeType"] == "image/jpeg");
                    let bytes =
                        STANDARD.decode(image["data"].as_str().context("missing poster bytes")?)?;
                    ensure!(bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]));
                    let mut style = sdk.json("get_style", json!({}))?["style"].clone();
                    style["id"] = json!("gallery");
                    style["name"] = json!("Gallery");
                    style["palette"]["ink"] = json!("#F0F0EC");
                    candidate = json!({"aspect_ratio":"9:16","style":style,"brand":null,
                        "script":{"version":2,"title":"Gallery","scenes":[{"id":"opening",
                        "timing":{"kind":"silent","duration_ms":1700},"layers":[
                        {"id":"photo","kind":"photo","asset":row["id"]},{"id":"label","kind":"text",
                        "style":"title","text":"Gallery","text_animation":[{"unit":"word","direction":"in",
                        "stagger_ms":80,"duration_ms":150,"from":{"opacity":0},"to":{"opacity":1}}]}]}]}});
                    let mut missing = candidate.clone();
                    missing["script"]["scenes"][0]["layers"][0]["asset"] = json!("f".repeat(64));
                    ensure!(sdk.json("validate_scenes", json!({"draft":missing}))?["ok"] == false);
                    // Submit a real asset with a misplaced title. The coordinator
                    // must return the scene/layer repair on the same writer thread.
                    reply = candidate.clone();
                    reply["script"]["scenes"][0]["layers"][1]["transform"] =
                        json!({"x":0.9,"y":0.4,"width":0.8,"height":0.2});
                } else {
                    ensure!(
                        attempt == 2 && prompt.contains("validation error")
                            && prompt.contains("opening") && prompt.contains("label") && prompt.contains("title-safe"),
                        "same-session correction missing"
                    );
                    let checked = sdk.json("validate_scenes", json!({"draft":candidate}))?;
                    ensure!(checked["ok"] == true, "candidate refused: {checked}");
                    reply = candidate.clone();
                }
                emit(
                    json!({"method":"thread/tokenUsage/updated","params":{"threadId":native,"turnId":turn,
                    "tokenUsage":{"total":{"totalTokens":41*attempt}}}}),
                );
                emit(
                    json!({"method":"item/completed","params":{"threadId":native,"turnId":turn,
                    "item":{"type":"agentMessage","phase":"final_answer","text":reply.to_string()}}}),
                );
                emit(
                    json!({"method":"turn/completed","params":{"threadId":native,"turn":{"id":turn,"status":"completed"}}}),
                );
                continue;
            }
            other => anyhow::bail!("unexpected composition provider method {other}"),
        };
        emit(json!({"id":frame["id"],"result":result}));
    }
    drop(sdk.input);
    ensure!(sdk.child.wait()?.success());
    Ok(())
}

fn last(cmd: &mut Command) -> Result<Value> {
    last_row(cmd.output()?)
}

fn last_row(output: std::process::Output) -> Result<Value> {
    let out = String::from_utf8(output.stdout)?;
    let line = out.lines().last().context("no composition result")?;
    ensure!(
        output.status.success(),
        "{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_str(line)?)
}

pub(super) fn verify(bin: &Path, ffmpeg: &Path) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let film = temp.path().join("new gallery");
    let assets = film.join("assets");
    fs::create_dir_all(&assets)?;
    let brief = "Use my dropped photo in a vertical silent gallery film. Animate the title.";
    fs::write(film.join("brief.md"), brief)?;
    fs::write(
        assets.join("photo.jpg"),
        include_bytes!("../../mcp-sdk/tests/pixel.jpg"),
    )?;
    let configure = |name: &str| -> Result<Command> {
        let mut cmd = Command::new(bin.join(name));
        cmd.env("LOCALAPPDATA", temp.path().join("local"))
            .env("RW_FIXTURE_SCOPE", "composition")
            .env("RW_CODEX_EXE", env::current_exe()?)
            .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"));
        Ok(cmd)
    };
    let mut make = configure("rw.exe")?;
    let mut child = make
        .args(["film", "make"])
        .arg(&film)
        .args(["--provider", "codex", "--review-script", "stop", "--agents"])
        .arg(bin.join("rw-agents.exe"))
        .arg("--ffmpeg")
        .arg(ffmpeg)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut review = Value::Null;
    let mut answered = 0;
    for line in io::BufReader::new(child.stdout.take().unwrap()).lines() {
        let row: Value = serde_json::from_str(&line?)?;
        if row["event"] == "NeedsAnswer" {
            let id = row["question_id"].as_str().context("missing question id")?;
            let answer = row["options"][0]
                .as_str()
                .context("missing fixture option")?;
            let routed = last(
                configure("rw-agents.exe")?
                    .args(["answer", "--project"])
                    .arg(&film)
                    .args(["--question-id", id, "--answer", answer]),
            )?;
            ensure!(routed["status"] == "answer_routed" && routed["question_id"] == id);
            answered += 1;
        }
        review = row;
    }
    ensure!(
        child.wait()?.success(),
        "The fixture writer stopped after {answered} answers: {review}"
    );
    ensure!(answered == 2, "Duplicate or missing SDK questions.");
    ensure!(
        review["status"] == "awaiting_review" && review["draft"]["aspect_ratio"] == "9:16",
        "{review}"
    );
    let report = &review["writer"];
    ensure!(report["status"] == "draft_ready" && report["attempts"] == 2 && report["tokens"] == 82);
    let handoff = film.join(report["draft_file"].as_str().context("missing handoff")?);
    let bytes = fs::read(&handoff)?;
    let saved: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        saved["draft"] == review["draft"]
            && saved["brief_sha256"] == hex::encode(Sha256::digest(brief))
            && report["draft_sha256"] == hex::encode(Sha256::digest(&bytes))
    );
    ensure!(
        !film.join("script.json").exists()
            && !film.join("film.json").exists()
            && !film.join("style.json").exists()
            && !film.join("brand.json").exists(),
        "writer changed the approved film"
    );
    let mut replay = configure("rw-agents.exe")?;
    replay
        .args(["stage", "script", "--provider", "codex", "--project"])
        .arg(&film)
        .arg("--composition-base")
        .arg(saved["base_revision"].as_str().unwrap())
        .env("RW_CODEX_EXE", temp.path().join("unavailable-provider.exe"));
    ensure!(
        last(&mut replay)? == *report,
        "unanswered completed draft did not replay"
    );
    // The producer's next message travels through an actual Director send,
    // the same SDK stdio server the host admits, and the native editor.
    let mut director = configure("rw-agents.exe")?
        .args(["director", "send", "--project"])
        .arg(&film)
        .arg("--draft-revision")
        .arg(
            review["draft_revision"]
                .as_str()
                .context("Missing displayed draft revision.")?,
        )
        .env("RW_FIXTURE_SCOPE", "director_edits")
        .env("RW_FIXTURE_EDITOR_HOME", bin)
        .env("RW_FIXTURE_PENDING_DIRECTOR", "1")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    serde_json::to_writer(
        director.stdin.take().unwrap(),
        &json!({"request_id":"retitle-proposal",
        "provider":"codex","mode":"manual","options":{"behavior":"proceed"},"text":super::director_edits::RETITLE}),
    )?;
    let mut notifications = Vec::new();
    let mut turn = Value::Null;
    for line in io::BufReader::new(director.stdout.take().unwrap()).lines() {
        let row: Value = serde_json::from_str(&line?)?;
        if row["event"] == "NeedsAnswer" {
            ensure!(row["target"]["command"] == "revise_pending_draft", "{row}");
            let mut answer = configure("rw-agents.exe")?.args(["director", "answer", "--project"]).arg(&film)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
            serde_json::to_writer(answer.stdin.take().unwrap(), &json!({"request_id":"retitle-proposal",
                "question_id":row["question_id"],"answer":"Apply this edit"}))?;
            ensure!(last_row(answer.wait_with_output()?)?["ok"] == true);
        } else if row["event"] == "director_edit_result" {
            notifications.push(row);
        } else if row.get("ok").is_some() {
            turn = row;
        }
    }
    let exit = director.wait_with_output()?;
    ensure!(exit.status.success(), "{}", String::from_utf8_lossy(&exit.stderr));
    let questions = turn["data"]["questions"].as_array().context("Missing confirmed edit attempts")?;
    ensure!(questions.len() == 3 && notifications.len() == 3,
        "{} confirmations, {} live editor outcomes; expected one result for each approved attempt", questions.len(), notifications.len());
    for (i, (question, event)) in questions.iter().zip(notifications.iter()).enumerate() {
        ensure!(event["question_id"] == question["id"] && event["result"] == question["result"], "{event}");
        let result = &question["result"];
        if i < 2 {
            let reason = ["Choose a path under /script", "Write one complete sentence"][i];
            ensure!(result["status"] == "refused" && result["message"].as_str().is_some_and(|s| s.contains(reason)), "{result}");
        } else {
            ensure!(result["status"] == "applied", "{result}");
        }
    }
    let history = last(configure("rw-agents.exe")?.args(["director","history","--project"]).arg(&film))?;
    ensure!(history["data"].as_array().is_some_and(|rows| rows.iter().any(|t|
        t["request_id"] == "retitle-proposal" && t["questions"] == turn["data"]["questions"])), "Lost per-question editor outcomes");
    println!("PASS three authorized attempts: two exact native refusals and one applied draft revision reached their own cards live and in history");
    let revised = last(
        configure("rw.exe")?
            .args(["film", "review"])
            .arg(&film)
            .args(["--stage", "script"]),
    )?;
    ensure!(
        turn["ok"] == true
            && turn["data"]["status"] == "done"
            && turn["data"]["edits"]
                .as_array()
                .is_some_and(|edits| edits.len() == 1)
            && turn["data"]["edits"][0]["command"] == "revise_pending_draft"
            && turn["data"]["edits"][0]["draft_revision"] == revised["draft_revision"],
        "{turn}"
    );
    let mut expected = review["draft"].clone();
    expected["script"]["title"] = json!("Window Light");
    ensure!(
        revised["status"] == "awaiting_review"
            && revised["draft"] == expected
            && revised["draft_revision"] != review["draft_revision"],
        "{revised}"
    );
    ensure!(
        fs::read(&handoff)? == bytes
            && [
                "script.json",
                "film.json",
                "design/style.json",
                "design/brand.json"
            ]
            .iter()
            .all(|file| !film.join(file).exists()),
        "Revising a proposal published or replaced writer inputs."
    );
    println!("PASS native Director send, SDK draft revision, and reviewed unpublished title");
    fs::write(&handoff, b"{}")?;
    let damaged = replay.output()?;
    ensure!(
        !damaged.status.success()
            && String::from_utf8_lossy(&damaged.stdout).contains("draft differs"),
        "modified handoff accepted"
    );
    println!(
        "PASS composed film make, actual SDK poster, project validation and repair, review-only handoff, exact replay and tamper refusal"
    );
    Ok(())
}
