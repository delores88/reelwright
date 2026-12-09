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

/// 6 s at a rate that wanders (25 to 35 fps), with sound, as fragmented MP4: what the webview's
/// MediaRecorder writes.
fn recorded(ffmpeg: &Path, dir: &Path) -> Vec<u8> {
    let src = dir.join("recorded.mp4");
    let ok = crate::finish::command(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=6", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=6"])
        .args(["-vf", "setpts='PTS+0.004*sin(N)/TB'", "-fps_mode", "passthrough", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-movflags", "frag_keyframe+empty_moov+default_base_moof", "-g", "15"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(ok.success());
    let bytes = std::fs::read(&src).unwrap();
    std::fs::remove_file(&src).unwrap();
    bytes
}

/// Every frame of a made take on the 30 fps grid (frame n at n/30 s), at least `frames` of them,
/// H.264 High and AAC at 48 kHz: ffmpeg's words about it.
fn on_the_grid(ffmpeg: &Path, file: &Path, frames: usize) -> String {
    let out = crate::finish::command(ffmpeg).args(["-hide_banner", "-i"]).arg(file).args(["-map", "0:v:0", "-vf", "showinfo", "-f", "null", "-"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let times: Vec<f64> = text.split("pts_time:").skip(1).filter_map(|s| s.split_whitespace().next()?.parse().ok()).collect();
    assert!(times.len() >= frames, "{} frames", times.len());
    for (n, t) in times.iter().enumerate() {
        assert!((t - n as f64 / 30.0).abs() < 0.0005, "frame {n} at {t}");
    }
    assert!(text.contains("Video: h264 (High)") && text.contains("Audio: aac") && text.contains("48000 Hz"), "{text}");
    text
}

/// When the edit before a take can't be kept as a version once the take's edit has replaced it
/// (here another program clears away the earlier edit written beside the versions, as the
/// timeline's own test does), placing the take still saves it and says so in the Edit dock's
/// words, and Undo still goes back to that edit (before this, place() dropped the words).
#[test]
fn placing_says_when_the_edit_before_the_take_couldnt_be_kept() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let take = saved(Source::Camera, "assets/recordings/camera-1.mp4", 3.0, 1280, 720, "mic");
    place(film, 0.0, std::slice::from_ref(&take), Corner::Br).unwrap();
    let versions_at = film.join(crate::timeline::VERSIONS);
    crate::timeline::tests::WHILE_WRITING.lock().unwrap().insert(
        film.to_path_buf(),
        Box::new(move || {
            for e in std::fs::read_dir(&versions_at).unwrap().flatten() {
                if !e.file_name().to_string_lossy().starts_with("timeline-") {
                    std::fs::remove_file(e.path()).unwrap();
                }
            }
        }),
    );
    let second = place(film, 3.0, &[take], Corner::Br).expect("placing failed, though it wrote the edit");
    let words = second.opened.not_kept.expect("placing didn't say the edit before the take wasn't kept");
    assert!(words.starts_with("Your edit from before this change couldn't be kept in edit\\.versions: ") && words.ends_with(" Undo still goes back to it until you close Reelwright."), "{words:?}");
    assert!(second.opened.can_undo);
    let back = crate::timeline::undo(film).unwrap().timeline.unwrap();
    assert_eq!(back.tracks.iter().flat_map(|t| &t.items).count(), 2, "Undo didn't go back to the edit before the second take");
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
    let bytes = recorded(&ffmpeg, film);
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
    on_the_grid(&ffmpeg, &film.join(&saved.file), 179);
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

/* ------------------------------------------------------------ a take cut off by a crash */

fn camera_take(stamp: &str) -> Begin {
    Begin { source: Source::Camera, mime: "video/mp4;codecs=avc1,mp4a.40.2".into(), width: 640, height: 360, fps: 30.0, stamp: stamp.into(), sound: "mic".into() }
}

/// The app closes while a take records (here its takes are dropped, as a killed app's are): the
/// next run's take started in the same second gets a name of its own, so the cut-off take's part
/// file is never emptied to make room.
#[test]
fn a_new_take_never_writes_over_a_cut_off_takes_part_file() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let missing = film.join("no-ffmpeg.exe");
    let first = Takes::default();
    let id = first.begin(film, &missing, camera_take("2026-12-09-140512")).unwrap();
    first.piece(&id, b"the first take's pieces").unwrap();
    drop(first);
    let part = film.join(PARTS_DIR).join(format!("{id}.part"));
    let next = Takes::default();
    let again = next.begin(film, &missing, camera_take("2026-12-09-140512")).unwrap();
    next.piece(&again, b"the next take").unwrap();
    assert_eq!(std::fs::read(&part).unwrap(), b"the first take's pieces", "the cut-off take was written over by {again}");
    next.cancel(&again).unwrap();
    assert!(part.is_file(), "Cancel of the next take removed the cut-off one");
}

/// What the next open of the film finds: the cut-off take, with its settings beside it; not a take
/// recording now (in this app, or with its part file open in another), not an empty one, and not
/// one whose file couldn't be made into a video before.
#[test]
fn a_cut_off_take_is_found_and_a_take_recording_now_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let missing = film.join("no-ffmpeg.exe");
    let crashed = Takes::default();
    let id = crashed.begin(film, &missing, camera_take("2026-12-09-140512")).unwrap();
    crashed.piece(&id, b"12345").unwrap();
    // Still recording: in this app, and (its part file open) to another copy of the app.
    assert!(crashed.cut_off(film).is_empty());
    assert!(Takes::default().cut_off(film).is_empty(), "a take another copy of the app is recording was offered");
    drop(crashed);
    let next = Takes::default();
    assert_eq!(next.cut_off(film), [CutOff { id: id.clone(), source: Source::Camera, stamp: "2026-12-09-140512".into(), bytes: 5 }]);
    let saved: Begin = serde_json::from_slice(&std::fs::read(film.join(PARTS_DIR).join(format!("{id}.json"))).unwrap()).unwrap();
    assert_eq!(saved, camera_take("2026-12-09-140512"), "its settings beside it");
    // A take starting now (nothing in it yet) isn't one.
    let now = next.begin(film, &missing, Begin { source: Source::Screen, ..camera_take("2026-12-09-141000") }).unwrap();
    assert_eq!(next.cut_off(film).len(), 1);
    next.cancel(&now).unwrap();
    // Names Reelwright doesn't write are left alone, and refused.
    std::fs::write(film.join(PARTS_DIR).join("notes.part"), b"x").unwrap();
    assert_eq!(next.cut_off(film).len(), 1);
    for bad in ["notes", "take-..-camera-1", "take-2026-12-09-140512-camera-1\\..\\x", "take-2026-12-09-140512-mic-1"] {
        assert!(next.recover(film, &missing, bad).is_err(), "{bad}");
    }
    // Once its file couldn't be made into a video (the user was told where it is), it isn't offered again.
    std::fs::write(film.join(PARTS_DIR).join(format!("{id}.kept")), b"").unwrap();
    assert!(next.cut_off(film).is_empty());
}

/// The app being killed mid-take (RW_FFMPEG): the app is this test binary in a child process
/// that starts a camera take with the real ffmpeg and records 4 s of it, and is killed. Its live
/// ffmpeg, a process of its own, carries on to the end of what it was sent. The next open of the
/// film finds the take, and Recover makes it into the MP4 Stop would have made: in
/// assets/recordings, every frame on the 30 fps grid, with its sound; nothing left in
/// recordings/.takes.
#[test]
#[ignore = "needs RW_FFMPEG"]
fn real_a_take_cut_off_by_a_killed_app_is_recovered() {
    let ffmpeg = PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"));
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let bytes = recorded(&ffmpeg, film);
    std::fs::write(film.join("recorded.bin"), &bytes).unwrap();
    let mut app = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "capture::tests::a_recording_app", "--ignored", "--nocapture", "--test-threads=1"])
        .env("RW_RECORDING_APP", film)
        .env("RW_FFMPEG", &ffmpeg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let ready = film.join("recording");
    let until = Instant::now() + Duration::from_secs(60);
    while !ready.is_file() {
        assert!(Instant::now() < until && app.try_wait().unwrap().is_none(), "the app didn't start its take");
        std::thread::sleep(Duration::from_millis(50));
    }
    app.kill().unwrap();
    app.wait().unwrap();
    // The live ffmpeg gets the end of its input and finishes on its own; the film opens again later.
    let live = std::fs::read_to_string(&ready).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {live}"), "/NH", "/FO", "CSV"]).output().unwrap();
        if !String::from_utf8_lossy(&out.stdout).contains(&format!("\"{live}\"")) {
            break;
        }
        assert!(Instant::now() < until, "the live ffmpeg {live} never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(std::fs::read_dir(film.join(TAKES_DIR)).map_or(true, |mut d| d.next().is_none()), "a take was saved without Stop");
    // A copy without its settings beside it, as a take an earlier build cut off: ffmpeg's look at it says what it was.
    let parts = film.join(PARTS_DIR);
    let id = std::fs::read_dir(&parts).unwrap().flatten().find_map(|e| e.file_name().to_string_lossy().strip_suffix(".part").map(str::to_owned)).unwrap();
    std::fs::copy(parts.join(format!("{id}.part")), parts.join("take-2026-12-09-150100-camera-1.part")).unwrap();
    let takes = Takes::default();
    let cut = takes.cut_off(film);
    assert_eq!(cut.iter().map(|c| (c.id.as_str(), c.source, c.stamp.as_str())).collect::<Vec<_>>(), [(id.as_str(), Source::Camera, "2026-12-09-150000"), ("take-2026-12-09-150100-camera-1", Source::Camera, "2026-12-09-150100")]);
    for (c, name) in cut.iter().zip(["camera-2026-12-09-150000.mp4", "camera-2026-12-09-150100.mp4"]) {
        let saved = takes.recover(film, &ffmpeg, &c.id).unwrap();
        println!("{saved:?}");
        assert_eq!(saved.file, format!("assets/recordings/{name}"));
        assert!(saved.remade && saved.audio && saved.sound == "mic");
        assert_eq!((saved.width, saved.height, saved.fps), (640, 360, 30.0));
        // 4 of the 6 s were recorded before the kill; the last piece was cut off part way.
        assert!(saved.seconds > 3.0 && saved.seconds < 5.0, "{} s", saved.seconds);
        on_the_grid(&ffmpeg, &film.join(&saved.file), 90);
    }
    assert!(!parts.exists(), "files were left in recordings/.takes");
    assert!(takes.cut_off(film).is_empty());
}

/// The app for the test above (RW_RECORDING_APP names its film): a camera take with the real
/// ffmpeg, about 4 s of a recorder's pieces sent, the live ffmpeg's process id written to
/// `recording`, then it waits to be killed.
#[test]
#[ignore = "run by real_a_take_cut_off_by_a_killed_app_is_recovered"]
fn a_recording_app() {
    let Ok(film) = std::env::var("RW_RECORDING_APP") else { return };
    let film = PathBuf::from(film);
    let ffmpeg = PathBuf::from(std::env::var("RW_FFMPEG").unwrap());
    let bytes = std::fs::read(film.join("recorded.bin")).unwrap();
    let takes = Takes::default();
    let id = takes.begin(&film, &ffmpeg, camera_take("2026-12-09-150000")).unwrap();
    for piece in bytes[..bytes.len() * 2 / 3].chunks(37_000) {
        takes.piece(&id, piece).unwrap();
    }
    let live = takes.takes.lock().unwrap()[&id].lock().unwrap().live.as_ref().map(|l| l.child.id()).unwrap();
    std::fs::write(film.join("recording.tmp"), live.to_string()).unwrap();
    std::fs::rename(film.join("recording.tmp"), film.join("recording")).unwrap();
    std::thread::sleep(Duration::from_secs(120));
}

/// A part file ffmpeg can't read (RW_FFMPEG): Stop says where the recording is kept, and the next
/// open doesn't offer it back as cut off; a cut-off one Recover can't make into a video says where
/// it is, and isn't offered again.
#[test]
#[ignore = "needs RW_FFMPEG"]
fn real_a_recording_ffmpeg_cant_read_is_kept_and_said_where() {
    let ffmpeg = PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"));
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let takes = Takes::default();
    let id = takes.begin(film, &ffmpeg, camera_take("2026-12-09-160000")).unwrap();
    takes.piece(&id, &[7u8; 4096]).unwrap();
    let e = takes.end(&id).unwrap_err();
    assert_eq!(e.title, "The take could not be made into a video");
    assert!(e.detail.contains(&format!("kept as recordings\\.takes\\{id}.part in the film folder")), "{}", e.detail);
    assert!(film.join(PARTS_DIR).join(format!("{id}.part")).is_file());
    assert!(Takes::default().cut_off(film).is_empty(), "a take Stop already spoke about was offered as cut off");
    // Cut off, and not a video either.
    let crashed = Takes::default();
    let id = crashed.begin(film, &ffmpeg, camera_take("2026-12-09-160500")).unwrap();
    crashed.piece(&id, &[7u8; 4096]).unwrap();
    drop(crashed);
    let next = Takes::default();
    assert_eq!(next.cut_off(film).len(), 1);
    let e = next.recover(film, &ffmpeg, &id).unwrap_err();
    assert_eq!(e.title, "The cut-off recording could not be made into a video");
    assert!(e.detail.contains(&format!("kept as recordings\\.takes\\{id}.part in the film folder")) && e.fix.contains("won't ask about it again"), "{e:?}");
    assert!(film.join(PARTS_DIR).join(format!("{id}.part")).is_file(), "the recording was removed");
    assert!(next.cut_off(film).is_empty());
    assert!(std::fs::read_dir(film.join(PARTS_DIR)).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".mp4")), "a made file was left");
}

/* ------------------------------------------------------------ Stop's wait */

/// A live ffmpeg that stops reading its input (and never ends) holds Stop no longer than its
/// limit: the pieces it hadn't read are not waited for past it, it is stopped, and Stop goes on
/// to make the file from the part file. Here it is this test binary in a child process that
/// never reads, with 8 MiB sent to it.
#[test]
fn stops_wait_for_a_live_ffmpeg_that_stopped_reading_is_bounded() {
    for (limit, stall) in [(Duration::from_secs(2), Duration::from_secs(600)), (Duration::from_secs(600), Duration::from_secs(2))] {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "capture::tests::a_program_that_never_reads", "--ignored", "--nocapture", "--test-threads=1"])
            .env("RW_NEVER_READS", "60")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let live = feed(child).unwrap();
        let sent = live.feed.as_ref().unwrap().clone();
        for _ in 0..8 {
            live.backlog.fetch_add(1 << 20, Ordering::AcqRel);
            sent.send(vec![0u8; 1 << 20]).unwrap();
        }
        drop(sent);
        let started = Instant::now();
        let (done, waited) = mpsc::channel();
        std::thread::spawn(move || done.send(finish_live(live, limit, stall)));
        let finished = waited.recv_timeout(Duration::from_secs(15));
        let took = started.elapsed();
        if finished.is_err() {
            let _ = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output();
        }
        assert_eq!(finished, Ok(false), "Stop still waited after {took:?} (limit {limit:?}, stall {stall:?})");
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}

/// The child for the test above: runs `RW_NEVER_READS` seconds and reads nothing.
#[test]
#[ignore = "run by stops_wait_for_a_live_ffmpeg_that_stopped_reading_is_bounded"]
fn a_program_that_never_reads() {
    if let Some(secs) = std::env::var("RW_NEVER_READS").ok().and_then(|s| s.parse().ok()) {
        std::thread::sleep(Duration::from_secs(secs));
    }
}

/// While Stop finishes a take (its live ffmpeg still busy with a long take's backlog), the take
/// isn't offered as cut off, in this app or in another copy of it, and Recover refuses it: before,
/// Stop closed the part file at once, so a film opened again meanwhile offered the take, and
/// Recover made a second video of it.
#[test]
fn a_take_stop_is_finishing_is_not_offered_as_cut_off_here_or_in_another_copy() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path().to_path_buf();
    let missing = film.join("no-ffmpeg.exe");
    let takes = Arc::new(Takes::default());
    let id = takes.begin(&film, &missing, camera_take("2026-12-09-140512")).unwrap();
    takes.piece(&id, b"the take's pieces").unwrap();
    // Its live ffmpeg: busy for 8 s, as a real one finishing a long take's file is.
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "capture::tests::a_program_that_never_reads", "--ignored", "--nocapture", "--test-threads=1"])
        .env("RW_NEVER_READS", "8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    takes.takes.lock().unwrap().get(&id).unwrap().lock().unwrap().live = Some(feed(child).unwrap());
    let (t, i) = (Arc::clone(&takes), id.clone());
    let stop = std::thread::spawn(move || t.end(&i).map(|s| s.file).map_err(|e| e.title));
    std::thread::sleep(Duration::from_secs(2));
    let here = takes.cut_off(&film);
    let other = Takes::default().cut_off(&film);
    let recovered = Takes::default().recover(&film, &missing, &id).map(|s| s.file).map_err(|e| e.title);
    let kept_marker = take_file(&film, &id, "kept").exists();
    let done = stop.join().unwrap();
    assert!(here.is_empty(), "this app offered the take Stop was finishing as cut off: {here:?}");
    assert!(other.is_empty(), "another copy offered the take Stop was finishing as cut off: {other:?}");
    assert_eq!(recovered, Err("That take is still recording".to_owned()), "Recover didn't refuse the take Stop was finishing");
    assert!(!kept_marker, "Recover marked the take Stop was finishing as one that couldn't be made into a video");
    // Stop gave up (no ffmpeg here) and let go of the part file: now the take is offered back.
    assert!(done.is_err(), "Stop ended {done:?} with no ffmpeg");
    assert_eq!(takes.cut_off(&film).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [id.as_str()], "once Stop gave up, its take wasn't offered back");
}
