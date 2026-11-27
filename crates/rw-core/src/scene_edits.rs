use crate::project;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub(crate) fn supported(command: &str) -> bool {
    matches!(command, "add_scene" | "move_scene" | "remove_scene")
}

pub(crate) fn composed(command: &str) -> bool {
    supported(command)
        || matches!(
            command,
            "replace_scene"
                | "put_layer"
                | "move_layer"
                | "remove_layer"
                | "insert_sting"
                | "upgrade_scenes"
                | "set_sentence_text"
        )
}

fn splice(
    rows: &mut Vec<Value>,
    kind: &str,
    id: &str,
    value: &Value,
    before: &Value,
) -> Result<()> {
    let pos = rows.iter().position(|v| v["id"] == id);
    ensure!(before.as_str() != Some(id), "Choose a different position.");
    match kind {
        "add" => {
            ensure!(pos.is_none(), "That id is already in use.");
            let at = insert_at(rows, before)?;
            rows.insert(at, value.clone());
        }
        "put" if pos.is_some() => {
            ensure!(before.is_null(), "Move an existing layer with move_layer.");
            rows[pos.unwrap()] = value.clone();
        }
        "put" => {
            let at = insert_at(rows, before)?;
            rows.insert(at, value.clone());
        }
        "move" => {
            let old = rows.remove(pos.context("Unknown id.")?);
            let at = insert_at(rows, before)?;
            rows.insert(at, old);
        }
        "remove" => {
            rows.remove(pos.context("Unknown id.")?);
        }
        "replace" => {
            ensure!(value["id"] == id, "Keep the selected scene id.");
            rows[pos.context("Unknown scene id.")?] = value.clone();
        }
        _ => bail!("Unknown composition edit."),
    }
    Ok(())
}

fn sting(p: &project::Project, script: &Value, which: &str) -> Result<Value> {
    ensure!(
        matches!(which, "intro" | "outro"),
        "Choose the intro or outro."
    );
    let brand = crate::design::snapshot(p, crate::design::Kind::Brand)?
        .context("Apply a brand before inserting its sting.")?;
    let mut scene = brand[which].clone();
    ensure!(scene.is_object(), "The applied brand has no {which} sting.");
    let mut used = std::collections::HashSet::new();
    for scene in script["scenes"].as_array().context("Missing scenes.")? {
        for id in std::iter::once(&scene["id"])
            .chain(
                scene["layers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|l| &l["id"]),
            )
            .chain(scene["sentence_ids"].as_array().into_iter().flatten())
        {
            if let Some(id) = id.as_str() {
                used.insert(id.to_ascii_lowercase());
            }
        }
    }
    let mut n = 0;
    let mut fresh = |role: &str| loop {
        n += 1;
        let id = format!("{which}-{role}-{n}");
        if used.insert(id.clone()) {
            break id;
        }
    };
    scene["id"] = json!(fresh("scene"));
    let mut rewritten = std::collections::HashMap::new();
    for layer in scene["layers"]
        .as_array_mut()
        .context("The sting needs layers.")?
    {
        let id = fresh("layer");
        rewritten.insert(
            layer["id"]
                .as_str()
                .context("Sting layer needs an id.")?
                .to_owned(),
            id.clone(),
        );
        layer["id"] = json!(id);
    }
    for pointer in [
        "/layout/base",
        "/layout/inset",
        "/layout/first",
        "/layout/second",
        "/timing/layer_id",
    ] {
        if let Some(target) = scene.pointer_mut(pointer) {
            *target = json!(
                rewritten
                    .get(target.as_str().context("Invalid sting reference.")?)
                    .context("Missing sting layer.")?
            );
        }
    }
    if let Some(lines) = scene.get_mut("sentence_ids").and_then(Value::as_array_mut) {
        for id in lines {
            *id = json!(fresh("line"));
        }
    }
    Ok(scene)
}

pub(crate) fn compose(
    p: &project::Project,
    script: &mut Value,
    cmd: &str,
    a: &Value,
) -> Result<Option<Value>> {
    if cmd == "upgrade_scenes" {
        let (next, ids) = crate::presets::upgrade_candidate(p)?;
        *script = next;
        return Ok(Some(ids));
    }
    ensure!(
        script["version"] == 2,
        "Upgrade this film before editing layers."
    );
    let st = if cmd == "insert_sting" {
        Some(sting(
            p,
            script,
            a["which"].as_str().context("Choose a sting.")?,
        )?)
    } else {
        None
    };
    let rows = script["scenes"].as_array_mut().context("Missing scenes.")?;
    let scene_id = a["scene_id"].as_str().unwrap_or_default();
    match cmd {
        "insert_sting" | "add_scene" => {
            let new = st.as_ref().unwrap_or(&a["scene"]);
            splice(
                rows,
                "add",
                new["id"].as_str().context("New scene needs an id.")?,
                new,
                &a["before_scene_id"],
            )?;
        }
        "move_scene" | "remove_scene" | "replace_scene" => splice(
            rows,
            cmd.split('_').next().unwrap(),
            scene_id,
            &a["scene"],
            &a["before_scene_id"],
        )?,
        _ => {
            let at = index(rows, scene_id)?;
            let row = &mut rows[at];
            if cmd == "set_sentence_text" {
                let pos = row["sentence_ids"]
                    .as_array()
                    .context("This scene has no narration.")?
                    .iter()
                    .position(|v| v == &a["sentence_id"])
                    .context("Unknown narration line.")?;
                row["narration"][pos] = a["text"].clone();
            } else {
                let id = if cmd == "put_layer" {
                    &a["layer"]["id"]
                } else {
                    &a["layer_id"]
                };
                splice(
                    row["layers"].as_array_mut().context("Missing layers.")?,
                    cmd.split('_').next().unwrap(),
                    id.as_str().context("Layer id is required.")?,
                    &a["layer"],
                    &a["before_layer_id"],
                )?;
            }
        }
    }
    Ok(None)
}

fn index(rows: &[Value], id: &str) -> Result<usize> {
    rows.iter()
        .position(|row| row["id"] == id)
        .context("unknown scene id")
}

fn next(rows: &[Value], position: usize) -> Value {
    rows.get(position + 1)
        .map(|row| row["id"].clone())
        .unwrap_or(Value::Null)
}

fn insert_at(rows: &[Value], target: &Value) -> Result<usize> {
    match target {
        Value::Null => Ok(rows.len()),
        Value::String(id) => index(rows, id),
        _ => bail!("before_scene_id must identify a scene or be null"),
    }
}

pub(crate) fn apply(script: &mut Value, command: &str, args: &Value) -> Result<Value> {
    let rows = script["scenes"].as_array_mut().context("missing scenes")?;
    let inverse = match command {
        "add_scene" => {
            let row = &args["scene"];
            let id = row["id"].as_str().context("scene.id is required")?;
            let at = insert_at(rows, &args["before_scene_id"])?;
            rows.insert(at, row.clone());
            json!({"command":"remove_scene","args":{"scene_id":id}})
        }
        "remove_scene" => {
            let id = args["scene_id"].as_str().context("scene_id is required")?;
            let at = index(rows, id)?;
            ensure!(rows.len() > 1, "a film needs at least one scene");
            let before = next(rows, at);
            let row = rows.remove(at);
            json!({"command":"add_scene","args":{"scene":row,"before_scene_id":before}})
        }
        "move_scene" => {
            let id = args["scene_id"].as_str().context("scene_id is required")?;
            let at = index(rows, id)?;
            let before = next(rows, at);
            ensure!(
                args["before_scene_id"].as_str() != Some(id),
                "choose a different target scene"
            );
            let row = rows.remove(at);
            let dest = insert_at(rows, &args["before_scene_id"])?;
            rows.insert(dest, row);
            json!({"command":"move_scene","args":{"scene_id":id,"before_scene_id":before}})
        }
        _ => bail!("unknown scene operation"),
    };
    project::validate(script)?;
    project::assign_ids(script)?;
    project::validate(script)?;
    Ok(inverse)
}

pub(crate) fn snapshot(script: &Value, command: &str, args: &Value) -> Result<Value> {
    let rows = script["scenes"].as_array().context("missing scenes")?;
    let ids: Vec<_> = rows.iter().map(|row| &row["id"]).collect();
    let mut view = json!({"order":ids});
    // Undo of an insertion removes the scene. Preserve intervening changes to
    // its contents and let undo of a move tolerate edits to dialogue.
    if command == "add_scene" {
        let id = args["scene"]["id"]
            .as_str()
            .context("scene.id is required")?;
        view["inserted_sha256"] = json!(project::digest(&rows[index(rows, id)?])?);
    }
    Ok(view)
}
