//! Native Director round trip. Only the remote providers are substituted. Their
//! fixture executables drive the host-supplied MCP server over real stdio.
use super::{ENGINE, emit, keys_absent};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const THREAD: &str = "bf6cccb9-95f5-43e7-9f9f-02924e4720d5";
const ORIGINAL: &str = "The lamp shines.";
const REVISED: &str = "The lamp glows.";
const TURN: &str = "native-edit-1";
const REQUEST: &str = "director-acceptance";
const QUOTA_EDIT: &str = "Remove the unused notes and pan the narration before the quota fixture.";
const QUOTA_IMPORT: &str = "Import the selected notes before the quota fixture.";
const NOTES: &str = "These notes were selected for the film.";
pub(super) const RETITLE: &str =
    "Change the pending film title to Window Light and leave the draft for review.";

fn sdk_path() -> PathBuf {
    Path::new(ENGINE).with_file_name("rw-agent-mcp.exe")
}

struct Mcp {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u32,
    attached: bool,
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Mcp {
    fn open(exe: &Path, args: &[String], attachment_scope: Option<&str>) -> Result<Self> {
        let selected = env::var_os("RW_FIXTURE_EDITOR_HOME")
            .map(PathBuf::from)
            .map(|dir| dir.join("rw-agent-mcp.exe"))
            .unwrap_or_else(sdk_path);
        ensure!(
            exe.canonicalize()? == selected.canonicalize()?,
            "host selected a different MCP executable"
        );
        let mut command = Command::new(exe);
        if let Some(scope) = attachment_scope {
            command.env("RW_ATTACHMENT_SCOPE", scope);
        }
        let mut process = command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let mut m = Self {
            process,
            input,
            output,
            next: 0,
            attached: attachment_scope.is_some(),
        };
        let hello = m.rpc(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"rw-native-edit-fixture","version":"1"}}),
        )?;
        ensure!(hello["result"]["serverInfo"]["name"] == "rw-agent-mcp");
        m.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(m)
    }

    fn send(&mut self, msg: &Value) -> Result<()> {
        writeln!(self.input, "{msg}")?;
        self.input.flush()?;
        Ok(())
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        self.send(&json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params}))?;
        loop {
            let mut line = String::new();
            ensure!(
                self.output.read_line(&mut line)? > 0,
                "MCP closed while waiting for {method}"
            );
            let reply: Value = serde_json::from_str(&line)?;
            if reply.get("id").is_none() {
                continue;
            }
            ensure!(reply["id"] == self.next, "MCP response ID changed");
            return Ok(reply);
        }
    }

    fn inventory(&mut self) -> Result<Value> {
        let result = self.rpc("tools/list", json!({}))?;
        let tools = result["result"]["tools"]
            .as_array()
            .context("missing actual SDK tools")?;
        let mut named = serde_json::Map::new();
        for tool in tools {
            let name = tool["name"].as_str().context("SDK tool has no name")?;
            ensure!(
                named.insert(name.to_owned(), tool.clone()).is_none(),
                "duplicate tool"
            );
        }
        Ok(Value::Object(named))
    }

    fn director_inventory(&mut self) -> Result<Value> {
        let names = self.inventory()?;
        let scoped = env::var_os("RW_FIXTURE_PENDING_DIRECTOR").is_some();
        let commands = rw_agents::session::director_tools::COMMANDS
            .iter()
            .copied()
            .filter(|name| !scoped || rw_agents::session::director_tools::draft_command(name));
        let expected = ["ask_user", "script_format"]
            .into_iter()
            .chain(self.attached.then_some("read_attachment"))
            .chain(commands)
            .collect::<BTreeSet<_>>();
        let present = names
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        ensure!(
            present == expected,
            "wrong Director MCP inventory: {present:?}"
        );
        Ok(names)
    }

    fn raw_call(&mut self, name: &str, args: Value) -> Result<Value> {
        self.rpc("tools/call", json!({"name":name,"arguments":args}))
    }

    fn native(&mut self, name: &str, args: Value) -> Result<Value> {
        let frame = self.raw_call(name, args)?;
        ensure!(
            frame["error"].is_null() && frame["result"]["isError"] != true,
            "tool {name}: {frame}"
        );
        Ok(serde_json::from_str(
            frame["result"]["content"][0]["text"]
                .as_str()
                .context("missing native reply")?,
        )?)
    }

    fn unavailable(&mut self, name: &str, args: Value) -> Result<()> {
        let reply = self.raw_call(name, args)?;
        ensure!(
            reply["error"].is_object() || reply["result"]["isError"] == true,
            "SDK accepted a tool out of scope: {name}"
        );
        Ok(())
    }

    fn exercise(&mut self) -> Result<()> {
        let state = self.native("film_state", json!({"scene_id":"s01"}))?;
        ensure!(
            state["ok"] == true && state["data"]["scene"]["narration"][0] == ORIGINAL,
            "invalid state read: {state}"
        );
        let revision = state["revision"].clone();
        let id = state["data"]["scene"]["sentence_ids"][0]
            .as_str()
            .context("missing stable sentence id")?;
        let args =
            json!({"scene_id":"s01","sentence_id":id,"text":REVISED,"reviewed_revision":revision});
        self.unavailable("approve_stage", json!({"stage":"script"}))?;
        let mut forged = args.clone();
        forged["confirmed"] = json!(true);
        self.unavailable("set_sentence_text", forged)?;
        let first = self.native("set_sentence_text", args.clone())?;
        ensure!(
            first["ok"] == false && first["code"] == "user_declined",
            "declined request: {first}"
        );
        let history = self.native("film_history", json!({}))?;
        ensure!(
            history["data"]["total"] == 0 && history["revision"] == revision,
            "decline modified history"
        );
        let second = self.native("set_sentence_text", args.clone())?;
        ensure!(
            second["ok"] == true
                && second["changed"] == true
                && second["entry"]["actor"] == "director",
            "accepted request: {second}"
        );
        let stale = self.native("set_sentence_text", args)?;
        ensure!(
            stale["ok"] == false && stale["code"] == "stale_revision",
            "stale receipt: {stale}"
        );
        let after = self.native("film_state", json!({"scene_id":"s01"}))?;
        ensure!(
            after["data"]["scene"]["narration"][0] == REVISED
                && after["revision"] == second["revision"]
        );
        let history = self.native("film_history", json!({}))?;
        ensure!(
            history["data"]["total"] == 1 && history["data"]["entries"][0]["actor"] == "director"
        );
        Ok(())
    }

    /// S10 review (P1): the window switches Auto -> Manual between two edits of
    /// one running turn. The first edit applies without a question; the second
    /// must ask, and the user keeps the film unchanged.
    fn exercise_switch(&mut self, signals: &Path) -> Result<()> {
        let state = self.native("film_state", json!({"scene_id":"s01"}))?;
        let id = state["data"]["scene"]["sentence_ids"][0]
            .as_str()
            .context("missing stable sentence id")?
            .to_owned();
        let first = self.native(
            "set_sentence_text",
            json!({"scene_id":"s01","sentence_id":id,"text":REVISED,"reviewed_revision":state["revision"]}),
        )?;
        ensure!(
            first["ok"] == true && first["changed"] == true,
            "Auto edit before the switch: {first}"
        );
        fs::write(signals.join("first-edit"), b"done")?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !signals.join("switched").exists() {
            ensure!(Instant::now() < deadline, "the host never switched modes");
            thread::sleep(Duration::from_millis(20));
        }
        let view = self.native("film_state", json!({}))?;
        ensure!(
            view["data"]["manual"] == true,
            "reads after the switch report Manual: {view}"
        );
        let second = self.native(
            "set_sentence_text",
            json!({"scene_id":"s01","sentence_id":id,"text":DIMMED,"reviewed_revision":view["revision"]}),
        )?;
        ensure!(
            second["ok"] == false && second["code"] == "user_declined",
            "Manual edit after the switch: {second}"
        );
        Ok(())
    }
}

const DIMMED: &str = "The lamp dims.";

fn arguments(value: &Value) -> Result<Vec<String>> {
    let args: Vec<String> = serde_json::from_value(value.clone())?;
    let role = if env::var_os("RW_FIXTURE_PENDING_DIRECTOR").is_some() {
        "--draft-director-channel"
    } else {
        "--director-channel"
    };
    ensure!(
        args.len() == 3 && args[0] == "mcp" && args[1] == role,
        "wrong SDK invocation"
    );
    Ok(args)
}

pub(super) fn provider(mode: &str) -> Result<()> {
    keys_absent()?;
    match mode {
        "--restricted" => {
            emit(json!({"loggedIn":true,"authMethod":"claude.ai"}));
            Ok(())
        }
        "-p" => {
            let args = env::args().collect::<Vec<_>>();
            let flag = |k: &str| {
                args.windows(2)
                    .find(|v| v[0] == k)
                    .map(|p| p[1].as_str())
                    .context("missing Claude flag")
            };
            let cfg: Value = serde_json::from_str(flag("--mcp-config")?)?;
            let server = &cfg["mcpServers"]["reelwright"];
            ensure!(flag("--tools")?.is_empty() && flag("--permission-mode")? == "dontAsk");
            let line = io::stdin()
                .lock()
                .lines()
                .next()
                .context("missing Claude turn")??;
            let turn: Value = serde_json::from_str(&line)?;
            ensure!(turn["type"] == "user");
            emit(
                json!({"type":"system","subtype":"init","session_id":THREAD,"model":"fixture-model"}),
            );
            let mut m = Mcp::open(
                Path::new(server["command"].as_str().context("missing Claude SDK")?),
                &arguments(&server["args"])?,
                server["env"]["RW_ATTACHMENT_SCOPE"].as_str(),
            )?;
            let inventory = m.director_inventory()?;
            let expected = inventory
                .as_object()
                .unwrap()
                .keys()
                .map(|t| format!("mcp__reelwright__{t}"))
                .collect::<BTreeSet<_>>();
            ensure!(
                flag("--allowedTools")?
                    .split(',')
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
                    == expected
            );
            m.exercise()?;
            emit(
                json!({"type":"result","subtype":"success","session_id":THREAD,"result":"The line now reads as reviewed."}),
            );
            Ok(())
        }
        "--no-daemon" => codex(),
        _ => bail!("unexpected fixture executable mode"),
    }
}

fn codex() -> Result<()> {
    let mut mcp = None;
    let mut data = json!([]);
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        let p = &msg["params"];
        let value = match msg["method"].as_str().context("missing Codex RPC method")? {
            "initialize" => json!({}),
            "initialized" => continue,
            "account/read" => {
                ensure!(p["refreshToken"] == false);
                json!({"account":{"type":"chatgpt"}})
            }
            "mcpServerStatus/list" => json!({"data":data,"nextCursor":null}),
            "thread/start" => {
                ensure!(p["sandbox"] == "read-only" && p["approvalPolicy"] == "never");
                let cfg = &p["config"];
                let mut server = Mcp::open(
                    Path::new(
                        cfg["mcp_servers.reelwright.command"]
                            .as_str()
                            .context("missing Codex SDK")?,
                    ),
                    &arguments(&cfg["mcp_servers.reelwright.args"])?,
                    cfg["mcp_servers.reelwright.env"]["RW_ATTACHMENT_SCOPE"].as_str(),
                )?;
                let tools = server.director_inventory()?;
                let configured: Vec<String> =
                    serde_json::from_value(cfg["mcp_servers.reelwright.enabled_tools"].clone())?;
                ensure!(
                    configured.iter().collect::<BTreeSet<_>>()
                        == tools.as_object().unwrap().keys().collect::<BTreeSet<_>>()
                );
                data = json!([{"name":"reelwright","runtimeStatus":"connected","serverInfo":{"name":"rw-agent-mcp"},"tools":tools}]);
                mcp = Some(server);
                json!({"thread":{"id":THREAD},"model":"fixture-model"})
            }
            "turn/start" => {
                ensure!(p["threadId"] == THREAD);
                emit(json!({"id":msg["id"],"result":{"turn":{"id":TURN}}}));
                let server = mcp.as_mut().context("missing admitted MCP")?;
                let retitle = env::var_os("RW_FIXTURE_PENDING_DIRECTOR").is_some();
                if retitle {
                    let prompt = p["input"][0]["text"]
                        .as_str()
                        .context("Missing Director prompt.")?;
                    let state = server.native("film_state", json!({"view":"pending"}))?;
                    ensure!(
                        state["ok"] == true && state["data"]["pending_draft"] == true,
                        "{state}"
                    );
                    let displayed = state["draft_revision"]
                        .as_str()
                        .context("Missing displayed draft revision.")?;
                    ensure!(
                        prompt.contains(RETITLE) && prompt.contains(displayed),
                        "The Director did not receive the requested title and the user's reviewed draft revision."
                    );
                    let edit = |revision: &Value, title: &str| {
                        json!({"reviewed_draft_revision":revision,
                        "edits":[{"op":"replace","path":"/script/title","value":title}]})
                    };
                    let wrong = server.native(
                        "revise_pending_draft",
                        edit(&json!("f".repeat(64)), "Wrong revision"),
                    )?;
                    ensure!(
                        wrong["ok"] == false && wrong["code"] == "stale_draft_revision",
                        "{wrong}"
                    );
                    server.unavailable(
                        "set_format",
                        json!({"reviewed_revision":state["revision"],"aspect_ratio":"4:5"}),
                    )?;
                    // Replay the two distinct invalid proposals seen during the launch-film edit.
                    let bad_path = server.native("revise_pending_draft", json!({
                        "reviewed_draft_revision":displayed, "edits":[
                            {"op":"replace","path":"/scenes/0/narration/0","value":"Make it clear."}
                        ]}))?;
                    ensure!(bad_path["code"] == "invalid_draft" && bad_path["message"].as_str()
                        .is_some_and(|s| s.contains("Choose a path under /script")), "{bad_path}");
                    let bad_line = server.native("revise_pending_draft", json!({
                        "reviewed_draft_revision":displayed, "edits":[
                            {"op":"replace","path":"/script/scenes/0/timing","value":{"kind":"narration"}},
                            {"op":"add","path":"/script/scenes/0/sentence_ids","value":["n1"]},
                            {"op":"add","path":"/script/scenes/0/narration","value":["Reelwright. The film studio that listens."]}
                        ]}))?;
                    ensure!(bad_line["code"] == "invalid_draft" && bad_line["message"].as_str()
                        .is_some_and(|s| s.contains("Write one complete sentence")), "{bad_line}");
                    let changed = server.native(
                        "revise_pending_draft",
                        edit(&state["draft_revision"], "Window Light"),
                    )?;
                    ensure!(
                        changed["ok"] == true
                            && changed["changed"] == true
                            && changed["draft_revision"] != state["draft_revision"],
                        "{changed}"
                    );
                    let next = server.native(
                        "revise_pending_draft",
                        edit(&changed["draft_revision"], "Unreviewed version"),
                    )?;
                    ensure!(
                        next["ok"] == false && next["code"] == "stale_draft_revision",
                        "{next}"
                    );
                } else if let Some(action) = p["input"][0]["text"].as_str()
                    .and_then(|text| text.lines().find(|line| matches!(*line, QUOTA_EDIT | QUOTA_IMPORT)))
                {
                    use sha2::{Digest, Sha256};
                    let mut revision = server.native("film_state", json!({}))?["revision"].clone();
                    let commands: &[&str] = if action == QUOTA_IMPORT { &["asset_add"] }
                        else { &["set_mix", "set_mix", "asset_remove", "asset_remove"] };
                    for &command in commands {
                        let mut args = match command {
                            "asset_add" => json!({"attachment_id":format!("{:x}", Sha256::digest(NOTES.as_bytes()))}),
                            "set_mix" => json!({"settings":{"narration":{"pan":0.5}}}),
                            _ => json!({"file":"assets/notes.txt","expected_id":format!("{:x}", Sha256::digest(b"unused"))}),
                        };
                        args["reviewed_revision"] = revision;
                        let receipt = server.native(command, args)?;
                        ensure!(receipt["ok"] == true, "{receipt}");
                        revision = receipt["revision"].clone();
                    }
                    let error = json!({"message":"Fixture quota exhausted","codexErrorInfo":"usageLimitExceeded"});
                    emit(json!({"method":"turn/completed","params":{"threadId":THREAD,
                        "turn":{"id":TURN,"status":"failed","error":error}}}));
                    continue;
                } else if let Ok(command) = env::var("RW_FIXTURE_STOP_ACTION") {
                    let mut args = json!({"reviewed_revision":"1".repeat(64)});
                    if command == "render_film" {
                        args["captions"] = json!("off");
                    }
                    server.native(&command, args)?;
                } else {
                    match env::var_os("RW_FIXTURE_SWITCH") {
                        Some(signals) => server.exercise_switch(Path::new(&signals))?,
                        None => server.exercise()?,
                    }
                }
                emit(
                    json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,
                    "item":{"type":"agentMessage","phase":"final_answer","text":if retitle {"Window Light is ready for review."} else {"The line now reads as reviewed."}}}}),
                );
                emit(
                    json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}}),
                );
                continue;
            }
            method => bail!("unexpected Codex RPC {method}"),
        };
        emit(json!({"id":msg["id"],"result":value}));
    }
    Ok(())
}

struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn host(film: &Path, profile: &Path, action: &str, input: Value) -> Result<Host> {
    host_with(film, profile, action, input, None)
}

fn host_with(
    film: &Path,
    profile: &Path,
    action: &str,
    input: Value,
    switch: Option<&Path>,
) -> Result<Host> {
    let mock = env::current_exe()?;
    let app = profile.join("reelwright-host-fixture.exe");
    let mut command = Command::new(app);
    match switch {
        Some(signals) => command.env("RW_FIXTURE_SWITCH", signals),
        None => command.env_remove("RW_FIXTURE_SWITCH"),
    };
    let mut child = command
        .args(["director", action, "--project"])
        .arg(film)
        .env("RW_FIXTURE_SCOPE", "director_edits")
        .env("LOCALAPPDATA", profile)
        .env("RW_CODEX_EXE", &mock)
        .env("RW_CLAUDE_EXE", &mock)
        .env("RW_AGENT_MCP_EXE", sdk_path())
        .env_remove("RW_ATTACHMENT_SCOPE")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    serde_json::to_writer(child.stdin.take().unwrap(), &input)?;
    Ok(Host(child))
}

fn end(host: &mut Host, deadline: Instant) -> Result<()> {
    loop {
        if let Some(status) = host.0.try_wait()? {
            let mut stderr = String::new();
            std::io::Read::read_to_string(&mut host.0.stderr.take().unwrap(), &mut stderr)?;
            ensure!(status.success(), "native Director failed: {stderr}");
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "native Director timed out");
        thread::sleep(Duration::from_millis(20));
    }
}

fn answer(film: &Path, local: &Path, q: &Value, text: &str, deadline: Instant) -> Result<()> {
    let mut answer = host(
        film,
        local,
        "answer",
        json!({"request_id":REQUEST,"question_id":q["question_id"],"answer":text}),
    )?;
    let mut data = String::new();
    std::io::Read::read_to_string(&mut answer.0.stdout.take().unwrap(), &mut data)?;
    end(&mut answer, deadline)?;
    let row: Value = serde_json::from_str(data.lines().last().context("missing answer receipt")?)?;
    ensure!(row["ok"] == true, "invalid host answer receipt: {row}");
    Ok(())
}

fn round_trip(provider: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Film");
    let local = tmp.path().join("local");
    fs::create_dir(&dir)?;
    fs::create_dir(&local)?;
    // The desktop hosts Director in-process; it can live apart from the
    // registered engine sidecars. There is deliberately no sibling rw.exe here.
    fs::copy(ENGINE, local.join("reelwright-host-fixture.exe"))?;
    ensure!(!local.join("rw.exe").exists());
    let mut scene =
        json!({"id":"s01","template":"title","params":{"title":"Lamp"},"narration":[ORIGINAL]});
    if provider == "codex" {
        scene["sentence_ids"] = json!(["line.1"]);
    }
    let script = serde_json::to_vec_pretty(&json!({"title":"Lamp","scenes":[scene]}))?;
    fs::write(dir.join("script.json"), &script)?;
    fs::write(dir.join("brief.md"), "Describe the lamp.")?;
    // Codex uses an admitted Manual window turn even though the film has no
    // stored mode. Claude uses the existing persisted film-level Manual setting.
    if provider == "claude" {
        fs::write(
            dir.join("state.json"),
            serde_json::to_vec(&json!({"settings":{
            "mode":{"value":"manual","source":"user","pinned":true}}}))?,
        )?;
    }
    let child = host(
        &dir,
        &local,
        "send",
        json!({"request_id":REQUEST,"provider":provider, "mode":if provider=="codex" {"manual"} else {"auto"},
        "text":"Review a sentence and apply only the edit I accept.","options":{"behavior":"proceed"}}),
    )?;
    let plan = ["Keep the film unchanged", "Apply this edit"];
    let mut questions = 0;
    let done = finish_with_questions(child, |row, deadline| {
        let text = plan.get(questions).context("unexpected extra confirmation")?;
        ensure!(row["source"] == "film_edit_confirmation"
            && row["target"]["command"] == "set_sentence_text"
            && row["target"]["scene_id"] == "s01" && row["target"]["sentence_id"].is_string()
            && row["question"].as_str().is_some_and(|q| q.contains(REVISED))
            && row["request_id"] == REQUEST && row["allow_text"] == false
            && row["options"] == json!(["Apply this edit", "Keep the film unchanged"]));
        ensure!(fs::read(dir.join("script.json"))? == script,
            "confirmed bytes changed before the user's decision");
        answer(&dir, &local, row, text, deadline)?;
        questions += 1;
        Ok(())
    })?;
    ensure!(
        questions == 2
            && done["ok"] == true
            && done["data"]["status"] == "done"
            && done["data"]["manual"] == json!(provider == "codex"),
        "{done}"
    );
    let after: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    let history = after["history"]
        .as_array()
        .context("no native edit history")?;
    ensure!(
        history.len() == 1
            && history[0]["actor"] == "director"
            && history[0]["origin"]
                == json!({"provider":provider,"session_id":THREAD,"turn_id":REQUEST}),
        "native history attribution missing: {history:?}"
    );
    let final_script: Value = serde_json::from_slice(&fs::read(dir.join("script.json"))?)?;
    ensure!(
        final_script["scenes"][0]["narration"] == json!([REVISED])
            && final_script["scenes"][0]["sentence_ids"][0].is_string()
    );
    println!(
        "PASS {provider} mock provider -> native MCP -> rw editor: actual tool inventory, reviewed film read, user decline + accept, stale revision refusal, one Director-attributed change"
    );
    Ok(())
}

fn finish_with_questions(mut host: Host, mut question: impl FnMut(&Value, Instant) -> Result<()>) -> Result<Value> {
    let stream = host.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            if tx.send(line).is_err() { break; }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut done = None;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                let row: Value = serde_json::from_str(&line?)?;
                if row["event"] == "NeedsAnswer" { question(&row, deadline)?; }
                else if row.get("ok").is_some() { done = Some(row); }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("Director host timed out"),
        }
    }
    reader.join().map_err(|_| anyhow::anyhow!("host output reader failed"))?;
    end(&mut host, deadline).with_context(|| format!("last Director response: {done:?}"))?;
    done.context("no native Director result")
}

fn quota_after_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Film");
    let local = tmp.path().join("local");
    fs::create_dir_all(dir.join("assets"))?;
    fs::create_dir(&local)?;
    fs::copy(ENGINE, local.join("reelwright-host-fixture.exe"))?;
    fs::write(dir.join("assets/notes.txt"), b"unused")?;
    let process = host(&dir, &local, "send", json!({"request_id":REQUEST,"provider":"codex",
        "text":QUOTA_EDIT,"options":{"behavior":"proceed"}}))?;
    let mut questions = 0;
    let receipt = finish_with_questions(process, |row, deadline| {
        ensure!(row["target"]["command"] == "asset_remove", "{row}");
        questions += 1;
        answer(&dir, &local, row, "Apply this edit", deadline)
    })?;
    let turn = &receipt["data"];
    ensure!(questions == 2 && turn["status"] == "provider_limit", "{receipt}");
    let commands: Vec<_> = turn["edits"].as_array().context("missing turn edits")?
        .iter().map(|edit| edit["command"].as_str()).collect();
    ensure!(commands == [Some("set_mix"), Some("asset_remove")], "wrong quota edit history: {turn}");
    ensure!(!dir.join("assets/notes.txt").exists());
    let state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    ensure!(state["settings"]["music_mix"]["narration"]["pan"] == 0.5);
    let history = finish_with_questions(host(&dir, &local, "history", json!({}))?, |_, _| bail!("history asked a question"))?;
    ensure!(history["data"][0] == *turn);
    println!("PASS quota after mix and asset removal returned and reloaded exactly two edits; both no-ops were excluded");
    Ok(())
}

fn quota_after_partial_import() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Film");
    let local = tmp.path().join("local");
    fs::create_dir_all(dir.join("assets"))?;
    fs::create_dir(&local)?;
    fs::copy(ENGINE, local.join("reelwright-host-fixture.exe"))?;
    let source = tmp.path().join("notes.txt");
    fs::write(&source, NOTES)?;
    let index = dir.join("asset-index.json");
    fs::write(&index, serde_json::to_vec(&json!({"version":1,"assets":[]}))?)?;
    let _held = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(index)?;
    let process = host(&dir, &local, "send", json!({"request_id":REQUEST,"provider":"codex",
        "text":QUOTA_IMPORT,"attachments":[source],"options":{"behavior":"proceed"}}))?;
    let receipt = finish_with_questions(process, |_, _| bail!("unexpected import question"))?;
    let turn = &receipt["data"];
    ensure!(turn["status"] == "provider_limit", "{receipt}");
    let edits = turn["edits"].as_array().context("missing turn edits")?;
    ensure!(edits.len() == 1 && edits[0]["command"] == "asset_add"
        && edits[0]["added"] == true
        && edits[0]["index_updated"] == false
        && edits[0]["message"].as_str().is_some_and(|m| m.contains("refresh")), "{turn}");
    ensure!(fs::read_to_string(dir.join("assets/notes.txt"))? == NOTES);
    let history = finish_with_questions(host(&dir, &local, "history", json!({}))?, |_, _| bail!("unexpected history question"))?;
    ensure!(history["data"][0] == *turn);
    println!("PASS quota after attachment import with blocked index returned and reloaded the completed addition and refresh instruction");
    Ok(())
}

/// S10 review (P1): Auto -> Manual while a Director turn runs. The native
/// `director mode` call reaches the running turn, so the turn's next edit asks;
/// the edit made before the switch is recorded on the turn.
fn mode_switch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Film");
    let local = tmp.path().join("local");
    let signals = tmp.path().join("signals");
    for d in [&dir, &local, &signals] {
        fs::create_dir(d)?;
    }
    fs::copy(ENGINE, local.join("reelwright-host-fixture.exe"))?;
    let script = serde_json::to_vec_pretty(&json!({"title":"Lamp","scenes":[
        {"id":"s01","template":"title","params":{"title":"Lamp"},"narration":[ORIGINAL],"sentence_ids":["line.1"]}]}))?;
    fs::write(dir.join("script.json"), &script)?;
    fs::write(dir.join("brief.md"), "Describe the lamp.")?;
    let mut child = host_with(
        &dir,
        &local,
        "send",
        json!({"request_id":REQUEST,"provider":"codex","mode":"auto",
        "text":"Revise the line twice.","options":{"behavior":"proceed"}}),
        Some(signals.as_path()),
    )?;
    let stream = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut switched, mut questions, mut done) = (false, 0, None);
    loop {
        if !switched && signals.join("first-edit").exists() {
            let now: Value = serde_json::from_slice(&fs::read(dir.join("script.json"))?)?;
            ensure!(
                now["scenes"][0]["narration"] == json!([REVISED]),
                "the Auto edit before the switch applied without a question"
            );
            let mut switch = host(
                &dir,
                &local,
                "mode",
                json!({"request_id":REQUEST,"mode":"manual"}),
            )?;
            let mut data = String::new();
            std::io::Read::read_to_string(&mut switch.0.stdout.take().unwrap(), &mut data)?;
            end(&mut switch, deadline)?;
            let row: Value = serde_json::from_str(data.lines().last().context("no mode receipt")?)?;
            ensure!(
                row["ok"] == true
                    && row["data"]["manual"] == true
                    && row["data"]["status"] == "running",
                "mode switch receipt: {row}"
            );
            fs::write(signals.join("switched"), b"manual")?;
            switched = true;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                let row: Value = serde_json::from_str(&line?)?;
                if row["event"] == "NeedsAnswer" {
                    ensure!(
                        switched
                            && row["source"] == "film_edit_confirmation"
                            && row["target"]["command"] == "set_sentence_text"
                            && row["target"]["text"] == DIMMED,
                        "the edit after the switch asks: {row}"
                    );
                    answer(&dir, &local, &row, "Keep the film unchanged", deadline)?;
                    questions += 1;
                } else if row.get("ok").is_some() {
                    done = Some(row);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                ensure!(Instant::now() < deadline, "mode switch fixture timed out")
            }
        }
    }
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("host output reader failed"))?;
    end(&mut child, deadline)?;
    let done = done.context("no native Director send result")?;
    let turn = &done["data"];
    ensure!(
        questions == 1 && turn["status"] == "done" && turn["manual"] == true,
        "{done}"
    );
    let edits = turn["edits"]
        .as_array()
        .context("the turn lists its edits")?;
    ensure!(
        edits.len() == 1
            && edits[0]["command"] == "set_sentence_text"
            && edits[0]["entry"]["actor"] == "director"
            && edits[0]["entry"]["sentence_id"] == "line.1",
        "edits recorded on the turn: {edits:?}"
    );
    let state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
    ensure!(state["history"].as_array().map(Vec::len) == Some(1));
    let final_script: Value = serde_json::from_slice(&fs::read(dir.join("script.json"))?)?;
    ensure!(final_script["scenes"][0]["narration"] == json!([REVISED]));
    // A finished turn takes no more switches.
    let mut late = host(
        &dir,
        &local,
        "mode",
        json!({"request_id":REQUEST,"mode":"auto"}),
    )?;
    ensure!(
        end(&mut late, deadline).is_err(),
        "a finished turn refused the late switch"
    );
    println!(
        "PASS codex mock provider: Auto edit applied, window switched to Manual mid-turn, next edit asked and was declined, turn lists its one edit, finished turn refuses a switch"
    );
    Ok(())
}

pub(super) fn acceptance() -> Result<()> {
    let sdk = sdk_path();
    let editor = Path::new(ENGINE).with_file_name("rw.exe");
    ensure!(
        sdk.is_file() && editor.is_file(),
        "build the native MCP and rw editor beside rw-agents before running Director acceptance"
    );
    let tmp = tempfile::tempdir()?;
    let mut writer = Mcp::open(
        &sdk,
        &[
            "mcp".into(),
            "--question-channel".into(),
            tmp.path().to_string_lossy().into_owned(),
        ],
        None,
    )?;
    let list = writer.inventory()?;
    ensure!(
        list.as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == BTreeSet::from(["ask_user", "script_format"])
    );
    writer.unavailable(
        "set_sentence_text",
        json!({"scene_id":"s01","sentence_id":"a","text":"A.","reviewed_revision":"0".repeat(64)}),
    )?;
    drop(writer);
    println!(
        "PASS native ordinary-writer MCP lists only ask_user + script_format and refuses the Director edit"
    );
    for provider in ["claude", "codex"] {
        round_trip(provider)?;
    }
    mode_switch()?;
    quota_after_edits()?;
    quota_after_partial_import()?;
    Ok(())
}
