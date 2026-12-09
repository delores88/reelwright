//! Interchange with films as the app opens them (`\\?\C:\...`), with names that aren't ASCII, and
//! with camera timecode.
use super::*;
use crate::timeline::{load, parse_media, plain_path, save};

fn clip(id: &str, source: &str, src_in: i64, out: i64, at: i64, rate: Rate) -> Clip {
    Clip { id: id.into(), source: source.into(), src_in: rate.seconds(src_in), out: rate.seconds(out), at: rate.seconds(at), speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Map::new(), extra: Map::new() }
}

/// V1: A (source frames 60-210) at 0, then B (30-180) at 150; an empty A1.
fn two_shots(fps: f64) -> Timeline {
    let rate = Rate::of(fps);
    let mut v1 = Track::new("V1", TrackKind::Video);
    v1.items = vec![Item::Clip(clip("a", "assets/A.mov", 60, 210, 0, rate)), Item::Clip(clip("b", "assets/B.mov", 30, 180, 150, rate))];
    Timeline { fps, tracks: vec![v1, Track::new("A1", TrackKind::Audio)], ..Timeline::default() }
}

/// The picture's clips as (source, at, source in, source out), in frames.
fn shots(t: &Timeline) -> Vec<(String, i64, i64, i64)> {
    let rate = t.rate();
    t.tracks
        .iter()
        .filter(|tr| tr.kind == TrackKind::Video)
        .flat_map(|tr| tr.items.iter())
        .filter_map(|i| if let Item::Clip(c) = i { Some((c.source.clone(), rate.frames(c.at), rate.frames(c.src_in), rate.frames(c.out))) } else { None })
        .collect()
}

/// A film folder as the Library hands it to the timeline: `fs::canonicalize` makes it `\\?\C:\...`.
fn library_film() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let film = std::fs::canonicalize(dir.path()).unwrap();
    assert!(film.to_string_lossy().starts_with(r"\\?\"), "{}", film.display());
    (dir, film)
}

const VERBATIM: &str = r"\\?\C:\Films\Demo";
const VERBATIM_UNC: &str = r"\\?\UNC\server\share\Films\Demo";

/// Media whose camera wrote a start timecode.
fn camera(tc: &str, fps: f64) -> Media {
    Media { seconds: 600.0, width: 1920, height: 1080, fps: Some(fps), video: true, audio: true, pix_fmt: None, timecode: Some(tc.into()), start: 0.0 }
}

// ---------------------------------------------------------------- verbatim paths (#1)

#[test]
fn verbatim_paths_are_made_plain() {
    let plain = |s: &str| plain_path(Path::new(s));
    assert_eq!(plain(r"\\?\C:\Films\Demo"), PathBuf::from(r"C:\Films\Demo"));
    assert_eq!(plain(r"\\?\UNC\server\share\Films"), PathBuf::from(r"\\server\share\Films"));
    // Plain paths, and verbatim paths that are neither a drive nor a share, stay as they are.
    for s in [r"C:\Films\Demo", r"\\server\share\Films", "C:/films/demo", r"\\?\Volume{0b1e}\Films", "assets/A.mov"] {
        assert_eq!(plain(s), PathBuf::from(s), "{s}");
    }
}

#[test]
fn premiere_xml_of_a_library_film_names_files_premiere_can_open() {
    let t = two_shots(29.97);
    for (film, url) in [(VERBATIM, "file://localhost/C%3a/Films/Demo/assets/A.mov"), (VERBATIM_UNC, "file://server/share/Films/Demo/assets/A.mov")] {
        let film = Path::new(film);
        let text = write(film, &t, Kind::Xml, &Probed::new());
        assert!(text.contains(&format!("<pathurl>{url}</pathurl>")), "{text}");
        assert!(!text.contains("%3F"), "{text}");
        // Our own XML reads back with every clip, named inside the film.
        let back = read_xmeml(film, &text).unwrap();
        assert_eq!(shots(&back), shots(&t), "{}", film.display());
    }
}

#[test]
fn an_edl_of_a_library_film_names_plain_files() {
    let film = Path::new(VERBATIM);
    let t = two_shots(29.97);
    let text = write(film, &t, Kind::Edl, &Probed::new());
    assert!(text.contains("* SOURCE FILE: C:/Films/Demo/assets/A.mov\n"), "{text}");
    assert!(!text.contains("//?/"), "{text}");
    let back = read_edl(film, &text, 29.97, |_| None).unwrap();
    assert_eq!(shots(&back), shots(&t));
}

#[test]
fn otio_and_fcpxml_of_a_library_film_read_back_inside_the_film() {
    // Film-relative sources ("assets/A.mov"): transcript editing refuses whole paths.
    for film in [VERBATIM, VERBATIM_UNC] {
        let film = Path::new(film);
        let t = two_shots(29.97);
        let otio = write(film, &t, Kind::Otio, &Probed::new());
        let fcp = write(film, &t, Kind::Fcpxml, &Probed::new());
        assert_eq!(shots(&read_otio(film, &otio).unwrap()), shots(&t), "otio {}", film.display());
        assert_eq!(shots(&read_fcpxml(film, &fcp).unwrap()), shots(&t), "fcpxml {}", film.display());
    }
}

#[test]
fn export_and_import_in_a_library_film() {
    let (_dir, film) = library_film();
    let t = two_shots(29.97);
    save(&film, &t, "").unwrap();
    for kind in [Kind::Otio, Kind::Fcpxml, Kind::Xml, Kind::Edl] {
        let rel = export(&film, kind, |_| None).unwrap();
        let back = import(&film, &rel, |_| None).unwrap().timeline.unwrap();
        assert_eq!(shots(&back), shots(&t), "{kind:?}");
        assert_eq!(load(&film).unwrap().timeline.map(|e| shots(&e)), Some(shots(&t)), "{kind:?}");
    }
}

// ---------------------------------------------------------------- names that aren't ASCII (#6)

#[test]
fn import_reads_a_file_whose_4096th_byte_is_inside_a_character() {
    let dir = tempfile::tempdir().unwrap();
    let t = two_shots(30.0);
    // The XML's sequence is named after the film: a name of 3-byte characters, shifted so byte
    // 4096 falls inside one.
    let (film, text) = ["", "a", "aa"]
        .iter()
        .map(|pad| {
            let film = PathBuf::from(format!("C:/films/{pad}{}", "日本語".repeat(500)));
            let text = write(&film, &t, Kind::Xml, &Probed::new());
            (film, text)
        })
        .find(|(_, text)| !text.is_char_boundary(4096))
        .unwrap();
    let file = dir.path().join("edit.xml");
    std::fs::write(&file, &text).unwrap();
    let back = read(&film, &file, 30.0, |_| None).unwrap();
    assert_eq!(shots(&back), shots(&t));
}

// ---------------------------------------------------------------- camera timecode (#7)

#[test]
fn ffmpeg_s_timecode_tag_is_read() {
    let text = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'A001.mov':\n  Metadata:\n    major_brand     : qt  \n    timecode        : 14:22:08:00\n  Duration: 00:10:00.00, start: 0.000000, bitrate: 10000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080, 10000 kb/s, 24 fps, 24 tbr, 24k tbn (default)\n    Metadata:\n      handler_name    : VideoHandler\n      timecode        : 14:22:08:00\n  Stream #0:1[0x2](und): Data: none (tmcd / 0x64636D74)\n    Metadata:\n      timecode        : 14:22:08:00\n";
    assert_eq!(parse_media(text).timecode.as_deref(), Some("14:22:08:00"));
    // Drop-frame keeps its ';'. No tag, no timecode.
    assert_eq!(parse_media("    timecode        : 01:00:00;00\n").timecode.as_deref(), Some("01:00:00;00"));
    assert_eq!(parse_media("  Duration: 00:00:10.00, start: 0\n").timecode, None);
}

#[test]
fn a_resolve_edl_starts_at_the_start_with_the_camera_s_timecode_taken_off() {
    let film = Path::new("C:/films/demo");
    // Resolve's record side starts at 01:00:00:00; its source side is the camera's timecode.
    let edl = "TITLE: Timeline 1\nFCM: NON-DROP FRAME\n\n\
        001  A001     V     C        14:22:10:05 14:22:15:05 01:00:00:00 01:00:05:00\n* FROM CLIP NAME: A001.mov\n\n\
        002  A002     V     C        09:15:00:00 09:15:02:12 01:00:05:00 01:00:07:12\n* FROM CLIP NAME: A002.mov\n\n\
        003  A003     V     C        00:00:04:00 00:00:06:00 01:00:08:00 01:00:10:00\n* FROM CLIP NAME: A003.mov\n";
    let probe = |p: &Path| -> Option<Media> {
        match p.file_name()?.to_str()? {
            // The camera's start timecode is known.
            "A001.mov" => Some(camera("14:22:08:00", 24.0)),
            // Can't be probed: the file's timecode is taken to start at the earliest one used.
            "A002.mov" => None,
            // No timecode tag: times are from the file's start.
            _ => Some(Media { seconds: 600.0, fps: Some(24.0), video: true, ..Default::default() }),
        }
    };
    let t = read_edl(film, edl, 24.0, probe).unwrap();
    let s = |n: &str| format!("assets/{n}");
    assert_eq!(shots(&t), vec![(s("A001.mov"), 0, 53, 173), (s("A002.mov"), 120, 0, 60), (s("A003.mov"), 192, 96, 144)]);
}

#[test]
fn otio_import_takes_the_media_s_start_off() {
    let film = Path::new("C:/films/demo");
    // Resolve's OTIO: the clip's source range and the media's available range are both in the
    // camera's timecode (04:00:00:00 at 24 fps is frame 345600).
    let rt = |v: f64| json!({ "OTIO_SCHEMA": "RationalTime.1", "rate": 24.0, "value": v });
    let doc = json!({ "OTIO_SCHEMA": "Timeline.1", "name": "R", "tracks": { "OTIO_SCHEMA": "Stack.1", "children": [{ "OTIO_SCHEMA": "Track.1", "kind": "Video", "name": "Video 1", "children": [{
        "OTIO_SCHEMA": "Clip.2", "name": "A001",
        "source_range": { "OTIO_SCHEMA": "TimeRange.1", "start_time": rt(345653.0), "duration": rt(120.0) },
        "active_media_reference_key": "DEFAULT_MEDIA",
        "media_references": { "DEFAULT_MEDIA": { "OTIO_SCHEMA": "ExternalReference.1", "target_url": "file:///C:/films/demo/assets/A001.mov",
            "available_range": { "OTIO_SCHEMA": "TimeRange.1", "start_time": rt(345600.0), "duration": rt(14400.0) } } }
    }] }] } });
    let t = read_otio(film, &doc.to_string()).unwrap();
    assert_eq!(shots(&t), vec![("assets/A001.mov".to_owned(), 0, 53, 173)]);
}

#[test]
fn exports_write_the_camera_s_timecode_and_read_back_to_the_frame() {
    let film = Path::new("C:/films/demo");
    let t = two_shots(24.0);
    // A's camera started at 01:00:00:00; B has no timecode, so its times are from the file's start.
    let probe = |p: &Path| -> Option<Media> {
        match p.file_name()?.to_str()? {
            "A.mov" => Some(camera("01:00:00:00", 24.0)),
            _ => Some(Media { seconds: 600.0, fps: Some(24.0), video: true, audio: true, ..Default::default() }),
        }
    };
    let probed = probe_sources(film, &t, probe);

    let edl = write(film, &t, Kind::Edl, &probed);
    assert!(edl.contains("001  AX       V     C        01:00:02:12 01:00:08:18 00:00:00:00 00:00:06:06\n"), "{edl}");
    assert!(edl.contains("002  AX       V     C        00:00:01:06 00:00:07:12 00:00:06:06 00:00:12:12\n"), "{edl}");
    assert_eq!(shots(&read_edl(film, &edl, 24.0, probe).unwrap()), shots(&t));

    let fcp = write(film, &t, Kind::Fcpxml, &probed);
    assert!(fcp.contains(r#"name="A" start="86400/24s""#), "{fcp}");
    assert!(fcp.contains(r#"name="A" start="86460/24s""#), "{fcp}");
    assert!(fcp.contains(r#"name="B" start="0s""#), "{fcp}");
    assert_eq!(shots(&read_fcpxml(film, &fcp).unwrap()), shots(&t));

    let otio = write(film, &t, Kind::Otio, &probed);
    let doc: Value = serde_json::from_str(&otio).unwrap();
    let a = &doc["tracks"]["children"][0]["children"][0];
    assert_eq!(a["media_reference"]["available_range"]["start_time"]["value"], 86400.0);
    assert_eq!(a["source_range"]["start_time"]["value"], 86460.0);
    assert_eq!(shots(&read_otio(film, &otio).unwrap()), shots(&t));
}

/// One EDL event playing `file` (a film asset).
fn edl_of(header: &str, events: &[(&str, &str, &str, &str, &str)]) -> String {
    let mut s = format!("TITLE: T\n{header}\n\n");
    for (n, (file, a, b, c, d)) in events.iter().enumerate() {
        s.push_str(&format!("{:03}  AX       V     C        {a} {b} {c} {d}\n* SOURCE FILE: C:/films/demo/assets/{file}\n\n", n + 1));
    }
    s
}

#[test]
fn an_edl_that_counts_from_the_file_s_start_still_imports_when_the_camera_wrote_timecode() {
    let film = Path::new("C:/films/demo");
    // A tool that ignores camera timecode (and Reelwright before it read timecode) writes source
    // times from the file's start: they are before the camera's start, and fit in the file.
    let edl = edl_of("FCM: NON-DROP FRAME", &[("A.mov", "00:00:02:12", "00:00:08:18", "00:00:00:00", "00:00:06:06")]);
    let t = read_edl(film, &edl, 24.0, |_| Some(camera("14:22:08:00", 24.0))).unwrap();
    assert_eq!(shots(&t), vec![("assets/A.mov".to_owned(), 0, 60, 210)]);
    crate::timeline::validate(&t).unwrap();
    // Time-of-day timecode past midnight: the camera started at 23:59:50:00.
    let edl = edl_of("FCM: NON-DROP FRAME", &[("A.mov", "00:00:05:00", "00:00:07:00", "00:00:00:00", "00:00:02:00")]);
    let t = read_edl(film, &edl, 24.0, |_| Some(camera("23:59:50:00", 24.0))).unwrap();
    assert_eq!(shots(&t), vec![("assets/A.mov".to_owned(), 0, 360, 408)]);
}

#[test]
fn a_file_at_another_rate_keeps_its_timecode_in_each_format() {
    let film = Path::new("C:/films/demo");
    // EDL timecode is a label: a 25 fps file whose timecode starts at 10:00:00:00, played from its
    // first frame in a 29.97 edit, is written as 10:00:00:00 (not 36 s earlier).
    let rate = Rate::of(29.97);
    let mut v1 = Track::new("V1", TrackKind::Video);
    v1.items = vec![Item::Clip(clip("a", "assets/A.mov", 0, 150, 0, rate))];
    let t = Timeline { fps: 29.97, tracks: vec![v1], ..Timeline::default() };
    let mut probed = Probed::new();
    probed.insert("assets/A.mov".into(), camera("10:00:00:00", 25.0));
    let edl = write(film, &t, Kind::Edl, &probed);
    assert!(edl.contains("001  AX       V     C        10:00:00:00 10:00:05:00 00:00:00:00 00:00:05:00\n"), "{edl}");
    // And read back: 10:00:01:12 is 1 s and 12 frames into the file.
    let edl = edl_of("FCM: NON-DROP FRAME", &[("A.mov", "10:00:01:12", "10:00:03:12", "00:00:00:00", "00:00:02:00")]);
    let back = read_edl(film, &edl, 29.97, |_| Some(camera("10:00:00:00", 25.0))).unwrap();
    assert_eq!(shots(&back), vec![("assets/A.mov".to_owned(), 0, 42, 102)]);

    // OTIO and FCPXML times are seconds: a 24.000 fps file whose timecode starts at 01:00:00:00
    // starts 3600 s into its own time, in a 23.976 edit too (one frame's rounding allowed).
    let rate = Rate::of(23.976);
    let mut v1 = Track::new("V1", TrackKind::Video);
    v1.items = vec![Item::Clip(clip("a", "assets/A.mov", 0, 48, 0, rate))];
    let t = Timeline { fps: 23.976, tracks: vec![v1], ..Timeline::default() };
    let mut probed = Probed::new();
    probed.insert("assets/A.mov".into(), camera("01:00:00:00", 24.0));
    let frame = 1.0 / rate.fps();
    let fcp = write(film, &t, Kind::Fcpxml, &probed);
    let asset = fcp.split("<asset ").nth(1).unwrap();
    let start = fcp_seconds(asset.split("start=\"").nth(1).and_then(|s| s.split('"').next()));
    assert!((start - 3600.0).abs() < frame, "FCPXML asset start {start} s");
    let otio: Value = serde_json::from_str(&write(film, &t, Kind::Otio, &probed)).unwrap();
    let at = &otio["tracks"]["children"][0]["children"][0]["media_reference"]["available_range"]["start_time"];
    let start = at["value"].as_f64().unwrap() / at["rate"].as_f64().unwrap();
    assert!((start - 3600.0).abs() < frame, "OTIO available range start {start} s");
}

#[test]
fn a_drop_frame_edl_reads_a_non_drop_camera_s_times_as_non_drop() {
    let film = Path::new("C:/films/demo");
    // The record side is drop-frame (the header, and ';'); the source side is the camera's own
    // non-drop timecode.
    let edl = edl_of("FCM: DROP FRAME", &[("A001.mov", "01:00:05:00", "01:00:10:00", "01:00:00;00", "01:00:05;00")]);
    let t = read_edl(film, &edl, 29.97, |_| Some(camera("01:00:00:00", 29.97))).unwrap();
    assert_eq!(shots(&t), vec![("assets/A001.mov".to_owned(), 0, 150, 300)]);
}

#[test]
fn an_edl_that_starts_before_the_hour_starts_at_its_first_event() {
    let film = Path::new("C:/films/demo");
    // Bars from 00:58:00:00, the programme at 01:00:00:00.
    let edl = edl_of(
        "FCM: NON-DROP FRAME",
        &[("bars.mov", "00:00:00:00", "00:02:00:00", "00:58:00:00", "01:00:00:00"), ("A.mov", "00:00:00:00", "00:00:05:00", "01:00:00:00", "01:00:05:00")],
    );
    let t = read_edl(film, &edl, 30.0, |_| None).unwrap();
    assert_eq!(shots(&t), vec![("assets/bars.mov".to_owned(), 0, 0, 3600), ("assets/A.mov".to_owned(), 3600, 0, 150)]);
}

#[test]
fn a_film_name_that_is_a_prefix_of_a_non_ascii_name_does_not_panic() {
    // "Rene" is 13 bytes into "C:/Films/René/a.mov", inside the "é".
    assert_eq!(source_name(Path::new(r"\\?\C:\Films\Rene"), Path::new(r"C:\Films\René\a.mov")), "C:/Films/René/a.mov");
    assert_eq!(source_name(Path::new(r"\\?\C:\Films\René"), Path::new(r"C:\Films\René\assets\a.mov")), "assets/a.mov");
}

#[test]
fn a_drop_frame_camera_s_timecode_round_trips_and_reads_from_a_drop_frame_edl() {
    let film = Path::new("C:/films/demo");
    let df = |_: &Path| Some(camera("01:00:00;00", 29.97));
    // Reelwright writes it frame-exact in non-drop digits, and reads its own EDL back to the frame.
    let t = two_shots(29.97);
    let probed = probe_sources(film, &t, df);
    let edl = write(film, &t, Kind::Edl, &probed);
    assert!(edl.contains("FCM: NON-DROP FRAME\n"), "{edl}");
    assert_eq!(shots(&read_edl(film, &edl, 29.97, df).unwrap()), shots(&t));
    // An editor's drop-frame EDL: a minute past the camera's start is 1800 frames (01:01:00;00
    // and ;01 are dropped), with `;` or, under the header, plain `:`.
    for src in [["01:01:00;02", "01:01:02;02"], ["01:01:00:02", "01:01:02:02"]] {
        let edl = edl_of("FCM: DROP FRAME", &[("A001.mov", src[0], src[1], "01:00:00;00", "01:00:02;00")]);
        assert_eq!(shots(&read_edl(film, &edl, 29.97, df).unwrap()), vec![("assets/A001.mov".to_owned(), 0, 1800, 1860)], "{src:?}");
    }
}

#[test]
fn a_drop_frame_edl_with_no_rate_is_29_97_or_59_94() {
    let film = Path::new("C:/films/demo");
    let edl = edl_of("FCM: DROP FRAME", &[("A.mov", "00:00:00;00", "00:00:01;00", "00:00:00;00", "00:00:01;00")]);
    assert_eq!(read_edl(film, &edl, 30.0, |_| None).unwrap().fps, 29.97);
    assert_eq!(read_edl(film, &edl, 60.0, |_| None).unwrap().fps, 59.94);
}

/// With real ffmpeg: files with and without camera timecode, in a film opened as the Library does.
/// RW_FFMPEG=<ffmpeg.exe> cargo test -p rw-studio --lib timeline::interchange::tests::real -- --ignored
mod real {
    use super::*;
    use crate::timeline::probe;

    #[test]
    #[ignore]
    fn ffmpeg_tells_the_camera_s_timecode_and_an_edl_round_trips_with_it() {
        let ff = PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"));
        let (_dir, film) = library_film();
        std::fs::create_dir_all(film.join("assets")).unwrap();
        let make = |name: &str, rate: &str, tc: Option<&str>| {
            let mut cmd = std::process::Command::new(&ff);
            cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc=size=320x240:rate={rate}"), "-t", "10", "-c:v", "mpeg4"]);
            if let Some(tc) = tc {
                cmd.args(["-timecode", tc]);
            }
            assert!(cmd.arg(film.join("assets").join(name)).status().unwrap().success());
        };
        make("A.mov", "24", Some("14:22:08:00"));
        make("B.mov", "24", None);
        make("C.mov", "30000/1001", Some("01:00:00;00"));
        let probe_it = |p: &Path| probe(&ff, p);
        let asset = |n: &str| probe_it(&film.join("assets").join(n)).unwrap();
        assert_eq!(asset("A.mov").timecode.as_deref(), Some("14:22:08:00"));
        assert_eq!(asset("B.mov").timecode, None);
        // Drop-frame: an hour at 29.97 is 107892 frames.
        assert_eq!(asset("C.mov").timecode.as_deref(), Some("01:00:00;00"));
        assert_eq!(media_start(&asset("C.mov"), Rate::of(29.97)), Some(107892));

        let t = two_shots(24.0);
        save(&film, &t, "").unwrap();
        let rel = export(&film, Kind::Edl, probe_it).unwrap();
        let edl = std::fs::read_to_string(film.join(&rel)).unwrap();
        // A's source times are its camera's; B's count from its start. Its file is named plainly.
        assert!(edl.contains("001  AX       V     C        14:22:10:12 14:22:16:18 00:00:00:00 00:00:06:06\n"), "{edl}");
        assert!(edl.contains("002  AX       V     C        00:00:01:06 00:00:07:12 00:00:06:06 00:00:12:12\n"), "{edl}");
        assert!(!edl.contains("//?/"), "{edl}");
        let back = import(&film, &rel, probe_it).unwrap().timeline.unwrap();
        assert_eq!(shots(&back), shots(&t));
    }
}
