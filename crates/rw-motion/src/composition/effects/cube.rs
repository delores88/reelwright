//! A CUBE stores red-fastest triples and can contain a 1D shaper followed by a
//! 3D table. Pack the original samples in a float atlas to retain table precision.
use super::program_shader;
use anyhow::{Context, Result, ensure};
use skia_safe::{
    AlphaType, ColorType, Data, FilterMode, Image, ImageInfo, RuntimeEffect, Shader, TileMode,
    images,
};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

const LOOKUP: &str = r#"
uniform shader source;
uniform shader atlas;
uniform float4 sizes; // shaper size, cube edge, atlas width, amount
uniform float4 min1;
uniform float4 max1;
uniform float4 min3;
uniform float4 max3;
float3 sampleAt(float idx) {
    return atlas.eval(float2(mod(idx, sizes.z), floor(idx / sizes.z)) + 0.5).rgb;
}
float3 cubeAt(float3 p) {
    return sampleAt(sizes.x + p.x + sizes.y * (p.y + sizes.y * p.z));
}
half4 main(float2 p) {
    float4 src = source.eval(p);
    if (src.a <= 0) return half4(0);
    float3 original = src.rgb / src.a;
    float3 rgb = original;
    if (sizes.x > 1) {
        float3 pos = clamp((rgb - min1.rgb) / (max1.rgb - min1.rgb), 0.0, 1.0) * (sizes.x - 1);
        float3 lo = floor(pos);
        float3 hi = min(lo + 1, sizes.x - 1);
        rgb = mix(float3(sampleAt(lo.r).r, sampleAt(lo.g).g, sampleAt(lo.b).b),
                  float3(sampleAt(hi.r).r, sampleAt(hi.g).g, sampleAt(hi.b).b), pos-lo);
    }
    if (sizes.y > 1) {
        float3 pos = clamp((rgb - min3.rgb) / (max3.rgb - min3.rgb), 0.0, 1.0) * (sizes.y - 1);
        float3 lo = floor(pos), hi = min(lo + 1, sizes.y - 1), f = pos-lo;
        float3 z0 = mix(mix(cubeAt(lo), cubeAt(float3(hi.x,lo.yz)), f.x),
                        mix(cubeAt(float3(lo.x,hi.y,lo.z)), cubeAt(float3(hi.xy,lo.z)), f.x), f.y);
        float3 z1 = mix(mix(cubeAt(float3(lo.xy,hi.z)), cubeAt(float3(hi.x,lo.y,hi.z)), f.x),
                        mix(cubeAt(float3(lo.x,hi.yz)), cubeAt(hi), f.x), f.y);
        rgb = mix(z0,z1,f.z);
    }
    return half4(clamp(mix(original,rgb,sizes.w), 0.0, 1.0)*src.a, src.a);
}
"#;

pub(super) struct Cube {
    atlas: Image,
    params: [f32; 20],
}

impl Cube {
    pub(super) fn read(path: &Path) -> Result<Self> {
        let mut sizes = [0usize; 2];
        let (mut low, mut high) = ([0.; 3], [1.; 3]);
        let mut ranges = [None, None];
        let mut data = Vec::new();
        for line in BufReader::new(File::open(path)?).lines() {
            let line = line?;
            let mut it = line.split('#').next().unwrap_or("").split_whitespace();
            let Some(first) = it.next() else {
                continue;
            };
            match first {
                "TITLE" => (),
                "LUT_1D_SIZE" | "LUT_3D_SIZE" => {
                    sizes[usize::from(first == "LUT_3D_SIZE")] =
                        it.next().context("Missing LUT dimension.")?.parse()?
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let target = if first == "DOMAIN_MIN" {
                        &mut low
                    } else {
                        &mut high
                    };
                    for c in target {
                        *c = it.next().context("Missing LUT domain.")?.parse::<f32>()?;
                    }
                }
                "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                    let range = [
                        it.next()
                            .context("Missing input minimum.")?
                            .parse::<f32>()?,
                        it.next()
                            .context("Missing input maximum.")?
                            .parse::<f32>()?,
                    ];
                    ranges[usize::from(first == "LUT_3D_INPUT_RANGE")] = Some(range);
                }
                _ => {
                    for c in std::iter::once(first).chain(it) {
                        data.extend_from_slice(&c.parse::<f32>()?.to_ne_bytes());
                    }
                    data.extend_from_slice(&1_f32.to_ne_bytes());
                }
            }
        }
        let count = sizes[1]
            .checked_pow(3)
            .and_then(|n| n.checked_add(sizes[0]))
            .context("LUT dimensions overflow.")?;
        ensure!(
            count > 0 && count.checked_mul(16) == Some(data.len()),
            "LUT size and samples differ."
        );
        let width = count.min(2048);
        let height = count.div_ceil(width);
        data.resize(
            height
                .checked_mul(width * 16)
                .context("Invalid LUT atlas dimensions.")?,
            0,
        );
        let info = ImageInfo::new(
            (width.try_into()?, height.try_into()?),
            ColorType::RGBAF32,
            AlphaType::Opaque,
            None,
        );
        let atlas = images::raster_from_data(&info, Data::new_copy(&data), width * 16)
            .context("Cannot allocate the LUT table.")?;
        let mut params = [0.; 20];
        params[..3].copy_from_slice(&[sizes[0] as f32, sizes[1] as f32, width as f32]);
        for (i, range) in ranges.iter().enumerate() {
            let (min, max) = if let Some([lo, hi]) = range {
                ([*lo; 3], [*hi; 3])
            } else if i == 0 || sizes[0] == 0 {
                (low, high)
            } else {
                ([0.; 3], [1.; 3])
            };
            let start = 4 + i * 8;
            params[start..start + 3].copy_from_slice(&min);
            params[start + 4..start + 7].copy_from_slice(&max);
        }
        Ok(Self { atlas, params })
    }

    pub(super) fn shader(
        &self,
        programs: &mut HashMap<&'static str, RuntimeEffect>,
        source: Shader,
        amount: f32,
    ) -> Result<Shader> {
        let mut params = self.params;
        params[3] = amount;
        let table = self
            .atlas
            .to_raw_shader(
                (TileMode::Clamp, TileMode::Clamp),
                FilterMode::Nearest,
                None,
            )
            .context("Could not sample the LUT table.")?;
        program_shader(programs, LOOKUP, &params, vec![source, table])
    }
}
