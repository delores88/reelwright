//! A disposable child executable speaks only the filesystem event protocol.
//! This exercises Windows containment and real file handoff without a renderer.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn wait_until(mut f: impl FnMut() -> bool) -> Result<()> {
    let start = Instant::now();
    while !f() {
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for fixture"
        );
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn renderer() -> Result<()> {
    if let Some(python) = env::var_os("RW_FIXTURE_BPY") {
        let status = Command::new(python).arg("-I").arg("driver.py").status()?;
        ensure!(
            status.success(),
            "development bpy reference returned {status}"
        );
        return Ok(());
    }

    let request: Value = serde_json::from_reader(File::open("request.json")?)?;
    let mut events = OpenOptions::new().append(true).open("events.jsonl")?;
    let mut emit = |message: Value| -> Result<()> {
        writeln!(events, "{message}")?;
        events.flush()?;
        Ok(())
    };
    let device = json!({"backend":"CPU","id":"CPU","name":"CPU"});
    emit(json!({"kind":"selected","device":device}))?;
    for frame in request["frames"].as_array().context("frames")? {
        fs::write(format!("frame-{frame}.png"), include_bytes!("frame.png"))?;
        emit(json!({"kind":"frame","device":device,"frame":frame,"seconds":0.1}))?;
        if let Some(marker) = env::var_os("RW_FIXTURE_HOLD") {
            let held = File::create(marker)?;
            held.lock()?;
            thread::sleep(Duration::from_secs(40));
        }
    }
    emit(json!({"kind":"done"}))
}

// Both fixture executables and the synthetic catalog live in a disposable directory.
// The shipping driver still follows its normal sibling verification entry point.
fn fixture(root: &Path) -> Result<std::path::PathBuf> {
    let cli = root.join("rw-blender.exe");
    fs::copy(env!("CARGO_BIN_EXE_rw-blender"), &cli)?;
    fs::copy(env::current_exe()?, root.join("rw-components.exe"))?;
    let host = root.join("installed/blender/4.5.16/blender-4.5.16-windows-x64/blender.exe");
    fs::create_dir_all(host.parent().unwrap())?;
    fs::copy(env::current_exe()?, host)?;
    fs::write(
        root.join("catalog.json"),
        serde_json::to_vec(&json!({"components":[{
        "id":"blender","version":"4.5.16","files":[{"sizeBytes":398426797,
        "sha256":"e258e90a1ebc14798ad65b3426bc5f11f5e0e013541c61cc7c3ee9bbf4ca0ce6","unpack":{"kind":"zip"}}]}]}))?,
    )?;
    fs::write(root.join("catalog.sig"), b"test only")?;
    Ok(cli)
}

fn render_command(cli: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(cli);
    cmd.args(["--app-version", "1.2.3-rc.1", "render"])
        .arg(root.join("catalog.json"))
        .arg(root.join("catalog.sig"))
        .arg(root);
    cmd
}

// Optional developer reference when the official portable executable is unavailable.
// The test-only host runs the existing Blender engine module and is never placed
// in a real component store or shipped. All progress/checkpoint handling goes
// through the production driver binary.
fn reference(args: &[std::ffi::OsString]) -> Result<()> {
    ensure!(
        args.len() == 4 || (args.len() == 5 && args[4] == "--kill-first"),
        "expected REFERENCE_PYTHON SHOT JOB DEVICE [--kill-first]"
    );
    let store = tempfile::tempdir()?;
    let cli = fixture(store.path())?;
    let render = || {
        let mut cmd = render_command(&cli, store.path());
        cmd.args(&args[1..4]).env("RW_FIXTURE_BPY", &args[0]);
        cmd
    };
    if args.len() == 5 {
        let receipt = Path::new(&args[2]).join("frame-000001.json");
        ensure!(!receipt.exists(), "kill test requires a new job");
        let mut child = render().spawn()?;
        let started = Instant::now();
        while !receipt.is_file() {
            ensure!(
                child.try_wait()?.is_none(),
                "driver exited before first frame"
            );
            if started.elapsed() > Duration::from_secs(600) {
                child.kill()?;
                child.wait()?;
                anyhow::bail!("first reference frame timed out");
            }
            thread::sleep(Duration::from_millis(50));
        }
        child.kill()?;
        child.wait()?;
        println!("hard-killed Rust driver after first real frame receipt");
    }
    ensure!(render().status()?.success(), "reference render failed");
    Ok(())
}

fn main() -> Result<()> {
    if env::current_exe()?
        .file_name()
        .is_some_and(|s| s == "rw-components.exe")
    {
        let args: Vec<_> = env::args_os().skip(1).collect();
        ensure!(
            matches!(args.len(), 6 | 8)
                && args[0] == "--app-version"
                && args[1] == "1.2.3-rc.1"
                && (args[2] == "verify" || args[2] == "fetch"),
            "missing caller app version at sibling S5 entry"
        );

        let catalog:Value=serde_json::from_slice(&fs::read(&args[3])?)?;
        let optional=catalog["components"][0]["optional"].as_bool()==Some(true);
        ensure!(if optional {args.len()==8 && args[6]=="--include" && args[7]=="blender"} else {args.len()==6},
            "caller did not verify the optional Blender membership");
        // The signature reaches S5 as given: a snapshot copy, or `-` for none.
        let signature = Path::new(&args[4]);
        ensure!(
            if env::var_os("RW_FIXTURE_NO_SIGNATURE").is_some() {
                args[4] == "-"
            } else {
                signature.file_name().is_some_and(|n| n == "catalog.sig") && signature.is_file()
            },
            "the catalog signature argument was not carried to S5"
        );
        ensure!(
            env::var_os("RW_FIXTURE_INACTIVE").is_none(),
            "fixture catalog inactive"
        );
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("--background") {
        return renderer();
    }
    if env::args().nth(1).as_deref() == Some("--render-reference") {
        return reference(&env::args_os().skip(2).collect::<Vec<_>>());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cli = fixture(root)?;
    let optional=env::args().nth(1).as_deref()==Some("--first-launch");
    if optional {
        let path=root.join("catalog.json");
        let mut catalog:Value=serde_json::from_slice(&fs::read(&path)?)?;
        catalog["components"][0]["optional"]=json!(true);
        fs::write(path,serde_json::to_vec(&catalog)?)?;
    }
    let fetch = Command::new(&cli)
        .args(["--app-version", "1.2.3-rc.1", "fetch"])
        .arg(root.join("catalog.json"))
        .arg(root.join("catalog.sig"))
        .arg(root)
        .env("LOCALAPPDATA", root.join("profile"))
        .output()?;
    ensure!(
        fetch.status.success(),
        "S4 failed to forward app version to S5 fetch"
    );
    // A release ships no catalog signature: `-` is carried to S5 as `-`.
    let unsigned = Command::new(&cli)
        .args(["--app-version", "1.2.3-rc.1", "fetch"])
        .arg(root.join("catalog.json"))
        .arg("-")
        .arg(root)
        .env("LOCALAPPDATA", root.join("profile"))
        .env("RW_FIXTURE_NO_SIGNATURE", "1")
        .output()?;
    ensure!(
        unsigned.status.success(),
        "S4 failed to carry no signature to S5 fetch: {}",
        String::from_utf8_lossy(&unsigned.stderr)
    );
    let devices = Command::new(&cli)
        .args(["--app-version", "1.2.3-rc.1", "devices"])
        .arg(root.join("catalog.json"))
        .arg(root.join("catalog.sig"))
        .arg(root)
        .env("LOCALAPPDATA", root.join("profile"))
        .env("RW_FIXTURE_INACTIVE", "1")
        .output()?;
    ensure!(
        !devices.status.success()
            && String::from_utf8_lossy(&devices.stderr).contains("fixture catalog inactive"),
        "S4 devices must forward the calling app version before launching Blender"
    );
    println!(
        "sibling S5 received calling app version 1.2.3-rc.1 on fetch and devices verification"
    );
    if optional {
        println!("Native Blender caller requested --include blender in both fetch and verify before opening the disposable device fixture.");
        return Ok(());
    }
    let shot = root.join("shot.json");
    fs::write(
        &shot,
        serde_json::to_vec(
            &json!({"template":"turntable","width":16,"height":16,"first":1,"last":3,"samples":1}),
        )?,
    )?;
    let run = |job: &Path| {
        let mut command = render_command(&cli, root);
        command
            .arg(&shot)
            .arg(job)
            .arg("CPU")
            .env("LOCALAPPDATA", root.join("profile"));
        command
    };
    let denied = run(&root.join("unactivated"))
        .env("RW_FIXTURE_INACTIVE", "1")
        .output()?;
    ensure!(
        !denied.status.success()
            && String::from_utf8_lossy(&denied.stderr).contains("rw-components verify failed")
    );
    ensure!(!root.join("unactivated/frame-000001.png").exists());
    println!(
        "inactive catalog: render forwarded caller version, present executable refused before launch"
    );
    for kill_parent in [true, false] {
        let job = root.join(if kill_parent { "kill" } else { "cancel" });
        let held = job.join("held-by-fixture");
        let mut child = run(&job)
            .env("RW_FIXTURE_HOLD", &held)
            .stdout(Stdio::null())
            .spawn()?;
        let receipt = job.join("frame-000001.json");
        wait_until(|| {
            receipt.exists() && held.exists() || child.try_wait().ok().flatten().is_some()
        })?;
        ensure!(receipt.exists(), "no first frame was checkpointed");
        let image = job.join("frame-000001.png");
        let timestamp = image.metadata()?.modified()?;
        let held = File::open(held)?;
        ensure!(held.try_lock().is_err(), "fixture did not acquire its lock");
        let competing = run(&job).output()?;
        ensure!(
            !competing.status.success()
                && String::from_utf8_lossy(&competing.stderr).contains("occupied slot")
        );
        if kill_parent {
            child.kill()?;
        } else {
            ensure!(
                Command::new(&cli)
                    .arg("cancel")
                    .arg(&job)
                    .status()?
                    .success()
            );
        }
        ensure!(!child.wait()?.success());
        wait_until(|| held.try_lock().is_ok())?;
        let resumed = run(&job).output()?;
        ensure!(
            resumed.status.success(),
            "{}",
            String::from_utf8_lossy(&resumed.stderr)
        );
        let output = String::from_utf8(resumed.stdout)?;
        let events = output
            .lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<Vec<Value>, _>>()?;
        ensure!(
            events
                .iter()
                .filter(|e| e["kind"] == "resumed_frame")
                .count()
                == 1
        );
        ensure!(events.iter().filter(|e| e["kind"] == "frame").count() == 2);
        ensure!(
            image.metadata()?.modified()? == timestamp,
            "first frame was rewritten"
        );
        println!(
            "{}: first frame kept, remaining 2 frames committed, child lock released",
            if kill_parent {
                "hard driver kill"
            } else {
                "targeted cancellation"
            }
        );

        fs::write(&image, b"corrupt")?;
        let repair = run(&job).output()?;
        ensure!(repair.status.success() && fs::read(image)? == include_bytes!("frame.png"));
        println!("receipt verification: damaged PNG re-rendered");
    }
    Ok(())
}
