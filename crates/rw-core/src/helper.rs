//! Delegate picture only. The normal local motion pass verifies every cached scene and commits the full schedule.
use anyhow::{Context, Result, ensure};
use rw_bridge::{
    Bridge, JobInput,
    protocol::{OutputFile, render_plan, request_digest},
};
use rw_core::{
    child,
    dirs::check_file_if_present,
    join,
    project::{self, Project},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Seek},
    path::Path,
    process::Stdio,
    sync::atomic::AtomicBool,
};

fn decode(
    ffmpeg: &Path,
    path: &Path,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
) -> Result<()> {
    let mut cmd = rw_core::assets::picture_decoder(ffmpeg, path, 0.)?;
    // A stream may change its coded dimensions after its first frame. Check
    // every filter configuration before an output encoder can auto-resize.
    let canvas = format!("crop=w='if(eq(iw,{width})*eq(ih,{height}),iw,iw+4)':h=ih");
    let mut child = cmd
        .args([
            "-xerror",
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            &canvas,
            "-noautoscale",
            "-fps_mode",
            "passthrough",
            "-threads:v",
            "1",
            "-f",
            "framehash",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stream = child
        .stdout
        .take()
        .context("Missing decoded frame report.")?;
    let checked = check_frames(BufReader::new(stream), width, height, fps, frames);
    if checked.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    checked?;
    ensure!(
        status.success(),
        "The helper picture could not be decoded to its last frame."
    );
    Ok(())
}

fn check_frames(
    mut stream: impl BufRead,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
) -> Result<()> {
    let mut size = false;
    let mut clock = false;
    let mut count = 0u64;
    let frame_bytes = u64::from(width) * u64::from(height) * 3 / 2;
    let mut headers = 0;
    let mut row = String::new();
    loop {
        row.clear();
        let n = (&mut stream).take(513).read_line(&mut row)?;
        if n == 0 {
            break;
        }
        ensure!(
            n <= 512 && row.ends_with('\n'),
            "Invalid decoded frame report length."
        );
        if let Some(v) = row.strip_prefix("#dimensions 0:") {
            ensure!(
                !size && v.trim() == format!("{width}x{height}"),
                "Unexpected decoded picture dimensions."
            );
            size = true;
        }
        if let Some(v) = row.strip_prefix("#tb 0:") {
            ensure!(
                !clock && v.trim() == format!("1/{fps}"),
                "Unexpected decoded picture time base."
            );
            clock = true;
        }
        if row.starts_with('#') {
            headers += 1;
            ensure!(
                count == 0 && headers <= 32,
                "Unexpected decoded frame headers."
            );
            continue;
        }
        let fields = row.split(',').map(str::trim).collect::<Vec<_>>();
        ensure!(
            size && clock
                && fields.len() == 6
                && fields[0] == "0"
                && fields[1].parse::<u64>()? == count
                && fields[2].parse::<u64>()? == count
                && fields[3] == "1"
                && fields[4].parse::<u64>()? == frame_bytes
                && render_plan::hash(fields[5])
                && count < frames,
            "Decoded picture differs from the approved frame size, timing or count."
        );
        count += 1;
    }
    ensure!(count == frames, "The helper picture ended early.");
    Ok(())
}

fn publish(
    folder: &Path,
    dir: &Path,
    plan: &Value,
    exported: &Value,
    ffmpeg: &Path,
    manifest: &[OutputFile],
    recheck: impl FnOnce() -> Result<Value>,
) -> Result<()> {
    // Retain the downloaded directory chain through decoding. The caller
    // holds the selected project's anchored render directory for publication.
    let folder = rw_core::scenes::PlanDirectory::open(folder, false)?;
    let declared = |name: &str| {
        manifest
            .iter()
            .find(|row| row.name == name)
            .context("Missing declared helper output.")
    };
    let metadata = declared("receipt.json")?;
    ensure!(
        metadata.size <= 16 * 1024,
        "Unexpected helper scene receipt size."
    );
    let verify = |name: &str| -> Result<(fs::File, String)> {
        let reference = declared(name)?;
        let (mut file, hash) = folder.pin(name)?;
        ensure!(
            file.metadata()?.len() == reference.size && hash == reference.sha256,
            "The downloaded {name} differs from the approved job receipt."
        );
        file.rewind()?;
        Ok((file, hash))
    };
    let (metadata, _) = verify("receipt.json")?;
    let receipt: Value = serde_json::from_reader(&metadata)?;
    let (mut video, hash) = verify("scene.mp4")?;
    let path = folder.path().join("scene.mp4");
    let scene = plan["scene"]["id"]
        .as_str()
        .context("The render plan has no scene ID.")?;
    ensure!(
        receipt["scene"] == scene
            && receipt["template"] == "composition"
            && receipt["output_sha256"] == hash
            && receipt["input_hash"] == exported["input_hash"]
            && receipt["plan_sha256"] == exported["plan_sha256"]
            && ["width", "height", "fps", "frames"]
                .iter()
                .all(|key| receipt[*key] == plan[*key]),
        "The helper returned picture metadata for a different scene or plan."
    );
    let dimension = |key: &str| -> Result<u32> {
        Ok(plan[key]
            .as_u64()
            .context("Invalid render dimension.")?
            .try_into()?)
    };
    let frames = plan["frames"].as_u64().context("Invalid frame count.")?;
    join::verify_helper_picture(
        &path,
        dimension("width")?,
        dimension("height")?,
        dimension("fps")?,
        frames,
    )?;
    decode(
        ffmpeg,
        &path,
        dimension("width")?,
        dimension("height")?,
        dimension("fps")?,
        frames,
    )?;
    let out = dir.join("render");
    let output = out.join(format!("{scene}.mp4"));
    let record = out.join(rw_core::scenes::receipt_name(scene, true));
    check_file_if_present(&output)?;
    check_file_if_present(&record)?;
    let mut pending = tempfile::NamedTempFile::new_in(&out)?;
    video.rewind()?;
    std::io::copy(&mut video, &mut pending)?;
    pending.as_file().sync_all()?;
    let current = recheck()?;
    ensure!(
        current["scenes"].as_array().is_some_and(|a| a.len() == 1
            && a[0]["id"] == scene
            && a[0]["input_hash"] == exported["input_hash"]
            && a[0]["frames"] == plan["frames"])
            && current["width"] == plan["width"]
            && current["height"] == plan["height"],
        "The film changed while the render helper was working. Render the current scene."
    );
    pending.persist(&output)?;
    project::write(&record, &receipt)?;
    Ok(())
}

pub fn prepare(
    p: &Project,
    helper: &str,
    motion: &Path,
    ffmpeg: &Path,
    args: &[OsString],
    burn: bool,
) -> Result<Value> {
    let mut check = args.to_vec();
    check[0] = "check".into();
    let current = child::stage(motion, check.clone(), "check")?;
    let scenes = current["scenes"]
        .as_array()
        .context("Missing checked scenes.")?;
    if scenes.iter().all(|s| s["up_to_date"] == true) {
        return Ok(json!({"helper":helper,"completed":[],"local_fallback":null}));
    }
    if args
        .windows(2)
        .any(|pair| pair[0] == "--device" && pair[1] == "cpu")
    {
        return Ok(
            json!({"helper":helper,"completed":[],"local_fallback":"The selected CPU renderer will draw these scenes locally."}),
        );
    }
    let bridge = Bridge::open()?;
    let enrollment = bridge.helper(helper)?.enrollment_id();
    let motion_hash = project::file_hash(motion)?;
    let decoder_hash = project::file_hash(ffmpeg)?;
    let spec =
        render_plan::spec(&motion_hash, &decoder_hash).context("Invalid renderer identity.")?;
    let mut finished = Vec::new();
    let mut fallback = None;
    for scene in scenes {
        if scene["up_to_date"] == true {
            continue;
        }
        let id = scene["id"]
            .as_str()
            .context("Missing checked scene identifier.")?;
        let staging = tempfile::tempdir()?;
        let size = format!("{}x{}", current["width"], current["height"]);
        let mut export: Vec<OsString> = vec![
            "export-plan".into(),
            "--project".into(),
            p.dir.as_os_str().into(),
            "--scene".into(),
            id.into(),
            "--size".into(),
            size.into(),
            "--fps".into(),
            "60".into(),
            "--ffmpeg".into(),
            ffmpeg.as_os_str().into(),
            "--output".into(),
            staging.path().as_os_str().into(),
        ];
        if burn {
            export.push("--burn-captions".into());
        }
        if let Some(binding) = args.windows(2).find(|pair| pair[0] == "--reviewed-design") {
            export.extend_from_slice(binding);
        }
        let result = child::stage(motion, export, "export-plan")?;
        let plan_path = staging.path().join("plan.json");
        let (_pin, hash) = project::pin_hashed(&plan_path)?;
        let plan = project::read(&plan_path)?;
        ensure!(
            result["plan_sha256"] == hash
                && plan["scene"]["id"] == id
                && plan["input_hash"] == result["input_hash"]
                && plan["input_hash"] == scene["input_hash"]
                && plan["frames"] == scene["frames"]
                && plan["width"] == current["width"]
                && plan["height"] == current["height"]
                && plan["fps"] == 60
                && plan["motion_sha256"] == motion_hash
                && plan["ffmpeg_sha256"] == decoder_hash,
            "The portable plan differs from the selected picture."
        );
        let files = fs::read_dir(staging.path())?
            .map(|item| -> Result<JobInput> {
                let name = item?
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid helper input name."))?;
                Ok(JobInput {
                    dir: staging.path().to_owned(),
                    name,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let manifest = Bridge::manifest(&files)?;
        ensure!(
            render_plan::inventory(&plan, &manifest),
            "The portable scene inventory is incomplete."
        );
        let digest = request_digest(&spec, &manifest);
        let request = project::digest(&json!(["picture-job-v2", enrollment, digest]))?;
        let receipt = match bridge.run_job(
            helper,
            &request,
            &spec,
            &files,
            512,
            &AtomicBool::new(false),
            &mut |_| {},
        ) {
            Ok(job) => job.receipt,
            Err(e) if e.nothing_ran() => {
                fallback = Some(e.to_string());
                break;
            }
            Err(first) => bridge.reconcile(helper, &request).with_context(|| {
                format!(
                    "Helper request {request} must be reconciled before rendering again: {first}"
                )
            })?,
        };
        ensure!(
            render_plan::complete(&receipt, &request, &digest, &enrollment),
            "Helper request {request} has no complete verified picture and receipt."
        );
        let (folder, _) = bridge.fetch_outputs(helper, &request, &["render-plans", &request])?;
        publish(
            &folder,
            &p.dir,
            &plan,
            &result,
            ffmpeg,
            &receipt.outputs,
            || {
                let mut command = check.clone();
                command.extend([OsString::from("--only"), id.into()]);
                child::stage(motion, command, "check")
            },
        )?;
        finished.push(json!({"scene":id,"request_id":request,"input_hash":result["input_hash"]}));
    }
    Ok(json!({"helper":helper,"completed":finished,"local_fallback":fallback}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn oversized_framehash_lines_are_refused() {
        let header = format!("#{}\n", "x".repeat(512));
        assert!(
            check_frames(header.as_bytes(), 64, 32, 60, 1)
                .unwrap_err()
                .to_string()
                .contains("length")
        );
    }

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn downloaded_scene_is_decoded_and_published_only_for_the_current_plan() -> Result<()> {
        let ffmpeg =
            PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?);
        let scratch = tempfile::tempdir()?;
        let returned = scratch.path().join("returned");
        let project_dir = scratch.path().join("film");
        fs::create_dir(&returned)?;
        fs::create_dir(&project_dir)?;
        let project = Project::open(&project_dir)?;
        let mut directories = project.outputs()?;
        directories.prepare_render()?;
        let mp4 = returned.join("scene.mp4");
        let encoded = child::hidden(&ffmpeg)
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x32:rate=60",
                "-frames:v",
                "7",
                "-an",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-bf",
                "2",
                "-movflags",
                "+faststart",
            ])
            .arg(&mp4)
            .status()?;
        ensure!(encoded.success(), "Could not create helper scene fixture.");

        let input_hash = "e".repeat(64);
        let exported = json!({"plan_sha256":"c".repeat(64),"input_hash":input_hash});
        let plan = json!({"scene":{"id":"opening"},"width":64,"height":32,"fps":60,"frames":7,"input_hash":input_hash});
        let receipt = json!({"scene":"opening","template":"composition","width":64,"height":32,"fps":60,"frames":7,
            "input_hash":input_hash,"plan_sha256":exported["plan_sha256"],"output_sha256":project::file_hash(&mp4)?});
        project::write(&returned.join("receipt.json"), &receipt)?;
        let manifest = ["receipt.json", "scene.mp4"]
            .map(|name| -> Result<OutputFile> {
                let p = returned.join(name);
                Ok(OutputFile {
                    name: name.into(),
                    size: p.metadata()?.len(),
                    sha256: project::file_hash(&p)?,
                })
            })
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        let checked = json!({"width":64,"height":32,"scenes":[{"id":"opening","input_hash":input_hash,"frames":7}]});
        let run = |files: &[OutputFile], current: Value| {
            publish(
                &returned,
                &project.dir,
                &plan,
                &exported,
                &ffmpeg,
                files,
                || Ok(current),
            )
        };
        let video = project.dir.join("render/opening.mp4");
        let note = project.dir.join("render/opening.json");
        fs::write(&video, b"previous scene")?;
        project::write(&note, &json!({"still_reviewed":true}))?;
        let mut changed = checked.clone();
        changed["scenes"][0]["input_hash"] = json!("9".repeat(64));
        assert!(
            run(&manifest, changed)
                .unwrap_err()
                .to_string()
                .contains("film changed")
        );
        for index in 0..2 {
            let mut wrong = manifest.clone();
            wrong[index].sha256 = "0".repeat(64);
            assert!(
                run(&wrong, checked.clone())
                    .unwrap_err()
                    .to_string()
                    .contains("approved job receipt")
            );
        }
        assert_eq!(fs::read(&video)?, b"previous scene");
        assert_eq!(project::read(&note)?, json!({"still_reviewed":true}));
        run(&manifest, checked)?;
        assert_eq!(
            project::file_hash(&video)?,
            receipt["output_sha256"].as_str().unwrap()
        );
        assert_eq!(project::read(&note)?, receipt);
        Ok(())
    }
}
