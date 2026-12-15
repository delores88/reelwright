//! A film chat with Codex starts Codex, or says plainly why it didn't, and never sits idle.
//! This binary doubles as a fake `codex app-server` (no account or model is used): it answers the
//! way Codex does over stdin and stdout, and does what `codex.scenario` in the film folder says.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const THREAD: &str = "01a26c89-0000-7000-8000-00000000c0de";
/// What Codex itself says (codex-rs) when a model is busy, and when a ChatGPT account can't use one.
const AT_CAPACITY: &str = "Selected model is at capacity. Please try a different model.";
const NOT_SUPPORTED: &str = "The 'gpt-6.2-astra' model is not supported when using Codex with a ChatGPT account.";

/// One line for each start of the fake Codex, in the file RW_FAKE_STARTS names (when it names one).
fn note_start(what: &str) {
    if let Some(path) = env::var_os("RW_FAKE_STARTS")
        && let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(f, "{what}");
    }
}

fn emit(v: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{v}")?;
    out.flush()?;
    Ok(())
}

fn model(id: &str, name: &str, default: bool) -> Value {
    json!({"id":id,"model":id,"displayName":name,"description":"","hidden":false,"isDefault":default,
        "defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"low","description":""}]})
}

/// The fake Codex: one app-server session over stdin and stdout, as Codex 0.153 runs it.
fn codex() -> Result<()> {
    let scenario = fs::read_to_string("codex.scenario").unwrap_or_default();
    let scenario = scenario.trim();
    let log = |line: String| -> Result<()> {
        let mut f = fs::OpenOptions::new().create(true).append(true).open("codex.log")?;
        writeln!(f, "{line}")?;
        Ok(())
    };
    log("started".into())?;
    if scenario == "exit" {
        // As Codex does when it doesn't take an option: a usage error on stderr, exit code 2.
        eprintln!("error: unexpected argument '--frobnicate' found");
        std::process::exit(2);
    }
    let mut input = io::stdin().lock();
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let frame: Value = serde_json::from_str(&line)?;
        let method = frame["method"].as_str().unwrap_or("");
        log(format!("{method} {}", frame["params"]["model"].as_str().unwrap_or("")))?;
        let id = &frame["id"];
        match method {
            "initialize" if scenario == "silent" => {
                // Started, but never answers: the harness must not wait for ever.
                std::thread::sleep(Duration::from_secs(120));
                return Ok(());
            }
            "initialize" => emit(json!({"id":id,"result":{"userAgent":"codex/0.153.4"}}))?,
            "initialized" => (),
            "account/read" => emit(json!({"id":id,"result":{"account":{"type":"chatgpt"}}}))?,
            // The user's own Codex settings (config.toml) name gpt-6.2-astra. An older Codex doesn't say.
            "config/read" if scenario != "only-6-default-old" => {
                emit(json!({"id":id,"result":{"config":{"model":"gpt-6.2-astra","model_reasoning_effort":"high"},"origins":{}}}))?
            }
            "thread/archive" => emit(json!({"id":id,"result":{}}))?,
            // The writer asks which MCP servers Codex has, before and after it opens the conversation.
            "mcpServerStatus/list" => emit(json!({"id":id,"result":{"data":[],"nextCursor":null}}))?,
            "model/list" if scenario == "old" => {
                emit(json!({"id":id,"error":{"code":-32601,"message":"method not found"}}))?
            }
            "model/list" => {
                let data = if scenario.starts_with("only-6") {
                    // The account's list after Codex refused 6.3 and 6.2 (Dec 12).
                    vec![model("gpt-6-astra", "GPT-6-Astra", true)]
                } else {
                    vec![
                        model("gpt-6.2-astra", "GPT-6.2-Astra", false),
                        model("gpt-6.2-sol", "GPT-6.2-Sol", true),
                        model("gpt-6-astra", "GPT-6-Astra", false),
                        // A model no Reelwright has heard of: the model menu shows it all the same.
                        model("gpt-7-nova", "GPT-7-Nova", false),
                    ]
                };
                emit(json!({"id":id,"result":{"data":data,"nextCursor":null}}))?
            }
            "thread/start" | "thread/resume" => {
                // Codex answers with the model the thread will use: the one asked for, or the one
                // in the user's own Codex settings (config.toml names gpt-6.2-astra).
                let asked = frame["params"]["model"].as_str().unwrap_or("gpt-6.2-astra");
                let used = if scenario == "swap" { "gpt-6-astra" } else { asked };
                let cwd = env::current_dir()?;
                emit(json!({"id":id,"result":{"thread":{"id":THREAD},"cwd":cwd,"model":used,"modelProvider":"openai",
                    "approvalPolicy":"never","approvalsReviewer":"user",
                    "sandbox":{"type":"workspaceWrite","writableRoots":[],"networkAccess":false}}}))?
            }
            "thread/name/set" => emit(json!({"id":id,"result":{}}))?,
            "turn/start" => {
                let turn = "t1";
                emit(json!({"id":id,"result":{"turn":{"id":turn,"status":"inProgress","items":[]}}}))?;
                emit(json!({"method":"turn/started","params":{"threadId":THREAD,"turn":{"id":turn,"status":"inProgress","items":[]}}}))?;
                let refusal = match scenario {
                    "capacity" => Some(json!({"message":AT_CAPACITY,"codexErrorInfo":"serverOverloaded","additionalDetails":null})),
                    "refused" => Some(json!({"message":NOT_SUPPORTED,"codexErrorInfo":{"badRequest":null},"additionalDetails":null})),
                    _ => None,
                };
                if let Some(error) = refusal {
                    emit(json!({"method":"error","params":{"threadId":THREAD,"turnId":turn,"willRetry":false,"error":error}}))?;
                    emit(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":turn,"status":"failed","items":[],"error":error}}}))?;
                } else {
                    emit(json!({"method":"item/started","params":{"threadId":THREAD,"turnId":turn,"item":{"type":"agentMessage","id":"m1","text":""}}}))?;
                    // RW_FAKE_REPLY: what this Codex answers (the writer wants a film, not "OK").
                    let text = env::var("RW_FAKE_REPLY").unwrap_or_else(|_| "OK".into());
                    emit(json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":turn,"item":{"type":"agentMessage","id":"m1","text":text}}}))?;
                    emit(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":turn,"status":"completed","items":[]}}}))?;
                }
            }
            _ => emit(json!({"id":id,"error":{"code":-32601,"message":"method not found"}}))?,
        }
    }
}

struct Run {
    events: Vec<Value>,
    /// The harness was still running when the test gave up on it, and was ended.
    hung: bool,
    took: Duration,
    /// What the fake Codex was asked, in order ("thread/start gpt-6.2-astra"); empty if never started.
    codex: Vec<String>,
}

impl Run {
    fn last(&self) -> &Value {
        self.events.last().unwrap_or(&Value::Null)
    }
    fn asked(&self, method: &str) -> bool {
        self.codex.iter().any(|l| l.split(' ').next() == Some(method))
    }
}

/// Run `rw-agents harness` for Codex in `film`, write `input` to it and leave its input open (as
/// the app does, for approvals and Stop), and give up after `wait`.
fn harness(film: &Path, scenario: &str, extra: &[&str], input: &[u8], wait: Duration) -> Result<Run> {
    fs::write(film.join("codex.scenario"), scenario)?;
    let _ = fs::remove_file(film.join("codex.log"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_rw-agents"))
        .args(["harness", "--provider", "codex", "--mode", "bypass", "--film"])
        .arg(film)
        .args(extra)
        .env("RW_CODEX_EXE", env::current_exe()?)
        .env("RW_HARNESS_START_SECS", "3")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    // The harness may refuse the input and end before reading all of it.
    let _ = stdin.write_all(input).and_then(|()| stdin.flush());
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let begun = Instant::now();
    let mut events = Vec::new();
    let mut hung = false;
    loop {
        let left = wait.saturating_sub(begun.elapsed());
        match rx.recv_timeout(left) {
            Ok(line) => events.push(serde_json::from_str::<Value>(&line).with_context(|| format!("not JSON: {line}"))?),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                hung = true;
                break;
            }
        }
    }
    let took = begun.elapsed();
    drop(stdin);
    if hung {
        let _ = child.kill();
    }
    let _ = child.wait();
    // The fake Codex is ended with the harness (its job); give its log a moment to settle.
    std::thread::sleep(Duration::from_millis(200));
    let codex = fs::read_to_string(film.join("codex.log")).unwrap_or_default().lines().map(str::to_owned).collect();
    Ok(Run { events, hung, took, codex })
}

fn prompt(text: &str) -> Vec<u8> {
    let mut v = serde_json::to_vec(&json!({"type":"prompt","text":text})).unwrap();
    v.push(b'\n');
    v
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some("app-server") => {
            note_start("app-server");
            return codex();
        }
        // As Codex 0.153 does: it has no --no-daemon option.
        Some("--no-daemon") => {
            note_start("refused --no-daemon");
            eprintln!("error: unexpected argument '--no-daemon' found");
            std::process::exit(2);
        }
        // The sign-in check before a script is written, a second opinion asked or Pixabay visited.
        Some("--sign-in-check") => return rw_agents::session::check_writer("codex", &env::current_exe()?, &mut || Ok(())),
        // The Codex writer (and the Director with Codex): one tool-free film reply.
        Some("--writer") => {
            let me = env::current_exe()?;
            let written = rw_agents::session::Codex { executable: me.clone(), engine: me }.write_script("A lamp.", Instant::now() + Duration::from_secs(15), true)?;
            println!("{}", written.artifact);
            return Ok(());
        }
        _ => (),
    }
    let tmp = tempfile::tempdir()?;
    let film = tmp.path();
    let mut failed = Vec::new();
    let mut check = |name: &str, run: &Run, ok: bool| {
        if ok {
            match run.last()["message"].as_str() {
                Some(said) => println!("PASS {name}
     the chat says: {said}"),
                None => println!("PASS {name}"),
            }
        } else {
            println!("FAIL {name}: hung {} after {:?}, events {:?}, codex {:?}", run.hung, run.took, run.events, run.codex);
            failed.push(name.to_owned());
        }
    };
    let wait = Duration::from_secs(20);
    let pick = ["--model", "gpt-6.2-astra", "--effort", "xhigh"];
    let says = |run: &Run, code: &str, words: &[&str]| {
        let last = run.last();
        last["event"] == "error"
            && last["code"] == code
            && words.iter().all(|w| last["message"].as_str().unwrap_or("").contains(w))
    };

    // Dec 12: the prompt came as one JSON line with no newline after it, and the input stayed open.
    // 0.9.1 waited for the end of the line for ever: no Codex, no output, 0 CPU.
    let mut unended = prompt("reply OK");
    unended.pop();
    let run = harness(film, "ok", &pick, &unended, wait)?;
    check(
        "a prompt with no newline after it still starts Codex, and its reply streams back",
        &run,
        !run.hung && run.last()["event"] == "completed" && run.events.iter().any(|e| e["event"] == "message" && e["text"] == "OK") && run.asked("turn/start"),
    );

    let run = harness(film, "ok", &pick, b"", wait)?;
    check(
        "no prompt at all: a plain message within the start-up time, and Codex isn't started",
        &run,
        !run.hung && run.took < Duration::from_secs(15) && says(&run, "no_prompt", &["Codex"]) && run.codex.is_empty(),
    );

    let run = harness(film, "silent", &pick, &prompt("reply OK"), wait)?;
    check(
        "Codex starts but never answers: a plain message within the start-up time",
        &run,
        !run.hung && run.took < Duration::from_secs(15) && says(&run, "codex_not_starting", &["Codex", "seconds"]),
    );

    let run = harness(film, "exit", &pick, &prompt("reply OK"), wait)?;
    check(
        "Codex closes as it starts: the chat says so, with its exit code",
        &run,
        !run.hung && says(&run, "codex_exited", &["Codex", "exit code 2"]),
    );

    let run = harness(film, "only-6", &pick, &prompt("reply OK"), wait)?;
    check(
        "a model the account can't use: named, a usable one offered, and nothing sent with another",
        &run,
        !run.hung && says(&run, "model_unavailable", &["GPT-6.2-Astra", "GPT-6-Astra"]) && !run.asked("thread/start") && !run.asked("turn/start"),
    );

    let run = harness(film, "only-6-default", &["--effort", "xhigh"], &prompt("reply OK"), wait)?;
    check(
        "no model chosen, and Codex's own settings name one the account can't use: said before sending",
        &run,
        !run.hung && says(&run, "model_unavailable", &["GPT-6.2-Astra", "GPT-6-Astra", "Codex settings"]) && !run.asked("thread/start") && !run.asked("turn/start"),
    );

    // A Codex that doesn't say what its settings name: the refusal comes once the conversation is
    // open, and that conversation is archived, so a retry doesn't leave another one behind.
    let run = harness(film, "only-6-default-old", &["--effort", "xhigh"], &prompt("reply OK"), wait)?;
    check(
        "the same from a Codex that doesn't say what its settings name: the conversation it opened is archived",
        &run,
        !run.hung
            && says(&run, "model_unavailable", &["GPT-6.2-Astra", "GPT-6-Astra", "Codex settings"])
            && run.asked("thread/start")
            && run.asked("thread/archive")
            && !run.asked("turn/start"),
    );

    let run = harness(film, "capacity", &pick, &prompt("reply OK"), wait)?;
    check(
        "a model at capacity: said plainly, and another model offered",
        &run,
        !run.hung && says(&run, "model_at_capacity", &["GPT-6.2-Astra", "at capacity", "GPT-6.2-Sol"]),
    );

    let run = harness(film, "refused", &pick, &prompt("reply OK"), wait)?;
    check(
        "a model Codex refuses for the account mid-reply: said plainly, and another model offered",
        &run,
        !run.hung && says(&run, "model_unavailable", &["GPT-6.2-Astra", "GPT-6.2-Sol"]),
    );

    let run = harness(film, "swap", &pick, &prompt("reply OK"), wait)?;
    check(
        "Codex would answer with another model than the one chosen: nothing is sent, and the chat says so",
        &run,
        !run.hung && says(&run, "model_changed", &["GPT-6.2-Astra", "GPT-6-Astra"]) && !run.asked("turn/start") && run.asked("thread/archive"),
    );

    // The same refusal in a chat that already has its conversation: that one is the user's, and stays.
    let run = harness(film, "swap", &["--model", "gpt-6.2-astra", "--resume", THREAD], &prompt("reply OK"), wait)?;
    check(
        "the same in a chat that already had its conversation: nothing is sent, and the conversation is not archived",
        &run,
        !run.hung && says(&run, "model_changed", &["GPT-6.2-Astra", "GPT-6-Astra"]) && run.asked("thread/resume") && !run.asked("turn/start") && !run.asked("thread/archive"),
    );

    let run = harness(film, "ok", &pick, &prompt("reply OK"), wait)?;
    check(
        "a model the account lists: the reply comes back from that model",
        &run,
        !run.hung && run.last()["event"] == "completed" && run.codex.iter().any(|l| l == "thread/start gpt-6.2-astra"),
    );

    let run = harness(film, "old", &pick, &prompt("reply OK"), wait)?;
    check(
        "an older Codex with no model list still answers",
        &run,
        !run.hung && run.last()["event"] == "completed",
    );

    // A long prompt in pieces, the way a pipe can deliver it, is still one message.
    let run = harness(film, "ok", &pick, &prompt(&"a few words ".repeat(4000)), wait)?;
    check("a long prompt arrives whole", &run, !run.hung && run.last()["event"] == "completed");

    let mut junk = Vec::new();
    io::repeat(b'x').take(200 * 1024).read_to_end(&mut junk)?;
    let run = harness(film, "ok", &pick, &junk, wait)?;
    check(
        "input that isn't a message is refused, not waited on",
        &run,
        !run.hung && run.last()["event"] == "error" && run.codex.is_empty(),
    );

    // The model menu's list (`rw-agents models`, what the app reads): Codex's own list, read live, with a
    // model no Reelwright knows, its name and its effort levels, from a Codex with no --no-daemon (0.153).
    let out = Command::new(env!("CARGO_BIN_EXE_rw-agents"))
        .args(["models", "--provider", "codex"])
        .env("RW_CODEX_EXE", env::current_exe()?)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let list: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let nova = list["models"].as_array().into_iter().flatten().find(|m| m["id"] == "gpt-7-nova");
    let run = Run { events: vec![list.clone()], hung: false, took: Duration::ZERO, codex: vec![] };
    check(
        "the model menu lists Codex's models live, a new one included, from a Codex with no --no-daemon",
        &run,
        list["source"] == "codex.app-server.model/list" && nova.is_some_and(|m| m["display_name"] == "GPT-7-Nova" && m["effort_levels"] == json!(["low"])),
    );

    // Codex 0.153 refuses --no-daemon (exit code 2). The sign-in check and the Codex writer start
    // it again without the option, as the model menu does; 0.9.1 gave up at the refusal.
    let starts = film.join("starts.log");
    let started = |mode: &str, reply: Option<&str>| -> Result<(bool, String, Vec<String>)> {
        let _ = fs::remove_file(&starts);
        let mut cmd = Command::new(env::current_exe()?);
        cmd.arg(mode).env("RW_FAKE_STARTS", &starts).stdin(Stdio::null()).stderr(Stdio::piped());
        if let Some(reply) = reply {
            cmd.env("RW_FAKE_REPLY", reply);
        }
        let out = cmd.output()?;
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok((out.status.success(), said, fs::read_to_string(&starts).unwrap_or_default().lines().map(str::to_owned).collect()))
    };
    let refused_then_started = ["refused --no-daemon", "app-server"];
    let (ok, said, log) = started("--sign-in-check", None)?;
    let run = Run { events: vec![json!({"ok": ok, "said": said.trim()})], hung: false, took: Duration::ZERO, codex: log.clone() };
    check("the sign-in check passes on a Codex with no --no-daemon: refused once, then started without it", &run, ok && log == refused_then_started);

    let film_reply = json!({"title":"A lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]}).to_string();
    let (ok, said, log) = started("--writer", Some(&film_reply))?;
    let run = Run { events: vec![json!({"ok": ok, "said": said.trim()})], hung: false, took: Duration::ZERO, codex: log.clone() };
    check(
        "the Codex writer writes its film on a Codex with no --no-daemon: refused once, then started without it",
        &run,
        ok && log == refused_then_started && serde_json::from_str::<Value>(said.trim()).is_ok_and(|v| v["title"] == "A lamp"),
    );

    println!("{} failed", failed.len());
    ensure!(failed.is_empty(), "failed: {failed:?}");
    Ok(())
}
