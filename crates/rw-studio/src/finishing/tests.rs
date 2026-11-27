use super::*;
use crate::{publish, tools};
use std::{fs, path::PathBuf};

#[test]
fn toolkit_exposes_real_paths_and_keeps_optional_programs_independent() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    for exe in ["rw", "ffmpeg", "rw-motion", "blender"] {
        fs::write(bin.join(format!("{exe}.exe")), b"fixture").unwrap();
    }
    let places = tools::Places {
        resources: Some(dir.path().into()),
        developer: false,
        ..Default::default()
    };
    let kit = toolkit(&places, dir.path());
    assert_eq!(kit.cwd, display(dir.path()));
    assert_eq!(kit.commands["find_music"][0], kit.tools["rw"]);
    assert_eq!(
        kit.commands["render_composition"].last(),
        Some(&kit.env["RW_FFMPEG_EXE"])
    );
    assert_eq!(kit.env["RW_BLENDER_EXE"], kit.commands["blender_render"][0]);
    assert!(kit.blender_download_url.is_none());
    assert_eq!(
        kit.commands.get("narrate_with_charlotte").is_some(),
        ["voice", "weights", "anchor"]
            .into_iter()
            .all(|key| kit.tools.contains_key(key))
    );
}

#[test]
fn export_copies_selected_bytes_and_publish_reviews_the_content_bound_mp4() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path().join("film");
    fs::create_dir_all(film.join("out/variants")).unwrap();
    let media = b"\0\0\0\x18ftypisom....";
    fs::write(film.join("out/variants/Last cut.mp4"), media).unwrap();
    fs::write(film.join("out/captions.srt"), "00:00:01 --> 00:00:02").unwrap();
    let target = dir.path().join("Caption copy.srt");
    export(&film, "out/captions.srt", &target, None, None).unwrap();
    assert_eq!(
        fs::read(target).unwrap(),
        fs::read(film.join("out/captions.srt")).unwrap()
    );
    assert!(
        export(
            &film,
            "out/../outside.mp4",
            &dir.path().join("leak.mp4"),
            None,
            None
        )
        .is_err()
    );
    assert!(
        export(
            &film,
            "work/previews/cut.mp4",
            &dir.path().join("leak.mp4"),
            None,
            None
        )
        .is_err()
    );
    let first = prepare_publish(&film, "out/variants/Last cut.mp4", None, None).unwrap();
    let again = prepare_publish(&film, "out/variants/Last cut.mp4", Some("source"), None).unwrap();
    assert_eq!(first.video, format!("publish-{}.mp4", first.sha256));
    assert_eq!(first.video, again.video);
    let request: publish::Request = serde_json::from_value(serde_json::json!({
        "platform":"vimeo","video":first.video,"title":"Selected output","caption":"A caption.","visibility":"public"
    })).unwrap();
    let receipt = publish::export(&film, &request).unwrap();
    assert_eq!(
        fs::read(Path::new(&receipt.folder).join("video.mp4")).unwrap(),
        media
    );
    let altered = b"\0\0\0\x18ftypisom new";
    fs::write(film.join("out/variants/Last cut.mp4"), altered).unwrap();
    let changed = prepare_publish(&film, "out/variants/Last cut.mp4", None, None).unwrap();
    assert_ne!(first.video, changed.video);
    assert_eq!(fs::read(film.join("out").join(first.video)).unwrap(), media);
    assert!(prepare_publish(&film, "out/captions.srt", Some("3:2"), None).is_err());
}

#[test]
#[ignore = "requires RW_TEST_FFMPEG with sibling ffprobe"]
fn ffmpeg_exports_every_canvas_and_prepares_an_alternative_container() {
    let ffmpeg = PathBuf::from(std::env::var_os("RW_TEST_FFMPEG").expect("RW_TEST_FFMPEG"));
    let probe = ffmpeg.with_file_name("ffprobe.exe");
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path().join("film");
    fs::create_dir_all(film.join("out")).unwrap();
    let input = film.join("out/Teaser.mov");
    let ok = Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=64x32:r=10",
            "-f",
            "lavfi",
            "-i",
            "sine=440",
            "-t",
            "0.3",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
        ])
        .arg(&input)
        .status()
        .unwrap();
    assert!(ok.success());
    let before = fs::read(&input).unwrap();
    for f in FORMATS {
        let path = dir
            .path()
            .join(suggested_name("out/Teaser.mov", Some(f.aspect_ratio)).unwrap());
        let out = export(
            &film,
            "out/Teaser.mov",
            &path,
            Some(f.aspect_ratio),
            Some(&ffmpeg),
        )
        .unwrap();
        assert!(out.bytes > 0);
        let probe = Command::new(&probe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name,width,height",
                "-of",
                "json",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let json: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        let streams = json["streams"].as_array().unwrap();
        assert!(streams.iter().any(|s| s["width"] == f.width
            && s["height"] == f.height
            && s["codec_name"] == "h264"));
        assert!(streams.iter().any(|s| s["codec_name"] == "aac"));
    }
    let ready = prepare_publish(&film, "out/Teaser.mov", None, Some(&ffmpeg)).unwrap();
    assert!(ready.video.ends_with(".mp4"));
    assert_eq!(fs::read(input).unwrap(), before);
    let still = film.join("out/art.png");
    let ok = Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=64x32",
            "-frames:v",
            "1",
        ])
        .arg(&still)
        .status()
        .unwrap();
    assert!(ok.success());
    let png = dir.path().join("Square.png");
    export(&film, "out/art.png", &png, Some("1:1"), Some(&ffmpeg)).unwrap();
    let image = fs::read(&png).unwrap();
    assert_eq!(&image[16..24], &[0, 0, 4, 56, 0, 0, 4, 56]);
    let video = prepare_publish(&film, "out/art.png", None, Some(&ffmpeg)).unwrap();
    assert!(video.bytes > 0);
}
