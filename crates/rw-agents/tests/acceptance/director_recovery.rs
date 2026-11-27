//! Real Director host processes with a local, credential-free provider fixture.
use super::{ENGINE, emit, keys_absent};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn trace(path: &Path, row: Value) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    file.write_all(format!("{row}\n").as_bytes())?;
    Ok(())
}
pub(super) fn provider(log: PathBuf) -> Result<()> {
    keys_absent()?;
    let tid = format!("f34d19ce-45bc-4c29-acdb-{:012x}", std::process::id());
    let mut thread_id = tid.clone();
    let mut allowed = json!({});
    let mode = env::var("RW_RECOVERY_MODE").unwrap_or_default();
    for raw in std::io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&raw?)?;
        let method = msg["method"].as_str().context("missing method")?;
        let p = &msg["params"];
        let result = match method {
            "initialize" => json!({}),
            "initialized" => continue,
            "account/read" => {
                ensure!(p["refreshToken"] == false);
                if mode == "held-auth" {
                    trace(&log, json!({"hold":std::process::id()}))?;
                    // No reply. The real host should stop this local child while
                    // its synthetic, non-refreshing preflight request is pending.
                    continue;
                }
                json!({"account":{"type":"chatgpt"}})
            }
            "mcpServerStatus/list" => {
                json!({"data":[{"name":"reelwright","runtimeStatus":"connected","serverInfo":{"name":"rw-agent-mcp"},"tools":allowed}],"nextCursor":null})
            }
            "thread/start" | "thread/resume" => {
                let resume = method == "thread/resume";
                ensure!(p["sandbox"] == "read-only");
                if resume {
                    thread_id = p["threadId"]
                        .as_str()
                        .context("missing thread id")?
                        .to_owned();
                } else {
                    ensure!(p["ephemeral"] == false);
                }
                let tools = p["config"]["mcp_servers.reelwright.enabled_tools"]
                    .as_array()
                    .context("missing tool scope")?;
                allowed = Value::Object(
                    tools
                        .iter()
                        .map(|t| (t.as_str().unwrap().to_owned(), json!({"name":t})))
                        .collect(),
                );
                trace(&log, json!({"thread":method,"id":thread_id}))?;
                json!({"thread":{"id":thread_id},"model":"portable-fixture","reasoningEffort":"low"})
            }
            "turn/start" => {
                ensure!(p["threadId"] == thread_id);
                let prompt = p["input"][0]["text"].as_str().context("missing prompt")?;
                trace(&log, json!({"prompt":prompt}))?;
                emit(json!({"id":msg["id"],"result":{"turn":{"id":"one"}}}));
                let reply = if prompt.contains("\nUser message:\nORIGINAL_START") {
                    format!("ORIGINAL_REPLY {} PRIVATE_REPLY_TAIL", "q".repeat(400))
                } else {
                    "The new shot works.".into()
                };
                emit(
                    json!({"method":"item/completed","params":{"threadId":thread_id,"turnId":"one","item":{"type":"agentMessage","phase":"final_answer","text":reply}}}),
                );
                emit(
                    json!({"method":"turn/completed","params":{"threadId":thread_id,"turn":{"id":"one","status":"completed"}}}),
                );
                if mode == "bad-exit" {
                    io_flush();
                    std::process::exit(17);
                }
                continue;
            }
            _ => bail!("unexpected method {method}"),
        };
        emit(json!({"id":msg["id"],"result":result}));
    }
    Ok(())
}
fn io_flush() {
    let _ = std::io::stdout().flush();
}
struct Local {
    base: tempfile::TempDir,
    log: PathBuf,
}
impl Local {
    fn new() -> Result<Self> {
        let base = tempfile::tempdir()?;
        let log = base.path().join("fixture.jsonl");
        Ok(Self { base, log })
    }
    fn cmd(&self, project: &Path, action: &str, mode: &str) -> Result<Command> {
        let mut cmd = Command::new(ENGINE);
        cmd.args(["director", action, "--project"])
            .arg(project)
            .env("RW_CODEX_EXE", env::current_exe()?)
            .env("RW_CLAUDE_EXE", self.base.path().join("unused.exe"))
            .env("LOCALAPPDATA", self.base.path())
            .env("RW_DIRECTOR_RECOVERY_LOG", &self.log)
            .env("RW_RECOVERY_MODE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }
    fn call(&self, project: &Path, action: &str, input: Value, mode: &str) -> Result<Value> {
        let mut host = self.cmd(project, action, mode)?.spawn()?;
        serde_json::to_writer(host.stdin.take().context("no command input")?, &input)?;
        let out = bounded(host)?;
        ensure!(
            out.status.success(),
            "Director {action}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let frames = std::str::from_utf8(&out.stdout)?
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<Vec<Value>>>()?;
        let last = frames.last().context("missing Director output")?;
        ensure!(last["ok"] == true, "{frames:?}");
        Ok(last.clone())
    }
    fn log(&self) -> Result<Vec<Value>> {
        let data = fs::read_to_string(&self.log)?;
        data.lines()
            .map(|v| serde_json::from_str(v).map_err(Into::into))
            .collect()
    }
}
fn bounded(mut child: Child) -> Result<std::process::Output> {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if child.try_wait()?.is_some() {
            return Ok(child.wait_with_output()?);
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let out = child.wait_with_output()?;
            bail!(
                "Director fixture timed out: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}
fn send(id: &str, text: &str) -> Value {
    json!({"request_id":id,"provider":"codex","text":text})
}

pub(super) fn acceptance() -> Result<()> {
    let local = Local::new()?;
    let a = local.base.path().join("Original");
    let b = local.base.path().join("Renamed");
    let c = local.base.path().join("Copied");
    fs::create_dir(&a)?;
    let opening = format!("ORIGINAL_START {} PRIVATE_USER_TAIL", "p".repeat(700));
    let first = local.call(&a, "send", send("first", &opening), "")?;
    ensure!(first["data"]["status"] == "done", "{first}");
    let original = local
        .log()?
        .into_iter()
        .find(|v| v["thread"] == "thread/start")
        .context("missing first thread")?["id"]
        .as_str()
        .unwrap()
        .to_string();
    fs::rename(&a, &b)?;
    let moved = local.call(&b, "send", send("moved", "After the rename."), "")?;
    ensure!(moved["data"]["status"] == "done", "{moved}");
    fs::create_dir_all(c.join("director"))?;
    for file in fs::read_dir(b.join("director"))? {
        let file = file?;
        if file.file_name().to_string_lossy().starts_with("turn-") {
            fs::copy(file.path(), c.join("director").join(file.file_name()))?;
        }
    }
    ensure!(
        local.call(&c, "send", send("copied", "After the copy."), "")?["data"]["status"] == "done"
    );
    ensure!(
        local.call(&c, "send", send("again", "Continue in place."), "")?["data"]["status"]
            == "done"
    );
    let valid = local.log()?;
    let methods = valid
        .iter()
        .filter_map(|r| r["thread"].as_str())
        .collect::<Vec<_>>();
    ensure!(
        methods
            == [
                "thread/start",
                "thread/start",
                "thread/start",
                "thread/resume"
            ],
        "wrong sessions {methods:?}"
    );
    let ids = valid
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect::<Vec<_>>();
    ensure!(ids[0] == original && ids[0] != ids[1] && ids[1] != ids[2] && ids[2] == ids[3]);
    let prompts = valid
        .iter()
        .filter_map(|r| r["prompt"].as_str())
        .collect::<Vec<_>>();
    for prompt in &prompts[1..3] {
        ensure!(
            prompt.contains("ORIGINAL_START")
                && prompt.contains("ORIGINAL_REPLY")
                && !prompt.contains("PRIVATE_USER_TAIL")
                && !prompt.contains("PRIVATE_REPLY_TAIL")
                && prompt.len() < 9000,
            "missing or unbounded context"
        );
    }
    ensure!(!prompts[3].contains("ORIGINAL_START"));
    println!(
        "PASS moved and copied film retained the conversation, started two fresh owned native sessions with bounded previous messages, and resumed only the copy's own session"
    );

    let store = c.join("director");
    fs::write(store.join("turn-zz.json"), "sync conflict")?;
    fs::write(store.join("turn-6A756E6B.json"), "noncanonical")?;
    fs::write(store.join("turn-62726f6b656e.json"), "{unclosed")?;
    let mut variant: Value =
        serde_json::from_slice(&fs::read(store.join("turn-616761696e.json"))?)?;
    variant["request_id"] = json!("case");
    variant["status"] = json!("running");
    let variant = serde_json::to_vec(&variant)?;
    let variant_path = store.join("TURN-63617365.JSON");
    fs::write(&variant_path, &variant)?;
    let history = local.call(&c, "history", json!({}), "")?;
    ensure!(
        history["data"].as_array().unwrap().len() == 4
            && history["diagnostics"].as_array().unwrap().len() == 4,
        "{history}"
    );
    let mut wrong = local.cmd(&c, "stop", "")?.spawn()?;
    serde_json::to_writer(wrong.stdin.take().unwrap(), &json!({"request_id":"case"}))?;
    let refusal = bounded(wrong)?;
    ensure!(
        !refusal.status.success()
            && String::from_utf8_lossy(&refusal.stdout).contains("damaged Director request ID")
    );
    ensure!(
        fs::read(&variant_path)? == variant,
        "case-variant receipt was mutated"
    );
    ensure!(
        local.call(&c, "send", send("after-damage", "Keep going."), "")?["data"]["status"]
            == "done"
    );
    let usage = local.call(&c, "usage", json!({}), "")?;
    ensure!(
        usage["data"]["providers"][0]["completed_turns"] == 5
            && usage["data"]["diagnostics"].as_array().unwrap().len() == 4,
        "{usage}"
    );
    ensure!(fs::read(store.join("turn-62726f6b656e.json"))? == b"{unclosed");
    println!(
        "PASS four damaged/noncanonical turn files reported individually; valid history, send and usage stayed usable; named stop rejected case-variant receipt and preserved bytes"
    );
    let binding = local
        .base
        .path()
        .join("Reelwright")
        .join("director-session-bindings")
        .join(ids[2]);
    fs::rename(binding, local.base.path().join("disconnected-binding"))?;
    let replacement = local.call(
        &c,
        "send",
        send("new-binding", "Recover the local conversation."),
        "",
    )?;
    ensure!(replacement["data"]["status"] == "done", "{replacement}");
    let after_loss = local.log()?;
    let fresh = after_loss
        .iter()
        .rev()
        .find(|r| r["thread"].is_string())
        .context("missing fresh thread")?;
    ensure!(fresh["thread"] == "thread/start" && fresh["id"] != ids[2]);
    let prompt = after_loss
        .iter()
        .rev()
        .find_map(|r| r["prompt"].as_str())
        .context("missing carried context")?;
    ensure!(
        prompt.contains("Keep going.") && !prompt.contains("ORIGINAL_START") && prompt.len() < 9000
    );
    println!(
        "PASS lost local binding opened a fresh thread with only the most recent four completed turns"
    );

    let project = local.base.path().join("Preparation");
    fs::create_dir(&project)?;
    let request = send("preparing", "Do not start this turn.");
    let mut payload = request.clone();
    payload["attachments"] = json!([project.join("missing.txt")]);
    let mut waiting = false;
    let stopped =
        rw_agents::director::send(&project, serde_json::from_value(payload.clone())?, |e| {
            if e["event"] == "director_started" {
                let replay = local.call(&project, "send", payload.clone(), "").unwrap();
                assert_eq!(replay["data"]["status"], "preparing");
                let routed = local
                    .call(&project, "stop", json!({"request_id":"preparing"}), "")
                    .unwrap();
                assert_eq!(routed["data"]["status"], "stopping");
                waiting = true;
            }
        })?;
    ensure!(
        waiting
            && stopped.status == "stopped"
            && stopped.attachments.is_empty()
            && stopped.error.is_none()
    );
    ensure!(!project.join("attachments").exists());
    println!(
        "PASS named stop and identical replay during preparing admission, before attachment import or provider launch"
    );

    let mut auth = local.cmd(&project, "send", "held-auth")?.spawn()?;
    serde_json::to_writer(auth.stdin.take().unwrap(), &send("checking", "Continue."))?;
    let end = Instant::now() + Duration::from_secs(10);
    let pid = loop {
        if let Some(pid) = local.log()?.iter().find_map(|r| r["hold"].as_u64()) {
            break u32::try_from(pid)?;
        }
        ensure!(
            Instant::now() < end && auth.try_wait()?.is_none(),
            "never reached provider preflight"
        );
        thread::sleep(Duration::from_millis(15));
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    // Retain this exact process object so PID reuse cannot produce a false result.
    let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    ensure!(!handle.is_null(), "open fixture process");
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    local.call(&project, "stop", json!({"request_id":"checking"}), "")?;
    let output = bounded(auth)?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let rows = std::str::from_utf8(&output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()?;
    ensure!(
        rows.last().unwrap()["data"]["status"] == "stopped"
            && unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_OBJECT_0
    );
    println!(
        "PASS stopped during pending account/read, terminal status followed actual provider process exit"
    );
    let bad = local.call(
        &project,
        "send",
        send("bad-exit", "An unsuccessful close."),
        "bad-exit",
    )?;
    ensure!(
        bad["data"]["status"] == "failed"
            && bad["data"]["reply"].is_null()
            && bad["data"]["error"]
                .as_str()
                .unwrap_or("")
                .contains("provider exited with code 17"),
        "{bad}"
    );
    println!(
        "PASS completed protocol turn followed by provider exit 17 was recorded failed with its real exit code"
    );
    Ok(())
}
