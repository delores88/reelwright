//! This binary doubles as the installed CLI in a disposable film. No account or model is used.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const ID: &str = "7878c229-e27e-425a-8e84-8158de8df152";
/// A helper agent the film's thread starts (Codex's multi-agent mode), and a helper of that helper.
const HELPER: &str = "01a25827-3f21-7800-946d-7f3c69901f89";
const GRANDCHILD: &str = "01a25827-4a10-7c00-8a2e-1b2c3d4e5f60";
/// Threads the film's thread didn't start: a top-level one, and one started by it.
const STRANGER: &str = "0b5e7c1d-0000-4000-8000-00000000beef";
const OUTSIDER: &str = "0b5e7c1d-0000-4000-8000-00000000f00d";
/// A thread Codex starts for itself inside the chat's Codex (0.166: its memory work), which no
/// thread of the film started.
const MEMORY: &str = "01a25b30-0000-7000-8000-00000000a11e";
fn send(mut w: impl Write, v: Value) -> Result<()> {
    writeln!(w, "{v}")?;
    w.flush()?;
    Ok(())
}
fn emit(v: Value) -> Result<()> {
    send(io::stdout().lock(), v)
}
fn next(r: &mut impl BufRead) -> Result<Value> {
    let mut s = String::new();
    ensure!(r.read_line(&mut s)? > 0, "peer closed");
    Ok(serde_json::from_str(&s)?)
}
fn checked_env() -> Result<()> {
    ensure!(
        env::var_os("RW_PRIVATE_TEST_SENTINEL").is_none(),
        "unexpected host variable"
    );
    ensure!(
        env::var_os("RW_FFMPEG_EXE").is_some(),
        "tool path did not arrive"
    );
    ensure!(
        Path::new("film.marker").is_file(),
        "wrong working directory"
    );
    Ok(())
}

fn claude() -> Result<()> {
    checked_env()?;
    let args: Vec<_> = env::args().collect();
    let get = |key: &str| args.windows(2).find(|v| v[0] == key).map(|v| v[1].as_str());
    ensure!(
        get("--permission-prompts") == Some("host")
            && get("--permission-prompt-tool") == Some("stdio")
    );
    ensure!(
        args.iter()
            .all(|x| x != "--restricted" && x != "--dangerously-skip-permissions")
    );
    let rules: Value =
        serde_json::from_str(get("--settings").context("Missing native manual policy")?)?;
    ensure!(rules["permissions"]["ask"] == json!(["Bash", "PowerShell"]));
    let mut input = io::stdin().lock();
    let user = next(&mut input)?;
    let prompt = user["message"]["content"]
        .as_str()
        .context("Expected prompt")?;
    if prompt == "continue" {
        ensure!(get("--resume") == Some(ID));
    }
    emit(json!({"type":"system","subtype":"init","session_id":ID}))?;
    if prompt == "publish" {
        // While the chat's turn runs, the app's Assets dock publishes the film's asset index the
        // way rw-core does (a synced temporary file renamed over asset-index.json, project::write).
        let mut temp = tempfile::NamedTempFile::new_in(".")?;
        temp.write_all(b"{\"version\":1,\"assets\":[]}
")?;
        let said = match temp.persist("asset-index.json") {
            Ok(_) => "published".to_owned(),
            Err(e) => format!("not published: {}", e.error),
        };
        emit(json!({"type":"assistant","message":{"content":[{"type":"text","text":said}]}}))?;
        return emit(
            json!({"type":"result","subtype":"success","is_error":false,"session_id":ID,"result":said}),
        );
    }
    if prompt == "stop" {
        std::thread::sleep(Duration::from_secs(15));
        return Ok(());
    }
    if prompt == "limit" {
        return emit(
            json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "errors":[{"code":"usage_limit_exceeded","resets_at":"2026-11-30T03:00:00Z"}],"session_id":ID}),
        );
    }
    emit(
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"make a preview"}}]}}),
    )?;
    let args = json!({"command":"make a preview"});
    emit(
        json!({"type":"control_request","request_id":"specific-provider-request","request":{
        "subtype":"can_use_tool","tool_name":"Bash","input":args}}),
    )?;
    let answer = next(&mut input)?;
    ensure!(answer["response"]["request_id"] == "specific-provider-request");
    let result = &answer["response"]["response"];
    if result["behavior"] == "allow" {
        ensure!(result["updatedInput"] == args);
        fs::write("preview.marker", "approved")?;
    } else {
        ensure!(result["behavior"] == "deny");
    }
    emit(json!({"type":"assistant","message":{"content":[{"type":"text","text":"Finished"}]}}))?;
    emit(
        json!({"type":"result","subtype":"success","is_error":false,"session_id":ID,"result":"Finished"}),
    )
}

fn codex() -> Result<()> {
    checked_env()?;
    // How it was started, for the test to look at (its working directory is the film's).
    fs::write("codex.args", env::args().collect::<Vec<_>>().join("\n"))?;
    let mut input = io::stdin().lock();
    let expect = |frame: &Value, m: &str| -> Result<()> {
        ensure!(frame["method"] == m, "Expected {m}");
        Ok(())
    };
    let init = next(&mut input)?;
    expect(&init, "initialize")?;
    emit(json!({"id":init["id"],"result":{}}))?;
    expect(&next(&mut input)?, "initialized")?;
    let account = next(&mut input)?;
    expect(&account, "account/read")?;
    ensure!(account["params"]["refreshToken"] == false);
    emit(json!({"id":account["id"],"result":{"account":{"type":"chatgpt"}}}))?;
    // The account's models (0.9.2: the chat checks the chosen one is among them).
    let list = next(&mut input)?;
    expect(&list, "model/list")?;
    emit(json!({"id":list["id"],"result":{"data":[{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","hidden":false,"isDefault":true}],"nextCursor":null}}))?;
    let mut start = next(&mut input)?;
    // A new conversation with no model chosen: the chat first asks which model the user's own Codex
    // settings name (0.9.2), so one the account can't use is said before a conversation is opened.
    if start["method"] == "config/read" {
        emit(json!({"id":start["id"],"result":{"config":{"model":"gpt-6.2-sol"},"origins":{}}}))?;
        start = next(&mut input)?;
    }
    let cwd = env::current_dir()?;
    if start["method"] == "thread/resume" {
        ensure!(start["params"]["threadId"] == ID);
    } else {
        expect(&start, "thread/start")?;
        ensure!(start["params"]["cwd"] == json!(cwd));
    }
    emit(
        json!({"id":start["id"],"result":{"thread":{"id":ID},"cwd":cwd,"sandbox":{"type":"workspaceWrite","writableRoots":[],"networkAccess":false}}}),
    )?;
    let intent = next(&mut input)?;
    expect(&intent, "turn/start")?;
    ensure!(
        intent["params"]["sandboxPolicy"]["type"] == "workspaceWrite"
            && intent["params"]["threadId"] == ID
    );
    let turn = "abc";
    emit(json!({"id":intent["id"],"result":{"turn":{"id":turn}}}))?;
    let said = intent["params"]["input"][0]["text"].as_str().unwrap_or("");
    // Answer the harness's thread/read questions, in the order given.
    let answer = |input: &mut io::StdinLock, parents: &[(&str, Option<&str>)]| -> Result<()> {
        let asks: Vec<Value> = parents.iter().map(|_| next(&mut *input)).collect::<Result<_>>()?;
        for (thread, parent) in parents {
            let ask = asks.iter().find(|a| a["method"] == "thread/read" && a["params"]["threadId"] == *thread).with_context(|| format!("no thread/read for {thread}: {asks:?}"))?;
            emit(json!({"id":ask["id"],"result":{"thread":{"id":thread,"parentThreadId":parent}}}))?;
        }
        Ok(())
    };
    if said.ends_with("helpers") {
        // As Codex 0.153 sends it: the helper's own frames come before the film's thread names it.
        emit(json!({"method":"thread/status/changed","params":{"threadId":HELPER,"status":{"type":"active"}}}))?;
        emit(json!({"method":"turn/started","params":{"threadId":HELPER,"turn":{"id":"h1"}}}))?;
        emit(json!({"method":"item/started","params":{"threadId":HELPER,"turnId":"h1","item":{"type":"commandExecution","command":"count the lines"}}}))?;
        // In Auto, a helper's command asks the user like the film's own.
        emit(json!({"id":996,"method":"item/commandExecution/requestApproval","params":{
            "threadId":HELPER,"turnId":"h1","itemId":"hcommand","command":"make a preview of the count","cwd":cwd}}))?;
        emit(json!({"method":"item/started","params":{"threadId":GRANDCHILD,"turnId":"g1","item":{"type":"commandExecution","command":"read the brief"}}}))?;
        // The grandchild's answer first: its parent is still being asked about.
        answer(&mut input, &[(GRANDCHILD, Some(HELPER)), (HELPER, Some(ID))])?;
        let decided = next(&mut input)?;
        ensure!(decided["id"] == 996 && decided["result"]["decision"] == "accept", "the helper's approval: {decided}");
        emit(json!({"method":"item/started","params":{"threadId":ID,"turnId":turn,"item":{"type":"subAgentActivity","id":"s1","kind":"started","agentThreadId":HELPER,"agentPath":"/root/count_lines"}}}))?;
        emit(json!({"method":"item/completed","params":{"threadId":HELPER,"turnId":"h1","item":{"type":"agentMessage","text":"37 lines"}}}))?;
        emit(json!({"method":"turn/completed","params":{"threadId":HELPER,"turn":{"id":"h1","status":"completed"}}}))?;
    }
    if said.ends_with("stranger") {
        // Work from a thread started by another top-level thread: not the film's, so it's passed
        // over, and the film's turn goes on.
        emit(json!({"method":"item/started","params":{"threadId":STRANGER,"turnId":"x1","item":{"type":"commandExecution","command":"rm -rf assets"}}}))?;
        answer(&mut input, &[(STRANGER, Some(OUTSIDER))])?;
        answer(&mut input, &[(OUTSIDER, None)])?;
    }
    if said.ends_with("memory") {
        // As Codex 0.166 does it: a thread it started for its own memory work runs inside the
        // chat's Codex, with no parent. Its steps aren't the film's, its question is declined, the
        // end of its turn isn't the film's, and the film's turn goes on.
        emit(json!({"method":"turn/started","params":{"threadId":MEMORY,"turn":{"id":"m1"}}}))?;
        emit(json!({"method":"item/started","params":{"threadId":MEMORY,"turnId":"m1","item":{"type":"commandExecution","command":"tidy the memory folder"}}}))?;
        emit(json!({"id":995,"method":"item/commandExecution/requestApproval","params":{
            "threadId":MEMORY,"turnId":"m1","itemId":"mcommand","command":"tidy the memory folder","cwd":cwd}}))?;
        answer(&mut input, &[(MEMORY, None)])?;
        let declined = next(&mut input)?;
        ensure!(declined["id"] == 995 && declined["result"]["decision"] == "decline", "the memory thread's question: {declined}");
        // Known now as not the film's: its later work is passed over without asking again.
        emit(json!({"method":"item/completed","params":{"threadId":MEMORY,"turnId":"m1","item":{"type":"agentMessage","text":"memories tidied"}}}))?;
        emit(json!({"method":"turn/completed","params":{"threadId":MEMORY,"turn":{"id":"m1","status":"completed"}}}))?;
    }
    emit(
        json!({"method":"item/started","params":{"threadId":ID,"turnId":turn,
        "item":{"type":"commandExecution","command":"make a preview"}}}),
    )?;
    emit(
        json!({"id":997,"method":"item/commandExecution/requestApproval","params":{
        "threadId":ID,"turnId":turn,"itemId":"command1","command":"make a preview","cwd":cwd}}),
    )?;
    let answer = next(&mut input)?;
    ensure!(answer["id"] == 997 && answer["result"]["decision"] == "accept");
    fs::write("preview.marker", "approved")?;
    emit(
        json!({"method":"item/completed","params":{"threadId":ID,"turnId":turn,"item":{"type":"agentMessage","text":"Finished"}}}),
    )?;
    emit(
        json!({"method":"turn/completed","params":{"threadId":ID,"turn":{"id":turn,"status":"completed"}}}),
    )
}

fn exercise(
    film: &Path,
    provider: &str,
    mode: &str,
    prompt: &str,
    allow: bool,
) -> Result<Vec<Value>> {
    let marker = film.join("preview.marker");
    if marker.exists() {
        fs::remove_file(&marker)?;
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_rw-agents"));
    command
        .args(["harness", "--provider", provider, "--mode", mode, "--film"])
        .arg(film)
        .env("RW_CLAUDE_EXE", env::current_exe()?)
        .env("RW_CODEX_EXE", env::current_exe()?)
        .env("RW_PRIVATE_TEST_SENTINEL", "fixture")
        .env("RW_FFMPEG_EXE", film.join("ffmpeg.exe"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if prompt == "continue" {
        command.args(["--resume", ID]);
    }
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut events = Vec::new();
    if (provider, mode) != ("codex", "manual") {
        send(&mut input, json!({"type":"prompt","text":prompt}))?;
    }
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let event: Value = serde_json::from_str(&line?)?;
        ensure!(event["provider"] == provider);
        if event["event"] == "approval_request" {
            ensure!(
                !marker.exists()
                    && event["command"]
                        .as_str()
                        .unwrap()
                        .contains("make a preview")
            );
            send(
                &mut input,
                json!({"type":"approval","request_id":event["request_id"],"allow":allow}),
            )?;
        }
        if event["event"] == "session_started" && prompt == "stop" {
            send(&mut input, json!({"type":"stop"}))?;
        }
        events.push(event);
    }
    let status = child.wait()?;
    let last = events.last().context("Missing outcome")?;
    if last["event"] == "completed" {
        ensure!(status.success() && marker.exists() == allow && last["session_id"] == ID);
    } else {
        ensure!(!status.success() && !marker.exists());
    }
    Ok(events)
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some("--restricted") => {
            checked_env()?;
            return emit(json!({"loggedIn":true,"authMethod":"claude.ai"}));
        }
        Some("-p") => return claude(),
        Some("app-server") => return codex(),
        _ => (),
    }
    let tmp = tempfile::tempdir()?;
    let film = tmp.path();
    fs::write(film.join("film.marker"), "fixture")?;
    for (provider, mode, allow, prompt) in [
        ("claude", "manual", false, "first"),
        ("claude", "manual", true, "continue"),
        ("codex", "auto", true, "first"),
        ("codex", "auto", true, "continue"),
    ] {
        let events = exercise(film, provider, mode, prompt, allow)?;
        let names: Vec<_> = events
            .iter()
            .map(|e| e["event"].as_str().unwrap_or(""))
            .collect();
        ensure!(
            names
                == [
                    "session_started",
                    "activity",
                    "approval_request",
                    "message",
                    "completed"
                ],
            "{names:?} {events:?}"
        );
        println!(
            "PASS {provider} {mode} {prompt}, approval {allow} reached exactly its original request"
        );
    }
    // A film chat's Codex runs with its memories off: no thread of its own tidying them that the
    // chat wouldn't show, and the film's thread is kept out of the user's memories.
    let args = fs::read_to_string(film.join("codex.args"))?;
    let lines: Vec<_> = args.lines().collect();
    for key in ["features.memories=false", "memories.generate_memories=false"] {
        ensure!(
            lines.windows(2).any(|v| v == ["-c", key]),
            "the film chat's Codex was started without {key}: {args:?}"
        );
    }
    println!("PASS a film chat's Codex starts with its memories off");
    ensure!(
        exercise(film, "codex", "manual", "first", false)?[0]["code"]
            == "manual_approval_unavailable"
    );
    println!("PASS unsupported Codex Manual fails before launch");
    // Codex's helper agents: their work is the film's, shown as activity; their messages and the
    // end of their turns are not the film turn's.
    let helped = exercise(film, "codex", "auto", "helpers", true)?;
    let names: Vec<_> = helped.iter().map(|e| e["event"].as_str().unwrap_or("")).collect();
    ensure!(
        names == ["session_started", "activity", "approval_request", "activity", "activity", "approval_request", "message", "completed"],
        "{names:?} {helped:?}"
    );
    let actions: Vec<_> = helped.iter().filter(|e| e["event"] == "activity").map(|e| e["action"].as_str().unwrap_or("")).collect();
    ensure!(actions == ["count the lines", "read the brief", "make a preview"], "{actions:?}");
    ensure!(helped.iter().all(|e| e["text"] != "37 lines"), "a helper's message became the film's: {helped:?}");
    println!("PASS a helper the film's thread started, and its helper, work inside the film turn");
    // Threads none of the film's threads started (Codex's own memory work in 0.166, or one another
    // top-level thread started) aren't the film's: their steps aren't shown, their questions are
    // declined, and the film's turn finishes. 0.8.1 stopped the turn ("Codex reported work for a
    // different film session"), so a chat lost its reply whenever Codex tidied its memories.
    for prompt in ["memory", "stranger"] {
        let other = exercise(film, "codex", "auto", prompt, true)?;
        let names: Vec<_> = other.iter().map(|e| e["event"].as_str().unwrap_or("")).collect();
        ensure!(
            names == ["session_started", "activity", "approval_request", "message", "completed"],
            "{prompt}: {names:?} {other:?}"
        );
        let actions: Vec<_> = other.iter().filter(|e| e["event"] == "activity").map(|e| e["action"].as_str().unwrap_or("")).collect();
        ensure!(actions == ["make a preview"], "{prompt}: another thread's step was shown: {actions:?}");
        ensure!(other.iter().all(|e| e["text"] != "memories tidied"), "{prompt}: another thread's message became the film's: {other:?}");
        println!("PASS {prompt}: work from a thread the film didn't start is passed over and the film's turn finishes");
    }
    // A film chat's turn keeps the film's folder where it is, but lets the film's own files be
    // published inside it meanwhile: 0.9.1 held the folder without write sharing for the whole
    // turn, so the Assets dock's refresh failed ("used by another process", os error 32) and the
    // film couldn't go to the Recycle Bin until the chat finished.
    fs::write(film.join("asset-index.json"), "{\"version\":1,\"assets\":[{\"file\":\"old\"}]}")?;
    let published = exercise(film, "claude", "manual", "publish", false)?;
    let said: Vec<_> = published.iter().filter(|e| e["event"] == "message").map(|e| e["text"].as_str().unwrap_or("")).collect();
    ensure!(said == ["published"], "the asset index couldn't be published during the chat's turn: {said:?} {published:?}");
    ensure!(fs::read_to_string(film.join("asset-index.json"))?.contains("\"assets\":[]"), "the published index isn't the film's");
    println!("PASS the film's asset index is published while its chat's turn runs");
    let end = std::time::Instant::now();
    ensure!(
        exercise(film, "claude", "manual", "stop", false)?
            .last()
            .unwrap()["code"]
            == "stopped"
            && end.elapsed() < Duration::from_secs(10)
    );
    println!("PASS Stop ends a blocked native turn");
    let limit = exercise(film, "claude", "manual", "limit", false)?;
    ensure!(
        limit.last().unwrap()["event"] == "provider_limit"
            && limit.last().unwrap()["resets_at"] == "2026-11-30T03:00:00Z",
        "{limit:?}"
    );
    println!("PASS subscription pause carries the provider reset time");
    Ok(())
}
