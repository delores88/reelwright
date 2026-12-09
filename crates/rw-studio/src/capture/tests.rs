use super::place::{Corner, pip_box, placed};
use super::*;
use crate::timeline::{Item, Timeline, TrackKind};

fn saved(source: Source, file: &str, seconds: f64, w: u32, h: u32, sound: &str) -> Saved {
    Saved { source, file: file.into(), seconds, width: w, height: h, fps: 30.0, audio: sound != "none", bytes: 1, sound: sound.into(), remade: false }
}

#[test]
fn a_take_is_made_at_its_own_usual_rate_else_30() {
    let r = |f: f64| {
        let r = take_rate(f);
        (r.num, r.den)
    };
    assert_eq!(r(30.0), (30, 1));
    assert_eq!(r(29.97), (30000, 1001));
    assert_eq!(r(30000.0 / 1001.0), (30000, 1001));
    assert_eq!(r(59.94), (60000, 1001));
    assert_eq!(r(25.0), (25, 1));
    assert_eq!(r(60.2), (60, 1), "a camera's rate a little off is its usual one");
    assert_eq!(r(15.0), (30, 1), "an unusual rate is made 30");
    assert_eq!(r(f64::NAN), (30, 1));
}

#[test]
fn a_take_is_an_even_size_h264_takes() {
    assert_eq!(even_size(1920, 1080), (1920, 1080));
    // A window's picture is often odd (WebView2 gave 2561 x 1601 for the whole screen here).
    assert_eq!(even_size(2561, 1601), (2560, 1600));
    assert_eq!(even_size(3, 9000), (16, 8192));
}

#[test]
fn the_recorders_container_is_read_as_mp4_or_matroska() {
    assert_eq!(input_format("video/mp4;codecs=avc1.640028,mp4a.40.2"), "mp4");
    assert_eq!(input_format("video/x-matroska;codecs=avc1,opus"), "matroska");
    assert_eq!(input_format("video/webm;codecs=vp9,opus"), "matroska");
}

/// The finished file: constant frame rate, H.264 4:2:0, AAC 48 kHz, both streams from 0, the
/// index at the front, the picture fitted into one size even if a window was resized.
#[test]
fn the_take_is_made_constant_rate_h264_and_aac_from_zero() {
    let a: Vec<String> = conform_args("mp4", Path::new("pipe:0"), take_rate(30.0), (1280, 720), Path::new("out.mp4")).into_iter().map(|s| s.to_string_lossy().into_owned()).collect();
    let after = |k: &str| a[a.iter().position(|x| x == k).unwrap_or_else(|| panic!("no {k} in {a:?}")) + 1].clone();
    assert_eq!(after("-f"), "mp4");
    assert_eq!(after("-i"), "pipe:0");
    assert!(after("-vf").starts_with("fps=30/1:start_time=0,scale=1280:720:force_original_aspect_ratio=decrease"), "{}", after("-vf"));
    assert!(after("-vf").contains("pad=1280:720") && after("-vf").ends_with("format=yuv420p"));
    assert_eq!(after("-fps_mode"), "cfr");
    assert_eq!(after("-r"), "30/1");
    assert_eq!(after("-c:v"), "libx264");
    assert_eq!(after("-pix_fmt"), "yuv420p");
    assert_eq!(after("-c:a"), "aac");
    assert_eq!(after("-ar"), "48000");
    assert_eq!(after("-af"), "aresample=async=1:first_pts=0");
    assert_eq!(after("-movflags"), "+faststart");
    assert_eq!(after("-map"), "0:v:0");
    assert!(a.contains(&"0:a:0?".to_owned()), "a take without sound is made too");
    assert_eq!(a.last().unwrap(), "out.mp4");
}

#[test]
fn take_names_never_reuse_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    assert_eq!(free_name(film, Source::Camera, "2026-12-09-140512"), "camera-2026-12-09-140512.mp4");
    std::fs::create_dir_all(film.join(TAKES_DIR)).unwrap();
    std::fs::write(film.join(TAKES_DIR).join("camera-2026-12-09-140512.mp4"), b"x").unwrap();
    assert_eq!(free_name(film, Source::Camera, "2026-12-09-140512"), "camera-2026-12-09-140512-2.mp4");
    assert_eq!(free_name(film, Source::Screen, "2026-12-09-140512"), "screen-2026-12-09-140512.mp4");
}

#[test]
fn a_take_that_names_a_bad_stamp_or_sound_never_starts() {
    let dir = tempfile::tempdir().unwrap();
    let takes = Takes::default();
    let begin = Begin { source: Source::Camera, mime: "video/mp4".into(), width: 640, height: 480, fps: 30.0, stamp: "..\\x".into(), sound: "mic".into() };
    assert!(takes.begin(dir.path(), Path::new("ffmpeg.exe"), begin.clone()).is_err());
    let odd = Begin { stamp: "2026-12-09-140512".into(), sound: "loud".into(), ..begin.clone() };
    assert!(takes.begin(dir.path(), Path::new("ffmpeg.exe"), odd).is_err());
    assert!(!dir.path().join(PARTS_DIR).exists(), "a refused take left files");
}

/// Without a working ffmpeg the part file is still written; a take with nothing in it says so
/// and leaves nothing behind; Cancel leaves nothing behind.
#[test]
fn cancel_and_an_empty_take_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let takes = Takes::default();
    let begin = Begin { source: Source::Camera, mime: "video/mp4".into(), width: 640, height: 480, fps: 30.0, stamp: "2026-12-09-140512".into(), sound: "mic".into() };
    let missing = film.join("no-ffmpeg.exe");
    let id = takes.begin(film, &missing, begin.clone()).unwrap();
    assert_eq!(takes.running(), 1);
    takes.piece(&id, b"some bytes").unwrap();
    takes.cancel(&id).unwrap();
    assert_eq!(takes.running(), 0);
    assert!(!film.join(PARTS_DIR).exists(), "Cancel left the take's files");
    let id = takes.begin(film, &missing, begin).unwrap();
    let e = takes.end(&id).unwrap_err();
    assert_eq!(e.title, "Nothing was recorded");
    assert!(!film.join(PARTS_DIR).exists());
    assert!(takes.piece(&id, b"late").is_err(), "a piece after the end was taken");
}

#[test]
fn a_camera_over_the_screen_is_a_quarter_wide_in_its_corner_in_its_own_shape() {
    assert_eq!(pip_box(1920, 1080, (1280, 720), Corner::Br), (1397.0, 767.0, 480.0, 270.0));
    assert_eq!(pip_box(1920, 1080, (1280, 720), Corner::Tl), (43.0, 43.0, 480.0, 270.0));
    assert_eq!(pip_box(1920, 1080, (640, 480), Corner::Tr), (1397.0, 43.0, 480.0, 360.0));
    assert_eq!(pip_box(2560, 1600, (1920, 1080), Corner::Bl), (64.0, 1176.0, 640.0, 360.0));
}

fn clips_on(t: &Timeline, track: &str) -> Vec<crate::timeline::Clip> {
    t.tracks.iter().find(|tr| tr.id == track).unwrap().items.iter().filter_map(|i| if let Item::Clip(c) = i { Some(c.clone()) } else { None }).collect()
}

/// A camera take goes at the playhead on a new pair of tracks, its picture above the edit's
/// video and its sound below the edit's sound, linked; nothing already there moves.
#[test]
fn a_camera_take_goes_at_the_playhead_on_a_new_pair_of_tracks() {
    let mut t = Timeline::default();
    let existing: crate::timeline::Clip = serde_json::from_value(serde_json::json!({ "id": "c1", "source": "assets/a.mp4", "in": 0, "out": 10, "at": 0, "link": "c1a" })).unwrap();
    t.tracks[0].items.push(Item::Clip(existing.clone()));
    t.tracks[1].items.push(Item::Clip(crate::timeline::Clip { id: "c1a".into(), link: Some("c1".into()), ..existing }));
    let before = t.clone();
    let take = saved(Source::Camera, "assets/recordings/camera-1.mp4", 12.345, 1280, 720, "mic");
    let (t, clips, tracks) = placed(t, 4.01, &[take], Corner::Br);
    assert_eq!(clips, ["cam1", "cam1a"]);
    assert_eq!(tracks, ["V2", "A2"]);
    let kinds: Vec<(&str, TrackKind, &str)> = t.tracks.iter().map(|tr| (tr.id.as_str(), tr.kind, tr.name.as_str())).collect();
    assert_eq!(kinds, [("V1", TrackKind::Video, "V1"), ("V2", TrackKind::Video, "Camera"), ("A1", TrackKind::Audio, "A1"), ("A2", TrackKind::Audio, "Camera voice")]);
    let v = &clips_on(&t, "V2")[0];
    let a = &clips_on(&t, "A2")[0];
    // At the playhead on a frame (4.01 s is frame 120 at 30 fps), whole frames of the file long.
    assert_eq!((v.at, v.src_in, v.out), (4.0, 0.0, 370.0 / 30.0));
    assert_eq!((v.source.as_str(), v.link.as_deref(), a.link.as_deref()), ("assets/recordings/camera-1.mp4", Some("cam1a"), Some("cam1")));
    assert_eq!((a.at, a.out), (v.at, v.out));
    assert!(v.extra.is_empty(), "a camera alone fills the frame: {:?}", v.extra);
    // The edit's own clips are as they were.
    assert_eq!(clips_on(&t, "V1"), clips_on(&before, "V1"));
    assert_eq!((t.width, t.height, t.fps), (before.width, before.height, before.fps));
    crate::timeline::validate(&t).unwrap();
}

/// A take's sound goes down with its picture even when the id it would have is in use (an
/// earlier take's sound whose picture was deleted): the take gets the next free pair.
#[test]
fn a_takes_sound_is_placed_when_its_id_is_in_use() {
    let mut t = Timeline::default();
    let old: crate::timeline::Clip = serde_json::from_value(serde_json::json!({ "id": "cam1a", "source": "assets/recordings/camera-0.mp4", "in": 0, "out": 5, "at": 0 })).unwrap();
    t.tracks[1].items.push(Item::Clip(old));
    let take = saved(Source::Camera, "assets/recordings/camera-1.mp4", 6.0, 1280, 720, "mic");
    let (t, clips, tracks) = placed(t, 10.0, &[take], Corner::Br);
    assert_eq!(clips, ["cam2", "cam2a"]);
    assert_eq!(tracks, ["V2", "A2"]);
    crate::timeline::validate(&t).unwrap();
}

/// Screen and camera together: the screen on its own pair, the camera's pair above it, the camera
/// in a box in the corner, both at the same time; an empty edit takes the screen's size and uses
/// its empty V1 and A1.
#[test]
fn screen_and_camera_start_together_with_the_camera_boxed_over_the_screen() {
    let screen = saved(Source::Screen, "assets/recordings/screen-1.mp4", 20.0, 2560, 1600, "system");
    let cam = saved(Source::Camera, "assets/recordings/camera-1.mp4", 20.0, 1280, 720, "mic");
    let (t, clips, tracks) = placed(Timeline::default(), 0.0, &[cam, screen], Corner::Br);
    assert_eq!((t.width, t.height), (2560, 1600));
    assert_eq!(clips, ["scr1", "scr1a", "cam1", "cam1a"]);
    assert_eq!(tracks, ["V1", "A1", "V2", "A2"]);
    let names: Vec<&str> = t.tracks.iter().map(|tr| tr.name.as_str()).collect();
    assert_eq!(names, ["V1", "Camera", "Screen sound", "Camera voice"]);
    let (s, c) = (&clips_on(&t, "V1")[0], &clips_on(&t, "V2")[0]);
    assert_eq!(s.at, c.at);
    assert!(s.extra.is_empty());
    let b = |k: &str| c.extra[k].as_f64().unwrap();
    assert_eq!((b("x"), b("y"), b("w"), b("h")), (1856.0, 1176.0, 640.0, 360.0));
    crate::timeline::validate(&t).unwrap();
    // A screen take with the microphone in it is a voice; a take with no sound has no audio clip.
    let screen = saved(Source::Screen, "assets/recordings/screen-2.mp4", 5.0, 1920, 1080, "both");
    let (t, _, _) = placed(Timeline::default(), 0.0, &[screen], Corner::Br);
    assert_eq!(t.tracks.iter().find(|tr| tr.kind == TrackKind::Audio).unwrap().name, "Screen voice");
    let silent = saved(Source::Screen, "assets/recordings/screen-3.mp4", 5.0, 1920, 1080, "none");
    let (t, clips, _) = placed(t, 10.0, std::slice::from_ref(&silent), Corner::Br);
    assert_eq!(clips, ["scr2"]);
    // Its silent track (the start's anchor) is no sound either.
    let anchored = Saved { audio: true, ..silent };
    let (t, clips, _) = placed(t, 20.0, &[anchored], Corner::Br);
    assert_eq!(clips, ["scr3"]);
    crate::timeline::validate(&t).unwrap();
}

/// A card looks at its take again: only inside assets/recordings, and a removed file says so.
#[test]
fn a_take_is_looked_at_again_only_in_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    std::fs::create_dir_all(film.join(TAKES_DIR)).unwrap();
    std::fs::write(film.join("assets/recordings/camera-1.mp4"), b"12345").unwrap();
    let ff = film.join("no-ffmpeg.exe");
    let l = look(film, &ff, "assets/recordings/camera-1.mp4").unwrap();
    assert_eq!((l.exists, l.bytes), (true, 5));
    assert!(!look(film, &ff, "assets/recordings/camera-2.mp4").unwrap().exists);
    for bad in ["assets/recordings/../timeline.json", "edit/timeline.json", "assets/recordings/", "assets/recordings/a/b.mp4", "assets/recordings/.takes"] {
        assert!(look(film, &ff, bad).is_none(), "{bad}");
    }
}

/// `place` saves through the edit's own save: a film with no edit gets one, and an edit that was
/// there is kept for Undo.
#[test]
fn placing_saves_the_edit_and_keeps_the_one_before_for_undo() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let take = saved(Source::Camera, "assets/recordings/camera-1.mp4", 3.0, 1280, 720, "mic");
    let first = place(film, 0.0, std::slice::from_ref(&take), Corner::Br).unwrap();
    assert_eq!(first.clips, ["cam1", "cam1a"]);
    assert!(crate::timeline::file(film).is_file());
    let second = place(film, 3.0, &[take], Corner::Br).unwrap();
    assert_eq!(second.clips, ["cam2", "cam2a"]);
    assert!(second.opened.can_undo);
    let back = crate::timeline::undo(film).unwrap().timeline.unwrap();
    assert_eq!(back.tracks.iter().flat_map(|t| &t.items).count(), 2, "Undo took back the second take only");
}

/// A real take through ffmpeg (RW_FFMPEG=<ffmpeg.exe>): a fragmented MP4 like the webview's
/// MediaRecorder writes (H.264 at an uneven rate, AAC), fed in pieces; the finished file is a
/// constant 30 fps, H.264 and AAC, as long as the take, in assets/recordings.
/// RW_FFMPEG=<ffmpeg.exe> cargo test -p rw-studio --lib capture::tests::real -- --ignored --nocapture
#[test]
#[ignore = "needs RW_FFMPEG"]
fn real_a_recorders_pieces_become_a_constant_rate_mp4() {
    let ffmpeg = PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"));
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    // 6 s at a rate that wanders (25 to 35 fps), with sound, as fragmented MP4.
    let src = film.join("recorded.mp4");
    let ok = crate::finish::command(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=6", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=6"])
        .args(["-vf", "setpts='PTS+0.004*sin(N)/TB'", "-fps_mode", "passthrough", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-movflags", "frag_keyframe+empty_moov+default_base_moof", "-g", "15"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(ok.success());
    let bytes = std::fs::read(&src).unwrap();
    let takes = Takes::default();
    let begin = Begin { source: Source::Camera, mime: "video/mp4;codecs=avc1,mp4a.40.2".into(), width: 640, height: 360, fps: 30.0, stamp: "2026-12-09-140512".into(), sound: "mic".into() };
    let id = takes.begin(film, &ffmpeg, begin).unwrap();
    for piece in bytes.chunks(37_000) {
        takes.piece(&id, piece).unwrap();
    }
    let saved = takes.end(&id).unwrap();
    println!("{saved:?}");
    assert_eq!(saved.file, "assets/recordings/camera-2026-12-09-140512.mp4");
    assert!(!saved.remade, "the live ffmpeg didn't finish the take");
    assert!((saved.seconds - 6.0).abs() < 0.1, "{}", saved.seconds);
    assert_eq!((saved.width, saved.height, saved.fps, saved.audio), (640, 360, 30.0, true));
    assert!(!film.join(PARTS_DIR).exists(), "the part file was left");
    // Every frame on the 30 fps grid: frame n at n/30 s.
    let out = crate::finish::command(&ffmpeg).args(["-hide_banner", "-i"]).arg(film.join(&saved.file)).args(["-map", "0:v:0", "-vf", "showinfo", "-f", "null", "-"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let times: Vec<f64> = text.split("pts_time:").skip(1).filter_map(|s| s.split_whitespace().next()?.parse().ok()).collect();
    assert!(times.len() >= 179, "{} frames", times.len());
    for (n, t) in times.iter().enumerate() {
        assert!((t - n as f64 / 30.0).abs() < 0.0005, "frame {n} at {t}");
    }
    assert!(text.contains("Video: h264 (High)") && text.contains("Audio: aac") && text.contains("48000 Hz"), "{text}");
    // The part file made at Stop gives the same when the live ffmpeg is gone.
    let id = takes.begin(film, &ffmpeg, Begin { source: Source::Screen, mime: "video/mp4".into(), width: 641, height: 361, fps: 30.0, stamp: "2026-12-09-140600".into(), sound: "none".into() }).unwrap();
    takes.takes.lock().unwrap()[&id].lock().unwrap().live.take().unwrap().stop();
    for piece in bytes.chunks(50_000) {
        takes.piece(&id, piece).unwrap();
    }
    let again = takes.end(&id).unwrap();
    assert!(again.remade);
    assert_eq!((again.width, again.height), (640, 360), "an odd window is made even");
    assert!((again.seconds - 6.0).abs() < 0.1);
}

/* ------------------------------------------------------------ the clip box in the render */

fn boxed_edit(boxed: bool) -> Timeline {
    let clip = |id: &str, source: &str| -> crate::timeline::Clip { serde_json::from_value(serde_json::json!({ "id": id, "source": source, "in": 0, "out": 1, "at": 0 })).unwrap() };
    let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
    t.tracks[0].items.push(Item::Clip(clip("screen", "assets/red.mp4")));
    let mut cam = clip("cam", "assets/blue.mp4");
    if boxed {
        for (k, v) in [("x", 200.0), ("y", 100.0), ("w", 80.0), ("h", 45.0)] {
            cam.extra.insert(k.into(), serde_json::json!(v));
        }
    }
    let mut v2 = crate::timeline::Track::new("V2", TrackKind::Video);
    v2.items.push(Item::Clip(cam));
    t.tracks.insert(1, v2);
    crate::timeline::validate(&t).unwrap();
    t
}

/// The camera's box (x, y, w, h in the edit's pixels, as a picture's) is where the render puts
/// its picture: scaled into the box in its own shape and padded there, at a preview's scale too.
/// Without a box a clip fills the frame as before.
#[test]
fn render_puts_a_boxed_clip_in_its_box() {
    use crate::timeline::render::{self, Fonts, Quality};
    let dir = tempfile::tempdir().unwrap();
    let media: HashMap<String, Media> = ["assets/red.mp4", "assets/blue.mp4"]
        .iter()
        .map(|s| (s.to_string(), Media { seconds: 1.0, width: 320, height: 180, fps: Some(30.0), video: true, pix_fmt: Some("yuv420p".into()), ..Media::default() }))
        .collect();
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let graph = |t: &Timeline, q| render::video(dir.path(), t, q, crate::finish::Format::H264, &media, &fonts, dir.path(), (0, i64::MAX)).unwrap().filter;
    let f = graph(&boxed_edit(true), Quality::Final);
    assert!(f.contains("scale=80:45:force_original_aspect_ratio=decrease"), "{f}");
    assert!(f.contains("pad=320:180:200+(80-iw)/2:100+(45-ih)/2:color=black@0"), "{f}");
    // The screen under it still fills the frame.
    assert!(f.contains("scale=320:180:force_original_aspect_ratio=decrease") && f.contains("pad=320:180:(ow-iw)/2:(oh-ih)/2:color=black@0"), "{f}");
    let plain = graph(&boxed_edit(false), Quality::Final);
    assert!(!plain.contains("scale=80:45") && plain.matches("pad=320:180:(ow-iw)/2:(oh-ih)/2").count() == 2, "{plain}");
    // A box past the frame's edge is kept inside it.
    let mut off = boxed_edit(true);
    if let Item::Clip(c) = &mut off.tracks[1].items[0] {
        c.extra.insert("x".into(), serde_json::json!(300.0));
        c.extra.insert("y".into(), serde_json::json!(-20.0));
    }
    let f = graph(&off, Quality::Final);
    assert!(f.contains("pad=320:180:240+(80-iw)/2:0+(45-ih)/2"), "{f}");
}

/// A real render (RW_FFMPEG): a blue camera boxed at (200, 100, 80 x 45) over a red screen; the
/// box's middle is blue, the rest of the frame red.
#[test]
#[ignore = "needs RW_FFMPEG"]
fn real_render_shows_the_boxed_clip_in_its_box() {
    use crate::timeline::render::{self, Quality};
    let ffmpeg = PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"));
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    std::fs::create_dir_all(film.join("assets")).unwrap();
    for (name, color) in [("red", "red"), ("blue", "blue")] {
        let ok = crate::finish::command(&ffmpeg).args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("color=c={color}:s=320x180:r=30:d=1"), "-c:v", "libx264", "-pix_fmt", "yuv420p"]).arg(film.join(format!("assets/{name}.mp4"))).status().unwrap();
        assert!(ok.success());
    }
    let rel = render::render(&ffmpeg, film, &boxed_edit(true), Quality::Final, crate::finish::Format::H264, |_| {}).unwrap();
    let color = |x: u32, y: u32, w: u32, h: u32| -> [u8; 3] {
        let vf = format!("select=eq(n\\,10),crop={w}:{h}:{x}:{y},scale=1:1:flags=area,format=rgb24");
        let out = crate::finish::command(&ffmpeg).args(["-v", "error", "-i"]).arg(film.join(&rel)).args(["-vf", &vf, "-frames:v", "1", "-f", "rawvideo", "pipe:1"]).output().unwrap();
        [out.stdout[0], out.stdout[1], out.stdout[2]]
    };
    let blue = |c: [u8; 3]| c[2] > 180 && c[0] < 60;
    let red = |c: [u8; 3]| c[0] > 180 && c[2] < 60;
    assert!(blue(color(210, 108, 60, 30)), "inside the box: {:?}", color(210, 108, 60, 30));
    assert!(red(color(20, 20, 100, 60)), "top left: {:?}", color(20, 20, 100, 60));
    assert!(red(color(204, 60, 70, 30)), "just above the box: {:?}", color(204, 60, 70, 30));
    assert!(red(color(150, 110, 40, 40)), "just left of the box: {:?}", color(150, 110, 40, 40));
}
