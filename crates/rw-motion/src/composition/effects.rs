mod cube;

use anyhow::{Context, Result, bail, ensure};
use rw_core::scenes::RenderInputs;
use serde_json::Value;
use skia_safe::{
    BlendMode, Canvas, Color, Data, FilterMode, Image, ImageInfo, Paint, RuntimeEffect, Shader,
    Surface, TileMode, image_filters, surfaces,
};
use std::collections::HashMap;

pub(super) fn active(effects: &Value) -> bool {
    effects.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|v| v["amount"].as_f64().unwrap_or(0.) > 0.)
    })
}

pub(super) fn sibling_surface(canvas: &Canvas, w: i32, h: i32) -> Result<Surface> {
    let info = ImageInfo::new_n32_premul((w, h), None);
    canvas
        .new_surface(&info, None)
        .or_else(|| surfaces::raster(&info, None, None))
        .context("Could not allocate a composition surface.")
}

const PIXEL_EFFECT: &str = r#"
uniform shader source;
uniform float4 frame;  // width, height, amount, seed
uniform float4 settings; // mode, exposure multiplier, contrast, saturation
float hash(float2 p) {
    float3 q = fract(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}
half4 main(float2 p) {
    float a = frame.z;
    float2 uv = p / frame.xy;
    float kind = settings.x;
    if (kind == 5) {
        p.x += (hash(float2(floor(p.y / 3), frame.w)) - 0.5) * a * 0.005 * frame.x;
    }
    float4 pixel = source.eval(p);
    if (pixel.a <= 0) return half4(0);
    float3 rgb = pixel.rgb / pixel.a;
    if (kind == 0) {
        rgb = (rgb * settings.y - 0.5) * settings.z + 0.5;
        rgb = mix(float3(dot(rgb, float3(0.2126, 0.7152, 0.0722))), rgb, settings.w);
    } else if (kind == 1) {
        rgb += (hash(floor(p) + float2(frame.w, 7)) - 0.5) * a * 0.32;
    } else if (kind == 2) {
        float edge = smoothstep(0.18, 0.71, length(uv - 0.5));
        rgb *= 1.0 - 0.95 * a * edge;
    } else if (kind == 3 || kind == 5) {
        float2 shift = float2(a * 0.005 * frame.x, 0);
        float4 r = source.eval(p + shift);
        float4 b = source.eval(p - shift);
        rgb.r = r.r / max(r.a, 0.00001);
        rgb.b = b.b / max(b.a, 0.00001);
    }
    if (kind == 4 || kind == 5) {
        rgb *= 1.0 - 0.30 * a * (0.5 + 0.5 * cos(p.y * 3.14159265));
    }
    return half4(clamp(rgb, 0.0, 1.0) * pixel.a, pixel.a);
}
"#;

#[derive(Default)]
pub(super) struct Effects {
    programs: HashMap<&'static str, RuntimeEffect>,
    cubes: HashMap<String, cube::Cube>,
}

fn program_shader(
    programs: &mut HashMap<&'static str, RuntimeEffect>,
    code: &'static str,
    values: &[f32],
    inputs: Vec<Shader>,
) -> Result<Shader> {
    if !programs.contains_key(code) {
        let program = RuntimeEffect::make_for_shader(code, None).map_err(anyhow::Error::msg)?;
        programs.insert(code, program);
    }
    let effect = &programs[code];
    let bytes: Vec<_> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
    ensure!(
        effect.uniform_size() == bytes.len(),
        "Effect parameter layout differs from the shader."
    );
    let children: Vec<_> = inputs.into_iter().map(Into::into).collect();
    effect
        .make_shader(Data::new_copy(&bytes), &children, None)
        .context("Could not bind effect inputs.")
}

impl Effects {
    fn pass(
        &mut self,
        canvas: &Canvas,
        image: &Image,
        kind: &str,
        amount: f32,
        seed: u64,
        grade: [f32; 3],
        lut: Option<(&str, &RenderInputs)>,
    ) -> Result<Image> {
        let (w, h) = (image.width(), image.height());
        let mut target = sibling_surface(canvas, w, h)?;
        let dest = target.canvas();
        dest.clear(Color::TRANSPARENT);
        let mut paint = Paint::default();
        if matches!(kind, "blur" | "glow") {
            let sigma = ((w.min(h) as f32) * 0.025 * amount).max(0.01);
            let filter = image_filters::blur((sigma, sigma), TileMode::Decal, None, None)
                .context("Could not initialize blur.")?;
            if kind == "glow" {
                dest.draw_image(image, (0., 0.), None);
                paint.set_alpha_f(amount).set_blend_mode(BlendMode::Screen);
            }
            paint.set_image_filter(filter);
            dest.draw_image(image, (0., 0.), Some(&paint));
        } else {
            let shader = image
                .to_shader((TileMode::Decal, TileMode::Decal), FilterMode::Linear, None)
                .context("Could not sample a layer image.")?;
            let output = if let Some((id, inputs)) = lut {
                if !self.cubes.contains_key(id) {
                    self.cubes
                        .insert(id.to_owned(), cube::Cube::read(inputs.path(id, "lut")?)?);
                }
                self.cubes[id].shader(&mut self.programs, shader, amount)?
            } else {
                let mode = match kind {
                    "grade" => 0.,
                    "grain" => 1.,
                    "vignette" => 2.,
                    "chromatic_aberration" => 3.,
                    "scanlines" => 4.,
                    "vhs" => 5.,
                    _ => bail!("Unknown picture effect {kind:?}."),
                };
                program_shader(
                    &mut self.programs,
                    PIXEL_EFFECT,
                    &[
                        w as f32,
                        h as f32,
                        amount,
                        (seed % 32749) as f32,
                        mode,
                        grade[0],
                        grade[1],
                        grade[2],
                    ],
                    vec![shader],
                )?
            };
            paint.set_shader(output);
            dest.draw_paint(&paint);
        }
        Ok(target.image_snapshot())
    }

    pub(super) fn apply(
        &mut self,
        canvas: &Canvas,
        mut image: Image,
        grade: &Value,
        effects: &Value,
        inputs: &RenderInputs,
        seed: u64,
    ) -> Result<Image> {
        let params = [
            2_f32.powf(grade["exposure_ev"].as_f64().unwrap_or(0.) as f32),
            grade["contrast"].as_f64().unwrap_or(1.) as f32,
            grade["saturation"].as_f64().unwrap_or(1.) as f32,
        ];
        if params != [1., 1., 1.] {
            image = self.pass(canvas, &image, "grade", 1., seed, params, None)?;
        }
        for item in effects.as_array().into_iter().flatten() {
            let amount = item["amount"].as_f64().context("Effect needs an amount.")? as f32;
            if amount <= 0. {
                continue;
            }
            let kind = item["kind"].as_str().context("Effect needs a kind.")?;
            let lut = if kind == "lut" {
                Some((
                    item["asset"].as_str().context("LUT needs an asset.")?,
                    inputs,
                ))
            } else {
                None
            };
            image = self.pass(canvas, &image, kind, amount, seed, params, lut)?;
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::{AlphaType, ColorType, image::CachingHint};

    fn pixel(image: &Image, at: (i32, i32)) -> [u8; 4] {
        let info = ImageInfo::new((1, 1), ColorType::RGBA8888, AlphaType::Unpremul, None);
        let mut rgba = [0u8; 4];
        assert!(image.read_pixels(&info, &mut rgba, 4, at, CachingHint::Disallow));
        rgba
    }

    #[test]
    fn pixel_effects_compile_and_preserve_alpha() -> Result<()> {
        let mut surface = surfaces::raster_n32_premul((16, 16)).unwrap();
        surface.canvas().clear(Color::from_rgb(150, 80, 30));
        let image = surface.image_snapshot();
        let mut effects = Effects::default();
        let mut apply =
            |kind| effects.pass(surface.canvas(), &image, kind, 0.9, 123, [1., 1., 1.], None);
        for kind in [
            "grain",
            "glow",
            "blur",
            "vignette",
            "chromatic_aberration",
            "scanlines",
            "vhs",
        ] {
            let output = apply(kind)?;
            assert!(pixel(&output, (8, 8))[3] > 240, "{kind}");
            if kind == "vignette" {
                assert!(pixel(&output, (0, 0))[0] < pixel(&output, (8, 8))[0]);
            }
        }
        assert_eq!(
            pixel(&apply("grain")?, (8, 8)),
            pixel(&apply("grain")?, (8, 8))
        );
        Ok(())
    }

    #[test]
    fn shaper_and_cube_interpolate_alpha_preserving_samples() -> Result<()> {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new()?;
        writeln!(tmp, "LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n0 0 0\n1 1 1")?;
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    writeln!(tmp, "{b} {g} {r}")?;
                }
            }
        }
        let cube = cube::Cube::read(tmp.path())?;
        let mut surface = surfaces::raster_n32_premul((2, 2)).unwrap();
        surface.canvas().clear(Color::from_argb(160, 239, 77, 16));
        let src = surface.image_snapshot();
        let source = src.to_shader(None, FilterMode::Nearest, None).unwrap();
        let mut shaders = HashMap::new();
        let shader = cube.shader(&mut shaders, source, 1.)?;
        let mut paint = Paint::default();
        paint.set_shader(shader).set_blend_mode(BlendMode::Src);
        surface.canvas().draw_paint(&paint);
        let actual = pixel(&surface.image_snapshot(), (0, 0));
        for (v, expected) in actual.into_iter().zip([16, 77, 239, 160]) {
            assert!(v.abs_diff(expected) <= 2, "{actual:?}");
        }
        Ok(())
    }
}
