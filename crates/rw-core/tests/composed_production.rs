use anyhow::{Context, Result, ensure};
use rw_core::project::{self, Project};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn rw(root: &Path, args: &[&str]) -> Result<Value> {
    let result = Command::new(env!("CARGO_BIN_EXE_rw"))
        .env("LOCALAPPDATA", root.join("local-state"))
        .args(args)
        .output()?;
    let stdout = String::from_utf8(result.stdout)?;
    ensure!(
        result.status.success(),
        "rw failed: {stdout} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(serde_json::from_str(
        stdout.lines().last().context("Missing engine result.")?,
    )?)
}

#[test]
#[ignore = "requires the locally built rw-motion and installed ffmpeg"]
fn make_hears_the_live_span_and_advances_through_a_stopped_voice_gate() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let ffmpeg = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("RW_TEST_FFMPEG")?);
    let motion = PathBuf::from(std::env::var_os("RW_TEST_MOTION").context("RW_TEST_MOTION")?);
    fs::create_dir(root.join("assets"))?;
    let wav = root.join("assets/pulse.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..24_000 {
        writer.write_sample(
            ((i as f64 * 440. * std::f64::consts::TAU / 48000.).sin() * 4096.) as i16,
        )?;
    }
    writer.finalize()?;
    let hash = project::file_hash(&wav)?;
    let mut p = Project::open(root)?;
    rw_core::assets::index(&p, Some(&ffmpeg))?;
    fs::write(root.join("brief.md"), "A short signal, then silence.")?;
    let scene = |id: &str, timing: Value, color: &str| json!({"id":id,"timing":timing,"layers":[{"id":"back","kind":"shape","shape":"rect","fill":color}]});
    let script = json!({"version":2,"title":"Signal","scenes":[
        scene("lead",json!({"kind":"silent","duration_ms":200}),"#224466"),
        scene("pulse",json!({"kind":"live_audio","asset":hash,"in_ms":0,"out_ms":400,"duration_ms":400}),"#664422"),
        scene("tail",json!({"kind":"silent","duration_ms":200}),"#224466")]});
    project::write(&root.join("script.json"), &script)?;
    p.complete(
        "script",
        project::project_hash(&root.join("brief.md"))?,
        project::digest(&script)?,
        0.,
        json!({"ok":true}),
    )?;
    drop(p);
    let make = [
        "film",
        "make",
        root.to_str().unwrap(),
        "--ffmpeg",
        ffmpeg.to_str().unwrap(),
        "--motion",
        motion.to_str().unwrap(),
        "--device",
        "cpu",
        "--render-helper",
        "removed-helper",
        "--review-voice",
        "stop",
        "--review-cut",
        "notify",
        "--review-music",
        "notify",
    ];
    let film = rw(root, &make)?;
    assert_eq!(film["status"], "done");
    assert!(film["stages"]["render"]["report"]["helper"]["local_fallback"].as_str().unwrap().contains("CPU"));
    assert_eq!(film["stages"]["voice"]["status"], "not_applicable");
    let preview = rw(
        root,
        &[
            "film",
            "mix-preview",
            root.to_str().unwrap(),
            "--ffmpeg",
            ffmpeg.to_str().unwrap(),
        ],
    )?;
    for file in [
        root.join("out/film.mp4"),
        root.join(preview["path"].as_str().context("Missing preview.")?),
    ] {
        let output = Command::new(&ffmpeg)
            .args(["-loglevel", "error", "-i"])
            .arg(&file)
            .args(["-vn", "-ac", "1", "-ar", "48000", "-f", "f32le", "pipe:1"])
            .output()?;
        ensure!(output.status.success(), "Could not decode soundtrack.");
        let audio: Vec<f32> = output
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let peak = |a: usize, b: usize| audio[a..b].iter().fold(0_f32, |p, s| p.max(s.abs()));
        assert!(
            peak(1000, 5000) < 0.001 && peak(12000, 22000) > 0.02 && peak(31800, 36600) < 0.001,
            "Incorrect live-audio placement in {}",
            file.display()
        );
    }
    let second = rw(root, &make)?;
    assert!(second["stages"]["render"]["report"]["helper"]["local_fallback"].is_null());
    assert_eq!(second["stages"]["join"]["skipped"], true);
    assert_eq!(second["stages"]["render"]["report"]["rendered"], json!([]));
    assert!(!root.join("voice/timeline.json").exists());
    Ok(())
}
