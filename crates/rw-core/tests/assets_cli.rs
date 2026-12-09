use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn assets(project: &Path, action: &str, args: &[&str], success: bool) -> Result<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", action])
        .arg(project)
        .args(args)
        .output()?;
    let reply: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| String::from_utf8_lossy(&out.stderr).into_owned())?;
    ensure!(success == out.status.success(), "{reply}");
    assert_eq!(reply["ok"], success);
    Ok(reply)
}

#[test]
fn import_rescan_and_remove_by_reviewed_content() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let source = dir.path().join("notes.txt");
    fs::write(&source, "take one")?;
    let added = assets(&project, "add", &[source.to_str().unwrap()], true)?;
    let item = &added["index"]["assets"][0];
    let id = item["id"].as_str().unwrap();
    assert_eq!(id, rw_core::project::file_hash(&source)?);
    assert_eq!(item["file"], "assets/notes.txt");
    assert_eq!(item["kind"], "document");
    assert_eq!(item["size"], 8);
    assert_eq!(item["transcript"]["status"], "not_applicable");
    fs::write(&source, "take two")?;
    assets(&project, "add", &[source.to_str().unwrap()], false)?;
    let stored = project.join("assets/notes.txt");
    let copy = project.join("assets/second.txt");
    fs::copy(&stored, &copy)?;
    // Windows copies the original's read-only flag (rw_core::originals); this copy is the user's.
    let mut writable = fs::metadata(&copy)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    fs::set_permissions(&copy, writable)?;
    let reindexed = assets(&project, "index", &[], true)?;
    assert_eq!(reindexed["index"]["assets"][1]["id"], id);
    fs::write(
        project.join("script.json"),
        json!({"version":2,"title":"Film","scenes":[{
            "id":"opening","timing":{"kind":"silent","duration_ms":1000},
            "layers":[{"kind":"photo","asset":id,"id":"picture"}]
        }]})
        .to_string(),
    )?;
    let remove = ["--file", "assets/notes.txt", "--expected-id", id];
    assets(&project, "remove", &remove, true)?;
    assets(&project, "remove", &remove, true)?;
    let last = ["--file", "assets/second.txt", "--expected-id", id];
    assets(&project, "remove", &last, false)?;
    fs::write(&copy, "take two")?;
    assets(&project, "remove", &last, false)?;
    assert_eq!(fs::read_to_string(&copy)?, "take two");
    let index = assets(&project, "index", &[], true)?;
    assert_eq!(
        index["index"]["assets"][0]["id"],
        rw_core::project::file_hash(&source)?
    );
    assert_eq!(
        rw_core::project::read(&project.join("asset-index.json"))?,
        index["index"]
    );
    Ok(())
}

#[test]
fn failed_scan_preserves_the_last_complete_index() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let film = dir.path().join("film");
    fs::create_dir(&film)?;
    assets(&film, "index", &[], true)?;
    let before = fs::read(film.join("asset-index.json"))?;
    let external = dir.path().join("outside");
    fs::create_dir(&external)?;
    let result = Command::new("cmd.exe")
        .current_dir(dir.path())
        .args([
            "/d",
            "/c",
            "mklink",
            "/j",
            "film\\assets\\linked",
            "outside",
        ])
        .output()?;
    ensure!(
        result.status.success(),
        "could not create the directory junction fixture"
    );
    assets(&film, "index", &[], false)?;
    assert_eq!(fs::read(film.join("asset-index.json"))?, before);
    Ok(())
}

/// `rw assets … --steps` (0.8.1): its stdout lines, each parsed.
fn assets_with_steps(project: &Path, action: &str, args: &[&str]) -> Result<Vec<Value>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", action])
        .arg(project)
        .args(args)
        .arg("--steps")
        .output()?;
    ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).with_context(|| l.to_owned()))
        .collect()
}

#[test]
fn steps_come_before_the_reply_and_name_each_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let source = dir.path().join("notes.txt");
    fs::write(&source, "take one")?;
    let lines = assets_with_steps(&project, "add", &[source.to_str().unwrap()])?;
    let (reply, steps) = lines.split_last().context("no reply")?;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["index"]["assets"][0]["file"], "assets/notes.txt");
    assert_eq!(
        steps,
        [
            json!({"event":"asset_step","step":"copy","file":"assets/notes.txt"}),
            json!({"event":"asset_step","step":"file","file":"assets/notes.txt"}),
        ]
    );
    // Without --steps the reply is still the only line.
    assert_eq!(assets(&project, "index", &[], true)?["index"]["assets"][0]["file"], "assets/notes.txt");
    Ok(())
}

/// A long spoken clip is read in full at the normal limits, step by step, with each step's limit
/// above the time it took. RW_TEST_SPEECH_WAV should be a few minutes of speech.
#[test]
#[ignore = "requires RW_TEST_FFMPEG, RW_TEST_SPEECH_WAV and an installed en-US desktop recognizer"]
fn a_long_spoken_clip_is_read_in_full_within_its_limits() -> Result<()> {
    let ffmpeg = std::env::var("RW_TEST_FFMPEG")?;
    let speech = std::env::var("RW_TEST_SPEECH_WAV")?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("assets"))?;
    let out = Command::new(&ffmpeg)
        .current_dir(root)
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30", "-i", &speech])
        .args(["-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "assets/long-take.mp4"])
        .output()?;
    ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let started = std::time::Instant::now();
    let mut at = Vec::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", "index"])
        .arg(root)
        .args(["--ffmpeg", ffmpeg.as_str(), "--steps"])
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    for line in std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().context("stdout")?)) {
        let line: Value = serde_json::from_str(&line?)?;
        at.push((started.elapsed(), line));
    }
    ensure!(child.wait()?.success());
    let (_, reply) = at.last().context("no reply")?;
    let item = &reply["index"]["assets"][0];
    let duration = item["duration_ms"].as_u64().context("duration")?;
    assert!(duration >= 60_000, "use a longer RW_TEST_SPEECH_WAV: {duration} ms");
    assert_eq!(item["transcript"]["status"], "ready", "{item}");
    assert_eq!(item["warnings"], json!([]), "{item}");
    let steps: Vec<&str> = at.iter().filter_map(|(_, l)| l["step"].as_str()).collect();
    assert_eq!(steps, ["speech_setup", "file", "probe", "poster", "sound", "speech"]);
    // Each limited step ended well inside its limit.
    for pair in at.windows(2) {
        let ((t0, step), (t1, _)) = (&pair[0], &pair[1]);
        if let Some(limit) = step["limit_ms"].as_u64() {
            let took = (*t1 - *t0).as_millis() as u64;
            println!("{} took {took} ms of {limit} ms", step["step"]);
            assert!(took < limit, "{step} took {took} ms");
        }
    }
    let speech_limit = at.iter().find(|(_, l)| l["step"] == "speech").and_then(|(_, l)| l["limit_ms"].as_u64());
    assert_eq!(speech_limit, Some((duration * 3 / 2).max(120_000)));
    println!("{} words from {duration} ms of speech in {:?}", item["transcript"]["words"].as_array().map_or(0, Vec::len), started.elapsed());
    Ok(())
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG, RW_TEST_SPEECH_WAV and an installed en-US desktop recognizer"]
fn indexes_rotated_spoken_video_and_reuses_its_poster() -> Result<()> {
    let ffmpeg = std::env::var("RW_TEST_FFMPEG")?;
    let speech = std::env::var("RW_TEST_SPEECH_WAV")?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("assets"))?;
    let encode = |args: &[&str]| -> Result<()> {
        let out = Command::new(&ffmpeg)
            .current_dir(root)
            .args(["-nostdin", "-v", "error"])
            .args(args)
            .output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    encode(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=96x64:rate=12",
        "-i",
        &speech,
        "-af",
        "adelay=1500:all=1",
        "-shortest",
        "-c:v",
        "mpeg4",
        "-c:a",
        "aac",
        "plain.mp4",
    ])?;
    encode(&[
        "-display_rotation",
        "90",
        "-i",
        "plain.mp4",
        "-map",
        "0",
        "-c",
        "copy",
        "assets/arrival.mp4",
    ])?;
    let args = ["--ffmpeg", ffmpeg.as_str()];
    let reply = assets(root, "index", &args, true)?;
    let item = &reply["index"]["assets"][0];
    assert_eq!(
        (item["width"].as_u64(), item["height"].as_u64()),
        (Some(96), Some(64)),
        "{item}"
    );
    assert_eq!(item["rotation"], 270, "{item}");
    assert_eq!(item["fps"].as_f64(), Some(12.0));
    assert_eq!(item["has_audio"], true);
    assert_eq!(item["transcript"]["status"], "ready", "{item}");
    let words = item["transcript"]["words"].as_array().unwrap();
    assert!(words.len() >= 3, "{words:?}");
    assert!(words[0]["start_ms"].as_u64().unwrap() >= 1000, "{words:?}");
    for word in words {
        let start = word["start_ms"].as_u64().unwrap();
        let end = word["end_ms"].as_u64().unwrap();
        assert!(start < end && end <= item["duration_ms"].as_u64().unwrap());
    }
    let poster = root.join(item["poster"].as_str().unwrap());
    let jpeg = fs::read(&poster)?;
    assert!(jpeg.starts_with(&[0xff, 0xd8]));
    // SOF0 records height then width. This source's 96x64 picture displays as 64x96.
    assert!(
        jpeg.windows(9)
            .any(|w| w == [0xff, 0xc0, 0, 17, 8, 0, 96, 0, 64])
    );
    let script = json!({"version":2,"title":"Arrival","scenes":[{"id":"open",
    "timing":{"kind":"live_audio","duration_ms":2000,"layer_id":"cam"},"layers":[{
        "id":"cam","kind":"video","asset":item["id"],"in_ms":500,"out_ms":2500,
        "audio":{"enabled":true,"gain":1}
    }]}]});
    fs::write(root.join("script.json"), serde_json::to_vec(&script)?)?;
    let checked = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["film", "scenes", "validate"])
        .arg(root)
        .output()?;
    ensure!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stdout)
    );
    let first_write = poster.metadata()?.modified()?;
    fs::rename(
        root.join("assets/arrival.mp4"),
        root.join("assets/renamed.mp4"),
    )?;
    let next = assets(root, "index", &args, true)?;
    let next = &next["index"]["assets"][0];
    assert_eq!(next["id"], item["id"]);
    assert_eq!(next["file"], "assets/renamed.mp4");
    assert_eq!(first_write, poster.metadata()?.modified()?);
    fs::remove_file(&poster)?;
    assets(root, "index", &args, true)?;
    assert!(poster.is_file());
    Ok(())
}
