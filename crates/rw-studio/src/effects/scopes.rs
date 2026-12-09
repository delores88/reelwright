//! Scopes (0.8.0): the waveform (brightness across the picture), the RGB parade (red, green and
//! blue side by side), the vectorscope (color: hue round the circle, saturation out from the
//! middle) and the RGB histogram for one frame, with the look applied as it would be saved.
//! ffmpeg's `waveform` and `vectorscope` draw only the traces, on black, at the size the app shows
//! them in device pixels; the app draws the scales and labels over them in its own type and
//! colors. The histogram is the frame's count of pixels at each level, which the app draws: 8-bit
//! video turned into RGB leaves every few levels empty, and only counts can be binned smooth (a
//! picture of the comb can't).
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
    pub histogram: Levels,
    /// Where the six 75% color bars land on the vectorscope, for its target marks.
    pub targets: Vec<Target>,
}

/// How many of the frame's pixels sit at each level, 0 to 255, in red, green and blue, and in
/// luma (0.9.0: the brightness the waveform shows, BT.709's weights of the same RGB) (of the copy
/// the scopes read, at most 640 pixels wide).
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Levels {
    pub red: Vec<u32>,
    pub green: Vec<u32>,
    pub blue: Vec<u32>,
    pub luma: Vec<u32>,
}

/// Count the levels of RGB bytes, three to a pixel.
pub fn levels(rgb: &[u8]) -> Result<Levels> {
    ensure!(!rgb.is_empty() && rgb.len().is_multiple_of(3), "the frame's levels are {} bytes, not whole pixels", rgb.len());
    let mut l = Levels { red: vec![0; 256], green: vec![0; 256], blue: vec![0; 256], luma: vec![0; 256] };
    for px in rgb.as_chunks::<3>().0 {
        l.red[px[0] as usize] += 1;
        l.green[px[1] as usize] += 1;
        l.blue[px[2] as usize] += 1;
        // Luma in whole levels: 0.2126 R + 0.7152 G + 0.0722 B, rounded (the weights in ten-thousandths).
        let y = (2126 * px[0] as u32 + 7152 * px[1] as u32 + 722 * px[2] as u32 + 5000) / 10000;
        l.luma[y.min(255) as usize] += 1;
    }
    Ok(l)
}

/// A color bar's place on the vectorscope, from 0 to 1 across and down its square.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Target {
    /// R, Yl, G, Cy, B or Mg.
    pub name: &'static str,
    pub x: f64,
    pub y: f64,
}

/// The size the app shows a scope at, in device pixels. The waveform and the parade are `width`
/// by `height`; the vectorscope is `vector` square, or `height` when that isn't given (0.9.0: the
/// Scopes dock's panes each have their own size, and a zoomed vectorscope is read twice as large
/// and shown in part). (The app draws the histogram at any size.)
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vector: Option<u32>,
}

impl Default for Size {
    fn default() -> Self {
        Size { width: 480, height: 256, vector: None }
    }
}

impl Size {
    /// Kept to what a dock can show: 96 to 2048 wide, 64 to 1024 high, the vectorscope 64 to 2048
    /// square (a zoomed one is read at twice its size). Odd sizes stay odd: the pictures are RGB
    /// PNGs, so the app gets the pixels it asked for, not one fewer.
    pub fn clamped(self) -> Size {
        Size { width: self.width.clamp(96, 2048), height: self.height.clamp(64, 1024), vector: self.vector.map(|v| v.clamp(64, 2048)) }
    }
    /// The vectorscope's side.
    fn side(self) -> u32 {
        self.vector.unwrap_or(self.height)
    }
}

/// The colors of the parade's red, green and blue traces: each channel lifted towards white a
/// little, so blue reads on black. Red, green and blue alone become (255, 90, 90), (90, 230, 110)
/// and (90, 140, 255), the colors the app draws the histogram in.
const TINT: &str = "colorchannelmixer=rr=1:rg=0.35:rb=0.35:gr=0.35:gg=0.9:gb=0.55:br=0.35:bg=0.43:bb=1";

/// The scopes' filter graph from `[0:v]` to `[wave]`, `[parade]`, `[vec]` and `[lvl]` (the RGB
/// frame the histogram is counted from), after `look`. No graticule and no ffmpeg text: the app
/// draws those. Brightness and color are read as BT.709 video levels, which the vectorscope's
/// targets are worked out for.
pub fn graph(look: Option<&str>, size: Size) -> String {
    let look = look.map(|l| format!("{l},")).unwrap_or_default();
    let size = size.clamped();
    let (w, h, v) = (size.width, size.height, size.side());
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
        format!("[y1]vectorscope=mode=color3:intensity=0.03:graticule=none:flags=0:bgopacity=0,scale={v}:{v}:flags=bicubic,format=rgb24[vec]"),
        "[rgb]format=rgb24[lvl]".into(),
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

const PICTURES: [(&str, &str); 3] = [("wave", "waveform"), ("parade", "parade"), ("vec", "vectorscope")];
/// The RGB frame the histogram is counted from, raw, next to the pictures.
const LEVELS: &str = "levels.rgb";

/// The ffmpeg arguments: one frame at `at`, three pictures and the raw frame into `dir`. The time is cut down to
/// the millisecond, never rounded up: ffmpeg starts at the first frame at or after it, so a frame's
/// own time (1.96667 s) rounded up (1.967) would skip that frame, and past the last one read none.
pub fn arguments(input: &Path, at: f64, look: Option<&str>, size: Size, dir: &Path) -> Vec<String> {
    let ms = (at * 1000.0 + 1e-6).floor() / 1000.0;
    let seek = if ms > 0.0 { vec!["-ss".into(), format!("{ms:.3}")] } else { vec![] };
    with_seek(input, seek, look, size, dir, true)
}

/// The ffmpeg arguments for the clip's last frame: from a second before its end, each file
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
    a.extend(["-map".into(), "[lvl]".into()]);
    if one_frame {
        a.extend(["-frames:v".into(), "1".into()]);
    }
    a.extend(["-c:v", "rawvideo", "-pix_fmt", "rgb24", "-f", "image2", "-update", "1"].map(String::from));
    a.push(dir.join(LEVELS).to_string_lossy().into_owned());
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
    let rgb = std::fs::read(dir.path().join(LEVELS)).context("ffmpeg made no frame to count the histogram from")?;
    Ok(Scopes { at, waveform: pic("waveform")?, parade: pic("parade")?, vectorscope: pic("vectorscope")?, histogram: levels(&rgb)?, targets: targets() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_three_pictures_and_the_levels() {
        let size = Size { width: 336, height: 256, vector: None };
        let a = arguments(Path::new("in.mov"), 2.5, Some("eq=contrast=1.2"), size, Path::new("t")).join(" ");
        assert!(a.starts_with("-hide_banner -nostdin -y -v error -ss 2.500 -i in.mov -filter_complex [0:v]scale=w='min(640,iw)':h=-2:flags=bicubic,eq=contrast=1.2,format=gbrp,split=3"), "{a}");
        for (l, n) in PICTURES {
            assert!(a.contains(&format!("-map [{l}] -frames:v 1 -update 1 {}", Path::new("t").join(format!("{n}.png")).display())), "{a}");
        }
        assert!(a.ends_with(&format!("-map [lvl] -frames:v 1 -c:v rawvideo -pix_fmt rgb24 -f image2 -update 1 {}", Path::new("t").join("levels.rgb").display())), "{a}");
        // A frame's own time is cut down, not rounded up past it; whole milliseconds stay.
        let at = |t: f64| arguments(Path::new("in.mov"), t, None, size, Path::new("t")).join(" ");
        assert!(at(59.0 / 30.0).contains("-ss 1.966 -i"), "{}", at(59.0 / 30.0));
        assert!(at(1.001).contains("-ss 1.001 -i") && at(0.0004).starts_with("-hide_banner -nostdin -y -v error -i in.mov"), "{} / {}", at(1.001), at(0.0004));
        // The last frame: a second from the end, every frame written over the same four files.
        let l = last_frame_arguments(Path::new("in.mov"), None, size, Path::new("t")).join(" ");
        assert!(l.starts_with("-hide_banner -nostdin -y -v error -sseof -1 -i in.mov -filter_complex") && !l.contains("-frames:v"), "{l}");
        assert!(l.contains(&format!("-map [wave] -update 1 {}", Path::new("t").join("waveform.png").display())), "{l}");
        assert!(l.ends_with(&format!("-map [lvl] -c:v rawvideo -pix_fmt rgb24 -f image2 -update 1 {}", Path::new("t").join("levels.rgb").display())), "{l}");
        assert_eq!(png_size(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\xa0rest"), Some((256, 160)));
        assert_eq!(png_size(b"GIF89a"), None);
    }

    /// ffmpeg draws only the traces: no graticule and no text of its own. The app draws the
    /// scales and labels, so they match its type and colors.
    #[test]
    fn ffmpeg_draws_only_the_traces() {
        let g = graph(Some("eq=contrast=1.2"), Size { width: 336, height: 256, vector: None });
        let filters: Vec<&str> = g.split([';', ',']).collect();
        let scopes: Vec<&&str> = filters.iter().filter(|f| f.contains("waveform=") || f.contains("vectorscope=")).collect();
        // The waveform, the parade's three channels and the vectorscope.
        assert_eq!(scopes.len(), 5, "{g}");
        assert!(!g.contains("histogram="), "the app draws the histogram from the levels: {g}");
        for f in scopes {
            assert!(f.contains("graticule=none") && f.contains(":flags=0"), "{f}");
        }
        for text in ["graticule=green", "graticule=color", "graticule=orange", "graticule=invert", "numbers", "dots", "flags=name", "drawtext", "scale_height="] {
            assert!(!g.contains(text), "{text} in {g}");
        }
        assert!(g.contains("vectorscope=mode=color3") && g.contains("[rgb]format=rgb24[lvl]"), "{g}");
    }

    /// Every picture is scaled to the asked size; the vectorscope is square at the asked height,
    /// or at its own side when one is asked (0.9.0).
    #[test]
    fn pictures_come_at_the_asked_size() {
        let g = graph(None, Size { width: 501, height: 255, vector: None });
        // Odd sizes as asked: 501 by 255.
        for label in ["wave", "parade"] {
            assert!(g.contains(&format!("scale=501:255:flags=bicubic,format=rgb24[{label}]")), "{label}: {g}");
        }
        assert!(g.contains("scale=255:255:flags=bicubic,format=rgb24[vec]") && g.contains("scale=167:256:flags=area,format=gbrp,extractplanes"), "{g}");
        assert_eq!(Size { width: 10, height: 5000, vector: None }.clamped(), Size { width: 96, height: 1024, vector: None });
        let g = graph(None, Size { width: 501, height: 255, vector: Some(611) });
        assert!(g.contains("scale=611:611:flags=bicubic,format=rgb24[vec]") && g.contains("scale=501:255:flags=bicubic,format=rgb24[wave]"), "{g}");
        assert_eq!(Size { width: 300, height: 200, vector: Some(9000) }.clamped().vector, Some(2048));
        // The app's request without a side (0.8.x) still reads, and says none back.
        let old: Size = serde_json::from_str(r#"{"width":300,"height":200}"#).unwrap();
        assert_eq!(old, Size { width: 300, height: 200, vector: None });
        assert!(!serde_json::to_string(&old).unwrap().contains("vector"));
    }

    /// The histogram counts every pixel once in each channel, at its level; a frame that is not
    /// whole pixels is refused.
    #[test]
    fn levels_count_each_pixel_in_each_channel() {
        let l = levels(&[191, 64, 32, 191, 0, 255, 0, 64, 255]).unwrap();
        assert_eq!((l.red[191], l.red[0], l.green[64], l.green[0], l.blue[255], l.blue[32]), (2, 1, 2, 1, 2, 1));
        assert!(l.red.len() == 256 && l.green.len() == 256 && l.blue.len() == 256 && l.luma.len() == 256);
        assert_eq!(l.red.iter().sum::<u32>(), 3);
        // Luma, BT.709: 0.2126 R + 0.7152 G + 0.0722 B. (191, 64, 32) is 88.69, (191, 0, 255) 59.02,
        // (0, 64, 255) 64.18; white is 255 and black 0, each pixel counted once.
        assert_eq!((l.luma[89], l.luma[59], l.luma[64]), (1, 1, 1));
        assert_eq!(l.luma.iter().sum::<u32>(), 3);
        let ends = levels(&[255, 255, 255, 0, 0, 0, 255, 255, 255]).unwrap();
        assert_eq!((ends.luma[255], ends.luma[0]), (2, 1));
        assert!(levels(&[1, 2]).is_err() && levels(&[]).is_err());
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
