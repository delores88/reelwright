use super::{Issue, asset, check_layer, integer};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use unicode_segmentation::UnicodeSegmentation;

/// A character animation advances once per extended grapheme, including whitespace.
pub fn animation_characters(text: &str) -> impl Iterator<Item = &str> {
    text.graphemes(true)
}

struct Track<'a> {
    pointer: &'a str,
    keys: &'a [Value],
    index: usize,
    default_ease: &'a Value,
}

fn key_time(key: &Value) -> u64 {
    integer(&key["at_ms"]).unwrap_or(0)
}

fn is_prefix(parent: &str, child: &str) -> bool {
    child == parent
        || child
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn with_defaults(scene: &Value, layer: &Value, style: Option<&Value>) -> Value {
    let mut v = layer.clone();
    let Some(object) = v.as_object_mut() else {
        return v;
    };
    object.remove("keyframes");
    object.entry("opacity").or_insert(json!(1));
    let layout = &scene["layout"];
    let [x, y, width, height] = match layout["kind"].as_str() {
        Some("pip") if layout["inset"] == layer["id"] => [0.64, 0.06, 0.3, 0.3],
        Some("split") if layout["first"] == layer["id"] || layout["second"] == layer["id"] => {
            let f = layout["fraction"].as_f64().unwrap_or(0.5);
            let (offset, size) = if layout["first"] == layer["id"] {
                (0., f)
            } else {
                (f, 1. - f)
            };
            if layout["axis"] == "x" {
                [offset, 0., size, 1.]
            } else {
                [0., offset, 1., size]
            }
        }
        _ => [0., 0., 1., 1.],
    };
    let mut defaults = vec![(
        "transform",
        json!({"x":x,"y":y,"width":width,"height":height,"rotation":0,"anchor_x":0.5,"anchor_y":0.5}),
    )];
    if matches!(layer["kind"].as_str(), Some("photo" | "video")) {
        defaults.push(("crop", json!({"x":0,"y":0,"width":1,"height":1})));
    }
    if layer["kind"] == "video" {
        object.entry("speed").or_insert(json!(1));
        defaults.push(("audio", json!({"enabled":false,"gain":1})));
    }
    if layer["kind"] == "text" {
        object.entry("align").or_insert(json!("center"));
        if let Some(token) = layer["style"].as_str() {
            let color = style
                .and_then(|s| s["type"].get(token))
                .and_then(|t| t.get("color"));
            object
                .entry("color")
                .or_insert_with(|| color.cloned().unwrap_or(json!("$ink")));
        }
    }
    if let Some(mask) = object.get_mut("mask").and_then(Value::as_object_mut) {
        mask.entry("invert").or_insert(json!(false));
    }
    for (name, defaults) in defaults {
        let dest = object.entry(name).or_insert_with(|| json!({}));
        if let (Some(dest), Value::Object(values)) = (dest.as_object_mut(), defaults) {
            for (key, value) in values {
                dest.entry(key).or_insert(value);
            }
        }
    }
    v
}

fn numeric_array(value: &Value) -> bool {
    value.is_number()
        || value
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.iter().all(numeric_array))
}

fn color(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.starts_with('#') || s.starts_with('$'))
}

fn discrete(pointer: &str, value: &Value) -> bool {
    if matches!(pointer, "/asset" | "/in_ms" | "/out_ms") {
        return true;
    }
    let field = pointer.rsplit('/').next().unwrap_or("");
    !(numeric_array(value) || (matches!(field, "fill" | "color") && color(value)))
}

// CSS cubic Bézier easing. X is elapsed time and Y is progress, so
// inversion precedes sampling. The endpoints are (0,0) and (1,1).
#[derive(Clone, Copy)]
struct Curve {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

fn cubic(t: f64, a: f64, b: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
}

impl Curve {
    fn from_ease(ease: &Value) -> Self {
        let [x1, y1, x2, y2] = match ease.as_str() {
            Some("ease_in") => [0.42, 0.0, 1.0, 1.0],
            Some("ease_out") => [0.0, 0.0, 0.58, 1.0],
            Some("ease_in_out") => [0.42, 0.0, 0.58, 1.0],
            _ => ease["cubic_bezier"]
                .as_array()
                .filter(|a| a.len() == 4)
                .map(|a| std::array::from_fn(|i| a[i].as_f64().unwrap_or(0.0)))
                .unwrap_or([1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0]),
        };
        Self { x1, y1, x2, y2 }
    }

    fn parameter(self, x: f64) -> f64 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..48 {
            let mid = (lo + hi) * 0.5;
            if cubic(mid, self.x1, self.x2) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) * 0.5
    }

    fn extrema(self) -> Vec<f64> {
        // Stationary points of Y (the derivative is quadratic).
        let a = 1.0 + 3.0 * self.y1 - 3.0 * self.y2;
        let b = 2.0 * (self.y2 - 2.0 * self.y1);
        let c = self.y1;
        let mut roots = Vec::new();
        if a.abs() < 1e-15 {
            if b.abs() > 1e-15 {
                roots.push(-c / b);
            }
        } else if b * b >= 4.0 * a * c {
            let d = (b * b - 4.0 * a * c).sqrt();
            roots.extend([(-b - d) / (2.0 * a), (-b + d) / (2.0 * a)]);
        }
        roots.retain(|t| *t > 0.0 && *t < 1.0);
        roots.sort_by(f64::total_cmp);
        roots
    }

    fn slope_x(self, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * (u * u * self.x1 + 2.0 * u * t * (self.x2 - self.x1) + t * t * (1.0 - self.x2))
    }
}

pub fn easing(ease: &Value, fraction: f64) -> f64 {
    let t = fraction.clamp(0., 1.);
    match ease.as_str() {
        Some("step") => {
            if t >= 1. {
                1.
            } else {
                0.
            }
        }
        Some("linear") => t,
        _ if ease.is_null() || t == 0. || t == 1. => t,
        _ => {
            let curve = Curve::from_ease(ease);
            cubic(curve.parameter(t), curve.y1, curve.y2)
        }
    }
}

fn blend_number(from: f64, to: f64, f: f64) -> f64 {
    (1.0 - f) * from + f * to
}

fn channels(value: &Value, style: Option<&Value>) -> Option<[u8; 4]> {
    static DEFAULT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../rw-motion/looks/explainer.json"))
            .expect("bundled look")
    });
    let s = value.as_str()?;
    let resolved = if let Some(token) = s.strip_prefix('$') {
        style
            .and_then(|s| s["palette"][token].as_str())
            .or_else(|| DEFAULT["palette"][token].as_str())?
    } else {
        s
    };
    let rgb = resolved.strip_prefix('#')?;
    let mut rgba = [255_u8; 4];
    let bytes = match rgb.len() {
        6 => &mut rgba[..3],
        8 => &mut rgba[..],
        _ => return None,
    };
    hex::decode_to_slice(rgb, bytes).ok()?;
    Some(rgba)
}

// Only intermediate samples are clamped. Authored endpoints still go
// unchanged to the schema checker so an out-of-range key is reported.
fn sampled_number(pointer: &str, n: f64) -> f64 {
    let field = pointer.rsplit('/').next().unwrap_or("");
    if pointer == "/audio/gain" {
        return n.clamp(0.0, 4.0);
    }
    if pointer.starts_with("/crop/")
        || pointer.starts_with("/mask/")
        || pointer.starts_with("/points")
        || matches!(field, "opacity" | "anchor_x" | "anchor_y" | "amount")
    {
        let floor = if matches!(field, "width" | "height") {
            f64::MIN_POSITIVE
        } else {
            0.0
        };
        return n.clamp(floor, 1.0);
    }
    if pointer == "/speed" || matches!(pointer, "/transform/width" | "/transform/height") {
        return n.max(f64::MIN_POSITIVE);
    }
    if pointer.starts_with("/data/") {
        return match field {
            "count" => n.clamp(1.0, 200.0),
            "value" => n.clamp(0.0, 1e12),
            "bar" => n.clamp(0.0, 7.0),
            "decimals" => n.clamp(0.0, 2.0),
            _ => n,
        };
    }
    n
}

fn blend(pointer: &str, from: &Value, to: &Value, f: f64, integral: bool) -> Value {
    if let (Some(a), Some(b)) = (from.as_f64(), to.as_f64()) {
        let n = sampled_number(pointer, blend_number(a, b, f));
        if integral && n.is_finite() && n >= 0.0 && n <= u64::MAX as f64 {
            return json!(n.round() as u64);
        }
        return json!(n);
    }
    if let (Some(a), Some(b)) = (from.as_array(), to.as_array()) {
        if a.len() == b.len() && a.iter().all(numeric_array) && b.iter().all(numeric_array) {
            return Value::Array(
                a.iter()
                    .zip(b)
                    .map(|(a, b)| blend(pointer, a, b, f, integral))
                    .collect(),
            );
        }
    }
    // Discrete values retain their previous value until the arrival key.
    // Color endpoints are checked individually; their channel interpolation
    // cannot introduce a new palette reference.
    from.clone()
}

impl Track<'_> {
    fn ease<'a>(&'a self, key: &'a Value) -> &'a Value {
        key.get("ease").unwrap_or(self.default_ease)
    }
    fn segment(&self, time: u64) -> (&Value, Option<&Value>) {
        let after = self.keys.partition_point(|k| key_time(k) <= time);
        if after == 0 {
            return (&self.keys[0], None);
        }
        (&self.keys[after - 1], self.keys.get(after))
    }

    fn at(&self, time: u64) -> Value {
        self.at_fraction(time, 0., None)
    }

    fn at_fraction(&self, time: u64, sub_ms: f64, style: Option<&Value>) -> Value {
        let (left, right) = self.segment(time);
        let a = &left["value"];
        let Some(right) = right else { return a.clone() };
        let ease = self.ease(right);
        if (time == key_time(left) && sub_ms == 0.) || ease == "step" || discrete(self.pointer, a) {
            return a.clone();
        }
        let t =
            ((time - key_time(left)) as f64 + sub_ms) / (key_time(right) - key_time(left)) as f64;
        let f = easing(ease, t);
        let field = self.pointer.rsplit('/').next().unwrap_or("");
        if matches!(field, "fill" | "color") {
            if let (Some(a), Some(b)) = (channels(a, style), channels(&right["value"], style)) {
                let rgba: [u8; 4] = std::array::from_fn(|i| {
                    blend_number(f64::from(a[i]), f64::from(b[i]), f)
                        .round()
                        .clamp(0., 255.) as u8
                });
                return Value::String(format!("#{}", hex::encode_upper(rgba)));
            }
        }
        blend(
            self.pointer,
            a,
            &right["value"],
            f,
            matches!(field, "bar" | "decimals" | "count" | "start" | "end"),
        )
    }

    // Integrate positive playback speed between neighboring timeline events.
    // For a cubic ease, speed * dx/dt has degree five in the curve parameter.
    // Three-point Gauss quadrature is exact on each positive interval.
    fn travel(&self, from: f64, to: f64) -> f64 {
        let (left, right) = self.segment(from.floor() as u64);
        let a = left["value"].as_f64().unwrap_or(1.0);
        let elapsed = to - from;
        let Some(right) = right else {
            return elapsed * a;
        };
        if self.ease(right) == "step" {
            return elapsed * a;
        }
        let b = right["value"].as_f64().unwrap_or(a);
        let length = (key_time(right) - key_time(left)) as f64;
        let curve = Curve::from_ease(self.ease(right));
        let start = curve.parameter((from - key_time(left) as f64) / length);
        let end = curve.parameter((to - key_time(left) as f64) / length);
        let speed = |t| blend_number(a, b, cubic(t, curve.y1, curve.y2));
        let mut cuts = vec![start];
        cuts.extend(
            curve
                .extrema()
                .into_iter()
                .filter(|t| *t > start && *t < end),
        );
        cuts.push(end);
        let mut distance = 0.0;
        for edge in cuts.windows(2) {
            let (mut lo, mut hi) = (edge[0], edge[1]);
            let (v0, v1) = (speed(lo), speed(hi));
            if v0 <= 0.0 && v1 <= 0.0 {
                continue;
            }
            if v0 < 0.0 || v1 < 0.0 {
                let (mut x, mut y) = (lo, hi);
                for _ in 0..48 {
                    let m = (x + y) * 0.5;
                    if (speed(m) > 0.0) == (v0 > 0.0) {
                        x = m;
                    } else {
                        y = m;
                    }
                }
                if v0 < 0.0 {
                    lo = (x + y) * 0.5;
                } else {
                    hi = (x + y) * 0.5;
                }
            }
            let mid = (hi + lo) * 0.5;
            let half = (hi - lo) * 0.5;
            let delta = half * (3.0_f64 / 5.0).sqrt();
            let density = |t| speed(t) * curve.slope_x(t);
            distance += length
                * half
                * ((5.0 / 9.0) * (density(mid - delta) + density(mid + delta))
                    + (8.0 / 9.0) * density(mid));
        }
        distance
    }

    fn reaches_silence(&self, from: u64, to: u64) -> bool {
        let (left, right) = self.segment(from);
        let Some(right) = right else {
            return false;
        };
        if self.ease(right) == "step" {
            return false;
        }
        let (Some(a), Some(b)) = (left["value"].as_f64(), right["value"].as_f64()) else {
            return false;
        };
        let curve = Curve::from_ease(self.ease(right));
        let length = (key_time(right) - key_time(left)) as f64;
        let start = curve.parameter((from - key_time(left)) as f64 / length);
        let end = curve.parameter((to - key_time(left)) as f64 / length);
        curve.extrema().into_iter().any(|t| {
            t >= start && t < end && blend_number(a, b, cubic(t, curve.y1, curve.y2)) <= 0.0
        })
    }
}

/// Sample a validated layer at a scene-relative frame instant. The playback clock may run
/// beyond the exclusive source out-point; picture holds the preceding frame and audio ends.
pub fn frame_layer(
    scene: &Value,
    layer: &Value,
    style: Option<&Value>,
    at_ms: f64,
    duration_ms: f64,
) -> Option<(Value, f64)> {
    let start = layer["start_ms"].as_f64().unwrap_or(0.);
    let end = layer["end_ms"]
        .as_f64()
        .unwrap_or(duration_ms)
        .min(duration_ms);
    if !(at_ms >= start && at_ms < end) {
        return None;
    }
    let local = at_ms - start;
    let time = local.floor() as u64;
    let default_ease = style
        .and_then(|s| s.pointer("/motion/ease"))
        .unwrap_or(&Value::Null);
    let mut state = with_defaults(scene, layer, style);
    let mut reset: u64 = 0;
    let mut speed = None;
    let mut replaces_object = false;
    for (index, item) in layer["keyframes"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let track = Track {
            pointer: item["property"].as_str()?,
            keys: item["keys"].as_array()?,
            index,
            default_ease,
        };
        if track.keys.is_empty() {
            return None;
        }
        let value = track.at_fraction(time, local.fract(), style);
        replaces_object |= matches!(track.pointer, "/audio" | "/mask" | "/transform");
        if matches!(track.pointer, "/asset" | "/in_ms" | "/out_ms") {
            let past = track.keys.partition_point(|k| key_time(k) <= time);
            if let Some(pair) = track.keys[..past]
                .windows(2)
                .rev()
                .find(|ks| ks[0]["value"] != ks[1]["value"])
            {
                reset = reset.max(key_time(&pair[1]));
            }
        }
        *state.pointer_mut(track.pointer)? = value;
        if track.pointer == "/speed" {
            speed = Some(track);
        }
    }
    if replaces_object {
        state = with_defaults(scene, &state, style);
    }
    if let Some(path) = state.get("motion_path") {
        let t = easing(
            path.get("ease").unwrap_or(default_ease),
            local / (end - start),
        );
        let p = path["points"].as_array().filter(|p| p.len() == 4)?;
        let xy: [f64; 2] = std::array::from_fn(|axis| {
            let q = |i: usize| p[i][axis].as_f64().unwrap_or(0.);
            let u = 1. - t;
            u * u * u * q(0) + 3. * u * u * t * q(1) + 3. * u * t * t * q(2) + t * t * t * q(3)
        });
        state["transform"]["x"] = xy[0].into();
        state["transform"]["y"] = xy[1].into();
    }
    let mut position = state["in_ms"].as_f64().unwrap_or(0.);
    let mut from = reset as f64;
    if let Some(track) = speed {
        let first = track.keys.partition_point(|key| key_time(key) <= reset);
        for key in &track.keys[first..] {
            let to = key_time(key) as f64;
            if to >= local {
                break;
            }
            position += track.travel(from, to);
            from = to;
        }
        position += track.travel(from, local);
    } else {
        position += (local - from) * state["speed"].as_f64().unwrap_or(1.);
    }
    Some((state, position))
}

/// Compare authored millisecond boundaries against the exact recorded sample duration. Called
/// after generation, when the narrator's scene length and its tail are known for the first time.
pub fn check_recorded_bounds(
    scene: &Value,
    samples: u64,
    style: Option<&Value>,
    first: bool,
) -> Result<(), String> {
    let at = |ms: u64| u128::from(ms) * 48;
    let limit = u128::from(samples);
    let transition = scene.get("transition").or_else(|| {
        if first {
            None
        } else {
            style.and_then(|s| s.get("transition"))
        }
    });
    if transition
        .and_then(|t| integer(&t["duration_ms"]))
        .is_some_and(|n| at(n) > limit)
    {
        return Err("The transition extends past the recorded scene.".into());
    }
    for layer in scene["layers"].as_array().into_iter().flatten() {
        let id = layer["id"].as_str().unwrap_or("layer");
        let begin = at(integer(&layer["start_ms"]).unwrap_or(0));
        let end = integer(&layer["end_ms"]).map(at).unwrap_or(limit);
        if begin >= end || end > limit {
            return Err(format!("Layer {id} lies outside the recorded scene."));
        }
        let len = end - begin;
        let mut texts = vec![&layer["text"]];
        for track in layer["keyframes"].as_array().into_iter().flatten() {
            for key in track["keys"].as_array().into_iter().flatten() {
                if at(key_time(key)) > len {
                    return Err(format!(
                        "A key on layer {id} extends past its recorded duration."
                    ));
                }
                if track["property"] == "/text" {
                    texts.push(&key["value"]);
                }
            }
        }
        for animation in layer["text_animation"].as_array().into_iter().flatten() {
            for text in &texts {
                let text = text.as_str().unwrap_or("");
                let units = if animation["unit"] == "character" {
                    animation_characters(text).count()
                } else {
                    text.split_whitespace().count()
                };
                let span = at(integer(&animation["duration_ms"]).unwrap_or(0))
                    + (units.saturating_sub(1) as u128)
                        * at(integer(&animation["stagger_ms"]).unwrap_or(0));
                if span > len {
                    return Err(format!(
                        "The text animation on layer {id} extends past its recorded duration."
                    ));
                }
            }
        }
    }
    Ok(())
}

fn check_effects_and_text(
    layer: &Value,
    path: &str,
    duration: Option<u64>,
    index: &Value,
    issues: &mut Vec<Issue>,
) {
    if let Some(effects) = layer["effects"].as_array() {
        for (i, effect) in effects.iter().enumerate() {
            if effect["kind"] == "lut"
                && !effect["asset"]
                    .as_str()
                    .is_some_and(|id| asset(index, id, &["lut"]).is_some())
            {
                issues.push(Issue::new(
                    format!("{path}/effects/{i}/asset"),
                    "Choose an indexed CUBE file for the LUT effect.",
                ));
            }
        }
    }
    let Some(animations) = layer["text_animation"].as_array() else {
        return;
    };
    let text = layer["text"].as_str().unwrap_or("");
    let mut directions = BTreeSet::new();
    for (i, animation) in animations.iter().enumerate() {
        let location = format!("{path}/text_animation/{i}");
        if !directions.insert(animation["direction"].as_str()) {
            issues.push(Issue::new(
                format!("{location}/direction"),
                "A text layer can have one entrance and one exit.",
            ));
        }
        let units = if animation["unit"] == "character" {
            animation_characters(text).count()
        } else {
            text.split_whitespace().count()
        };
        let stagger = integer(&animation["stagger_ms"]).unwrap_or(0);
        let reveal = integer(&animation["duration_ms"]).unwrap_or(0);
        let total = u128::from(stagger) * (units.saturating_sub(1) as u128) + u128::from(reveal);
        if duration.is_some_and(|d| total > u128::from(d)) {
            issues.push(Issue::new(location,format!("This text animation needs {total} ms to display all {units} units. Shorten the stagger or extend the layer.")));
        }
    }
}

fn check_live(
    scene: &Value,
    layer: &Value,
    path: &str,
    tracks: &[Track<'_>],
    times: &BTreeSet<u64>,
    issues: &mut Vec<Issue>,
) {
    if scene["timing"]["kind"] != "live_audio" || scene["timing"]["layer_id"] != layer["id"] {
        return;
    }
    let Some(duration) = integer(&scene["timing"]["duration_ms"]) else {
        return;
    };
    if !tracks.iter().any(|t| {
        matches!(
            t.pointer,
            "/speed"
                | "/asset"
                | "/in_ms"
                | "/out_ms"
                | "/audio"
                | "/audio/enabled"
                | "/audio/gain"
        )
    }) {
        return;
    }
    let get = |key: &str| tracks.iter().find(|t| t.pointer == key);
    let field = |key: &str, t: u64| {
        get(key)
            .map(|x| x.at(t))
            .or_else(|| layer.pointer(key).cloned())
            .unwrap_or(Value::Null)
    };
    let mut boundaries = times
        .iter()
        .copied()
        .filter(|t| *t < duration)
        .collect::<Vec<_>>();
    boundaries.push(duration);
    let mut position = 0.0;
    let mut previous_source = None;
    for segment in boundaries.windows(2) {
        let (a, b) = (segment[0], segment[1]);
        let audio = field("/audio", a);
        let enabled = get("/audio/enabled")
            .map(|t| t.at(a))
            .unwrap_or_else(|| audio["enabled"].clone());
        let gain = get("/audio/gain")
            .map(|t| t.at(a))
            .unwrap_or_else(|| audio["gain"].clone());
        if enabled != true
            || gain.as_f64().unwrap_or(1.0) <= 0.0
            || get("/audio/gain").is_some_and(|track| track.reaches_silence(a, b))
        {
            issues.push(Issue::new(
                format!("{path}/audio"),
                format!("The live-audio layer must remain audible at {a} ms."),
            ));
            return;
        }
        let start = integer(&field("/in_ms", a)).unwrap_or(0);
        let end = integer(&field("/out_ms", a)).unwrap_or(0);
        let source = (field("/asset", a), start, end);
        if previous_source.as_ref() != Some(&source) {
            position = start as f64;
        }
        previous_source = Some(source);
        position += match get("/speed") {
            Some(speed) => speed.travel(a as f64, b as f64),
            None => (b - a) as f64 * layer["speed"].as_f64().unwrap_or(1.0),
        };
        if !position.is_finite() || position > end as f64 + 1e-6 {
            issues.push(Issue::new(
                format!("{path}/keyframes"),
                format!("At the animated playback speed the live source runs out before {b} ms."),
            ));
            return;
        }
    }
}

pub(super) fn check(
    scene: &Value,
    layer: &Value,
    path: &str,
    end_ms: Option<u64>,
    index: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
    issues: &mut Vec<Issue>,
) {
    let start = integer(&layer["start_ms"]).unwrap_or(0);
    let duration = integer(&layer["end_ms"])
        .or(end_ms)
        .and_then(|e| e.checked_sub(start));
    check_effects_and_text(layer, path, duration, index, issues);
    let Some(authored) = layer["keyframes"].as_array().filter(|a| !a.is_empty()) else {
        return;
    };
    let base = with_defaults(scene, layer, style);
    let mut times = BTreeSet::from([0]);
    let mut tracks = Vec::<Track<'_>>::new();
    let initial_errors = issues.len();
    for (i, track) in authored.iter().enumerate() {
        let track_path = format!("{path}/keyframes/{i}");
        let pointer = track["property"].as_str().unwrap_or("");
        let location = format!("{track_path}/property");
        if !pointer.starts_with('/')
            || pointer
                .split('~')
                .skip(1)
                .any(|part| !part.starts_with(['0', '1']))
            || [
                "/id",
                "/kind",
                "/start_ms",
                "/end_ms",
                "/motion_path",
                "/keyframes",
                "/text_animation",
            ]
            .iter()
            .any(|s| is_prefix(s, pointer))
        {
            issues.push(Issue::new(location,"Choose a layer property to animate. Identity, timing and animation instructions are structural."));
            continue;
        }
        let Some(initial) = base.pointer(pointer) else {
            issues.push(Issue::new(
                location,
                "This property does not exist on the layer and has no default.",
            ));
            continue;
        };
        if tracks
            .iter()
            .any(|t| is_prefix(pointer, t.pointer) || is_prefix(t.pointer, pointer))
        {
            issues.push(Issue::new(
                location,
                "Two animation tracks cannot control the same property or its parent.",
            ));
            continue;
        }
        if layer.get("motion_path").is_some()
            && ["/transform/x", "/transform/y"]
                .iter()
                .any(|s| is_prefix(pointer, s))
        {
            issues.push(Issue::new(
                location,
                "The motion path already controls the layer's position.",
            ));
            continue;
        }
        let Some(keys) = track["keys"].as_array().filter(|a| !a.is_empty()) else {
            continue;
        };
        let mut previous = None;
        for (j, key) in keys.iter().enumerate() {
            if integer(&key["at_ms"]).is_none() {
                issues.push(Issue::new(
                    format!("{track_path}/keys/{j}/at_ms"),
                    "Choose a time within the supported millisecond range.",
                ));
                continue;
            }
            let at = key_time(key);
            let key_path = format!("{track_path}/keys/{j}");
            if previous.is_some_and(|prev| at <= prev) || duration.is_some_and(|d| at > d) {
                issues.push(Issue::new(
                    format!("{key_path}/at_ms"),
                    "Key times must increase and fit within the visible layer duration.",
                ));
            }
            if discrete(pointer, initial) && key.get("ease").is_some() && key["ease"] != "step" {
                issues.push(Issue::new(
                    format!("{key_path}/ease"),
                    "Use step easing for a discrete property or source trim.",
                ));
            }
            previous = Some(at);
            times.insert(at);
        }
        tracks.push(Track {
            pointer,
            keys,
            index: i,
            default_ease: style
                .and_then(|s| s.pointer("/motion/ease"))
                .unwrap_or(&Value::Null),
        });
    }
    if issues.len() != initial_errors || tracks.is_empty() {
        return;
    }

    // A modest input can request expensive repeated evaluation (for example a
    // long text layer with thousands of distinct key times). Charge the static
    // layer and the largest replacement per parallel track once per instant.
    let mut bytes_per_state = base.to_string().len();
    for track in &tracks {
        let max_value_bytes = track
            .keys
            .iter()
            .map(|key| key["value"].to_string().len())
            .max()
            .unwrap_or(0);
        bytes_per_state = bytes_per_state.saturating_add(128 + max_value_bytes);
    }
    if bytes_per_state.saturating_mul(times.len()) > 64 * 1024 * 1024 {
        issues.push(Issue::new(format!("{path}/keyframes"),"This layer exceeds the animation validation budget. Split the layer or reduce distinct key times."));
        return;
    }

    // Apply all tracks at the same instant before checking references. An
    // asset switch can change the trim at the very same key.
    for &time in &times {
        let mut state = base.clone();
        for track in &tracks {
            if let Some(dest) = state.pointer_mut(track.pointer) {
                *dest = track.at(time);
            }
        }
        let mut failures = crate::scene_schema::check_layer(&state);
        if failures.is_empty() {
            check_layer(
                scene,
                &state,
                "",
                end_ms,
                index,
                style,
                brand,
                &mut failures,
            );
            check_effects_and_text(&state, "", duration, index, &mut failures);
        }
        for failure in failures {
            let track = tracks
                .iter()
                .find(|t| {
                    is_prefix(t.pointer, &failure.path) || is_prefix(&failure.path, t.pointer)
                })
                .or_else(|| {
                    tracks
                        .iter()
                        .find(|t| t.keys.iter().any(|k| key_time(k) == time))
                })
                .unwrap_or(&tracks[0]);
            let key = track
                .keys
                .partition_point(|k| key_time(k) <= time)
                .saturating_sub(1);
            let issue = Issue::new(
                format!("{path}/keyframes/{}/keys/{key}/value", track.index),
                format!("At {time} ms, {}: {}", failure.path, failure.message),
            );
            issues.push(issue);
        }
        // One complete set of simultaneous bad values is enough to guide the
        // edit. Repeating each earlier bad value at every later key would
        // produce a quadratic response.
        if issues.len() != initial_errors {
            return;
        }
    }
    if issues.len() == initial_errors {
        check_live(scene, &base, path, &tracks, &times, issues);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_frame_clock_honors_trim_resets_and_layer_window() {
        let scene = json!({"layout":{"kind":"pip","base":"back","inset":"clip"}});
        let clip = json!({"kind":"video","id":"clip","asset":"a","in_ms":40,"out_ms":2020,"start_ms":10,"end_ms":1010,
        "transform":{"x":0.2},"keyframes":[
            {"property":"/speed","keys":[{"at_ms":0,"value":1},{"at_ms":1000,"value":3}]},
            {"property":"/asset","keys":[{"at_ms":0,"value":"a"},{"at_ms":500,"value":"b","ease":"step"}]}
        ]});
        assert!(frame_layer(&scene, &clip, None, 9.99, 1500.).is_none());
        assert!(frame_layer(&scene, &clip, None, 1010., 1500.).is_none());
        let (state, position) = frame_layer(&scene, &clip, None, 760.5, 1500.).unwrap();
        let expected = 40. + 250.5 + (750.5_f64.powi(2) - 500_f64.powi(2)) / 1000.;
        assert!((position - expected).abs() < 1e-6, "{position} {expected}");
        assert_eq!(state["asset"], "b");
        assert_eq!(state["transform"]["x"], 0.2);
        assert_eq!(state["transform"]["width"], 0.30);
    }

    #[test]
    fn interpolates_rgba_motion_path_and_split_geometry() {
        let scene = json!({"layout":{"kind":"split","axis":"y","first":"mark","second":"end","fraction":0.4}});
        let mut layer = json!({"id":"mark","kind":"shape","shape":"rect","fill":"$hot",
            "keyframes":[{"property":"/fill","keys":[{"at_ms":0,"value":"$hot"},{"at_ms":100,"value":"#0000FF"}]}],
            "motion_path":{"points":[[0.,0.],[0.,1.],[1.,1.],[1.,0.]]}});
        let style = json!({"palette":{"hot":"#FF000080"}});
        let state = frame_layer(&scene, &layer, Some(&style), 50., 100.)
            .unwrap()
            .0;
        assert_eq!(state["fill"], "#800080C0");
        assert_eq!(state["transform"]["x"], 0.5);
        assert_eq!(state["transform"]["y"], 0.75);
        assert_eq!(state["transform"]["height"], 0.4);
        layer.as_object_mut().unwrap().remove("motion_path");
        layer["id"] = "end".into();
        let state = frame_layer(&scene, &layer, Some(&style), 0., 100.)
            .unwrap()
            .0;
        assert_eq!(state["transform"]["y"], 0.4);
        assert_eq!(state["transform"]["height"], 0.6);
        assert!(easing(&json!("ease_in"), 0.5) < 0.5);
        assert_eq!(easing(&json!("step"), 0.5), 0.);
    }

    #[test]
    fn live_span_integrates_speed_and_restarts_on_an_asset_switch() {
        let id = "a".repeat(64);
        let other = "b".repeat(64);
        let index = json!({"assets":[{"id":id,"kind":"video","duration_ms":4000,"has_audio":true},
            {"id":other,"kind":"video","duration_ms":4000,"has_audio":true}]});
        let scene = json!({"timing":{"kind":"live_audio","duration_ms":1000,"layer_id":"clip"}});
        let mut clip = json!({"kind":"video","id":"clip","asset":id,"in_ms":0,"out_ms":1500,
            "audio":{"enabled":true},"keyframes":[{"property":"/speed","keys":[{"at_ms":0,"value":1},{"at_ms":1000,"value":2}]}]});
        let validate = |layer: &Value| {
            let mut issues = Vec::new();
            check(
                &scene,
                layer,
                "/clip",
                Some(1000),
                &index,
                None,
                None,
                &mut issues,
            );
            issues
        };
        assert!(validate(&clip).is_empty());
        clip["out_ms"] = json!(1499);
        assert!(
            validate(&clip)
                .iter()
                .any(|e| e.message.contains("runs out"))
        );
        clip["keyframes"].as_array_mut().unwrap().push(json!({"property":"/asset","keys":[{"at_ms":0,"value":id},{"at_ms":500,"value":other}]}));
        assert!(validate(&clip).is_empty());
    }

    #[test]
    fn text_stagger_uses_graphemes_and_checks_effect_references() {
        let index = json!({"assets":[]});
        let scene = json!({"timing":{"kind":"silent","duration_ms":100}});
        let mut layer = json!({"kind":"text","id":"headline","style":"title","text":"a\u{301}",
            "text_animation":[{"unit":"character","direction":"in","duration_ms":100,"stagger_ms":30,"from":{"opacity":0},"to":{"opacity":1}}]});
        let mut issues = Vec::new();
        check(
            &scene,
            &layer,
            "/headline",
            Some(100),
            &index,
            None,
            None,
            &mut issues,
        );
        assert!(issues.is_empty());
        layer["effects"] = json!([{"kind":"lut","amount":1,"asset":"f".repeat(64)}]);
        check(
            &scene,
            &layer,
            "/headline",
            Some(100),
            &index,
            None,
            None,
            &mut issues,
        );
        assert_eq!(issues[0].path, "/headline/effects/0/asset");
    }
}
