//! Color (0.8.0): lift/gamma/gain wheels, per-channel curves, shadows and highlights,
//! temperature and tint, noise reduction, sharpening and a LUT the user drops in the film.
//!
//! The Studio previews the wheels, curves, tone and white balance live with an SVG filter built
//! from the same numbers (app/src/state/grade.ts mirrors [`lgg`], [`tone_points`] and
//! [`white_balance`]); noise reduction, sharpening and the LUT are applied when the clip is saved.
//!
//! Order on the picture, after Finish's exposure/contrast/saturation/warmth: noise reduction,
//! the LUT, the wheels (`lutrgb`), the curves and the tone curve (`curves`, monotone), white
//! balance (`colorchannelmixer`), then sharpening (`unsharp`).
use super::{num, off};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// How far each wheel reaches at full (1.0): lift raises or crushes black by a quarter of the
/// range, gamma bends the midtones by half a power of two, gain scales white by half.
pub const LIFT: f64 = 0.25;
pub const GAMMA: f64 = 0.5;
pub const GAIN: f64 = 0.5;
/// How far shadows and highlights move the quarter and three-quarter tones at full.
pub const TONE: f64 = 0.12;
/// Temperature at full is 100 mireds warmer or cooler than daylight (6500 K): about 3900 K or 18600 K.
pub const MIREDS: f64 = 100.0;
/// Tint at full takes 15% of green away (magenta) or adds it.
pub const TINT: f64 = 0.15;

/// One color wheel: a push towards a color (`r`, `g`, `b`, which the Studio's wheel keeps
/// balanced around zero) and a master level (`y`), each -1..1. A channel's amount is `y` plus its push.
#[derive(Deserialize, Serialize, Default, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct Wheel {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub y: f64,
}

impl Wheel {
    fn channel(&self, i: usize) -> f64 {
        let v = self.y + [self.r, self.g, self.b][i];
        if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
    }
    pub fn is_neutral(&self) -> bool {
        off(self.r) && off(self.g) && off(self.b) && off(self.y)
    }
}

/// A curve's points, `[input, output]` in 0..1.
pub type Points = Vec<[f64; 2]>;

/// The master curve (all three channels, after theirs) and one curve per channel.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Curves {
    pub master: Points,
    pub r: Points,
    pub g: Points,
    pub b: Points,
}

/// The color tools' settings. Everything at its default is the picture as it was.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Color {
    pub lift: Wheel,
    pub gamma: Wheel,
    pub gain: Wheel,
    pub curves: Curves,
    /// -1..1: darker or brighter shadows.
    pub shadows: f64,
    /// -1..1: darker (recovered) or brighter highlights.
    pub highlights: f64,
    /// -1 (cooler) .. 1 (warmer).
    pub temperature: f64,
    /// -1 (greener) .. 1 (more magenta).
    pub tint: f64,
    /// 0..1.
    pub sharpen: f64,
    /// 0..1.
    pub denoise: f64,
    /// Slower, cleaner noise reduction (`nlmeans`) in place of the fast one (`hqdn3d`).
    pub denoise_hq: bool,
    /// A `.cube` LUT in the film, by its path in the film folder (`assets/Film.cube`).
    pub lut: Option<String>,
}

impl Color {
    /// Whether anything here changes the picture.
    pub fn changed(&self) -> bool {
        *self != Color::default()
    }
}

/// Lift, gamma and gain on one value (0..1) with each amount in -1..1:
/// `clamp((x * (1 - lift) + lift) * gain, 0, 1) ^ gamma`, where lift is `LIFT * l`, gain is
/// `1 + GAIN * k` and the gamma power is `2^(-GAMMA * g)` (above zero brightens the midtones).
pub fn lgg(x: f64, l: f64, g: f64, k: f64) -> f64 {
    let (l, p, k) = (LIFT * l, 2f64.powf(-GAMMA * g), 1.0 + GAIN * k);
    ((x * (1.0 - l) + l) * k).clamp(0.0, 1.0).powf(p)
}

/// The wheels as one `lutrgb`, each channel's expression the same formula as [`lgg`].
fn wheels(c: &Color) -> Option<String> {
    let mut parts = Vec::new();
    for (i, name) in ["r", "g", "b"].iter().enumerate() {
        let (l, g, k) = (LIFT * c.lift.channel(i), GAMMA * c.gamma.channel(i), GAIN * c.gain.channel(i));
        if off(l) && off(g) && off(k) {
            continue;
        }
        // (x * (1 - l) + l) * k as x * a + b.
        let (a, b, p) = ((1.0 - l) * (1.0 + k), l * (1.0 + k), 2f64.powf(-g));
        let inner = format!("clip(val/maxval*{}+{},0,1)", num(a), num(b));
        let e = if off(p - 1.0) { format!("maxval*{inner}") } else { format!("maxval*pow({inner},{})", num(p)) };
        parts.push(format!("{name}='{e}'"));
    }
    (!parts.is_empty()).then(|| format!("lutrgb={}", parts.join(":")))
}

/// A curve's points for `curves`: inside 0..1, in order, one per input; none when it has
/// fewer than two points or every point is on the diagonal (no change).
pub fn curve_points(p: &Points) -> Option<String> {
    let mut v: Vec<[f64; 2]> = p.iter().filter(|q| q[0].is_finite() && q[1].is_finite()).map(|q| [q[0].clamp(0.0, 1.0), q[1].clamp(0.0, 1.0)]).collect();
    v.sort_by(|a, b| a[0].total_cmp(&b[0]));
    v.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-4);
    if v.len() < 2 || v.iter().all(|q| (q[0] - q[1]).abs() < 1e-4) {
        return None;
    }
    Some(v.iter().map(|q| format!("{}/{}", num(q[0]), num(q[1]))).collect::<Vec<_>>().join(" "))
}

fn curves(c: &Curves) -> Option<String> {
    let parts: Vec<String> = [("red", &c.r), ("green", &c.g), ("blue", &c.b), ("master", &c.master)].into_iter().filter_map(|(n, p)| curve_points(p).map(|s| format!("{n}='{s}'"))).collect();
    (!parts.is_empty()).then(|| format!("curves=interp=pchip:{}", parts.join(":")))
}

/// The tone curve for shadows and highlights: the quarter and three-quarter tones moved by
/// `TONE` at full, black, mid-grey and white kept.
pub fn tone_points(shadows: f64, highlights: f64) -> Points {
    let (s, h) = (shadows.clamp(-1.0, 1.0), highlights.clamp(-1.0, 1.0));
    vec![[0.0, 0.0], [0.25, 0.25 + TONE * s], [0.5, 0.5], [0.75, 0.75 + TONE * h], [1.0, 1.0]]
}

/// ffmpeg's `colortemperature` approximation of a light's color at `k` kelvin.
fn kelvin_rgb(k: f64) -> [f64; 3] {
    let kelvin = k / 100.0;
    let (r, g) = if kelvin <= 66.0 {
        (1.0, 0.390_081_578_769_019_6 * kelvin.ln() - 0.631_841_443_788_627_4)
    } else {
        let t = (kelvin - 60.0).max(0.0);
        (1.292_936_186_062_745 * t.powf(-0.133_204_759_2), 1.129_890_860_895_294 * t.powf(-0.075_514_849_2))
    };
    let b = if kelvin >= 66.0 {
        1.0
    } else if kelvin <= 19.0 {
        0.0
    } else {
        0.543_206_789_110_196 * (kelvin - 10.0).ln() - 1.196_254_089_14
    };
    [r, g, b].map(|v| v.clamp(0.0, 1.0))
}

/// White balance as red, green and blue gains, brightness kept (Rec.709 luma of the gains is 1).
pub fn white_balance(temperature: f64, tint: f64) -> [f64; 3] {
    let (t, n) = (temperature.clamp(-1.0, 1.0), tint.clamp(-1.0, 1.0));
    if off(t) && off(n) {
        return [1.0; 3];
    }
    let k = 1e6 / (1e6 / 6500.0 + MIREDS * t);
    let (a, d) = (kelvin_rgb(k), kelvin_rgb(6500.0));
    let mut g = [a[0] / d[0], a[1] / d[1], a[2] / d[2]];
    g[1] *= 1.0 - TINT * n;
    let luma = 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];
    g.map(|v| v / luma)
}

/// The picture's color filters, or none when nothing is set. `lut` is the user's LUT file as
/// `finish::prepare` found it in the film.
pub fn filter(c: &Color, lut: Option<&Path>) -> Option<String> {
    let mut f = Vec::new();
    let d = c.denoise.clamp(0.0, 1.0);
    if !off(d) {
        if c.denoise_hq {
            f.push(format!("nlmeans=s={}:p=7:r=15", num(1.0 + 5.0 * d)));
        } else {
            let ls = 1.0 + 7.0 * d;
            f.push(format!("hqdn3d={}:{}:{}:{}", num(ls), num(0.75 * ls), num(1.5 * ls), num(1.125 * ls)));
        }
    }
    if let Some(lut) = lut {
        f.push(crate::logfootage::filter(lut));
    }
    f.extend(wheels(c));
    f.extend(curves(&c.curves));
    if !off(c.shadows) || !off(c.highlights) {
        if let Some(p) = curve_points(&tone_points(c.shadows, c.highlights)) {
            f.push(format!("curves=interp=pchip:master='{p}'"));
        }
    }
    let wb = white_balance(c.temperature, c.tint);
    if wb.iter().any(|g| !off(g - 1.0)) {
        f.push(format!("colorchannelmixer=rr={}:gg={}:bb={}", num(wb[0]), num(wb[1]), num(wb[2])));
    }
    let s = c.sharpen.clamp(0.0, 1.0);
    if !off(s) {
        f.push(format!("unsharp=lx=5:ly=5:la={}:cx=5:cy=5:ca=0", num(1.5 * s)));
    }
    (!f.is_empty()).then(|| f.join(","))
}

/// The LUT file a film-relative `.cube` path names, refused unless it is a 3D cube LUT inside the film.
pub fn find_lut(film: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    ensure!(!rel.is_empty() && !p.is_absolute() && p.components().all(|c| matches!(c, Component::Normal(_))), "A LUT must be a file in this film.");
    ensure!(p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("cube")), "A LUT must be a .cube file.");
    let path = film.join(p);
    let meta = std::fs::metadata(&path).map_err(|_| anyhow::anyhow!("The LUT {rel} is missing."))?;
    ensure!(meta.is_file() && meta.len() <= 64 << 20, "The LUT {rel} is not a LUT file.");
    let text = std::fs::read_to_string(&path).map_err(|_| anyhow::anyhow!("The LUT {rel} could not be read as text."))?;
    let size = text.lines().find_map(|l| l.trim().strip_prefix("LUT_3D_SIZE").and_then(|n| n.trim().parse::<u32>().ok()));
    ensure!(size.is_some_and(|n| (2..=256).contains(&n)), "{rel} is not a 3D .cube LUT (it has no LUT_3D_SIZE).");
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_set_is_no_filter() {
        assert_eq!(filter(&Color::default(), None), None);
        assert!(!Color::default().changed());
        assert_eq!(serde_json::from_str::<Color>("{}").unwrap(), Color::default());
    }

    #[test]
    fn wheels_are_one_lutrgb_with_the_lgg_formula() {
        let c = Color { lift: Wheel { y: 0.4, ..Default::default() }, ..Default::default() };
        // Lift 0.4 is 0.1 of the range: x * 0.9 + 0.1, the same in each channel.
        assert_eq!(filter(&c, None).unwrap(), "lutrgb=r='maxval*clip(val/maxval*0.9+0.1,0,1)':g='maxval*clip(val/maxval*0.9+0.1,0,1)':b='maxval*clip(val/maxval*0.9+0.1,0,1)'");
        // A blue push in the gain wheel touches only blue; gamma is a power.
        let c = Color { gain: Wheel { b: 0.5, ..Default::default() }, gamma: Wheel { y: 1.0, ..Default::default() }, ..Default::default() };
        let f = filter(&c, None).unwrap();
        assert!(f.starts_with("lutrgb=r='maxval*pow(clip(val/maxval*1+0,0,1),0.7071)':g='maxval*pow(clip(val/maxval*1+0,0,1),0.7071)':b='maxval*pow(clip(val/maxval*1.25+0,0,1),0.7071)'"), "{f}");
        // The formula: neutral is the identity, lift raises black, gain scales white, gamma bends mid-grey.
        for x in [0.0, 0.2, 0.5, 1.0] {
            assert!((lgg(x, 0.0, 0.0, 0.0) - x).abs() < 1e-12);
        }
        assert!((lgg(0.0, 1.0, 0.0, 0.0) - 0.25).abs() < 1e-12);
        assert!((lgg(0.5, 0.0, 0.0, -1.0) - 0.25).abs() < 1e-12);
        assert!((lgg(0.5, 0.0, 1.0, 0.0) - 0.5f64.powf(0.5f64.sqrt())).abs() < 1e-12);
        // Amounts beyond the wheel's edge stop at it.
        let w = Wheel { y: 0.8, r: 0.8, ..Default::default() };
        assert_eq!(w.channel(0), 1.0);
    }

    #[test]
    fn curves_and_tone_are_monotone_curves() {
        let c = Color { curves: Curves { master: vec![[0.0, 0.0], [0.5, 0.7], [1.0, 1.0]], r: vec![[1.0, 0.9], [0.0, 0.05]], g: vec![[0.0, 0.0], [1.0, 1.0]], ..Default::default() }, ..Default::default() };
        // Points are put in order; a diagonal curve is no change and is left out.
        assert_eq!(filter(&c, None).unwrap(), "curves=interp=pchip:red='0/0.05 1/0.9':master='0/0 0.5/0.7 1/1'");
        assert_eq!(curve_points(&vec![[0.5, 0.5]]), None);
        assert_eq!(curve_points(&vec![[-1.0, 2.0], [f64::NAN, 0.0], [1.0, 1.0]]).unwrap(), "0/1 1/1");
        let t = Color { shadows: 0.5, highlights: -1.0, ..Default::default() };
        assert_eq!(filter(&t, None).unwrap(), "curves=interp=pchip:master='0/0 0.25/0.31 0.5/0.5 0.75/0.63 1/1'");
    }

    #[test]
    fn white_balance_keeps_brightness_and_moves_the_right_way() {
        assert_eq!(white_balance(0.0, 0.0), [1.0; 3]);
        let warm = white_balance(1.0, 0.0);
        let cool = white_balance(-1.0, 0.0);
        let magenta = white_balance(0.0, 1.0);
        for g in [warm, cool, magenta] {
            assert!((0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2] - 1.0).abs() < 1e-9, "{g:?}");
        }
        assert!(warm[0] > 1.1 && warm[2] < 0.85, "{warm:?}");
        assert!(cool[2] > 1.2 && cool[0] < 0.9, "{cool:?}");
        assert!(magenta[1] < 1.0 && magenta[0] > 1.0 && magenta[2] > 1.0, "{magenta:?}");
        let f = filter(&Color { temperature: 1.0, ..Default::default() }, None).unwrap();
        assert!(f.starts_with("colorchannelmixer=rr=1.1"), "{f}");
    }

    #[test]
    fn detail_and_lut_in_order() {
        let c = Color { denoise: 0.5, sharpen: 0.4, tint: 0.2, lut: Some("assets/Film.cube".into()), ..Default::default() };
        let f = filter(&c, Some(Path::new("C:/f/assets/Film.cube"))).unwrap();
        let i = |s: &str| f.find(s).unwrap_or_else(|| panic!("{s} missing from {f}"));
        assert!(f.starts_with("hqdn3d=4.5:3.375:6.75:5.0625,lut3d=file='C\\:/f/assets/Film.cube':interp=tetrahedral"), "{f}");
        assert!(i("hqdn3d") < i("lut3d") && i("lut3d") < i("colorchannelmixer") && i("colorchannelmixer") < i("unsharp"));
        assert!(f.ends_with("unsharp=lx=5:ly=5:la=0.6:cx=5:cy=5:ca=0"), "{f}");
        let hq = filter(&Color { denoise: 1.0, denoise_hq: true, ..Default::default() }, None).unwrap();
        assert_eq!(hq, "nlmeans=s=6:p=7:r=15");
    }

    #[test]
    fn luts_must_be_cube_files_in_the_film() {
        let film = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(film.path().join("assets")).unwrap();
        std::fs::write(film.path().join("assets/Look.CUBE"), "TITLE \"x\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
        std::fs::write(film.path().join("assets/one.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
        assert!(find_lut(film.path(), "assets/Look.CUBE").is_ok());
        assert!(find_lut(film.path(), "assets/one.cube").unwrap_err().to_string().contains("not a 3D"));
        assert!(find_lut(film.path(), "assets/missing.cube").unwrap_err().to_string().contains("missing"));
        assert!(find_lut(film.path(), "../x.cube").is_err());
        assert!(find_lut(film.path(), "C:/x.cube").is_err());
        assert!(find_lut(film.path(), "assets/Look.png").is_err());
    }
}
