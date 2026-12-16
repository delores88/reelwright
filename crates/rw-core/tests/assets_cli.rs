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

/// The engine's words for a different file under a name the film already has. The Studio's asset_error turns exactly
/// these into the clash card (its test `the_engines_clash_refusal_is_the_clash_card` is fed this text), so a change
/// here must change that test too.
#[test]
fn a_different_file_under_a_taken_name_is_refused_in_the_engines_words() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let first = dir.path().join("notes.txt");
    fs::write(&first, "take one")?;
    assets(&project, "add", &[first.to_str().unwrap()], true)?;
    fs::create_dir(dir.path().join("other"))?;
    let second = dir.path().join("other/notes.txt");
    fs::write(&second, "take two")?;
    let refused = assets(&project, "add", &[second.to_str().unwrap()], false)?;
    assert_eq!(refused["message"], r#"Another asset already uses the filename "notes.txt"."#, "{refused}");
    assert_eq!(fs::read_to_string(project.join("assets/notes.txt"))?, "take one");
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

/// A file of `bytes` zero bytes, made without writing them (the disk hands back zeros past what was written).
fn large(path: &Path, bytes: u64) -> Result<()> {
    fs::File::create(path)?.set_len(bytes)?;
    Ok(())
}

/// The step lines of a call, each with its progress, if it said any.
fn said(lines: &[Value], step: &str) -> Vec<(Option<u64>, Option<u64>)> {
    lines
        .iter()
        .filter(|l| l["event"] == "asset_step" && l["step"] == step)
        .map(|l| (l["done_bytes"].as_u64(), l["bytes"].as_u64()))
        .collect()
}

/// A step's lines after its first (the step announced), as amounts read of a file of `bytes`; None if one of them
/// isn't a progress line of that file.
fn amounts(said: &[(Option<u64>, Option<u64>)], bytes: u64) -> Option<Vec<u64>> {
    said.iter().skip(1).map(|&(done, of)| done.filter(|_| of == Some(bytes))).collect()
}

/// Whether `done`, one step's progress lines in order, reads as `passes` reads of a file of `bytes`, each saying how
/// far it had got at least every GiB: within a read the amounts rise, the first comes within a GiB of the start,
/// each within a GiB of the one before, and the last within a GiB of the end. A read also says so every 30 s, so how
/// many lines it says depends on how busy the machine is (timeline-ui's review 5); this holds however many.
fn reads(done: &[u64], bytes: u64, passes: usize) -> bool {
    const GIB: u64 = 1 << 30;
    // A read says so once it has read a GiB more, so a line may come up to one read's buffer past the GiB.
    const SLACK: u64 = 1 << 20;
    let one = |r: &[u64]| {
        r.first().is_some_and(|&first| first > 0 && first <= GIB + SLACK)
            && r.windows(2).all(|w| w[0] < w[1] && w[1] - w[0] <= GIB + SLACK)
            && r.last().is_some_and(|&last| last <= bytes && bytes - last < GIB)
    };
    match passes {
        0 => done.is_empty(),
        1 => one(done),
        _ => (1..done.len()).any(|i| one(&done[..i]) && reads(&done[i..], bytes, passes - 1)),
    }
}

/// The check above, on lines a 1.25 GiB file's three reads can say: one line each on an idle machine; on a busy one,
/// the 30 s rule firing first (timeline-ui's run said 1,040,752,640 bytes first), or several lines in one read.
#[test]
fn reads_are_told_apart_however_many_lines_each_says() {
    let (gib, bytes) = (1u64 << 30, 5u64 << 28);
    assert!(reads(&[gib, gib, gib], bytes, 3));
    assert!(reads(&[1_040_752_640, gib, gib], bytes, 3));
    assert!(reads(&[gib / 3, gib, gib, gib / 2, gib, bytes], bytes, 3));
    // A read that said nothing, or a gap of more than a GiB, is not three reads that each said how far they had got.
    assert!(!reads(&[gib, gib], bytes, 3));
    assert!(!reads(&[gib, gib, gib], bytes, 4));
    assert!(!reads(&[bytes, bytes, bytes], 3 * gib, 3));
}

/// Timeline-core's review M1: a large file's hash and copy say how far they've got (every GiB, or 30 s), so the
/// Studio, which stops an engine silent for 10 min outside a step with its own limit, never stops a large file on a
/// slow disk that is still being read. Adding a 1.25 GiB file reads it three times (the source, the copy, the copy
/// checked) and the folder's read reads it once more: each says it has read 1 GiB of 1.25.
#[test]
#[ignore = "reads 5 GB and writes 1.25 GB"]
fn a_large_files_hash_and_copy_say_how_far_they_have_got() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let bytes = 5u64 << 28;
    let source = dir.path().join("long-take.mov");
    large(&source, bytes)?;
    let lines = assets_with_steps(&project, "add", &[source.to_str().unwrap()])?;
    let reply = lines.last().context("no reply")?;
    assert_eq!(reply["index"]["assets"][0]["size"], bytes, "{reply}");
    let (copy, file) = (said(&lines, "copy"), said(&lines, "file"));
    assert_eq!((copy[0], file[0]), ((None, None), (None, None)), "{lines:?}");
    assert!(amounts(&copy, bytes).is_some_and(|d| reads(&d, bytes, 3)), "{lines:?}");
    assert!(amounts(&file, bytes).is_some_and(|d| reads(&d, bytes, 1)), "{lines:?}");
    // Every step that names a file names this one (speech setup names none).
    assert!(lines.iter().all(|l| l["file"].is_null() || l["file"] == "assets/long-take.mov"), "{lines:?}");
    Ok(())
}

/// Timeline-ui's review 6: a large file deleted outside the app and added again. Its earlier original is still kept
/// under its name, so the add hashes that too, to tell whether these are the same bytes again; that hash says how far
/// it has got like the others, so the add reads the file four times (the source, the copy, the kept original, the copy
/// checked), each saying so.
#[test]
#[ignore = "reads about 10 GB and writes 2.5 GB"]
fn a_file_added_again_after_it_was_deleted_says_how_far_the_kept_originals_hash_has_got() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let bytes = 5u64 << 28;
    let source = dir.path().join("long-take.mov");
    large(&source, bytes)?;
    assets(&project, "add", &[source.to_str().unwrap()], true)?;
    // Deleted outside the app: the film's copy is read-only, and its original stays kept under a second name.
    let added = project.join("assets/long-take.mov");
    let mut writable = fs::metadata(&added)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    fs::set_permissions(&added, writable)?;
    fs::remove_file(&added)?;
    let lines = assets_with_steps(&project, "add", &[source.to_str().unwrap()])?;
    let reply = lines.last().context("no reply")?;
    assert_eq!(reply["index"]["assets"][0]["size"], bytes, "{reply}");
    let copy = said(&lines, "copy");
    assert_eq!(copy[0], (None, None), "{lines:?}");
    assert!(amounts(&copy, bytes).is_some_and(|d| reads(&d, bytes, 4)), "{lines:?}");
    Ok(())
}

/// A directory junction at `link` to `target`, both relative to `at`.
fn junction(at: &Path, link: &str, target: &str) -> Result<()> {
    let made = Command::new("cmd.exe").current_dir(at).args(["/d", "/c", "mklink", "/j", link, target]).output()?;
    ensure!(made.status.success(), "could not make the junction {link}");
    Ok(())
}

/// Timeline-ui's review 4: a read clears what a stopped call left only inside the film. Each of the three places the
/// sweep looks, made a junction to a folder outside the film holding a file with a scratch name: that file stays.
/// A linked asset-cache is refused, as before; the sweep before that refusal no longer reaches through it.
#[test]
fn a_read_never_clears_anything_outside_the_film_through_a_linked_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let film = dir.path().join("film");
    fs::create_dir(&film)?;
    assets(&film, "index", &[], true)?;
    let theirs = dir.path().join("outside/keep/.tmpAbC123");
    fs::create_dir_all(theirs.parent().unwrap())?;
    fs::write(&theirs, b"not the film's")?;
    let read = || Command::new(env!("CARGO_BIN_EXE_rw")).args(["assets", "index"]).arg(&film).output();

    // The film's asset-cache is a link to the folder outside.
    fs::remove_dir_all(film.join("asset-cache"))?;
    junction(dir.path(), "film\\asset-cache", "outside")?;
    let refused = assets(&film, "index", &[], false)?;
    assert!(theirs.is_file(), "the read deleted a file outside the film, through the linked asset-cache");
    assert!(refused.to_string().contains("unsafe directory"), "{refused}");

    // A file's folder in the film's own asset-cache is a link to it.
    fs::remove_dir(film.join("asset-cache"))?;
    fs::create_dir(film.join("asset-cache"))?;
    junction(dir.path(), "film\\asset-cache\\0123456789abcdef", "outside\\keep")?;
    read()?;
    assert!(theirs.is_file(), "the read deleted a file outside the film, through a linked folder in asset-cache");

    // A staged copy's name in the film's folder is a link to it.
    junction(dir.path(), "film\\.rw-asset-copy-linked", "outside\\keep")?;
    read()?;
    assert!(theirs.is_file(), "the read deleted a file outside the film, through a link named as a staged copy");
    Ok(())
}

/// Timeline-core's review L2 (and L1's question, what a stopped add leaves): rw stopped while it copies a dropped file
/// in, as the Studio stops an engine that went quiet, leaves no file in the film's assets (the copy is published whole
/// or not at all) but leaves its staged copy in the film's folder; the next read of the folder clears it.
#[test]
#[ignore = "writes about 2 GB"]
fn a_stopped_add_leaves_nothing_in_assets_and_the_next_read_clears_its_staged_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("film");
    fs::create_dir(&project)?;
    let source = dir.path().join("long-take.mov");
    large(&source, 900 << 20)?;
    let staged = || -> Result<Vec<std::path::PathBuf>> {
        Ok(fs::read_dir(&project)?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".rw-asset-copy-"))
            .map(|e| e.path())
            .collect())
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", "add"])
        .arg(&project)
        .arg(&source)
        .arg("--steps")
        .stdout(std::process::Stdio::null())
        .spawn()?;
    // Stopped once the copy has begun, as the Studio's watch stops rw (it holds the only handle to rw's job).
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        ensure!(child.try_wait()?.is_none(), "the add ended before it could be stopped mid-copy");
        ensure!(std::time::Instant::now() < until, "no staged copy appeared");
        if staged()?.iter().any(|p| fs::metadata(p).is_ok_and(|m| m.len() > 0)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    child.kill()?;
    child.wait()?;
    let left = staged()?;
    assert_eq!(left.len(), 1, "the stopped add left {left:?}");
    let partial = fs::metadata(&left[0])?.len();
    assert!(!project.join("assets/long-take.mov").exists(), "a stopped add put its file in the film's assets");
    let reply = assets(&project, "index", &[], true)?;
    assert_eq!(reply["index"]["assets"], json!([]));
    assert_eq!(staged()?, Vec::<std::path::PathBuf>::new(), "the next read left the stopped add's staged copy");
    println!("Stopped mid-copy with {partial} of {} bytes staged; nothing in assets; the next read cleared it.", 900 << 20);
    Ok(())
}

/// Timeline-core's review L3: rw stopped while it listens for speech leaves its scratch folder in the file's
/// asset-cache folder (the sound it decoded for the recognizer, tens of MB); the next read clears it.
#[test]
#[ignore = "requires RW_TEST_FFMPEG, RW_TEST_SPEECH_WAV and an installed en-US desktop recognizer"]
fn a_stopped_read_leaves_its_scratch_and_the_next_read_clears_it() -> Result<()> {
    let ffmpeg = std::env::var("RW_TEST_FFMPEG")?;
    let speech = std::env::var("RW_TEST_SPEECH_WAV")?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("assets"))?;
    fs::copy(&speech, root.join("assets/interview.wav"))?;
    let scratch = || -> Vec<(std::path::PathBuf, u64)> {
        let mut found = Vec::new();
        for cache in fs::read_dir(root.join("asset-cache")).into_iter().flatten().flatten() {
            for entry in fs::read_dir(cache.path()).into_iter().flatten().flatten() {
                if entry.file_name().to_string_lossy().starts_with(".tmp") {
                    let wav: u64 = fs::read_dir(entry.path())
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| e.file_name().to_string_lossy().ends_with(".wav"))
                        .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                        .sum();
                    found.push((entry.path(), wav));
                }
            }
        }
        found
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["assets", "index"])
        .arg(root)
        .args(["--ffmpeg", ffmpeg.as_str(), "--steps"])
        .stdout(std::process::Stdio::null())
        .spawn()?;
    // Stopped once it has decoded sound for the recognizer.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        ensure!(child.try_wait()?.is_none(), "the read ended before it could be stopped");
        ensure!(std::time::Instant::now() < until, "no decoded sound appeared");
        if scratch().iter().any(|(_, wav)| *wav > 1 << 20) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill()?;
    child.wait()?;
    let left = scratch();
    assert!(!left.is_empty(), "the stopped read left no scratch");
    let reply = assets(root, "index", &["--ffmpeg", ffmpeg.as_str()], true)?;
    assert_eq!(reply["index"]["assets"][0]["transcript"]["status"], "ready", "{reply}");
    assert_eq!(scratch(), Vec::new(), "the next read left the stopped read's scratch");
    println!("Stopped mid-read with {} bytes of decoded sound in {:?}; the next read cleared it.", left[0].1, left[0].0.file_name());
    Ok(())
}


/// A clip with no speech in it is read again on each visit (its transcript is "unavailable"). The read makes the
/// same poster and finds the same facts, so the film's files stay as they were: opening the film must not make the
/// Library show it as edited today (0.9.2 newcomer test: poster.jpg rewritten in every film opened).
#[test]
#[ignore = "requires RW_TEST_FFMPEG"]
fn reading_a_clip_again_rewrites_none_of_the_films_files() -> Result<()> {
    let ffmpeg = std::env::var("RW_TEST_FFMPEG")?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("assets"))?;
    let out = Command::new(&ffmpeg)
        .current_dir(root)
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=96x64:rate=12:duration=3"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-shortest", "-c:v", "mpeg4", "-c:a", "aac"])
        .arg("assets/tone.mp4")
        .output()?;
    ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let args = ["--ffmpeg", ffmpeg.as_str()];
    let reply = assets(root, "index", &args, true)?;
    let item = &reply["index"]["assets"][0];
    let poster = root.join(item["poster"].as_str().context("no poster")?);
    let cache = poster.parent().unwrap().to_owned();
    let mut files = vec![poster, root.join("asset-index.json")];
    for e in fs::read_dir(&cache)? {
        let p = e?.path();
        if p.extension().is_some_and(|x| x == "json") {
            files.push(p);
        }
    }
    let times = |files: &[std::path::PathBuf]| -> Result<Vec<_>> {
        files.iter().map(|p| Ok(fs::metadata(p)?.modified()?)).collect()
    };
    let before = times(&files)?;
    let root_before = fs::metadata(root)?.modified()?;
    std::thread::sleep(std::time::Duration::from_millis(50));
    let again = assets(root, "index", &args, true)?;
    assert_eq!(again["index"], reply["index"]);
    assert_eq!(times(&files)?, before, "a read again rewrote {files:?}");
    assert_eq!(fs::metadata(root)?.modified()?, root_before, "a read again made a file in the film's folder");
    Ok(())
}
