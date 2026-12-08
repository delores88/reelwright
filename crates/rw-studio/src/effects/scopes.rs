//! Scopes (0.8.0): the waveform (brightness across the picture), the vectorscope (color: hue
//! round the circle, saturation out from the middle) and the brightness histogram for one frame,
//! with the look applied as it would be saved. Drawn by ffmpeg's `waveform`, `vectorscope` and
//! `histogram`, in grey and green, from a copy at most 960 pixels wide.
use super::{Picture, base64};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{path::Path, process::Stdio};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Scopes {
    /// The time on the clip they were read at.
    pub at: f64,
    pub waveform: Picture,
    pub vectorscope: Picture,
    pub histogram: Picture,
}

/// The scopes' filter graph from `[0:v]` to `[wave]`, `[vec]` and `[hist]`, after `look`.
pub fn graph(look: Option<&str>) -> String {
    let look = look.map(|l| format!("{l},")).unwrap_or_default();
    [
        format!("[0:v]scale=w='min(960,iw)':h=-2:flags=bicubic,{look}format=yuv444p,split=3[s0][s1][s2]"),
        "[s0]waveform=mode=column:components=1:intensity=0.06:graticule=green:flags=numbers+dots:scale=digital,format=rgb24[wave]".into(),
        "[s1]vectorscope=mode=gray:intensity=0.08:graticule=green:flags=name,format=rgb24[vec]".into(),
        "[s2]histogram=components=1:level_height=160:scale_height=12,format=rgb24[hist]".into(),
    ]
    .join(";")
}

/// The ffmpeg arguments: one frame at `at`, three pictures into `dir`.
pub fn arguments(input: &Path, at: f64, look: Option<&str>, dir: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error"].map(String::from).to_vec();
    if at > 0.0 {
        a.extend(["-ss".into(), format!("{at:.3}")]);
    }
    a.extend(["-i".into(), input.to_string_lossy().into_owned(), "-filter_complex".into(), graph(look)]);
    for (label, name) in [("wave", "waveform"), ("vec", "vectorscope"), ("hist", "histogram")] {
        a.extend(["-map".into(), format!("[{label}]"), "-frames:v".into(), "1".into(), "-update".into(), "1".into(), dir.join(format!("{name}.png")).to_string_lossy().into_owned()]);
    }
    a
}

/// A PNG's width and height from its header.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    (png.len() > 24 && png.starts_with(b"\x89PNG\r\n\x1a\n")).then(|| (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap())))
}

/// Read the scopes for the frame of `input` at `at` seconds.
pub fn read(ffmpeg: &Path, input: &Path, at: f64, look: Option<&str>) -> Result<Scopes> {
    let dir = tempfile::tempdir()?;
    let out = crate::finish::command(ffmpeg).args(arguments(input, at.max(0.0), look, dir.path())).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().context("ffmpeg could not be started")?;
    let said = String::from_utf8_lossy(&out.stderr);
    ensure!(out.status.success(), "ffmpeg couldn't read the scopes: {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail"));
    let pic = |name: &str| -> Result<Picture> {
        let png = std::fs::read(dir.path().join(format!("{name}.png"))).with_context(|| format!("ffmpeg made no {name}"))?;
        let (width, height) = png_size(&png).with_context(|| format!("the {name} is not a picture"))?;
        Ok(Picture { png: format!("data:image/png;base64,{}", base64(&png)), width, height })
    };
    Ok(Scopes { at, waveform: pic("waveform")?, vectorscope: pic("vectorscope")?, histogram: pic("histogram")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_three_pictures() {
        let a = arguments(Path::new("in.mov"), 2.5, Some("eq=contrast=1.2"), Path::new("t")).join(" ");
        assert!(a.starts_with("-hide_banner -nostdin -y -v error -ss 2.500 -i in.mov -filter_complex [0:v]scale=w='min(960,iw)':h=-2:flags=bicubic,eq=contrast=1.2,format=yuv444p,split=3"), "{a}");
        for (l, n) in [("wave", "waveform"), ("vec", "vectorscope"), ("hist", "histogram")] {
            assert!(a.contains(&format!("-map [{l}] -frames:v 1 -update 1 {}", Path::new("t").join(format!("{n}.png")).display())), "{a}");
        }
        // Green and grey only.
        let g = graph(None);
        assert!(g.contains("[0:v]scale=w='min(960,iw)':h=-2:flags=bicubic,format=yuv444p") && !g.contains("color") && g.matches("graticule=green").count() == 2, "{g}");
        assert_eq!(png_size(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\xa0rest"), Some((256, 160)));
        assert_eq!(png_size(b"GIF89a"), None);
    }
}
