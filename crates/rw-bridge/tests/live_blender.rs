//! A live run of "Install Blender" against a real helper, with no window: trust, sign-in, worker,
//! then the Blender job (rw_bridge::blender_install), then the worker is removed again. On a
//! helper that already has Blender 4 or newer it finds that one ("existing"); on one without, it
//! downloads, checks and installs Blender for the helper's user. Ignored unless asked for.
//!
//! ```text
//! set RW_LIVE_TARGET=renderpc                (an entry in your SSH config)
//! set RW_LIVE_FINGERPRINT=SHA256:...        (read on the helper itself)
//! set RW_LIVE_WORKER=C:\...\rw-worker.exe
//! cargo test -p rw-bridge --test live_blender -- --ignored --nocapture
//! ```

use rw_bridge::{Bridge, HelperDraft, protocol::JobEvent};
use std::{path::PathBuf, sync::atomic::AtomicBool, time::Instant};

#[test]
#[ignore = "needs a real helper; see the comment at the top of this file"]
fn a_helper_gets_blender_found_or_installed() {
    let target = std::env::var("RW_LIVE_TARGET").expect("RW_LIVE_TARGET");
    let confirmed = std::env::var("RW_LIVE_FINGERPRINT").expect("RW_LIVE_FINGERPRINT");
    let worker = PathBuf::from(std::env::var("RW_LIVE_WORKER").expect("RW_LIVE_WORKER"));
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
    let helper = bridge.trust(&draft, &confirmed).expect("trust");
    let id = helper.id.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bridge.test(&id).expect("sign in");
        bridge.detect_gpu(&id).expect("gpu");
        let enrollment = bridge.helper(&id).unwrap().enrollment;
        bridge.install_worker(&id, &enrollment, &worker).expect("install worker");
        lap("worker installed");
        assert!(bridge.helper(&id).unwrap().blender_python.is_none());
        let request = rw_bridge::protocol::unique_request_id("blender").unwrap();
        let cancel = AtomicBool::new(false);
        let installed = bridge
            .install_blender_enrolled(&id, &enrollment, &request, &cancel, &mut |event| match event {
                JobEvent::Progress { progress, .. } => lap(&format!("step {:?}/{:?}: {}", progress.frame, progress.total, progress.message.as_deref().unwrap_or(""))),
                JobEvent::Log { line, .. } => lap(&format!("log: {line}")),
                JobEvent::Finished { receipt, .. } => lap(&format!("finished: exit {:?}, outputs {:?}", receipt.exit_code, receipt.outputs.iter().map(|o| &o.name).collect::<Vec<_>>())),
                _ => {}
            })
            .expect("install blender");
        lap(&format!("{} Blender {} at {}", installed.found.found, installed.found.version, installed.found.blender));
        let saved = bridge.helper(&id).unwrap().blender_python.expect("Blender saved on the helper");
        assert_eq!(saved, installed.found.blender);
        assert!(saved.to_lowercase().ends_with("\\blender.exe"), "{saved}");
        lap(&format!("saved as the helper's Blender: {saved}"));
        // What the Machines card does next: the test render, with the Blender just found or installed.
        let render = rw_bridge::protocol::unique_request_id("test-render").unwrap();
        let passed = bridge
            .test_render_enrolled(&id, &enrollment, &render, &["frames"], &cancel, &mut |event| {
                if let JobEvent::Finished { receipt, .. } = event {
                    lap(&format!("test render finished: exit {:?}", receipt.exit_code));
                }
            })
            .expect("test render with the saved Blender");
        lap(&format!("test render passed: {} frames on {}", passed.evidence.frames, passed.evidence.device));
    }));
    // Whatever happened above, leave the helper as it was found.
    let enrollment = bridge.helper(&id).expect("still saved").enrollment;
    let removed = bridge.remove_worker(&id, &enrollment);
    lap(&format!("worker removed from the helper: {}", removed.is_ok()));
    bridge.forget(&id).expect("forget");
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    removed.expect("remove worker");
}
