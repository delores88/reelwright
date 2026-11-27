//! Native Director CLI acceptance with an isolated stdio provider. The test binary is
//! the only provider executable; account/read receives a fixed in-process fixture.
use super::{ENGINE, emit, keys_absent};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
const THREAD: &str = "65ca551b-0499-4e54-be34-e15b067b0630";
const FIRST: &str = "Tell me about the opening.";
const SECOND: &str = "Ask me to choose the cut.";
const THIRD: &str = "Wait before planning the ending.";

fn trace(path: &Path, row: Value) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(format!("{row}\n").as_bytes())?;
    Ok(())
}
fn finished(turn: &str, text: &str, last: u64, total: u64) {
    emit(
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":THREAD,"turnId":turn,"tokenUsage":{"last":{"totalTokens":last},"total":{"totalTokens":total}}}}),
    );
    if turn == "turn-2" {
        // A previous turn on this same resumed thread can have a delayed notification.
        emit(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":THREAD,"turnId":"turn-1","tokenUsage":{"last":{"totalTokens":17},"total":{"totalTokens":1014}}}}),
        );
    }
    emit(
        json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":turn,"item":{"type":"agentMessage","phase":"final_answer","text":text}}}),
    );
    emit(
        json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":turn,"status":"completed"}}}),
    );
}

pub(super) fn provider(log: PathBuf) -> Result<()> {
    keys_absent()?;
    trace(
        &log,
        json!({"method":"fixture/spawn","pid":std::process::id()}),
    )?;
    let mut resumed = false;
    let mut tools =
        json!({"script_format":{"name":"script_format"},"ask_user":{"name":"ask_user"}});
    for line in std::io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        if msg["id"] == 87 && msg.get("method").is_none() {
            ensure!(
                msg["result"]["answers"]["choice"]["answers"] == json!(["Amber"]),
                "wrong provider answer"
            );
            trace(&log, json!({"method":"fixture/answered","thread":THREAD}))?;
            finished("turn-2", "Use the amber cut.", 23, 1037);
            continue;
        }
        let m = msg["method"].as_str().context("missing provider method")?;
        let p = &msg["params"];
        trace(&log, json!({"method":m,"thread":p["threadId"]}))?;
        let value = match m {
            "initialize" => json!({}),
            "initialized" => continue,
            "account/read" => {
                ensure!(p["refreshToken"] == false);
                json!({"account":{"type":"chatgpt"}})
            }
            "mcpServerStatus/list" => {
                json!({"data":[{"name":"reelwright","runtimeStatus":"connected","serverInfo":{"name":"rw-agent-mcp"},"tools":tools}],"nextCursor":null})
            }
            "thread/start" | "thread/resume" => {
                resumed = m == "thread/resume";
                ensure!(p["sandbox"] == "read-only" && p["approvalPolicy"] == "never");
                ensure!(
                    if resumed {
                        p["threadId"] == THREAD
                    } else {
                        p["ephemeral"] == false
                    },
                    "wrong Director native session"
                );
                let base = p["baseInstructions"]
                    .as_str()
                    .context("missing base instructions")?;
                ensure!(
                    base.to_ascii_lowercase().contains("director")
                        && !base.contains("Return the requested JSON"),
                    "Director was instructed to write a JSON script"
                );
                let allowed = p["config"]["mcp_servers.reelwright.enabled_tools"]
                    .as_array()
                    .context("missing Director tool scope")?;
                let expected = ["script_format", "ask_user"]
                    .into_iter()
                    .chain(rw_agents::session::director_tools::COMMANDS.iter().copied())
                    .collect::<std::collections::BTreeSet<_>>();
                let actual = allowed
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<std::collections::BTreeSet<_>>();
                ensure!(
                    allowed.len() == expected.len() && actual == expected,
                    "wrong Director tools"
                );
                tools = Value::Object(
                    allowed
                        .iter()
                        .map(|v| (v.as_str().unwrap().to_owned(), json!({"name":v})))
                        .collect(),
                );
                json!({"thread":{"id":THREAD},"model":"fixture-model","reasoningEffort":"high"})
            }
            "turn/start" => {
                ensure!(p["threadId"] == THREAD && p["outputSchema"].is_null());
                let prompt = p["input"][0]["text"]
                    .as_str()
                    .context("missing Director text")?;
                let user = prompt.split_once("\nUser message:\n").and_then(|(_, message)| message.lines().next());
                let (index, turn) = match user {
                    Some(FIRST) => (1, "turn-1"),
                    Some(SECOND) => (2, "turn-2"),
                    Some(THIRD) => (3, "turn-3"),
                    _ => bail!("unexpected Director text"),
                };
                ensure!(resumed == (index > 1));
                emit(json!({"id":msg["id"],"result":{"turn":{"id":turn}}}));
                match index {
                    1 => finished(turn, "Open with the window.", 17, 1014),
                    2 => emit(
                        json!({"id":87,"method":"item/tool/requestUserInput","params":{"threadId":THREAD,"turnId":turn,"questions":[{"id":"choice","question":"Which cut should we retain?","options":[{"label":"Amber"},{"label":"Blue"}],"isOther":false,"isSecret":false}]}}),
                    ),
                    _ => {
                        emit(json!({"id":88,"method":"item/tool/requestUserInput","params":{
                            "threadId":THREAD,"turnId":turn,"questions":[{"id":"ending",
                            "question":"Which closing shot?","options":[{"label":"Window"},{"label":"Lamp"}],
                            "isOther":false,"isSecret":false}]}}));
                    }
                }
                continue;
            }
            _ => bail!("unexpected Director provider method {m}"),
        };
        emit(json!({"id":msg["id"],"result":value}));
    }
    Ok(())
}

struct Running(Option<Child>);
impl Running {
    fn process(&mut self) -> &mut Child {
        self.0.as_mut().expect("live Director host")
    }
    fn ensure_running(&mut self) -> Result<()> {
        if self.process().try_wait()?.is_some() {
            let out = self.0.take().unwrap().wait_with_output()?;
            bail!(
                "Director host exited early ({}): {} {}",
                out.status,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }
    fn question_event(&mut self) -> Result<Value> {
        let stream = self
            .process()
            .stdout
            .take()
            .context("missing Director stream")?;
        let (sender, receiver) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut reader = std::io::BufReader::new(stream);
            let result = (|| -> Result<Value> {
                let mut line = String::new();
                loop {
                    ensure!(
                        reader.read_line(&mut line)? != 0,
                        "Director stream ended without a question"
                    );
                    let event: Value = serde_json::from_str(&line)?;
                    if event["event"] == "NeedsAnswer" {
                        return Ok(event);
                    }
                    ensure!(
                        event["event"] == "director_started",
                        "unexpected Director event: {event}"
                    );
                    line.clear();
                }
            })();
            let _ = sender.send((reader.into_inner(), result));
        });
        let (stream, result) = receiver.recv_timeout(Duration::from_secs(10)).context(
            "no Director question was flushed to stdout while the user could still answer",
        )?;
        self.process().stdout = Some(stream);
        result
    }
    fn collect(mut self) -> std::io::Result<Output> {
        self.0.take().unwrap().wait_with_output()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(mut host) = self.0.take() {
            let _ = host.kill();
            let _ = host.wait();
        }
    }
}

struct Film {
    dir: tempfile::TempDir,
    log: PathBuf,
}
impl Film {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("fixture.jsonl");
        Ok(Self { dir, log })
    }
    fn start(&self, action: &str, input: Value) -> Result<Running> {
        let child = Command::new(ENGINE)
            .args(["director", action, "--project"])
            .arg(self.dir.path())
            .env("RW_DIRECTOR_TEST_LOG", &self.log)
            .env("RW_CODEX_EXE", env::current_exe()?)
            .env(
                "RW_CLAUDE_EXE",
                self.dir.path().join("unexpected-claude.exe"),
            )
            .env("LOCALAPPDATA", self.dir.path())
            .env("OPENAI_API_KEY", "fixture-sentinel")
            .env("ANTHROPIC_API_KEY", "fixture-sentinel")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut child = Running(Some(child));
        serde_json::to_writer(
            child
                .process()
                .stdin
                .take()
                .context("open Director stdin")?,
            &input,
        )?;
        Ok(child)
    }
    fn output(&self, action: &str, input: Value) -> Result<Output> {
        finish(self.start(action, input)?)
    }
    fn data(&self, action: &str, input: Value) -> Result<Value> {
        let out = self.output(action, input)?;
        Ok(success(&out)?.last().context("no CLI reply")?["data"].clone())
    }
    fn refusal(&self, action: &str, input: Value, reason: &str) -> Result<()> {
        let out = self.output(action, input)?;
        let data: Value = serde_json::from_slice(&out.stdout)?;
        ensure!(
            !out.status.success()
                && data["ok"] == false
                && data["message"].as_str().is_some_and(|v| v.contains(reason)),
            "expected {reason}, got {data}"
        );
        println!("PASS Director {action} refusal: {}", data["message"]);
        Ok(())
    }
    fn methods(&self) -> Result<Vec<Value>> {
        fs::read_to_string(&self.log)?
            .lines()
            .map(|s| serde_json::from_str(s).map_err(Into::into))
            .collect()
    }
}
fn finish(mut p: Running) -> Result<Output> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if p.process().try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = p.process().kill();
            let out = p.collect()?;
            bail!(
                "Director CLI timed out: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(p.collect()?)
}
fn success(out: &Output) -> Result<Vec<Value>> {
    ensure!(
        out.status.success(),
        "Director CLI failed: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<Value> = std::str::from_utf8(&out.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<_>>()?;
    ensure!(
        rows.last().is_some_and(|r| r["ok"] == true),
        "invalid Director response: {rows:?}"
    );
    Ok(rows)
}
fn send(id: &str, text: &str) -> Value {
    json!({"request_id":id,"provider":"codex","text":text})
}
fn await_state(film: &Film, process: &mut Running, id: &str, wanted: &str) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let history = film.data("history", Value::Null)?;
        if let Some(turn) = history
            .as_array()
            .context("invalid history")?
            .iter()
            .find(|t| t["request_id"] == id && t["status"] == wanted)
        {
            return Ok(turn.clone());
        }
        ensure!(
            Instant::now() < end,
            "turn {id} did not reach {wanted}: {history}"
        );
        process.ensure_running()?;
        thread::sleep(Duration::from_millis(40));
    }
}

pub(super) fn acceptance() -> Result<()> {
    let film = Film::new()?;
    let first = send("opening-1", FIRST);
    let second = send("choice-2", SECOND);
    let third = send("ending-3", THIRD);
    let initial = film.data("send", first.clone())?;
    ensure!(
        initial["status"] == "done"
            && initial["reply"] == "Open with the window."
            && initial["tokens"] == 17
            && initial["model"] == "fixture-model"
            && initial["effort"] == "high",
        "first send: {initial}"
    );
    let prior = film.methods()?;
    ensure!(film.data("send", first.clone())? == initial);
    film.refusal(
        "send",
        send("opening-1", "Changed input"),
        "different Director message",
    )?;
    ensure!(
        film.methods()? == prior,
        "replay or conflict spawned a provider"
    );
    println!(
        "PASS Director opening-1: plain-text reply, model and effort returned, identical replay and conflict made zero provider calls"
    );

    let mut waiting = film.start("send", second.clone())?;
    let pending = await_state(&film, &mut waiting, "choice-2", "awaiting_user")?;
    let q = &pending["questions"][0];
    ensure!(
        q["id"] == "choice-2-q1"
            && q["text"] == "Which cut should we retain?"
            && q["options"] == json!(["Amber", "Blue"])
            && q["allow_text"] == false
            && q["source"] == "provider_input",
        "invalid question: {q}"
    );
    let event = waiting.question_event()?;
    ensure!(
        event["stage"] == "director"
            && event["request_id"] == "choice-2"
            && event["question_id"] == q["id"]
            && event["options"] == q["options"]
            && event["source"] == "provider_input"
            && event["allow_text"] == false
    );
    ensure!(film.data("send", second.clone())? == pending);
    film.refusal("send", third.clone(), "another Director message is running")?;
    let mut answer = json!({"request_id":"choice-2","question_id":q["id"],"answer":"Green"});
    film.refusal(
        "answer",
        answer.clone(),
        "choose one of the offered answers",
    )?;
    answer["answer"] = json!("Amber");
    film.data("answer", answer.clone())?;
    let second_output = finish(waiting)?;
    let events = success(&second_output)?;
    let done = &events.last().unwrap()["data"];
    ensure!(
        done["status"] == "done"
            && done["reply"] == "Use the amber cut."
            && done["questions"][0]["answer"] == "Amber"
            && done["tokens"] == 23,
        "second turn: {done}"
    );
    ensure!(film.data("answer", answer.clone())? == *done);
    answer["answer"] = json!("Blue");
    film.refusal("answer", answer, "different answer was already given")?;
    println!(
        "PASS Director choice-2: typed provider input, named answer, same native thread resumed, duplicate answer replayed"
    );

    let mut stopped = film.start("send", third.clone())?;
    let question = stopped.question_event()?;
    ensure!(question["question_id"] == "ending-3-q1");
    film.refusal(
        "stop",
        json!({"request_id":"opening-1"}),
        "no longer running",
    )?;
    let stopping = film.data("stop", json!({"request_id":"ending-3"}))?;
    ensure!(stopping["status"] == "stopping" && stopping["questions"] == json!([]),
        "Stop returned an unanswered card: {stopping}");
    let out = finish(stopped)?;
    let events = success(&out)?;
    let terminal = &events.last().unwrap()["data"];
    ensure!(terminal["status"] == "stopped" && terminal["questions"] == json!([]), "{terminal}");
    // Simulate an older receipt written before Stop retired an open exchange.
    let path = film.dir.path().join("director").join(format!("turn-{}.json",hex::encode("ending-3")));
    let mut legacy: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let mut orphan = q.clone();
    orphan["id"] = question["question_id"].clone();
    legacy["questions"] = json!([orphan]);
    fs::write(&path, serde_json::to_vec(&legacy)?)?;
    ensure!(film.data("send", third)? == *terminal, "Replay re-opened a retired question");
    let history = film.data("history", Value::Null)?;
    let rows = history.as_array().context("invalid history")?;
    ensure!(
        rows.len() == 3
            && rows[0] == initial
            && rows[1] == *done
            && rows[2] == *terminal
    );
    let usage = film.data("usage", Value::Null)?;
    ensure!(
        usage["providers"]
            == json!([{"provider":"codex","completed_turns":2,"reported_tokens":40,"turns_without_usage":0}]),
        "usage: {usage}"
    );
    let calls = film.methods()?;
    for (m, n) in [
        ("fixture/spawn", 3),
        ("account/read", 3),
        ("thread/start", 1),
        ("thread/resume", 2),
        ("turn/start", 3),
        ("fixture/answered", 1),
    ] {
        ensure!(
            calls.iter().filter(|r| r["method"] == m).count() == n,
            "wrong count for {m}: {calls:?}"
        );
    }
    println!(
        "PASS Stop at a live Director question retired the card from Stop, completion, legacy history and replay; the answered exchange stayed in history"
    );
    println!(
        "PASS Director usage: 17 + 23 = 40 tokens across two completed turns; thread cumulative values 1014 and 1037 ignored"
    );
    println!(
        "PASS Director provider isolation: 3 local stdio fixture processes, 3 synthetic account/read replies, 0 real provider or account calls"
    );
    Ok(())
}
