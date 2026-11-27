use super::{Painter, number};
use anyhow::{Context, Result, ensure};
use rw_agents::scene_v2::animation_characters;
use serde_json::{Value, json};
use skia_safe::{
    Canvas, Color, Font, FontMgr, GlyphId, Paint, Point, Rect,
    textlayout::{
        FontCollection, Paragraph, ParagraphBuilder, ParagraphStyle, TextAlign, TextStyle,
        TypefaceFontProvider,
    },
};
use std::collections::BTreeMap;

struct GlyphRun {
    source: usize,
    color: Color,
    font: Font,
    glyphs: Vec<GlyphId>,
    positions: Vec<Point>,
}

struct Unit {
    character: usize,
    word: usize,
    bounds: Rect,
    runs: Vec<GlyphRun>,
}

impl Unit {
    fn paint(&self, canvas: &Canvas) {
        for run in &self.runs {
            let mut paint = Paint::default();
            paint.set_color(run.color).set_anti_alias(true);
            canvas.draw_glyphs_at(
                &run.glyphs,
                run.positions.as_slice(),
                (0., 0.),
                &run.font,
                &paint,
            );
        }
    }
}

pub(super) struct Layout {
    key: Value,
    paragraph: Paragraph,
    units: Vec<Unit>,
    characters: usize,
    words: usize,
}

impl Painter<'_> {
    pub(super) fn collection(&mut self, font: &Value) -> Result<FontCollection> {
        let id = font["bundled"]
            .as_str()
            .or_else(|| font["asset"].as_str())
            .context("Missing typeface.")?;
        if let Some(existing) = self.collections.get(id) {
            return Ok(existing.clone());
        }
        let face = if let Some(name) = font["bundled"].as_str() {
            self.fonts.named(name, 12.)?.typeface()
        } else {
            let path = self.inputs.path(id, "font")?;
            crate::fonts::Fonts::from_bytes(&std::fs::read(path)?, 12.)?.typeface()
        };
        let mut provider = TypefaceFontProvider::new();
        provider.register_typeface(face, Some("Selected"));
        let mut collection = FontCollection::new();
        // SkParagraph excludes its default manager when font fallback is disabled.
        // The asset manager keeps the pinned face accessible during shaping.
        collection.set_asset_font_manager(FontMgr::from(provider));
        collection.disable_font_fallback();
        self.collections.insert(id.to_owned(), collection.clone());
        Ok(collection)
    }

    fn prepare_text(&mut self, layer: &Value, w: f32, canvas_h: u32) -> Result<()> {
        let token = layer["style"].as_str().context("Text has no style.")?;
        let entry = &self.style["type"][token];
        let default = &self.defaults["type"][token];
        let brand_face = match token {
            "title" => &self.brand["type"]["heading"],
            "body" => &self.brand["type"]["body"],
            _ => &Value::Null,
        };
        let font = [&entry["font"], brand_face, &default["font"]]
            .into_iter()
            .find(|f| !f.is_null())
            .context("Text style has no face.")?
            .clone();
        let size = entry["size"]
            .as_f64()
            .or_else(|| default["size"].as_f64())
            .context("Text style has no size.")? as f32
            * canvas_h as f32;
        let color = self.color(
            [&layer["color"], &entry["color"], &default["color"]]
                .into_iter()
                .find_map(Value::as_str)
                .unwrap_or("$ink"),
        )?;
        let animations = layer["text_animation"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let by_char = animations.iter().any(|a| a["unit"] == "character");
        let id = layer["id"].as_str().context("Text needs an id.")?;
        let key = json!([
            &layer["text"],
            &layer["align"],
            &layer["runs"],
            font,
            size,
            w,
            [color.a(), color.r(), color.g(), color.b()],
            by_char,
            !animations.is_empty()
        ]);
        if self
            .text_cache
            .get(id)
            .is_none_or(|cached| cached.key != key)
        {
            let collection = self.collection(&font)?;
            let text = layer["text"].as_str().context("Text layer has no text.")?;
            let mut ts = TextStyle::new();
            ts.set_font_families(&["Selected"])
                .set_font_size(size)
                .set_color(color);
            if by_char {
                ts.add_font_feature("liga", 0);
                ts.add_font_feature("clig", 0);
            }
            let mut ps = ParagraphStyle::new();
            ps.set_text_style(&ts);
            ps.set_text_align(match layer["align"].as_str() {
                Some("left") => TextAlign::Left,
                Some("right") => TextAlign::Right,
                _ => TextAlign::Center,
            });
            let mut builder = ParagraphBuilder::new(&ps, collection);
            // Run offsets count Unicode scalar values. Paragraph geometry uses UTF-16 offsets.
            let offsets: Vec<_> = text
                .char_indices()
                .map(|(i, _)| i)
                .chain(Some(text.len()))
                .collect();
            let mut start = 0;
            let mut colors = BTreeMap::from([(0, color)]);
            for run in layer["runs"].as_array().into_iter().flatten() {
                let a = run["start"].as_u64().context("Missing run start.")? as usize;
                let b = run["end"].as_u64().context("Missing run end.")? as usize;
                ensure!(
                    a >= start && b > a && b < offsets.len(),
                    "Text run lies outside the current text."
                );
                builder.add_text(&text[offsets[start]..offsets[a]]);
                let mut colored = ts.clone();
                let ink = self.color(run["color"].as_str().context("Missing run color.")?)?;
                colored.set_color(ink);
                colors.insert(offsets[a], ink);
                colors.insert(offsets[b], color);
                builder
                    .push_style(&colored)
                    .add_text(&text[offsets[a]..offsets[b]])
                    .pop();
                start = b;
            }
            builder.add_text(&text[offsets[start]..]);
            let mut paragraph = builder.build();
            paragraph.layout(w);
            let (units, characters, words) = units(&mut paragraph, text, by_char, &colors);
            self.text_cache.insert(
                id.to_owned(),
                Layout {
                    key,
                    paragraph,
                    units,
                    characters,
                    words,
                },
            );
        }
        Ok(())
    }

    /// Bounds before applying the layer clip, shaped with the same paragraph, font,
    /// Unicode segmentation and animation as the pixels that will be painted.
    pub(crate) fn text_bounds(
        &mut self,
        layer: &Value,
        w: f64,
        h: f64,
        height: u32,
        t: f64,
        duration: f64,
    ) -> Result<Vec<rw_core::scenes::layout::Bounds>> {
        use rw_core::scenes::layout::{Bounds, text_pose};
        self.prepare_text(layer, w as f32, height)?;
        let layout = &self.text_cache[layer["id"].as_str().unwrap()];
        let y = (h - f64::from(layout.paragraph.height())) / 2.;
        let mut boxes = Vec::new();
        for unit in &layout.units {
            let pose = text_pose(
                layer,
                &self.style["motion"]["ease"],
                (unit.word, layout.words),
                (unit.character, layout.characters),
                t,
                duration,
                w,
                h,
            );
            let r = unit.bounds;
            let b = Bounds::xywh(
                f64::from(r.left),
                y + f64::from(r.top),
                f64::from(r.width()),
                f64::from(r.height()),
            );
            if let Some(visible) = b.posed(pose) {
                boxes.push(visible);
            }
        }
        Ok(boxes)
    }

    pub(super) fn text(
        &mut self,
        canvas: &Canvas,
        layer: &Value,
        w: f32,
        h: f32,
        canvas_h: u32,
        t: f64,
        dur: f64,
    ) -> Result<()> {
        self.prepare_text(layer, w, canvas_h)?;
        let animations = layer["text_animation"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let id = layer["id"].as_str().unwrap();
        let layout = &self.text_cache[id];
        let y = (h - layout.paragraph.height()) * 0.5;
        // Most frames after a staggered entrance show ordinary shaped text.
        // Draw the complete paragraph there, including any glyph overhang.
        let all_at_rest = animations.iter().all(|a| {
            let count = if a["unit"] == "character" {
                layout.characters
            } else {
                layout.words
            };
            let window = a["duration_ms"].as_f64().unwrap_or(1.)
                + count.saturating_sub(1) as f64 * a["stagger_ms"].as_f64().unwrap_or(0.);
            let start = if a["direction"] == "out" {
                dur - window
            } else {
                0.
            };
            let state = if t <= start {
                &a["from"]
            } else if t >= start + window {
                &a["to"]
            } else {
                return false;
            };
            number(state, "opacity", 1.) == 1.
                && number(state, "scale", 1.) == 1.
                && number(state, "x", 0.) == 0.
                && number(state, "y", 0.) == 0.
        });
        if all_at_rest {
            layout.paragraph.paint(canvas, (0., y));
            return Ok(());
        }
        canvas.translate((0., y));
        for unit in &layout.units {
            let (alpha, zoom, x, y) = rw_core::scenes::layout::text_pose(
                layer,
                &self.style["motion"]["ease"],
                (unit.word, layout.words),
                (unit.character, layout.characters),
                t,
                dur,
                f64::from(w),
                f64::from(h),
            );
            let (opacity, scale, dx, dy) = (alpha as f32, zoom as f32, x as f32, y as f32);
            if opacity <= 0. || scale <= 0. {
                continue;
            }
            let saved = canvas.save();
            let (cx, cy) = (unit.bounds.center_x(), unit.bounds.center_y());
            canvas
                .translate((cx + dx, cy + dy))
                .scale((scale, scale))
                .translate((-cx, -cy));
            if opacity < 1. {
                canvas.save_layer_alpha_f(None, opacity);
            }
            unit.paint(canvas);
            canvas.restore_to_count(saved);
        }
        Ok(())
    }
}

fn units(
    paragraph: &mut Paragraph,
    text: &str,
    by_char: bool,
    colors: &BTreeMap<usize, Color>,
) -> (Vec<Unit>, usize, usize) {
    let mut spans = Vec::new();
    let (mut offset, mut words, mut chars, mut inside) = (0, 0, 0, false);
    for g in animation_characters(text) {
        let end = offset + g.len();
        let visible = !g.chars().all(char::is_whitespace);
        if visible {
            if !inside {
                words += 1;
            }
            if by_char || !inside {
                spans.push((chars, words - 1, offset..end));
            } else if let Some((_, _, range)) = spans.last_mut() {
                range.end = end;
            }
        }
        inside = visible;
        offset = end;
        chars += 1;
    }
    // Use the positioned glyphs SkParagraph actually paints. Selection boxes are
    // typographic advances: a serif, italic or combining mark may overhang one.
    let mut units = BTreeMap::new();
    let mut source = 0;
    paragraph.visit(|line, info| {
        let Some(info) = info else { return };
        source += 1;
        let mut bounds = vec![Rect::default(); info.count()];
        info.font().get_bounds(info.glyphs(), &mut bounds, None);
        for (i, ink) in bounds.into_iter().enumerate() {
            let start = info.utf8_starts()[i] as usize;
            let ix = spans.partition_point(|(_, _, range)| range.end <= start);
            let Some(&(character, word, ref range)) = spans.get(ix) else {
                continue;
            };
            if !range.contains(&start) || ink.is_empty() {
                continue;
            }
            let pos = info.origin() + info.positions()[i];
            let unit = units.entry((line, ix)).or_insert_with(|| Unit {
                character,
                word,
                bounds: Rect::default(),
                runs: Vec::new(),
            });
            unit.bounds.join(ink.with_offset(pos));
            let color = *colors.range(..=start).next_back().unwrap().1;
            if unit
                .runs
                .last()
                .is_none_or(|run| run.source != source || run.color != color)
            {
                unit.runs.push(GlyphRun {
                    source,
                    color,
                    font: info.font().clone(),
                    glyphs: Vec::new(),
                    positions: Vec::new(),
                });
            }
            let run = unit.runs.last_mut().unwrap();
            run.glyphs.push(info.glyphs()[i]);
            run.positions.push(pos);
        }
    });
    (units.into_values().collect(), chars, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_includes_native_serif_glyph_overhang() -> Result<()> {
        let face = crate::fonts::Fonts::load()?
            .named("Source Serif 4 Regular", 96.)?
            .typeface();
        let mut provider = TypefaceFontProvider::new();
        provider.register_typeface(face, Some("Selected"));
        let mut collection = FontCollection::new();
        collection.set_asset_font_manager(FontMgr::from(provider));
        collection.disable_font_fallback();
        let mut ts = TextStyle::new();
        ts.set_font_families(&["Selected"]).set_font_size(96.);
        let mut style = ParagraphStyle::new();
        style.set_text_style(&ts).set_text_align(TextAlign::Left);
        let mut builder = ParagraphBuilder::new(&style, collection);
        builder.add_text("j");
        let mut p = builder.build();
        p.layout(400.);
        let (_, outline) = p.get_path_at(0);
        let ink_left = outline.bounds().left;
        assert!(
            ink_left < -1.,
            "expected serif j to have negative left bearing, got {ink_left}"
        );
        let (text, _, _) = units(&mut p, "j", true, &BTreeMap::from([(0, Color::BLACK)]));
        let left = text[0].bounds.left;
        assert!(
            left <= ink_left + 0.5,
            "measured {left}, visible ink starts at {ink_left}"
        );
        // The animated draw must also retain the serif outside its advance.
        let footprint = |draw: &dyn Fn(&Canvas)| {
            let mut surface = skia_safe::surfaces::raster_n32_premul((140, 180)).unwrap();
            surface
                .canvas()
                .clear(Color::TRANSPARENT)
                .translate((25., 0.));
            draw(surface.canvas());
            let image = surface.image_snapshot();
            let pixels = image.peek_pixels().unwrap();
            let mut bounds = (140, 180, 0, 0);
            for y in 0..180 {
                for x in 0..140 {
                    if pixels.get_color((x, y)).a() > 16 {
                        bounds = (
                            bounds.0.min(x),
                            bounds.1.min(y),
                            bounds.2.max(x),
                            bounds.3.max(y),
                        );
                    }
                }
            }
            bounds
        };
        let static_ink = footprint(&|canvas| p.paint(canvas, (0., 0.)));
        assert!(static_ink.0 < 24);
        assert_eq!(footprint(&|canvas| text[0].paint(canvas)), static_ink);
        Ok(())
    }
}
