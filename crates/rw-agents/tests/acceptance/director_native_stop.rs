//! A real Director and native MCP launch a fixture editor whose child waits at
//! publication. Stop must enter the history store and tear down the entire
//! owned job including that child before the terminal response is returned.
use super::ENGINE;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{OpenProcess, WaitForSingleObject},
};

pub(super) fn publication() -> Result<()> {
    let dir = PathBuf::from(env::args_os().nth(2).context("Missing film directory.")?);
    fs::write(dir.join("publisher.tmp"), std::process::id().to_string())?;
    fs::rename(dir.join("publisher.tmp"), dir.join("publisher.pid"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !dir.join("release").exists() {
        ensure!(Instant::now() < deadline, "The test publication timed out.");
        thread::sleep(Duration::from_millis(10));
    }
    fs::write(dir.join("published"), b"late native publication")?;
    Ok(())
}

pub(super) fn editor() -> Result<()> {
    let dir = env::args_os().nth(3).context("Missing admitted project.")?;
    let mut data = String::new();
    io::stdin().lock().read_line(&mut data)?;
    let req: Value = serde_json::from_str(&data)?;
    ensure!(req["command"] == env::var("RW_FIXTURE_STOP_ACTION")?);
    let status = Command::new(env::current_exe()?)
        .arg("--deferred-publish")
        .arg(dir)
        .status()?;
    ensure!(status.success(), "Fixture publisher stopped.");
    println!("{{\"ok\":true,\"changed\":true}}");
    Ok(())
}

fn host(
    action: &str,
    film: &Path,
    profile: &Path,
    bin: &Path,
    tool: &str,
    body: &Value,
) -> Result<Child> {
    let mut process = Command::new(ENGINE)
        .args(["director", action, "--project"])
        .arg(film)
        .env("LOCALAPPDATA", profile)
        .env("RW_FIXTURE_SCOPE", "director_edits")
        .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
        .env("RW_CODEX_EXE", env::current_exe()?)
        .env("RW_FIXTURE_EDITOR_HOME", bin)
        .env("RW_FIXTURE_STOP_ACTION", tool)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    writeln!(process.stdin.take().unwrap(), "{body}")?;
    Ok(process)
}

fn result(mut child: Child, deadline: Instant) -> Result<Value> {
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Director did not acknowledge Stop before the publication gate.");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Director fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let line = output
        .stdout
        .split(|b| *b == b'\n')
        .rfind(|line| !line.is_empty())
        .context("Missing host response.")?;
    Ok(serde_json::from_slice(line)?)
}

pub(super) fn verify() -> Result<()> {
    let root = tempfile::tempdir()?;
    let bin = root.path().join("bin");
    fs::create_dir(&bin)?;
    fs::copy(
        Path::new(ENGINE).with_file_name("rw-agent-mcp.exe"),
        bin.join("rw-agent-mcp.exe"),
    )?;
    fs::copy(env::current_exe()?, bin.join("rw.exe"))?;
    for command in ["render_film", "asset_index", "mix_preview"] {
        let film = root.path().join(command);
        let profile = film.join("local");
        fs::create_dir_all(&profile)?;
        let id = "stop-long-tool";
        let payload = json!({"request_id":id,"provider":"codex","text":"Run the selected production step.","options":{"behavior":"proceed"}});
        let mut run = host("send", &film, &profile, &bin, command, &payload)?;
        let ready = film.join("publisher.pid");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready.exists() {
            ensure!(
                run.try_wait()?.is_none() && Instant::now() < deadline,
                "The {command} fixture did not reach publication."
            );
            thread::sleep(Duration::from_millis(10));
        }
        let pid = fs::read_to_string(ready)?.parse()?;
        let raw = unsafe { OpenProcess(0x0010_0000, 0, pid) };
        ensure!(
            !raw.is_null(),
            "Could not pin the fixture publisher process."
        );
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let pending: Value = serde_json::from_slice(&fs::read(
            film.join("director")
                .join(format!("turn-{}.json", hex::encode(id))),
        )?)?;
        ensure!(
            pending["pending_native"]["command"] == command
                && pending["pending_native"]["request_sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64)
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let stop = result(
            host(
                "stop",
                &film,
                &profile,
                &bin,
                command,
                &json!({"request_id":id}),
            )?,
            deadline,
        )?;
        ensure!(stop["data"]["status"] == "stopping");
        let terminal = result(run, deadline)?;
        ensure!(terminal["data"]["status"] == "stopped" && terminal["data"]["edits"] == json!([]));
        ensure!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_OBJECT_0,
            "The {command} publisher survived a terminal stopped receipt."
        );
        fs::write(film.join("release"), b"publish now")?;
        let replay = result(
            host("send", &film, &profile, &bin, command, &payload)?,
            Instant::now() + Duration::from_secs(5),
        )?;
        ensure!(replay["data"]["status"] == "stopped" && !film.join("published").exists());
        println!(
            "PASS Stop during native {command}: history remained accessible, child exited before terminal receipt, identical replay preserved stopped turn"
        );
    }
    Ok(())
}
