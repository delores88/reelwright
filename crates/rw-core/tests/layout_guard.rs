use anyhow::Result;
use rw_core::{draft, project};
use serde_json::{Value, json};

fn proposal(layers: Vec<Value>) -> Value {
    json!({"aspect_ratio":"16:9","style":null,"brand":null,
        "script":{"version":2,"title":"Layout test","scenes":[{"id":"opening",
        "timing":{"kind":"silent","duration_ms":450},"layers":layers}]}})
}

fn text(id: &str, words: &str) -> Value {
    json!({"kind":"text","id":id,"style":"title","text":words})
}

#[test]
fn a_backplate_can_sit_behind_a_title_but_cannot_hide_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    drop(project::Project::open(root.path())?);
    let title = text("headline", "Watch");
    let mut plate = json!({"kind":"shape","id":"plate","shape":"rect","fill":"#223344"});
    draft::validate(root.path(), &proposal(vec![plate.clone(), title.clone()]))?;
    for shape in ["rect", "ellipse", "path"] {
        plate["shape"] = json!(shape);
        if shape == "path" { plate["points"] = json!([[0,0],[1,0],[1,1],[0,1]]); }
        let invalid = draft::validate(root.path(), &proposal(vec![title.clone(), plate.clone()]))
            .expect_err("An opaque foreground shape completely covers the title");
        let errors = invalid.downcast_ref::<draft::Invalid>().unwrap().reply()["errors"].to_string();
        assert!(errors.contains("plate") && errors.contains("headline"), "{errors}");
    }
    plate["fill"] = json!("#22334400");
    draft::validate(root.path(), &proposal(vec![title.clone(), plate.clone()]))?;
    plate["fill"] = json!("#223344");
    plate["mask"] = json!({"kind":"ellipse","x":0.15,"y":0.15,"width":0.7,"height":0.7,"invert":true});
    draft::validate(root.path(), &proposal(vec![title, plate]))?;
    Ok(())
}

#[test]
fn a_title_can_use_the_empty_band_of_a_contained_logo() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = project::Project::open(root.path())?;
    let assets = root.path().join("assets");
    std::fs::create_dir_all(&assets)?;
    std::fs::write(assets.join("wide.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 30"><rect width="300" height="30"/></svg>"#)?;
    let index = rw_core::assets::index(&project, None)?;
    let id = index["index"]["assets"][0]["id"].clone();
    drop(project);
    let mut logo = json!({"kind":"logo","id":"lockup","source":"asset","asset":id,
        "transform":{"x":0.2,"y":0.1,"width":0.6,"height":0.8}});
    let mut title = text("headline", "Watch");
    title["transform"] = json!({"x":0.25,"y":0.18,"width":0.5,"height":0.2});
    draft::validate(root.path(), &proposal(vec![title.clone(), logo.clone()]))?;
    title["transform"]["y"] = json!(0.4);
    let overlap = draft::validate(root.path(), &proposal(vec![logo.clone(), title.clone()]))
        .expect_err("The title covers the visible logo");
    assert!(overlap.to_string().contains("lockup"), "{overlap}");
    // The same transform becomes almost full-height when the source is cropped square.
    title["transform"]["y"] = json!(0.18);
    logo["crop"] = json!({"x":0.45,"y":0.,"width":0.1,"height":1.});
    assert!(draft::validate(root.path(), &proposal(vec![title, logo])).is_err());
    Ok(())
}

#[test]
fn director_can_repair_pre_guard_scenes_individually() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut script = proposal(vec![text("first", "Hello"), text("duplicate", "Hello")])["script"].clone();
    script["scenes"].as_array_mut().unwrap().push(json!({
        "id":"closing","timing":{"kind":"silent","duration_ms":450},
        "layers":[text("end","Goodbye"),text("again","Goodbye")]}));
    project::write(&root.path().join("script.json"), &script)?;
    let mut p = project::Project::open(root.path())?;
    for i in 0..2 {
        let mut scene = script["scenes"][i].clone();
        scene["layers"].as_array_mut().unwrap().pop();
        let revision = draft::base_revision(&p)?;
        let report = p.edit("replace_scene",json!({"reviewed_revision":revision,
            "scene_id":scene["id"],"scene":scene}))?;
        assert!(report.changed);
    }
    assert!(p.edit("undo", json!({}))?.changed);
    assert_eq!(p.script()?["scenes"][1]["layers"].as_array().unwrap().len(), 2);
    assert!(p.edit("redo", json!({}))?.changed);
    drop(p);
    assert_eq!(rw_core::scenes::validate(root.path(), None)?["ok"], true);
    Ok(())
}

#[test]
fn writer_receives_specific_layout_repairs_and_can_resubmit() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("brief.md"), "Make a launch card.")?;
    drop(project::Project::open(root.path())?);
    let mut clipped = text("headline", "Say it. See it.");
    clipped["transform"] = json!({"x":0.5,"y":0.8,"width":0.9,"height":0.2});
    let mut crowded = text("second", "Another title");
    let verify = |layers: Vec<Value>, expected: &[&str]| -> Result<()> {
        let err = draft::validate(root.path(), &proposal(layers))
            .expect_err("The writer must receive a layout revision request");
        let response = err
            .downcast_ref::<draft::Invalid>()
            .expect("Expected structured writer diagnostics")
            .reply();
        let diagnostics = response["errors"].to_string();
        for phrase in expected {
            assert!(
                diagnostics.contains(phrase),
                "missing {phrase:?}: {diagnostics}"
            );
        }
        Ok(())
    };
    verify(vec![clipped.clone()], &["headline", "title-safe"])?;
    clipped["transform"] = json!({"x":0.05,"y":0.22,"width":0.9,"height":0.2});
    crowded["transform"] = clipped["transform"].clone();
    verify(
        vec![clipped.clone(), crowded.clone()],
        &["headline", "second", "overlap"],
    )?;
    crowded["transform"]["y"] = json!(0.64);
    assert_eq!(
        draft::validate(root.path(), &proposal(vec![clipped, crowded]))?["ok"],
        true
    );
    let mut narrow = text("tight", "Multiword title too tall for this box");
    narrow["transform"] = json!({"x":0.2,"y":0.25,"width":0.12,"height":0.045});
    verify(vec![narrow], &["tight", "fit"])?;
    let mut moving = json!({"kind":"shape","id":"panel","shape":"rect","fill":"#102030",
        "transform":{"width":0.4,"height":0.6},"keyframes":[{"property":"/transform/x",
        "keys":[{"at_ms":0,"value":0.05},{"at_ms":200,"value":0.85},{"at_ms":400,"value":0.05}]}]});
    verify(vec![moving.clone()], &["panel", "frame"])?;
    moving["keyframes"][0]["keys"][1]["value"] = json!(0.52);
    assert_eq!(
        draft::validate(root.path(), &proposal(vec![moving]))?["ok"],
        true
    );
    Ok(())
}
