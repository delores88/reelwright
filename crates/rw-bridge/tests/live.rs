//! A live run against a real helper, with no window: trust, sign-in, GPU,
//! worker, jobs, files, the test render, and cleanup. Ignored unless asked
//! for, because it needs a helper and touches it (only inside
//! `%LOCALAPPDATA%\Reelwright\worker`, which it removes again at the end).
//!
//! ```text
//! set RW_LIVE_TARGET=renderpc                (an entry in your SSH config)
//! set RW_LIVE_FINGERPRINT=SHA256:...        (read on the helper itself)
//! set RW_LIVE_WORKER=C:\...\release\rw-worker.exe
//! set RW_LIVE_BLENDER=C:\...\python.exe     (optional: also run the test render)
//! cargo test -p rw-bridge --test live -- --ignored --nocapture
//! ```
//!
//! The state folder has a space in its name on purpose, so the quoting of
//! Reelwright's own pin file and profile is exercised against a real OpenSSH.

use rw_bridge::{
    Bridge, HelperDraft, JobInput, acceptance,
    error::ErrorKind,
    protocol::{JobEvent, JobSpec, ReceiptState},
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const SCRIPT: &str = "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":3}\r\necho RW_PROGRESS {\"frame\":2,\"total\":3}\r\necho a plain line\r\necho RW_PROGRESS {\"frame\":3,\"total\":3}\r\necho hello from the helper> \"%RW_OUT%\\result.txt\"\r\n";

/// A job that would take a minute, for the cancel and lost-session cases.
const WAIT_SCRIPT: &str = "@echo off\r\necho RW_PROGRESS {\"frame\":1,\"total\":9}\r\nping -n 60 127.0.0.1 >nul\r\necho survived> \"%RW_OUT%\\survived.txt\"\r\n";

#[test]
#[ignore = "needs a real helper; see the comment at the top of this file"]
fn a_helper_goes_from_unknown_to_running_a_job_and_back_to_clean() {
    let target = std::env::var("RW_LIVE_TARGET").expect("RW_LIVE_TARGET");
    let confirmed = std::env::var("RW_LIVE_FINGERPRINT").expect("RW_LIVE_FINGERPRINT");
    let worker = PathBuf::from(std::env::var("RW_LIVE_WORKER").expect("RW_LIVE_WORKER"));
    let blender = std::env::var("RW_LIVE_BLENDER").ok();
    let state = tempfile::tempdir().unwrap();
    let bridge = Bridge::at(&state.path().join("state with space").join("bridge"));
    let draft = HelperDraft {
        name: "Live Helper".into(),
        target,
        import_alias: true,
        ..HelperDraft::default()
    };
    let clock = Instant::now();
    let lap = |what: &str| println!("[{:6.2}s] {what}", clock.elapsed().as_secs_f64());

    // Observe: nothing is saved, nothing runs on the helper, no sign-in.
    let preview = bridge.preview(&draft).expect("preview");
    lap(&format!(
        "identity {} at {}@{}:{} (from alias: {}, key reference named: {})",
        preview.fingerprint,
        preview.resolved.user,
        preview.resolved.lan_address,
        preview.resolved.port,
        preview.resolved.from_alias,
        !preview.resolved.identity_candidates.is_empty()
    ));
    assert_eq!(preview.fingerprint, confirmed, "the helper presents the fingerprint read on it");
    assert!(bridge.helpers().unwrap().is_empty());

    // Trust is refused, with nothing saved, for any other fingerprint.
    for wrong in ["", "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"] {
        let refused = bridge.trust(&draft, wrong).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::HostKeyChanged);
        assert!(bridge.helpers().unwrap().is_empty());
    }
    let helper = bridge.trust(&draft, &confirmed).expect("trust");
    lap(&format!("trusted as {} ({}), key reference kept: {}", helper.id, helper.host_key_alias(), helper.identity_file.is_some()));
    assert!(bridge.root().join("helpers").join(&helper.id).join("known_hosts").is_file());
    // The same computer cannot be added twice.
    assert_eq!(bridge.preview(&draft).unwrap_err().kind, ErrorKind::InvalidInput);

    let id = helper.id.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (helper, signed_in) = bridge.test(&id).expect("sign in");
        lap(&format!("signed in: {} / {} / shell {} / {} ms", signed_in.os.label, signed_in.os.hostname, signed_in.os.shell, signed_in.latency_ms));
        assert!(helper.signed_in_at.is_some());
        assert_eq!(signed_in.os.shell, "cmd");

        let helper = bridge.detect_gpu(&id).expect("gpu");
        for gpu in &helper.gpus {
            lap(&format!("gpu {}: {} {} MB total, {} MB used, driver {}", gpu.index, gpu.name, gpu.vram_total_mb, gpu.vram_used_mb, gpu.driver));
        }
        assert!(!helper.gpus.is_empty());

        // No worker yet: asking it anything says so, and nothing runs.
        let cancel = AtomicBool::new(false);
        let spec = JobSpec {
            program: "C:\\Windows\\System32\\cmd.exe".into(),
            args: vec!["/d".into(), "/c".into(), "{in}\\job.cmd".into()],
            cwd: None,
            env: BTreeMap::from([("RW_OUT".to_string(), "{out}".to_string())]),
            timeout_s: Some(60),
        };
        assert_eq!(
            bridge.run_job(&id, "live-job-0", &spec, &[], 256, &cancel, &mut |_| {}).unwrap_err().kind,
            ErrorKind::WorkerMissing
        );

        // Install: shell check, helper-side lock, upload, verify-and-promote.
        let enrollment = bridge.helper(&id).unwrap().enrollment;
        let helper = bridge.install_worker(&id, &enrollment, &worker).expect("install worker");
        lap(&format!("worker {} installed, sha256 {}", helper.worker.as_ref().unwrap().version, &helper.worker.as_ref().unwrap().sha256[..12]));
        let live = bridge.live(&id);
        assert!(live.reachable && live.error.is_none(), "{:?}", live.error);
        let report = live.worker.expect("worker status");
        lap(&format!("worker status: host {}, {} GB free, {} gpu(s), {} job(s)", report.hostname, report.disk_free_bytes / (1 << 30), report.gpus.len(), report.jobs.len()));
        // Repair is the same install again.
        bridge.install_worker(&id, &enrollment, &worker).expect("repair worker");
        lap("worker repaired");

        // A job: one input file, progress lines, one output file.
        let staging = state.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("job.cmd"), SCRIPT).unwrap();
        let inputs = [JobInput { dir: staging.clone(), name: "job.cmd".into() }];
        let request_id = format!("live-job-{}", rw_bridge::protocol::now());
        let mut events = Vec::new();
        let report = bridge
            .run_job(&id, &request_id, &spec, &inputs, 256, &cancel, &mut |event| events.push(event.clone()))
            .expect("run job");
        let frames: Vec<u32> = events
            .iter()
            .filter_map(|e| match e {
                JobEvent::Progress { progress, .. } => progress.frame,
                _ => None,
            })
            .collect();
        lap(&format!(
            "job finished on gpu {:?}: exit {:?}, frames {frames:?}, {} output(s), {:.2} s on the helper",
            report.gpu_index, report.receipt.exit_code, report.receipt.outputs.len(), report.receipt.elapsed_s
        ));
        assert_eq!(frames, [1, 2, 3]);
        assert!(matches!(events.first(), Some(JobEvent::Started { .. })));
        assert_eq!((report.receipt.state, report.receipt.exit_code, report.replayed), (ReceiptState::Finished, Some(0), false));
        assert_eq!(report.receipt.outputs.len(), 1);
        assert_eq!(report.receipt.request_id, request_id);

        // The identical request again: reconciled before the helper's folder
        // is touched; the original receipt, no second run.
        let again = bridge.run_job(&id, &request_id, &spec, &inputs, 256, &cancel, &mut |_| {}).expect("replay");
        assert!(again.replayed);
        assert_eq!(again.receipt, report.receipt);
        assert_eq!(bridge.reconcile(&id, &request_id).expect("reconcile"), report.receipt);
        lap("identical repeat returned the original receipt");
        // A changed spec, and a changed input file with the same arguments,
        // are each refused under the used id before anything is sent.
        let mut changed = spec.clone();
        changed.args.push("extra".into());
        assert_eq!(
            bridge.run_job(&id, &request_id, &changed, &inputs, 256, &cancel, &mut |_| {}).unwrap_err().kind,
            ErrorKind::JobFailed
        );
        std::fs::write(staging.join("job.cmd"), SCRIPT.replace("hello", "HELLO")).unwrap();
        assert_eq!(
            bridge.run_job(&id, &request_id, &spec, &inputs, 256, &cancel, &mut |_| {}).unwrap_err().kind,
            ErrorKind::JobFailed
        );
        lap("a changed scene under the same id was refused, and the earlier inputs were not overwritten");

        // Files come home staged, limited, hash-checked, then published. A
        // good file already there survives a second fetch.
        let (pulled_dir, pulled) = bridge.fetch_outputs(&id, &request_id, &["pulled"]).expect("fetch outputs");
        assert_eq!(std::fs::read_to_string(&pulled[0]).unwrap().trim(), "hello from the helper");
        assert!(pulled_dir.starts_with(bridge.data_root()), "results land below the app's own folder");
        bridge.fetch_outputs(&id, &request_id, &["pulled"]).expect("fetch again");
        assert_eq!(std::fs::read_dir(&pulled_dir).unwrap().count(), 1, "the folder is exactly the verified set");
        assert_eq!(std::fs::read_dir(pulled_dir.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with('.')).count(), 0, "no staging or set-aside folder is left");
        lap("output streamed back inside its byte bound, hash checked, published as one folder; a second fetch replaced it whole");
        bridge.clean_job(&id, &request_id).expect("clean job");
        // The helper no longer has the job. The identical request is still
        // answered from this computer's own receipt: nothing is prepared,
        // uploaded or run, so a finished job cannot run twice.
        std::fs::write(staging.join("job.cmd"), SCRIPT).unwrap();
        let after_clean = bridge.run_job(&id, &request_id, &spec, &inputs, 256, &cancel, &mut |_| {}).expect("repeat after cleaning");
        assert!(after_clean.replayed);
        assert_eq!(after_clean.receipt, report.receipt);
        assert_eq!(bridge.reconcile(&id, &request_id).expect("local receipt"), report.receipt);
        assert!(bridge.live(&id).worker.expect("worker status").jobs.is_empty());
        lap("job folder removed from the helper; the identical request was then answered locally and nothing ran");

        // Cancel: a job that would run for a minute is stopped from here,
        // and the worker confirms it with a receipt.
        std::fs::write(staging.join("job.cmd"), WAIT_SCRIPT).unwrap();
        let cancel_id = format!("live-cancel-{}", rw_bridge::protocol::now());
        let stop = AtomicBool::new(false);
        let began = Instant::now();
        let cancelled = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(6));
                stop.store(true, Ordering::Release);
            });
            bridge.run_job(&id, &cancel_id, &spec, &inputs, 256, &stop, &mut |_| {})
        })
        .expect("a cancelled job still ends with its receipt");
        lap(&format!(
            "cancel: confirmed by the helper = {} after {:.1} s here, {:.2} s on the helper, {} output(s)",
            cancelled.cancel_confirmed,
            began.elapsed().as_secs_f64(),
            cancelled.receipt.elapsed_s,
            cancelled.receipt.outputs.len()
        ));
        assert!(cancelled.receipt.cancelled && cancelled.cancel_confirmed && cancelled.receipt.outputs.is_empty());
        assert!(began.elapsed() < Duration::from_secs(40), "the 60 s job was cut short");
        bridge.clean_job(&id, &cancel_id).expect("clean cancelled job");

        // A lost session: this computer's ssh process is killed mid-job. The
        // bridge must report "result unknown", run nothing again, and learn
        // what happened only by asking the helper.
        let lost_id = format!("live-lost-{}", rw_bridge::protocol::now());
        let never = AtomicBool::new(false);
        let lost = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(7));
                // Only this test's own session: the ssh.exe dialing this helper's alias.
                let _ = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"Name='ssh.exe'\" | Where-Object { $_.CommandLine -like '*reelwright-live-helper*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"])
                    .output();
            });
            bridge.run_job(&id, &lost_id, &spec, &inputs, 256, &never, &mut |_| {})
        })
        .expect_err("a killed session cannot report a finished job");
        lap(&format!("lost session: the app reports '{}' ({:?})", lost.title, lost.kind));
        assert_eq!(lost.kind, ErrorKind::ResultUnknown);
        assert_eq!(bridge.ledger(&lost_id).unwrap().unwrap().state, "unknown");
        std::thread::sleep(Duration::from_secs(3));
        let receipt = bridge.reconcile(&id, &lost_id).expect("the helper still has the job's receipt");
        lap(&format!("lost session: asked afterwards, the helper says state={:?} cancelled={} exit={:?}", receipt.state, receipt.cancelled, receipt.exit_code));
        assert!(receipt.state != ReceiptState::Running, "nothing is left running on the helper");
        // Sending the same request again never starts a second run.
        match bridge.run_job(&id, &lost_id, &spec, &inputs, 256, &never, &mut |_| {}) {
            Ok(again) => assert!(again.replayed, "a finished receipt is replayed"),
            Err(error) => assert_eq!(error.kind, ErrorKind::ResultUnknown, "an interrupted job stays unknown"),
        }
        assert!(bridge.live(&id).worker.expect("worker status").jobs.is_empty());
        bridge.clean_job(&id, &lost_id).expect("clean lost job");
        lap("lost session: nothing was re-run, and no job is running on the helper");

        // The test render, judged the way the app judges it.
        if let Some(blender) = &blender {
            bridge.set_blender_python(&id, Some(blender.clone())).expect("blender path");
            let render_id = format!("live-render-{}", rw_bridge::protocol::now());
            let mut seen_frames = Vec::new();
            let mut device_line = String::new();
            let passed = bridge
                .test_render(&id, &render_id, &["frames"], &never, &mut |event| {
                    if let JobEvent::Progress { progress, .. } = event {
                        if progress.frame == Some(0) {
                            device_line = progress.message.clone().unwrap_or_default();
                        } else if let Some(frame) = progress.frame {
                            seen_frames.push(frame);
                        }
                    }
                })
                .expect("test render passes every check");
            lap(&format!(
                "test render: {} frames in {:.1} s; Blender says {} on {:?} (\"{device_line}\"); confined to gpu {:?}; driver listed the job's process on it: {:?}",
                passed.evidence.frames,
                passed.report.receipt.elapsed_s,
                passed.evidence.device,
                passed.evidence.device_names,
                passed.evidence.gpu_index,
                passed.evidence.driver_confirmed
            ));
            assert_eq!(seen_frames, (1..=acceptance::FRAMES).collect::<Vec<_>>(), "live per-frame progress");
            assert!(matches!(passed.evidence.device.as_str(), "OPTIX" | "CUDA"));
            assert_eq!(passed.evidence.gpu_index, passed.report.gpu_index);
            assert!(passed.evidence.gpu_index.is_some(), "the reserved GPU was passed to the job");
            assert_eq!(passed.files.len(), acceptance::expected_names().len());
            for frame in 1..=acceptance::FRAMES {
                let bytes = std::fs::read(passed.folder.join(acceptance::frame_name(frame))).unwrap();
                assert_eq!(acceptance::decode_frame(&bytes), Some((acceptance::WIDTH, acceptance::HEIGHT)), "frame {frame} decodes at 640x360");
            }
            assert!(passed.cleaned, "the helper's copy was removed after the checks passed");
        }
    }));

    // Whatever happened above, leave the helper as it was found.
    let enrollment = bridge.helper(&id).expect("still saved").enrollment;
    let removed = bridge.remove_worker(&id, &enrollment);
    lap(&format!("worker removed from the helper: {}", removed.is_ok()));
    bridge.forget(&id).expect("forget");
    assert!(bridge.helpers().unwrap().is_empty());
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    removed.expect("remove worker");
}
