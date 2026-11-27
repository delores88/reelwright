//! The caller resolves layer time, keyframes, media and layout before painting.
mod chart;
mod text;

use super::effects::{Effects, active, sibling_surface};
use crate::fonts::Fonts;
use anyhow::{Context, Result, bail, ensure};
use rw_core::scenes::RenderInputs;
use serde_json::Value;
use skia_safe::{
    Canvas, ClipOp, Color, FilterMode, Image, Paint, Path, PathBuilder, RRect, Rect,
    canvas::SrcRectConstraint, textlayout::FontCollection,
};
use std::collections::HashMap;

fn number(v: &Value, key: &str, default: f32) -> f32 {
    v[key].as_f64().map_or(default, |n| n as f32)
}

fn normalized_box(v: &Value, w: f32, h: f32) -> Rect {
    Rect::from_xywh(
        number(v, "x", 0.) * w,
        number(v, "y", 0.) * h,
        number(v, "width", 1.) * w,
        number(v, "height", 1.) * h,
    )
}

fn polygon(points: &Value, w: f32, h: f32) -> Result<Path> {
    let mut builder = PathBuilder::new();
    for (i, p) in points
        .as_array()
        .context("Polygon needs points.")?
        .iter()
        .enumerate()
    {
        let xy = (
            p[0].as_f64().context("Invalid polygon x.")? as f32 * w,
            p[1].as_f64().context("Invalid polygon y.")? as f32 * h,
        );
        if i == 0 {
            builder.move_to(xy);
        } else {
            builder.line_to(xy);
        }
    }
    Ok(builder.close().detach())
}

fn mask(canvas: &Canvas, v: &Value, w: f32, h: f32) -> Result<()> {
    let op = if v["invert"] == true {
        ClipOp::Difference
    } else {
        ClipOp::Intersect
    };
    match v["kind"].as_str() {
        Some("ellipse") => {
            canvas.clip_rrect(RRect::new_oval(normalized_box(v, w, h)), op, true);
        }
        Some("rect") => {
            canvas.clip_rect(normalized_box(v, w, h), op, true);
        }
        Some("polygon") => {
            canvas.clip_path(&polygon(&v["points"], w, h)?, op, true);
        }
        _ => bail!("Unknown layer mask."),
    }
    Ok(())
}

/// Apply the user crop in oriented-source coordinates, then center-cover the
/// target box. A logo is centered and contained to preserve the entire mark.
fn media(canvas: &Canvas, layer: &Value, image: &Image, w: f32, h: f32) {
    let mut src = normalized_box(&layer["crop"], image.width() as f32, image.height() as f32);
    let dst = if layer["kind"] == "logo" {
        let b = rw_core::scenes::layout::Bounds::contained_logo(
            w.into(), h.into(), src.width().into(), src.height().into(),
        );
        Rect::new(b.left as f32, b.top as f32, b.right as f32, b.bottom as f32)
    } else {
        let scale = (w / src.width()).max(h / src.height());
        let (sw, sh) = (w / scale, h / scale);
        src = Rect::from_xywh(src.center_x() - 0.5 * sw, src.center_y() - 0.5 * sh, sw, sh);
        Rect::from_wh(w, h)
    };
    canvas.draw_image_rect_with_sampling_options(
        image,
        Some((&src, SrcRectConstraint::Strict)),
        dst,
        FilterMode::Linear,
        &Paint::default(),
    );
}

pub struct Painter<'a> {
    defaults: Value,
    style: Value,
    brand: Value,
    inputs: &'a RenderInputs,
    fonts: Fonts,
    collections: HashMap<String, FontCollection>,
    text_cache: HashMap<String, text::Layout>,
    effects: Effects,
}

impl<'a> Painter<'a> {
    pub fn new(style: &Value, brand: Option<&Value>, resources: &'a RenderInputs) -> Result<Self> {
        Ok(Self {
            defaults: serde_json::from_str(include_str!("../../looks/explainer.json"))?,
            style: style.clone(),
            brand: brand.cloned().unwrap_or(Value::Null),
            inputs: resources,
            fonts: Fonts::load()?,
            collections: HashMap::new(),
            text_cache: HashMap::new(),
            effects: Effects::default(),
        })
    }

    fn color(&self, value: &str) -> Result<Color> {
        let hex = match value.strip_prefix('$') {
            Some(name) => [&self.style, &self.brand, &self.defaults]
                .into_iter()
                .find_map(|s| s["palette"][name].as_str())
                .with_context(|| format!("Unknown palette color {value:?}."))?,
            None => value,
        };
        let s = hex
            .strip_prefix('#')
            .context("Expected a hexadecimal RGB or RGBA color.")?;
        ensure!(matches!(s.len(), 6 | 8), "Invalid color {hex:?}.");
        let rgba = u32::from_str_radix(s, 16)?;
        let [r, g, b, a] = (if s.len() == 6 { rgba << 8 | 255 } else { rgba }).to_be_bytes();
        Ok(Color::from_argb(a, r, g, b))
    }

    pub fn draw_layer(
        &mut self,
        canvas: &Canvas,
        layer: &Value,
        image: Option<&Image>,
        width: u32,
        height: u32,
        local_ms: f64,
        duration_ms: f64,
        seed: u64,
    ) -> Result<()> {
        let transform = &layer["transform"];
        let box_ = normalized_box(transform, width as f32, height as f32);
        let (w, h) = (box_.width(), box_.height());
        ensure!(
            box_.is_finite() && w.is_finite() && h.is_finite() && w > 0. && h > 0.,
            "Layer transform exceeds drawable coordinates."
        );
        let opacity = number(layer, "opacity", 1.).clamp(0., 1.);
        if opacity == 0. {
            return Ok(());
        }
        let base = canvas.save();
        canvas.translate((box_.left, box_.top));
        canvas.rotate(
            number(transform, "rotation", 0.),
            Some(
                (
                    number(transform, "anchor_x", 0.5) * w,
                    number(transform, "anchor_y", 0.5) * h,
                )
                    .into(),
            ),
        );
        let result = (|| {
            if active(&layer["effects"]) {
                // Bound backing storage even for a box zoomed far past the viewport.
                let s = ((width.max(height) as f32) / w.max(h)).min(1.);
                let (pw, ph) = ((w * s).ceil().max(1.) as i32, (h * s).ceil().max(1.) as i32);
                let mut surface = sibling_surface(canvas, pw, ph)?;
                let local = surface.canvas();
                local.clear(Color::TRANSPARENT);
                local.scale((pw as f32 / w, ph as f32 / h));
                self.content(local, layer, image, w, h, height, local_ms, duration_ms)?;
                let source = surface.image_snapshot();
                let result = self.effects.apply(
                    canvas,
                    source,
                    &Value::Null,
                    &layer["effects"],
                    self.inputs,
                    seed,
                )?;
                let mut paint = Paint::default();
                paint.set_alpha_f(opacity);
                canvas.draw_image_rect_with_sampling_options(
                    &result,
                    None,
                    Rect::from_wh(w, h),
                    FilterMode::Linear,
                    &paint,
                );
                Ok(())
            } else {
                if opacity < 1. {
                    canvas.save_layer_alpha_f(Some(Rect::from_wh(w, h)), opacity);
                }
                self.content(canvas, layer, image, w, h, height, local_ms, duration_ms)
            }
        })();
        canvas.restore_to_count(base);
        result
    }

    fn content(
        &mut self,
        canvas: &Canvas,
        layer: &Value,
        image: Option<&Image>,
        w: f32,
        h: f32,
        canvas_h: u32,
        t: f64,
        dur: f64,
    ) -> Result<()> {
        let bounds = Rect::from_wh(w, h);
        canvas.clip_rect(bounds, ClipOp::Intersect, true);
        if !layer["mask"].is_null() {
            mask(canvas, &layer["mask"], w, h)?;
        }
        match layer["kind"].as_str() {
            Some("video" | "photo" | "logo") => {
                media(
                    canvas,
                    layer,
                    image.context("Media layer has no decoded picture.")?,
                    w,
                    h,
                );
            }
            Some("shape") => {
                let mut paint = Paint::default();
                paint
                    .set_color(self.color(layer["fill"].as_str().context("Shape needs a fill.")?)?)
                    .set_anti_alias(true);
                match layer["shape"].as_str() {
                    Some("rect") => {
                        canvas.draw_rect(bounds, &paint);
                    }
                    Some("ellipse") => {
                        canvas.draw_oval(bounds, &paint);
                    }
                    Some("path") => {
                        canvas.draw_path(&polygon(&layer["points"], w, h)?, &paint);
                    }
                    _ => bail!("Unknown shape."),
                }
            }
            Some("text") => self.text(canvas, layer, w, h, canvas_h, t, dur)?,
            Some("chart") => self.chart(canvas, layer, w, h, t, dur)?,
            _ => bail!("Unknown layer kind."),
        }
        Ok(())
    }

    pub fn finish_scene(
        &mut self,
        canvas: &Canvas,
        image: &Image,
        width: u32,
        height: u32,
        seed: u64,
    ) -> Result<()> {
        let result = self.effects.apply(
            canvas,
            image.clone(),
            &self.style["grade"],
            &self.style["effects"],
            self.inputs,
            seed,
        )?;
        canvas.draw_image_rect_with_sampling_options(
            &result,
            None,
            Rect::from_wh(width as f32, height as f32),
            FilterMode::Linear,
            &Paint::default(),
        );
        Ok(())
    }
}
