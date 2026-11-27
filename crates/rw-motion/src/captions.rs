use crate::{
    caption_track::Track,
    film::{self, Picture, ScenePlan},
    fonts::Fonts,
};
use anyhow::{Context, Result, ensure};
use skia_safe::{Canvas, Color, Font, Paint, Rect};
use std::path::Path;

pub(super) fn attach(project: &Path, plans: &mut [ScenePlan], fps: u32) -> Result<()> {
    let file = std::fs::File::open(project.join("out/captions.json"))
        .context("generate captions for this film first")?;
    let track: Track = serde_json::from_reader(file)?;
    let composed = plans.first().and_then(|p| match &p.picture {
        Picture::Layers(layer) => Some(layer),
        _ => None,
    });
    ensure!(
        track.format == if composed.is_some() { 2 } else { 1 } && track.scenes.len() == plans.len(),
        "unsupported or mismatched caption track"
    );
    let timing = match composed {
        Some(plan) => rw_core::project::digest(&plan.schedule)?,
        None => film::video_hash(&project.join("voice/timeline.json"))?,
    };
    ensure!(
        track.script_sha256 == film::video_hash(&project.join("script.json"))?
            && track.timeline_sha256 == timing,
        "caption track is stale; align narration again"
    );
    for (scene, plan) in track.scenes.iter().zip(plans) {
        ensure!(
            scene.id == plan.id && scene.sentences.len() == plan.sentences.len(),
            "caption scene mismatch"
        );
        if track.format == 1 || !scene.sentences.is_empty() {
            let hash = film::video_hash(
                &project
                    .join("voice/scenes")
                    .join(format!("{}.wav", plan.id)),
            )?;
            ensure!(
                track.audio_sha256.get(&plan.id) == Some(&hash),
                "narration changed in scene {}; align captions again",
                plan.id
            );
        } else {
            ensure!(
                !track.audio_sha256.contains_key(&plan.id),
                "Unexpected caption audio for unvoiced scene."
            );
        }
        let duration = plan.frames * 1000 / u64::from(fps) + 1000 / u64::from(fps);
        let mut prev = 0;
        for sentence in &scene.sentences {
            ensure!(!sentence.is_empty(), "missing caption words");
            for word in sentence {
                ensure!(
                    !word.text.trim().is_empty()
                        && !word.text.chars().any(char::is_control)
                        && word.start_ms >= prev
                        && word.end_ms > word.start_ms
                        && word.end_ms <= duration,
                    "invalid words or timing in scene {}",
                    plan.id
                );
                prev = word.end_ms;
            }
        }
        plan.captions = scene.cues();
        plan.input_hash = film::sha(&[
            &plan.input_hash,
            "caption-overlay-v1",
            &serde_json::to_string(&plan.captions)?,
        ]);
    }
    Ok(())
}

struct Label {
    start: u64,
    end: u64,
    text: String,
    font: Font,
    left: f32,
    baseline: f32,
    background: Rect,
}

pub(super) struct Overlay {
    labels: Vec<Label>,
    background: Paint,
    foreground: Paint,
    radius: f32,
}

impl Overlay {
    pub fn for_plan(plan: &ScenePlan, width: usize, height: usize) -> Result<Option<Self>> {
        let cues = &plan.captions;
        if cues.is_empty() {
            return Ok(None);
        }
        let fonts = Fonts::load()?;
        let (w, h) = (width as f32, height as f32);
        let (size, face, fg, bg) = match &plan.picture {
            Picture::Template(_) => {
                let size = w.min(h) * 0.044;
                (
                    size,
                    fonts.font(size, 600.),
                    Color::WHITE,
                    Color::from_argb(225, 10, 12, 18),
                )
            }
            Picture::Layers(p) => {
                let style = &p.inputs.style;
                let token = style["captions"]["style"]
                    .as_str()
                    .context("Missing caption type token.")?;
                let entry = &style["type"][token];
                let size = entry["size"]
                    .as_f64()
                    .context("Missing caption type size.")? as f32
                    * h;
                let face = if let Some(name) = entry["font"]["bundled"].as_str() {
                    fonts.named(name, size)?
                } else {
                    let id = entry["font"]["asset"]
                        .as_str()
                        .context("Missing caption font.")?;
                    Fonts::from_bytes(&std::fs::read(p.inputs.path(id, "font")?)?, size)?
                };
                let color = |v: &serde_json::Value| -> Result<Color> {
                    let name = v.as_str().context("Missing caption color.")?;
                    let value = if let Some(k) = name.strip_prefix('$') {
                        style["palette"][k]
                            .as_str()
                            .context("Unresolved caption color.")?
                    } else {
                        name
                    };
                    let digits = value
                        .strip_prefix('#')
                        .context("Expected a caption color.")?;
                    ensure!(matches!(digits.len(), 6 | 8), "Invalid caption color.");
                    let rgb = u32::from_str_radix(digits, 16)?;
                    let [r, g, b, a] = (if digits.len() == 6 {
                        (rgb << 8) | 255
                    } else {
                        rgb
                    })
                    .to_be_bytes();
                    Ok(Color::from_argb(a, r, g, b))
                };
                (
                    size,
                    face,
                    color(&entry["color"])?,
                    color(&style["captions"]["background"])?,
                )
            }
        };
        let mut labels = Vec::with_capacity(cues.len());
        for cue in cues {
            let mut font = face.clone();
            let (measured, _) = font.measure_str(&cue.text, None);
            if measured > 0.86 * w {
                font.set_size(size * (0.86 * w / measured));
            }
            let (advance, _) = font.measure_str(&cue.text, None);
            let left = (w - advance) / 2.0;
            let (_, metrics) = font.metrics();
            let baseline = h * 0.89 - metrics.descent;
            let rect = Rect::from_ltrb(
                left - size * 0.36,
                baseline + metrics.ascent - size * 0.18,
                w - left + size * 0.36,
                baseline + metrics.descent + size * 0.18,
            );
            labels.push(Label {
                start: cue.start_ms,
                end: cue.end_ms,
                text: cue.text.clone(),
                font,
                left,
                baseline,
                background: rect,
            });
        }
        let mut background = Paint::default();
        background.set_anti_alias(true).set_color(bg);
        let mut foreground = Paint::default();
        foreground.set_anti_alias(true).set_color(fg);
        Ok(Some(Self {
            labels,
            background,
            foreground,
            radius: size * 0.22,
        }))
    }

    // Reserve the lane for the whole scene, including pauses between spoken cues.
    pub fn content_bottom(&self) -> f32 {
        self.labels
            .iter()
            .map(|label| label.background.top - 0.4 * label.background.height())
            .fold(f32::INFINITY, f32::min)
    }

    pub fn draw(&self, canvas: &Canvas, now: u64) {
        let Some(label) = self
            .labels
            .get(self.labels.partition_point(|label| label.end <= now))
        else {
            return;
        };
        if now < label.start {
            return;
        }
        canvas.save();
        canvas.reset_matrix();
        canvas.draw_round_rect(label.background, self.radius, self.radius, &self.background);
        canvas.draw_str(
            &label.text,
            (label.left, label.baseline),
            &label.font,
            &self.foreground,
        );
        canvas.restore();
    }
}
