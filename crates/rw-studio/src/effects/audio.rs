//! Sound (0.8.0): voice cleanup, high-pass, a three-band EQ, a compressor and a de-esser.
//!
//! The chain runs before Finish's volume, fades and loudness leveller, in the order a mixing
//! engineer would patch it: high-pass (rumble off), noise reduction, EQ (`bass`, `equalizer`,
//! `treble`), de-esser, then the compressor with a peak limiter after it, so its make-up gain
//! never pushes a sudden loud sound over the top.
//!
//! Noise reduction is ffmpeg's own FFT denoiser (`afftdn`). It removes what sits under the noise
//! floor it is given, so `finish::prepare` measures the clip's floor first ([`noise_floor`]: the
//! level of its quietest moments, between words); without that measurement it assumes -50 dBFS.
//! Its own floor tracking (`tn=1`) was measured not to adapt and is not used. The speech model
//! `arnndn` needs a model file that Reelwright doesn't ship, so it isn't offered.
use super::{num, off};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Stdio};

/// The sound tools' settings. Everything at its default is the sound as it was.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Audio {
    /// Noise reduction, 0..1.
    pub cleanup: f64,
    /// High-pass cutoff in Hz (20..400), or 0 for none.
    pub highpass: f64,
    /// Low shelf at 120 Hz, mid bell at 1.5 kHz and high shelf at 6 kHz, each -12..12 dB.
    pub low_db: f64,
    pub mid_db: f64,
    pub high_db: f64,
    /// Compression, 0..1: threshold from -10 to -30 dB, ratio from 1.5:1 to 6:1, with make-up gain.
    pub compress: f64,
    /// De-essing, 0..1.
    pub deess: f64,
}

impl Audio {
    /// Whether anything here changes the sound.
    pub fn changed(&self) -> bool {
        *self != Audio::default()
    }

    /// The Voice preset: clear speech from a phone, a laptop or a lapel mic. The Studio's
    /// Voice button sets the same numbers, plus loudness at -16 LUFS.
    pub fn voice() -> Audio {
        Audio { cleanup: 0.35, highpass: 80.0, low_db: -2.0, mid_db: 2.0, high_db: 3.0, compress: 0.5, deess: 0.3 }
    }

    /// The compressor's threshold (dBFS), ratio and make-up gain (dB) for `compress`.
    pub fn compressor(&self) -> (f64, f64, f64) {
        let c = self.compress.clamp(0.0, 1.0);
        let (threshold, ratio) = (-10.0 - 20.0 * c, 1.5 + 4.5 * c);
        // Half of what a signal at 0 dBFS loses, so loud speech stays about as loud.
        (threshold, ratio, 0.5 * -threshold * (1.0 - 1.0 / ratio))
    }
}

/// The sound's filters, or none when nothing is set. `floor` is the clip's measured noise floor
/// in dBFS ([`noise_floor`]), for noise reduction.
pub fn filter(a: &Audio, floor: Option<f64>) -> Option<String> {
    let mut f = Vec::new();
    if a.highpass.is_finite() && a.highpass >= 1.0 {
        f.push(format!("highpass=f={}:p=2", num(a.highpass.clamp(20.0, 400.0).round())));
    }
    let c = a.cleanup.clamp(0.0, 1.0);
    if !off(c) {
        // 6 dB of reduction at the lightest, 36 dB at full, of what sits under the clip's floor.
        let nf = floor.filter(|v| v.is_finite()).map(|v| v.clamp(-80.0, -25.0).round()).unwrap_or(-50.0);
        f.push(format!("afftdn=nr={}:nf={}", num(6.0 + 30.0 * c), num(nf)));
    }
    let db = |v: f64| if v.is_finite() { v.clamp(-12.0, 12.0) } else { 0.0 };
    if !off(db(a.low_db)) {
        f.push(format!("bass=g={}:f=120:w=0.7", num(db(a.low_db))));
    }
    if !off(db(a.mid_db)) {
        f.push(format!("equalizer=f=1500:t=o:w=1.5:g={}", num(db(a.mid_db))));
    }
    if !off(db(a.high_db)) {
        f.push(format!("treble=g={}:f=6000:w=0.7", num(db(a.high_db))));
    }
    let s = a.deess.clamp(0.0, 1.0);
    if !off(s) {
        f.push(format!("deesser=i={}:m=0.5:f=0.5:s=o", num(s)));
    }
    if !off(a.compress.clamp(0.0, 1.0)) {
        let (t, r, m) = a.compressor();
        f.push(format!("acompressor=threshold={}dB:ratio={}:attack=10:release=150:knee=3:makeup={}dB", num(t), num(r), num(m)));
        // Peaks the compressor lets through before it reacts stop at -1 dBFS (no level change, no delay).
        f.push("alimiter=limit=0.891:attack=2:release=50:level=0:latency=1".to_owned());
    }
    (!f.is_empty()).then(|| f.join(","))
}

/// The noise floor of mono samples (dBFS): the level of the quietest tenth of their 50 ms
/// stretches, which in speech are the pauses between words. None for under half a second.
pub fn floor_of(samples: &[f32], rate: u32) -> Option<f64> {
    let n = (rate as usize / 20).max(1);
    let mut levels: Vec<f64> = samples.chunks_exact(n).map(|w| 10.0 * (w.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / n as f64).max(1e-12).log10()).collect();
    if levels.len() < 10 {
        return None;
    }
    levels.sort_by(f64::total_cmp);
    Some(levels[levels.len() / 10])
}

/// Measure the noise floor of `input`'s sound from `start` for `seconds` (see [`floor_of`]).
pub fn noise_floor(ffmpeg: &Path, input: &Path, start: f64, seconds: f64) -> Result<Option<f64>> {
    let mut c = crate::finish::command(ffmpeg);
    c.args(["-hide_banner", "-nostdin", "-v", "error"]);
    if start > 0.0 {
        c.args(["-ss", &format!("{start:.3}")]);
    }
    // At 48 kHz: broadband noise up to 24 kHz counts, as it does for afftdn (a 16 kHz read
    // measured white noise 5 dB too low and left most of it in).
    c.arg("-i").arg(input).args(["-t", &format!("{seconds:.3}"), "-vn", "-ac", "1", "-ar", "48000", "-f", "f32le", "pipe:1"]);
    let out = c.stdin(Stdio::null()).stderr(Stdio::null()).output().context("ffmpeg could not be started")?;
    let samples: Vec<f32> = out.stdout.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    Ok(floor_of(&samples, 48_000))
}

/// A speed change for the sound with its pitch kept (`atempo`, chained in steps of at most 2x
/// either way, where it sounds cleanest), or none at the original speed.
pub fn tempo(speed: f64) -> Option<String> {
    if !speed.is_finite() || off(speed - 1.0) || speed <= 0.0 {
        return None;
    }
    let mut left = speed.clamp(0.25, 4.0);
    let mut f = Vec::new();
    while left > 2.0 + 1e-9 {
        f.push("atempo=2".to_owned());
        left /= 2.0;
    }
    while left < 0.5 - 1e-9 {
        f.push("atempo=0.5".to_owned());
        left /= 0.5;
    }
    if !off(left - 1.0) {
        f.push(format!("atempo={}", num(left)));
    }
    Some(f.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_set_is_no_filter() {
        assert_eq!(filter(&Audio::default(), None), None);
        assert_eq!(serde_json::from_str::<Audio>("{}").unwrap(), Audio::default());
    }

    #[test]
    fn the_chain_in_order() {
        let f = filter(&Audio { cleanup: 0.5, highpass: 80.0, low_db: -3.0, mid_db: 2.5, high_db: 4.0, compress: 0.5, deess: 0.4 }, Some(-41.3)).unwrap();
        assert_eq!(
            f,
            "highpass=f=80:p=2,afftdn=nr=21:nf=-41,bass=g=-3:f=120:w=0.7,equalizer=f=1500:t=o:w=1.5:g=2.5,treble=g=4:f=6000:w=0.7,deesser=i=0.4:m=0.5:f=0.5:s=o,acompressor=threshold=-20dB:ratio=3.75:attack=10:release=150:knee=3:makeup=7.3333dB,alimiter=limit=0.891:attack=2:release=50:level=0:latency=1"
        );
        // Without a measured floor, afftdn's own -50 dBFS; a floor beyond its range stops at the ends.
        assert_eq!(filter(&Audio { cleanup: 1.0, ..Default::default() }, None).unwrap(), "afftdn=nr=36:nf=-50");
        assert_eq!(filter(&Audio { cleanup: 1.0, ..Default::default() }, Some(-12.0)).unwrap(), "afftdn=nr=36:nf=-25");
        // Out-of-range values stop at the ends.
        let f = filter(&Audio { highpass: 5000.0, low_db: 40.0, ..Default::default() }, None).unwrap();
        assert_eq!(f, "highpass=f=400:p=2,bass=g=12:f=120:w=0.7");
        assert_eq!(filter(&Audio { low_db: f64::NAN, ..Default::default() }, None), None);
    }

    #[test]
    fn the_voice_preset_and_the_compressor() {
        let v = filter(&Audio::voice(), None).unwrap();
        for part in ["highpass=f=80", "afftdn", "bass=g=-2", "equalizer", "treble=g=3", "deesser=i=0.3", "acompressor"] {
            assert!(v.contains(part), "{part} in {v}");
        }
        let (t, r, m) = Audio { compress: 1.0, ..Default::default() }.compressor();
        assert_eq!((t, r), (-30.0, 6.0));
        assert!((m - 12.5).abs() < 1e-9);
    }

    #[test]
    fn the_floor_is_the_quiet_between_words() {
        // Half a second of words at -6 dBFS, then a pause at -46 dBFS, four times over.
        let mut s = vec![];
        for _ in 0..4 {
            s.extend((0..8000).map(|i| 0.5 * (i as f32 * 0.3).sin() * std::f32::consts::SQRT_2));
            s.extend((0..8000).map(|i| 0.005 * (i as f32 * 1.7).sin() * std::f32::consts::SQRT_2));
        }
        let f = floor_of(&s, 16_000).unwrap();
        assert!((f + 46.0).abs() < 1.0, "{f}");
        assert_eq!(floor_of(&s[..4000], 16_000), None);
    }

    #[test]
    fn tempo_keeps_steps_within_two_times() {
        assert_eq!(tempo(1.0), None);
        assert_eq!(tempo(0.0), None);
        assert_eq!(tempo(2.0).unwrap(), "atempo=2");
        assert_eq!(tempo(1.5).unwrap(), "atempo=1.5");
        assert_eq!(tempo(4.0).unwrap(), "atempo=2,atempo=2");
        assert_eq!(tempo(3.0).unwrap(), "atempo=2,atempo=1.5");
        assert_eq!(tempo(0.25).unwrap(), "atempo=0.5,atempo=0.5");
        assert_eq!(tempo(0.3).unwrap(), "atempo=0.5,atempo=0.6");
        assert_eq!(tempo(10.0).unwrap(), "atempo=2,atempo=2");
    }
}
