//! Native coordinator, writer, SDK helper and sidecar contract; only the provider is simulated.
use super::*;

fn result(command: &mut Command) -> Result<Value> {
    let output = command.output()?;
    let stdout = String::from_utf8(output.stdout)?;
    let event: Value = serde_json::from_str(stdout.lines().last().context("missing result")?)
        .with_context(|| format!("invalid result: {stdout}"))?;
    ensure!(
        event["ok"] == output.status.success(),
        "inconsistent structured status"
    );
    Ok(event)
}

pub(super) fn verify(bin: &Path) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("film with spaces");
    fs::create_dir(&project)?;
    fs::write(project.join("brief.md"), "Show a desk lamp.")?;
    let selected = temp.path().join("lamp facts.txt");
    let second = temp.path().join("color.txt");
    fs::write(&selected, b"One desk lamp.")?;
    fs::write(&second, b"Green.")?;
    let fixture = env::current_exe()?;
    let make = |p: &Path| {
        let mut cmd = Command::new(bin.join("rw.exe"));
        cmd.args(["film", "make"])
            .arg(p)
            .arg("--agents")
            .arg(bin.join("rw-agents.exe"))
            .env("LOCALAPPDATA", temp.path().join("local"))
            .env("RW_CODEX_EXE", &fixture)
            .env("RW_CLAUDE_EXE", &fixture)
            .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
            .env("RW_FIXTURE_AUTH_STATE", "expired");
        cmd
    };
    let auth = |event: Value| -> Result<()> {
        ensure!(
            event["event"] == "NeedsSignIn"
                && event["provider"] == "codex"
                && event["reason"] == "expired",
            "expected synthetic expired Codex account, received {event}"
        );
        Ok(())
    };
    auth(result(
        make(&project)
            .args([
                "--provider",
                "codex",
                "--model",
                "fixture-model",
                "--effort",
                "high",
                "--behavior",
                "proceed",
                "--review-script",
                "stop",
                "--attach",
            ])
            .arg(&selected)
            .arg("--attach")
            .arg(&second),
    )?)?;
    let record_path = project.join(".rw-script-session.json");
    let initial: Value = serde_json::from_slice(&fs::read(&record_path)?)?;
    ensure!(
        initial["options"] == json!({"model":"fixture-model","effort":"high","behavior":"proceed"})
            && initial["attachments"]
                .as_array()
                .is_some_and(|files| files.len() == 2)
            && initial["attachments"][0]["name"] == "lamp facts.txt"
            && initial["attachments"][1]["name"] == "color.txt"
    );
    auth(result(
        make(&project)
            .args(["--effort", "high", "--attach"])
            .arg(&selected)
            .arg("--attach")
            .arg(&second),
    )?)?;
    for (flag, value) in [
        ("--model", "auto"),
        ("--effort", "auto"),
        ("--behavior", "ask_before_large_changes"),
    ] {
        let event = result(make(&project).args([flag, value]))?;
        ensure!(
            event["ok"] == false
                && event["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("cannot replace settings")),
            "override {flag} {value} unexpectedly accepted: {event}"
        );
    }
    let stored_names = || -> Result<std::collections::BTreeSet<_>> {
        Ok(fs::read_dir(project.join("attachments"))?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<_>>()?)
    };
    let before_change = stored_names()?;
    fs::write(&selected, b"Changed contents.")?;
    let changed = result(
        make(&project)
            .arg("--attach")
            .arg(&selected)
            .arg("--attach")
            .arg(&second),
    )?;
    ensure!(
        changed["message"]
            .as_str()
            .is_some_and(|s| s.contains("cannot replace settings"))
    );
    ensure!(
        stored_names()? == before_change,
        "changed file was copied into the film"
    );
    fs::remove_file(selected)?;
    fs::remove_file(second)?;
    auth(result(&mut make(&project))?)?;
    let resumed: Value = serde_json::from_slice(&fs::read(record_path)?)?;
    for field in ["run", "provider", "options", "attachments"] {
        ensure!(initial[field] == resumed[field], "retry changed {field}");
    }
    ensure!(!project.join("voice").exists() && !project.join("render").exists());
    println!(
        "PASS rw film make forwarded model, high effort, proceed and two files to real rw-agents; partial confirmation reused the same request; changed flags/bytes refused; missing source files and omitted provider resumed the original selection"
    );

    let unavailable = result(
        make(&project)
            .env("RW_FIXTURE_AUTH_STATE", "synthetic-subscription")
            .env("RW_FIXTURE_OLD_PICKER", "yes"),
    )?;
    ensure!(
        unavailable["ok"] == false
            && unavailable["message"]
                .as_str()
                .is_some_and(|s| s.contains("cannot confirm this model or effort")),
        "{unavailable}"
    );
    let ready = result(
        make(&project)
            .env("RW_FIXTURE_AUTH_STATE", "synthetic-subscription")
            .env("RW_FIXTURE_SCOPE", "restart")
            .env("RW_FIXTURE_CONFIRM_PICKER", "yes")
            .env(
                "RW_FIXTURE_PICKED_ID",
                initial["attachments"][0]["id"].as_str().unwrap(),
            ),
    )?;
    ensure!(
        ready["status"] == "awaiting_review" && project.join("script.json").is_file(),
        "{ready}"
    );
    println!(
        "PASS signed-in fixture model inventory and native turn received the saved model, high effort, proceed behavior and original content-addressed attachment"
    );

    let finished: Value =
        serde_json::from_slice(&fs::read(project.join(".rw-script-session.json"))?)?;
    ensure!(
        finished["run"] == initial["run"]
            && finished["options"] == initial["options"]
            && finished["attachments"] == initial["attachments"]
    );
    println!(
        "PASS unavailable picker refused before a turn; retry after failure used the same request and original selections"
    );

    let approved = temp.path().join("approved");
    fs::create_dir(&approved)?;
    let brief = b"A lamp.";
    fs::write(approved.join("brief.md"), brief)?;
    fs::write(
        approved.join("script.json"),
        serde_json::to_vec(&json!({"title":"Lamp","scenes":[
        {"id":"s01","template":"title","params":{"title":"Lamp"},"narration":["The lamp shines."]}]}))?,
    )?;
    fs::write(
        approved.join("state.json"),
        serde_json::to_vec(&json!({"stages":{"script":{
        "status":"done","inputs":hex::encode(Sha256::digest(brief))}}}))?,
    )?;
    let voice = bin.join("rw-voice.exe");
    let motion = bin.join("rw-motion.exe");
    for (exe, id) in [(&voice, "rw-voice"), (&motion, "rw-motion")] {
        let report = result(Command::new(exe).arg("--protocol-version"))?;
        ensure!(report == json!({"ok":true,"sidecar":id,"film_protocol":1}));
    }
    let after_review = |voice: &Path, motion: &Path| -> Result<Value> {
        result(
            make(&approved)
                .args(["--review-script", "skip", "--voice"])
                .arg(voice)
                .arg("--motion")
                .arg(motion),
        )
    };
    let missing = after_review(&voice, &temp.path().join("missing.exe"))?;
    ensure!(
        missing["message"]
            .as_str()
            .is_some_and(|s| s.contains("missing rw-motion")),
        "{missing}"
    );
    let old = after_review(&voice, &fixture)?;
    ensure!(
        old["message"]
            .as_str()
            .is_some_and(|s| s.contains("incompatible rw-motion")),
        "{old}"
    );
    let swapped = after_review(&motion, &voice)?;
    ensure!(
        swapped["message"]
            .as_str()
            .is_some_and(|s| s.contains("incompatible rw-voice")),
        "{swapped}"
    );
    ensure!(!approved.join("voice").exists() && !approved.join("render").exists());
    let admitted = after_review(&voice, &motion)?;
    ensure!(
        admitted["message"]
            .as_str()
            .is_some_and(|s| s.contains("--weights is required")),
        "{admitted}"
    );
    println!(
        "PASS fresh rw-voice and rw-motion protocol 1 admitted; missing, version 0 and swapped sidecars refused before narration/render"
    );
    Ok(())
}
