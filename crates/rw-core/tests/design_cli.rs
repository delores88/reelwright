use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{ffi::OsStr, fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str], ok: bool) -> Result<Value> {
    let result = Command::new(env!("CARGO_BIN_EXE_rw"))
        .current_dir(dir)
        .env("LOCALAPPDATA", dir.join("local"))
        .args(args.iter().map(OsStr::new))
        .output()?;
    let value: Value = serde_json::from_slice(&result.stdout)
        .with_context(|| String::from_utf8_lossy(&result.stderr).into_owned())?;
    ensure!(
        result.status.success() == ok && value["ok"] == ok,
        "{args:?}: {value}"
    );
    Ok(value)
}

#[test]
fn save_apply_revise_and_undo_design_before_writing_a_script() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    for folder in ["library", "film", "other"] {
        fs::create_dir(dir.join(folder))?;
    }
    let run = |args: &[&str]| invoke(dir, args, true);
    let list = run(&["looks", "list", "library"])?;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    let start = run(&["film", "style", "get", "film"])?;
    let r = start["revision"].as_str().unwrap();
    let mut style = start["style"].clone();
    style["id"] = json!("ink");
    style["name"] = json!("Ink");
    fs::write(dir.join("look.json"), serde_json::to_vec(&style)?)?;
    let l = list["library_revision"].as_str().unwrap();
    let save = [
        "looks",
        "save",
        "library",
        "--input",
        "look.json",
        "--library-revision",
        l,
    ];
    let saved = run(&save)?;
    invoke(dir, &save, false)?;
    let l = saved["library_revision"].as_str().unwrap();
    let apply = [
        "looks",
        "apply",
        "library",
        "ink",
        "--project",
        "film",
        "--library-revision",
        l,
        "--reviewed-revision",
        r,
    ];
    let applied = run(&apply)?;
    assert!(applied["changed"] == true);
    invoke(dir, &apply, false)?;
    assert_eq!(run(&["film", "style", "get", "film"])?["style"], style);
    assert_eq!(
        run(&["film", "style", "get", "other"])?["style"],
        start["style"]
    );
    run(&["edit", "undo", "--project", "film"])?;
    assert_eq!(
        run(&["film", "style", "get", "film"])?["style"],
        start["style"]
    );
    run(&["edit", "redo", "--project", "film"])?;
    assert_eq!(run(&["film", "style", "get", "film"])?["style"], style);
    let r = run(&["film", "style", "get", "film"])?;
    style["type"]["title"]["font"] = json!({"bundled":"unavailable"});
    fs::write(dir.join("look.json"), serde_json::to_vec(&style)?)?;
    invoke(
        dir,
        &[
            "film",
            "style",
            "set",
            "film",
            "--input",
            "look.json",
            "--reviewed-revision",
            r["revision"].as_str().unwrap(),
        ],
        false,
    )?;
    assert_eq!(
        run(&["film", "style", "get", "film"])?["revision"],
        r["revision"]
    );
    Ok(())
}

#[test]
fn brand_logo_and_user_font_travel_with_a_saved_brand() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    for folder in ["library", "source", "source/assets", "target"] {
        fs::create_dir(dir.join(folder))?;
    }
    let run = |args: &[&str]| invoke(dir, args, true);
    let font = dir.join("source/assets/custom.ttf");
    fs::write(
        &font,
        include_bytes!("../../rw-motion/assets/fonts/Inter-Regular.ttf"),
    )?;
    let id = rw_core::project::file_hash(&font)?;
    run(&["assets", "index", "source"])?;
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 22 22'><rect width='12' height='12'/></svg>";
    let brand = json!({"version":1,"id":"ink","name":"Ink","palette":{"accent":"#0088EE"},
        "type":{"heading":{"asset":id},"body":{"bundled":"Inter Regular"}},
        "logo":{"svg":svg},"intro":null,"outro":null});
    fs::write(dir.join("brand.json"), serde_json::to_vec(&brand)?)?;
    let list = run(&["brands", "list", "library"])?;
    let saved = run(&[
        "brands",
        "save",
        "library",
        "--input",
        "brand.json",
        "--project",
        "source",
        "--library-revision",
        list["library_revision"].as_str().unwrap(),
    ])?;
    fs::remove_file(&font)?;
    let rev = run(&["film", "style", "get", "target"])?;
    run(&[
        "brands",
        "apply",
        "library",
        "ink",
        "--project",
        "target",
        "--library-revision",
        saved["library_revision"].as_str().unwrap(),
        "--reviewed-revision",
        rev["revision"].as_str().unwrap(),
    ])?;
    assert_eq!(
        fs::read(dir.join(format!("target/design/files/{id}.ttf")))?,
        include_bytes!("../../rw-motion/assets/fonts/Inter-Regular.ttf").as_slice()
    );
    let mark = fs::read_dir(dir.join("target/design/files"))?
        .filter_map(Result::ok)
        .find(|e| e.path().extension() == Some(OsStr::new("svg")))
        .context("missing logo")?;
    assert_eq!(fs::read_to_string(mark.path())?, svg);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("target/design/brand.json"))?)?,
        brand
    );
    // A new brand can be authored using only the SVG text and bundled fonts.
    let mut fresh = brand;
    fresh["id"] = json!("fresh");
    fresh["type"]["heading"] = json!({"bundled":"Inter SemiBold"});
    fresh["logo"]["svg"] = json!(svg.replace("12", "8"));
    fs::write(dir.join("brand.json"), serde_json::to_vec(&fresh)?)?;
    run(&[
        "brands",
        "save",
        "library",
        "--input",
        "brand.json",
        "--library-revision",
        saved["library_revision"].as_str().unwrap(),
    ])?;
    Ok(())
}
