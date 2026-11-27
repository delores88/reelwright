use super::Painter;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use skia_safe::{
    Canvas, ClipOp, Paint, Rect,
    textlayout::{ParagraphBuilder, ParagraphStyle, TextAlign, TextStyle},
};

impl Painter<'_> {
    fn label(
        &mut self,
        canvas: &Canvas,
        content: &str,
        rect: Rect,
        size: f32,
        role: &str,
        color: &str,
    ) -> Result<()> {
        if content.is_empty() {
            return Ok(());
        }
        let brand_key = if role == "title" { "heading" } else { "body" };
        let fallback = json!({"bundled":"Inter Regular"});
        let font = [
            &self.style["type"][role]["font"],
            &self.brand["type"][brand_key],
            &self.defaults["type"][role]["font"],
            &fallback,
        ]
        .into_iter()
        .find(|v| !v.is_null())
        .unwrap()
        .clone();
        let mut ts = TextStyle::new();
        ts.set_font_families(&["Selected"])
            .set_font_size(size)
            .set_color(self.color(color)?);
        let mut ps = ParagraphStyle::new();
        ps.set_text_style(&ts).set_text_align(TextAlign::Center);
        let mut builder = ParagraphBuilder::new(&ps, self.collection(&font)?);
        builder.add_text(content);
        let mut text = builder.build();
        text.layout(rect.width());
        let factor = (rect.height() / text.height().max(1.)).min(1.);
        if factor < 1. {
            text.layout(rect.width() / factor);
        }
        let saved = canvas.save();
        canvas.clip_rect(rect, ClipOp::Intersect, true);
        canvas
            .translate((rect.left, rect.center_y() - text.height() * factor * 0.5))
            .scale((factor, factor));
        text.paint(canvas, (0., 0.));
        canvas.restore_to_count(saved);
        Ok(())
    }

    pub(super) fn chart(
        &mut self,
        canvas: &Canvas,
        layer: &Value,
        w: f32,
        h: f32,
        t: f64,
        dur: f64,
    ) -> Result<()> {
        let d = &layer["data"];
        let bars = layer["chart"] == "bar_chart";
        let rows = d[if bars { "bars" } else { "stacks" }]
            .as_array()
            .context("Chart needs series data.")?;
        let field = if bars { "value" } else { "count" };
        let largest = rows
            .iter()
            .map(|r| r[field].as_f64().unwrap_or(0.))
            .fold(0.0, f64::max);
        let slot = w * 0.90 / rows.len() as f32;
        let unit = h.min(w);
        let pace = self.style["motion"]["pace"].as_f64().unwrap_or(1.);
        let frac = (t / (dur * 0.25).min(650. / pace).max(1.)).clamp(0., 1.);
        let reveal =
            rw_agents::scene_v2::easing(&self.style["motion"]["ease"], frac).clamp(0., 1.) as f32;
        let caption = |s: &str| d[s].as_str().unwrap_or("");
        self.label(
            canvas,
            &caption("eyebrow").to_uppercase(),
            Rect::from_xywh(0., h * 0.01, w, h * 0.075),
            unit * 0.033,
            "body",
            "$accent",
        )?;
        self.label(
            canvas,
            caption("title"),
            Rect::from_xywh(0., h * 0.09, w, h * 0.11),
            unit * 0.065,
            "title",
            "$ink",
        )?;
        let baseline = h * 0.78;
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        let callout = d["callout"]["bar"].as_u64().map(|i| i as usize);
        let colors = ["$pooled", "$accent", "$good", "$warn", "$ink2"];
        for (i, row) in rows.iter().enumerate() {
            let x = w * 0.05 + i as f32 * slot;
            let value = row[field]
                .as_f64()
                .context("Chart entry has no numeric value.")?;
            let height = (value / largest) as f32 * h * 0.44;
            paint.set_color(self.color(if callout == Some(i) {
                "$accent"
            } else {
                colors[i % colors.len()]
            })?);
            if bars {
                canvas.draw_rect(
                    Rect::from_xywh(
                        x + slot * 0.17,
                        baseline - height * reveal,
                        slot * 0.66,
                        height * reveal,
                    ),
                    &paint,
                );
            } else {
                let n = value.round() as usize;
                let columns =
                    ((largest * slot as f64 / (h as f64 * 0.54)).sqrt().ceil() as usize).max(1);
                let lines = (largest.ceil() as usize).div_ceil(columns);
                let cell = (slot * 0.82 / columns as f32).min(h * 0.46 / lines as f32);
                let start = x + (slot - columns as f32 * cell) * 0.5;
                for j in 0..((n as f32 * reveal).ceil() as usize) {
                    let (col, r) = (j % columns, j / columns);
                    canvas.draw_circle(
                        (
                            start + (col as f32 + 0.5) * cell,
                            baseline - (r as f32 + 0.5) * cell,
                        ),
                        cell * 0.40,
                        &paint,
                    );
                }
            }
            let decimals = d["decimals"].as_u64().unwrap_or(0) as usize;
            let value_text = format!("{}{value:.decimals$}{}", caption("prefix"), caption("unit"));
            self.label(
                canvas,
                &value_text,
                Rect::from_xywh(x, h * 0.24, slot, h * 0.075),
                unit * 0.042,
                "title",
                "$ink",
            )?;
            self.label(
                canvas,
                row["label"].as_str().unwrap_or(""),
                Rect::from_xywh(x, baseline, slot, h * 0.093),
                unit * 0.039,
                "body",
                "$ink",
            )?;
            if callout == Some(i) {
                self.label(
                    canvas,
                    d["callout"]["text"].as_str().unwrap_or(""),
                    Rect::from_xywh(x, h * 0.175, slot, h * 0.065),
                    unit * 0.030,
                    "body",
                    "$accent",
                )?;
            }
        }
        if !bars {
            self.label(
                canvas,
                caption("source_label"),
                Rect::from_xywh(0., h * 0.20, w, h * 0.047),
                unit * 0.032,
                "body",
                "$ink2",
            )?;
        }
        self.label(
            canvas,
            caption("caption"),
            Rect::from_xywh(0., h * 0.885, w, h * 0.095),
            unit * 0.043,
            "body",
            "$ink2",
        )
    }
}
