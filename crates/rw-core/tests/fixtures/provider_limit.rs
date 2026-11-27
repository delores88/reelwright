//! The normal Make coordinator runs this executable in place of its writer.
//! No provider process is started. The fixture writes the writer's paused record.
use super::*;

const REQUEST: &str = "71";

fn receipt(provider: &str) -> Value {
    let mut row = json!({"ok":true,"status":"provider_limit","event":"provider_limit",
        "code":"usage_limit_exceeded","provider":provider,"stage":"script","request_id":REQUEST,"resets_at":null});
    if provider == "codex" {
        row["resets_at"] = json!("2026-11-27T13:45:00Z");
        row["reset_hint"] = json!("November 27 at 13:45 UTC");
    }
    row
}

pub(super) fn writer() -> Result<()> {
    let folder = PathBuf::from(arg("--project")?);
    let provider = arg("--provider")?;
    let path = folder.join(".rw-script-session.json");
    if path.exists() {
        let mut saved = rw_core::project::read(&path)?;
        if saved["provider"] != provider {
            println!(
                "{}",
                json!({"ok":false,"code":"different_provider","message":"A different provider owns this request."})
            );
            return Ok(());
        }
        ensure!(saved["run"] == 71 && saved["session_id"] == "bound-session");
        ensure!(
            rw_core::project::read(&folder.join("state.json"))?["stages"]["script"]["report"]
                == receipt(&provider)
        );
        saved["status"] = json!("awaiting_user");
        saved["questions"] = json!([{"question_id":"71-q1","text":"Which photograph?",
            "options":[],"allow_text":true,"source":"writer"}]);
        rw_core::project::write(&path, &saved)?;
        println!(
            "{}",
            json!({"ok":true,"event":"NeedsAnswer","stage":"script","status":"awaiting_user",
            "provider":provider,"request_id":REQUEST,"question_id":"71-q1","question":"Which photograph?"})
        );
    } else {
        let paused = receipt(&provider);
        rw_core::project::write(
            &path,
            &json!({"run":71,"provider":provider,"stage":"script","status":"provider_limit",
            "session_id":"bound-session","brief":fs::read_to_string(folder.join("brief.md"))?,
            "event":paused["event"],"code":paused["code"],"resets_at":paused["resets_at"],
            "reset_hint":paused["reset_hint"],
            "options":{"behavior":"proceed"},"attachments":[],"questions":[],"result":paused}),
        )?;
        println!("{paused}");
    }
    Ok(())
}

pub(super) fn verify() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    for (provider, other) in [("codex", "claude"), ("claude", "codex")] {
        let folder = scratch.path().join(provider);
        fs::create_dir(&folder)?;
        fs::write(folder.join("brief.md"), "Make a quiet photo essay.")?;
        let make = |chosen: Option<&str>| -> Result<Value> {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_rw"));
            cmd.args(["film", "make"])
                .arg(&folder)
                .arg("--agents")
                .arg(env::current_exe()?)
                .env("LOCALAPPDATA", scratch.path().join("profile"))
                .env("RW_FIXTURE_PROVIDER_LIMIT", "1");
            if let Some(name) = chosen {
                cmd.args(["--provider", name]);
            }
            let output = cmd.output()?;
            let lines = std::str::from_utf8(&output.stdout)?
                .lines()
                .map(serde_json::from_str)
                .collect::<Result<Vec<Value>, _>>()?;
            let last = lines.last().context("Missing film result.")?;
            ensure!(
                last["ok"] == output.status.success()
                    && lines
                        .iter()
                        .all(|r| r["stage"].is_null() || r["stage"] == "script"),
                "Unexpected exit or downstream stage: {lines:?}"
            );
            Ok(last.clone())
        };
        let state = || rw_core::project::read(&folder.join("state.json"));
        let paused = make(Some(provider))?;
        ensure!(
            paused == receipt(provider),
            "Lost provider limit receipt: {paused}"
        );
        ensure!(
            state()?["stages"]["script"]["status"] == "provider_limit"
                && state()?["stages"]["script"]["report"] == paused
        );
        ensure!(
            make(Some(other))?["ok"] == false && state()?["stages"]["script"]["report"] == paused,
            "A refused resume replaced the limit receipt."
        );
        let resumed = make(None)?;
        ensure!(
            resumed["status"] == "awaiting_user"
                && resumed["request_id"] == REQUEST
                && resumed["provider"] == provider,
            "Explicit Make lost the paused writer identity: {resumed}"
        );
        let current = state()?;
        ensure!(
            current["stages"]["script"]["report"] == resumed
                && current["stages"].as_object().unwrap().len() == 1
        );
        ensure!(!folder.join("script.json").exists() && !folder.join("out/film.mp4").exists());
    }
    println!(
        "Provider limit receipts and explicit Make resume passed for both providers, with a known and an unknown reset."
    );
    Ok(())
}
