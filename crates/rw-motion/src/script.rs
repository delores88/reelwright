//! QuickJS scene host. A scene script defines `scene = { duration, fps, render(t) }` and draws through
//! the global `g` object. Every call records into a display list; nothing here touches the GPU.
//!
//! Determinism: `Math.random` and `Date` are removed before any script runs, so a frame can only
//! depend on `t` (and on deterministic helpers such as `hash`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rquickjs::{
    Array, CatchResultExt, Context, Ctx, Function, Object, Persistent, Runtime, Value,
    function::Opt,
};
use skia_safe::{BlendMode, Color4f, Font, GlyphId, PaintCap, PaintJoin, Path, PathBuilder, RRect, Rect, TextBlob};

use crate::dl::{Cmd, DisplayList, Grad, PaintSpec, Shape};
use crate::fonts::Fonts;

pub struct SceneMeta {
    pub duration: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
}

struct Recorder {
    dl: DisplayList,
    alpha: Vec<f32>,
    fonts: Fonts,
    font_cache: HashMap<(u32, u32), Font>,
}

impl Recorder {
    fn a(&self) -> f32 {
        *self.alpha.last().unwrap_or(&1.0)
    }
    fn push(&mut self, c: Cmd) {
        self.dl.cmds.push(c);
    }
    fn draw(&mut self, s: Shape, p: PaintSpec) {
        if p.color.a <= 0.0005 {
            return;
        }
        let i = self.dl.paints.len() as u32;
        self.dl.paints.push(p);
        self.dl.cmds.push(Cmd::Draw(s, i));
    }
    fn font(&mut self, size: f32, weight: f32) -> Font {
        let key = (size.to_bits(), weight as u32);
        if let Some(f) = self.font_cache.get(&key) {
            return f.clone();
        }
        let f = self.fonts.font(size, weight);
        self.font_cache.insert(key, f.clone());
        f
    }
}

pub struct Scene {
    // drop order matters: the persistent function, then the context, then the runtime
    render_fn: Persistent<Function<'static>>,
    ctx: Context,
    rec: Rc<RefCell<Recorder>>,
    pub meta: SceneMeta,
    _rt: Runtime,
}

fn js_err(ctx: &Ctx<'_>, e: rquickjs::Error) -> anyhow::Error {
    if let rquickjs::Error::Exception = e {
        let v = ctx.catch();
        if let Some(ex) = v.as_exception() {
            return anyhow::anyhow!(
                "JS exception: {}\n{}",
                ex.message().unwrap_or_default(),
                ex.stack().unwrap_or_default()
            );
        }
        return anyhow::anyhow!("JS exception: {:?}", v);
    }
    anyhow::anyhow!("JS error: {e}")
}

/// '#RGB', '#RRGGBB', '#RRGGBBAA' or [r,g,b,a] with components 0..1.
fn parse_color(v: &Value<'_>) -> Option<Color4f> {
    if let Some(s) = v.as_string() {
        let s = s.to_string().ok()?;
        let h = s.strip_prefix('#')?;
        let n = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|x| x as f32 / 255.0);
        return match h.len() {
            3 => {
                let d = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|x| (x * 17) as f32 / 255.0);
                Some(Color4f::new(d(0)?, d(1)?, d(2)?, 1.0))
            }
            6 => Some(Color4f::new(n(0)?, n(2)?, n(4)?, 1.0)),
            8 => Some(Color4f::new(n(0)?, n(2)?, n(4)?, n(6)?)),
            _ => None,
        };
    }
    if let Some(a) = v.as_array() {
        let g = |i: usize| a.get::<f64>(i).ok().map(|x| x as f32);
        return Some(Color4f::new(g(0)?, g(1)?, g(2)?, g(3).unwrap_or(1.0)));
    }
    None
}

fn num(v: &Value<'_>) -> f32 {
    v.as_number().unwrap_or(0.0) as f32
}

fn parse_grad(o: &Object<'_>) -> rquickjs::Result<Option<Grad>> {
    let kind: String = o.get::<_, Option<String>>("type")?.unwrap_or_else(|| "linear".into());
    let cols: Array = o.get("colors")?;
    let mut colors = Vec::with_capacity(cols.len());
    for c in cols.iter::<Value>() {
        colors.push(parse_color(&c?).unwrap_or(Color4f::new(0.0, 0.0, 0.0, 0.0)));
    }
    let stops: Vec<f32> = match o.get::<_, Option<Vec<f64>>>("stops")? {
        Some(s) => s.into_iter().map(|x| x as f32).collect(),
        None => {
            let n = colors.len().max(2) - 1;
            (0..colors.len()).map(|i| i as f32 / n as f32).collect()
        }
    };
    let f = |k: &str| -> rquickjs::Result<f32> { Ok(o.get::<_, Option<f64>>(k)?.unwrap_or(0.0) as f32) };
    Ok(Some(if kind == "radial" {
        Grad::Radial { c: (f("cx")?, f("cy")?), r: f("r")?, colors, stops }
    } else {
        Grad::Linear { p0: (f("x0")?, f("y0")?), p1: (f("x1")?, f("y1")?), colors, stops }
    }))
}

/// Paint object: {color, alpha, stroke, cap, join, grad, glow, glowColor, blur, dash, trim, blend}
fn parse_paint(o: Option<&Object<'_>>, global_alpha: f32) -> rquickjs::Result<PaintSpec> {
    let mut p = PaintSpec::default();
    let mut alpha = 1.0f32;
    if let Some(o) = o {
        for kv in o.props::<String, Value>() {
            let (k, v) = kv?;
            match k.as_str() {
                "color" => {
                    if let Some(c) = parse_color(&v) {
                        p.color = c;
                    }
                }
                "alpha" => alpha = num(&v),
                "stroke" => p.stroke = Some(num(&v)),
                "cap" => {
                    p.cap = match v.as_string().and_then(|s| s.to_string().ok()).as_deref() {
                        Some("round") => PaintCap::Round,
                        Some("square") => PaintCap::Square,
                        _ => PaintCap::Butt,
                    }
                }
                "join" => {
                    p.join = match v.as_string().and_then(|s| s.to_string().ok()).as_deref() {
                        Some("round") => PaintJoin::Round,
                        Some("bevel") => PaintJoin::Bevel,
                        _ => PaintJoin::Miter,
                    }
                }
                "grad" => {
                    if let Some(go) = v.as_object() {
                        p.grad = parse_grad(go)?;
                    }
                }
                "glow" => p.glow = num(&v),
                "glowColor" => p.glow_color = parse_color(&v),
                "blur" => p.blur = num(&v),
                "dash" => {
                    if let Some(a) = v.as_array() {
                        p.dash = Some((a.get::<f64>(0)? as f32, a.get::<f64>(1)? as f32));
                    }
                }
                "trim" => {
                    if let Some(a) = v.as_array() {
                        p.trim = Some((a.get::<f64>(0)? as f32, a.get::<f64>(1)? as f32));
                    } else if let Some(x) = v.as_number() {
                        p.trim = Some((0.0, x as f32));
                    }
                }
                "blend" => {
                    p.blend = match v.as_string().and_then(|s| s.to_string().ok()).as_deref() {
                        Some("plus") | Some("add") => BlendMode::Plus,
                        Some("screen") => BlendMode::Screen,
                        Some("multiply") => BlendMode::Multiply,
                        _ => BlendMode::SrcOver,
                    }
                }
                _ => {}
            }
        }
    }
    p.color.a *= alpha.clamp(0.0, 1.0) * global_alpha;
    if let Some(gc) = &mut p.glow_color {
        // glow colour alpha is applied on top of the paint alpha at playback
        gc.a = gc.a.clamp(0.0, 1.0);
    }
    Ok(p)
}

/// Flat path ops: 0 M x y | 1 L x y | 2 Q cx cy x y | 3 C c1x c1y c2x c2y x y | 4 Z
fn build_path(ops: &[f64]) -> Path {
    let mut b = PathBuilder::new();
    let mut i = 0;
    let f = |i: usize| ops.get(i).copied().unwrap_or(0.0) as f32;
    while i < ops.len() {
        match ops[i] as i32 {
            0 => {
                b.move_to((f(i + 1), f(i + 2)));
                i += 3;
            }
            1 => {
                b.line_to((f(i + 1), f(i + 2)));
                i += 3;
            }
            2 => {
                b.quad_to((f(i + 1), f(i + 2)), (f(i + 3), f(i + 4)));
                i += 5;
            }
            3 => {
                b.cubic_to((f(i + 1), f(i + 2)), (f(i + 3), f(i + 4)), (f(i + 5), f(i + 6)));
                i += 7;
            }
            4 => {
                b.close();
                i += 1;
            }
            _ => break,
        }
    }
    b.detach()
}

struct FontSpec {
    size: f32,
    weight: f32,
    align: f32, // 0 left, 0.5 center, 1 right
    middle: bool,
    tracking: f32,
}

fn parse_font(o: Option<&Object<'_>>) -> rquickjs::Result<FontSpec> {
    let mut f = FontSpec { size: 32.0, weight: 600.0, align: 0.0, middle: false, tracking: 0.0 };
    if let Some(o) = o {
        for kv in o.props::<String, Value>() {
            let (k, v) = kv?;
            match k.as_str() {
                "size" => f.size = num(&v),
                "weight" => f.weight = num(&v),
                "tracking" => f.tracking = num(&v),
                "align" => {
                    f.align = match v.as_string().and_then(|s| s.to_string().ok()).as_deref() {
                        Some("center") => 0.5,
                        Some("right") => 1.0,
                        _ => 0.0,
                    }
                }
                "base" => f.middle = v.as_string().and_then(|s| s.to_string().ok()).as_deref() == Some("middle"),
                _ => {}
            }
        }
    }
    Ok(f)
}

/// Lays out `s` with tracking; returns (blob, width, x offset for alignment, y offset for baseline).
fn layout(rec: &mut Recorder, s: &str, fs: &FontSpec) -> Option<(TextBlob, f32, f32)> {
    let font = rec.font(fs.size, fs.weight);
    let glyphs: Vec<GlyphId> = font.str_to_glyphs_vec(s);
    if glyphs.is_empty() {
        return None;
    }
    let mut widths = vec![0.0f32; glyphs.len()];
    font.get_widths(&glyphs, &mut widths);
    let mut xs = Vec::with_capacity(glyphs.len());
    let mut x = 0.0f32;
    for w in &widths {
        xs.push(x);
        x += w + fs.tracking;
    }
    let width = x - fs.tracking;
    let dy = if fs.middle {
        let (_, m) = font.metrics();
        -(m.ascent + m.descent) * 0.5
    } else {
        0.0
    };
    let blob = TextBlob::from_pos_text_h(glyphs.as_slice(), &xs, 0.0, &font)?;
    Some((blob, width, dy))
}

macro_rules! reg {
    ($ctx:expr, $obj:expr, $name:literal, $f:expr) => {
        $obj.set($name, Function::new($ctx.clone(), $f)?.with_name($name)?)?;
    };
}

impl Scene {
    /// Loads the prelude (helpers) and the scene script.
    pub fn load(prelude: &str, scene_src: &str, scene_name: &str) -> anyhow::Result<Self> {
        let rt = Runtime::new()?;
        rt.set_memory_limit(256 << 20);
        let ctx = Context::full(&rt)?;
        let rec = Rc::new(RefCell::new(Recorder {
            dl: DisplayList::default(),
            alpha: vec![1.0],
            fonts: Fonts::load()?,
            font_cache: HashMap::new(),
        }));
        let (render_fn, meta) = ctx.with(|ctx| -> anyhow::Result<_> {
            Self::install(&ctx, &rec).map_err(|e| js_err(&ctx, e))?;
            ctx.eval::<(), _>(prelude).catch(&ctx).map_err(|e| anyhow::anyhow!("prelude: {e}"))?;
            let mut opts = rquickjs::context::EvalOptions::default();
            opts.global = true;
            opts.strict = true;
            opts.filename = Some(scene_name.to_string());
            ctx.eval_with_options::<(), _>(scene_src, opts)
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{scene_name}: {e}"))?;
            let scene: Object = ctx.globals().get("scene").map_err(|e| js_err(&ctx, e))?;
            let render: Function = scene.get("render").map_err(|e| js_err(&ctx, e))?;
            let g = |k: &str, d: f64| scene.get::<_, Option<f64>>(k).ok().flatten().unwrap_or(d);
            let meta = SceneMeta {
                duration: g("duration", 6.0),
                fps: g("fps", 60.0),
                width: g("width", 1920.0) as u32,
                height: g("height", 1080.0) as u32,
            };
            Ok((Persistent::save(&ctx, render), meta))
        })?;
        Ok(Self { _rt: rt, ctx, rec, render_fn, meta })
    }

    fn install<'js>(ctx: &Ctx<'js>, rec: &Rc<RefCell<Recorder>>) -> rquickjs::Result<()> {
        let g = Object::new(ctx.clone())?;
        let r = rec.clone();
        reg!(ctx, g, "save", move || {
            let mut r = r.borrow_mut();
            let a = r.a();
            r.alpha.push(a);
            r.push(Cmd::Save);
        });
        let r = rec.clone();
        reg!(ctx, g, "restore", move || {
            let mut r = r.borrow_mut();
            if r.alpha.len() > 1 {
                r.alpha.pop();
                r.push(Cmd::Restore);
            }
        });
        let r = rec.clone();
        reg!(ctx, g, "alpha", move |a: f64| {
            let mut r = r.borrow_mut();
            if let Some(x) = r.alpha.last_mut() {
                *x *= (a as f32).clamp(0.0, 1.0);
            }
        });
        // layer({alpha, blur, glow, glowColor}): a group composited through image filters
        let r = rec.clone();
        reg!(ctx, g, "layer", move |o: Opt<Object<'js>>| -> rquickjs::Result<()> {
            let mut r = r.borrow_mut();
            let (mut alpha, mut blur, mut glow, mut gc) = (1.0f32, 0.0f32, 0.0f32, Color4f::new(1.0, 1.0, 1.0, 1.0));
            if let Some(o) = o.0.as_ref() {
                for kv in o.props::<String, Value>() {
                    let (k, v) = kv?;
                    match k.as_str() {
                        "alpha" => alpha = num(&v),
                        "blur" => blur = num(&v),
                        "glow" => glow = num(&v),
                        "glowColor" => gc = parse_color(&v).unwrap_or(gc),
                        _ => {}
                    }
                }
            }
            let ga = r.a();
            r.alpha.push(1.0); // the layer's alpha is applied at composite time
            r.push(Cmd::Layer { alpha: (alpha * ga).clamp(0.0, 1.0), blur, glow, glow_color: gc });
            Ok(())
        });
        let r = rec.clone();
        reg!(ctx, g, "translate", move |x: f64, y: f64| r.borrow_mut().push(Cmd::Translate(x as f32, y as f32)));
        let r = rec.clone();
        reg!(ctx, g, "scale", move |x: f64, y: Opt<f64>| {
            r.borrow_mut().push(Cmd::Scale(x as f32, y.0.unwrap_or(x) as f32))
        });
        let r = rec.clone();
        reg!(ctx, g, "rotate", move |rad: f64| r.borrow_mut().push(Cmd::Rotate((rad as f32).to_degrees())));
        let r = rec.clone();
        reg!(ctx, g, "clipRect", move |x: f64, y: f64, w: f64, h: f64| {
            r.borrow_mut().push(Cmd::ClipRect(Rect::from_xywh(x as f32, y as f32, w as f32, h as f32)))
        });
        let r = rec.clone();
        reg!(ctx, g, "clipRRect", move |x: f64, y: f64, w: f64, h: f64, rad: f64| {
            let rr = RRect::new_rect_xy(Rect::from_xywh(x as f32, y as f32, w as f32, h as f32), rad as f32, rad as f32);
            r.borrow_mut().push(Cmd::ClipRRect(rr))
        });
        let r = rec.clone();
        reg!(ctx, g, "clipPath", move |ops: Vec<f64>| r.borrow_mut().push(Cmd::ClipPath(build_path(&ops))));
        let r = rec.clone();
        reg!(ctx, g, "clear", move |c: Value<'js>| {
            if let Some(c) = parse_color(&c) {
                r.borrow_mut().dl.clear = c;
            }
        });
        let r = rec.clone();
        reg!(ctx, g, "rect", move |x: f64, y: f64, w: f64, h: f64, p: Opt<Object<'js>>| -> rquickjs::Result<()> {
            let mut r = r.borrow_mut();
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            r.draw(Shape::Rect(Rect::from_xywh(x as f32, y as f32, w as f32, h as f32)), ps);
            Ok(())
        });
        let r = rec.clone();
        reg!(ctx, g, "rrect", move |x: f64, y: f64, w: f64, h: f64, rad: f64, p: Opt<Object<'js>>| -> rquickjs::Result<()> {
            let mut r = r.borrow_mut();
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            let rad = (rad as f32).min((w.abs() as f32) * 0.5).min((h.abs() as f32) * 0.5).max(0.0);
            let rr = RRect::new_rect_xy(Rect::from_xywh(x as f32, y as f32, w as f32, h as f32), rad, rad);
            r.draw(Shape::RRect(rr), ps);
            Ok(())
        });
        let r = rec.clone();
        reg!(ctx, g, "circle", move |x: f64, y: f64, rad: f64, p: Opt<Object<'js>>| -> rquickjs::Result<()> {
            if rad <= 0.0 {
                return Ok(());
            }
            let mut r = r.borrow_mut();
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            r.draw(Shape::Circle(x as f32, y as f32, rad as f32), ps);
            Ok(())
        });
        let r = rec.clone();
        reg!(ctx, g, "path", move |ops: Vec<f64>, p: Opt<Object<'js>>| -> rquickjs::Result<()> {
            let mut r = r.borrow_mut();
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            r.draw(Shape::Path(build_path(&ops)), ps);
            Ok(())
        });
        // poly([x0,y0,x1,y1,...], paint, closed?)
        let r = rec.clone();
        reg!(ctx, g, "poly", move |pts: Vec<f64>, p: Opt<Object<'js>>, closed: Opt<bool>| -> rquickjs::Result<()> {
            if pts.len() < 4 {
                return Ok(());
            }
            let mut b = PathBuilder::new();
            b.move_to((pts[0] as f32, pts[1] as f32));
            for c in pts[2..].chunks_exact(2) {
                b.line_to((c[0] as f32, c[1] as f32));
            }
            if closed.0.unwrap_or(false) {
                b.close();
            }
            let mut r = r.borrow_mut();
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            r.draw(Shape::Path(b.detach()), ps);
            Ok(())
        });
        let r = rec.clone();
        reg!(ctx, g, "text", move |s: String, x: f64, y: f64, p: Opt<Object<'js>>, f: Opt<Object<'js>>| -> rquickjs::Result<f64> {
            let mut r = r.borrow_mut();
            let fs = parse_font(f.0.as_ref())?;
            let ps = parse_paint(p.0.as_ref(), r.a())?;
            let Some((blob, w, dy)) = layout(&mut r, &s, &fs) else { return Ok(0.0) };
            let x0 = x as f32 - w * fs.align;
            r.draw(Shape::Text(blob, x0, y as f32 + dy), ps);
            Ok(w as f64)
        });
        let r = rec.clone();
        reg!(ctx, g, "measure", move |s: String, f: Opt<Object<'js>>| -> rquickjs::Result<f64> {
            let mut r = r.borrow_mut();
            let fs = parse_font(f.0.as_ref())?;
            Ok(layout(&mut r, &s, &fs).map(|(_, w, _)| w as f64).unwrap_or(0.0))
        });
        ctx.globals().set("g", g)?;
        // determinism: no wall clock, no random
        ctx.eval::<(), _>(
            "Math.random = function(){ throw new Error('Math.random is not allowed in scenes: use hash()'); };\n\
             globalThis.Date = undefined; globalThis.performance = undefined;",
        )?;
        Ok(())
    }

    /// Runs `scene.render(t)` and returns the recorded display list.
    pub fn record(&mut self, t: f64, out: &mut DisplayList) -> anyhow::Result<()> {
        {
            let mut r = self.rec.borrow_mut();
            r.dl.clear();
            r.alpha.clear();
            r.alpha.push(1.0);
        }
        self.ctx.with(|ctx| -> anyhow::Result<()> {
            let f = self.render_fn.clone().restore(&ctx).map_err(|e| js_err(&ctx, e))?;
            f.call::<_, ()>((t,)).catch(&ctx).map_err(|e| anyhow::anyhow!("render({t}): {e}"))?;
            Ok(())
        })?;
        let mut r = self.rec.borrow_mut();
        // close anything the script left open so playback stays balanced
        while r.alpha.len() > 1 {
            r.alpha.pop();
            r.push(Cmd::Restore);
        }
        std::mem::swap(out, &mut r.dl);
        Ok(())
    }
}
