use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn rw() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rw"))
}

fn run(cmd: &mut Command, ok: bool) -> Result<Value> {
    let output = cmd.output()?;
    let result: Value = serde_json::from_slice(&output.stdout)
        .with_context(|| String::from_utf8_lossy(&output.stderr).into_owned())?;
    ensure!(
        output.status.success() == ok && result["ok"] == ok,
        "{cmd:?}: {result}"
    );
    Ok(result)
}

fn preset(root: &Path, name: &str, params: &Value, scene: Option<&str>, ok: bool) -> Result<Value> {
    let mut cmd = rw();
    cmd.args(["film", "scenes", "preset"])
        .arg(root)
        .arg(name)
        .arg("--params")
        .arg(params.to_string());
    if let Some(id) = scene {
        cmd.args(["--scene-id", id]);
    }
    run(&mut cmd, ok)
}

fn validate(root: &Path, script: &Value) -> Result<()> {
    let input = root.join("candidate.json");
    fs::write(&input, serde_json::to_vec_pretty(script)?)?;
    run(
        rw().args(["film", "scenes", "validate"])
            .arg(root)
            .arg("--input")
            .arg(input),
        true,
    )?;
    Ok(())
}

#[test]
fn all_templates_expand_as_editable_layers_and_respect_shape_and_short_scene() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for (name, example) in [
        (
            "title",
            include_str!("../../rw-motion/templates/title.schema.json"),
        ),
        (
            "statement",
            include_str!("../../rw-motion/templates/statement.schema.json"),
        ),
        (
            "bar_chart",
            include_str!("../../rw-motion/templates/bar_chart.schema.json"),
        ),
        (
            "units_stack",
            include_str!("../../rw-motion/templates/units_stack.schema.json"),
        ),
    ] {
        let schema: Value = serde_json::from_str(example)?;
        let params = &schema["examples"][0];
        let layers = preset(dir, name, params, None, true)?["layers"].clone();
        assert_eq!(layers[0]["kind"], "shape");
        match name {
            "title" | "statement" => assert!(
                layers
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|l| l["runs"].is_array())
            ),
            _ => assert_eq!(layers[1]["data"], *params),
        }
        validate(
            dir,
            &json!({"version":2,"title":"Expanded","scenes":[{"id":"short","timing":{"kind":"silent","duration_ms":1000},"layers":layers}]}),
        )?;
    }
    let invalid = preset(
        dir,
        "statement",
        &json!({"text":"Launch today","highlight":"later"}),
        None,
        false,
    )?;
    assert!(invalid["message"].as_str().unwrap().contains("highlight"));
    let saved = json!({"version":2,"title":"Short","scenes":[{"id":"short","timing":{"kind":"silent","duration_ms":100},
        "layers":[{"id":"back","kind":"shape","shape":"rect","fill":"#000000"}]}]});
    fs::write(dir.join("script.json"), serde_json::to_vec(&saved)?)?;
    for aspect in ["16:9", "9:16", "1:1", "4:5"] {
        run(
            rw().args(["film", "format"])
                .arg(dir)
                .args(["--aspect-ratio", aspect]),
            true,
        )?;
        let p = preset(
            dir,
            "title",
            &json!({"title":"Short","subtitle":"Close"}),
            Some("short"),
            true,
        )?;
        let title = &p["layers"][1];
        assert_eq!(
            title["transform"]["height"],
            if matches!(aspect, "9:16" | "4:5") {
                0.30
            } else {
                0.25
            }
        );
        let mut candidate = saved.clone();
        candidate["scenes"][0]["layers"] = p["layers"].clone();
        validate(dir, &candidate)?;
    }
    assert_eq!(
        fs::read(dir.join("script.json"))?,
        serde_json::to_vec(&saved)?
    );
    Ok(())
}

#[test]
fn upgrade_preserves_legacy_identifiers_beats_and_reversible_history() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let old = json!({"title":"Launch","scenes":[
        {"id":"intro","template":"title","params":{"title":"A bright day","accent":"bright","eyebrow":"Morning","subtitle":"Wake up"},
        "narration":["A bright day.","Start here."],"sentence_ids":["First-Line","legacy line/2"],
        "element_ids":{"title":"back","accent":"Highlight 1","eyebrow":"CON","subtitle":"subtitle-id","retired":"former-id"}},
        {"id":"bars","template":"bar_chart","params":{"bars":[{"label":"A","value":1},{"label":"B","value":2}],"unit":"m"},
        "narration":["Compare both."]}
    ]});
    fs::write(dir.join("script.json"), serde_json::to_vec(&old)?)?;
    fs::create_dir(dir.join("voice"))?;
    fs::write(
        dir.join("voice/timeline.json"),
        serde_json::to_vec(&json!({"scenes":[{"id":"intro","start":0,"end":0.44,
        "sentences":[{"start":0.02,"end":0.1},{"start":0.25,"end":0.43}]}]}))?,
    )?;
    let first = run(rw().args(["film", "style", "get"]).arg(dir), true)?;
    let mut cmd = rw();
    cmd.args(["film", "scenes", "upgrade"])
        .arg(dir)
        .arg("--reviewed-revision");
    run(cmd.arg("stale"), false)?;
    assert_eq!(
        fs::read(dir.join("script.json"))?,
        serde_json::to_vec(&old)?
    );
    let upgraded = run(
        rw().args(["film", "scenes", "upgrade"])
            .arg(dir)
            .arg("--reviewed-revision")
            .arg(first["revision"].as_str().unwrap()),
        true,
    )?;
    let read =
        || -> Result<Value> { Ok(serde_json::from_slice(&fs::read(dir.join("script.json"))?)?) };
    let script = read()?;
    validate(dir, &script)?;
    let ids = &upgraded["entry"]["legacy_ids"];
    assert_eq!(script["scenes"][0]["sentence_ids"][0], "First-Line");
    assert_eq!(
        ids["intro"]["sentences"]["legacy line/2"],
        script["scenes"][0]["sentence_ids"][1]
    );
    assert_eq!(ids["intro"]["elements"]["back"]["layer_id"], "back");
    assert_eq!(
        ids["intro"]["elements"]["Highlight 1"]["property"],
        "/runs/0"
    );
    assert_eq!(
        ids["intro"]["elements"]["former-id"]["parameter"],
        "retired"
    );
    assert!(
        ids["intro"]["elements"]["CON"]["layer_id"]
            .as_str()
            .unwrap()
            .starts_with("part-")
    );
    assert_eq!(
        ids["bars"]["elements"]["bars-unit"]["property"],
        "/data/unit"
    );
    let subtitle = script["scenes"][0]["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "subtitle-id")
        .unwrap();
    assert_eq!(subtitle["keyframes"][0]["keys"][0]["at_ms"], 250);
    let edit = |command: &str| {
        run(
            rw().args(["edit", command, "--project"])
                .arg(dir)
                .args(["--args", "{}"]),
            true,
        )
    };
    edit("undo")?;
    assert_eq!(read()?, old);
    edit("redo")?;
    assert_eq!(read()?, script);
    Ok(())
}
