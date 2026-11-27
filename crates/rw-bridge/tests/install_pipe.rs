//! Regression for the 0.3.1 held install session.
//! Uses an already pinned profile. Only the data root changes so the old
//! worker folder on the helper, including any failed upload, stays intact.
#![cfg(windows)]

use rw_bridge::{Bridge, remote, ssh, trust, worker};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires a named and already trusted Windows helper"]
fn held_install_receives_the_digest_after_upload() {
    let state = PathBuf::from(env::var_os("RW_LIVE_STATE").unwrap());
    let worker_file = PathBuf::from(env::var_os("RW_LIVE_WORKER").unwrap());
    let id = env::var("RW_LIVE_HELPER").unwrap();
    let profile = Bridge::at(&state).helper(&id).unwrap();
    let route = trust::route(&state, &profile).unwrap();
    let tools = ssh::Tools::system();
    let token = worker::install_token();
    let proof = worker::install_token();
    let root = format!("rw-032-pipe-{token}");
    let isolated = |script: &'static str| {
        let command = script.replace(
            "Join-Path $env:LOCALAPPDATA 'Reelwright'",
            &format!("Join-Path $env:USERPROFILE '{root}'"),
        );
        assert_ne!(command, script);
        ssh::ssh_command(&tools, &route, command.leak(), ssh::CONNECT_TIMEOUT_SECS)
    };
    let relay = |proof: &str, word: &str| {
        let reply = ssh::exchange(
            &|| {
                ssh::ssh_command(
                    &tools,
                    &route,
                    remote::INSTALL_CONTROL,
                    ssh::CONNECT_TIMEOUT_SECS,
                )
            },
            format!("{token} {proof} {word}\n").as_bytes(),
            Duration::from_secs(15),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&reply.stdout).trim(),
            "rw-delivered"
        );
    };
    let started = Instant::now();
    let mut session = ssh::Session::start(
        isolated(remote::INSTALL_SESSION),
        format!("{token} {proof}\n").as_bytes(),
    )
    .unwrap();
    let begin = session.expect(Duration::from_secs(30), worker::begin_word);
    assert_eq!(begin, Some(worker::Begin::Acquired));
    println!(
        "{:.2}s helper acquired the install guard in the isolated test folder",
        started.elapsed().as_secs_f32()
    );
    let bytes = fs::read(&worker_file).unwrap();
    let mut put = ssh::scp_command(&tools, &route);
    put.current_dir(worker_file.parent().unwrap())
        .arg(worker_file.file_name().unwrap());
    put.arg(format!(
        "{}:{root}/worker/stage-{token}/rw-worker.exe",
        route.alias
    ));
    assert!(matches!(
        ssh::run_process(put, &[], Duration::from_secs(30)).unwrap(),
        ssh::Ran::Exited((Some(0), _, _))
    ));
    println!(
        "{:.2}s pinned SFTP finished uploading {} bytes",
        started.elapsed().as_secs_f32(),
        bytes.len()
    );
    let expected = format!("{:x}", Sha256::digest(&bytes));
    let remove = || {
        let reply = ssh::exchange(
            &|| isolated(remote::WORKER_REMOVE),
            format!("{}\n", worker::install_token()).as_bytes(),
            Duration::from_secs(30),
        )
        .unwrap();
        worker::removal(&String::from_utf8_lossy(&reply.stdout))
    };
    assert_eq!(remove(), worker::Removal::Held);
    relay(&worker::install_token(), &expected);
    assert!(
        session
            .expect(Duration::from_millis(2500), worker::promotion_word)
            .is_none()
    );
    println!(
        "a concurrent remove was refused and a relay without this install's proof could not promote"
    );
    relay(&proof, &expected);
    println!(
        "{:.2}s delivered this computer's digest to the guard holder",
        started.elapsed().as_secs_f32()
    );
    let promoted = session.expect(Duration::from_secs(15), worker::promotion_word);
    println!(
        "{:.2}s promotion reply = {promoted:?}",
        started.elapsed().as_secs_f32()
    );
    assert_eq!(promoted, Some(worker::Promotion::Promoted(expected)));
    relay(&proof, "end");
    assert!(
        session
            .expect(Duration::from_secs(15), |line| (line
                == remote::INSTALL_LOCK_RELEASED)
                .then_some(()))
            .is_some()
    );
    assert_eq!(session.close(Duration::from_secs(5)).code, Some(0));
    assert_eq!(remove(), worker::Removal::Removed);
}
