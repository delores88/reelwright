//! A helper on this computer: the real worker program, the real helper-side
//! install and removal scripts run through cmd.exe exactly as a helper's SSH
//! server runs them, and the bridge's own client code. Only SSH itself is
//! replaced, by a script that runs the installed worker with the session's
//! stdin and stdout, so nothing leaves this computer and no window opens.
//!
//! `cargo test -p rw-worker --test loopback`

#![cfg(windows)]

use rw_bridge::{
    error::{ErrorKind, Result},
    gate, job,
    protocol::{InputFile, Inventory, JobEvent, JobSpec, ReceiptState, Reply, Request, WORKER_VERSION, WorkerStatus, codes, request_digest},
    remote,
    ssh::{self, Route, Tools},
    transfer,
    worker::{self, Begin, Confirmation, HeldSession, InstallTarget, Promotion, Removal},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// This computer's enrollment of the helper, and another computer's.
const OWNER: &str = "enrollment-this-computer";
const OTHER: &str = "enrollment-another-computer";

fn cmd(app_data: &Path, command: &str) -> Command {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let mut child = Command::new(format!("{system}\\System32\\cmd.exe"));
    child.raw_arg(format!("/d /c \"{command}\"")).env("LOCALAPPDATA", app_data);
    child
}
fn run_fixed(app_data: &Path, command: &str, input: &str) -> String {
    use std::io::Write;
    let mut child = cmd(app_data, command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
}
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut seen = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                seen.insert(path.clone(), None);
                stack.push(path);
            } else {
                seen.insert(path.clone(), Some(fs::read(&path).unwrap_or_default()));
            }
        }
    }
    seen
}

/// The helper's side of the install, here.
struct Local {
    app_data: PathBuf,
    tools: Tools,
    route: Route,
    session: HeldSession,
}
impl InstallTarget for Local {
    fn begin(&self, token: &str) -> Result<Begin> {
        let proof = worker::install_token();
        let session = ssh::Session::start(cmd(&self.app_data, remote::INSTALL_SESSION), format!("{token} {proof}\n").as_bytes()).unwrap();
        let app_data = self.app_data.clone();
        self.session.begin("Loopback", session, token, proof, move || cmd(&app_data, remote::INSTALL_CONTROL))
    }
    fn upload(&self, token: &str, dir: &Path, file: &str) -> Result<()> {
        // Where SFTP would put it.
        let staging = self.app_data.join("Reelwright/worker").join(remote::staging_folder(token));
        fs::copy(dir.join(file), staging.join(remote::STAGED_PROGRAM))?;
        Ok(())
    }
    fn promote(&self, _: &str, expected: &str) -> Result<Promotion> {
        Ok(self.session.promote(expected))
    }
    fn status(&self) -> Result<WorkerStatus> {
        // The installed worker itself answers, through the stand-in for SSH.
        worker::status(&self.tools, &self.route, "Loopback")
    }
    fn confirm(&self, _: &str) -> Confirmation {
        self.session.confirm()
    }
    fn end(&self, _: &str) {
        self.session.end();
    }
}

#[test]
fn a_helper_on_this_computer_installs_runs_refuses_removal_while_busy_and_is_removed_clean() {
    let scratch = tempfile::tempdir().unwrap();
    let app_data = scratch.path().join("app data");
    fs::create_dir_all(&app_data).unwrap();
    let reelwright = app_data.join("Reelwright");
    let installed = reelwright.join("worker").join("rw-worker.exe");
    // SSH, replaced: say on stderr that sign-in succeeded (as OpenSSH does at
    // the log level the bridge asks for), then run the installed worker with
    // this session's stdin and stdout, whatever options the bridge passes.
    let fake_ssh = scratch.path().join("loopback-ssh.cmd");
    fs::write(
        &fake_ssh,
        format!(
            "@echo off\r\necho Authenticated to 192.168.250.9 ([192.168.250.9]:22) using \"publickey\". 1>&2\r\n\"{}\" rpc\r\nexit /b %errorlevel%\r\n",
            installed.display()
        ),
    )
    .unwrap();
    let tools = Tools { ssh: fake_ssh, scp: "scp".into() };
    let route = Route {
        profile: scratch.path().join("ssh.conf"),
        known_hosts: scratch.path().join("known_hosts"),
        alias: "reelwright-loopback".into(),
    };
    let built = PathBuf::from(env!("CARGO_BIN_EXE_rw-worker"));

    // 1. Install the real worker through the real install session.
    let local = Local {
        app_data: app_data.clone(),
        tools: tools.clone(),
        route: route.clone(),
        session: HeldSession::default(),
    };
    let state = worker::install_on(&local, "Loopback", &built).expect("install");
    assert_eq!(state.version, WORKER_VERSION);
    // Confirmed by the install's last check, with nothing left to clean up;
    // the real worker says it retires cleaned ids, which the bridge requires.
    assert!(!state.rollback_left);
    let status = worker::status(&tools, &route, "Loopback").expect("the real worker passes the bridge's check");
    assert!(rw_bridge::protocol::CAPABILITIES.iter().all(|c| status.capabilities.iter().any(|has| has == c)), "{:?}", status.capabilities);
    assert_eq!(state.sha256, format!("{:x}", Sha256::digest(fs::read(&built).unwrap())));
    assert_eq!(fs::read(&installed).unwrap(), fs::read(&built).unwrap(), "the verified bytes are the installed bytes");

    // 2. A job that leaves a frame, run in the foreground of a session.
    let job_dir = reelwright.join("worker/jobs/job-a");
    let prepare_as = |id: &str, owner: &str| worker::ask(&tools, &route, "Loopback", &Request::Prepare { job: id.into(), owner: owner.into() }).unwrap();
    let prepare = |id: &str| prepare_as(id, OWNER);
    assert_eq!(prepare("job-a"), Reply::Done);
    fs::write(job_dir.join("in/job.cmd"), "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":1}\r\necho frame> \"%RW_OUT%\\frame_0001.jpg\"\r\n").unwrap();
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let spec = |script: &str| JobSpec {
        program: format!("{system}\\System32\\cmd.exe"),
        args: vec!["/d".into(), "/c".into(), format!("{{in}}\\{script}")],
        cwd: None,
        env: BTreeMap::from([("RW_OUT".to_string(), "{out}".to_string())]),
        timeout_s: None,
    };
    let manifest = |dir: &Path| -> Vec<InputFile> {
        let mut files: Vec<InputFile> = fs::read_dir(dir.join("in"))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let bytes = fs::read(e.path()).unwrap();
                InputFile {
                    name: e.file_name().into_string().unwrap(),
                    size: bytes.len() as u64,
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                }
            })
            .collect();
        files.sort();
        files
    };
    let (spec_a, inputs_a) = (spec("job.cmd"), manifest(&job_dir));
    let digest_a = request_digest(&spec_a, &inputs_a);
    let never = AtomicBool::new(false);
    let outcome = job::run(&tools, &route, "Loopback", "job-a", &digest_a, OWNER, &spec_a, &inputs_a, None, &never, &mut |_| {}).expect("job-a");
    assert_eq!((outcome.receipt.state, outcome.receipt.exit_code), (ReceiptState::Finished, Some(0)));
    assert_eq!((outcome.receipt.inventory, outcome.receipt.outputs.len(), outcome.receipt.owner.as_str()), (Inventory::Complete, 1, OWNER));
    // Its receipt, asked for again, is the same one: a lost session would be
    // reconciled from this.
    assert_eq!(job::reconcile(&tools, &route, "Loopback", "job-a").unwrap(), Some(outcome.receipt.clone()));
    // Its frame comes back over the worker's own stream, bounded and whole.
    let staging = scratch.path().join("fetched");
    fs::create_dir_all(&staging).unwrap();
    let frame = &outcome.receipt.outputs[0];
    transfer::pull(&tools, &route, "Loopback", "job-a", &frame.name, &staging, frame.size).expect("pull");
    let pulled = fs::read(staging.join(&frame.name)).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&pulled)), frame.sha256);

    // 2b. A second computer shares this helper and made the same job id for
    // the very same payload. Its run is refused before anything starts (a
    // proven "did nothing"), it is never handed the first computer's result,
    // and its cancel and clean are refused at the worker: the job's folder
    // and receipt are exactly as they were.
    let before = snapshot(&job_dir);
    let theirs = job::run(&tools, &route, "Loopback", "job-a", &digest_a, OTHER, &spec_a, &inputs_a, None, &never, &mut |_| {}).unwrap_err();
    assert_eq!((theirs.worker_code(), theirs.nothing_ran()), (Some(codes::REQUEST_ID_REUSED), true), "{theirs:?}");
    let bound = |owner: &str, clean: bool| {
        let (request_id, digest, owner) = ("job-a".to_string(), digest_a.clone(), owner.to_string());
        // The retiring tags, the only cancel and clean this bridge sends.
        let request = if clean { Request::CleanRetiring { request_id, digest, owner } } else { Request::CancelRetiring { request_id, digest, owner } };
        worker::ask(&tools, &route, "Loopback", &request).unwrap()
    };
    assert_eq!(bound(OTHER, true), Reply::Error { code: codes::REQUEST_ID_REUSED.into() });
    assert_eq!(bound(OTHER, false), Reply::Error { code: codes::REQUEST_ID_REUSED.into() });
    // The older tags mean the same to this worker.
    let older = worker::ask(&tools, &route, "Loopback", &Request::CleanJob { request_id: "job-a".into(), digest: digest_a.clone(), owner: OTHER.into() }).unwrap();
    assert_eq!(older, Reply::Error { code: codes::REQUEST_ID_REUSED.into() });
    // The first computer's own cancel finds nothing running.
    assert_eq!(bound(OWNER, false), Reply::Error { code: codes::NOT_RUNNING.into() });
    // The old forms, a job name alone, are not understood: refused, nothing done.
    for old in [r#"{"op":"clean","job":"job-a"}"#, r#"{"op":"cancel","job":"job-a"}"#] {
        use std::io::Write;
        let mut child = Command::new(&installed).arg("rpc").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(format!("{old}\n").as_bytes()).unwrap();
        let answer = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
        assert_eq!(serde_json::from_str::<Reply>(answer.trim()).unwrap(), Reply::Error { code: codes::BAD_REQUEST.into() }, "{old}");
    }
    // A job with a receipt is never prepared again, by anyone.
    for owner in [OWNER, OTHER] {
        assert_eq!(prepare_as("job-a", owner), Reply::Error { code: codes::REQUEST_ID_REUSED.into() });
    }
    assert_eq!(snapshot(&job_dir), before, "nothing of the first computer's job changed");
    assert_eq!(job::reconcile(&tools, &route, "Loopback", "job-a").unwrap(), Some(outcome.receipt.clone()));

    // 2c. Two computers picked the same id before either ran it. The first
    // to prepare keeps the folder; the other's prepare is refused and clears
    // nothing, and its run is a proven "did nothing". They never share
    // inputs.
    let job_dir_x = reelwright.join("worker/jobs/job-x");
    assert_eq!(prepare("job-x"), Reply::Done);
    fs::write(job_dir_x.join("in/job.cmd"), "@echo off\r\necho x> \"%RW_OUT%\\x.txt\"\r\n").unwrap();
    let before_x = snapshot(&job_dir_x);
    assert_eq!(prepare_as("job-x", OTHER), Reply::Error { code: codes::REQUEST_ID_REUSED.into() });
    let (spec_x, inputs_x) = (spec("job.cmd"), manifest(&job_dir_x));
    let digest_x = request_digest(&spec_x, &inputs_x);
    let theirs = job::run(&tools, &route, "Loopback", "job-x", &digest_x, OTHER, &spec_x, &inputs_x, None, &never, &mut |_| {}).unwrap_err();
    assert_eq!((theirs.worker_code(), theirs.nothing_ran()), (Some(codes::REQUEST_ID_REUSED), true), "{theirs:?}");
    assert_eq!(snapshot(&job_dir_x), before_x, "the first computer's prepared folder is exactly as it was");
    let ours = job::run(&tools, &route, "Loopback", "job-x", &digest_x, OWNER, &spec_x, &inputs_x, None, &never, &mut |_| {}).expect("job-x");
    assert_eq!((ours.receipt.state, ours.receipt.outputs.len()), (ReceiptState::Finished, 1));

    // 3. While a job runs, removal is refused and changes no file.
    let job_dir_b = reelwright.join("worker/jobs/job-b");
    assert_eq!(prepare("job-b"), Reply::Done);
    fs::write(job_dir_b.join("in/wait.cmd"), "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":2}\r\nping -n 40 127.0.0.1 >nul\r\necho late> \"%RW_OUT%\\late.txt\"\r\n").unwrap();
    let (spec_b, inputs_b) = (spec("wait.cmd"), manifest(&job_dir_b));
    let digest_b = request_digest(&spec_b, &inputs_b);
    let cancel = AtomicBool::new(false);
    let started = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            job::run(&tools, &route, "Loopback", "job-b", &digest_b, OWNER, &spec_b, &inputs_b, None, &cancel, &mut |event| {
                if matches!(event, JobEvent::Progress { .. }) {
                    started.store(true, Ordering::Release);
                }
            })
        });
        let waited = Instant::now();
        while !started.load(Ordering::Acquire) {
            assert!(waited.elapsed() < Duration::from_secs(20), "job-b never started");
            std::thread::sleep(Duration::from_millis(50));
        }
        let before = snapshot(&reelwright);
        let answer = run_fixed(&app_data, remote::WORKER_REMOVE, &format!("{}\n", worker::install_token()));
        assert_eq!(worker::removal(&answer), Removal::Running, "{answer}");
        assert_eq!(snapshot(&reelwright), before, "a refused removal changed no file while the job ran");
        // The job is stopped through its own session, and says so.
        cancel.store(true, Ordering::Release);
        let outcome = running.join().unwrap().expect("job-b ends with a receipt");
        assert!(outcome.receipt.cancelled && outcome.cancel == job::Cancel::Confirmed);
        assert!(outcome.receipt.outputs.is_empty(), "the job was stopped before its last line");
    });
    // Each computer cleans only its own finished job.
    let clean = |id: &str, digest: &str| {
        worker::ask(&tools, &route, "Loopback", &Request::CleanRetiring { request_id: id.into(), digest: digest.into(), owner: OWNER.into() }).unwrap()
    };
    assert_eq!(clean("job-a", &digest_a), Reply::Done);
    assert_eq!(clean("job-b", &digest_b), Reply::Done);
    // (An older bridge's clean, under the older tag, still works here.)
    let older = worker::ask(&tools, &route, "Loopback", &Request::CleanJob { request_id: "job-x".into(), digest: digest_x.clone(), owner: OWNER.into() }).unwrap();
    assert_eq!(older, Reply::Done);
    assert!(!job_dir.exists() && !job_dir_b.exists() && !job_dir_x.exists());

    // 4. While a removal holds the gate, a worker that starts does nothing.
    let removal_in_progress = gate::hold_exclusive(&reelwright.join(gate::GATE_FILE)).unwrap();
    let before = snapshot(&reelwright);
    assert_eq!(worker::ask(&tools, &route, "Loopback", &Request::Status).unwrap(), Reply::Error { code: codes::CLOSED.into() });
    let refused = job::run(&tools, &route, "Loopback", "job-c", &digest_a, OWNER, &spec_a, &inputs_a, None, &never, &mut |_| {}).unwrap_err();
    assert_eq!((refused.kind, refused.worker_code()), (ErrorKind::WorkerFailed, Some(codes::CLOSED)), "a proven 'did nothing'");
    assert_eq!(snapshot(&reelwright), before, "no job folder, receipt or lock was made");
    drop(removal_in_progress);

    // 5. Idle: removal goes through and leaves nothing of Reelwright's.
    let answer = run_fixed(&app_data, remote::WORKER_REMOVE, &format!("{}\n", worker::install_token()));
    assert_eq!(worker::removal(&answer), Removal::Removed, "{answer}");
    assert!(!reelwright.exists(), "no worker, job, receipt, lock file or folder is left");
    // And the bridge now finds no worker there.
    assert_eq!(worker::status(&tools, &route, "Loopback").unwrap_err().kind, ErrorKind::WorkerMissing);
}
