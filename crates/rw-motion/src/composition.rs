//! Free layer compositions share the film renderer's Skia surface, encoder and scene receipts.
pub(super) mod draw;
mod effects;
mod media;
pub(crate) mod portable;

use crate::film::{Picture, ScenePlan};
use anyhow::{Context, Result, ensure};
use rw_core::{project, scenes::RenderInputs};
use serde_json::{Value, json};
use skia_safe::{Color, Image, Paint, Rect, Surface};
use std::{fs::File, path::Path, rc::Rc};

pub(super) struct Plan {
    pub inputs: Rc<RenderInputs>,
    pub schedule: Rc<Value>,
    scene: usize,
    _decoder: Option<Rc<File>>,
    incoming: Option<Image>,
}

pub(super) fn reviewed_design(
    inputs: &RenderInputs,
    aspect: &str,
    expected: Option<&str>,
) -> Result<String> {
    inputs.verify_documents()?;
    let design = rw_core::review::composition_design(inputs, aspect)?;
    ensure!(
        expected.is_none_or(|hash| hash == design),
        "The script or design changed after storyboard review. Make the film again."
    );
    Ok(design)
}

fn frame_index(sample: u64, rate: u32) -> u64 {
    ((u128::from(sample) * u128::from(rate) + 24_000) / 48_000) as u64
}

fn bounds(schedule: &Value, index: usize) -> (u64, u64) {
    let scene = &schedule["scenes"][index];
    (
        scene["start_sample"].as_u64().unwrap(),
        scene["end_sample"].as_u64().unwrap(),
    )
}

fn transition<'a>(inputs: &'a RenderInputs, index: usize) -> Option<&'a Value> {
    if index == 0 {
        return None;
    }
    let scene = &inputs.script["scenes"][index];
    let selected = scene
        .get("transition")
        .unwrap_or(&inputs.style["transition"]);
    (selected["kind"] != "cut").then_some(selected)
}

fn picture_brand(scene: &Value, brand: Option<&Value>) -> Option<Value> {
    brand
        .filter(|_| portable::uses_brand(scene))
        .cloned()
        .map(|mut value| {
            value["intro"] = Value::Null;
            value["outro"] = Value::Null;
            value
        })
}

fn common_hash(
    inputs: &RenderInputs,
    width: u32,
    height: u32,
    fps: u32,
    runtime: &str,
    decoder: Option<&str>,
) -> Result<String> {
    project::digest(&json!([
        "composition-v2",
        runtime,
        width,
        height,
        fps,
        crate::film::ENCODE,
        crate::film::COLOR_TAGS,
        decoder,
        inputs.style
    ]))
}

fn scene_hash(
    common: &str,
    inputs: &RenderInputs,
    scene: &Value,
    frames: u64,
    samples: u64,
    sentences: &[(f64, f64)],
    previous: Option<&str>,
) -> Result<String> {
    project::digest(&json!([
        common,
        scene,
        inputs.media_properties(scene),
        frames,
        samples,
        sentences,
        previous,
        picture_brand(scene, inputs.brand.as_ref())
    ]))
}

fn check_layout(
    inputs: &RenderInputs,
    index: usize,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
    samples: u64,
    ffmpeg: Option<&Path>,
) -> Result<()> {
    let scene = &inputs.script["scenes"][index];
    let mut painter = draw::Painter::new(&inputs.style, inputs.brand.as_ref(), inputs)?;
    let count = if rw_core::scenes::layout::animated(scene) {
        frames
    } else {
        1
    };
    let mut logo_decoder = None;
    let issues = rw_core::scenes::layout::check_scene(
        scene,
        index,
        &inputs.style,
        width,
        height,
        samples as f64 / 48.,
        (0..count).map(|f| f as f64 * 1000. / f64::from(fps)),
        |layer, w, h, t, dur| painter.text_bounds(layer, w, h, height, t, dur),
        |layer| {
            let Some(ffmpeg) = ffmpeg else { return inputs.logo_size(layer) };
            if logo_decoder.is_none() {
                logo_decoder = Some(media::Decoder::new(ffmpeg, width, height, fps)?);
            }
            let image = logo_decoder.as_mut().unwrap().image(inputs, layer, 0.)?
                .context("The logo has no decoded picture.")?;
            Ok(Some((f64::from(image.width()), f64::from(image.height()))))
        },
    );
    if !issues.is_empty() {
        anyhow::bail!(
            "{}",
            issues
                .into_iter()
                .map(|i| i.message)
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    Ok(())
}

pub(super) fn plans(
    project_dir: &Path,
    width: u32,
    height: u32,
    fps: u32,
    decoder: Option<&Path>,
) -> Result<Vec<ScenePlan>> {
    ensure!(fps > 0 && fps <= 120, "Choose 1 to 120 frames per second.");
    let inputs = Rc::new(RenderInputs::open(project_dir)?);
    inputs.inspect_output()?;
    let schedule = Rc::new(rw_core::timeline::schedule(project_dir, &inputs.script)?);
    let decoder_pin = decoder
        .map(|exe| -> Result<_> {
            let pin = rw_core::dirs::pin_sidecar(exe, "ffmpeg")?;
            Ok((Rc::new(pin), project::file_hash(exe)?))
        })
        .transpose()?;
    let runtime = project::file_hash(&std::env::current_exe()?)?;
    let common = common_hash(
        &inputs,
        width,
        height,
        fps,
        &runtime,
        decoder_pin.as_ref().map(|(_, h)| h.as_str()),
    )?;
    let mut plans = Vec::<ScenePlan>::new();
    for (index, scene) in inputs.script["scenes"]
        .as_array()
        .context("Missing scenes.")?
        .iter()
        .enumerate()
    {
        let record = &schedule["scenes"][index];
        let (start, end) = bounds(&schedule, index);
        let frames = frame_index(end, fps) - frame_index(start, fps);
        check_layout(&inputs, index, width, height, fps, frames, end - start, decoder)?;
        ensure!(
            frames > 0,
            "Scene {} is shorter than one output frame.",
            scene["id"]
        );
        if let Some(t) = transition(&inputs, index) {
            ensure!(
                t["duration_ms"]
                    .as_u64()
                    .context("Missing transition length.")?
                    <= (end - start) / 48,
                "The transition into {} exceeds the scene duration.",
                scene["id"]
            );
        }
        let sentences = record
            .pointer("/narration/lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|s| {
                (
                    s["start_sample"].as_u64().unwrap() as f64 / 48_000.,
                    s["end_sample"].as_u64().unwrap() as f64 / 48_000.,
                )
            })
            .collect::<Vec<_>>();
        let previous = transition(&inputs, index).and_then(|_| plans.last().map(|p| &p.input_hash));
        let input_hash = scene_hash(
            &common,
            &inputs,
            scene,
            frames,
            end - start,
            &sentences,
            previous.map(String::as_str),
        )?;
        plans.push(ScenePlan {
            id: scene["id"].as_str().unwrap().into(),
            params: Value::Null,
            picture: Picture::Layers(Plan {
                inputs: inputs.clone(),
                schedule: schedule.clone(),
                scene: index,
                _decoder: decoder_pin.as_ref().map(|(pin, _)| pin.clone()),
                incoming: None,
            }),
            frames,
            sentences,
            input_hash,
            captions: Vec::new(),
        });
    }
    Ok(plans)
}

pub(super) struct Renderer<'a> {
    plan: &'a Plan,
    painter: draw::Painter<'a>,
    decoder: media::Decoder,
    width: u32,
    height: u32,
    fps: u32,
    outgoing: Option<Image>,
    layers: Option<Surface>,
}

impl<'a> Renderer<'a> {
    pub fn new(plan: &'a Plan, ffmpeg: &Path, width: u32, height: u32, fps: u32) -> Result<Self> {
        Ok(Self {
            painter: draw::Painter::new(
                &plan.inputs.style,
                plan.inputs.brand.as_ref(),
                &plan.inputs,
            )?,
            decoder: media::Decoder::new(ffmpeg, width, height, fps)?,
            plan,
            width,
            height,
            fps,
            outgoing: plan.incoming.clone(),
            layers: None,
        })
    }
    fn picture(&mut self, surface: &mut Surface, index: usize, frame: u64) -> Result<()> {
        let inputs = &self.plan.inputs;
        let scene = &inputs.script["scenes"][index];
        let (start, end) = bounds(&self.plan.schedule, index);
        let duration = (end - start) as f64 / 48.;
        let t = frame as f64 * 1000. / f64::from(self.fps);
        let stable_seed = |id: &str, base: u64| {
            id.bytes()
                .fold(base, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
        };
        let seed =
            stable_seed(scene["id"].as_str().unwrap(), 0xcbf29ce484222325).wrapping_add(frame);
        let layers = self.layers.as_mut().context("Missing layer surface.")?;
        layers.canvas().clear(Color::TRANSPARENT);
        for layer in scene["layers"].as_array().unwrap() {
            let Some((value, source_ms)) =
                rw_agents::scene_v2::frame_layer(scene, layer, Some(&inputs.style), t, duration)
            else {
                continue;
            };
            let begin = layer["start_ms"].as_f64().unwrap_or(0.);
            let length = layer["end_ms"].as_f64().unwrap_or(duration) - begin;
            let image = self.decoder.image(inputs, &value, source_ms)?;
            self.painter.draw_layer(
                layers.canvas(),
                &value,
                image.as_ref(),
                self.width,
                self.height,
                t - begin,
                length,
                stable_seed(layer["id"].as_str().unwrap(), seed),
            )?;
        }
        let image = layers.image_snapshot();
        surface.canvas().clear(Color::BLACK);
        self.painter
            .finish_scene(surface.canvas(), &image, self.width, self.height, seed)?;
        if let (Some(previous), Some(trans)) = (&self.outgoing, transition(inputs, index)) {
            let ms = trans["duration_ms"].as_f64().unwrap();
            if t < ms {
                let progress =
                    rw_agents::scene_v2::easing(&trans["ease"], t / ms).clamp(0., 1.) as f32;
                let canvas = surface.canvas();
                canvas.save();
                let mut paint = Paint::default();
                match trans["kind"].as_str() {
                    Some("dissolve") => {
                        paint.set_alpha_f(1. - progress);
                    }
                    Some("wipe_left") => {
                        canvas.clip_rect(
                            Rect::from_xywh(
                                0.,
                                0.,
                                self.width as f32 * (1. - progress),
                                self.height as f32,
                            ),
                            None,
                            false,
                        );
                    }
                    Some("whip") => {
                        canvas.translate((-progress * self.width as f32, 0.));
                    }
                    _ => {}
                }
                canvas.draw_image(previous, (0., 0.), Some(&paint));
                canvas.restore();
            }
        }
        Ok(())
    }
    pub fn draw(&mut self, surface: &mut Surface, frame: u64) -> Result<()> {
        if self.layers.is_none() {
            self.layers = Some(
                surface
                    .new_surface_with_dimensions((self.width as i32, self.height as i32))
                    .context("Cannot allocate the composition surface.")?,
            );
            // Rendering --only must produce the same incoming transition as a full film.
            let mut first = self.plan.scene;
            while self.plan.incoming.is_none()
                && first > 0
                && transition(&self.plan.inputs, first).is_some()
            {
                first -= 1;
                let (start, end) = bounds(&self.plan.schedule, first);
                let last = frame_index(end, self.fps) - frame_index(start, self.fps) - 1;
                if transition(&self.plan.inputs, first).is_none_or(|t| {
                    last as f64 * 1000. / f64::from(self.fps) >= t["duration_ms"].as_f64().unwrap()
                }) {
                    break;
                }
            }
            for index in first..self.plan.scene {
                let (start, end) = bounds(&self.plan.schedule, index);
                let last = frame_index(end, self.fps) - frame_index(start, self.fps) - 1;
                self.picture(surface, index, last)?;
                self.outgoing = Some(surface.image_snapshot());
            }
        }
        self.picture(surface, self.plan.scene, frame)
    }
}
