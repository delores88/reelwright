//! Expand the four built-in templates to editable layers. Upgrades go through film history.
use crate::{
    design,
    project::{self, Project},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Default)]
struct Beats {
    lines: Vec<u64>,
    duration: Option<u64>,
}

fn beats(p: &Project, id: Option<&str>, duration: Option<u64>) -> Result<Beats> {
    let mut beats = Beats {
        lines: Vec::new(),
        duration,
    };
    let Some(id) = id.filter(|_| duration.is_none()) else {
        return Ok(beats);
    };
    let path = Path::new("voice");
    if !p.dir.join(path).try_exists()? {
        return Ok(beats);
    }
    let dir = p.root.sub(path, false)?;
    let timeline = design::optional_json(&dir.path().join("timeline.json"))?;
    let Some(scene) = timeline
        .as_ref()
        .and_then(|v| v["scenes"].as_array())
        .and_then(|a| a.iter().find(|v| v["id"] == id))
    else {
        return Ok(beats);
    };
    let stamp = |v: &Value| {
        v.as_f64()
            .filter(|n| n.is_finite() && *n >= 0.)
            .context("The recorded scene needs timestamps in seconds.")
    };
    let start = stamp(&scene["start"])?;
    let end = stamp(&scene["end"])?;
    ensure!(end > start, "Scene {id} has an invalid recorded duration.");
    // Absolute narrator timestamps are rounded to 0.1 ms. Keep generated keys inside that bound.
    beats.duration = Some(((end - start) * 1000. - 0.1).max(0.).floor() as u64);
    let mut previous = start;
    for line in scene["sentences"]
        .as_array()
        .context("The recorded scene needs line timings.")?
    {
        let from = stamp(&line["start"])?;
        let to = stamp(&line["end"])?;
        ensure!(
            from >= previous && to > from && to <= end,
            "The recorded lines in scene {id} are out of order."
        );
        beats.lines.push(((from - start) * 1000.).round() as u64);
        previous = to;
    }
    Ok(beats)
}

fn highlighted(text: &str, phrase: &str) -> Option<Value> {
    let normalize = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '%' | '$'))
            .collect::<String>()
    };
    let target = phrase
        .split_whitespace()
        .map(normalize)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if target.is_empty() {
        return None;
    }
    let words = text
        .split_whitespace()
        .map(|w| {
            let bytes = w.as_ptr() as usize - text.as_ptr() as usize;
            let start = text[..bytes].chars().count();
            (normalize(w), start, start + w.chars().count())
        })
        .collect::<Vec<_>>();
    words
        .windows(target.len())
        .find(|w| w.iter().map(|v| &v.0).eq(target.iter()))
        .map(|w| {
            json!([{
        "start":w[0].1,"end":w[w.len()-1].2,"color":"$accent"}])
        })
}

fn safe_id(id: &str) -> bool {
    crate::assets::valid_component(id)
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn migrated_id(
    id: &str,
    used: &mut HashSet<String>,
    reserved: impl Fn(&str) -> bool,
) -> Result<String> {
    let mut result = id.to_owned();
    while !safe_id(&result) || used.contains(&result.to_ascii_lowercase()) || reserved(&result) {
        result = format!("part-{}", &project::digest(&json!(result))?[..20]);
    }
    used.insert(result.to_ascii_lowercase());
    Ok(result)
}

struct Expansion {
    layers: Vec<Value>,
    ids: BTreeMap<String, String>,
}

fn layers(
    template: &str,
    params: &Value,
    ids: &Value,
    beats: &Beats,
    vertical: bool,
) -> Result<Expansion> {
    project::validate(
        &json!({"title":"Preset","scenes":[{"id":"preset","template":template,"params":params,"narration":["Preview the scene."]}]}),
    )?;
    let mut result = Vec::<Value>::new();
    let mut used = HashSet::new();
    let mut assigned = BTreeMap::new();
    let mut put = |key: &str, mut layer: Value, enter: Option<usize>| -> Result<()> {
        let old = ids[key].as_str();
        let reserved = |candidate: &str| {
            ids.as_object().is_some_and(|map| {
                map.iter().any(|(k, v)| {
                    k != key
                        && v.as_str().is_some_and(|s| {
                            s.eq_ignore_ascii_case(candidate)
                                && old.is_none_or(|o| !o.eq_ignore_ascii_case(s))
                        })
                })
            })
        };
        let id = migrated_id(old.unwrap_or(key), &mut used, reserved)?;
        assigned.insert(key.to_owned(), id.clone());
        // A legacy optional label can consist entirely of whitespace; it contributes no pixels.
        if layer["kind"] == "text" && layer["text"].as_str().is_some_and(|s| s.trim().is_empty()) {
            layer = json!({"kind":"shape","shape":"rect","fill":"#00000000"});
        }
        layer["id"] = json!(id);
        if let Some(order) = enter.filter(|_| beats.duration.is_none_or(|d| d >= 34)) {
            let proposed = beats
                .lines
                .get(order)
                .or(beats.lines.last())
                .copied()
                .unwrap_or(200 * order as u64);
            let duration = beats.duration.unwrap_or(u64::MAX);
            // Keep the last visible frame fully entered, even in a very short silent scene.
            let finish = duration.saturating_sub(17);
            let start = proposed.min(finish.saturating_sub(1));
            let end = start.saturating_add(150).min(finish);
            layer["keyframes"] = json!([{"property":"/opacity","keys":[{"at_ms":start,"value":0},{"at_ms":end,"value":1,"ease":"ease_out"}]}]);
        }
        result.push(layer);
        Ok(())
    };
    put(
        "back",
        json!({"kind":"shape","shape":"rect","fill":"$stage"}),
        None,
    )?;
    let text = |key: &str, style: &str, y: f64, h: f64| {
        json!({"kind":"text","text":params[key],"style":style,
        "transform":{"x":0.09,"y":y,"width":0.82,"height":h}})
    };
    match template {
        "title" => {
            if params["eyebrow"].is_string() {
                put("eyebrow", text("eyebrow", "body", 0.20, 0.10), Some(0))?;
            }
            let mut title = text("title", "title", 0.31, if vertical { 0.30 } else { 0.25 });
            if let Some(run) = params["accent"]
                .as_str()
                .and_then(|s| highlighted(params["title"].as_str().unwrap(), s))
            {
                title["runs"] = run;
            }
            put("title", title, Some(0))?;
            put(
                "rule",
                json!({"kind":"shape","shape":"rect","fill":"$accent","transform":{"x":0.32,"y":0.62,"width":0.36,"height":0.006}}),
                Some(1),
            )?;
            if params["subtitle"].is_string() {
                put("subtitle", text("subtitle", "body", 0.66, 0.18), Some(2))?;
            }
        }
        "statement" => {
            let mut headline = text("text", "title", 0.23, 0.40);
            if let Some(run) = highlighted(
                params["text"].as_str().unwrap(),
                params["highlight"].as_str().unwrap(),
            ) {
                headline["runs"] = run;
            }
            put("text", headline, Some(0))?;
            if params["caption"].is_string() {
                put("caption", text("caption", "body", 0.67, 0.18), Some(2))?;
            }
        }
        _ => put(
            if template == "bar_chart" {
                "bars"
            } else {
                "stacks"
            },
            json!({"kind":"chart","chart":template,"data":params}),
            Some(0),
        )?,
    }
    Ok(Expansion {
        layers: result,
        ids: assigned,
    })
}

pub fn expand(p: &Project, name: &str, params: &Value, scene_id: Option<&str>) -> Result<Value> {
    let format = crate::format::current(p)?;
    let duration = if let Some(id) = scene_id {
        design::optional_json(&p.dir.join("script.json"))?.and_then(|s| {
            s["scenes"].as_array()?.iter().find(|v| v["id"] == id)?["timing"]["duration_ms"]
                .as_f64()
                .map(|n| n as u64)
        })
    } else {
        None
    };
    Ok(
        json!({"ok":true,"layers":layers(name,params,&Value::Null,&beats(p,scene_id,duration)?,format.height>format.width)?.layers}),
    )
}

pub fn upgrade(p: &mut Project, reviewed: &str) -> Result<Value> {
    ensure!(
        design::revision(p)? == reviewed,
        "The film changed. Review its current revision."
    );
    let (next,ids) = upgrade_candidate(p)?;
    let mut reply = serde_json::to_value(p.upgrade_composition(json!({"reviewed_revision":reviewed,"script":next}),ids)?)?;
    reply["ok"] = json!(true);
    reply["revision"] = json!(design::revision(p)?);
    Ok(reply)
}

pub(crate) fn upgrade_candidate(p: &Project) -> Result<(Value,Value)> {
    let legacy_script = p.script()?;
    let mut original = legacy_script.clone();
    ensure!(
        original.get("version").is_none(),
        "This film already uses a versioned composition."
    );
    project::validate(&original)?;
    project::assign_ids(&mut original)?;
    let format = crate::format::current(p)?;
    let mut scenes = Vec::new();
    let mut identities = BTreeMap::new();
    for (old, saved) in original["scenes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(legacy_script["scenes"].as_array().unwrap())
    {
        // Earlier films can carry a subset of the host IDs. When synthesizing the missing
        // ones, reserve all IDs literally present in the old film before creating new IDs.
        let existing = saved["element_ids"].as_object();
        let mut used = existing
            .into_iter()
            .flatten()
            .filter_map(|(_, v)| v.as_str().map(str::to_ascii_lowercase))
            .collect::<HashSet<_>>();
        for (key, value) in old["element_ids"].as_object_mut().unwrap() {
            if existing.is_none_or(|m| !m.contains_key(key)) {
                let generated = migrated_id(value.as_str().unwrap(), &mut used, |_| false)?;
                *value = Value::String(generated);
            }
        }
        let id = old["id"].as_str().unwrap();
        let template = old["template"].as_str().unwrap();
        let expansion = layers(
            template,
            &old["params"],
            &old["element_ids"],
            &beats(p, Some(id), None)?,
            format.height > format.width,
        )?;
        let mut elements = BTreeMap::new();
        for (key, legacy) in old["element_ids"]
            .as_object()
            .context("Legacy scene needs element ids.")?
        {
            let (owner, mut property) = match template {
                "bar_chart" => ("bars", format!("/data/{key}")),
                "units_stack" => ("stacks", format!("/data/{key}")),
                "title" if key == "accent" => ("title", "/runs/0".into()),
                "statement" if key == "highlight" => ("text", "/runs/0".into()),
                _ => (key.as_str(), "/text".into()),
            };
            let layer = expansion
                .ids
                .get(owner)
                .context("Missing layer for a legacy element.")?;
            if property == "/text"
                && expansion
                    .layers
                    .iter()
                    .any(|l| l["id"] == *layer && l["kind"] == "shape")
            {
                property = "/fill".into();
            }
            elements.insert(
                legacy.as_str().context("Bad legacy element id.")?,
                json!({"layer_id":layer,"property":property,"parameter":key}),
            );
        }
        for (key, legacy) in existing.into_iter().flatten() {
            if !old["params"].as_object().unwrap().contains_key(key) {
                elements.insert(
                    legacy.as_str().unwrap(),
                    json!({"layer_id":null,"property":null,"parameter":key}),
                );
            }
        }
        let mut used = HashSet::new();
        let mut lines = BTreeMap::new();
        let mut sentence_ids = Vec::new();
        let originals = old["sentence_ids"]
            .as_array()
            .context("Missing legacy narration ids.")?;
        for old_id in originals {
            let legacy = old_id.as_str().context("Invalid narration id.")?;
            let new = migrated_id(legacy, &mut used, |candidate| {
                !candidate.eq_ignore_ascii_case(legacy)
                    && originals.iter().any(|v| {
                        v.as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case(candidate))
                    })
            })?;
            lines.insert(legacy, new.clone());
            sentence_ids.push(new);
        }
        identities.insert(id.to_owned(), json!({"elements":elements,"sentences":lines}));
        scenes.push(json!({"id":id,"timing":{"kind":"narration"},"narration":old["narration"],"sentence_ids":sentence_ids,"layers":expansion.layers}));
    }
    let next = json!({"version":2,"title":original["title"],"scenes":scenes});
    Ok((next,json!(identities)))
}
