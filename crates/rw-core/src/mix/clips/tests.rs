use super::*;
use crate::{mix::Prepared, project};
use std::{fs, io::Read, process::Command};

fn tone(path: &Path, hz: f64) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..48000 {
        let x = (8000. * (std::f64::consts::TAU * hz * i as f64 / 48000.).sin()).round() as i16;
        writer.write_sample(x)?;
        writer.write_sample(x)?;
    }
    writer.finalize()?;
    Ok(())
}

fn row(root: &Path, file: &str, kind: &str) -> Result<Value> {
    let path = root.join(file);
    Ok(
        json!({"id":project::project_hash(&path)?,"file":file,"kind":kind,"has_audio":true,"duration_ms":1000,
        "size":path.metadata()?.len(),"width":32,"height":32,"fps":30,"rotation":0}),
    )
}

fn direct(id: &str, hash: &Value, duration: u64) -> Value {
    json!({"id":id,"timing":{"kind":"live_audio","asset":hash,"in_ms":120,"out_ms":800,"duration_ms":duration},
        "layers":[{"id":"back","kind":"shape","shape":"rect","fill":"#000000"}]})
}

fn assets(project: &Project, rows: &[Value], scenes: &[Value]) -> Result<()> {
    project::write(
        &project.dir.join("script.json"),
        &json!({"version":2,"title":"Sound","scenes":scenes}),
    )?;
    project::write(
        &project.dir.join("asset-index.json"),
        &json!({"version":1,"assets":rows}),
    )?;
    Ok(())
}

fn bus(plan: &Prepared, exe: &Path, dir: &Path) -> Result<Vec<[f32; 2]>> {
    let mut pcm = plan.clip_bus(exe, dir)?.context("No clip bus.")?;
    let mut bytes = Vec::new();
    pcm.read_to_end(&mut bytes)?;
    Ok(bytes
        .chunks_exact(8)
        .map(|s| {
            [
                f32::from_le_bytes(s[..4].try_into().unwrap()),
                f32::from_le_bytes(s[4..].try_into().unwrap()),
            ]
        })
        .collect())
}

fn rms(frames: &[[f32; 2]], ch: usize) -> f64 {
    (frames.iter().map(|x| f64::from(x[ch]).powi(2)).sum::<f64>() / frames.len() as f64).sqrt()
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
fn seventeen_generated_stems_use_no_manual_slots_and_global_solo_crosses_batches() -> Result<()> {
    let exe = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?);
    let tmp = tempfile::tempdir()?;
    let mut p = Project::open(tmp.path())?;
    fs::create_dir(p.dir.join("assets"))?;
    fs::create_dir(p.dir.join("music"))?;
    fs::create_dir(p.dir.join("out"))?;
    let path = "assets/tone.wav";
    tone(&p.dir.join(path), 440.)?;
    let wav = row(&p.dir, path, "audio")?;
    let scenes: Vec<_> = (0..17)
        .map(|i| direct(&format!("s{i}"), &wav["id"], 80))
        .collect();
    assets(&p, std::slice::from_ref(&wav), &scenes)?;
    let name = format!("music/{}.wav", wav["id"].as_str().unwrap());
    fs::copy(p.dir.join(path), p.dir.join(&name))?;
    p.state.music_assets.insert("manual".into(),serde_json::from_value(json!({"id":"manual","path":name,"sha256":wav["id"],
        "provider":"own","title":"Tone","artist":"Fixture","license":"Original","credit":"Original tone"}))?);
    let mut tracks = vec![json!({"asset_id":"manual","gain":0.}); 16];
    let settings = |tracks: &Vec<Value>| json!({"mode":"manual","tracks":tracks});
    let prepare =
        |v: Value| -> Result<Prepared> { Prepared::prepare(&p, serde_json::from_value(v)?, true) };
    let all = prepare(settings(&tracks))?;
    assert_eq!(
        all.identity["composition"]["stems"]
            .as_array()
            .unwrap()
            .len(),
        17
    );
    assert_eq!(all.identity["assets"].as_array().unwrap().len(), 16);
    assert_eq!(all.credits, vec!["Original tone"]);
    let out = p.dir.join("out");
    let pcm = bus(&all, &exe, &out)?;
    assert_eq!(pcm.len(), 17 * 3840);
    for chunk in pcm.chunks_exact(3840) {
        assert!(rms(chunk, 0) > 0.14);
    }
    tracks.push(json!({"kind":"clip","clip_id":"s16/@span","solo":true,"pan":1.,"gain":0.5}));
    let last = prepare(settings(&tracks))?;
    let final_pcm = bus(&last, &exe, &out)?;
    assert_eq!(rms(&final_pcm[..16 * 3840], 0), 0.);
    assert_eq!(rms(&final_pcm, 0), 0.);
    assert!((0.07..0.10).contains(&rms(&final_pcm[16 * 3840..], 1)));
    tracks.push(json!({"asset_id":"manual"}));
    assert!(prepare(settings(&tracks)).is_err());
    Ok(())
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
fn animated_clip_changes_source_and_tempo_without_pitch_shift_or_duplicate_live_track() -> Result<()>
{
    let exe = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?);
    let tmp = tempfile::tempdir()?;
    let p = Project::open(tmp.path())?;
    fs::create_dir(p.dir.join("assets"))?;
    let mut rows = Vec::new();
    for (i, hz) in [440., 880.].into_iter().enumerate() {
        let wav = p.dir.join(format!("test-{i}.wav"));
        tone(&wav, hz)?;
        let path = format!("assets/clip-{i}.mkv");
        let ff = Command::new(&exe)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=32x32:r=30:d=1",
                "-i",
            ])
            .arg(wav)
            .args(["-c:v", "ffv1", "-c:a", "pcm_s16le", "-shortest"])
            .arg(p.dir.join(&path))
            .output()?;
        ensure!(
            ff.status.success(),
            "Fixture encode: {}",
            String::from_utf8_lossy(&ff.stderr)
        );
        rows.push(row(&p.dir, &path, "video")?);
    }
    let scene = json!({"id":"camera","timing":{"kind":"live_audio","layer_id":"source","duration_ms":400},
        "layers":[{"id":"source","kind":"video","asset":rows[0]["id"],"in_ms":0,"out_ms":950,"audio":{"enabled":true},
        "keyframes":[{"property":"/asset","keys":[{"at_ms":0,"value":rows[0]["id"]},{"at_ms":200,"value":rows[1]["id"],"ease":"step"}]},
        {"property":"/in_ms","keys":[{"at_ms":0,"value":0},{"at_ms":200,"value":300,"ease":"step"}]},
        {"property":"/speed","keys":[{"at_ms":0,"value":1.6},{"at_ms":400,"value":2.,"ease":"linear"}]},
        {"property":"/audio/gain","keys":[{"at_ms":0,"value":0.5},{"at_ms":200,"value":1.,"ease":"step"}]}]}]});
    assets(&p, &rows, &[scene])?;
    let plan = Prepared::current(&p)?;
    assert_eq!(
        plan.identity["composition"]["stems"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let pcm = bus(&plan, &exe, &p.dir)?;
    let tone_a = &pcm[2400..7200];
    let tone_b = &pcm[12000..16800];
    let crossings = |frames: &[[f32; 2]]| {
        frames
            .windows(2)
            .filter(|p| p[0][0] < 0. && p[1][0] >= 0.)
            .count()
    };
    assert!(
        (42..=46).contains(&crossings(tone_a)),
        "{} cycles at first pitch",
        crossings(tone_a)
    );
    assert!(
        (85..=91).contains(&crossings(tone_b)),
        "{} cycles at second pitch",
        crossings(tone_b)
    );
    assert!(rms(tone_b, 0) > 1.8 * rms(tone_a, 0));
    Ok(())
}
