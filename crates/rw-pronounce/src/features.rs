//! 16 kHz mono samples to MFCC (c1..c12) plus delta features, cepstral-mean normalized.
use realfft::RealFftPlanner;
use std::f32::consts::PI;

const WIN: usize = 400; // 25 ms
const HOP: usize = 160; // 10 ms
const NFFT: usize = 512;
const MELS: usize = 40;
const NCEP: usize = 12;
pub const DIM: usize = NCEP * 2;

fn hz_to_mel(f: f32) -> f32 {
    2595.0 * (1.0 + f / 700.0).log10()
}
fn mel_to_hz(m: f32) -> f32 {
    700.0 * (10f32.powf(m / 2595.0) - 1.0)
}

fn filterbank(sr: f32) -> Vec<Vec<f32>> {
    let bins = NFFT / 2 + 1;
    let (lo, hi) = (hz_to_mel(60.0), hz_to_mel(7600.0));
    let pts: Vec<f32> = (0..MELS + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f32 / (MELS + 1) as f32)).collect();
    let bin = |f: f32| f * NFFT as f32 / sr;
    (0..MELS)
        .map(|m| {
            let (a, b, c) = (bin(pts[m]), bin(pts[m + 1]), bin(pts[m + 2]));
            (0..bins)
                .map(|k| {
                    let k = k as f32;
                    if k > a && k <= b {
                        (k - a) / (b - a)
                    } else if k > b && k < c {
                        (c - k) / (c - b)
                    } else {
                        0.0
                    }
                })
                .collect()
        })
        .collect()
}

/// Frames of `DIM` values: 12 MFCCs (mean-removed over the clip) and their deltas.
pub fn mfcc_delta(x: &[f32], sr: u32) -> Vec<[f32; DIM]> {
    if x.len() < WIN {
        return Vec::new();
    }
    let fb = filterbank(sr as f32);
    let hann: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / WIN as f32).cos()).collect();
    let dct: Vec<Vec<f32>> = (1..=NCEP).map(|k| (0..MELS).map(|n| (PI * k as f32 * (n as f32 + 0.5) / MELS as f32).cos()).collect()).collect();
    let r2c = RealFftPlanner::<f32>::new().plan_fft_forward(NFFT);
    let (mut buf, mut spec) = (r2c.make_input_vec(), r2c.make_output_vec());
    let n = (x.len() - WIN) / HOP + 1;
    let mut c: Vec<[f32; NCEP]> = Vec::with_capacity(n);
    for t in 0..n {
        let f = &x[t * HOP..t * HOP + WIN];
        buf.iter_mut().for_each(|v| *v = 0.0);
        let mut prev = 0.0;
        for i in 0..WIN {
            buf[i] = (f[i] - 0.97 * prev) * hann[i]; // pre-emphasis, window
            prev = f[i];
        }
        r2c.process(&mut buf, &mut spec).expect("fft sizes are fixed");
        let power: Vec<f32> = spec.iter().map(|z| z.norm_sqr()).collect();
        let logmel: Vec<f32> = fb.iter().map(|w| (w.iter().zip(&power).map(|(a, b)| a * b).sum::<f32>() + 1e-8).ln()).collect();
        let mut row = [0.0f32; NCEP];
        for (k, d) in dct.iter().enumerate() {
            row[k] = d.iter().zip(&logmel).map(|(a, b)| a * b).sum::<f32>();
        }
        c.push(row);
    }
    for k in 0..NCEP {
        let m = c.iter().map(|r| r[k]).sum::<f32>() / n as f32;
        c.iter_mut().for_each(|r| r[k] -= m);
    }
    let at = |t: isize| t.clamp(0, n as isize - 1) as usize;
    (0..n)
        .map(|t| {
            let mut out = [0.0f32; DIM];
            for k in 0..NCEP {
                out[k] = c[t][k];
                let mut d = 0.0;
                for j in 1..=2isize {
                    d += j as f32 * (c[at(t as isize + j)][k] - c[at(t as isize - j)][k]);
                }
                out[NCEP + k] = d / 10.0 * 3.0; // scaled so deltas count about as much as the statics
            }
            out
        })
        .collect()
}
