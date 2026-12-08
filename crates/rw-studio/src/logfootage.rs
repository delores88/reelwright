//! Log footage (0.6.0). Cameras shooting a log profile (Sony S-Log3, for example on an a7-series
//! body) record a flat, grey picture that keeps more highlight and shadow detail; it needs
//! converting to normal (Rec.709) color before it looks right. Reelwright recognises Sony S-Log3
//! from the XML file the camera writes beside each clip (C0001M01.XML for C0001.MP4), shows its
//! preview in normal color, and converts it in Finish (Look > Log footage), on by default for a
//! recognised clip and switchable for any clip.
//!
//! The conversion is technical, with a soft highlight roll-off rather than a creative look:
//! S-Log3 code values to scene light (Sony's published S-Log3 formula), S-Gamut3.Cine or
//! S-Gamut3 to Rec.709 primaries (matrices derived from the published primaries, D65), a
//! shoulder that keeps mid-grey and below as they are and rolls highlights off towards white,
//! then the Rec.709 transfer. It is written as a 33-point .cube LUT for ffmpeg's lut3d.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Log {
    /// S-Log3 with S-Gamut3.Cine (the usual Sony choice).
    Slog3Cine,
    /// S-Log3 with S-Gamut3.
    Slog3,
}

impl Log {
    pub fn label(self) -> &'static str {
        match self {
            Log::Slog3Cine => "S-Log3 / S-Gamut3.Cine",
            Log::Slog3 => "S-Log3 / S-Gamut3",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Log::Slog3Cine => "slog3-sgamut3cine-to-rec709",
            Log::Slog3 => "slog3-sgamut3-to-rec709",
        }
    }
    /// Scene-linear camera RGB to scene-linear Rec.709 RGB.
    fn matrix(self) -> [[f64; 3]; 3] {
        match self {
            Log::Slog3Cine => [
                [1.6269474097, -0.5401385389, -0.0868088709],
                [-0.1785155271, 1.4179409275, -0.2394254003],
                [-0.0444361150, -0.1959199662, 1.2403560812],
            ],
            Log::Slog3 => [
                [1.8779151284, -0.7941687613, -0.0837463671],
                [-0.1768069813, 1.3509996209, -0.1741926396],
                [-0.0262011264, -0.1484222623, 1.1746233888],
            ],
        }
    }
}

/// The log profile Sony's sidecar XML names for `clip`, if there is one beside it.
pub fn detect(clip: &Path) -> Option<Log> {
    let dir = clip.parent()?;
    let stem = clip.file_stem()?.to_str()?.to_ascii_lowercase();
    let xml = std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        (name.starts_with(&stem) && name.ends_with(".xml") && name.len() <= stem.len() + 8).then(|| e.path())
    })?;
    let meta = std::fs::metadata(&xml).ok()?;
    if meta.len() > 1 << 20 {
        return None;
    }
    from_sidecar(&std::fs::read_to_string(xml).ok()?)
}

/// Read the profile from the sidecar's CaptureGammaEquation and CaptureColorPrimaries items.
pub fn from_sidecar(xml: &str) -> Option<Log> {
    let item = |name: &str| {
        let at = xml.find(&format!("name=\"{name}\""))?;
        let rest = &xml[at..];
        let v = rest.find("value=\"")? + 7;
        let end = rest[v..].find('"')?;
        Some(rest[v..v + end].to_ascii_lowercase())
    };
    let gamma = item("CaptureGammaEquation")?;
    if !gamma.starts_with("s-log3") {
        return None;
    }
    let primaries = item("CaptureColorPrimaries").unwrap_or_default();
    Some(if gamma.contains("cine") || primaries.contains("cine") { Log::Slog3Cine } else if primaries.contains("s-gamut3") { Log::Slog3 } else { Log::Slog3Cine })
}

/// S-Log3 code value (10-bit, 0..1023) to scene light, where 0.18 is mid-grey.
fn slog3_to_linear(cv: f64) -> f64 {
    if cv >= 171.2102946929 {
        10f64.powf((cv - 420.0) / 261.5) * (0.18 + 0.01) - 0.01
    } else {
        (cv - 95.0) * 0.01125 / (171.2102946929 - 95.0)
    }
}

/// Keep mid-grey and below as they are; roll everything above the knee off towards 1.0.
fn shoulder(x: f64) -> f64 {
    const KNEE: f64 = 0.55;
    if x <= KNEE { x } else { KNEE + (1.0 - KNEE) * (1.0 - (-(x - KNEE) / (1.0 - KNEE)).exp()) }
}

fn rec709_oetf(l: f64) -> f64 {
    let l = l.clamp(0.0, 1.0);
    if l < 0.018 { 4.5 * l } else { 1.099 * l.powf(0.45) - 0.099 }
}

/// One input RGB (0..1, as ffmpeg hands video-range footage to lut3d) to its Rec.709 output.
pub fn convert(log: Log, rgb: [f64; 3]) -> [f64; 3] {
    // Video range: 0..1 is code value 64..940.
    let lin = rgb.map(|v| slog3_to_linear(64.0 + v * 876.0));
    let m = log.matrix();
    let out: [f64; 3] = std::array::from_fn(|i| m[i][0] * lin[0] + m[i][1] * lin[1] + m[i][2] * lin[2]);
    out.map(|v| rec709_oetf(shoulder(v.max(0.0))))
}

const SIZE: usize = 33;

/// The conversion as a .cube LUT (red changes fastest, as the format requires).
pub fn cube(log: Log) -> String {
    let mut s = format!("TITLE \"Reelwright {}\"\n# {} to Rec.709, technical with a soft highlight roll-off\nLUT_3D_SIZE {SIZE}\n", log.tag(), log.label());
    let step = 1.0 / (SIZE - 1) as f64;
    for b in 0..SIZE {
        for g in 0..SIZE {
            for r in 0..SIZE {
                let o = convert(log, [r as f64 * step, g as f64 * step, b as f64 * step]);
                s.push_str(&format!("{:.6} {:.6} {:.6}\n", o[0], o[1], o[2]));
            }
        }
    }
    s
}

/// The LUT file in `dir`, written once.
pub fn lut_file(dir: &Path, log: Log) -> anyhow::Result<PathBuf> {
    let path = dir.join(format!("{}.cube", log.tag()));
    let text = cube(log);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&path, text)?;
    }
    Ok(path)
}

/// The ffmpeg filter that applies a LUT file (its path escaped for a filtergraph).
pub fn filter(lut: &Path) -> String {
    format!("lut3d=file={}:interp=tetrahedral", filter_path(lut))
}

/// A file path as a filter option's value in a filtergraph: forward slashes, then escaped for
/// the option parser (`\ ' :`) and again for the graph parser (`\ ' [ ] , ;`), so any folder
/// name (an apostrophe, brackets, a comma) reaches ffmpeg as it is.
pub(crate) fn filter_path(p: &Path) -> String {
    let escape = |s: &str, special: &[char]| {
        let mut out = String::with_capacity(s.len() + 8);
        for c in s.chars() {
            if special.contains(&c) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let p = p.to_string_lossy().replace('\\', "/");
    // '=' too: ffmpeg reads a leading run of letters, digits and `- _ / .` up to an '=' as an
    // option's name, so a share's //nas/video/my=film would name an option.
    escape(&escape(&p, &['\\', '\'', ':', '=']), &['\\', '\'', '[', ']', ',', ';'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s_log3_lands_mid_grey_and_white_where_rec709_puts_them() {
        // S-Log3 18% grey is code value 420, which is (420-64)/876 in ffmpeg's 0..1.
        let grey = convert(Log::Slog3Cine, [(420.0 - 64.0) / 876.0; 3]);
        assert!((grey[0] - rec709_oetf(0.18)).abs() < 1e-6 && (grey[1] - grey[2]).abs() < 1e-6, "{grey:?}");
        assert!((grey[0] - 0.409).abs() < 0.002);
        // Black stays black, the brightest code value lands just under white, nothing goes past it.
        assert!(convert(Log::Slog3Cine, [0.0; 3])[0] < 0.01);
        let top = convert(Log::Slog3, [1.0; 3]);
        assert!(top.iter().all(|v| *v > 0.95 && *v <= 1.0), "{top:?}");
        // A saturated camera red stays within range.
        assert!(convert(Log::Slog3Cine, [0.8, 0.3, 0.3]).iter().all(|v| (0.0..=1.0).contains(v)));
        let c = cube(Log::Slog3Cine);
        assert!(c.contains("LUT_3D_SIZE 33"));
        assert_eq!(c.lines().filter(|l| l.split(' ').count() == 3 && !l.starts_with('#') && !l.starts_with("LUT") && !l.starts_with("TITLE")).count(), 33 * 33 * 33);
        assert_eq!(filter(Path::new(r"C:\films\a\work\.luts\x.cube")), r"lut3d=file=C\\:/films/a/work/.luts/x.cube:interp=tetrahedral");
        // Each level's special characters, escaped once for the option and once for the graph.
        assert_eq!(filter_path(Path::new(r"C:\Users\O'Brien [1], a;b\x.cube")), r"C\\:/Users/O\\\'Brien \[1\]\, a\;b/x.cube");
    }

    /// A share's path starts with letters and slashes, which ffmpeg reads as an option's name up
    /// to the first '=' (`movie=//nas/video/my=film/...` names an option "//nas/video/my"), so
    /// '=' is escaped for the option level too.
    #[test]
    fn a_share_path_with_an_equals_sign_stays_one_value() {
        assert_eq!(filter_path(Path::new(r"\\nas\video\my=film\assets\a.mp4")), r"//nas/video/my\\=film/assets/a.mp4");
        assert_eq!(filter(Path::new(r"\\nas\v\a=b\x.cube")), r"lut3d=file=//nas/v/a\\=b/x.cube:interp=tetrahedral");
    }

    #[test]
    fn sony_sidecars_name_the_profile() {
        let cine = r#"<Group name="CameraUnitMetadataSet"><Item name="CaptureGammaEquation" value="s-log3-cine"/><Item name="CaptureColorPrimaries" value="S-Gamut3.Cine"/></Group>"#;
        assert_eq!(from_sidecar(cine), Some(Log::Slog3Cine));
        let sg3 = r#"<Item name="CaptureGammaEquation" value="s-log3"/><Item name="CaptureColorPrimaries" value="S-Gamut3"/>"#;
        assert_eq!(from_sidecar(sg3), Some(Log::Slog3));
        assert_eq!(from_sidecar(r#"<Item name="CaptureGammaEquation" value="rec709"/>"#), None);
        assert_eq!(from_sidecar("<xml/>"), None);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("C0001.MP4"), b"x").unwrap();
        std::fs::write(dir.path().join("C0001M01.XML"), cine).unwrap();
        std::fs::write(dir.path().join("C0002.MP4"), b"x").unwrap();
        assert_eq!(detect(&dir.path().join("C0001.MP4")), Some(Log::Slog3Cine));
        assert_eq!(detect(&dir.path().join("C0002.MP4")), None);
    }
}

#[cfg(test)]
mod real {
    /// RW_FFMPEG=<ffmpeg> RW_CLIP=<a clip> RW_KEEP=<folder for the results> cargo test -p rw-studio real_slog -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_slog() {
        let ff = std::path::PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
        let keep = std::path::PathBuf::from(std::env::var("RW_KEEP").unwrap());
        let film = keep.join("film");
        std::fs::create_dir_all(film.join("assets")).unwrap();
        let clip = film.join("assets/C0001.MP4");
        std::fs::copy(std::env::var("RW_CLIP").unwrap(), &clip).unwrap();
        std::fs::write(film.join("assets/C0001M01.XML"), r#"<Item name="CaptureGammaEquation" value="s-log3-cine"/><Item name="CaptureColorPrimaries" value="S-Gamut3.Cine"/>"#).unwrap();
        assert_eq!(super::detect(&clip), Some(super::Log::Slog3Cine));
        let shown = crate::playable::for_player(Some(&ff), &film, &clip, |p| println!("preview of {:?} {:?}", p.vcodec, p.pix_fmt)).unwrap();
        println!("preview: {}", shown.display());
        assert_ne!(shown, clip, "log footage always gets a converted preview");
        let e = crate::finish::Edits { log: Some(super::Log::Slog3Cine), start: Some(0.2), end: Some(1.2), ..Default::default() };
        let out = crate::finish::render(&ff, &film, &clip, &e, |_| {}).unwrap();
        println!("finished: {}", out.display());
    }
}
