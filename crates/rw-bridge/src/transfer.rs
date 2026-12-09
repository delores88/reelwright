//! File push and pull with scp, pinned like every dial.
//!
//! Adapted from RTX Bridge's `Transport::file_copy_command` (transport.rs
//! lines 1323-1409 at `dbc1e2c`). What carries over: the pinned option list;
//! only plain names (nothing is ever quoted or read as an option); and the
//! local side given as a working folder plus a bare file name, so a Windows
//! drive letter is never mistaken for a host.
//!
//! What is new for Windows helpers: remote paths are relative SFTP paths
//! under the worker's own folder (`remote::SFTP_WORKER_DIR`), built from
//! validated parts, so a copy can never leave that folder; and scp runs in
//! SFTP mode (`-s`), so the remote path is not parsed by the helper's shell.
//!
//! Pushes use scp. Pulls do not: the worker streams the file on the session
//! and this computer is the one reading it, so the byte limit is exact (see
//! `pull`). `download.rs` decides where a pulled file may land and whether
//! it is ever published.

use crate::{
    error::{BridgeError, ErrorKind, Result},
    explain::explain,
    protocol::{Request, plain_name, safe_file_name, valid_job_id},
    remote,
    ssh::{self, DialError, Failure, Phase, Route, Tools},
};
use std::{
    io::{Read, Write},
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) mod render_plan;
pub use render_plan::pin_plan_entry;

const COPY_TIMEOUT: Duration = Duration::from_secs(600);

/// Where a job's input file goes on the helper, as an SFTP path.
pub fn job_input_path(job: &str, file: &str) -> Result<String> {
    job_path(job, "in", file)
}
/// Where a job's output file is on the helper, as an SFTP path.
pub fn job_output_path(job: &str, file: &str) -> Result<String> {
    job_path(job, "out", file)
}
fn job_path(job: &str, folder: &str, file: &str) -> Result<String> {
    if !valid_job_id(job) || !safe_file_name(file) {
        return Err(BridgeError::local(
            "A job file has a name Reelwright can't copy safely.",
        ));
    }
    Ok(format!("{}/jobs/{job}/{folder}/{file}", remote::SFTP_WORKER_DIR))
}
/// Where one installation uploads the worker program before it is verified:
/// that installation's own staging folder, named for its token.
pub fn worker_staging_path(token: &str) -> Result<String> {
    if token.len() != 32 || !token.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return Err(BridgeError::local("An install was given an unusable token."));
    }
    Ok(format!("{}/{}/{}", remote::SFTP_WORKER_DIR, remote::staging_folder(token), remote::STAGED_PROGRAM))
}

/// A remote path made only of plain parts under the worker folder.
fn confined(remote_path: &str) -> bool {
    remote_path
        .strip_prefix(remote::SFTP_WORKER_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| rest.split('/').all(plain_name))
}

fn copy_failed(name: &str, upload: bool) -> BridgeError {
    BridgeError::new(
        ErrorKind::Transfer,
        if upload {
            format!("Couldn't copy a file to {name}")
        } else {
            format!("Couldn't copy a file back from {name}")
        },
        format!("The connection worked, but the copy didn't finish. {name}'s disk may be full, or the file may be in use."),
        format!("Check free disk space on {name}, then try again."),
    )
}

/// Copy `local_dir/file_name` to `remote_path` on the helper.
pub fn push(tools: &Tools, route: &Route, name: &str, local_dir: &Path, file_name: &str, remote_path: &str) -> Result<()> {
    if !plain_name(file_name) || !confined(remote_path) || !local_dir.join(file_name).is_file() {
        return Err(BridgeError::local("A file Reelwright meant to send is missing or has an unusable name."));
    }
    let make = || {
        let mut command = ssh::scp_command(tools, route);
        command
            .current_dir(local_dir)
            .arg(file_name)
            .arg(format!("{}:{remote_path}", route.alias));
        command
    };
    match ssh::exchange(&make, &[], COPY_TIMEOUT) {
        Ok(_) => Ok(()),
        Err(error) => Err(match &error {
            // Copies run at LogLevel=ERROR, so there is no sign-in line to
            // prove a drop came late. A whole-file upload is safe to repeat,
            // which `exchange` did once; a second drop is a copy failure.
            DialError::Failed {
                failure: Failure::CommandFailed | Failure::Dropped(Phase::Session),
                code,
                ..
            } => copy_failed(name, true).with_exit_code(*code),
            DialError::TimedOut { .. } => copy_failed(name, true),
            _ => explain(name, &error),
        }),
    }
}

/// A pull that receives no byte for this long is stopped. A helper can stay
/// connected, its SSH keepalives answered, while the worker sends nothing
/// more; keepalives prove the link, not progress.
pub const IDLE: Duration = Duration::from_secs(30);

/// What may stop a pull before it finishes.
#[derive(Clone, Copy, Debug)]
pub struct Watch<'a> {
    /// The longest wait for the next byte.
    pub idle: Duration,
    /// Set from elsewhere to stop the pull now.
    pub stop: Option<&'a AtomicBool>,
}

/// One read from the session's stdout.
enum Chunk {
    Bytes(Vec<u8>),
    End,
    Failed,
}
/// How the reading loop ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    Complete,
    OverBound,
    Stalled,
    Stopped,
    Failed,
}

/// Fetch one of a job's output files into `staging/file_name`, writing
/// **never more than `max_bytes`**, and stopped after `IDLE` without a byte.
pub fn pull(tools: &Tools, route: &Route, name: &str, job: &str, file_name: &str, staging: &Path, max_bytes: u64) -> Result<()> {
    pull_watched(tools, route, name, job, file_name, staging, max_bytes, &Watch { idle: IDLE, stop: None })
}

/// `pull`, with its idle deadline and stop flag given.
///
/// The bytes do not come through scp. The worker streams the file on the
/// session's stdout (`Request::Read`), and this function is the one reading
/// it: it stops at `max_bytes`, so the bound is exact and holds whatever the
/// helper sends. The stream is read on its own thread and this loop only
/// waits on it with a deadline, so a stream that goes quiet for
/// `watch.idle`, or a `watch.stop` that is set, ends the pull at once: the
/// session is killed and reaped, and no file is left. `staging` is a folder
/// the caller created for this one fetch; the file is created there
/// exclusively and nothing is written anywhere else.
#[allow(clippy::too_many_arguments)]
pub fn pull_watched(tools: &Tools, route: &Route, name: &str, job: &str, file_name: &str, staging: &Path, max_bytes: u64, watch: &Watch) -> Result<()> {
    if !safe_file_name(file_name) || !valid_job_id(job) || !staging.is_dir() {
        return Err(BridgeError::local("A file Reelwright meant to fetch has an unusable name."));
    }
    let target = staging.join(file_name);
    // Created here, exclusively. A file already at that name is never
    // written over, and only a file this call created is ever removed.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|_| BridgeError::local("A file Reelwright meant to fetch is already there."))?;
    let request = Request::Read {
        job: job.to_owned(),
        name: file_name.to_owned(),
        max_bytes,
    };
    let mut line = serde_json::to_vec(&request)?;
    line.push(b'\n');
    let mut command = ssh::ssh_command(tools, route, remote::WORKER_RPC, ssh::CONNECT_TIMEOUT_SECS);
    ssh::quiet(&mut command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| {
        let _ = std::fs::remove_file(&target);
        explain(name, &DialError::NotStarted)
    })?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        let _ = stdin.write_all(&line);
    });
    let (errors, error_output) = mpsc::channel();
    thread::spawn(move || {
        let mut kept = Vec::new();
        let _ = stderr.by_ref().take(64 * 1024).read_to_end(&mut kept);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        let _ = errors.send(kept);
    });
    let (chunks_to, chunks) = mpsc::sync_channel::<Chunk>(4);
    thread::spawn(move || {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let chunk = match stdout.read(&mut buffer) {
                Ok(0) => Chunk::End,
                Ok(count) => Chunk::Bytes(buffer[..count].to_vec()),
                Err(_) => Chunk::Failed,
            };
            let last = !matches!(chunk, Chunk::Bytes(_));
            if chunks_to.send(chunk).is_err() || last {
                break;
            }
        }
    });
    let mut total: u64 = 0;
    let mut last_byte = Instant::now();
    let ending = loop {
        if watch.stop.is_some_and(|stop| stop.load(Ordering::Acquire)) {
            break Ending::Stopped;
        }
        match chunks.recv_timeout(Duration::from_millis(100)) {
            Ok(Chunk::Bytes(bytes)) => {
                if total + bytes.len() as u64 > max_bytes {
                    // Past the bound: nothing more is written.
                    break Ending::OverBound;
                }
                if file.write_all(&bytes).is_err() {
                    break Ending::Failed;
                }
                total += bytes.len() as u64;
                last_byte = Instant::now();
            }
            Ok(Chunk::End) => break if file.sync_all().is_ok() { Ending::Complete } else { Ending::Failed },
            Ok(Chunk::Failed) | Err(mpsc::RecvTimeoutError::Disconnected) => break Ending::Failed,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_byte.elapsed() >= watch.idle {
                    break Ending::Stalled;
                }
            }
        }
    };
    drop(file);
    let within = ending == Ending::Complete;
    if !within {
        let _ = child.kill();
    }
    let started = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if started.elapsed() < Duration::from_secs(10) => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    if within && code == Some(0) {
        return Ok(());
    }
    let _ = std::fs::remove_file(&target);
    match ending {
        Ending::OverBound => {
            return Err(BridgeError::new(
                ErrorKind::Transfer,
                format!("A file from {name} was larger than it should be"),
                "The copy was stopped at the size the helper recorded for the file, and nothing was saved.",
                "Fetch the results again. If it keeps happening, repair the worker.",
            ));
        }
        Ending::Stalled => {
            return Err(BridgeError::new(
                ErrorKind::Transfer,
                format!("{name} stopped sending a file"),
                format!(
                    "The copy from {name} made no progress for {} seconds, so Reelwright ended it. Nothing was saved, and results you already had are unchanged.",
                    watch.idle.as_secs().max(1)
                ),
                format!("Check that {name} is awake and not busy, then fetch the results again."),
            ));
        }
        Ending::Stopped => return Err(crate::download::stopped(name)),
        Ending::Complete | Ending::Failed => {}
    }
    let stderr = error_output.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    let message = String::from_utf8_lossy(&stderr).to_lowercase();
    let empty: &[u8] = &[];
    Err(match ssh::classify(code, empty, &message) {
        // A refusal or an unreachable helper is what it is; anything else
        // about a copy is a copy that did not finish.
        failure @ (Failure::Rejected | Failure::Unreachable | Failure::Mismatch) => explain(
            name,
            &DialError::Failed {
                failure,
                code,
                stdout: Vec::new(),
                own: ssh::openssh_own(&message),
                authenticated: false,
            },
        ),
        _ => copy_failed(name, false).with_exit_code(code),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_are_built_from_plain_parts_and_stay_in_the_worker_folder() {
        assert_eq!(
            job_input_path("render-1", "scene.py").unwrap(),
            "AppData/Local/Reelwright/worker/jobs/render-1/in/scene.py"
        );
        assert_eq!(
            job_output_path("render-1", "frame_0001.jpg").unwrap(),
            "AppData/Local/Reelwright/worker/jobs/render-1/out/frame_0001.jpg"
        );
        assert_eq!(
            worker_staging_path(&"0a".repeat(16)).unwrap(),
            format!("AppData/Local/Reelwright/worker/stage-{}/rw-worker.exe", "0a".repeat(16))
        );
        for bad in ["", "short", &"g".repeat(32), &"A".repeat(32), "../../../../../../../../../../../x"] {
            assert!(worker_staging_path(bad).is_err(), "{bad}");
        }
        for (job, file) in [
            ("..", "scene.py"),
            ("a/b", "scene.py"),
            ("render-1", "../../x"),
            ("render-1", "..\\x"),
            ("render-1", ".ssh"),
            ("render-1", "-oProxyCommand=x"),
            ("render-1", "a b"),
            ("render-1", "C:x"),
            ("render-1", "NUL"),
            ("render-1", "con.jpg"),
            ("render-1", "frame.jpg."),
            ("", "x"),
        ] {
            assert!(job_input_path(job, file).is_err(), "{job} {file}");
            assert!(job_output_path(job, file).is_err(), "{job} {file}");
        }
        assert!(confined("AppData/Local/Reelwright/worker/jobs/j/out/f.jpg"));
        for outside in [
            "AppData/Local/Reelwright/worker",
            "AppData/Local/Reelwright/worker/../x",
            "AppData/Local/Reelwright/worker//x",
            "AppData/Local/Reelwright/worker/.ssh/x",
            "AppData/Local/Other/x",
            "C:/Users/alex/render-kit/x",
            ".ssh/authorized_keys",
            "/etc/passwd",
        ] {
            assert!(!confined(outside), "{outside}");
        }
    }

    #[test]
    fn a_copy_with_an_unusable_name_never_starts() {
        let tools = Tools {
            ssh: "ssh-that-does-not-exist".into(),
            scp: "scp-that-does-not-exist".into(),
        };
        let route = Route {
            profile: "C:/nowhere/ssh.conf".into(),
            known_hosts: "C:/nowhere/known_hosts".into(),
            alias: "reelwright-x".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ok.txt"), "x").unwrap();
        // Refused before any program is started (the program does not exist,
        // so a started copy would report OpenSSH missing instead).
        for (file, remote) in [
            ("ok.txt", "C:/Windows/System32/x"),
            ("ok.txt", ".ssh/authorized_keys"),
            ("missing.txt", "AppData/Local/Reelwright/worker/jobs/j/in/missing.txt"),
            ("-x", "AppData/Local/Reelwright/worker/jobs/j/in/x"),
        ] {
            let error = push(&tools, &route, "Box", dir.path(), file, remote).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Local, "{file} {remote}");
            assert!(error.detail.contains("missing or has an unusable name"));
        }
        for (job, file) in [("../x", "x"), ("j", ".."), ("j", "NUL"), ("j", "aux.txt"), ("j", "x."), ("a b", "x")] {
            let error = pull(&tools, &route, "Box", job, file, dir.path(), 10).unwrap_err();
            assert!(error.detail.contains("unusable name"), "{job} {file}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_pull_never_writes_more_than_its_bound() {
        let dir = tempfile::tempdir().unwrap();
        let route = Route {
            profile: dir.path().join("ssh.conf"),
            known_hosts: dir.path().join("known_hosts"),
            alias: "reelwright-x".into(),
        };
        // A stand-in for the session: it streams a 5,000-byte file, whatever
        // it was asked for.
        let payload: Vec<u8> = (0..5000u32).map(|n| b'a' + (n % 26) as u8).collect();
        std::fs::write(dir.path().join("payload.bin"), &payload).unwrap();
        let script = dir.path().join("fake-ssh.cmd");
        std::fs::write(&script, "@echo off\r\ntype \"%~dp0payload.bin\"\r\n").unwrap();
        let tools = Tools {
            ssh: script,
            scp: "scp".into(),
        };
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        // The helper recorded 100 bytes and sends 5,000: the copy stops at
        // the bound and leaves no file.
        let error = pull(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 100).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Transfer);
        assert!(error.title.contains("larger than it should be"));
        assert!(std::fs::read_dir(&staging).unwrap().next().is_none(), "nothing past the bound, and nothing at all, is left");
        // One byte short of the file is still over the bound.
        assert!(pull(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 4999).is_err());
        assert!(std::fs::read_dir(&staging).unwrap().next().is_none());
        // Inside the bound, the file arrives whole.
        pull(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 5000).unwrap();
        assert_eq!(std::fs::read(staging.join("frame_0001.jpg")).unwrap(), payload);
        // A file already there is never written over.
        assert!(pull(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 5000).is_err());
        assert_eq!(std::fs::read(staging.join("frame_0001.jpg")).unwrap(), payload);
    }

    /// A stand-in for a session that sends the start of a file and then stays
    /// connected, sending nothing more, for six seconds.
    #[cfg(windows)]
    fn stalling(dir: &Path) -> (Tools, Route) {
        std::fs::write(dir.join("prefix.bin"), b"the first bytes of a frame").unwrap();
        let script = dir.join("stalling-ssh.cmd");
        std::fs::write(&script, "@echo off\r\ntype \"%~dp0prefix.bin\"\r\nping -n 7 127.0.0.1 >nul\r\n").unwrap();
        let route = Route {
            profile: dir.join("ssh.conf"),
            known_hosts: dir.join("known_hosts"),
            alias: "reelwright-x".into(),
        };
        (Tools { ssh: script, scp: "scp".into() }, route)
    }

    #[cfg(windows)]
    #[test]
    fn a_helper_that_stays_connected_but_stops_sending_cannot_hang_a_pull() {
        let dir = tempfile::tempdir().unwrap();
        let (tools, route) = stalling(dir.path());
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        // The idle deadline ends it, long before the sender would.
        let began = Instant::now();
        let watch = Watch { idle: Duration::from_secs(1), stop: None };
        let error = pull_watched(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 5000, &watch).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(5), "ended after {:?}", began.elapsed());
        assert_eq!(error.kind, ErrorKind::Transfer);
        assert!(error.title.contains("stopped sending"), "{error:?}");
        assert!(std::fs::read_dir(&staging).unwrap().next().is_none(), "the partial file is gone");
        // A stop request ends it as promptly, with no deadline in sight.
        let stop = AtomicBool::new(false);
        let began = Instant::now();
        let error = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(400));
                stop.store(true, Ordering::Release);
            });
            let watch = Watch { idle: Duration::from_secs(60), stop: Some(&stop) };
            pull_watched(&tools, &route, "Box", "job-1", "frame_0001.jpg", &staging, 5000, &watch).unwrap_err()
        });
        assert!(began.elapsed() < Duration::from_secs(5), "ended after {:?}", began.elapsed());
        assert_eq!(error.kind, ErrorKind::Cancelled);
        assert!(std::fs::read_dir(&staging).unwrap().next().is_none());

        // Through the whole fetch: the results already there stay exactly as
        // they were, and nothing is left beside them.
        let root = dir.path().join("data");
        let dest = root.join("renders").join("job-1");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("frame_0001.jpg"), b"THE PREVIOUS RESULT").unwrap();
        let outputs = [crate::protocol::OutputFile {
            name: "frame_0001.jpg".into(),
            size: 5000,
            sha256: "ab".repeat(32),
        }];
        let watch = Watch { idle: Duration::from_secs(1), stop: None };
        let error = crate::download::fetch_verified("Box", &outputs, &root, &["renders", "job-1"], &crate::download::Limits::default(), None, &mut |file, staging, limit| {
            pull_watched(&tools, &route, "Box", "job-1", file, staging, limit, &watch)
        })
        .unwrap_err();
        assert!(error.title.contains("stopped sending"));
        assert_eq!(std::fs::read(dest.join("frame_0001.jpg")).unwrap(), b"THE PREVIOUS RESULT");
        let beside: Vec<String> = std::fs::read_dir(root.join("renders")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(beside, ["job-1"], "no staging folder is left beside it");
    }
}
