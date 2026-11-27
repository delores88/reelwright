use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::os::windows::{
    io::{FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{
        JobObjects::*,
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess},
    },
};

// rw is a single-purpose CLI. Enrolling it before starting a stage makes every
// descendant a job member at birth, including ffmpeg grandchildren. A hard
// kill closes rw's sole, non-inheritable job handle and terminates the tree.
pub fn contain_this_run() -> Result<()> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        ensure!(
            !job.is_null(),
            "cannot create film job: {}",
            std::io::Error::last_os_error()
        );
        let handle = OwnedHandle::from_raw_handle(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == FALSE
            || AssignProcessToJobObject(job, GetCurrentProcess()) == FALSE
        {
            return Err(std::io::Error::last_os_error()).context("contain film process tree");
        }
        // Windows closes this handle at process exit, after our final report.
        std::mem::forget(handle);
    }
    Ok(())
}

pub fn hidden(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
    cmd
}

thread_local! { static TOOL_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// A native tool returns one JSON object. Its nested stages still process progress locally.
pub fn tool_reply<T>(run: impl FnOnce() -> T) -> T {
    TOOL_REPLY.with(|quiet| {
        let previous = quiet.replace(true);
        let result = run();
        quiet.set(previous);
        result
    })
}

pub fn progress(event: &Value) -> Result<()> {
    if !TOOL_REPLY.get() {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{event}")?;
        out.flush()?;
    }
    Ok(())
}

pub fn stage(
    exe: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    name: &str,
) -> Result<Value> {
    stage_with_events(exe, args, name, |_| Ok(()))
}

pub fn stage_with_events(
    exe: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    name: &str,
    mut on_event: impl FnMut(&Value) -> Result<()>,
) -> Result<Value> {
    let mut child = hidden(exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("start {name} at {}", exe.display()))?;
    let stderr = child.stderr.take().context("missing child stderr pipe")?;
    // Drain native diagnostics concurrently to avoid filling a pipe. Only
    // structured stage errors go into the project and the caller's output.
    let drain = std::thread::spawn(move || {
        std::io::copy(&mut BufReader::new(stderr), &mut std::io::sink())
    });
    let mut reader = BufReader::new(child.stdout.take().context("missing child stdout pipe")?);
    let mut final_report = None;
    let records = (|| -> Result<()> {
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader
                .by_ref()
                .take(4_194_305)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            ensure!(
                line.len() <= 4_194_304,
                "{name} emitted an oversized progress record"
            );
            let row: Value = serde_json::from_slice(&line)
                .with_context(|| format!("invalid {name} progress"))?;
            if let Some(ok) = row["ok"].as_bool() {
                if !ok {
                    if name == "script" && row["code"] == "stale_writer_request" {
                        return Err(rw_agents::film::StaleWriterRequest.into());
                    }
                    bail!(
                        "{}: {}",
                        row["code"].as_str().unwrap_or(name),
                        row["message"].as_str().unwrap_or("stage failed")
                    )
                }
                final_report = Some(row);
            } else {
                on_event(&row)?;
                progress(&row)?;
            }
        }
        Ok(())
    })();
    drop(reader);
    if records.is_err() {
        let _ = child.kill();
    }
    let exit = child.wait()?;
    let _ = drain.join();
    records?;
    ensure!(exit.success(), "{name} exited {exit}");
    final_report.context(format!("{name} returned no success record"))
}
