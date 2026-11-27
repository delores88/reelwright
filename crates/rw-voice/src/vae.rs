//! Audio VAE decoder (audio_tokenizer/vae_modules.py Decoder.low_level_reconstruct, non-streaming)
//! and its ISTFT head (audio_tokenizer/istft.py, "same" padding).
//!
//! latents (T, 64) @ 12.5 Hz -> fc1 -> linear upsample x4 -> Qwen2 (24 layers, causal,
//! 64-frame sliding window) -> Linear(896 -> 3530) -> log-magnitude/phase -> iSTFT
//! (n_fft 3528, hop 882, Hann) -> T * 3528 samples at 44.1 kHz.

use crate::nn::{Lin, Loader};
use crate::qwen2::{Qwen2, Qwen2Config};
use candle_core::{Device, Result, Tensor};
use realfft::RealFftPlanner;

pub const HOP: usize = 882;
pub const N_FFT: usize = 3528;
pub const UPSAMPLE: usize = 4;
pub const SAMPLE_RATE: u32 = 44100;

pub struct VaeDecoder {
    fc1: Lin,
    pub backbone: Qwen2,
    head: Lin,
    window: Vec<f32>,
}

impl VaeDecoder {
    /// `ld` points at `audio.decoder`.
    pub fn load(ld: &Loader) -> Result<Self> {
        Ok(Self {
            fc1: Lin::load(&ld.pp("fc1"), 64, 896, true)?,
            backbone: Qwen2::load(&ld.pp("decoder"), Qwen2Config::vae_decoder(), None)?,
            head: Lin::load(&ld.pp("head.out"), 896, N_FFT + 2, true)?,
            // The checkpoint stores the Hann window (in bf16); use it as stored, like PyTorch does.
            window: ld.get(N_FFT, "head.istft.window")?.to_vec1()?,
        })
    }
    pub fn weight_bytes(&self) -> usize {
        self.fc1.weight_bytes() + self.backbone.weight_bytes() + self.head.weight_bytes() + N_FFT * 4
    }

    /// latents: (1, T, 64). Returns the 44.1 kHz waveform. The inverse STFT always runs on the CPU.
    pub fn decode(&mut self, latents: &Tensor) -> Result<Vec<f32>> {
        let x = self.fc1.forward(latents)?; // (1, T, 896)
        let up = upsample_linear(&x, UPSAMPLE)?; // (1, 4T, 896)
        let (h, _) = self.backbone.forward(&up, 0, false, &[])?;
        let xpred = self.head.forward(&h)?.squeeze(0)?.to_device(&Device::Cpu)?; // (4T, 3530)
        istft(&xpred, &self.window)
    }
}

/// torch nn.Upsample(scale_factor=s, mode='linear', align_corners=False) along time.
/// x: (1, T, C) -> (1, s*T, C).
pub fn upsample_linear(x: &Tensor, s: usize) -> Result<Tensor> {
    let t = x.dim(1)?;
    let mut i0 = Vec::with_capacity(t * s);
    let mut i1 = Vec::with_capacity(t * s);
    let mut w1 = Vec::with_capacity(t * s);
    let scale = 1.0f32 / s as f32;
    for o in 0..t * s {
        let src = (scale * (o as f32 + 0.5) - 0.5).max(0.0);
        let a = (src.floor() as usize).min(t - 1);
        let b = if a < t - 1 { a + 1 } else { a };
        i0.push(a as u32);
        i1.push(b as u32);
        w1.push(src - a as f32);
    }
    let dev = x.device();
    let n = t * s;
    let a = x.index_select(&Tensor::new(i0, dev)?, 1)?;
    let b = x.index_select(&Tensor::new(i1, dev)?, 1)?;
    let w1 = Tensor::from_vec(w1, (1, n, 1), dev)?;
    let w0 = (1.0 - &w1)?;
    a.broadcast_mul(&w0)? + b.broadcast_mul(&w1)?
}

/// ISTFTHead + ISTFT(padding="same"). xpred: (frames, n_fft + 2) = [log-magnitude | phase].
pub fn istft(xpred: &Tensor, window: &[f32]) -> Result<Vec<f32>> {
    let frames = xpred.dim(0)?;
    let bins = N_FFT / 2 + 1;
    let data: Vec<Vec<f32>> = xpred.to_vec2()?;
    let mut planner = RealFftPlanner::<f32>::new();
    let c2r = planner.plan_fft_inverse(N_FFT);
    let mut spec = c2r.make_input_vec();
    let mut frame = c2r.make_output_vec();
    let out_len = (frames - 1) * HOP + N_FFT;
    let mut y = vec![0f32; out_len];
    let mut env = vec![0f32; out_len];
    let inv_n = 1.0 / N_FFT as f32;
    for (f, row) in data.iter().enumerate() {
        for k in 0..bins {
            let mag = row[k].exp().min(1e2);
            let p = row[bins + k];
            spec[k] = realfft::num_complex::Complex::new(mag * p.cos(), mag * p.sin());
        }
        // irfft ignores the imaginary part of the DC and Nyquist bins.
        spec[0].im = 0.0;
        spec[bins - 1].im = 0.0;
        c2r.process(&mut spec, &mut frame).map_err(|e| candle_core::Error::Msg(e.to_string()))?;
        let off = f * HOP;
        for n in 0..N_FFT {
            y[off + n] += frame[n] * inv_n * window[n];
            env[off + n] += window[n] * window[n];
        }
    }
    let pad = (N_FFT - HOP) / 2;
    Ok((pad..out_len - pad).map(|i| y[i] / env[i]).collect())
}
