//! Scopes (0.8.0): the waveform (brightness across the picture), the RGB parade (red, green and
//! blue side by side), the vectorscope (color: hue round the circle, saturation out from the
//! middle) and the RGB histogram for one frame, with the look applied as it would be saved.
//! ffmpeg's `waveform`, `vectorscope` and `histogram` draw only the traces, on black, at the size
//! the app shows them in device pixels; the app draws the scales and labels over them in its own
//! type and colors.
use super::{Picture, base64};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Stdio};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Scopes {
    /// The time on the clip they were read at.
    pub at: f64,
    pub waveform: Picture,
    pub parade: Picture,
    pub vectorscope: Picture,
    pub histogram: Picture,
    /// Where the six 75% color bars land on the vectorscope, for its target marks.
    pub targets: Vec<Target>,
}

/// A color bar's place on the vectorscope, from 0 to 1 across and down its square.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Target {
    /// R, Yl, G, Cy, B or Mg.
    pub name: &'static str,
    pub x: f64,
    pub y: f64,
}

/// The size the app shows a scope at, in device pixels. The waveform, the parade and the
/// histogram are `width` by `height`; the vectorscope is `height` square.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Default for Size {
    fn default() -> Self {
        Size { width: 480, height: 256 }
    }
}

impl Size {
    /// Kept to what a dock can show: 96 to 2048 wide, 64 to 1024 high. Odd sizes stay odd: the
    /// pictures are RGB PNGs, so the app gets the pixels it asked for, not one fewer.
    pub fn clamped(self) -> Size {
        Size { width: self.width.clamp(96, 2048), height: self.height.clamp(64, 1024) }
    }
}

/// The colors of the red, green and blue traces: each channel lifted towards white a little, so
/// blue reads on black. Red, green and blue alone become (255, 90, 90), (90, 230, 110) and
/// (90, 140, 255); where they overlap they add up towards white.
const TINT: &str = "colorchannelmixer=rr=1:rg=0.35:rb=0.35:gr=0.35:gg=0.9:gb=0.55:br=0.35:bg=0.43:bb=1";

/// The scopes' filter graph from `[0:v]` to `[wave]`, `[parade]`, `[vec]` and `[hist]`, after
/// `look`. No graticule and no ffmpeg text: the app draws those. Brightness and color are read as
/// BT.709 video levels, which the vectorscope's targets are worked out for.
pub fn graph(look: Option<&str>, size: Size) -> String {
    let look = look.map(|l| format!("{l},")).unwrap_or_default();
    let Size { width: w, height: h } = size.clamped();
    // The parade's three traces share the width; each column of a waveform is one column of the
    // picture, 256 samples high, so the trace is as bright whatever the clip's size.
    let third = w.div_ceil(3);
    let trace = "waveform=mode=column:components=1:intensity=0.12:graticule=none:flags=0";
    let channel = |c: &str, keep: &str| format!("[p{c}]format=gray,{trace},format=gray,format=rgb24,lutrgb={keep}[w{c}]");
    [
        format!("[0:v]scale=w='min(640,iw)':h=-2:flags=bicubic,{look}format=gbrp,split=3[rgb][prd][yuv]"),
        "[yuv]scale=out_color_matrix=bt709:out_range=tv:flags=bicubic,format=yuv444p,split=2[y0][y1]".into(),
        format!("[y0]scale={w}:256:flags=area,{trace},scale={w}:{h}:flags=bicubic,format=rgb24[wave]"),
        format!("[prd]scale={third}:256:flags=area,format=gbrp,extractplanes=r+g+b[pr][pg][pb]"),
        channel("r", "g=0:b=0"),
        channel("g", "r=0:b=0"),
        channel("b", "r=0:g=0"),
        format!("[wr][wg][wb]hstack=inputs=3,{TINT},scale={w}:{h}:flags=bicubic,format=rgb24[parade]"),
        format!("[y1]vectorscope=mode=color3:intensity=0.03:graticule=none:flags=0:bgopacity=0,scale={h}:{h}:flags=bicubic,format=rgb24[vec]"),
        format!("[rgb]histogram=components=7:display_mode=overlay:level_height={h}:scale_height=0:bgopacity=0,format=gbrp,format=rgb24,{TINT},scale={w}:{h}:flags=bicubic,format=rgb24[hist]"),
    ]
    .join(";")
}

/// Where BT.709's 75% color bars land on ffmpeg's vectorscope: Cb across, Cr up, each at video
/// levels (16 to 240) on a 256 grid, measured to the pixel centre.
pub fn targets() -> Vec<Target> {
    [("R", [0.75, 0.0, 0.0]), ("Yl", [0.75, 0.75, 0.0]), ("G", [0.0, 0.75, 0.0]), ("Cy", [0.0, 0.75, 0.75]), ("B", [0.0, 0.0, 0.75]), ("Mg", [0.75, 0.0, 0.75])]
        .into_iter()
        .map(|(name, [r, g, b])| {
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let (cb, cr) = (128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748);
            Target { name, x: (cb + 0.5) / 256.0, y: (255.0 - cr + 0.5) / 256.0 }
        })
        .collect()
}

const PICTURES: [(&str, &str); 4] = [("wave", "waveform"), ("parade", "parade"), ("vec", "vectorscope"), ("hist", "histogram")];

/// The ffmpeg arguments: one frame at `at`, four pictures into `dir`. The time is cut down to
/// the millisecond, never rounded up: ffmpeg starts at the first frame at or after it, so a frame's
/// own time (1.96667 s) rounded up (1.967) would skip that frame, and past the last one read none.
pub fn arguments(input: &Path, at: f64, look: Option<&str>, size: Size, dir: &Path) -> Vec<String> {
    let ms = (at * 1000.0 + 1e-6).floor() / 1000.0;
    let seek = if ms > 0.0 { vec!["-ss".into(), format!("{ms:.3}")] } else { vec![] };
    with_seek(input, seek, look, size, dir, true)
}

/// The ffmpeg arguments for the clip's last frame: from a second before its end, each picture
/// written over frame by frame (`-update 1`), so the last frame's stays.
pub fn last_frame_arguments(input: &Path, look: Option<&str>, size: Size, dir: &Path) -> Vec<String> {
    with_seek(input, vec!["-sseof".into(), "-1".into()], look, size, dir, false)
}

fn with_seek(input: &Path, seek: Vec<String>, look: Option<&str>, size: Size, dir: &Path, one_frame: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error"].map(String::from).to_vec();
    a.extend(seek);
    a.extend(["-i".into(), input.to_string_lossy().into_owned(), "-filter_complex".into(), graph(look, size)]);
    for (label, name) in PICTURES {
        a.extend(["-map".into(), format!("[{label}]")]);
        if one_frame {
            a.extend(["-frames:v".into(), "1".into()]);
        }
        a.extend(["-update".into(), "1".into(), dir.join(format!("{name}.png")).to_string_lossy().into_owned()]);
    }
    a
}

fn run(ffmpeg: &Path, args: Vec<String>) -> Result<()> {
    let out = crate::finish::command(ffmpeg).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().context("ffmpeg could not be started")?;
    let said = String::from_utf8_lossy(&out.stderr);
    ensure!(out.status.success(), "ffmpeg couldn't read the scopes: {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail"));
    Ok(())
}

/// A PNG's width and height from its header.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    (png.len() > 24 && png.starts_with(b"\x89PNG\r\n\x1a\n")).then(|| (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap())))
}

/// Read the scopes for the frame of `input` at `at` seconds, at `size` device pixels.
pub fn read(ffmpeg: &Path, input: &Path, at: f64, look: Option<&str>, size: Size) -> Result<Scopes> {
    let dir = tempfile::tempdir()?;
    run(ffmpeg, arguments(input, at.max(0.0), look, size, dir.path()))?;
    // A clip played to its end stops with the playhead at its length, after its last frame, where
    // ffmpeg finds no frame and writes nothing. The player shows the last frame there: read that.
    if !dir.path().join("waveform.png").is_file() {
        run(ffmpeg, last_frame_arguments(input, look, size, dir.path()))?;
    }
    let pic = |name: &str| -> Result<Picture> {
        let png = std::fs::read(dir.path().join(format!("{name}.png"))).with_context(|| format!("ffmpeg made no {name}"))?;
        let (width, height) = png_size(&png).with_context(|| format!("the {name} is not a picture"))?;
        Ok(Picture { png: format!("data:image/png;base64,{}", base64(&png)), width, height })
    };
    Ok(Scopes { at, waveform: pic("waveform")?, parade: pic("parade")?, vectorscope: pic("vectorscope")?, histogram: pic("histogram")?, targets: targets() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_four_pictures() {
        let size = Size { width: 336, height: 256 };
        let a = arguments(Path::new("in.mov"), 2.5, Some("eq=contrast=1.2"), size, Path::new("t")).join(" ");
        assert!(a.starts_with("-hide_banner -nostdin -y -v error -ss 2.500 -i in.mov -filter_complex [0:v]scale=w='min(640,iw)':h=-2:flags=bicubic,eq=contrast=1.2,format=gbrp,split=3"), "{a}");
        for (l, n) in PICTURES {
            assert!(a.contains(&format!("-map [{l}] -frames:v 1 -update 1 {}", Path::new("t").join(format!("{n}.png")).display())), "{a}");
        }
        // A frame's own time is cut down, not rounded up past it; whole milliseconds stay.
        let at = |t: f64| arguments(Path::new("in.mov"), t, None, size, Path::new("t")).join(" ");
        assert!(at(59.0 / 30.0).contains("-ss 1.966 -i"), "{}", at(59.0 / 30.0));
        assert!(at(1.001).contains("-ss 1.001 -i") && at(0.0004).starts_with("-hide_banner -nostdin -y -v error -i in.mov"), "{} / {}", at(1.001), at(0.0004));
        // The last frame: a second from the end, every frame written over the same four files.
        let l = last_frame_arguments(Path::new("in.mov"), None, size, Path::new("t")).join(" ");
        assert!(l.starts_with("-hide_banner -nostdin -y -v error -sseof -1 -i in.mov -filter_complex") && !l.contains("-frames:v"), "{l}");
        assert!(l.contains(&format!("-map [wave] -update 1 {}", Path::new("t").join("waveform.png").display())), "{l}");
        assert_eq!(png_size(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\xa0rest"), Some((256, 160)));
        assert_eq!(png_size(b"GIF89a"), None);
    }

    /// ffmpeg draws only the traces: no graticule and no text of its own. The app draws the
    /// scales and labels, so they match its type and colors.
    #[test]
    fn ffmpeg_draws_only_the_traces() {
        let g = graph(Some("eq=contrast=1.2"), Size { width: 336, height: 256 });
        let filters: Vec<&str> = g.split([';', ',']).collect();
        let scopes: Vec<&&str> = filters.iter().filter(|f| f.contains("waveform=") || f.contains("vectorscope=")).collect();
        // The waveform, the parade's three channels and the vectorscope.
        assert_eq!(scopes.len(), 5, "{g}");
        for f in scopes {
            assert!(f.contains("graticule=none") && f.contains(":flags=0"), "{f}");
        }
        for text in ["graticule=green", "graticule=color", "graticule=orange", "graticule=invert", "numbers", "dots", "flags=name", "drawtext", "scale_height=12"] {
            assert!(!g.contains(text), "{text} in {g}");
        }
        assert!(g.contains("histogram=components=7:display_mode=overlay") && g.contains("scale_height=0") && g.contains("vectorscope=mode=color3"), "{g}");
    }

    /// Every picture is scaled to the asked size; the vectorscope is square at the asked height.
    #[test]
    fn pictures_come_at_the_asked_size() {
        let g = graph(None, Size { width: 501, height: 255 });
        // Odd sizes as asked: 501 by 255.
        for label in ["wave", "parade", "hist"] {
            assert!(g.contains(&format!("scale=501:255:flags=bicubic,format=rgb24[{label}]")), "{label}: {g}");
        }
        assert!(g.contains("scale=255:255:flags=bicubic,format=rgb24[vec]") && g.contains("scale=167:256:flags=area,format=gbrp,extractplanes"), "{g}");
        assert_eq!(Size { width: 10, height: 5000 }.clamped(), Size { width: 96, height: 1024 });
    }

    /// The six targets sit where ffmpeg puts BT.709's 75% bars: measured on its vectorscope at
    /// (109, 43) red, (45, 119) yellow, (64, 202) green and (212, 135) blue, of 256, give or take
    /// ffmpeg's rounding.
    #[test]
    fn targets_are_the_75_percent_bars() {
        let t = targets();
        assert_eq!(t.iter().map(|t| t.name).collect::<Vec<_>>(), ["R", "Yl", "G", "Cy", "B", "Mg"]);
        let at = |n: &str| t.iter().find(|t| t.name == n).map(|t| (t.x * 256.0, t.y * 256.0)).unwrap();
        for (n, (x, y)) in [("R", (109.0, 43.0)), ("Yl", (45.0, 119.0)), ("G", (64.0, 202.0)), ("B", (212.0, 135.0))] {
            let (tx, ty) = at(n);
            assert!((tx - x - 0.5).abs() <= 1.5 && (ty - y - 0.5).abs() <= 1.5, "{n} at {tx:.1},{ty:.1}, ffmpeg's at {x},{y}");
        }
        // Opposites sit opposite each other across the middle.
        for (a, b) in [("R", "Cy"), ("G", "Mg"), ("B", "Yl")] {
            let ((ax, ay), (bx, by)) = (at(a), at(b));
            assert!(((ax + bx) / 2.0 - 128.5).abs() < 1.0 && ((ay + by) / 2.0 - 128.0).abs() < 1.0, "{a}/{b}");
        }
    }
}
