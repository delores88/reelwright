use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn validate(root: &Path, candidate: Option<&Value>, expect_ok: bool) -> Result<Value> {
    let mut c = Command::new(env!("CARGO_BIN_EXE_rw"));
    c.args(["film", "scenes", "validate"]).arg(root);
    if let Some(value) = candidate {
        let candidate = root.join("draft.json");
        fs::write(&candidate, serde_json::to_vec(value)?)?;
        c.arg("--input").arg(candidate);
    }
    let output = c.output()?;
    let json: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        output.status.success() == expect_ok,
        "unexpected exit: {json}"
    );
    assert_eq!(json["ok"], expect_ok);
    if !expect_ok {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(json["code"], "invalid_scene", "{json}");
        assert!(json["errors"][0]["message"].is_string());
    }
    Ok(json)
}

#[test]
fn validates_v1_without_migrating_and_reports_malformed_candidates() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let script = br#"{"title":"Old film","scenes":[{"id":"one","template":"title","params":{"title":"Hello"},"narration":["Hello there."]}]}"#;
    fs::write(root.join("script.json"), script)?;
    assert_eq!(validate(root, None, true)?["version"], 1);
    validate(root, Some(&json!({"version":23})), false)?;
    assert_eq!(fs::read(root.join("script.json"))?, script);
    fs::write(root.join("script.json"), "{\n  broken")?;
    let invalid = validate(root, None, false)?;
    assert!(
        invalid["message"].as_str().unwrap().contains("line 2"),
        "{invalid}"
    );
    assert!(!root.join("state.json").exists());
    Ok(())
}

fn indexed(root: &Path, filename: &str, kind: &str) -> Result<Value> {
    let path = root.join("assets").join(filename);
    fs::write(&path, filename)?;
    Ok(
        json!({"id":rw_core::project::file_hash(&path)?,"kind":kind,"file":format!("assets/{filename}"),
        "duration_ms":6000,"has_audio":kind == "video" || kind == "audio","width":100,"height":100}),
    )
}

#[test]
fn resolves_layers_timing_and_identical_aliases_against_current_bytes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir(root.join("assets"))?;
    let video = indexed(root, "arrival.mp4", "video")?;
    let photo = indexed(root, "photo.jpg", "photo")?;
    let logo = indexed(root, "logo.svg", "logo")?;
    let audio = indexed(root, "ambient.wav", "audio")?;
    let mut alias = video.clone();
    alias["file"] = json!("assets/alternate.mp4");
    fs::copy(
        root.join("assets/arrival.mp4"),
        root.join("assets/alternate.mp4"),
    )?;
    fs::write(
        root.join("asset-index.json"),
        serde_json::to_vec(&json!({"version":1,"assets":[video,alias,photo,logo,audio]}))?,
    )?;
    let clip = json!({"kind":"video","id":"cam","asset":video["id"],"in_ms":100,"out_ms":5100,"speed":2,"audio":{"enabled":true,"gain":0.8}});
    let doc = json!({"version":2,"title":"Arrival","scenes":[
        {"id":"open","timing":{"kind":"live_audio","duration_ms":2000,"layer_id":"cam"},
         "layout":{"kind":"pip","base":"cam","inset":"pic"},
         "layers":[clip,{"id":"pic","kind":"photo","asset":photo["id"],"crop":{"x":0.1,"y":0.1,"width":0.8,"height":0.8}},
                   {"id":"logo","kind":"logo","source":"asset","asset":logo["id"]}]},
        {"id":"explain","timing":{"kind":"narration"},"narration":["Doors open today."],"sentence_ids":["explain-n001"],
         "transition":{"kind":"wipe_left","duration_ms":180,"ease":"ease_out"},
         "layers":[{"id":"headline","kind":"text","text":"Doors open","style":"title","transform":{"y":0.05,"height":0.25},"keyframes":[{"property":"/opacity","keys":[{"at_ms":0,"value":0},{"at_ms":180,"value":1,"ease":"ease_out"}]}]},
                   {"id":"bars","kind":"chart","chart":"bar_chart","transform":{"y":0.34,"height":0.6},"data":{"bars":[{"label":"A","value":7},{"label":"B","value":2}]}}]},
        {"id":"listen","timing":{"kind":"live_audio","duration_ms":800,"asset":audio["id"],"in_ms":0,"out_ms":1000},
         "layers":[{"id":"back","kind":"shape","shape":"rect","fill":"#123456"}]},
        {"id":"end","timing":{"kind":"silent","duration_ms":700},"layers":[{"id":"bye","kind":"text","text":"Thank you","style":"body"}]}
    ]});
    assert_eq!(validate(root, Some(&doc), true)?["scene_count"], 4);
    fs::write(root.join("assets/arrival.mp4"), "different stream")?;
    validate(root, Some(&doc), true)?;
    fs::remove_file(root.join("assets/alternate.mp4"))?;
    let errors = validate(root, Some(&doc), false)?;
    assert!(
        errors["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == "/scenes/0/layers/0/asset"),
        "{errors}"
    );
    Ok(())
}

#[test]
fn rejects_invalid_property_layout_and_animation_at_editable_fields() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let layer = json!({"id":"heading","kind":"text","text":"Grab a seat","style":"title"});
    let doc = json!({"version":2,"title":"Examples","scenes":[{"id":"open","timing":{"kind":"silent","duration_ms":900},"layers":[layer]}]});
    let cases = [
        (
            "/scenes/0/layout",
            json!({"kind":"split","axis":"x","first":"heading","second":"absent","fraction":0.5}),
        ),
        (
            "/scenes/0/transition",
            json!({"kind":"dissolve","duration_ms":250,"ease":"linear"}),
        ),
        ("/scenes/0/layers/0/transform", json!({"width":-1})),
        (
            "/scenes/0/layers/0/keyframes",
            json!([{"property":"/opacity","keys":[{"at_ms":50,"value":1.8}]}]),
        ),
        (
            "/scenes/0/layers/0/keyframes",
            json!([{"property":"/id","keys":[{"at_ms":0,"value":"new-id","ease":"step"}]}]),
        ),
        (
            "/scenes/0/layers/0/runs",
            json!([{"start":1,"end":65,"color":"#FFFFFF"}]),
        ),
    ];
    for (path, value) in cases {
        let (parent, key) = path.rsplit_once('/').unwrap();
        let mut candidate = doc.clone();
        candidate.pointer_mut(parent).unwrap()[key] = value;
        let invalid = validate(tmp.path(), Some(&candidate), false)?;
        assert!(
            invalid["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["path"].as_str().unwrap().starts_with(path)),
            "{path}: {invalid}"
        );
    }
    Ok(())
}
