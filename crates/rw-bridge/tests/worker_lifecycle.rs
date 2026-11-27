//! Opt in with RW_LIVE_STATE (existing Reelwright bridge folder),
//! RW_LIVE_HELPER (its saved helper id), and RW_LIVE_WORKER (the local exe).
//! Installs, repairs and removes that helper's worker using a temporary
//! enrollment and its previously confirmed host fingerprint.
#![cfg(windows)]

use rw_bridge::{
    Bridge, HelperDraft,
    protocol::{JobEvent, JobSpec, ReceiptState},
    ssh, trust,
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[test]
#[ignore = "installs and removes the worker on the selected real Windows helper"]
fn install_repair_probe_remove() {
    let started = Instant::now();
    let log = |message: &str| println!("{:6.2}s {message}", started.elapsed().as_secs_f32());
    let existing = Bridge::at(&PathBuf::from(env::var_os("RW_LIVE_STATE").unwrap()));
    let saved = existing
        .helper(&env::var("RW_LIVE_HELPER").unwrap())
        .unwrap();
    let worker_file = PathBuf::from(env::var_os("RW_LIVE_WORKER").unwrap());
    let bytes = fs::read(&worker_file).unwrap();
    let expected = format!("{:x}", Sha256::digest(&bytes));
    let state = tempfile::tempdir().unwrap();
    let bridge = Bridge::at(&state.path().join("bridge"));
    let draft = HelperDraft {
        name: "Lifecycle test".into(),
        target: saved.target,
        ..Default::default()
    };
    let preview = bridge
        .preview(&draft)
        .expect("read the saved alias without checking the import box");
    assert!(preview.resolved.from_alias);
    assert_eq!(preview.fingerprint, saved.host_key.fingerprint);
    log("automatically resolved the alias and matched its previously confirmed fingerprint");
    let helper = bridge.trust(&draft, &saved.host_key.fingerprint).unwrap();
    let id = &helper.id;
    let enrollment = helper.enrollment_id();
    let (_, sign_in) = bridge.test(id).unwrap();
    log(&format!(
        "signed in to {} using {}",
        sign_in.os.hostname, sign_in.os.shell
    ));
    let gpus = bridge.detect_gpu(id).unwrap().gpus;
    assert!(!gpus.is_empty());
    for gpu in &gpus {
        log(&format!("detected {}", gpu.name));
    }
    let verify_install = |action: &str| {
        let before = Instant::now();
        let row = bridge
            .install_worker(id, &enrollment, &worker_file)
            .unwrap();
        assert!(row.worker_unconfirmed.is_none());
        let installed = row.worker.unwrap();
        assert_eq!(installed.sha256, expected);
        let live = bridge.live(id);
        assert!(live.error.is_none(), "{:?}", live.error);
        let status = live.worker.unwrap();
        assert_eq!(status.worker, installed.version);
        log(&format!(
            "{action} confirmed in {:.2}s, worker {}, {} bytes, local SHA-256 {expected}",
            before.elapsed().as_secs_f32(),
            status.worker,
            bytes.len()
        ));
    };
    verify_install("install");
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        verify_install("repair");
        // Query the driver through the actual job scheduler. This uses no render
        // workload and leaves jobs outside this enrollment alone.
        let job_id = format!("worker-probe-{}", uuid::Uuid::new_v4().simple());
        let spec = JobSpec {
            program: r"C:\Windows\System32\nvidia-smi.exe".into(),
            args: vec![
                "--query-gpu=index,name".into(),
                "--format=csv,noheader".into(),
            ],
            cwd: None,
            env: Default::default(),
            timeout_s: Some(20),
        };
        let mut lines = Vec::new();
        let report = bridge
            .run_job(
                id,
                &job_id,
                &spec,
                &[],
                64,
                &AtomicBool::new(false),
                &mut |event| {
                    if let JobEvent::Log { line, .. } = event {
                        lines.push(line.clone());
                    }
                },
            )
            .expect("run the GPU driver probe through the worker");
        assert_eq!(
            (report.receipt.state, report.receipt.exit_code),
            (ReceiptState::Finished, Some(0))
        );
        assert!(!report.replayed);
        let gpu = gpus
            .iter()
            .find(|gpu| Some(gpu.index) == report.gpu_index)
            .expect("the worker was assigned one of the detected GPUs");
        assert!(
            lines.iter().any(|line| line.contains(&gpu.name)),
            "{lines:?}"
        );
        log(&format!(
            "GPU probe finished on slot {:?} in {:.2}s, driver reported {lines:?}",
            report.gpu_index, report.receipt.elapsed_s
        ));
        bridge.clean_job(id, &job_id).unwrap();
    }));
    let (row, removed) = bridge.remove_worker(id, &enrollment).unwrap();
    assert!(row.worker.is_none() && row.worker_unconfirmed.is_none());
    assert!(!removed.leftover);
    let route = trust::route(bridge.root(), &row).unwrap();
    let tools = ssh::Tools::system();
    let check = || {
        ssh::ssh_command(
            &tools,
            &route,
            r#"if exist "%LOCALAPPDATA%\Reelwright\worker" (echo present) else (echo absent)"#,
            ssh::CONNECT_TIMEOUT_SECS,
        )
    };
    let reply = ssh::exchange(&check, &[], Duration::from_secs(15)).unwrap();
    assert_eq!(String::from_utf8_lossy(&reply.stdout).trim(), "absent");
    log(
        "removed the worker, cleared the install record, and verified the remote worker folder is absent",
    );
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
