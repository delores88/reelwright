use super::*;

pub(super) fn before_first_input() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("film");
    let local = temp.path().join("local");
    fs::create_dir_all(&root)?;
    fs::write(root.join("brief.md"), "Show the lamp.")?;
    let selected = temp.path().join("lamp.txt");
    let payload = b"A selected lamp.";
    fs::write(&selected, payload)?;
    let picked_id = hex::encode(Sha256::digest(payload));
    let marker = temp.path().join("before-input");
    let turn = temp.path().join("first-turn");
    let fixture = env::current_exe()?;
    let cmd = || {
        let mut c = Command::new(ENGINE);
        c.args(["stage", "script", "--provider", "codex", "--project"])
            .arg(&root)
            .env("LOCALAPPDATA", &local)
            .env("RW_CODEX_EXE", &fixture)
            .env("RW_FIXTURE_SCOPE", "restart")
            .env("RW_FIXTURE_PICKED_ID", &picked_id)
            .env("RW_FIXTURE_MCP_MARKER", &turn);
        c
    };
    let mut stage = cmd()
        .arg("--attach")
        .arg(&selected)
        .env("RW_FIXTURE_PREFLIGHT_PAUSE", &marker)
        .stdout(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !marker.exists() {
        if stage.try_wait()?.is_some() || Instant::now() > deadline {
            let _ = stage.kill();
            let out = stage.wait_with_output()?;
            anyhow::bail!(
                "fixture did not reach its pre-input checkpoint: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
        thread::sleep(Duration::from_millis(15));
    }
    ensure!(!turn.exists());
    stage.kill()?;
    stage.wait()?;
    let record: Value = serde_json::from_slice(&fs::read(root.join(".rw-script-session.json"))?)?;
    ensure!(record["session_id"].is_string() && record["attachments"][0]["id"] == picked_id);
    let state = root.join(".rw-script-session.json");
    for field in ["attachments", "run", "session_id", "options"] {
        let mut changed = record.clone();
        changed[field] = match field {
            "attachments" => json!([]),
            "run" => json!(7),
            "options" => json!({"model":"unselected","effort":"high","behavior":"proceed"}),
            _ => json!("12345678-1234-1234-1234-123456789aaa"),
        };
        fs::write(&state, serde_json::to_vec(&changed)?)?;
        let rejected = cmd().output()?;
        ensure!(
            !rejected.status.success()
                && !turn.exists()
                && String::from_utf8_lossy(&rejected.stdout).contains("differ"),
            "modified {field} accepted or unrelated error: {}",
            String::from_utf8_lossy(&rejected.stdout)
        );
        println!("PASS local selection refused changed {field} before a provider input");
    }
    fs::write(&state, serde_json::to_vec(&record)?)?;
    let output = cmd().arg("--attach").arg(&selected).output()?;
    ensure!(
        output.status.success() && turn.is_file(),
        "resume did not return a result: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(root.join("script.json"))?)?["title"]
            == "Recovered lamp"
    );
    println!(
        "PASS stopped native writer after thread creation before first input; resumed same fixture thread received exact picked attachment ID and finished the script"
    );
    Ok(())
}
pub(super) fn claude_fixture() -> Result<()> {
    let args = env::args().collect::<Vec<_>>();
    let value = |flag: &str| {
        args.windows(2)
            .find_map(|p| (p[0] == flag).then_some(p[1].as_str()))
    };
    ensure!(
        value("--permission-mode") == Some("dontAsk")
            && value("--permission-prompts") == Some("none")
    );
    ensure!(value("--tools") == Some("") && args.iter().any(|a| a == "--strict-mcp-config"));
    ensure!(
        value("--allowedTools")
            == Some(
                "mcp__reelwright__ask_user,mcp__reelwright__read_attachment,mcp__reelwright__script_format"
            )
    );
    let mut lines = io::stdin().lock().lines();
    let input: Value = serde_json::from_str(&lines.next().context("missing selected input")??)?;
    ensure!(
        input["message"]["content"]
            .as_array()
            .context("missing blocks")?
            .iter()
            .any(|v| v["text"]
                .as_str()
                .is_some_and(|s| s.contains("selected lamp")))
    );
    emit(
        json!({"type":"control_request","request_id":"fixture-unsupported","request":{"subtype":"can_use_tool","tool_name":"unlisted_fixture_tool","input":{}}}),
    );
    let response: Value = serde_json::from_str(&lines.next().context("missing refusal")??)?;
    ensure!(
        response["response"]["request_id"] == "fixture-unsupported"
            && response["response"]["response"]["behavior"] == "deny"
    );
    let script = json!({"title":"Scoped lamp","scenes":[{"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]});
    emit(
        json!({"session_id":"12345678-1234-1234-1234-123456789abc","type":"result","subtype":"success","result":script.to_string()}),
    );
    Ok(())
}

pub(super) fn claude_permissions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("film");
    fs::create_dir(&root)?;
    let picked = tmp.path().join("selected.txt");
    fs::write(&picked, "A selected lamp.")?;
    fs::write(root.join("brief.md"), "Describe the lamp.")?;
    let output = Command::new(ENGINE)
        .args(["stage", "script", "--provider", "claude", "--project"])
        .arg(&root)
        .arg("--attach")
        .arg(&picked)
        .env("LOCALAPPDATA", tmp.path())
        .env("RW_CLAUDE_EXE", env::current_exe()?)
        .env("RW_FIXTURE_SCOPE", "scoped_claude")
        .output()?;
    ensure!(
        output.status.success() && root.join("script.json").is_file(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    ensure!(!String::from_utf8_lossy(&output.stdout).contains("NeedsAnswer"));
    println!(
        "PASS Claude fixture observed exactly three scoped preapprovals and automatic denial of an unlisted tool without a host prompt"
    );
    Ok(())
}
