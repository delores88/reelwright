//! A pending first draft (0.3, docs/CONTRACT-0.3.md "First draft and
//! approval") as Script review shows it. A new v2 film has no script.json
//! until the draft is approved: the writer's envelope waits in the film
//! engine, read here through `rw_core::draft::inspect_review`, the same
//! checked envelope `rw film review PROJECT --stage script` prints and the
//! second opinion reads. Each scene's layers are said in plain words (no
//! engine ids, no JSON); approval sends the engine's `draft_revision` back
//! unchanged (`rw edit approve_stage --args {"stage":"script","draft_revision":REV}`).
use crate::{
    Result, StudioError,
    script::{self, ReviewLine, ReviewScene},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

/// What the review says about a pending draft besides its scenes.
#[derive(Debug, Clone, Serialize)]
pub struct Draft {
    /// The engine's `draft_revision`, passed back unchanged on approval.
    pub revision: String,
    /// The film's shape in words, e.g. "Landscape 16:9".
    pub shape: String,
    /// The look the writer proposed, when it proposed one.
    pub style: Option<String>,
    /// The brand the writer proposed, when it proposed one.
    pub brand: Option<String>,
}

/// The `--args` of `rw edit approve_stage` for a pending draft: the reviewed
/// draft revision, exactly as the engine reported it.
pub fn approval_args(draft_revision: &str) -> Result<Value> {
    if draft_revision.len() != 64 || !draft_revision.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(StudioError::refused("That is not a draft revision the film engine reported."));
    }
    Ok(json!({"stage":"script","draft_revision":draft_revision}))
}

/// The film shapes rw-core makes, named as the tool tray names them.
pub fn shape(ratio: &str) -> String {
    match ratio {
        "16:9" => "Landscape 16:9".into(),
        "9:16" => "Vertical 9:16".into(),
        "1:1" => "Square 1:1".into(),
        "4:5" => "Portrait 4:5".into(),
        other => other.into(),
    }
}

/// The draft's revision, shape, look and brand from the engine's review envelope.
pub fn draft(envelope: &Value) -> Option<Draft> {
    let revision = envelope["draft_revision"].as_str()?.to_owned();
    let d = &envelope["draft"];
    let named = |v: &Value| v["name"].as_str().or_else(|| v["id"].as_str()).filter(|s| !s.trim().is_empty()).map(str::to_owned);
    Some(Draft { revision, shape: shape(d["aspect_ratio"].as_str().unwrap_or("16:9")), style: named(&d["style"]), brand: named(&d["brand"]) })
}

/// Minutes and seconds of a source time: 2000 ms is "0:02", 2500 ms "0:02.5".
pub fn clock(ms: u64) -> String {
    let (s, tenths) = (ms / 1000, (ms % 1000) / 100);
    if tenths == 0 { format!("{}:{:02}", s / 60, s % 60) } else { format!("{}:{:02}.{tenths}", s / 60, s % 60) }
}

fn quoted(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 80 { format!("“{}…”", t.chars().take(79).collect::<String>().trim_end()) } else { format!("“{t}”") }
}

/// The file an asset id names in the film's asset index, by its own name.
fn asset_name(assets: &Value, id: Option<&str>) -> Option<String> {
    let id = id?;
    let row = assets["assets"].as_array()?.iter().find(|a| a["id"] == id)?;
    Some(row["file"].as_str()?.rsplit(['/', '\\']).next()?.to_owned())
}

/// Where a box sits on the frame: "top left", "bottom right", "center" ...
fn place(t: &Value) -> Option<&'static str> {
    let f = |k: &str, d: f64| t[k].as_f64().unwrap_or(d);
    let (x, y, w, h) = (f("x", 0.0), f("y", 0.0), f("width", 1.0), f("height", 1.0));
    if w >= 0.95 && h >= 0.95 {
        return None;
    }
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let col = if cx < 0.34 { 0 } else if cx > 0.66 { 2 } else { 1 };
    let row = if cy < 0.34 { 0 } else if cy > 0.66 { 2 } else { 1 };
    Some(
        [
            ["top left", "top", "top right"],
            ["left", "center", "right"],
            ["bottom left", "bottom", "bottom right"],
        ][row][col],
    )
}

/// How a layer moves, from its keyframes and motion path, in a few words.
fn motion(layer: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let tracks = layer["keyframes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let ends = |prop: &str| {
        tracks.iter().find(|t| t["property"] == prop).and_then(|t| {
            let keys = t["keys"].as_array()?;
            let (a, b) = (keys.first()?, keys.last()?);
            Some((a["value"].as_f64()?, b["value"].as_f64()?, b["at_ms"].as_u64()?.saturating_sub(a["at_ms"].as_u64()?)))
        })
    };
    // Zoom: a box that grows, or a crop that tightens, pushes in.
    let zoom = ends("/transform/width").or_else(|| ends("/transform/height")).map(|(a, b, ms)| (b > a, ms)).or_else(|| ends("/crop/width").or_else(|| ends("/crop/height")).map(|(a, b, ms)| (b < a, ms)));
    if let Some((inward, ms)) = zoom {
        let slow = if ms >= 3000 { "slow " } else { "" };
        out.push(format!("{slow}{}", if inward { "push in" } else { "pull out" }));
    }
    let moves = layer["motion_path"].is_object() || ["/transform/x", "/transform/y", "/crop/x", "/crop/y"].iter().any(|p| ends(*p).is_some_and(|(a, b, _)| a != b));
    if moves {
        out.push("moves across".into());
    }
    if let Some((a, b, _)) = ends("/opacity") {
        out.push(if b > a { "fades in" } else { "fades out" }.into());
    }
    let known = ["/transform/width", "/transform/height", "/crop/width", "/crop/height", "/transform/x", "/transform/y", "/crop/x", "/crop/y", "/opacity"];
    if out.is_empty() && tracks.iter().any(|t| !known.contains(&t["property"].as_str().unwrap_or(""))) {
        out.push("animated".into());
    }
    if let Some(effects) = layer["effects"].as_array().filter(|e| !e.is_empty()) {
        let names: Vec<String> = effects
            .iter()
            .filter_map(|e| e["kind"].as_str())
            .map(|k| if k == "lut" { "a color look".to_owned() } else { k.replace('_', " ") })
            .collect();
        out.push(format!("with {}", names.join(", ")));
    }
    out
}

/// One layer in plain words, e.g. "Video: shop-arrival.mp4 0:02–0:07, slow push in".
pub fn layer_words(layer: &Value, assets: &Value) -> String {
    let file = || asset_name(assets, layer["asset"].as_str());
    let mut head = match layer["kind"].as_str().unwrap_or("") {
        "video" => {
            let mut s = format!("Video: {}", file().unwrap_or_else(|| "a clip".into()));
            if let (Some(a), Some(b)) = (layer["in_ms"].as_u64(), layer["out_ms"].as_u64()) {
                s.push_str(&format!(" {}–{}", clock(a), clock(b)));
            }
            if let Some(speed) = layer["speed"].as_f64().filter(|v| (*v - 1.0).abs() > f64::EPSILON) {
                s.push_str(&format!(" at {speed}× speed"));
            }
            if layer.pointer("/audio/enabled") == Some(&Value::Bool(true)) {
                s.push_str(" with its sound");
            }
            s
        }
        "photo" => format!("Photo: {}", file().unwrap_or_else(|| "a picture".into())),
        "text" => {
            let mut s = format!("Text: {}", quoted(layer["text"].as_str().unwrap_or("")));
            let units: Vec<&str> = layer["text_animation"].as_array().into_iter().flatten().filter_map(|a| a["unit"].as_str()).collect();
            if units.contains(&"word") {
                s.push_str(" animated per word");
            } else if units.contains(&"character") {
                s.push_str(" animated per letter");
            }
            s
        }
        "shape" => match layer["shape"].as_str() {
            Some("ellipse") => "Shape: ellipse".into(),
            Some("path") => "Shape: drawn outline".into(),
            _ if place(&layer["transform"]).is_none() => "Backdrop".into(),
            _ => "Shape: rectangle".into(),
        },
        "chart" => match layer["chart"].as_str() {
            Some("bar_chart") => "Chart: bars".into(),
            Some("units_stack") => "Chart: stacked units".into(),
            _ => "Chart".into(),
        },
        "logo" => match layer["source"].as_str() {
            Some("asset") => format!("Logo: {}", file().unwrap_or_else(|| "a logo file".into())),
            _ => "Logo".into(),
        },
        _ => "Layer".into(),
    };
    if matches!(layer["kind"].as_str(), Some("video" | "photo" | "logo")) {
        if let Some(p) = place(&layer["transform"]) {
            head.push(' ');
            head.push_str(p);
        }
    }
    let m = motion(layer);
    if m.is_empty() { head } else { format!("{head}, {}", m.join(", ")) }
}

/// One draft scene as a review row: its spoken lines, its layers in words, and how long it runs.
pub fn scene(index: usize, scene: &Value, assets: &Value) -> ReviewScene {
    let layers = scene["layers"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut words: Vec<String> = Vec::new();
    match scene.pointer("/layout/kind").and_then(Value::as_str) {
        Some("pip") => words.push("Picture in picture".into()),
        Some("split") => words.push("Split screen".into()),
        _ => {}
    }
    words.extend(layers.iter().map(|l| layer_words(l, assets)));
    let texts: Vec<String> = layers.iter().filter(|l| l["kind"] == "text").filter_map(|l| l["text"].as_str()).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    let narration: Vec<&str> = scene["narration"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let lines: Vec<ReviewLine> = narration
        .iter()
        .enumerate()
        .map(|(k, text)| ReviewLine {
            id: scene["sentence_ids"].get(k).and_then(Value::as_str).map(str::to_owned),
            text: (*text).to_owned(),
            words: script::words(text),
            seconds: script::estimate_line(text),
            estimated: true,
            was: None,
        })
        .collect();
    let timing = &scene["timing"];
    let fixed = timing["duration_ms"].as_u64().map(|ms| ms as f64 / 1000.0);
    let (seconds, estimated) = match fixed {
        Some(s) => (s, false),
        None => (script::scene_seconds(&narration), true),
    };
    ReviewScene {
        id: scene["id"].as_str().unwrap_or_default().to_owned(),
        template: String::new(),
        name: texts.first().cloned().unwrap_or_else(|| format!("Scene {}", index + 1)),
        on_screen: texts,
        seconds,
        estimated,
        rendered: false,
        lines,
        layers: words,
        timing: Some(
            match timing["kind"].as_str() {
                Some("narration") => "Narrated",
                Some("live_audio") => "Live sound",
                _ => "Silent",
            }
            .into(),
        ),
    }
}

/// The review of a pending draft: the envelope's scenes, with the film's asset index for file names.
pub fn review(dir: &Path, envelope: &Value, mut gate: script::Gate) -> Option<script::ScriptReview> {
    let draft = draft(envelope)?;
    let assets = script::read_json(&dir.join("asset-index.json")).unwrap_or(Value::Null);
    let doc = envelope.pointer("/draft/script").unwrap_or(&Value::Null);
    let scenes: Vec<ReviewScene> = doc["scenes"].as_array().into_iter().flatten().enumerate().map(|(i, s)| scene(i, s, &assets)).collect();
    gate.state = "draft";
    gate.script_done = true;
    gate.brief_changed = false;
    if let Some(p) = envelope.pointer("/writer/provider").and_then(Value::as_str) {
        gate.provider = Some(p.to_owned());
    }
    Some(script::ScriptReview {
        reviewed_script_sha256: None,
        path: crate::library::display(dir),
        title: doc["title"].as_str().map(str::to_owned),
        words: scenes.iter().flat_map(|s| &s.lines).map(|l| l.words).sum(),
        seconds: scenes.iter().map(|s| s.seconds).sum(),
        estimated: scenes.iter().any(|s| s.estimated),
        changes: 0,
        baseline: "draft",
        gate,
        scenes,
        draft: Some(draft),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REV: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn approval_sends_the_reviewed_draft_revision_as_one_args_value() {
        assert_eq!(approval_args(REV).unwrap(), json!({"stage":"script","draft_revision":REV}));
        assert_eq!(approval_args(REV).unwrap().to_string(), format!(r#"{{"draft_revision":"{REV}","stage":"script"}}"#));
        for bad in [String::new(), "abc".into(), REV[1..].to_owned(), format!("{}g", &REV[1..]), format!("{REV} ")] {
            assert!(approval_args(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn layers_read_in_plain_words_without_ids_or_json() {
        let assets = json!({"version":1,"assets":[{"id":REV,"kind":"video","file":"assets/shop-arrival.mp4"}]});
        let video = json!({"id":"clip","kind":"video","asset":REV,"in_ms":2000,"out_ms":7000,
            "keyframes":[{"property":"/transform/width","keys":[{"at_ms":0,"value":1.0},{"at_ms":5000,"value":1.15}]}]});
        assert_eq!(layer_words(&video, &assets), "Video: shop-arrival.mp4 0:02–0:07, slow push in");
        let text = json!({"id":"headline","kind":"text","text":"Every line counts","style":"title",
            "text_animation":[{"unit":"word","direction":"in","stagger_ms":90,"duration_ms":150,"from":{"opacity":0},"to":{"opacity":1}}]});
        assert_eq!(layer_words(&text, &assets), "Text: “Every line counts” animated per word");
        let logo = json!({"id":"mark","kind":"logo","source":"brand","transform":{"x":0.82,"y":0.82,"width":0.12,"height":0.1}});
        assert_eq!(layer_words(&logo, &assets), "Logo bottom right");
        let back = json!({"id":"back","kind":"shape","shape":"rect","fill":"#132538","effects":[{"kind":"grain","amount":0.1}]});
        assert_eq!(layer_words(&back, &assets), "Backdrop, with grain");
        assert_eq!(clock(62_500), "1:02.5");
        for words in [layer_words(&video, &assets), layer_words(&back, &assets)] {
            assert!(!words.contains(REV) && !words.contains('{') && !words.contains("clip") && !words.contains("#13"), "{words}");
        }
    }

    #[test]
    fn a_pending_v2_draft_is_the_script_review_until_it_is_approved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("brief.md"), "A short opening.").unwrap();
        let mut project = rw_core::project::Project::open(root).unwrap();
        let base = rw_core::draft::base_revision(&project).unwrap();
        let draft = json!({"script":{"version":2,"title":"Opening hours","scenes":[{"id":"opening",
            "timing":{"kind":"silent","duration_ms":2400},"layers":[{"id":"back","kind":"shape","shape":"rect","fill":"#132538"},
            {"id":"headline","kind":"text","text":"Doors open at nine","style":"title",
             "transform":{"x":0.08,"y":0.1,"width":0.84,"height":0.8},
             "text_animation":[{"unit":"word","direction":"in","stagger_ms":90,"duration_ms":150,"from":{"opacity":0},"to":{"opacity":1},"ease":"ease_out"}]}]}]},
            "aspect_ratio":"9:16","style":null,"brand":null});
        std::fs::create_dir(root.join("handoffs")).unwrap();
        let handoff = root.join("handoffs/draft-1.json");
        rw_core::project::write(&handoff, &json!({"draft":draft,"base_revision":base,"brief_sha256":script::file_sha256(&root.join("brief.md")).unwrap()})).unwrap();
        let receipt = rw_core::draft::receive(
            &mut project,
            &json!({"provider":"codex","draft_file":"handoffs/draft-1.json","draft_sha256":script::file_sha256(&handoff).unwrap()}),
        )
        .unwrap();
        drop(project);
        assert!(!root.join("script.json").exists());
        let r = script::review_dir(root).unwrap();
        let d = r.draft.as_ref().unwrap();
        assert_eq!(d.revision, receipt["draft_revision"].as_str().unwrap());
        assert_eq!((d.shape.as_str(), d.style.as_deref(), d.brand.as_deref()), ("Vertical 9:16", None, None));
        assert_eq!((r.gate.state, r.gate.script_done, r.gate.provider.as_deref()), ("draft", true, Some("codex")));
        assert_eq!(r.title.as_deref(), Some("Opening hours"));
        assert_eq!(r.reviewed_script_sha256, None);
        let s = &r.scenes[0];
        assert_eq!((s.name.as_str(), s.seconds, s.estimated, s.timing.as_deref()), ("Doors open at nine", 2.4, false, Some("Silent")));
        assert_eq!(s.layers, ["Backdrop", "Text: “Doors open at nine” animated per word"]);
        approval_args(&d.revision).unwrap();
    }
}
