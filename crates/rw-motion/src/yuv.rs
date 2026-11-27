//! RGBA8 <-> Y'CbCr 4:2:2 10-bit (BT.709, limited/"tv" range), done in Rust so the exact conversion
//! is known when we compare preview and export frames. Chroma is left-cosited with a [1 2 1]/4 filter,
//! which is H.264's default chroma location.

use rayon::prelude::*;

const KR: f32 = 0.2126;
const KB: f32 = 0.0722;
const KG: f32 = 1.0 - KR - KB;

/// Planar yuv422p10le layout: Y (w*h) then Cb (w/2*h) then Cr (w/2*h), little-endian u16.
pub fn yuv422p10_len(w: usize, h: usize) -> usize {
    w * h + 2 * (w / 2) * h
}

pub fn rgba_to_yuv422p10(rgba: &[u8], w: usize, h: usize, out: &mut [u16]) {
    assert!(w % 2 == 0);
    let cw = w / 2;
    let (y_plane, c) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = c.split_at_mut(cw * h);
    y_plane
        .par_chunks_mut(w)
        .zip(u_plane.par_chunks_mut(cw))
        .zip(v_plane.par_chunks_mut(cw))
        .enumerate()
        .for_each(|(row, ((yr, ur), vr))| {
            let src = &rgba[row * w * 4..(row + 1) * w * 4];
            // per-pixel Y and full-res chroma for this row
            let mut cb = vec![0f32; w];
            let mut cr = vec![0f32; w];
            for x in 0..w {
                let r = src[x * 4] as f32 / 255.0;
                let g = src[x * 4 + 1] as f32 / 255.0;
                let b = src[x * 4 + 2] as f32 / 255.0;
                let y = KR * r + KG * g + KB * b;
                yr[x] = (64.0 + 876.0 * y).round().clamp(0.0, 1023.0) as u16;
                cb[x] = (b - y) / (2.0 * (1.0 - KB));
                cr[x] = (r - y) / (2.0 * (1.0 - KR));
            }
            for j in 0..cw {
                let x = 2 * j;
                let xl = x.saturating_sub(1);
                let xr = (x + 1).min(w - 1);
                let fb = (cb[xl] + 2.0 * cb[x] + cb[xr]) * 0.25;
                let fr = (cr[xl] + 2.0 * cr[x] + cr[xr]) * 0.25;
                ur[j] = (512.0 + 896.0 * fb).round().clamp(0.0, 1023.0) as u16;
                vr[j] = (512.0 + 896.0 * fr).round().clamp(0.0, 1023.0) as u16;
            }
        });
}

/// Inverse of the above (chroma upsampled linearly between cosited samples). Returns packed RGB8.
pub fn yuv422p10_to_rgb(yuv: &[u16], w: usize, h: usize) -> Vec<u8> {
    let cw = w / 2;
    let (y_plane, c) = yuv.split_at(w * h);
    let (u_plane, v_plane) = c.split_at(cw * h);
    let mut out = vec![0u8; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(row, dst)| {
        let yr = &y_plane[row * w..(row + 1) * w];
        let ur = &u_plane[row * cw..(row + 1) * cw];
        let vr = &v_plane[row * cw..(row + 1) * cw];
        for x in 0..w {
            let j = x / 2;
            let (u, v) = if x % 2 == 0 || j + 1 >= cw {
                (ur[j] as f32, vr[j] as f32)
            } else {
                ((ur[j] as f32 + ur[j + 1] as f32) * 0.5, (vr[j] as f32 + vr[j + 1] as f32) * 0.5)
            };
            let yy = (yr[x] as f32 - 64.0) / 876.0;
            let cb = (u - 512.0) / 896.0;
            let cr = (v - 512.0) / 896.0;
            let r = yy + 2.0 * (1.0 - KR) * cr;
            let b = yy + 2.0 * (1.0 - KB) * cb;
            let g = (yy - KR * r - KB * b) / KG;
            dst[x * 3] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            dst[x * 3 + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            dst[x * 3 + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    });
    out
}

pub fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
}

/// PSNR in dB between two equal-length sample arrays with the given peak value.
pub fn psnr<T: Copy + Into<f64> + Sync>(a: &[T], b: &[T], peak: f64) -> f64 {
    assert_eq!(a.len(), b.len());
    let se: f64 = a
        .par_iter()
        .zip(b.par_iter())
        .map(|(x, y)| {
            let d = (*x).into() - (*y).into();
            d * d
        })
        .sum();
    let mse = se / a.len() as f64;
    if mse == 0.0 { f64::INFINITY } else { 10.0 * (peak * peak / mse).log10() }
}

/// Largest absolute difference.
pub fn max_abs_diff(a: &[u8], b: &[u8]) -> u8 {
    a.par_iter().zip(b.par_iter()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

/// Box-downscale packed RGB8 by 2 in each direction (4K -> 1080p).
pub fn downscale2_rgb(rgb: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (ow, oh) = (w / 2, h / 2);
    let mut out = vec![0u8; ow * oh * 3];
    out.par_chunks_mut(ow * 3).enumerate().for_each(|(y, dst)| {
        for x in 0..ow {
            for c in 0..3 {
                let s = |dx: usize, dy: usize| rgb[((2 * y + dy) * w + 2 * x + dx) * 3 + c] as u32;
                dst[x * 3 + c] = ((s(0, 0) + s(1, 0) + s(0, 1) + s(1, 1) + 2) / 4) as u8;
            }
        }
    });
    out
}

/// Planar yuv420p layout: Y (w*h) then Cb (w/2 * h/2) then Cr (w/2 * h/2), one byte each.
pub fn yuv420p8_len(w: usize, h: usize) -> usize {
    w * h + 2 * (w / 2) * (h / 2)
}

/// RGBA8 -> planar Y'CbCr 4:2:0 8-bit, BT.709, limited ("tv") range. Each chroma sample is the mean of
/// its 2x2 block (centre-sited; the encoder is told so with chromaloc=1). `w` and `h` must be even.
pub fn rgba_to_yuv420p8(rgba: &[u8], w: usize, h: usize, out: &mut [u8]) {
    assert!(w % 2 == 0 && h % 2 == 0, "4:2:0 needs even dimensions");
    let cw = w / 2;
    let (y_plane, c) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = c.split_at_mut(cw * (h / 2));
    y_plane
        .par_chunks_mut(2 * w)
        .zip(u_plane.par_chunks_mut(cw))
        .zip(v_plane.par_chunks_mut(cw))
        .enumerate()
        .for_each(|(pair, ((yy, ur), vr))| {
            let src = &rgba[pair * 2 * w * 4..(pair + 1) * 2 * w * 4];
            let (top, bottom) = yy.split_at_mut(w);
            for j in 0..cw {
                let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                for (row, dst) in [(0usize, &mut *top), (1usize, &mut *bottom)] {
                    for dx in 0..2 {
                        let x = 2 * j + dx;
                        let p = &src[(row * w + x) * 4..(row * w + x) * 4 + 3];
                        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                        dst[x] = (16.0 + (219.0 / 255.0) * (KR * r + KG * g + KB * b)).round().clamp(0.0, 255.0) as u8;
                        sr += r;
                        sg += g;
                        sb += b;
                    }
                }
                let (r, g, b) = (sr / 1020.0, sg / 1020.0, sb / 1020.0); // mean of four, as 0..1
                let y = KR * r + KG * g + KB * b;
                ur[j] = (128.0 + 224.0 * (b - y) / (2.0 * (1.0 - KB))).round().clamp(0.0, 255.0) as u8;
                vr[j] = (128.0 + 224.0 * (r - y) / (2.0 * (1.0 - KR))).round().clamp(0.0, 255.0) as u8;
            }
        });
}
