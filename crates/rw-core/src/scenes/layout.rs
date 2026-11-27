//! All coordinates here are output pixels. The authored position is the top-left;
//! the anchor changes only the centre of rotation, as it does in the compositor.
use anyhow::{Context, Result};
use rw_agents::scene_v2::{Issue, frame_layer};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

mod measure;
mod shape;
pub(crate) use measure::DraftFonts;

/// Renderer and preflight apply the same stacked word/character animation.
pub fn text_pose(
    layer: &Value,
    default_ease: &Value,
    word: (usize, usize),
    character: (usize, usize),
    t: f64,
    dur: f64,
    w: f64,
    h: f64,
) -> (f64, f64, f64, f64) {
    let (mut opacity, mut scale, mut dx, mut dy) = (1., 1., 0., 0.);
    for a in layer["text_animation"].as_array().into_iter().flatten() {
        let (index, count) = if a["unit"] == "character" {
            character
        } else {
            word
        };
        let stagger = n(a, "stagger_ms", 0.);
        let duration = n(a, "duration_ms", 1.);
        let offset = if a["direction"] == "out" {
            dur - duration - stagger * count.saturating_sub(1) as f64
        } else {
            0.
        };
        let progress = rw_agents::scene_v2::easing(
            a.get("ease").unwrap_or(default_ease),
            ((t - offset - index as f64 * stagger) / duration).clamp(0., 1.),
        );
        let interp = |k, d| {
            let from = n(&a["from"], k, d);
            from + (n(&a["to"], k, d) - from) * progress
        };
        opacity *= interp("opacity", 1.).clamp(0., 1.);
        scale *= interp("scale", 1.).max(0.);
        dx += interp("x", 0.) * w;
        dy += interp("y", 0.) * h;
    }
    (opacity, scale, dx, dy)
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}
impl Bounds {
    pub fn xywh(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }
    /// The compositor contains the entire cropped logo at the centre of its box.
    pub fn contained_logo(w: f64, h: f64, source_w: f64, source_h: f64) -> Self {
        let scale = (w / source_w).min(h / source_h);
        let (dw, dh) = (scale * source_w, scale * source_h);
        Self::xywh((w - dw) * 0.5, (h - dh) * 0.5, dw, dh)
    }
    pub fn posed(self, pose: (f64, f64, f64, f64)) -> Option<Self> {
        let (opacity, scale, dx, dy) = pose;
        if opacity <= 0. || scale <= 0. {
            return None;
        }
        let dw = (self.right - self.left) * (scale - 1.) / 2.;
        let dh = (self.bottom - self.top) * (scale - 1.) / 2.;
        Some(Self {
            left: self.left + dx - dw,
            right: self.right + dx + dw,
            top: self.top + dy - dh,
            bottom: self.bottom + dy + dh,
        })
    }
    fn contains(self, other: Self) -> bool {
        other.left >= self.left - 0.5
            && other.top >= self.top - 0.5
            && other.right <= self.right + 0.5
            && other.bottom <= self.bottom + 0.5
    }
    fn overlaps(self, other: Self) -> bool {
        self.right.min(other.right) - self.left.max(other.left) > 0.5
            && self.bottom.min(other.bottom) - self.top.max(other.top) > 0.5
    }
}

fn n(v: &Value, key: &str, default: f64) -> f64 {
    v[key].as_f64().unwrap_or(default)
}

struct Placement {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    cx: f64,
    cy: f64,
    cos: f64,
    sin: f64,
}
impl Placement {
    fn new(t: &Value, width: u32, height: u32) -> Self {
        let (width, height) = (f64::from(width), f64::from(height));
        let (w, h) = (n(t, "width", 1.) * width, n(t, "height", 1.) * height);
        let (sin, cos) = n(t, "rotation", 0.).to_radians().sin_cos();
        Self {
            x: n(t, "x", 0.) * width,
            y: n(t, "y", 0.) * height,
            w,
            h,
            cx: n(t, "anchor_x", 0.5) * w,
            cy: n(t, "anchor_y", 0.5) * h,
            cos,
            sin,
        }
    }
    fn world(&self, b: Bounds) -> Bounds {
        let mx = (b.left + b.right) * 0.5 - self.cx;
        let my = (b.top + b.bottom) * 0.5 - self.cy;
        let x = self.x + self.cx + self.cos * mx - self.sin * my;
        let y = self.y + self.cy + self.sin * mx + self.cos * my;
        let w = (b.right - b.left) * self.cos.abs() + (b.bottom - b.top) * self.sin.abs();
        let h = (b.right - b.left) * self.sin.abs() + (b.bottom - b.top) * self.cos.abs();
        Bounds::xywh(x - w / 2., y - h / 2., w, h)
    }
    fn local(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x - self.x - self.cx, y - self.y - self.cy);
        (self.cx + self.cos * dx + self.sin * dy, self.cy - self.sin * dx + self.cos * dy)
    }
    fn covers(&self, width: u32, height: u32) -> bool {
        [0., f64::from(width)].iter().all(|x| {
            [0., f64::from(height)].iter().all(|y| {
                let (lx, ly) = self.local(*x, *y);
                lx >= -0.5 && ly >= -0.5 && lx <= self.w + 0.5 && ly <= self.h + 0.5
            })
        })
    }
}

// Authoring has no voice timing yet. Include every keyed time and activity boundary,
// plus intermediate frames for path/easing overshoot. Production checks every output frame.
pub(crate) fn draft_times(scene: &Value) -> (f64, Vec<f64>) {
    let mut times = BTreeSet::from([0_u64]);
    for layer in scene["layers"].as_array().into_iter().flatten() {
        let start = layer["start_ms"].as_u64().unwrap_or(0);
        times.insert(start);
        if let Some(end) = layer["end_ms"].as_u64() {
            times.insert(end.saturating_sub(1));
            times.insert(end);
        }
        for track in layer["keyframes"].as_array().into_iter().flatten() {
            for key in track["keys"].as_array().into_iter().flatten() {
                times.insert(start.saturating_add(key["at_ms"].as_u64().unwrap_or(0)));
            }
        }
        let chars = rw_agents::scene_v2::animation_characters(layer["text"].as_str().unwrap_or("")).count() as u64;
        for anim in layer["text_animation"].as_array().into_iter().flatten() {
            times.insert(
                start
                    .saturating_add(anim["duration_ms"].as_u64().unwrap_or(0))
                    .saturating_add(
                        chars
                            .saturating_sub(1)
                            .saturating_mul(anim["stagger_ms"].as_u64().unwrap_or(0)),
                    ),
            );
        }
    }
    let duration = scene["timing"]["duration_ms"]
        .as_u64()
        .unwrap_or_else(|| times.last().copied().unwrap_or(0).saturating_add(2000));
    times.insert(duration.saturating_sub(1));
    let points: Vec<_> = times.into_iter().filter(|t| *t < duration).collect();
    let mut samples = vec![0.];
    if animated(scene) {
        for pair in points.windows(2) {
            let span = pair[1] - pair[0];
            let count = (span.div_ceil(16)).clamp(1, 120);
            for i in 1..=count {
                samples.push(pair[0] as f64 + span as f64 * i as f64 / count as f64);
            }
        }
    }
    (duration as f64, samples)
}
pub fn animated(scene: &Value) -> bool {
    scene["layers"].as_array().into_iter().flatten().any(|l| {
        [
            "keyframes",
            "motion_path",
            "text_animation",
            "start_ms",
            "end_ms",
        ]
        .iter()
        .any(|k| l.get(k).is_some())
    })
}

/// Validate a scene at the requested frame instants. The shaper returns local occupied
/// text rectangles, before clipping, with per-unit animation already applied.
pub fn check_scene(
    scene: &Value,
    scene_index: usize,
    style: &Value,
    width: u32,
    height: u32,
    duration: f64,
    times: impl IntoIterator<Item = f64>,
    mut measure: impl FnMut(&Value, f64, f64, f64, f64) -> Result<Vec<Bounds>>,
    mut logo_size: impl FnMut(&Value) -> Result<Option<(f64, f64)>>,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut seen = BTreeSet::new();
    let mut logo_sizes = HashMap::new();
    let canvas = Bounds::xywh(0., 0., width.into(), height.into());
    let safe = Bounds::xywh(
        f64::from(width) * 0.05,
        f64::from(height) * 0.05,
        f64::from(width) * 0.9,
        f64::from(height) * 0.9,
    );
    for t in times {
        let mut blockers: Vec<(usize, &str, bool, bool, Vec<Bounds>)> = Vec::new();
        for (i, layer) in scene["layers"].as_array().into_iter().flatten().enumerate() {
            let Some((v, _)) = frame_layer(scene, layer, Some(style), t, duration) else {
                continue;
            };
            if n(&v, "opacity", 1.) <= 0. {
                continue;
            }
            let id = layer["id"].as_str().unwrap_or("layer");
            let mut issue = |key: String, repair: String| {
                if seen.insert((i, key)) {
                    issues.push(Issue::new(
                        format!("/scenes/{scene_index}/layers/{i}/transform"),
                        format!(
                            "Revise scene {:?}, layer {id:?} at {:.0} ms. {repair}",
                            scene["id"].as_str().unwrap_or("scene"),
                            t
                        ),
                    ));
                }
            };
            let place = Placement::new(&v["transform"], width, height);
            let local = Bounds::xywh(0., 0., place.w, place.h);
            let world = place.world(local);
            let full = place.covers(width, height);
            let text = v["kind"] == "text";
            let boxes = if text {
                let start = n(layer, "start_ms", 0.);
                let length = n(layer, "end_ms", duration) - start;
                match measure(&v, place.w, place.h, t - start, length) {
                    Ok(rects) => {
                        if rects.iter().any(|r| !local.contains(*r)) {
                            issue("clip".into(),"The text does not fit its layer. Enlarge the box, use a smaller type size, shorten the copy or reduce its animation travel.".into());
                        }
                        let rects: Vec<_> = rects.into_iter().map(|r| place.world(r)).collect();
                        if rects.iter().any(|r| !safe.contains(*r)) {
                            issue("safe".into(),"Move or resize the text so its visible letters stay inside the 5% title-safe area. x and y are the top-left of the layer.".into());
                        }
                        rects
                    }
                    Err(e) => {
                        issue("shape".into(), e.to_string());
                        continue;
                    }
                }
            } else {
                if !canvas.contains(world) && !full {
                    issue("frame".into(),"Part of the layer leaves the frame. Move its top-left corner or reduce its size; a full-bleed background must cover all four corners.".into());
                }
                if v["kind"] == "shape" && shape::opaque(&v, style) {
                    for (other, other_id, is_text, _, rects) in &blockers {
                        if *is_text && rects.iter().any(|r| shape::hides(&v, &place, *r)) {
                            issue(format!("covers-{other}"), format!(
                                "The foreground shape hides text in layer {other_id:?}. Move the shape behind the text or give it separate space."
                            ));
                        }
                    }
                }
                if v["kind"] == "logo" {
                    let key = if v["source"] == "brand" { "brand" } else { v["asset"].as_str().unwrap_or("") };
                    let size = logo_sizes.entry(key.to_owned()).or_insert_with(|| {
                        logo_size(&v).map_err(|e| e.to_string())
                    });
                    match size {
                        Ok(Some((sw, sh))) => {
                            let crop = &v["crop"];
                            vec![place.world(Bounds::contained_logo(place.w, place.h,
                                *sw * n(crop, "width", 1.), *sh * n(crop, "height", 1.)))]
                        }
                        Ok(None) => vec![world],
                        Err(message) => { issue("logo".into(), message.clone()); continue; }
                    }
                } else {
                    vec![world]
                }
            };
            if text
                || matches!(
                    v["kind"].as_str(),
                    Some("photo" | "video" | "logo" | "chart")
                )
            {
                for (other, other_id, other_text, other_full, rects) in &blockers {
                    if !text && !other_text || text && !other_text && *other_full {
                        continue;
                    }
                    if boxes.iter().any(|a| rects.iter().any(|b| a.overlaps(*b))) {
                        issue(
                            format!("overlap-{other}"),
                            format!(
                                "It overlaps layer {other_id:?}. Give the text and the other foreground content separate space, or show them at different times."
                            ),
                        );
                    }
                }
                let background = full && matches!(v["kind"].as_str(), Some("photo" | "video"));
                blockers.push((i, id, text, background, boxes));
            }
        }
    }
    issues
}

pub(crate) fn draft_checks(
    folder: &std::path::Path,
    rows: &[Value],
    script: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
    aspect: &str,
    previous: Option<&Value>,
) -> Result<Vec<Issue>> {
    let style = super::resolved_style(style, brand)?;
    let format = crate::format::dimensions(aspect)?;
    let mut fonts = DraftFonts::new(folder, rows, &style, format.1);
    let mut issues = Vec::new();
    let previous: std::collections::HashMap<_, _> = previous
        .and_then(|s| s["scenes"].as_array())
        .into_iter().flatten()
        .filter_map(|scene| scene["id"].as_str().map(|id| (id, scene)))
        .collect();
    for (i, scene) in script["scenes"]
        .as_array()
        .context("Missing scenes.")?
        .iter()
        .enumerate()
    {
        if scene["id"].as_str().and_then(|id| previous.get(id)).is_some_and(|old| *old == scene) {
            continue;
        }
        let (duration, times) = draft_times(scene);
        issues.extend(check_scene(
            scene,
            i,
            &style,
            format.0,
            format.1,
            duration,
            times,
            |layer, w, h, t, len| fonts.measure(layer, w, h, t, len),
            |layer| super::indexed_logo_size(layer, rows, brand),
        ));
    }
    Ok(issues)
}
