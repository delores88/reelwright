//! Early authoring measurements use the admitted font bytes and the font shaper
//! already used for SVG artwork. The final compositor repeats the layout check
//! with its SkParagraph glyph rectangles at the actual output size and frame times.
use super::Bounds;
use anyhow::{Context, Result, bail};
use resvg::usvg;
use rw_agents::scene_v2::animation_characters;
use serde_json::Value;
use std::{collections::HashMap, path::Path};

struct Face {
    options: usvg::Options<'static>,
    // Shaped advances and line height at one em, independent of output resolution.
    widths: HashMap<String, Metrics>,
}

#[derive(Clone, Copy)]
struct Metrics {
    advance: f64,
    line: f64,
    ink: Bounds,
}

impl Metrics {
    // Preserve the layout box, including its ascender/descent, and expand it
    // for outline bearings which extend past a typographic advance.
    fn bounds(self, x: f64, y: f64, width: f64, line: f64, size: f64) -> Bounds {
        Bounds {
            left: x + self.ink.left.min(0.) * size,
            top: y + self.ink.top.min(0.) * size,
            right: x + width + (self.ink.right - self.advance).max(0.) * size,
            bottom: y + line + (self.ink.bottom - self.line).max(0.) * size,
        }
    }
}

impl Face {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        let mut options = usvg::Options::default();
        options.fontdb_mut().load_font_data(bytes);
        let id = options
            .fontdb
            .faces()
            .next()
            .context("The selected font could not be measured. Choose a readable font.")?
            .id;
        options.font_resolver.select_font = Box::new(move |_, _| Some(id));
        Ok(Self {
            options,
            widths: HashMap::new(),
        })
    }
    fn metrics(&mut self, text: &str) -> Result<Metrics> {
        if let Some(metric) = self.widths.get(text) {
            return Ok(*metric);
        }
        let escaped = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000"><text id="measure" font-size="1000" xml:space="preserve">{escaped}</text></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &self.options)?;
        let Some(usvg::Node::Text(node)) = tree.node_by_id("measure") else {
            bail!(
                "Cannot measure {text:?} in the selected face. Choose a font with these characters."
            );
        };
        let rect = node.bounding_box();
        let outline = node.flattened().bounding_box().unwrap_or(rect);
        let result = Metrics {
            advance: f64::from(rect.width()) / 1000.,
            line: f64::from(rect.height()) / 1000.,
            ink: Bounds::xywh(
                f64::from(outline.x() - rect.x()) / 1000.,
                f64::from(outline.y() - rect.y()) / 1000.,
                f64::from(outline.width()) / 1000.,
                f64::from(outline.height()) / 1000.,
            ),
        };
        self.widths.insert(text.into(), result);
        Ok(result)
    }
}

pub(crate) struct DraftFonts<'a> {
    root: &'a Path,
    rows: &'a [Value],
    style: &'a Value,
    height: u32,
    fonts: HashMap<String, Face>,
}
impl<'a> DraftFonts<'a> {
    pub fn new(root: &'a Path, rows: &'a [Value], style: &'a Value, height: u32) -> Self {
        Self {
            root,
            rows,
            style,
            height,
            fonts: HashMap::new(),
        }
    }
    fn face(&mut self, spec: &Value) -> Result<&mut Face> {
        let id = spec["bundled"]
            .as_str()
            .or_else(|| spec["asset"].as_str())
            .context("Choose a font for this type style.")?;
        if !self.fonts.contains_key(id) {
            let bytes = match spec["bundled"].as_str() {
                Some("Inter Regular") => {
                    include_bytes!("../../../../rw-motion/assets/fonts/Inter-Regular.ttf").to_vec()
                }
                Some("Inter SemiBold") => {
                    include_bytes!("../../../../rw-motion/assets/fonts/Inter-SemiBold.ttf").to_vec()
                }
                Some("Source Serif 4 Regular") => {
                    include_bytes!("../../../../rw-motion/assets/fonts/SourceSerif4-Regular.otf")
                        .to_vec()
                }
                Some(name) => bail!("Unknown bundled font {name:?}."),
                None => {
                    let file = self
                        .rows
                        .iter()
                        .find(|r| r["id"] == id && r["kind"] == "font")
                        .and_then(|r| r["file"].as_str())
                        .context("The font file is missing.")?;
                    std::fs::read(self.root.join(file))?
                }
            };
            self.fonts.insert(id.to_owned(), Face::new(bytes)?);
        }
        Ok(self.fonts.get_mut(id).unwrap())
    }
    pub fn measure(
        &mut self,
        layer: &Value,
        w: f64,
        h: f64,
        t: f64,
        duration: f64,
    ) -> Result<Vec<Bounds>> {
        let token = layer["style"].as_str().context("Choose a text style.")?;
        let spec = &self.style["type"][token];
        let size = spec["size"].as_f64().context("Choose a text size.")? * f64::from(self.height);
        let style = self.style;
        let face = self.face(&spec["font"])?;
        let text = layer["text"].as_str().context("Missing text.")?;
        let probe = face.metrics("M")?;
        let space = (face.metrics("M M")?.advance - 2. * probe.advance).max(0.) * size;
        let line = probe.line * size;
        let mut lines = Vec::new();
        let mut words = Vec::new();
        let mut byte = 0;
        for paragraph in text.split('\n') {
            let mut width = 0.;
            for word in paragraph.split_whitespace() {
                let start = byte + text[byte..].find(word).unwrap_or(0);
                byte = start + word.len();
                let metric = face.metrics(word)?;
                let advance = metric.advance * size;
                if width > 0. && width + space + advance > w {
                    lines.push(width);
                    width = 0.;
                }
                if width > 0. {
                    width += space;
                }
                words.push((lines.len(), width, metric, start, word));
                width += advance;
            }
            lines.push(width);
        }
        let top = (h - line * lines.len() as f64) / 2.;
        let count = words.len();
        let characters = animation_characters(text).count();
        let by_char = layer["text_animation"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|a| a["unit"] == "character");
        let mut boxes = Vec::new();
        for (i, (row, x, metric, start, word)) in words.into_iter().enumerate() {
            let advance = metric.advance * size;
            let width = lines[row];
            let left = x + match layer["align"].as_str() {
                Some("left") => 0.,
                Some("right") => w - width,
                _ => (w - width) / 2.,
            };
            let y = top + row as f64 * line;
            let pose = |j| {
                super::text_pose(
                    layer,
                    &style["motion"]["ease"],
                    (i, count),
                    (j, characters),
                    t,
                    duration,
                    w,
                    h,
                )
            };
            if by_char {
                let first = animation_characters(&text[..start]).count();
                let advances = animation_characters(word)
                    .map(|unit| face.metrics(unit))
                    .collect::<Result<Vec<_>>>()?;
                let total: f64 = advances.iter().map(|m| m.advance).sum();
                let mut previous = 0.;
                for (k, glyph) in advances.into_iter().enumerate() {
                    let next = previous
                        + if total > 0. {
                            advance * glyph.advance / total
                        } else {
                            0.
                        };
                    if let Some(b) = glyph
                        .bounds(left + previous, y, next - previous, line, size)
                        .posed(pose(first + k))
                    {
                        boxes.push(b);
                    }
                    previous = next;
                }
            } else if let Some(b) = metric.bounds(left, y, advance, line, size).posed(pose(0)) {
                boxes.push(b);
            }
        }
        Ok(boxes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn draft_measures_ink_outside_a_serif_j_advance() -> Result<()> {
        let style =
            json!({"type":{"body":{"size":0.1,"font":{"bundled":"Source Serif 4 Regular"}}}});
        let mut fonts = DraftFonts::new(Path::new("."), &[], &style, 1080);
        let layer = json!({"style":"body","text":"j","align":"left"});
        let bounds = fonts.measure(&layer, 900., 400., 0., 400.)?;
        assert!(
            bounds[0].left < -1.,
            "negative left bearing must be measured: {bounds:?}"
        );
        Ok(())
    }

    #[test]
    fn character_stagger_keeps_a_combining_cluster_together() -> Result<()> {
        let style = json!({"type":{"title":{"size":0.06,"font":{"bundled":"Inter Regular"}}},
            "motion":{"ease":"linear"}});
        let mut fonts = DraftFonts::new(Path::new("."), &[], &style, 1080);
        let mut layer = json!({"style":"title","text":"e\u{301} A","text_animation":[{
            "unit":"character","direction":"in","duration_ms":40,"stagger_ms":100,
            "from":{"opacity":0},"to":{"opacity":1},"ease":"linear"}]});
        for t in [125., 225.] {
            layer["text"] = json!("é A");
            let composed = fonts.measure(&layer, 900., 400., t, 400.)?;
            layer["text"] = json!("e\u{301} A");
            let decomposed = fonts.measure(&layer, 900., 400., t, 400.)?;
            assert_eq!(
                decomposed.len(),
                composed.len(),
                "visible animated units at {t} ms"
            );
            for (a, b) in composed.iter().zip(&decomposed) {
                assert!((a.left - b.left).abs() < 0.1 && (a.right - b.right).abs() < 0.1);
            }
        }
        Ok(())
    }
}
