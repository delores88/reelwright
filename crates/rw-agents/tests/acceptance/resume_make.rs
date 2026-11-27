//! Exercise both stage-lock handoffs around a real delegated writer retry.
use super::*;

fn last(out: std::process::Output) -> Result<Value> {
    let text = String::from_utf8(out.stdout)?;
    let row: Value = serde_json::from_str(text.lines().last().context("missing CLI receipt")?)?;
    ensure!(row["ok"] == out.status.success(), "{text}");
    Ok(row)
}

pub(super) fn replace_before_admission() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let dir = env::var_os("RW_FIXTURE_REPLACE_AT_ADMISSION").context("missing project")?;
    let film = Path::new(&dir);
    let run = env::var("RW_FIXTURE_EXPECTED_ID")?;
    let engine = env::var_os("RW_FIXTURE_WRITER").context("missing writer executable")?;
    let session = film.join(".rw-script-session.json");
    let saved: Value = serde_json::from_slice(&fs::read(&session)?)?;
    let base = saved["composition"]["base_revision"]
        .as_str()
        .context("missing base")?;
    let stopped = last(
        Command::new(&engine)
            .args(["cancel", "--project"])
            .arg(film)
            .args(["--request-id", &run])
            .output()?,
    )?;
    ensure!(
        stopped["status"] == "cancelled" && stopped["request_id"] == run,
        "{stopped}"
    );
    let replacement = last(
        Command::new(&engine)
            .args(["stage", "script", "--project"])
            .arg(film)
            .args(["--provider", "claude", "--composition-base", base])
            .output()?,
    )?;
    ensure!(
        replacement["status"] == "provider_limit" && replacement["request_id"] != run,
        "{replacement}"
    );
    fs::write(film.with_file_name("replacement.json"), fs::read(session)?)?;
    // Forward exactly the arguments supplied by Make, including its expected ID.
    let code = Command::new(&engine)
        .args(args)
        .status()?
        .code()
        .unwrap_or(1);
    std::process::exit(code);
}

pub(super) fn cancel_after_pause() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let dir = env::var_os("RW_FIXTURE_CANCEL_AFTER_PAUSE").context("missing project")?;
    let film = Path::new(&dir);
    let run = env::var("RW_FIXTURE_EXPECTED_ID")?;
    let engine = env::var_os("RW_FIXTURE_WRITER").context("missing writer executable")?;
    // Pass the real writer's progress and final pause to Make. Make cannot
    // reacquire its lock until this delegated wrapper closes stdout and exits.
    ensure!(
        Command::new(&engine).args(args).status()?.success(),
        "retry failed"
    );
    let session = film.join(".rw-script-session.json");
    let paused: Value = serde_json::from_slice(&fs::read(&session)?)?;
    ensure!(paused["status"] == "provider_limit", "{paused}");
    let stopped = last(
        Command::new(&engine)
            .args(["cancel", "--project"])
            .arg(film)
            .args(["--request-id", &run])
            .output()?,
    )?;
    ensure!(
        stopped["status"] == "cancelled" && stopped["request_id"] == run,
        "{stopped}"
    );
    fs::write(
        film.join("fixture-stop.json"),
        serde_json::to_vec(&stopped)?,
    )?;
    if env::var_os("RW_FIXTURE_REPLACE_AFTER_PAUSE").is_some() {
        let base = paused["composition"]["base_revision"]
            .as_str()
            .context("missing base")?;
        let next = last(
            Command::new(&engine)
                .args(["stage", "script", "--project"])
                .arg(film)
                .args(["--provider", "claude", "--composition-base", base])
                .output()?,
        )?;
        ensure!(
            next["status"] == "provider_limit" && next["request_id"] != run,
            "{next}"
        );
    }
    fs::write(film.join("fixture-writer.json"), fs::read(session)?)?;
    Ok(())
}

pub(super) fn verify(bin: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let film = root.path().join("film");
    fs::create_dir(&film)?;
    fs::write(film.join("brief.md"), "Make a silent lamp study.")?;
    let trace = root.path().join("turns.log");
    let fixture = env::current_exe()?;
    let make = |project: &Path| {
        let mut cmd = Command::new(bin.join("rw.exe"));
        cmd.args(["film", "make"])
            .arg(project)
            .env("RW_CODEX_EXE", &fixture)
            .env("RW_CLAUDE_EXE", &fixture)
            .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
            .env("LOCALAPPDATA", root.path().join("profile"))
            .env("RW_FIXTURE_SWITCH_DRAFT", "claude_limit")
            .env("RW_FIXTURE_WRITER", bin.join("rw-agents.exe"))
            .env("RW_FIXTURE_LIMIT_TRACE", &trace);
        cmd
    };
    let state = film.join("state.json");
    let session = film.join(".rw-script-session.json");
    let real = bin.join("rw-agents.exe");
    let paused = last(
        make(&film)
            .args([
                "--provider",
                "claude",
                "--review-script",
                "stop",
                "--agents",
            ])
            .arg(&real)
            .output()?,
    )?;
    let id = paused["request_id"]
        .as_str()
        .context("missing paused request")?;
    ensure!(paused["status"] == "provider_limit", "{paused}");
    let resumed = last(
        make(&film)
            .args(["--resume-request", id, "--agents"])
            .arg(&real)
            .output()?,
    )?;
    ensure!(
        resumed["status"] == "provider_limit" && resumed["request_id"] == id,
        "{resumed}"
    );
    let before = fs::read(&state)?;
    let index = film.join("asset-index.json");
    let index_stamp = || fs::metadata(&index)?.modified();
    let stamp = index_stamp()?;
    let stale = last(
        make(&film)
            .args(["--resume-request", id, "--agents"])
            .arg(&fixture)
            .env("RW_FIXTURE_REPLACE_AT_ADMISSION", &film)
            .env("RW_FIXTURE_EXPECTED_ID", id)
            .output()?,
    )?;
    ensure!(
        stale["code"] == "stale_writer_request",
        "Make used the replacement after its initial ID check: {stale}"
    );
    ensure!(
        fs::read(&session)? == fs::read(root.path().join("replacement.json"))?
            && fs::read(&state)? == before
            && stamp == index_stamp()?
            && fs::read_to_string(&trace)?.lines().count() == 3,
        "stale retry touched the index, state, grant selection or writer"
    );
    // A stale card must also short-circuit open-time project journal recovery.
    let mut journal: Value = serde_json::from_slice(&before)?;
    journal["pending_edit"] = json!({"interrupted":true});
    let journal = serde_json::to_vec(&journal)?;
    fs::write(&state, &journal)?;
    let stale = last(
        make(&film)
            .args(["--resume-request", id, "--review-cut", "skip", "--agents"])
            .arg(&real)
            .output()?,
    )?;
    ensure!(
        stale["code"] == "stale_writer_request" && fs::read(state)? == journal,
        "{stale}"
    );
    println!(
        "PASS exact retry retained its request; a same-provider replacement won the lock gap and received zero retry turns; the stale card left project state, asset index and pending edit intact."
    );
    let sign_in = root.path().join("sign-in");
    fs::create_dir(&sign_in)?;
    fs::write(sign_in.join("brief.md"), "Introduce the desk lamp.")?;
    let signin_make = || {
        let mut cmd = make(&sign_in);
        cmd.env_remove("RW_FIXTURE_SWITCH_DRAFT")
            .env("RW_FIXTURE_AUTH_STATE", "expired")
            .args(["--provider", "codex", "--agents"])
            .arg(&real);
        cmd
    };
    let absent = last(signin_make().args(["--resume-request", id]).output()?)?;
    ensure!(
        absent["code"] == "stale_writer_request" && fs::read_dir(&sign_in)?.count() == 1,
        "A card for another film initialized an empty project: {absent}"
    );
    let paused = last(signin_make().output()?)?;
    let id = paused["request_id"]
        .as_str()
        .context("missing sign-in request ID")?;
    ensure!(paused["status"] == "needs_sign_in", "{paused}");
    let retried = last(signin_make().args(["--resume-request", id]).output()?)?;
    ensure!(
        retried == paused,
        "Sign-in retry lost its original request: {retried}"
    );
    println!(
        "PASS a stale card created no files in a fresh project; the matching sign-in card retried its original Codex writer."
    );
    for replace in [false, true] {
        let project = root.path().join(if replace {
            "replace-after"
        } else {
            "cancel-after"
        });
        fs::create_dir(&project)?;
        fs::write(project.join("brief.md"), "Frame a lamp in silhouette.")?;
        let before = fs::read_to_string(&trace)?.lines().count();
        let paused = last(
            make(&project)
                .args(["--provider", "claude", "--agents"])
                .arg(&real)
                .output()?,
        )?;
        let id = paused["request_id"]
            .as_str()
            .context("missing request ID")?;
        ensure!(paused["status"] == "provider_limit", "{paused}");
        let mut retry = make(&project);
        retry
            .args(["--resume-request", id, "--agents"])
            .arg(&fixture)
            .env("RW_FIXTURE_EXPECTED_ID", id)
            .env("RW_FIXTURE_CANCEL_AFTER_PAUSE", &project);
        if replace {
            retry.env("RW_FIXTURE_REPLACE_AFTER_PAUSE", "1");
        }
        let result = last(retry.output()?)?;
        let stopped: Value = serde_json::from_slice(&fs::read(project.join("fixture-stop.json"))?)?;
        let state: Value = serde_json::from_slice(&fs::read(project.join("state.json"))?)?;
        let stage = &state["stages"]["script"];
        ensure!(
            fs::read(project.join(".rw-script-session.json"))?
                == fs::read(project.join("fixture-writer.json"))?,
            "Make changed the writer that won the return handoff"
        );
        ensure!(
            fs::read_to_string(&trace)?.lines().count() - before == if replace { 3 } else { 2 },
            "unexpected extra provider turn during Make reconciliation"
        );
        if replace {
            ensure!(
                result["code"] == "stale_writer_request" && stage["status"] != "provider_limit",
                "Make published the old pause after a different request took over: {result}, {stage}"
            );
            println!(
                "PASS replacement in the return handoff retained its writer and received zero extra provider turns."
            );
        } else {
            ensure!(
                result == stopped && stage["status"] == "cancelled" && stage["report"] == stopped,
                "Make returned {result} and saved {stage} after standalone Stop had returned {stopped}"
            );
            println!(
                "PASS standalone Stop in the return handoff won over the earlier pause in both the Make receipt and state.json."
            );
        }
    }
    Ok(())
}
