//! Cross-field and project-context validation for composed films. This path also serves drafts
//! before narration timings exist. It has no filesystem or production-stage side effects.
mod animation;
pub use animation::{animation_characters, check_recorded_bounds, easing, frame_layer};

use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct Issue {
    pub path: String,
    pub message: String,
}

impl Issue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

// JSON Schema accepts 1 and 1.0 as integers. Avoid truncating a fraction or saturating a
// floating-point number outside the timestamp representation.
pub(super) fn integer(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        let n = v.as_f64()?;
        (n >= 0.0 && n < 18_446_744_073_709_551_616.0 && n.fract() == 0.0).then_some(n as u64)
    })
}

fn check_id(v: &Value, used: &mut HashSet<String>, path: &str, errors: &mut Vec<Issue>) {
    let Some(id) = v.as_str() else { return };
    let upper = id.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()))
    {
        errors.push(Issue::new(
            path,
            format!("Choose another id. Windows reserves {id:?} for a device."),
        ));
    }
    if !used.insert(upper) {
        errors.push(Issue::new(
            path,
            format!("The id {id:?} is already in use. Choose a unique id."),
        ));
    }
}

pub(super) fn asset<'a>(index: &'a Value, id: &str, kinds: &[&str]) -> Option<&'a Value> {
    rows(&index["assets"])
        .iter()
        .find(|row| row["id"] == id && row["kind"].as_str().is_some_and(|k| kinds.contains(&k)))
}

fn require_asset<'a>(
    index: &'a Value,
    id: &Value,
    kinds: &[&str],
    path: &str,
    errors: &mut Vec<Issue>,
) -> Option<&'a Value> {
    let Some(id) = id.as_str() else {
        errors.push(Issue::new(
            path,
            "Choose an indexed asset by its SHA-256 id.",
        ));
        return None;
    };
    let found = asset(index, id, kinds);
    if found.is_none() {
        errors.push(Issue::new(
            path,
            format!(
                "Choose an indexed {} asset. The id {id:?} has no matching file.",
                kinds.join(" or ")
            ),
        ));
    }
    found
}

fn literal_color(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|s| matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn check_color(
    value: &Value,
    path: &str,
    style: Option<&Value>,
    brand: Option<&Value>,
    errors: &mut Vec<Issue>,
) {
    let Some(color) = value.as_str() else { return };
    let Some(token) = color.strip_prefix('$') else {
        if !literal_color(color) {
            errors.push(Issue::new(
                path,
                "Use a hexadecimal RGB or RGBA color, or a palette token.",
            ));
        }
        return;
    };
    let entry = [style, brand]
        .into_iter()
        .flatten()
        .find_map(|v| v["palette"].get(token));
    if let Some(entry) = entry {
        if !entry.as_str().is_some_and(literal_color) {
            errors.push(Issue::new(
                path,
                format!("Palette token {color:?} must resolve to an RGB or RGBA color."),
            ));
        }
    } else if !matches!(
        token,
        "stage"
            | "accent"
            | "bg0"
            | "bg1"
            | "bg2"
            | "grid"
            | "ink"
            | "ink2"
            | "ink3"
            | "ink4"
            | "hub"
            | "pooled"
            | "good"
            | "bad"
            | "warn"
    ) {
        errors.push(Issue::new(
            path,
            format!("Palette token {color:?} is missing from the film style and brand."),
        ));
    }
}

fn check_font(v: &Value, index: &Value, path: &str, errors: &mut Vec<Issue>) {
    if v.as_object().is_none_or(|o| o.len() != 1) {
        errors.push(Issue::new(
            path,
            "Specify exactly one bundled typeface or one indexed user font.",
        ));
        return;
    }
    if let Some(id) = v.get("asset") {
        require_asset(index, id, &["font"], path, errors);
    } else if !matches!(
        v["bundled"].as_str(),
        Some("Inter Regular" | "Inter SemiBold" | "Source Serif 4 Regular")
    ) {
        errors.push(Issue::new(
            path,
            "Choose a bundled typeface or an indexed user font.",
        ));
    }
}

/// Validate shared property syntax and resource references in reusable film designs.
pub fn design_field(
    name: &str,
    value: &Value,
    path: &str,
    index: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    match name {
        "font" => check_font(value, index, path, &mut issues),
        "color" if value.is_string() => check_color(value, path, style, brand, &mut issues),
        "color" => issues.push(Issue::new(
            path,
            "Choose a color as hexadecimal RGB, RGBA or a palette token.",
        )),
        _ => {
            issues = crate::scene_schema::design_field(name, value, path);
            if issues.is_empty() && name == "effect" && value["kind"] == "lut" {
                require_asset(
                    index,
                    &value["asset"],
                    &["lut"],
                    &format!("{path}/asset"),
                    &mut issues,
                );
            }
        }
    }
    issues
}

fn check_type(
    layer: &Value,
    path: &str,
    index: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
    errors: &mut Vec<Issue>,
) {
    let Some(token) = layer["style"].as_str() else {
        return;
    };
    let path = format!("{path}/style");
    if let Some(entry) = style.and_then(|v| v["type"].get(token)) {
        check_font(&entry["font"], index, &path, errors);
        if !entry["size"].as_f64().is_some_and(|n| n > 0.0) {
            errors.push(Issue::new(
                &path,
                format!("Type token {token:?} needs a positive text size."),
            ));
        }
        if entry["color"].is_string() {
            check_color(&entry["color"], &path, style, brand, errors);
        } else {
            errors.push(Issue::new(
                &path,
                format!("Type token {token:?} needs a text color."),
            ));
        }
    } else {
        let brand_key = match token {
            "title" => "heading",
            "body" => "body",
            _ => {
                errors.push(Issue::new(
                    path,
                    format!("Type token {token:?} is missing from the film style."),
                ));
                return;
            }
        };
        if let Some(font) = brand.and_then(|v| v["type"].get(brand_key)) {
            check_font(font, index, &path, errors);
        }
    }
}

fn check_trim(node: &Value, source: Option<&Value>, path: &str, errors: &mut Vec<Issue>) {
    let (Some(start), Some(end)) = (integer(&node["in_ms"]), integer(&node["out_ms"])) else {
        return;
    };
    if end <= start {
        errors.push(Issue::new(
            format!("{path}/out_ms"),
            "The source out-point must come after the in-point.",
        ));
    }
    if let Some(source) = source {
        match integer(&source["duration_ms"]) {
            Some(duration) if end > duration => errors.push(Issue::new(
                format!("{path}/out_ms"),
                format!("The clip ends at {end} ms. Its source lasts {duration} ms."),
            )),
            None => errors.push(Issue::new(
                format!("{path}/asset"),
                "The source duration is unavailable. Re-index the media to check its trim.",
            )),
            _ => (),
        }
    }
}

fn check_coverage(node: &Value, duration: u64, path: &str, errors: &mut Vec<Issue>) {
    let (Some(start), Some(end)) = (integer(&node["in_ms"]), integer(&node["out_ms"])) else {
        return;
    };
    let speed = node["speed"].as_f64().unwrap_or(1.0);
    if (end.saturating_sub(start) as f64) < duration as f64 * speed {
        errors.push(Issue::new(format!("{path}/out_ms"), format!("The audible source must cover the entire {duration} ms live-audio span at its selected speed.")));
    }
}

fn narration(scene: &Value, path: &str, errors: &mut Vec<Issue>) {
    if scene["timing"]["kind"] != "narration" {
        for key in ["narration", "sentence_ids"] {
            if scene.get(key).is_some() {
                errors.push(Issue::new(
                    format!("{path}/{key}"),
                    "Omit narration fields from a silent or live-audio scene.",
                ));
            }
        }
        return;
    }
    let lines = rows(&scene["narration"]);
    let ids = rows(&scene["sentence_ids"]);
    if lines.is_empty() {
        errors.push(Issue::new(
            format!("{path}/narration"),
            "Add at least one spoken sentence to this narrated scene.",
        ));
    }
    if ids.is_empty() || ids.len() != lines.len() {
        errors.push(Issue::new(
            format!("{path}/sentence_ids"),
            "Give every narration sentence one stable id, in the same order.",
        ));
    }
    let mut used = HashSet::new();
    for (i, id) in ids.iter().enumerate() {
        check_id(id, &mut used, &format!("{path}/sentence_ids/{i}"), errors);
    }
    for (i, line) in lines.iter().enumerate() {
        let text = line.as_str().unwrap_or_default().trim();
        if !crate::film::one_sentence(text)
            || text.chars().any(|c| c.is_numeric() || c.is_control())
        {
            errors.push(Issue::new(
                format!("{path}/narration/{i}"),
                "Write one complete sentence with final punctuation and spell out numbers.",
            ));
        }
    }
}

fn chart(layer: &Value, path: &str, errors: &mut Vec<Issue>) {
    let Some(template) = layer["chart"].as_str().and_then(crate::templates::get) else {
        return;
    };
    let mut data = layer["data"].clone();
    // The historical template validator reads integer fields as u64. JSON Schema also
    // permits an integer with a decimal point.
    fn normalize(v: &mut Value) {
        match v {
            Value::Object(o) => o.values_mut().for_each(normalize),
            Value::Array(a) => a.iter_mut().for_each(normalize),
            Value::Number(n) if n.is_f64() => {
                if let Some(i) = integer(v) {
                    *v = i.into();
                }
            }
            _ => (),
        }
    }
    normalize(&mut data);
    for error in crate::templates::validate(template, &data) {
        let (field, message) = error.split_once(": ").unwrap_or(("params", &error));
        let suffix = field
            .trim_start_matches("params")
            .replace(['.', '['], "/")
            .replace(']', "");
        errors.push(Issue::new(
            format!("{path}/data{suffix}"),
            format!("Chart data: {message}."),
        ));
    }
}

/// Validate the non-animated state of a layer. Animation reuses this for sampled values.
pub(super) fn check_layer(
    scene: &Value,
    layer: &Value,
    path: &str,
    duration: Option<u64>,
    index: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
    errors: &mut Vec<Issue>,
) {
    let start = integer(&layer["start_ms"]).unwrap_or(0);
    let end = integer(&layer["end_ms"]).or(duration);
    if duration.is_some_and(|d| start >= d) {
        errors.push(Issue::new(
            format!("{path}/start_ms"),
            "The layer must start before its scene ends.",
        ));
    }
    if end.is_some_and(|e| e <= start || duration.is_some_and(|d| e > d)) {
        errors.push(Issue::new(
            format!("{path}/end_ms"),
            "The layer must end after its start and within its scene.",
        ));
    }
    if let Some(crop) = layer.get("crop") {
        for (origin, size) in [("x", "width"), ("y", "height")] {
            if crop[origin].as_f64().unwrap_or(0.0) + crop[size].as_f64().unwrap_or(1.0) > 1.0 {
                errors.push(Issue::new(
                    format!("{path}/crop/{size}"),
                    "Keep the crop rectangle inside the oriented source.",
                ));
            }
        }
    }
    match layer["kind"].as_str() {
        Some("video") => {
            let source = require_asset(
                index,
                &layer["asset"],
                &["video"],
                &format!("{path}/asset"),
                errors,
            );
            check_trim(layer, source, path, errors);
            if layer["audio"]["enabled"] == true {
                if scene["timing"]["kind"] == "silent" {
                    errors.push(Issue::new(
                        format!("{path}/audio/enabled"),
                        "Turn clip audio off for a silent scene.",
                    ));
                } else if source.is_some_and(|v| v["has_audio"] != true) {
                    errors.push(Issue::new(
                        format!("{path}/audio/enabled"),
                        "This source has no confirmed audio stream.",
                    ));
                }
            }
        }
        Some("photo") => {
            require_asset(
                index,
                &layer["asset"],
                &["photo"],
                &format!("{path}/asset"),
                errors,
            );
        }
        Some("logo") if layer["source"] == "asset" => {
            require_asset(
                index,
                &layer["asset"],
                &["logo"],
                &format!("{path}/asset"),
                errors,
            );
        }
        Some("logo") => {
            if !brand
                .and_then(|b| b.pointer("/logo/svg"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                errors.push(Issue::new(
                    format!("{path}/source"),
                    "Apply a brand with a logo to this film or choose an indexed logo asset.",
                ));
            }
        }
        Some("shape") => check_color(
            &layer["fill"],
            &format!("{path}/fill"),
            style,
            brand,
            errors,
        ),
        Some("text") => {
            check_type(layer, path, index, style, brand, errors);
            if let Some(color) = layer.get("color") {
                check_color(color, &format!("{path}/color"), style, brand, errors);
            }
            let count = layer["text"].as_str().unwrap_or_default().chars().count() as u64;
            let mut previous = 0;
            for (i, run) in rows(&layer["runs"]).iter().enumerate() {
                let at = format!("{path}/runs/{i}");
                let start = integer(&run["start"]).unwrap_or(0);
                let end = integer(&run["end"]).unwrap_or(0);
                if start < previous {
                    errors.push(Issue::new(
                        format!("{at}/start"),
                        "Text runs must be ordered and cannot overlap.",
                    ));
                }
                if end <= start || end > count {
                    errors.push(Issue::new(format!("{at}/end"), format!("The run must end after its start and within the {count} characters of text.")));
                }
                previous = end;
                check_color(&run["color"], &format!("{at}/color"), style, brand, errors);
            }
        }
        Some("chart") => chart(layer, path, errors),
        _ => (),
    }
}

fn timing(
    scene: &Value,
    path: &str,
    index: &Value,
    duration: Option<u64>,
    errors: &mut Vec<Issue>,
) {
    let timing = &scene["timing"];
    if timing["kind"] != "live_audio" {
        return;
    }
    let at = format!("{path}/timing");
    if let Some(id) = timing["layer_id"].as_str() {
        let Some((i, layer)) = rows(&scene["layers"])
            .iter()
            .enumerate()
            .find(|(_, l)| l["id"] == id)
        else {
            errors.push(Issue::new(
                format!("{at}/layer_id"),
                format!("The live-audio layer {id:?} is missing from this scene."),
            ));
            return;
        };
        let at_layer = format!("{path}/layers/{i}");
        if layer["kind"] != "video" {
            errors.push(Issue::new(
                format!("{at}/layer_id"),
                "Choose a video layer to supply the live audio.",
            ));
            return;
        }
        let start = integer(&layer["start_ms"]).unwrap_or(0);
        if start != 0 || integer(&layer["end_ms"]).is_some_and(|v| Some(v) != duration) {
            errors.push(Issue::new(
                format!("{at}/layer_id"),
                "The live-audio layer must play from the start through the end of this scene.",
            ));
        }
        let animated = rows(&layer["keyframes"])
            .iter()
            .filter_map(|t| t["property"].as_str())
            .any(|p| {
                matches!(
                    p,
                    "/speed"
                        | "/asset"
                        | "/in_ms"
                        | "/out_ms"
                        | "/audio"
                        | "/audio/enabled"
                        | "/audio/gain"
                )
            });
        if !animated {
            if layer["audio"]["enabled"] != true
                || layer["audio"]["gain"].as_f64().unwrap_or(1.0) <= 0.0
            {
                errors.push(Issue::new(
                    format!("{at_layer}/audio"),
                    "Enable the clip audio and set a positive gain for this live-audio span.",
                ));
            }
            if let Some(duration) = duration {
                check_coverage(layer, duration, &at_layer, errors);
            }
        }
    } else {
        let source = require_asset(
            index,
            &timing["asset"],
            &["audio", "music", "video"],
            &format!("{at}/asset"),
            errors,
        );
        if source.is_some_and(|row| row["has_audio"] != true) {
            errors.push(Issue::new(
                format!("{at}/asset"),
                "Choose a source with a confirmed audio stream for this live-audio span.",
            ));
        }
        if timing["gain"].as_f64().unwrap_or(1.0) <= 0.0 {
            errors.push(Issue::new(
                format!("{at}/gain"),
                "Set a positive gain for the live-audio source.",
            ));
        }
        check_trim(timing, source, &at, errors);
        if let Some(duration) = duration {
            check_coverage(timing, duration, &at, errors);
        }
    }
}

fn layout(scene: &Value, path: &str, errors: &mut Vec<Issue>) {
    let Some(layout) = scene.get("layout") else {
        return;
    };
    let (a, b) = if layout["kind"] == "pip" {
        ("base", "inset")
    } else {
        ("first", "second")
    };
    for name in [a, b] {
        if !rows(&scene["layers"])
            .iter()
            .any(|l| l["id"] == layout[name])
        {
            errors.push(Issue::new(
                format!("{path}/layout/{name}"),
                "Choose a layer id that belongs to this scene.",
            ));
        }
    }
    if layout[a] == layout[b] {
        errors.push(Issue::new(
            format!("{path}/layout/{b}"),
            "Choose two different layers for this layout.",
        ));
    }
}

pub fn validate(
    script: &Value,
    index: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
) -> Vec<Issue> {
    let mut errors = crate::scene_schema::check(script);
    if !errors.is_empty() {
        return errors;
    }
    if let Some(style) = style {
        for (i, effect) in rows(&style["effects"]).iter().enumerate() {
            if effect["kind"] == "lut"
                && effect["asset"]
                    .as_str()
                    .and_then(|id| asset(index, id, &["lut"]))
                    .is_none()
            {
                errors.push(Issue::new("", format!("The LUT for effect {} in design/style.json is missing. Apply an indexed CUBE file to the style.", i+1)));
            }
        }
    }
    let mut used = HashSet::new();
    for (i, scene) in rows(&script["scenes"]).iter().enumerate() {
        let path = format!("/scenes/{i}");
        let duration = integer(&scene["timing"]["duration_ms"]);
        check_id(&scene["id"], &mut used, &format!("{path}/id"), &mut errors);
        narration(scene, &path, &mut errors);
        timing(scene, &path, index, duration, &mut errors);
        layout(scene, &path, &mut errors);
        let transition = scene.get("transition").or_else(|| {
            if i > 0 {
                style.and_then(|s| s.get("transition"))
            } else {
                None
            }
        });
        if let Some(transition) = transition {
            let at = format!("{path}/transition");
            if !matches!(
                transition["kind"].as_str(),
                Some("cut" | "dissolve" | "wipe_left" | "whip")
            ) {
                errors.push(Issue::new(
                    format!("{at}/kind"),
                    "Choose cut, dissolve, wipe_left or whip for the incoming scene transition.",
                ));
            }
            let len = integer(&transition["duration_ms"]).unwrap_or(0);
            if i == 0 && transition["kind"] != "cut" {
                errors.push(Issue::new(
                    format!("{at}/kind"),
                    "The first scene must start with a cut.",
                ));
            }
            if (transition["kind"] == "cut") != (len == 0) || duration.is_some_and(|d| len > d) {
                errors.push(Issue::new(format!("{at}/duration_ms"), "Use zero duration for a cut and a positive duration within the incoming scene for a blend."));
            }
        }
        let mut layer_ids = HashSet::new();
        for (j, layer) in rows(&scene["layers"]).iter().enumerate() {
            let at = format!("{path}/layers/{j}");
            check_id(
                &layer["id"],
                &mut layer_ids,
                &format!("{at}/id"),
                &mut errors,
            );
            check_layer(
                scene,
                layer,
                &at,
                duration,
                index,
                style,
                brand,
                &mut errors,
            );
            animation::check(
                scene,
                layer,
                &at,
                duration,
                index,
                style,
                brand,
                &mut errors,
            );
        }
    }
    errors
}
