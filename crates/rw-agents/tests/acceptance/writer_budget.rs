//! Real elapsed time, the installed writer SDK and an isolated native-provider fixture.
//! This slow check runs only when explicitly selected with --writer-budget.
use super::*;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    process::{Child, ExitStatus},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{OpenProcess, WaitForSingleObject},
};

const ACTIVE_SECONDS: u64 = 185;

pub(super) fn turn(mode: &str, sdk: u32) -> Result<Value> {
    // The real SDK has already returned the composed schema on this native turn.
    let ready = PathBuf::from(env::var_os("RW_FIXTURE_WRITER_READY").context("missing test path")?);
    let tmp = ready.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(&[std::process::id(), sdk])?)
        .context("write fixture process IDs")?;
    fs::rename(tmp, ready).context("publish fixture process IDs")?;
    match mode {
        "default" => thread::sleep(Duration::from_secs(ACTIVE_SECONDS)),
        "timeout" | "cancel" => {
            thread::sleep(Duration::from_secs(30));
            anyhow::bail!("writer failed to stop the test provider within thirty seconds")
        }
        _ => anyhow::bail!("unknown writer budget fixture"),
    }
    Ok(json!({"aspect_ratio":"16:9","style":null,"brand":null,
        "script":{"version":2,"title":"Daybreak","scenes":[{"id":"s",
            "timing":{"kind":"silent","duration_ms":400},
            "layers":[{"id":"paper","kind":"shape","shape":"rect","fill":"#eeeecc"}]}]}}))
}

// Keep the process object itself so PID recycling cannot make a cleanup check pass.
fn pin(pid: u32) -> Result<OwnedHandle> {
    let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    ensure!(!handle.is_null(), "could not open fixture process {pid}");
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Running {
    fn finish(&mut self, deadline: Instant) -> Result<ExitStatus> {
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status);
            }
            ensure!(
                Instant::now() < deadline,
                "fixture process exceeded its test deadline"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn verify_mode(bin: &Path, mode: &str, root: &Path) -> Result<()> {
    let film = root.join(mode);
    fs::create_dir(&film)?;
    fs::write(
        film.join("brief.md"),
        "Make a silent landscape film called Daybreak.",
    )?;
    let profile = film.join("local");
    // The active film pins its ancestors against rename on Windows. Publish
    // the fixture handshake in a sibling directory outside that chain.
    let ready = root.join("control").join(format!("{mode}-ready.json"));
    let agents = bin.join("rw-agents.exe");
    let mut make = Command::new(bin.join("rw.exe"));
    make.args(["film", "make"])
        .arg(&film)
        .args([
            "--provider",
            "codex",
            "--behavior",
            "proceed",
            "--review-script",
            "stop",
            "--agents",
        ])
        .arg(&agents)
        .env("LOCALAPPDATA", &profile)
        .env("RW_CODEX_EXE", env::current_exe()?)
        .env("RW_AGENT_MCP_EXE", bin.join("rw-agent-mcp.exe"))
        .env("RW_FIXTURE_SCOPE", "composition")
        .env("RW_FIXTURE_WRITER_BUDGET", mode)
        .env("RW_FIXTURE_WRITER_READY", &ready)
        .stdout(Stdio::piped());
    if mode == "timeout" {
        make.args(["--script-timeout-seconds", "5"]);
    }
    let started = Instant::now();
    let mut run = Running(make.spawn()?);
    let stdout = run.0.stdout.take().unwrap();
    // Timestamp arrival at the reader. A run that buffers all heartbeats until
    // completion cannot pass merely by printing plausible elapsed values.
    let reader = thread::spawn(move || -> Result<Vec<(Instant, Value)>> {
        io::BufReader::new(stdout)
            .lines()
            .map(|line| {
                let line = line?;
                Ok((Instant::now(), serde_json::from_str(&line)?))
            })
            .collect()
    });
    while !ready.try_exists()? {
        if run.0.try_wait()?.is_some() {
            let rows = reader.join().unwrap()?;
            anyhow::bail!("{mode}: did not reach a nested SDK turn: {:?}", rows.last());
        }
        ensure!(
            started.elapsed() < Duration::from_secs(20),
            "{mode}: provider did not enter the turn"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let ids: [u32; 2] = serde_json::from_slice(&fs::read(ready)?)?;
    let handles = [pin(ids[0])?, pin(ids[1])?];
    let record = || -> Result<Value> {
        Ok(serde_json::from_slice(&fs::read(
            film.join(".rw-script-session.json"),
        )?)?)
    };
    let request = record()?["run"]
        .as_u64()
        .context("missing active writer id")?
        .to_string();
    if mode == "cancel" {
        let mut cancel = Running(
            Command::new(&agents)
                .arg("cancel")
                .arg("--project")
                .arg(&film)
                .args(["--request-id", &request])
                .env("LOCALAPPDATA", &profile)
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let status = cancel.finish(Instant::now() + Duration::from_secs(8))?;
        let receipt: Value = serde_json::from_reader(cancel.0.stdout.take().unwrap())?;
        ensure!(
            status.success()
                && receipt["status"] == "cancelled"
                && receipt["request_id"] == request,
            "cancel did not stop its active writer: {receipt}"
        );
        for process in &handles {
            ensure!(
                unsafe { WaitForSingleObject(process.as_raw_handle(), 1000) } == WAIT_OBJECT_0,
                "a provider process survived its confirmed cancellation"
            );
        }
    }
    let limit = if mode == "default" {
        ACTIVE_SECONDS + 35
    } else {
        20
    };
    let status = run.finish(started + Duration::from_secs(limit))?;
    let rows = reader.join().unwrap()?;
    let (_, last) = rows.last().context("missing film result")?;
    let budget = if mode == "timeout" { 5 } else { 900 };
    ensure!(
        rows.iter().any(|(_, v)| v["stage"] == "script"
            && v["status"] == "running"
            && v["request_id"] == request
            && v["budget_seconds"] == budget),
        "the coordinator did not relay the writer's request identity and budget"
    );
    for (desc, process) in ["provider", "SDK"].into_iter().zip(handles) {
        ensure!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 1000) } == WAIT_OBJECT_0,
            "{mode}: {desc} survived its terminal writer result"
        );
    }
    let saved = record()?;
    if mode == "default" {
        ensure!(
            status.success()
                && last["status"] == "awaiting_review"
                && last["writer"]["attempts"] == 1
                && last["writer"]["request_id"] == request
                && last["draft"]["script"]["title"] == "Daybreak",
            "the single slow turn did not produce its reviewed draft: {last}"
        );
        let mut previous = started;
        let mut elapsed = 0;
        let mut count = 0;
        for (at, event) in rows.iter().filter(|(_, v)| v["event"] == "writer_progress") {
            let next = event["elapsed_s"]
                .as_u64()
                .context("missing progress time")?;
            ensure!(
                event["stage"] == "script"
                    && event["status"] == "writing"
                    && event["message"] == "Still writing"
                    && event["request_id"] == request
                    && event["budget_seconds"] == 900
                    && next > elapsed,
                "bad progress identity or clock: {event}"
            );
            ensure!(
                at.duration_since(previous) < Duration::from_secs(30),
                "missing periodic writer progress"
            );
            previous = *at;
            elapsed = next;
            count += 1;
        }
        ensure!(
            count >= 15
                && elapsed >= 170
                && previous.duration_since(started) >= Duration::from_secs(165)
                && started.elapsed() >= Duration::from_secs(ACTIVE_SECONDS),
            "insufficient live progress ({count} events, last at {elapsed}s)"
        );
        println!(
            "PASS default budget: one {ACTIVE_SECONDS}s writer turn reached review, with {count} live progress events"
        );
    } else {
        ensure!(
            !film.join("script.json").exists()
                && !film
                    .join("handoffs")
                    .join(format!("draft-{request}.json"))
                    .exists()
                && saved["result"].is_null(),
            "{mode}: writer published a draft"
        );
        ensure!(
            saved["status"]
                == if mode == "timeout" {
                    "failed"
                } else {
                    "cancelled"
                },
            "{mode}: wrong durable writer status: {}",
            saved["status"]
        );
        if mode == "timeout" {
            let message = last["message"].as_str().unwrap_or_default();
            ensure!(
                !status.success()
                    && (message.contains("budget")
                        || message.contains("timeout")
                        || message.contains("deadline")
                        || message.contains("timed out")),
                "the explicit budget did not expire: {last}"
            );
        } else {
            ensure!(
                status.success() && last["status"] == "cancelled" && last["request_id"] == request,
                "the coordinator did not return the confirmed cancellation: {last}"
            );
            let state: Value = serde_json::from_slice(&fs::read(film.join("state.json"))?)?;
            ensure!(
                state["stages"]["script"]["status"] == "cancelled"
                    && state["stages"]["script"]["report"] == *last,
                "the saved film lost its cancellation receipt"
            );
        }
        println!("PASS {mode}: waiting provider and its SDK exited, no draft was published");
    }
    Ok(())
}

pub(super) fn verify(source: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let bin = root.path().join("bin");
    fs::create_dir(&bin)?;
    fs::create_dir(root.path().join("control"))?;
    // Holding the target-dir binaries open blocks separate Windows relinks.
    for name in ["rw.exe", "rw-agents.exe", "rw-agent-mcp.exe"] {
        fs::copy(source.join(name), bin.join(name))?;
    }
    for mode in ["timeout", "cancel", "default"] {
        verify_mode(&bin, mode, root.path())?;
    }
    Ok(())
}
