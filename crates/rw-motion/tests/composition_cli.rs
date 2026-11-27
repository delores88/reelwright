//! Native v2 picture acceptance, using the actual indexer, decoder, CPU compositor and encoder.
use anyhow::{Context, Result, ensure};
use rw_core::{
    assets,
    project::{self, Project},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn write_json(path: impl AsRef<Path>, value: &Value) -> Result<()> {
    fs::write(path, serde_json::to_vec(value)?)?;
    Ok(())
}

fn make_media(ffmpeg: &Path, dest: &Path, lavfi: &str, extra: &[&str]) -> Result<()> {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", lavfi])
        .args(extra)
        .arg(dest)
        .output()?;
    ensure!(
        output.status.success(),
        "Could not create {}: {}",
        dest.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn fixture(project_path: &Path, ffmpeg: &Path) -> Result<Value> {
    let dir = project_path.join("assets");
    fs::create_dir(&dir)?;
    make_media(
        ffmpeg,
        &dir.join("red.png"),
        "color=c=red:s=48x32:r=10",
        &["-frames:v", "1"],
    )?;
    make_media(
        ffmpeg,
        &dir.join("blue.mp4"),
        "color=c=blue:s=64x48:r=10:d=1",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p"],
    )?;
    fs::write(
        dir.join("mark.svg"),
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 8 8'><circle cx='4' cy='4' r='4' fill='yellow'/></svg>",
    )?;
    let catalog = {
        let project = Project::open(project_path)?;
        assets::index(&project, Some(ffmpeg))?
    };
    let id = |kind: &str| -> Result<&str> {
        let record = catalog["index"]["assets"]
            .as_array()
            .context("Missing asset index.")?
            .iter()
            .find(|r| r["kind"] == kind)
            .context("Missing expected admitted asset.")?;
        ensure!(
            record["warnings"].as_array().is_some_and(Vec::is_empty),
            "Index warning: {record}"
        );
        record["id"].as_str().context("Missing content hash.")
    };
    let script = json!({"version":2,"title":"Primary colors","scenes":[
        {"id":"source","timing":{"kind":"silent","duration_ms":600},"layers":[
            {"id":"paper","kind":"photo","asset":id("photo")?},
            {"id":"camera","kind":"video","asset":id("video")?,"in_ms":100,"out_ms":450,
             "transform":{"width":0.5,"height":0.62},"audio":{"enabled":false}},
            {"id":"moving","kind":"shape","shape":"rect","fill":"#00ff00",
             "transform":{"x":0.06,"y":0.44,"width":0.20,"height":0.15},
             "keyframes":[{"property":"/transform/x","keys":[{"at_ms":0,"value":0.06},{"at_ms":400,"value":0.54}]}]},
            {"id":"logo","kind":"logo","source":"asset","asset":id("logo")?,
             "transform":{"x":0.75,"y":0.06,"width":0.20,"height":0.20}},
            {"id":"type","kind":"text","text":"GO NOW","style":"title","color":"#ffffff",
             "transform":{"x":0.05,"y":0.65,"width":0.40,"height":0.30},
             "text_animation":[{"unit":"word","direction":"in","stagger_ms":50,"duration_ms":120,
             "from":{"opacity":0},"to":{"opacity":1},"ease":"linear"}]},
            {"id":"bars","kind":"chart","chart":"bar_chart","data":{"bars":[{"label":"A","value":7},{"label":"B","value":2}]},
             "transform":{"x":0.53,"y":0.63,"width":0.44,"height":0.35}}
        ]},
        {"id":"arrival","timing":{"kind":"silent","duration_ms":600},
         "transition":{"kind":"dissolve","duration_ms":300,"ease":"linear"},
         "layers":[{"id":"white","kind":"shape","shape":"rect","fill":"#ffffff"}]}
    ]});
    fs::create_dir(project_path.join("design"))?;
    let mut style: Value = serde_json::from_str(include_str!("../looks/explainer.json"))?;
    style["grade"]["saturation"] = json!(0.94);
    write_json(project_path.join("design/style.json"), &style)?;
    write_json(project_path.join("script.json"), &script)?;
    Ok(script)
}

fn motion(
    project_path: &Path,
    ffmpeg: &Path,
    action: &str,
    size: (usize, usize),
    only: Option<&str>,
    ok: bool,
) -> Result<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rw-motion"));
    cmd.args([action, "--project"])
        .arg(project_path)
        .args([
            "--size",
            &format!("{}x{}", size.0, size.1),
            "--fps",
            "10",
            "--device",
            "cpu",
            "--ffmpeg",
        ])
        .arg(ffmpeg);
    if let Some(id) = only {
        cmd.args(["--only", id]);
    }
    let output = cmd.output()?;
    let stdout = String::from_utf8(output.stdout)?;
    let result: Value = serde_json::from_str(
        stdout
            .lines()
            .last()
            .context("Missing compositor report.")?,
    )?;
    ensure!(
        output.status.success() == ok && result["ok"] == ok,
        "{action} failed its status check: {result} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(result)
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG"]
fn foreground_shapes_and_contained_logos_use_their_painted_space() -> Result<()> {
    let ffmpeg = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("RW_TEST_FFMPEG")?);
    let root = tempfile::tempdir()?;
    let assets_dir = root.path().join("assets");
    fs::create_dir(&assets_dir)?;
    fs::write(assets_dir.join("wide.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 30"><rect width="300" height="30"/></svg>"#)?;
    let index = assets::index(&Project::open(root.path())?, Some(&ffmpeg))?;
    let logo = json!({"kind":"logo","id":"mark","source":"asset","asset":index["index"]["assets"][0]["id"],
        "transform":{"x":0.2,"y":0.1,"width":0.6,"height":0.8}});
    let title = json!({"kind":"text","id":"title","style":"title","text":"Watch",
        "transform":{"x":0.25,"y":0.18,"width":0.5,"height":0.2}});
    let plate = json!({"kind":"shape","id":"backplate","shape":"rect","fill":"#112233"});
    let mut film = json!({"version":2,"title":"Letterbox","scenes":[{"id":"card",
        "timing":{"kind":"silent","duration_ms":200},"layers":[plate,logo,title]}]});
    let script = root.path().join("script.json");
    write_json(&script, &film)?;
    motion(root.path(), &ffmpeg, "film", (320,180), None, true)?;
    film["scenes"][0]["layers"].as_array_mut().unwrap().rotate_left(1);
    write_json(&script, &film)?;
    let rejection = motion(root.path(), &ffmpeg, "check", (320,180), None, false)?;
    let reason = rejection["message"].as_str().context("Missing layout refusal")?;
    assert!(reason.contains("backplate") && reason.contains("title"), "{reason}");
    Ok(())
}

struct Frames {
    pixels: Vec<u8>,
    w: usize,
    h: usize,
}

#[test]
fn reviewed_design_rejects_same_timing_text_or_palette_edits() -> Result<()> {
    let film = tempfile::tempdir()?;
    let project = film.path();
    let script_path = project.join("script.json");
    let script = json!({"version":2,"title":"One scene","scenes":[{"id":"hold","timing":{"kind":"silent","duration_ms":600},
        "layers":[{"id":"type","kind":"text","text":"Approved copy","style":"title"}]}]});
    write_json(&script_path, &script)?;
    let mut style: Value = serde_json::from_str(include_str!("../looks/explainer.json"))?;
    fs::create_dir(project.join("design"))?;
    let style_path = project.join("design/style.json");
    write_json(&style_path, &style)?;
    let run = |expected: Option<&str>| -> Result<Value> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rw-motion"));
        cmd.args(["check", "--size", "320x180", "--project"])
            .arg(project);
        if let Some(expected) = expected {
            cmd.args(["--reviewed-design", expected]);
        }
        let result = cmd.output()?;
        Ok(serde_json::from_slice(&result.stdout)?)
    };
    let baseline = run(None)?;
    let reviewed = baseline["design_sha256"]
        .as_str()
        .context("Missing reviewed design.")?;
    assert_eq!(run(Some(reviewed))?["ok"], true);
    let mut changed = script.clone();
    changed["scenes"][0]["layers"][0]["text"] = json!("Different copy");
    write_json(&script_path, &changed)?;
    assert_eq!(run(Some(reviewed))?["code"], "picture_changed");
    write_json(&script_path, &script)?;
    style["palette"]["ink"] = json!("#FF4455");
    write_json(&style_path, &style)?;
    assert_eq!(run(Some(reviewed))?["code"], "picture_changed");
    Ok(())
}

fn plan_command(action: &str, ffmpeg: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rw-motion"));
    command
        .arg(action)
        .args(["--device", "cpu", "--ffmpeg"])
        .arg(ffmpeg);
    command
}

fn plan_result(cmd: &mut Command, ok: bool) -> Result<Value> {
    let output = cmd.output()?;
    let data: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        output.status.success() == ok && data["ok"] == ok,
        "{data} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(data)
}

#[test]
#[ignore = "requires the installed FFmpeg executable"]
fn portable_scene_matches_local_frames_and_transition_without_project_files() -> Result<()> {
    let ffmpeg = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("RW_TEST_FFMPEG")?);
    let film = tempfile::tempdir()?;
    fixture(film.path(), &ffmpeg)?;
    let size = (320, 180);
    motion(film.path(), &ffmpeg, "film", size, None, true)?;
    let local = film.path().join("render");
    let package = tempfile::tempdir()?;
    let helper = tempfile::tempdir()?;
    for id in ["source", "arrival"] {
        let src = package.path().join(id);
        let out = helper.path().join(id);
        let export = plan_result(
            plan_command("export-plan", &ffmpeg)
                .arg("--project")
                .arg(film.path())
                .args([
                    "--scene", id, "--fps", "10", "--size", "320x180", "--output",
                ])
                .arg(&src),
            true,
        )?;
        let path = src.join("plan.json");
        let plan: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(export["plan_sha256"], project::file_hash(&path)?);
        assert_eq!(plan["scene"]["id"], id);
        assert_eq!(plan["incoming"].is_string(), id == "arrival");
        let files = plan["inputs"].as_array().unwrap();
        assert_eq!(fs::read_dir(&src)?.count(), files.len() + 1);
        for item in files {
            let name = item["name"].as_str().unwrap();
            assert_eq!(
                name.split_once('.').unwrap().0,
                item["sha256"].as_str().unwrap()
            );
        }
        plan_result(
            plan_command("render-plan", &ffmpeg)
                .arg("--input")
                .arg(&path)
                .arg("--output")
                .arg(&out),
            true,
        )?;
        let receipt: Value = serde_json::from_slice(&fs::read(out.join("receipt.json"))?)?;
        let native: Value = serde_json::from_slice(&fs::read(local.join(format!("{id}.json")))?)?;
        assert_eq!(receipt["input_hash"], native["input_hash"]);
        assert_eq!(receipt["plan_sha256"], export["plan_sha256"]);
        assert_eq!(
            receipt["output_sha256"],
            project::file_hash(&out.join("scene.mp4"))?
        );
        assert_eq!(fs::read_dir(&out)?.count(), 2);
        let exported = Frames::decode(&ffmpeg, &out.join("scene.mp4"), size)?;
        let original = Frames::decode(&ffmpeg, &local.join(format!("{id}.mp4")), size)?;
        ensure!(
            exported.pixels == original.pixels,
            "Remote and local decoded frames differ in {id}."
        );
        fs::write(src.join("unexpected.txt"), b"unexpected")?;
        let refused = plan_result(
            plan_command("render-plan", &ffmpeg)
                .arg("--input")
                .arg(&path)
                .arg("--output")
                .arg(helper.path().join("refused")),
            false,
        )?;
        assert!(refused["message"].as_str().unwrap().contains("unexpected"));
    }
    Ok(())
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG"]
fn portable_chart_only_transfers_label_fonts_and_matches_local_frames() -> Result<()> {
    let ffmpeg = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("RW_TEST_FFMPEG")?);
    let film = tempfile::tempdir()?;
    let root = film.path();
    let assets_dir = root.join("assets");
    fs::create_dir(&assets_dir)?;
    let drop_font = |name: &str, bytes: &[u8]| -> Result<String> {
        let path = assets_dir.join(name);
        fs::write(&path, bytes)?;
        project::file_hash(&path)
    };
    let title = drop_font(
        "heading.otf",
        include_bytes!("../assets/fonts/SourceSerif4-Regular.otf"),
    )?;
    let body = drop_font(
        "labels.ttf",
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    )?;
    let other = drop_font(
        "credits.ttf",
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    )?;
    assets::index(&Project::open(root)?, None)?;
    let mut style: Value = serde_json::from_str(include_str!("../looks/explainer.json"))?;
    style["type"]["title"]["font"] = json!({"asset":title});
    style["type"]["body"]["font"] = json!({"asset":body});
    style["type"]["credits"] = json!({"size":0.04,"font":{"asset":other},"color":"$ink"});
    fs::create_dir(root.join("design"))?;
    write_json(root.join("design/style.json"), &style)?;
    let chart = json!({"id":"bars","kind":"chart","chart":"bar_chart",
        "data":{"title":"Riders","bars":[{"label":"Train","value":8},{"label":"Bus","value":5}]}});
    write_json(
        root.join("script.json"),
        &json!({"version":2,"title":"Ridership","scenes":[
        {"id":"counts","timing":{"kind":"silent","duration_ms":600},"layers":[chart]}]}),
    )?;
    let size = (320, 180);
    motion(root, &ffmpeg, "film", size, None, true)?;
    let local = Frames::decode(&ffmpeg, &root.join("render/counts.mp4"), size)?;
    let ink = |pixel: &[u8]| pixel.iter().all(|&channel| channel > 180);
    assert!(
        local.count(5, [0., 0.09, 1., 0.20], ink) > 5,
        "missing chart title"
    );
    assert!(
        local.count(5, [0., 0.80, 1., 0.87], ink) > 5,
        "missing series labels"
    );

    let package = tempfile::tempdir()?;
    let export = plan_result(
        plan_command("export-plan", &ffmpeg)
            .arg("--project")
            .arg(root)
            .args([
                "--scene", "counts", "--fps", "10", "--size", "320x180", "--output",
            ])
            .arg(package.path()),
        true,
    )?;
    let inputs = export["inputs"]
        .as_array()
        .context("Missing transfer inventory.")?;
    let transferred: BTreeSet<_> = inputs
        .iter()
        .map(|v| v["asset"].as_str().context("Missing transferred asset ID."))
        .collect::<Result<_>>()?;
    assert_eq!(transferred, BTreeSet::from([title.as_str(), body.as_str()]));
    assert!(!package.path().join(format!("{other}.ttf")).exists());
    film.close()?;

    let helper = tempfile::tempdir()?;
    plan_result(
        plan_command("render-plan", &ffmpeg)
            .arg("--input")
            .arg(package.path().join("plan.json"))
            .arg("--output")
            .arg(helper.path()),
        true,
    )?;
    let portable = Frames::decode(&ffmpeg, &helper.path().join("scene.mp4"), size)?;
    ensure!(
        portable.pixels == local.pixels,
        "Chart labels differ across local and helper frames."
    );
    Ok(())
}

#[test]
#[ignore = "requires the installed FFmpeg executable"]
fn schedule_and_grain_survive_partial_renders_and_scene_reordering() -> Result<()> {
    let ffmpeg =
        std::path::PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").context("RW_TEST_FFMPEG")?);
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let cut = |id: &str, ms: u64| {
        json!({"id":id,"timing":{"kind":"silent","duration_ms":ms},
        "layers":[{"id":"field","kind":"shape","shape":"rect","fill":"#727272","effects":[{"kind":"grain","amount":0.4}]}]})
    };
    let one = cut("Timeline-V2", 200);
    let two = cut("next", 300);
    let write = |rows: Value| {
        write_json(
            root.join("script.json"),
            &json!({"version":2,"title":"Clock","scenes":rows}),
        )
    };
    write(json!([one, two]))?;
    let size = (320, 180);
    motion(root, &ffmpeg, "film", size, None, true)?;
    let schedule = root.join("render/timeline-v2.json");
    let saved = fs::read(&schedule)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&saved)?["duration_samples"],
        24000
    );
    let movie = root.join("render/Timeline-V2.mp4");
    let receipt = root.join("render/Timeline-V2.scene.json");
    let first = project::file_hash(&movie)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&receipt)?)?["output_sha256"],
        first
    );
    write(json!([cut("next", 500), one]))?;
    motion(root, &ffmpeg, "film", size, Some("missing"), false)?;
    motion(root, &ffmpeg, "film", size, Some("next"), true)?;
    assert_eq!(fs::read(&schedule)?, saved);
    fs::remove_file(&receipt)?;
    motion(root, &ffmpeg, "film", size, None, true)?;
    assert_eq!(project::file_hash(&movie)?, first);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(schedule)?)?["duration_samples"],
        33600
    );
    Ok(())
}

impl Frames {
    fn decode(ffmpeg: &Path, path: &Path, size: (usize, usize)) -> Result<Self> {
        let result = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        ensure!(result.status.success(), "Unreadable rendered scene.");
        ensure!(
            result.stdout.len() == 6 * size.0 * size.1 * 3,
            "Unexpected decoded frame dimensions or count in {}.",
            path.display()
        );
        Ok(Self {
            pixels: result.stdout,
            w: size.0,
            h: size.1,
        })
    }

    fn pixel(&self, n: usize, x: f64, y: f64) -> [u8; 3] {
        let offset = ((n * self.h + (y * self.h as f64) as usize) * self.w
            + (x * self.w as f64) as usize)
            * 3;
        self.pixels[offset..offset + 3].try_into().unwrap()
    }

    fn count(&self, n: usize, rect: [f64; 4], predicate: impl Fn(&[u8]) -> bool) -> usize {
        let [x, y, r, b] = rect;
        let (left, right) = ((x * self.w as f64) as usize, (r * self.w as f64) as usize);
        let begin = n * self.w * self.h * 3;
        ((y * self.h as f64) as usize..(b * self.h as f64) as usize)
            .map(|row| {
                let line = begin + row * self.w * 3;
                self.pixels[line + left * 3..line + right * 3]
                    .chunks_exact(3)
                    .filter(|p| predicate(p))
                    .count()
            })
            .sum()
    }
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG"]
fn checks_and_renders_six_layers_transitions_and_receipts_in_four_shapes() -> Result<()> {
    let ffmpeg = PathBuf::from(
        std::env::var_os("RW_TEST_FFMPEG")
            .context("Set RW_TEST_FFMPEG to the installed decoder.")?,
    );
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut script = fixture(root, &ffmpeg)?;
    let render = root.join("render");
    let source = render.join("source.mp4");
    let arrival = render.join("arrival.mp4");
    for (aspect, size) in [
        ("16:9", (320, 180)),
        ("9:16", (180, 320)),
        ("1:1", (320, 320)),
        ("4:5", (256, 320)),
    ] {
        write_json(root.join("film.json"), &json!({"aspect_ratio":aspect}))?;
        let check = motion(root, &ffmpeg, "check", size, None, true)?;
        assert_eq!(check["aspect_ratio"], aspect);
        for (index, id) in ["source", "arrival"].into_iter().enumerate() {
            assert_eq!(check["scenes"][index]["id"], id);
            assert_eq!(check["scenes"][index]["frames"], 6);
            assert_eq!(check["scenes"][index]["up_to_date"], false);
        }
        let report = motion(root, &ffmpeg, "film", size, None, true)?;
        assert_eq!(report["rendered"], json!(["source", "arrival"]));
        let first = Frames::decode(&ffmpeg, &source, size)?;
        let next = Frames::decode(&ffmpeg, &arrival, size)?;
        let red = first.pixel(0, 0.95, 0.4);
        let blue = first.pixel(0, 0.25, 0.35);
        let logo = first.pixel(0, 0.85, 0.16);
        let green = first.pixel(0, 0.16, 0.51);
        ensure!(
            red[0] > 170 && red[2] < 90 && blue[2] > 170 && blue[0] < 90,
            "{aspect} photo/video {red:?}, {blue:?}"
        );
        ensure!(
            logo[0] > 180 && logo[1] > 180 && logo[2] < 90,
            "{aspect} SVG logo {logo:?}"
        );
        ensure!(
            green[1] > 180
                && green[0] < 90
                && first.pixel(5, 0.16, 0.51)[2] > 170
                && first.pixel(5, 0.64, 0.51)[1] > 180,
            "{aspect} shape did not traverse video and photo."
        );
        let white = |p: &[u8]| p.iter().all(|n| *n > 175);
        let title_pixels = [0, 1, 5].map(|n| first.count(n, [0.02, 0.65, 0.45, 0.95], white));
        ensure!(
            title_pixels[0] == 0 && title_pixels[1] > 0 && title_pixels[2] > title_pixels[1],
            "{aspect} title pixel counts at 0, 100 and 500 ms: {title_pixels:?}."
        );
        ensure!(
            first.count(5, [0.53, 0.63, 0.97, 0.98], |p| p[1] > 80 || p[2] > 80) > 10,
            "{aspect} chart is missing."
        );
        let last_source = first.pixel(5, 0.95, 0.40);
        let start = next.pixel(0, 0.95, 0.40);
        let mid = next.pixel(1, 0.95, 0.40);
        ensure!(
            last_source
                .iter()
                .zip(start)
                .all(|(l, r)| l.abs_diff(r) < 15)
                && mid[1] > start[1] + 25
                && mid[1] < 200
                && white(&next.pixel(5, 0.95, 0.40)),
            "{aspect} dissolve samples {start:?}, {mid:?}."
        );
    }
    let size = (256, 320);
    let timing: Value = serde_json::from_slice(&fs::read(render.join("timeline-v2.json"))?)?;
    assert_eq!(timing["duration_samples"], 57600);
    assert_eq!(timing["scenes"][1]["start_sample"], 28800);
    assert_eq!(
        motion(root, &ffmpeg, "film", size, None, true)?["skipped"],
        json!(["source", "arrival"])
    );
    let source_hash = project::file_hash(&source)?;
    let original_arrival = project::file_hash(&arrival)?;
    script["scenes"][0]["layers"][2]["fill"] = json!("#00ffff");
    write_json(root.join("script.json"), &script)?;
    let stale = motion(root, &ffmpeg, "check", size, Some("arrival"), true)?;
    assert_eq!(stale["scenes"][0]["up_to_date"], false);
    assert_eq!(
        motion(root, &ffmpeg, "film", size, Some("arrival"), true)?["rendered"],
        json!(["arrival"])
    );
    assert_eq!(project::file_hash(&source)?, source_hash);
    let new_arrival = project::file_hash(&arrival)?;
    assert_ne!(new_arrival, original_arrival);
    let cyan = Frames::decode(&ffmpeg, &arrival, size)?.pixel(0, 0.64, 0.51);
    ensure!(
        cyan[0] < 90 && cyan[1] > 175 && cyan[2] > 175,
        "Single-scene render used stale outgoing picture {cyan:?}."
    );
    fs::write(root.join("assets/red.png"), b"changed since indexing")?;
    motion(root, &ffmpeg, "film", size, None, false)?;
    assert_eq!(project::file_hash(&arrival)?, new_arrival);
    let receipt: Value = serde_json::from_slice(&fs::read(render.join("arrival.json"))?)?;
    assert_eq!(receipt["output_sha256"], new_arrival);
    Ok(())
}
