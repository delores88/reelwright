//! Encoding on the graphics card (0.8.0). NVIDIA cards encode H.264 and HEVC (NVENC) many times
//! faster than the processor. Reelwright tries a tenth of a second once per ffmpeg and encoder
//! to see that this ffmpeg, this card and its driver can, and uses it only then; anything the
//! card can't encode (4:2:2, 10-bit H.264, the ProRes and DNxHR masters) stays on the processor,
//! and a save that fails on the card is made again on the processor without a word.
use crate::finish::Format;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{LazyLock, Mutex},
};

/// Whether `encoder` (h264_nvenc, hevc_nvenc) works with this ffmpeg on this PC.
pub fn works(ffmpeg: &Path, encoder: &str) -> bool {
    static KNOWN: LazyLock<Mutex<HashMap<(PathBuf, String), bool>>> = LazyLock::new(Mutex::default);
    let key = (ffmpeg.to_path_buf(), encoder.to_owned());
    if let Some(v) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return *v;
    }
    let ok = crate::finish::command(ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:r=30:d=0.2", "-c:v", encoder, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(key, ok);
    ok
}

/// The encoder a format would use on the card, when it has one.
pub fn encoder(format: Format) -> Option<&'static str> {
    match format {
        Format::H264 => Some("h264_nvenc"),
        Format::Hevc10 => Some("hevc_nvenc"),
        _ => None,
    }
}

/// The card's encoding arguments for `format` from a source in `pix`, or None where the card
/// can't keep what the processor would (4:2:2, 10-bit H.264, masters).
pub fn args(format: Format, pix: Option<&str>) -> Option<Vec<String>> {
    let pix = pix.unwrap_or("yuv420p");
    let four44 = pix.starts_with("yuv444") || pix.starts_with("yuva444") || pix.starts_with("gbr") || pix.starts_with("rgb");
    let four22 = pix.starts_with("yuv422") || pix.starts_with("yuva422");
    let (codec, out): (&str, &str) = match format {
        // The processor keeps 10-bit and 4:2:2 H.264 (finish::Format::video_args); the card
        // can't, so those stay there. Everything else is 4:2:0, or 4:4:4 kept as it is.
        Format::H264 if ["yuv422p", "yuv420p10le", "yuv422p10le", "yuv444p10le"].contains(&pix) => return None,
        Format::H264 => ("h264_nvenc", if pix == "yuv444p" { "yuv444p" } else { "yuv420p" }),
        Format::Hevc10 if four22 => return None,
        Format::Hevc10 => ("hevc_nvenc", if four44 { "yuv444p16le" } else { "p010le" }),
        _ => return None,
    };
    let mut a: Vec<String> = ["-c:v", codec, "-preset", "p5", "-tune", "hq", "-rc", "vbr", "-cq", if codec == "h264_nvenc" { "17" } else { "19" }, "-b:v", "0", "-spatial-aq", "1"].map(String::from).to_vec();
    if codec == "hevc_nvenc" {
        a.extend(["-tag:v", "hvc1"].map(String::from));
    }
    a.extend(["-pix_fmt".into(), out.into()]);
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_takes_only_what_it_can_keep() {
        let h = args(Format::H264, Some("yuv420p")).unwrap().join(" ");
        assert_eq!(h, "-c:v h264_nvenc -preset p5 -tune hq -rc vbr -cq 17 -b:v 0 -spatial-aq 1 -pix_fmt yuv420p");
        assert!(args(Format::H264, Some("yuvj420p")).unwrap().join(" ").ends_with("-pix_fmt yuv420p"));
        assert!(args(Format::H264, Some("yuv444p")).unwrap().join(" ").ends_with("-pix_fmt yuv444p"));
        assert_eq!(args(Format::H264, Some("yuv422p10le")), None);
        assert_eq!(args(Format::H264, Some("yuv420p10le")), None);
        let v = args(Format::Hevc10, Some("yuv420p")).unwrap().join(" ");
        assert!(v.starts_with("-c:v hevc_nvenc") && v.contains("-tag:v hvc1") && v.ends_with("-pix_fmt p010le"), "{v}");
        assert!(args(Format::Hevc10, Some("yuv444p10le")).unwrap().join(" ").ends_with("-pix_fmt yuv444p16le"));
        assert_eq!(args(Format::Hevc10, Some("yuv422p10le")), None);
        for m in [Format::ProresHq, Format::Prores4444, Format::DnxhrHqx] {
            assert_eq!(args(m, Some("yuv420p")), None);
            assert_eq!(encoder(m), None);
        }
    }
}
