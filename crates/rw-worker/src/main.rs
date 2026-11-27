//! rw-worker: the small program Reelwright installs on a render helper.
//!
//! Reelwright starts it over SSH with one fixed command, `rw-worker rpc`, and
//! writes one JSON request to its stdin (`rw_bridge::protocol::Request`):
//! `status`, `gpu`, `prepare`, `run`, `cancel_retiring`, `clean_retiring`
//! (and the older `cancel_job`, `clean_job`), `result` or `read`. Nothing
//! that varies is ever on the command line. `status`, `gpu` and `version`
//! also exist as plain subcommands for a person at the helper's keyboard.
//!
//! `run` starts the job's program directly, with its arguments as an array
//! (no shell), as a child inside a Windows job object, in the foreground of
//! the SSH session. Progress goes to stdout as JSON lines. The job stops when
//! the app asks, when the session's stdin closes, or when its time limit
//! passes; stopping ends the whole process tree of that job and nothing else.
//!
//! Every run leaves a receipt in the job's folder. An identical request
//! under the same id gets that receipt back instead of a second run; a
//! different payload under a used id is refused.
//!
//! **Admission.** Before `rpc` reads or does anything, the worker enters the
//! gate (`rw_bridge::gate`): it opens `%LOCALAPPDATA%\Reelwright\worker.gate`
//! shared and holds it for its whole life. A removal holds that file
//! exclusively while it works, so a worker that starts then answers
//! `worker_closed` and touches nothing, and a removal cannot start while any
//! worker is alive.

mod jobs;
mod render_plan;

use rw_bridge::{
    local::disk_space,
    protocol::{GpuInfo, JobEvent, NVIDIA_SMI_ARGS, Reply, Request, WORKER_VERSION, WorkerStatus, codes, parse_nvidia_smi},
    ssh::{Ran, run_process},
};
use serde::Serialize;
use std::{
    fs,
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Write one JSON line to stdout. False when stdout is gone.
pub fn emit(value: &impl Serialize) -> bool {
    let Ok(mut line) = serde_json::to_vec(value) else {
        return false;
    };
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    out.write_all(&line).and_then(|_| out.flush()).is_ok()
}

/// The worker's folder: wherever this program is.
pub fn worker_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `nvidia-smi`, run directly with a fixed argument array. The flag is false
/// when it could not be run at all.
fn gpus() -> (Vec<GpuInfo>, bool) {
    let mut command = Command::new("nvidia-smi");
    command.args(NVIDIA_SMI_ARGS);
    match run_process(command, &[], Duration::from_secs(10)) {
        Ok(Ran::Exited((Some(0), stdout, _))) => (parse_nvidia_smi(&String::from_utf8_lossy(&stdout)), true),
        _ => (Vec::new(), false),
    }
}

fn status(runtime_hashes: bool) -> WorkerStatus {
    let dir = worker_dir();
    let (gpus, gpu_query_ok) = gpus();
    let space = disk_space(&dir);
    let mut capabilities = rw_bridge::protocol::CAPABILITIES.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
    if runtime_hashes {
        if let Some(runtime) = render_plan::capability(&dir) {
            capabilities.push(runtime);
        }
    } else if render_plan::available(&dir) {
        capabilities.push(rw_bridge::protocol::render_plan::FEATURE.to_owned());
    }
    WorkerStatus {
        worker: WORKER_VERSION.to_owned(),
        hostname: rw_bridge::error::display_text(&std::env::var("COMPUTERNAME").unwrap_or_default(), 64),
        disk_free_bytes: space.map(|s| s.0).unwrap_or(0),
        disk_total_bytes: space.map(|s| s.1).unwrap_or(0),
        gpus,
        gpu_query_ok,
        jobs: jobs::running(&dir.join("jobs")),
        admission_gate: true,
        protocol: rw_bridge::protocol::PROTOCOL,
        // Each one is something this build does (see `jobs.rs` for retiring
        // cleaned ids, and `rpc` for the retiring cancel and clean); the
        // bridge uses no worker that leaves one out.
        capabilities,
    }
}

/// Read the one request line: at most 1 MiB, so a wrong peer cannot make the
/// worker buffer without bound.
fn read_request() -> Option<Request> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(rw_bridge::protocol::MAX_REQUEST_LINE as u64)
        .read_until(b'\n', &mut line)
        .ok()?;
    serde_json::from_slice(&line).ok()
}

/// Enter the gate for the life of this process, as an installed worker:
/// `dir` must be the `worker` folder holding this program. Checked after the
/// gate is held, because from then on a removal cannot move the folder.
/// None when a removal holds the gate or this is not an installed worker.
fn admitted(dir: &Path) -> Option<fs::File> {
    let gate = rw_bridge::gate::enter(dir.parent()?)?;
    let in_place = dir.file_name().is_some_and(|name| name == "worker") && dir.join("rw-worker.exe").is_file();
    in_place.then_some(gate)
}

/// The one line a worker that is not admitted answers with, in the
/// request's own dialect, so the app reads it as "did nothing".
fn closed(request: &Request) -> String {
    let code = codes::CLOSED.to_owned();
    match request {
        Request::Run { .. } => serde_json::to_string(&JobEvent::Error { code }),
        _ => serde_json::to_string(&Reply::Error { code }),
    }
    .unwrap_or_default()
}

fn rpc() -> i32 {
    // First: the gate. Nothing is read, written or started before it.
    let gate = admitted(&worker_dir());
    let Some(request) = read_request() else {
        emit(&Reply::Error {
            code: codes::BAD_REQUEST.into(),
        });
        return 2;
    };
    if gate.is_none() {
        println!("{}", closed(&request));
        return 3;
    }
    let jobs_dir = worker_dir().join("jobs");
    let reply = match request {
        Request::Status => Reply::Status(status(false)),
        Request::RenderPlanStatus => Reply::Status(status(true)),
        Request::Gpu => {
            let (gpus, query_ok) = gpus();
            Reply::Gpus { gpus, query_ok }
        }
        Request::Prepare { job, owner } => jobs::prepare(&jobs_dir, &job, &owner),
        // The retiring tags are what this version's bridge sends; the older
        // tags mean the same here, because this worker retires cleaned ids
        // whichever asked.
        Request::CancelJob { request_id, digest, owner } | Request::CancelRetiring { request_id, digest, owner } => jobs::cancel(&jobs_dir, &request_id, &digest, &owner),
        Request::CleanJob { request_id, digest, owner } | Request::CleanRetiring { request_id, digest, owner } => jobs::clean(&jobs_dir, &request_id, &digest, &owner),
        Request::Result { request_id } => jobs::result(&jobs_dir, &request_id),
        Request::Read { job, name, max_bytes } => return jobs::read(&jobs_dir, &job, &name, max_bytes),
        Request::Run {
            request_id,
            digest,
            spec,
            inputs,
            gpu_index,
            owner,
        } => return jobs::run(&jobs_dir, &request_id, &digest, &owner, &spec, &inputs, gpu_index),
    };
    let failed = matches!(reply, Reply::Error { .. });
    emit(&reply);
    if failed { 3 } else { 0 }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_worker_is_admitted_only_in_its_place_and_never_while_a_removal_holds_the_gate() {
        let scratch = tempfile::tempdir().unwrap();
        let worker = scratch.path().join("Reelwright").join("worker");
        fs::create_dir_all(&worker).unwrap();
        // Not an installed worker yet (no program in the folder).
        assert!(admitted(&worker).is_none());
        fs::write(worker.join("rw-worker.exe"), b"program").unwrap();
        let first = admitted(&worker).expect("an installed worker is admitted");
        let second = admitted(&worker).expect("two workers at once are fine");
        // A removal cannot close the gate while workers live...
        let gate = scratch.path().join("Reelwright").join(rw_bridge::gate::GATE_FILE);
        assert!(rw_bridge::gate::hold_exclusive(&gate).is_none());
        drop((first, second));
        // ...and once it holds it, no worker is admitted.
        let removal = rw_bridge::gate::hold_exclusive(&gate).unwrap();
        assert!(admitted(&worker).is_none());
        drop(removal);
        // A folder that is not the installed place (moved out of service by
        // a removal) admits nothing.
        let moved = scratch.path().join("Reelwright").join("worker.removing-x");
        fs::rename(&worker, &moved).unwrap();
        assert!(admitted(&moved).is_none());
        assert!(admitted(&worker).is_none(), "the old path is empty");

        // The refusal speaks the request's own dialect.
        assert_eq!(serde_json::from_str::<Reply>(&closed(&Request::Status)).unwrap(), Reply::Error { code: codes::CLOSED.into() });
        let run = Request::Run {
            request_id: "job-1".into(),
            digest: "d".into(),
            spec: rw_bridge::protocol::JobSpec {
                program: r"C:\x.exe".into(),
                args: Vec::new(),
                cwd: None,
                env: Default::default(),
                timeout_s: None,
            },
            inputs: Vec::new(),
            gpu_index: None,
            owner: String::new(),
        };
        assert_eq!(serde_json::from_str::<JobEvent>(&closed(&run)).unwrap(), JobEvent::Error { code: codes::CLOSED.into() });
    }
}

fn main() {
    let command = std::env::args().nth(1).unwrap_or_default();
    let code = match command.as_str() {
        "rpc" => rpc(),
        "status" => {
            emit(&Reply::Status(status(false)));
            0
        }
        "gpu" => {
            let (gpus, query_ok) = gpus();
            emit(&Reply::Gpus { gpus, query_ok });
            0
        }
        "version" => {
            println!("rw-worker {WORKER_VERSION}");
            0
        }
        _ => {
            eprintln!("rw-worker {WORKER_VERSION}\nusage: rw-worker rpc | status | gpu | version\n`rpc` reads one JSON request from stdin; Reelwright uses only that.");
            2
        }
    };
    std::process::exit(code);
}
