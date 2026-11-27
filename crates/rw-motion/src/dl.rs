//! Display list: what a scene script records for one frame, and how it is played onto a Skia canvas.
//!
//! The script never touches Skia directly. Each `render(t)` call records a flat list of commands in
//! logical canvas units. Playback applies the output scale uniformly to both axes.
//! Recording and playback are separate so we can time the JS and the drawing independently, and so the
//! same list can be replayed on any backend (GPU or CPU raster).

#![allow(deprecated)] // gradient_shader: the newer `gradient` module is equivalent

use skia_safe::{
    BlendMode, Canvas, Color4f, Data, MaskFilter, Paint, PaintCap, PaintJoin, PaintStyle, Path, PathEffect,
    Point, RRect, Rect, RuntimeEffect, Shader, TextBlob, TileMode, canvas::SaveLayerRec, gradient_shader,
    image_filters, BlurStyle,
};

/// How the display list is played. Both settings are pure functions of the list, so determinism holds.
#[derive(Clone, Copy, Debug)]
pub struct PlayOpts {
    /// Filled rect / rounded rect / circle glows and blurs are drawn by one analytic shader quad each
    /// instead of Skia's generic mask-filter blur (which renders and blurs an offscreen mask per shape
    /// whenever the blur is large against the shape, as it is for every glowing unit).
    pub fast_glow: bool,
    /// Ordered dither on gradient fills. Off by default: every dithered layer uses the same screen
    /// pattern, so the five stacked backdrop gradients add up to a visible +-2.5 level screen-door
    /// texture and double the PNG size. The right fix is one dither (or none) after a 16-bit float render.
    pub dither: bool,
}

impl Default for PlayOpts {
    fn default() -> Self {
        Self { fast_glow: true, dither: false }
    }
}

/// Gaussian blur of a filled rounded box, evaluated per pixel: the x extent of each box row is
/// integrated exactly (erf) and the rows are integrated numerically (8 midpoint samples inside 3 sigma).
/// All values are in the local units of the draw, so the canvas matrix (output scale, camera, rotation)
/// applies to the glow exactly as it does to the shape.
const SOFT_BOX_SKSL: &str = r#"
uniform float4 box;   // centre x, centre y, half width, half height
uniform float4 rs;    // corner radius, sigma, unused, unused
uniform float4 color; // unpremultiplied rgba

float2 erf2(float2 x) {
    float2 s = sign(x);
    float2 a = abs(x);
    float2 d = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    d *= d;
    return s - s / (d * d);
}

half4 main(float2 p) {
    float2 q = p - box.xy;
    float hx = box.z;
    float hy = box.w;
    float r = rs.x;
    float sigma = rs.y;
    float k = 0.70710678 / sigma;
    float lo = clamp(q.y - 3.0 * sigma, -hy, hy);
    float hi = clamp(q.y + 3.0 * sigma, -hy, hy);
    float step = (hi - lo) / 8.0;
    float y = lo + 0.5 * step;
    float v = 0.0;
    for (int i = 0; i < 8; i++) {
        float d = min(hy - r - abs(y), 0.0);
        float w = hx - r + sqrt(max(0.0, r * r - d * d));
        float2 e = erf2((q.x + float2(-w, w)) * k);
        float dy = q.y - y;
        v += 0.5 * (e.y - e.x) * exp(-0.5 * dy * dy / (sigma * sigma));
        y += step;
    }
    v *= 0.39894228 / sigma * step;
    float a = clamp(v, 0.0, 1.0) * color.a;
    return half4(half3(color.rgb * a), half(a));
}
"#;

thread_local! {
    static SOFT_BOX: RuntimeEffect = {
        let fx = RuntimeEffect::make_for_shader(SOFT_BOX_SKSL, None).expect("soft box SkSL");
        assert_eq!(fx.uniform_size(), 48, "soft box uniform layout");
        fx
    };
}

/// (centre, half size, corner radius) for shapes the analytic shader covers.
fn soft_box_geometry(shape: &Shape) -> Option<([f32; 2], [f32; 2], f32)> {
    match shape {
        Shape::Rect(r) => Some(([r.center_x(), r.center_y()], [r.width() * 0.5, r.height() * 0.5], 0.0)),
        Shape::Circle(x, y, r) => Some(([*x, *y], [*r, *r], *r)),
        Shape::RRect(rr) => {
            let b = rr.rect();
            let (hx, hy) = (b.width() * 0.5, b.height() * 0.5);
            if rr.is_rect() {
                return Some(([b.center_x(), b.center_y()], [hx, hy], 0.0));
            }
            if !(rr.is_simple() || rr.is_oval()) {
                return None;
            }
            let rad = rr.simple_radii();
            if (rad.x - rad.y).abs() > 1e-3 {
                return None;
            }
            Some(([b.center_x(), b.center_y()], [hx, hy], rad.x.min(hx).min(hy)))
        }
        _ => None,
    }
}

/// Draws the gaussian-blurred filled shape as one shader quad. Returns false when the shape or the
/// paint is outside what the shader covers, and the caller falls back to Skia's mask filter.
fn draw_soft_box(canvas: &Canvas, shape: &Shape, spec: &PaintSpec, color: Color4f, sigma: f32) -> bool {
    if spec.stroke.is_some() || sigma <= 0.01 {
        return false;
    }
    let Some((c, h, r)) = soft_box_geometry(shape) else { return false };
    if h[0] <= 0.0 || h[1] <= 0.0 {
        return true; // nothing to draw
    }
    let u: [f32; 12] = [c[0], c[1], h[0], h[1], r, sigma, 0.0, 0.0, color.r, color.g, color.b, color.a];
    let bytes = unsafe { std::slice::from_raw_parts(u.as_ptr() as *const u8, 48) };
    let Some(shader) = SOFT_BOX.with(|fx| fx.make_shader(Data::new_copy(bytes), &[], None)) else { return false };
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_shader(shader);
    paint.set_blend_mode(spec.blend);
    let o = 3.0 * sigma;
    canvas.draw_rect(Rect::from_ltrb(c[0] - h[0] - o, c[1] - h[1] - o, c[0] + h[0] + o, c[1] + h[1] + o), &paint);
    true
}

#[derive(Clone, Debug)]
pub enum Grad {
    Linear { p0: (f32, f32), p1: (f32, f32), colors: Vec<Color4f>, stops: Vec<f32> },
    Radial { c: (f32, f32), r: f32, colors: Vec<Color4f>, stops: Vec<f32> },
}

/// A resolved paint. `color.a` already includes the recorder's global alpha.
#[derive(Clone, Debug)]
pub struct PaintSpec {
    pub color: Color4f,
    pub stroke: Option<f32>,
    pub cap: PaintCap,
    pub join: PaintJoin,
    pub grad: Option<Grad>,
    /// canvas-style shadowBlur glow drawn under the shape (sigma = glow / 2), in logical px
    pub glow: f32,
    pub glow_color: Option<Color4f>,
    /// blur the shape itself (mask-filter sigma, logical px)
    pub blur: f32,
    pub dash: Option<(f32, f32)>,
    /// draw-on: keep [start, stop] of the path length (0..1)
    pub trim: Option<(f32, f32)>,
    pub blend: BlendMode,
}

impl Default for PaintSpec {
    fn default() -> Self {
        Self {
            color: Color4f::new(1.0, 1.0, 1.0, 1.0),
            stroke: None,
            cap: PaintCap::Butt,
            join: PaintJoin::Miter,
            grad: None,
            glow: 0.0,
            glow_color: None,
            blur: 0.0,
            dash: None,
            trim: None,
            blend: BlendMode::SrcOver,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Rect(Rect),
    RRect(RRect),
    Circle(f32, f32, f32),
    Path(Path),
    Text(TextBlob, f32, f32),
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Save,
    Restore,
    /// saveLayer with an optional image filter: gaussian blur of the whole group and/or a glow
    /// (drop shadow at offset 0) behind it. Closed by Restore.
    Layer { alpha: f32, blur: f32, glow: f32, glow_color: Color4f },
    Translate(f32, f32),
    Scale(f32, f32),
    Rotate(f32), // degrees
    ClipRect(Rect),
    ClipRRect(RRect),
    ClipPath(Path),
    Draw(Shape, u32),
}

#[derive(Debug)]
pub struct DisplayList {
    pub cmds: Vec<Cmd>,
    pub paints: Vec<PaintSpec>,
    pub clear: Color4f,
}

impl Default for DisplayList {
    fn default() -> Self {
        Self { cmds: Vec::new(), paints: Vec::new(), clear: Color4f::new(0.0, 0.0, 0.0, 1.0) }
    }
}

impl DisplayList {
    pub fn clear(&mut self) {
        self.cmds.clear();
        self.paints.clear();
        self.clear = Color4f::new(0.0, 0.0, 0.0, 1.0);
    }

    /// Plays the list onto `canvas`. `scale` maps logical units to device pixels.
    pub fn play(&self, canvas: &Canvas, scale: f32, opts: PlayOpts) {
        canvas.save();
        canvas.reset_matrix();
        canvas.clear(self.clear);
        canvas.scale((scale, scale));
        let mut paint = Paint::default();
        for cmd in &self.cmds {
            match cmd {
                Cmd::Save => {
                    canvas.save();
                }
                Cmd::Restore => {
                    canvas.restore();
                }
                Cmd::Layer { alpha, blur, glow, glow_color } => {
                    let mut lp = Paint::default();
                    lp.set_alpha_f(*alpha);
                    let mut filter = None;
                    if *blur > 0.0 {
                        filter = image_filters::blur((*blur, *blur), TileMode::Decal, None, None);
                    }
                    if *glow > 0.0 {
                        let s = *glow * 0.5;
                        filter = image_filters::drop_shadow((0.0, 0.0), (s, s), *glow_color, None, filter, None);
                    }
                    if let Some(f) = filter {
                        lp.set_image_filter(f);
                    }
                    canvas.save_layer(&SaveLayerRec::default().paint(&lp));
                }
                Cmd::Translate(x, y) => {
                    canvas.translate((*x, *y));
                }
                Cmd::Scale(x, y) => {
                    canvas.scale((*x, *y));
                }
                Cmd::Rotate(d) => {
                    canvas.rotate(*d, None);
                }
                Cmd::ClipRect(r) => {
                    canvas.clip_rect(*r, None, true);
                }
                Cmd::ClipRRect(r) => {
                    canvas.clip_rrect(*r, None, true);
                }
                Cmd::ClipPath(p) => {
                    canvas.clip_path(p, None, true);
                }
                Cmd::Draw(shape, pi) => {
                    let spec = &self.paints[*pi as usize];
                    if spec.glow > 0.0 {
                        // a shape glows in its glow colour (or its own colour) at the paint's alpha
                        let mut gc = spec.glow_color.unwrap_or(spec.color);
                        gc.a *= spec.color.a.min(1.0);
                        let sigma = spec.glow * 0.5;
                        if !(opts.fast_glow && draw_soft_box(canvas, shape, spec, gc, sigma)) {
                            setup_paint(&mut paint, spec, Some(gc), opts);
                            paint.set_mask_filter(MaskFilter::blur(BlurStyle::Normal, sigma, true));
                            draw_shape(canvas, shape, &paint);
                        }
                    }
                    if spec.blur > 0.0 {
                        if opts.fast_glow
                            && spec.grad.is_none()
                            && draw_soft_box(canvas, shape, spec, spec.color, spec.blur)
                        {
                            continue;
                        }
                        setup_paint(&mut paint, spec, None, opts);
                        paint.set_mask_filter(MaskFilter::blur(BlurStyle::Normal, spec.blur, true));
                    } else {
                        setup_paint(&mut paint, spec, None, opts);
                    }
                    draw_shape(canvas, shape, &paint);
                }
            }
        }
        canvas.restore();
    }
}

fn setup_paint(paint: &mut Paint, spec: &PaintSpec, glow_color: Option<Color4f>, opts: PlayOpts) {
    paint.reset();
    paint.set_anti_alias(true);
    paint.set_dither(opts.dither && glow_color.is_none() && spec.grad.is_some());
    match glow_color {
        Some(c) => {
            paint.set_color4f(c, None);
        }
        None => {
            paint.set_color4f(spec.color, None);
            if let Some(g) = &spec.grad {
                paint.set_shader(make_shader(g));
                paint.set_alpha_f(spec.color.a);
            }
        }
    }
    if let Some(w) = spec.stroke {
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(w);
        paint.set_stroke_cap(spec.cap);
        paint.set_stroke_join(spec.join);
    }
    let mut pe: Option<PathEffect> = None;
    if let Some((a, b)) = spec.trim {
        pe = PathEffect::trim(a.clamp(0.0, 1.0), b.clamp(0.0, 1.0), None);
    }
    if let Some((on, off)) = spec.dash {
        let d = PathEffect::dash(&[on, off], 0.0);
        pe = match (pe, d) {
            (Some(t), Some(d)) => Some(PathEffect::compose(d, t)),
            (a, b) => a.or(b),
        };
    }
    if let Some(pe) = pe {
        paint.set_path_effect(pe);
    }
    paint.set_blend_mode(spec.blend);
}

fn make_shader(g: &Grad) -> Option<Shader> {
    match g {
        Grad::Linear { p0, p1, colors, stops } => gradient_shader::linear(
            (Point::new(p0.0, p0.1), Point::new(p1.0, p1.1)),
            gradient_shader::GradientShaderColors::ColorsInSpace(colors, None),
            Some(stops.as_slice()),
            TileMode::Clamp,
            None,
            None,
        ),
        Grad::Radial { c, r, colors, stops } => gradient_shader::radial(
            Point::new(c.0, c.1),
            *r,
            gradient_shader::GradientShaderColors::ColorsInSpace(colors, None),
            Some(stops.as_slice()),
            TileMode::Clamp,
            None,
            None,
        ),
    }
}

fn draw_shape(canvas: &Canvas, shape: &Shape, paint: &Paint) {
    match shape {
        Shape::Rect(r) => {
            canvas.draw_rect(*r, paint);
        }
        Shape::RRect(r) => {
            canvas.draw_rrect(*r, paint);
        }
        Shape::Circle(x, y, r) => {
            canvas.draw_circle((*x, *y), *r, paint);
        }
        Shape::Path(p) => {
            canvas.draw_path(p, paint);
        }
        Shape::Text(blob, x, y) => {
            canvas.draw_text_blob(blob, (*x, *y), paint);
        }
    }
}
