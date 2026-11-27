//! Transfer a single scene with immutable, flat resources. The worker rebuilds
//! the scene's local render identity and runs the normal Skia/FFmpeg compositor.
use super::*;
use crate::caption_track::Cue;
use rw_core::scenes::PlanDirectory;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek, Write},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    asset: String,
    name: String,
    size: u64,
    sha256: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Line {
    id: String,
    start_sample: u64,
    end_sample: u64,
    start_ms: u64,
    end_ms: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    scene: Value,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
    duration_ms: u64,
    start_sample: u64,
    end_sample: u64,
    sentences: Vec<Line>,
    style: Value,
    brand: Option<Value>,
    rows: Vec<Value>,
    inputs: Vec<Input>,
    brand_logo: Option<String>,
    incoming: Option<String>,
    previous_input_hash: Option<String>,
    motion_sha256: String,
    ffmpeg_sha256: String,
    input_hash: String,
    captions: Option<Vec<Cue>>,
}

fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn matches_kind(name: &str, kind: &str) -> bool {
    let actual = rw_core::assets::source_kind(name);
    actual == kind || (kind == "logo" && actual == "photo")
}
fn empty_output(path: &Path) -> Result<PlanDirectory> {
    let dir = PlanDirectory::open(path, true)?;
    ensure!(
        fs::read_dir(dir.path())?.next().is_none(),
        "Choose an empty output directory for this render job."
    );
    Ok(dir)
}

fn write_new(dir: &PlanDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    let mut f = File::options()
        .write(true)
        .create_new(true)
        .open(dir.path().join(name))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

fn copy_input(
    dir: &PlanDirectory,
    inputs: &mut BTreeMap<String, Input>,
    asset: &str,
    source: &Path,
    kind: &str,
) -> Result<String> {
    ensure!(hash(asset), "Invalid asset ID.");
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .context("Missing asset extension.")?
        .to_ascii_lowercase();
    let name = format!("{asset}.{ext}");
    ensure!(matches_kind(&name, kind), "Unsupported {kind} extension.");
    if !inputs.contains_key(&name) {
        let (mut file, actual) = project::pin_hashed(source)?;
        ensure!(actual == asset, "The asset changed during packaging.");
        file.rewind()?;
        let mut target = File::options()
            .write(true)
            .create_new(true)
            .open(dir.path().join(&name))?;
        let size = std::io::copy(&mut file, &mut target)?;
        target.sync_all()?;
        inputs.insert(
            name.clone(),
            Input {
                asset: actual.clone(),
                name: name.clone(),
                size,
                sha256: actual,
            },
        );
    }
    Ok(name)
}

fn field_can_equal(layer: &Value, field: &str, value: &str) -> bool {
    layer[field] == value
        || layer["keyframes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|track| {
                track["property"].as_str().and_then(|p| p.strip_prefix('/')) == Some(field)
                    && track["keys"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|key| key["value"] == value)
            })
}

fn has_asset(value: &Value, id: &str) -> bool {
    match value {
        Value::Object(fields) => {
            fields.get("asset").is_some_and(|asset| asset == id)
                || fields.values().any(|v| has_asset(v, id))
        }
        Value::Array(items) => items.iter().any(|v| has_asset(v, id)),
        _ => false,
    }
}

fn needs_file(scene: &Value, style: &Value, burn: bool, id: &str, kind: &str) -> bool {
    let layers = scene["layers"].as_array().into_iter().flatten();
    match kind {
        "font" => style["type"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(token, entry)| {
                entry["font"]["asset"] == id
                    && ((burn && style["captions"]["style"] == *token)
                        || layers.clone().any(|layer| match layer["kind"].as_str() {
                            Some("text") => field_can_equal(layer, "style", token),
                            Some("chart") => matches!(token.as_str(), "title" | "body"),
                            _ => false,
                        }))
            }),
        "lut" => {
            has_asset(&style["effects"], id)
                || layers.clone().any(|layer| {
                    has_asset(&layer["effects"], id)
                        || layer["keyframes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|k| {
                                k["property"]
                                    .as_str()
                                    .is_some_and(|p| p == "/effects" || p.starts_with("/effects/"))
                                    && k["keys"].as_array().into_iter().flatten().any(|key| {
                                        key["value"] == id || has_asset(&key["value"], id)
                                    })
                            })
                })
        }
        "video" | "photo" | "logo" => layers
            .clone()
            .any(|l| l["kind"] == kind && field_can_equal(l, "asset", id)),
        _ => false,
    }
}

pub(super) fn uses_brand(scene: &Value) -> bool {
    scene["layers"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|l| l["kind"] == "logo" && field_can_equal(l, "source", "brand"))
    })
}

/// Output staging is fresh for each job. A failed export has no manifest.
pub fn export_plan(
    project_dir: &Path,
    id: &str,
    width: u32,
    height: u32,
    fps: u32,
    ffmpeg: &Path,
    output: &Path,
    burn: bool,
    cpu: bool,
    expected_design: Option<&str>,
) -> Result<Value> {
    crate::film::valid_canvas(width, height, fps)?;
    let mut all = plans(project_dir, width, height, fps, Some(ffmpeg))?;
    let index = all
        .iter()
        .position(|p| p.id == id)
        .context("Unknown composition scene.")?;
    let previous = index.checked_sub(1).map(|i| all[i].input_hash.clone());
    if burn {
        crate::captions::attach(project_dir, &mut all, fps)?;
    }
    let entry = &all[index];
    let Picture::Layers(plan) = &entry.picture else {
        anyhow::bail!("Choose a layered scene.");
    };
    reviewed_design(
        &plan.inputs,
        crate::film::canvas_format(width, height)?.aspect_ratio,
        expected_design,
    )?;
    let scene = &plan.inputs.script["scenes"][index];
    let directory = empty_output(output)?;
    let mut inventory = BTreeMap::new();
    let mut rows = plan.inputs.transport_rows(scene);
    for row in &mut rows {
        let asset = row["id"].as_str().context("Missing asset id.")?;
        let kind = row["kind"].as_str().context("Missing asset role.")?;
        if needs_file(
            scene,
            &plan.inputs.style,
            !entry.captions.is_empty(),
            asset,
            kind,
        ) {
            row["file"] = json!(copy_input(
                &directory,
                &mut inventory,
                asset,
                plan.inputs.path(asset, kind)?,
                kind
            )?);
        }
    }
    let brand_logo = if uses_brand(scene) {
        let logo = plan.inputs.brand_logo()?;
        Some(copy_input(
            &directory,
            &mut inventory,
            &project::file_hash(logo)?,
            logo,
            "logo",
        )?)
    } else {
        None
    };
    let blended = transition(&plan.inputs, index).is_some();
    let incoming = if blended {
        let previous = &all[index - 1];
        let Picture::Layers(prior) = &previous.picture else {
            unreachable!()
        };
        let mut gpu = if cpu {
            crate::Gpu::new(crate::Backend::Cpu)?
        } else {
            crate::Gpu::auto(None).0
        };
        let mut surface = gpu.surface(width as i32, height as i32)?;
        Renderer::new(prior, ffmpeg, width, height, fps)?
            .draw(&mut surface, previous.frames - 1)?;
        gpu.flush_sync();
        let mut bytes = vec![0u8; width as usize * height as usize * 4];
        crate::gpu::read_rgba(&mut surface, &mut bytes)?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let name = format!("{digest}.rgba");
        write_new(&directory, &name, &bytes)?;
        inventory.insert(
            name.clone(),
            Input {
                asset: digest.clone(),
                name: name.clone(),
                size: bytes.len() as u64,
                sha256: digest,
            },
        );
        Some(name)
    } else {
        None
    };
    let (start, end) = bounds(&plan.schedule, index);
    let lines = plan.schedule["scenes"][index]
        .pointer("/narration/lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|l| -> Result<Line> {
            let a = l["start_sample"]
                .as_u64()
                .context("Missing recorded start.")?;
            let b = l["end_sample"].as_u64().context("Missing recorded end.")?;
            Ok(Line {
                id: l["id"].as_str().context("Missing sentence id.")?.into(),
                start_sample: a,
                end_sample: b,
                start_ms: a / 48,
                end_ms: b / 48,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let d = Document {
        version: 2,
        scene: scene.clone(),
        width,
        height,
        fps,
        frames: entry.frames,
        duration_ms: (end - start).div_ceil(48),
        start_sample: start,
        end_sample: end,
        sentences: lines,
        style: plan.inputs.style.clone(),
        brand: picture_brand(scene, plan.inputs.brand.as_ref()),
        rows,
        inputs: inventory.into_values().collect(),
        brand_logo,
        incoming,
        previous_input_hash: if blended { previous } else { None },
        motion_sha256: project::file_hash(&std::env::current_exe()?)?,
        ffmpeg_sha256: project::file_hash(ffmpeg)?,
        input_hash: entry.input_hash.clone(),
        captions: if burn {
            Some(serde_json::from_value(json!(entry.captions))?)
        } else {
            None
        },
    };
    let data = serde_json::to_vec(&d)?;
    ensure!(
        data.len() <= 2 * 1024 * 1024,
        "The scene plan exceeds 2 MiB."
    );
    let plan_sha256 = format!("{:x}", Sha256::digest(&data));
    plan.inputs.verify_documents()?;
    write_new(&directory, "plan.json", &data)?;
    Ok(
        json!({"ok":true,"scene":id,"input_hash":d.input_hash,"frames":d.frames,"inputs":d.inputs,"plan_sha256":plan_sha256}),
    )
}

fn inventory(dir: &PlanDirectory, d: &Document) -> Result<Vec<File>> {
    let mut names = BTreeSet::from(["plan.json".to_owned()]);
    let mut pins = Vec::new();
    for item in &d.inputs {
        let (base, ext) = item.name.split_once('.').context("Invalid input name.")?;
        ensure!(
            hash(base)
                && base == item.asset
                && base == item.sha256
                && ext.len() <= 8
                && !ext.is_empty()
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && names.insert(item.name.clone()),
            "Invalid or repeated plan input."
        );
        let (file, actual) = dir.pin(&item.name)?;
        ensure!(
            file.metadata()?.len() == item.size && actual == item.sha256,
            "Transferred input changed."
        );
        pins.push(file);
    }
    let actual = fs::read_dir(dir.path())?
        .map(|v| -> Result<_> {
            Ok(v?
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid file name."))?)
        })
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(
        names == actual,
        "Transfer contains unexpected or missing files."
    );
    let mut used = BTreeSet::from(["plan.json".to_owned()]);
    for row in &d.rows {
        let fields = row.as_object().context("Supply an asset row.")?;
        ensure!(
            fields.keys().all(|k| matches!(
                k.as_str(),
                "id" | "kind"
                    | "width"
                    | "height"
                    | "rotation"
                    | "fps"
                    | "duration_ms"
                    | "has_audio"
                    | "file"
            )),
            "Unknown asset metadata field."
        );
        let id = row["id"]
            .as_str()
            .filter(|v| hash(v))
            .context("Invalid asset hash.")?;
        let kind = row["kind"].as_str().context("Missing resource role.")?;
        let file = row
            .get("file")
            .map(|v| v.as_str().context("Invalid resource file."))
            .transpose()?;
        ensure!(
            needs_file(
                &d.scene,
                &d.style,
                d.captions.as_ref().is_some_and(|c| !c.is_empty()),
                id,
                kind
            ) == file.is_some(),
            "Resource content differs from its role."
        );
        if let Some(f) = file {
            ensure!(
                f.split_once('.').is_some_and(|(stem, _)| stem == id) && matches_kind(f, kind),
                "Unrecognized resource file."
            );
            used.insert(f.to_owned());
        }
    }
    ensure!(
        uses_brand(&d.scene) == d.brand_logo.is_some(),
        "Missing or unexpected brand mark."
    );
    if let Some(name) = &d.brand_logo {
        ensure!(name.ends_with(".svg"), "Expected a brand SVG.");
        used.insert(name.clone());
    }
    if let Some(name) = &d.incoming {
        ensure!(name.ends_with(".rgba"), "Expected a raw transition frame.");
        used.insert(name.clone());
    }
    ensure!(used == names, "Plan refers to missing or unused inputs.");
    Ok(pins)
}

fn validate_timing(d: &Document) -> Result<Vec<(f64, f64)>> {
    ensure!(
        d.start_sample < d.end_sample,
        "Scene must have positive duration."
    );
    let samples = d.end_sample - d.start_sample;
    ensure!(
        d.duration_ms == samples.div_ceil(48)
            && d.frames > 0
            && d.frames == frame_index(d.end_sample, d.fps) - frame_index(d.start_sample, d.fps),
        "Planned frame count differs from its schedule."
    );
    let ids = d.scene["sentence_ids"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    ensure!(
        ids.len() == d.sentences.len(),
        "Sentence count differs from recorded timing."
    );
    if d.scene["timing"]["kind"] != "narration" {
        ensure!(
            d.scene["timing"]["duration_ms"]
                .as_u64()
                .and_then(|n| n.checked_mul(48))
                == Some(samples),
            "Silent or live span differs from the plan duration."
        );
    }
    let mut last = 0;
    for (id, line) in ids.iter().zip(&d.sentences) {
        ensure!(
            *id == line.id
                && line.start_sample >= last
                && line.start_sample < line.end_sample
                && line.end_sample <= samples
                && line.start_ms == line.start_sample / 48
                && line.end_ms == line.end_sample / 48,
            "Invalid sentence timing."
        );
        last = line.end_sample;
    }
    let mut last = 0;
    for cue in d.captions.iter().flatten() {
        ensure!(
            cue.start_ms >= last
                && cue.end_ms > cue.start_ms
                && cue.end_ms <= d.duration_ms.saturating_add(1000 / u64::from(d.fps))
                && !cue.text.trim().is_empty()
                && !cue.text.chars().any(char::is_control),
            "Invalid caption cue."
        );
        last = cue.end_ms;
    }
    rw_agents::scene_v2::check_recorded_bounds(
        &d.scene,
        samples,
        Some(&d.style),
        d.incoming.is_none(),
    )
    .map_err(anyhow::Error::msg)?;
    Ok(d.sentences
        .iter()
        .map(|s| (s.start_sample as f64 / 48000., s.end_sample as f64 / 48000.))
        .collect())
}

pub fn render_plan(input: &Path, output: &Path, ffmpeg: &Path, cpu: bool) -> Result<Value> {
    ensure!(
        input.file_name() == Some("plan.json".as_ref()),
        "Choose the transferred plan.json."
    );
    let dir = PlanDirectory::open(input.parent().context("Missing input directory.")?, false)?;
    let (mut plan_file, plan_sha256) = dir.pin("plan.json")?;
    ensure!(
        plan_file.metadata()?.len() <= 2 * 1024 * 1024,
        "The scene plan exceeds 2 MiB."
    );
    plan_file.rewind()?;
    let d: Document = serde_json::from_reader(plan_file)?;
    crate::film::valid_canvas(d.width, d.height, d.fps)?;
    ensure!(
        d.version == 2 && hash(&d.input_hash),
        "Invalid scene plan version or identity."
    );
    let ffmpeg_pin = rw_core::dirs::pin_sidecar(ffmpeg, "ffmpeg")?;
    ensure!(
        d.motion_sha256 == project::file_hash(&std::env::current_exe()?)?
            && d.ffmpeg_sha256 == project::file_hash(ffmpeg)?,
        "The helper renderer or FFmpeg differs from the export runtime."
    );
    let _pins = inventory(&dir, &d)?;
    let sentences = validate_timing(&d)?;
    ensure!(
        d.previous_input_hash.as_deref().is_none_or(hash)
            && d.previous_input_hash.is_some() == d.incoming.is_some(),
        "Invalid previous scene identity."
    );
    let mut scenes = Vec::new();
    if d.incoming.is_some() {
        let id = if d.scene["id"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("previous"))
        {
            "previous-source"
        } else {
            "previous"
        };
        scenes.push(json!({"id":id,"timing":{"kind":"silent","duration_ms":1000},"layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#000000"}]}));
    }
    let index = scenes.len();
    scenes.push(d.scene.clone());
    let inputs = Rc::new(RenderInputs::from_plan(
        &dir,
        json!({"version":2,"title":"Render plan","scenes":scenes}),
        d.style,
        d.brand,
        d.rows,
        d.brand_logo.as_deref(),
    )?);
    let selected = transition(&inputs, index);
    ensure!(
        selected.is_some() == d.incoming.is_some(),
        "Transition and adjacent frame do not agree."
    );
    let incoming = d
        .incoming
        .as_deref()
        .map(|name| -> Result<Image> {
            let (mut file, _) = dir.pin(name)?;
            let size = u64::from(d.width) * u64::from(d.height) * 4;
            ensure!(
                file.metadata()?.len() == size,
                "Transition frame dimensions changed."
            );
            file.rewind()?;
            let mut bytes = Vec::with_capacity(size as usize);
            file.read_to_end(&mut bytes)?;
            media::rgba_image(d.width, d.height, bytes, skia_safe::AlphaType::Premul)
        })
        .transpose()?;
    let mut records = vec![Value::Null; index];
    records.push(json!({"start_sample":d.start_sample,"end_sample":d.end_sample}));
    let common = common_hash(
        &inputs,
        d.width,
        d.height,
        d.fps,
        &d.motion_sha256,
        Some(&d.ffmpeg_sha256),
    )?;
    let mut computed = scene_hash(
        &common,
        &inputs,
        &d.scene,
        d.frames,
        d.end_sample - d.start_sample,
        &sentences,
        d.previous_input_hash.as_deref(),
    )?;
    if let Some(cues) = &d.captions {
        computed = crate::film::sha(&[
            &computed,
            "caption-overlay-v1",
            &serde_json::to_string(cues)?,
        ]);
    }
    ensure!(
        computed == d.input_hash,
        "The plan does not reproduce the local scene input hash."
    );
    check_layout(&inputs,index,d.width,d.height,d.fps,d.frames,d.end_sample-d.start_sample,Some(ffmpeg))?;
    let p = ScenePlan {
        id: d.scene["id"].as_str().context("Missing scene id.")?.into(),
        frames: d.frames,
        input_hash: computed,
        sentences,
        params: Value::Null,
        captions: d.captions.unwrap_or_default(),
        picture: Picture::Layers(Plan {
            inputs,
            schedule: Rc::new(json!({"scenes":records})),
            scene: index,
            _decoder: Some(Rc::new(ffmpeg_pin)),
            incoming,
        }),
    };
    let out = empty_output(output)?;
    let mut receipt =
        crate::film::render_job(&p, d.width, d.height, d.fps, ffmpeg, out.path(), cpu)?;
    receipt["scene"] = json!(p.id);
    receipt["plan_sha256"] = json!(plan_sha256);
    write_new(&out, "receipt.json", &serde_json::to_vec(&receipt)?)?;
    Ok(json!({"ok":true,"scene":p.id,"receipt":receipt}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packages_keyed_media_and_only_the_typefaces_used_by_this_scene() {
        let scene = json!({"layers":[{"kind":"photo","asset":"old","keyframes":[{"property":"/asset","keys":[{"value":"new"}]}]},
            {"kind":"text","style":"heading","keyframes":[{"property":"/style","keys":[{"value":"alternate"}]}]}]});
        let style = json!({"type":{"heading":{"font":{"asset":"h"}},"alternate":{"font":{"asset":"a"}},
            "caption":{"font":{"asset":"c"}},"unused":{"font":{"asset":"u"}}},"captions":{"style":"caption"}});
        for id in ["old", "new"] {
            assert!(needs_file(&scene, &style, false, id, "photo"));
        }
        for id in ["h", "a"] {
            assert!(needs_file(&scene, &style, false, id, "font"));
        }
        assert!(needs_file(&scene, &style, true, "c", "font"));
        assert!(!needs_file(&scene, &style, false, "c", "font"));
        assert!(!needs_file(&scene, &style, true, "u", "font"));
        assert!(!uses_brand(&scene));
    }
}
