//! Audio post-processing, ported from the Python that made the films.
//!
//! Per take (scripts/tts_ming.py): trim_silence, fade, active_rms_db, 44.1 -> 48 kHz
//! Kaiser-windowed sinc resampling (torchaudio's sinc_interp_kaiser), -1 dBFS peak cap.
//! Per scene (scripts/v3_assemble.py): trim, -23 dB RMS, gaps, 0.97 peak cap.

use anyhow::{Result, anyhow};
use std::path::Path;

pub const MODEL_SR: u32 = 44_100;
pub const OUT_SR: u32 = 48_000;

// ---------------------------------------------------------------------------
// tts_ming.py
// ---------------------------------------------------------------------------

/// trim_silence(wave, sr, thresh_db=-45, keep_head_ms=30, keep_tail_ms=60):
/// 10 ms peak envelope, threshold relative to the chunk peak.
pub fn trim_silence(wave: &[f32], sr: u32) -> &[f32] {
    let frame = ((sr as f64 * 0.01) as usize).max(1);
    let n = wave.len() / frame;
    if n < 3 {
        return wave;
    }
    let env: Vec<f32> = (0..n).map(|j| wave[j * frame..(j + 1) * frame].iter().fold(0f32, |m, x| m.max(x.abs()))).collect();
    let peak = env.iter().fold(0f32, |m, &x| m.max(x));
    if peak <= 0.0 {
        return &wave[..0];
    }
    let thr = (peak as f64 * 10f64.powf(-45.0 / 20.0)) as f32;
    let first = env.iter().position(|&e| e > thr);
    let last = env.iter().rposition(|&e| e > thr);
    let (Some(first), Some(last)) = (first, last) else { return wave };
    let head = (sr as f64 * 30.0 / 1000.0) as usize;
    let tail = (sr as f64 * 60.0 / 1000.0) as usize;
    let start = (first * frame).saturating_sub(head);
    let end = wave.len().min((last + 1) * frame + tail);
    &wave[start..end]
}

/// torch.linspace(a, b, n)[i] in f32.
fn linspace(a: f32, b: f32, n: usize, i: usize) -> f32 {
    if n <= 1 {
        return a;
    }
    // torch computes symmetric halves: start + step*i for the first half, end - step*(n-1-i) for the second.
    let step = (b - a) / (n - 1) as f32;
    if i < n / 2 { a + step * i as f32 } else { b - step * (n - 1 - i) as f32 }
}

/// fade(wave, sr, ms_in=8, ms_out=25): linear ramps.
pub fn fade(wave: &mut [f32], sr: u32) {
    let len = wave.len();
    let n_in = (len / 2).min((sr as f64 * 8.0 / 1000.0) as usize);
    let n_out = (len / 2).min((sr as f64 * 25.0 / 1000.0) as usize);
    for i in 0..n_in {
        wave[i] *= linspace(0.0, 1.0, n_in, i);
    }
    for i in 0..n_out {
        wave[len - n_out + i] *= linspace(1.0, 0.0, n_out, i);
    }
}

/// active_rms_db(wave, sr, floor_db=-50): RMS over 10 ms frames louder than the floor.
pub fn active_rms_db(wave: &[f32], sr: u32) -> Option<f64> {
    let frame = ((sr as f64 * 0.01) as usize).max(1);
    let n = wave.len() / frame;
    if n == 0 {
        return None;
    }
    let floor = 10f64.powf(-50.0 / 20.0);
    let (mut sum, mut cnt) = (0f64, 0usize);
    for j in 0..n {
        let ms: f64 = wave[j * frame..(j + 1) * frame].iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / frame as f64;
        if ms.sqrt() > floor {
            sum += ms;
            cnt += 1;
        }
    }
    if cnt == 0 { None } else { Some(20.0 * (sum / cnt as f64).sqrt().log10()) }
}

/// Modified Bessel function of the first kind, order 0.
fn i0(x: f64) -> f64 {
    let q = x * x / 4.0;
    let (mut term, mut sum) = (1.0, 1.0);
    for k in 1..200 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// torchaudio.functional.resample(x, 44100, 48000, lowpass_filter_width=64, rolloff=0.9475,
/// resampling_method="sinc_interp_kaiser", beta=14.769656459379492) -- the film's "kaiser_best".
pub fn resample_kaiser(x: &[f32], orig: u32, new: u32) -> Vec<f32> {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    if orig == new {
        return x.to_vec();
    }
    let g = gcd(orig, new);
    let (of, nf) = ((orig / g) as usize, (new / g) as usize);
    let (lpw, rolloff, beta) = (64.0f64, 0.9475f64, 14.769656459379492f64);
    let base = of.min(nf) as f64 * rolloff;
    let width = (lpw * of as f64 / base).ceil() as usize;
    let klen = 2 * width + of;
    let i0b = i0(beta);
    let scale = base / of as f64;
    // kernels[phase][k]
    let mut kernels = vec![0f32; nf * klen];
    for p in 0..nf {
        for k in 0..klen {
            let idx = (k as f64 - width as f64) / of as f64;
            let t = ((-(p as f64) / nf as f64 + idx) * base).clamp(-lpw, lpw);
            let window = i0(beta * (1.0 - (t / lpw) * (t / lpw)).max(0.0).sqrt()) / i0b;
            let tp = t * std::f64::consts::PI;
            let sinc = if tp == 0.0 { 1.0 } else { tp.sin() / tp };
            kernels[p * klen + k] = (sinc * window * scale) as f32;
        }
    }
    let len = x.len();
    let mut padded = vec![0f32; len + 2 * width + of];
    padded[width..width + len].copy_from_slice(x);
    let frames = (padded.len() - klen) / of + 1;
    let target = (nf * len).div_ceil(of);
    let mut out = Vec::with_capacity(frames * nf);
    'outer: for j in 0..frames {
        let seg = &padded[j * of..j * of + klen];
        for p in 0..nf {
            if out.len() >= target {
                break 'outer;
            }
            let ker = &kernels[p * klen..(p + 1) * klen];
            let mut acc = [0f32; 8];
            let mut it_s = seg.chunks_exact(8);
            let mut it_k = ker.chunks_exact(8);
            for (s, k) in (&mut it_s).zip(&mut it_k) {
                for q in 0..8 {
                    acc[q] += s[q] * k[q];
                }
            }
            let mut sum: f32 = acc.iter().sum();
            for (s, k) in it_s.remainder().iter().zip(it_k.remainder()) {
                sum += s * k;
            }
            out.push(sum);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// v3_assemble.py
// ---------------------------------------------------------------------------

fn rms_db(x: &[f32]) -> f64 {
    let ms: f64 = x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len().max(1) as f64;
    20.0 * (ms.sqrt() + 1e-9).log10()
}

/// numpy.percentile(v, q) with the default linear interpolation.
fn percentile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pos = q / 100.0 * (s.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(s.len() - 1);
    s[lo] + (s[hi] - s[lo]) * (pos - lo as f64)
}

/// v3_assemble.trim: cut leading and trailing silence (38 dB under the 95th-percentile frame level),
/// keep 30 ms of head and 90 ms of tail, fade 8 ms in and 50 ms out.
pub fn assemble_trim(x: &[f32], sr: u32) -> Result<Vec<f32>> {
    let fr = (sr as f64 * 0.01) as usize;
    if x.len() <= fr {
        return Err(anyhow!("take too short to trim"));
    }
    let db: Vec<f64> = (0..x.len() - fr)
        .step_by(fr)
        .map(|i| {
            let ms: f64 = x[i..i + fr].iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / fr as f64;
            20.0 * (ms.sqrt() + 1e-9).log10()
        })
        .collect();
    let g = percentile(&db, 95.0) - 38.0;
    let first = db.iter().position(|&d| d > g).ok_or(anyhow!("take is silent"))?;
    let last = db.iter().rposition(|&d| d > g).unwrap();
    let a = (first * fr).saturating_sub((sr as f64 * 0.03) as usize);
    let b = x.len().min((last + 1) * fr + (sr as f64 * 0.09) as usize);
    let mut y = x[a..b].to_vec();
    let (fi, fo) = ((sr as f64 * 0.008) as usize, (sr as f64 * 0.05) as usize);
    let n = y.len();
    for i in 0..fi.min(n) {
        y[i] = (y[i] as f64 * (i as f64 / (fi - 1) as f64)) as f32;
    }
    for i in 0..fo.min(n) {
        let w = (1.0 - i as f64 / (fo - 1) as f64).powf(1.5);
        y[n - fo.min(n) + i] = (y[n - fo.min(n) + i] as f64 * w) as f32;
    }
    Ok(y)
}

/// The gap after a sentence inside a scene (docs/VOICE.md, v3_assemble.GAP).
pub fn gap_seconds(sentence: &str) -> f64 {
    let s = sentence.trim();
    if s.split_whitespace().count() <= 4 {
        return 0.24; // a short fragment lands quickly on the sentence it belongs to
    }
    match s.chars().last() {
        Some('?') => 0.38,
        _ => 0.30, // "." and "!"
    }
}

/// Join one scene's sentence takes: trim, -23 dB RMS each, gaps between, peak capped at 0.97.
pub fn assemble_scene(takes: &[(&str, &[f32])], sr: u32) -> Result<Vec<f32>> {
    Ok(assemble_scene_marked(takes, sr)?.0)
}

/// `assemble_scene`, also returning where each sentence's audio sits in the result
/// (first sample, one past the last sample).
pub fn assemble_scene_marked(takes: &[(&str, &[f32])], sr: u32) -> Result<(Vec<f32>, Vec<(usize, usize)>)> {
    let mut out: Vec<f32> = Vec::new();
    let mut marks = Vec::with_capacity(takes.len());
    for (i, (text, wave)) in takes.iter().enumerate() {
        let mut y = assemble_trim(wave, sr)?;
        let gain = 10f64.powf((-23.0 - rms_db(&y)) / 20.0);
        for v in &mut y {
            *v = (*v as f64 * gain) as f32;
        }
        marks.push((out.len(), out.len() + y.len()));
        out.extend_from_slice(&y);
        if i + 1 < takes.len() {
            out.resize(out.len() + (sr as f64 * gap_seconds(text)) as usize, 0.0);
        }
    }
    let peak = out.iter().fold(0f32, |m, x| m.max(x.abs())) as f64;
    let div = (peak / 0.97).max(1.0);
    for v in &mut out {
        *v = (*v as f64 / div) as f32;
    }
    Ok((out, marks))
}

// ---------------------------------------------------------------------------
// WAV files
// ---------------------------------------------------------------------------

/// A 24-bit PCM mono WAV file (the film's delivery format) as bytes.
pub fn wav_pcm24_bytes(samples: &[f32], sr: u32) -> Result<Vec<u8>> {
    let spec = hound::WavSpec { channels: 1, sample_rate: sr, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let mut file = std::io::Cursor::new(Vec::with_capacity(44 + samples.len() * 3));
    let mut w = hound::WavWriter::new(&mut file, spec)?;
    for &s in samples {
        let v = (s as f64 * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
        w.write_sample(v)?;
    }
    w.finalize()?;
    Ok(file.into_inner())
}

/// Write a 24-bit PCM mono WAV directly to `path`.
pub fn write_wav_pcm24(path: &Path, samples: &[f32], sr: u32) -> Result<()> {
    Ok(std::fs::write(path, wav_pcm24_bytes(samples, sr)?)?)
}

/// What a 24-bit file holds once read back as float (libsndfile's scaling).
pub fn quantize_pcm24(samples: &[f32]) -> Vec<f32> {
    samples.iter().map(|&s| ((s as f64 * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) / 8_388_608.0) as f32).collect()
}

/// Read a mono (or mixed-down) WAV as f32.
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, u32)> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f64;
            r.samples::<i32>().map(|s| s.map(|v| (v as f64 * scale) as f32)).collect::<std::result::Result<_, _>>()?
        }
    };
    let mono = if ch <= 1 { raw } else { raw.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect() };
    Ok((mono, spec.sample_rate))
}

/// 32-bit float mono: the model's raw output, for comparisons.
pub fn write_wav_f32(path: &Path, samples: &[f32], sr: u32) -> Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: sr, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec)?;
    for &s in samples {
        w.write_sample(s)?;
    }
    w.finalize()?;
    Ok(())
}
