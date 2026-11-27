//! rw-motion: Reelwright's 2D motion engine.
//!
//! A scene is a small JavaScript template run by an embedded QuickJS interpreter. Each call of its
//! `render(t)` records a display list; Skia plays the list on the GPU (Direct3D 12, then Vulkan) or on
//! the CPU. Frame `i` of a scene is always drawn at `t = i / fps`, so the same inputs give the same
//! pixels whenever and wherever a scene is rendered.
//!
//! - [`templates`]: the scene templates and the JSON schemas of their parameters.
//! - [`film`]: `rw-motion film`, which turns a project's `script.json` and `voice/timeline.json` into
//!   one video per scene.
//! - [`gpu`], [`dl`], [`script`], [`fonts`], [`yuv`]: the engine (promoted from `spikes/s2-motion`).
//!
//! This crate never opens a window. The live preview surface belongs to the app.

#[path = "../../caption-track.rs"]
mod caption_track;
mod captions;
mod composition;
pub mod dl;
pub mod film;
pub mod fonts;
pub mod gpu;
pub mod schema;
pub mod script;
pub mod templates;
pub mod yuv;

use std::time::Instant;

pub use gpu::{Backend, Gpu};
pub use composition::portable::{export_plan, render_plan};
pub use skia_safe;

#[derive(Default, Clone, Copy, Debug)]
pub struct FrameTimes {
    /// QuickJS: the template's render(t) recording the display list
    pub js_ms: f64,
    /// Skia: issuing the display list (the CPU side of a GPU backend, or all of the CPU rasteriser's work)
    pub draw_ms: f64,
}

pub struct Engine {
    pub scene: script::Scene,
    pub opts: dl::PlayOpts,
    list: dl::DisplayList,
}

impl Engine {
    /// Loads a scene from its prelude (helpers) and its script. `name` appears in error messages.
    pub fn load_src(prelude: &str, src: &str, name: &str) -> anyhow::Result<Self> {
        let scene = script::Scene::load(prelude, src, name)?;
        Ok(Self { scene, opts: dl::PlayOpts::default(), list: dl::DisplayList::default() })
    }

    /// Loads a built-in template for one scene. `scene_json` is the object the template sees as
    /// `SCENE`: `{ id, params, duration, fps, sentences: [{start, end}] }`, times in seconds from the
    /// start of the scene.
    pub fn load_template(template: &templates::Template, scene_json: &serde_json::Value) -> anyhow::Result<Self> {
        let prelude = format!("'use strict';\nconst SCENE = {scene_json};\n{}", templates::PRELUDE);
        Self::load_src(&prelude, template.source, &format!("{}.js", template.name))
    }

    /// Settings that depend on where the frames are drawn. The analytic glow shader is 2x faster than
    /// the mask-filter blur on a GPU but 3x slower on the CPU rasteriser (it runs per pixel in an
    /// interpreter there), so the CPU fallback keeps the mask-filter path.
    pub fn tune_for(&mut self, backend: Backend) {
        self.opts.fast_glow = backend != Backend::Cpu;
    }

    /// Records frame `t` and draws it into `canvas` at `scale` (device pixels per logical pixel; the
    /// logical frame has a 1080-unit short edge). GPU work is only issued here; the caller flushes.
    pub fn draw(&mut self, t: f64, canvas: &skia_safe::Canvas, scale: f32) -> anyhow::Result<FrameTimes> {
        let t0 = Instant::now();
        self.scene.record(t, &mut self.list)?;
        let t1 = Instant::now();
        self.list.play(canvas, scale, self.opts);
        let t2 = Instant::now();
        Ok(FrameTimes { js_ms: (t1 - t0).as_secs_f64() * 1e3, draw_ms: (t2 - t1).as_secs_f64() * 1e3 })
    }
}

/// Frame time for frame index `i` at `fps`: frames are sampled at i / fps exactly.
pub fn frame_time(i: u64, fps: f64) -> f64 {
    i as f64 / fps
}
