use super::interchange::{self, Kind, Probed};
use super::render::{self, Fonts, Quality};
use super::*;
use crate::finish::Format;
use serde_json::json;

/// The contract's example (docs/TIMELINE.md section 2) with one of each item, plus keys this
/// version doesn't know at every level.
const SAMPLE: &str = r#"{
  "version": 1,
  "fps": 29.97,
  "width": 1920,
  "height": 1080,
  "sample_rate": 48000,
  "future_top": { "keep": [1, 2] },
  "tracks": [
    { "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "lane_color": "teal", "items": [
      { "id": "c1", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 10.0, "speed": 1.0, "volume_db": 0, "muted": false, "link": "c1a",
        "transition_in": { "type": "dissolve", "duration": 0.5, "ease": "smooth" },
        "effects": { "exposure": 0.2, "log": "slog3_cine", "grain": { "amount": 0.3 } }, "note": "kept" },
      { "id": "x9", "kind": "shape", "at": 3, "duration": 2, "sides": 6 }
    ] },
    { "id": "V2", "kind": "video", "items": [
      { "id": "t1", "kind": "title", "text": "Ada Lovelace", "sub": "Engineer", "style": "lower", "pos": "bl", "at": 1, "duration": 4, "anim": "slide", "size": 1.2 },
      { "id": "i1", "kind": "image", "source": "assets/logo.png", "at": 5, "duration": 25, "x": 1700, "y": 40, "w": 180, "h": 80, "opacity": 0.85 }
    ] },
    { "id": "A1", "kind": "audio", "name": "A1", "muted": false, "locked": false, "items": [
      { "id": "c1a", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 10.0, "link": "c1", "transition_in": null, "effects": { "gain_db": -3 } }
    ] }
  ],
  "markers": [{ "at": 12.5, "name": "Chorus", "color": "blue", "by": "chat" }]
}"#;

#[test]
fn reads_the_contract_format_and_keeps_what_it_does_not_know() {
    let t = parse(SAMPLE.as_bytes()).unwrap();
    assert_eq!((t.version, t.fps, t.width, t.height, t.sample_rate), (1, 29.97, 1920, 1080, 48000));
    assert_eq!(t.rate(), Rate { num: 30000, den: 1001 });
    let Item::Clip(c) = &t.tracks[0].items[0] else { panic!("a clip") };
    assert_eq!((c.src_in, c.out, c.at, c.duration()), (2.0, 6.5, 10.0, 4.5));
    assert_eq!(c.link.as_deref(), Some("c1a"));
    assert_eq!(c.transition_in.as_ref().map(|t| (t.kind.as_str(), t.duration)), Some(("dissolve", 0.5)));
    assert!(matches!(&t.tracks[0].items[1], Item::Other(v) if v["sides"] == 6));
    assert!(matches!(&t.tracks[1].items[0], Item::Title(x) if x.style == "lower" && x.extra["size"] == 1.2));
    assert!(matches!(&t.tracks[1].items[1], Item::Image(i) if i.opacity == 0.85 && i.w == 180.0));
    // Unknown keys and item kinds survive a save, at every level.
    let again: Value = serde_json::from_slice(&to_bytes(&t).unwrap()).unwrap();
    let first: Value = serde_json::from_str(SAMPLE).unwrap();
    assert_eq!(again["future_top"], first["future_top"]);
    assert_eq!(again["tracks"][0]["lane_color"], "teal");
    assert_eq!(again["tracks"][0]["items"][0]["note"], "kept");
    assert_eq!(again["tracks"][0]["items"][0]["effects"]["grain"]["amount"], 0.3);
    assert_eq!(again["tracks"][0]["items"][0]["transition_in"]["ease"], "smooth");
    assert_eq!(again["tracks"][0]["items"][1], first["tracks"][0]["items"][1]);
    assert_eq!(again["markers"][0]["by"], "chat");
    assert_eq!(again["tracks"][0]["items"][0]["kind"], "clip");
    // A second round trip is byte-identical.
    let t2 = parse(&to_bytes(&t).unwrap()).unwrap();
    assert_eq!(t2, t);
    assert_eq!(to_bytes(&t2).unwrap(), to_bytes(&t).unwrap());
    // Defaults the chat may leave out.
    let small = parse(br#"{"version":1,"tracks":[{"id":"V1","kind":"video","items":[{"id":"a","kind":"clip","source":"out/a.mp4","in":0,"out":2,"at":0}]}]}"#).unwrap();
    assert_eq!((small.fps, small.width, small.sample_rate), (30.0, 1920, 48000));
    assert!(matches!(&small.tracks[0].items[0], Item::Clip(c) if c.speed == 1.0 && c.link.is_none() && c.effects.is_empty()));
    // Effects become Finish's edits; unknown ones are left for later modules.
    let e = render::edits("c1", &c.effects).unwrap();
    assert_eq!((e.exposure, e.log), (0.2, Some(crate::logfootage::Log::Slog3Cine)));
    assert!(render::edits("c1", json!({ "exposure": "bright" }).as_object().unwrap()).is_err());
}

#[test]
fn rates_are_exact_ratios() {
    for (fps, num, den, label) in [(29.97, 30000, 1001, 29.97), (23.976, 24000, 1001, 23.976), (59.94, 60000, 1001, 59.94), (30.0, 30, 1, 30.0), (25.0, 25, 1, 25.0), (24.0, 24, 1, 24.0), (30000.0 / 1001.0, 30000, 1001, 29.97)] {
        let r = Rate::of(fps);
        assert_eq!((r.num, r.den, r.label()), (num, den, label), "{fps}");
    }
    let r = Rate::of(29.97);
    // An hour of 29.97 is 107892 frames, and every frame's time comes back to the same frame.
    assert_eq!(r.frames(3600.0 * 1.001), 108000);
    for f in [0, 1, 299, 300, 17982, 107892, 1_000_001] {
        assert_eq!(r.frames(r.seconds(f)), f);
        assert_eq!(Rate::of(23.976).frames(Rate::of(23.976).seconds(f)), f);
    }
    assert_eq!(r.timebase(), 30);
    assert!(r.ntsc() && !Rate::of(30.0).ntsc());
}

#[test]
fn refuses_overlaps_outside_a_transition_and_bad_values() {
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    validate(&t).unwrap();
    let clip = |id: &str, at: f64, tr: Option<f64>| {
        Item::Clip(Clip { id: id.into(), source: "assets/A.mov".into(), src_in: 0.0, out: 2.0, at, speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: tr.map(Transition::dissolve), effects: Map::new(), extra: Map::new() })
    };
    t.tracks[0].items = vec![clip("a", 0.0, None), clip("b", 1.5, None)];
    let e = validate(&t).unwrap_err();
    assert!(e.detail.contains("b overlaps a"), "{e:?}");
    // Inside a dissolve as long as the overlap, it's fine; longer than the dissolve, it isn't.
    t.tracks[0].items = vec![clip("a", 0.0, None), clip("b", 1.5, Some(0.5))];
    validate(&t).unwrap();
    t.tracks[0].items = vec![clip("a", 0.0, None), clip("b", 1.0, Some(0.5))];
    assert!(validate(&t).is_err());
    // Ids, numbers and sources.
    t.tracks[0].items = vec![clip("a", 0.0, None), clip("a", 5.0, None)];
    assert!(validate(&t).unwrap_err().detail.contains("Two items"));
    let mut bad = clip("z", 0.0, None);
    if let Item::Clip(c) = &mut bad {
        c.source = "../elsewhere.mov".into();
    }
    t.tracks[0].items = vec![bad];
    assert!(validate(&t).is_err());
    let mut newer = parse(SAMPLE.as_bytes()).unwrap();
    newer.version = 2;
    assert_eq!(validate(&newer).unwrap_err().title, "This edit was made by a newer Reelwright");
    assert!(parse(br#"{"version":1,"tracks":[{"id":"V1","kind":"video","items":[{"id":"a","kind":"clip","source":"x.mov","in":3,"out":1,"at":0}]}]}"#).is_err());
}

#[test]
fn saves_with_revisions_versions_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    assert_eq!(load(film).unwrap(), Opened { timeline: None, revision: String::new() });
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    // A film with no edit saves over "".
    let r1 = save(film, &t, "").unwrap().revision;
    assert_eq!(r1, revision_of(&std::fs::read(film.join(FILE)).unwrap()));
    assert!(versions(film).is_empty());
    // Saving over the revision it was opened at keeps the previous file.
    t.markers[0].name = "Bridge".into();
    let r2 = save(film, &t, &r1).unwrap().revision;
    assert_ne!(r1, r2);
    assert_eq!(versions(film).iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![1]);
    assert_eq!(revision_of(&std::fs::read(&versions(film)[0].1).unwrap()), r1);
    // A stale base is refused and nothing changes.
    t.markers[0].name = "Outro".into();
    let e = save(film, &t, &r1).unwrap_err();
    assert_eq!((e.kind, e.title.as_str()), ("stale", "The edit changed since you opened it"));
    assert_eq!(load(film).unwrap().revision, r2);
    assert_eq!(versions(film).len(), 1);
    // Saving what is already there changes nothing.
    let same = load(film).unwrap();
    assert_eq!(save(film, same.timeline.as_ref().unwrap(), &r2).unwrap().revision, r2);
    assert_eq!(versions(film).len(), 1);
    // The chat writes the file itself: the watcher sees it once, keeps the edit before it as a
    // version, and the Studio's next save over the old revision is refused.
    assert_eq!(changed_outside(film), None);
    let mut chat = parse(&std::fs::read(film.join(FILE)).unwrap()).unwrap();
    chat.markers.push(Marker { at: 20.0, name: "Chat's".into(), color: "red".into(), extra: Map::new() });
    std::fs::write(film.join(FILE), to_bytes(&chat).unwrap()).unwrap();
    let r3 = revision_of(&std::fs::read(film.join(FILE)).unwrap());
    assert_eq!(changed_outside(film), Some(r3.clone()));
    assert_eq!(changed_outside(film), None);
    assert_eq!(versions(film).len(), 2);
    assert!(save(film, &t, &r2).is_err());
    // Undo walks back: the chat's change, then the Studio's.
    let u = undo(film).unwrap();
    assert_eq!(u.revision, r2);
    assert_eq!(u.timeline.unwrap().markers.len(), 1);
    let u = undo(film).unwrap();
    assert_eq!(u.revision, r1);
    assert!(undo(film).is_err());
    // The Studio's own writes are not reported as outside changes.
    assert_eq!(changed_outside(film), None);
    // A broken file is reported, not overwritten.
    std::fs::write(film.join(FILE), b"{ not json").unwrap();
    assert_eq!(load(film).unwrap_err().kind, "timeline");
}

#[test]
fn new_edits_start_from_the_chats_clips_or_the_assets() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    for f in ["out/shot-10.mp4", "out/shot-2.mp4", "out/intro.mp4", "out/timeline-1.mp4", "out/notes.md", "assets/A.mov", "assets/song.wav", "assets/logo.png"] {
        std::fs::create_dir_all(film.join(f).parent().unwrap()).unwrap();
        std::fs::write(film.join(f), b"x").unwrap();
    }
    std::fs::write(film.join("out/artifacts.json"), r#"{"artifacts":[{"path":"intro.mp4"}]}"#).unwrap();
    let probe = |p: &Path| -> Option<Media> {
        let name = p.file_name()?.to_string_lossy().into_owned();
        Some(match name.as_str() {
            "song.wav" => Media { seconds: 10.0, audio: true, ..Default::default() },
            "logo.png" => Media { video: true, width: 400, height: 200, ..Default::default() },
            "shot-2.mp4" => Media { seconds: 3.0, width: 1280, height: 720, fps: Some(23.976), video: true, audio: false, pix_fmt: None },
            _ => Media { seconds: 2.5, width: 1280, height: 720, fps: Some(23.976), video: true, audio: true, pix_fmt: None },
        })
    };
    let t = starting(film, Start::Clips, probe);
    let sources: Vec<&str> = t.tracks[0].items.iter().map(|i| if let Item::Clip(c) = i { c.source.as_str() } else { "" }).collect();
    // The chat's list first, then by name with numbers as numbers; the edit's own renders left out.
    assert_eq!(sources, ["out/intro.mp4", "out/shot-2.mp4", "out/shot-10.mp4"]);
    assert_eq!((t.fps, t.width, t.height), (23.976, 1280, 720));
    let rate = t.rate();
    // End to end in whole frames, each with its sound linked on A1 (shot-2 has none).
    let ends: Vec<(i64, i64)> = t.tracks[0].items.iter().map(|i| (rate.frames(i.at()), rate.frames(i.end()))).collect();
    assert_eq!(ends, [(0, 59), (59, 130), (130, 189)]);
    assert_eq!(t.tracks[1].items.len(), 2);
    assert!(matches!(&t.tracks[0].items[0], Item::Clip(c) if c.link.as_deref() == Some("c1a")));
    assert!(matches!(&t.tracks[1].items[0], Item::Clip(c) if c.link.as_deref() == Some("c1") && c.at == 0.0));
    validate(&t).unwrap();
    let a = starting(film, Start::Assets, probe);
    assert!(matches!(&a.tracks[0].items[1], Item::Image(i) if i.source == "assets/logo.png" && i.w == 1280.0 && i.h == 640.0 && i.y == 40.0));
    assert!(matches!(&a.tracks[2].items[0], Item::Clip(c) if c.source == "assets/song.wav" && c.id != "c1"));
    validate(&a).unwrap();
    assert_eq!(starting(film, Start::Empty, probe), Timeline::default());
    // new() keeps whatever was there as a version.
    let first = new(film, Start::Empty, probe).unwrap();
    assert!(versions(film).is_empty());
    let second = new(film, Start::Clips, probe).unwrap();
    assert_ne!(first.revision, second.revision);
    assert_eq!(versions(film).len(), 1);
    assert_eq!(source_name(film, &film.join("assets").join("A.mov")), "assets/A.mov");
    assert_eq!(source_name(film, Path::new("D:/elsewhere/x.mov")), "D:/elsewhere/x.mov");
}

#[test]
fn reads_ffmpegs_description_of_a_source() {
    let text = "Input #0, mov,mp4\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High 4:2:2) (avc1 / 0x31637661), yuv422p10le(tv, bt709, progressive), 3840x2160 [SAR 1:1 DAR 16:9], 45000 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo, fltp, 320 kb/s\n";
    assert_eq!(parse_media(text), Media { seconds: 62.5, width: 3840, height: 2160, fps: Some(29.97), video: true, audio: true, pix_fmt: Some("yuv422p10le".into()) });
    let mp3 = "  Duration: 00:00:10.00, start: 0\n  Stream #0:0: Audio: mp3, 44100 Hz\n  Stream #0:1: Video: mjpeg (Baseline), yuvj420p(pc), 500x500, 90k tbr (attached pic)\n";
    let m = parse_media(mp3);
    assert!(m.audio && !m.video);
}

fn media() -> HashMap<String, Media> {
    let v = Media { seconds: 60.0, width: 1920, height: 1080, fps: Some(29.97), video: true, audio: true, pix_fmt: Some("yuv420p".into()) };
    let mut m = HashMap::new();
    for s in ["assets/A.mov", "assets/B.mov", "assets/C.mov"] {
        m.insert(s.to_owned(), v.clone());
    }
    m.insert("assets/ten.mov".into(), Media { pix_fmt: Some("yuv422p10le".into()), ..v.clone() });
    m.insert("assets/music.wav".into(), Media { video: false, audio: true, ..Default::default() });
    m
}

fn clip(id: &str, source: &str, src_in: i64, out: i64, at: i64, rate: Rate) -> Clip {
    Clip { id: id.into(), source: source.into(), src_in: rate.seconds(src_in), out: rate.seconds(out), at: rate.seconds(at), speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Map::new(), extra: Map::new() }
}

/// A two-track edit at `fps`, in frames: V1 A (0-150) dissolving into B (135-285) over 15
/// frames, a gap, C at 2x speed (400-445); V2 a title, a clip and a logo; A1 the linked sound
/// with the same dissolve; A2 music at -6 dB; a marker.
fn sample(fps: f64) -> Timeline {
    let rate = Rate::of(fps);
    let mut t = Timeline { fps, ..Timeline::default() };
    let s = |f: i64| rate.seconds(f);
    let mut a = clip("a", "assets/A.mov", 60, 210, 0, rate);
    let mut b = clip("b", "assets/B.mov", 30, 180, 135, rate);
    b.transition_in = Some(Transition::dissolve(s(15)));
    let mut c = clip("c", "assets/C.mov", 0, 90, 400, rate);
    c.speed = 2.0;
    c.effects.insert("exposure".into(), json!(0.25));
    let (mut aa, mut ba, mut ca) = (a.clone(), b.clone(), c.clone());
    for (v, au) in [(&mut a, &mut aa), (&mut b, &mut ba), (&mut c, &mut ca)] {
        au.id = format!("{}s", v.id);
        au.link = Some(v.id.clone());
        v.link = Some(au.id.clone());
        au.effects = Map::new();
    }
    let title = Item::Title(Title { id: "t".into(), text: "Ada Lovelace".into(), sub: "Engineer".into(), style: "lower".into(), pos: "bl".into(), at: s(30), duration: s(60), anim: "slide".into(), extra: Map::new() });
    let d = clip("d", "assets/C.mov", 10, 70, 200, rate);
    let logo = Item::Image(Image { id: "logo".into(), source: "assets/logo.png".into(), at: s(500), duration: s(30), x: 1700.0, y: 40.0, w: 180.0, h: 80.0, opacity: 0.85, extra: Map::new() });
    let mut music = clip("m", "assets/music.wav", 0, 300, 0, rate);
    music.volume_db = -6.0;
    let mut v2 = Track::new("V2", TrackKind::Video);
    v2.items = vec![title, Item::Clip(d), logo];
    let mut a2 = Track::new("A2", TrackKind::Audio);
    a2.items = vec![Item::Clip(music)];
    t.tracks[0].items = vec![Item::Clip(a), Item::Clip(b), Item::Clip(c)];
    t.tracks[1].items = vec![Item::Clip(aa), Item::Clip(ba), Item::Clip(ca)];
    t.tracks.insert(1, v2);
    t.tracks.push(a2);
    t.markers = vec![Marker { at: s(45), name: "Chorus".into(), color: "blue".into(), extra: Map::new() }];
    validate(&t).unwrap();
    t
}

#[test]
fn render_builds_one_filter_graph() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: Some("C:/Windows/Fonts/segoeui.ttf".into()), semibold: Some("C:/Windows/Fonts/seguisb.ttf".into()), bold: None };
    let t = sample(29.97);
    let g = render::graph(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap();
    let f = &g.filter;
    // 530 frames at 30000/1001 on a black 1920x1080 canvas.
    assert!(f.starts_with("color=c=black:s=1920x1080:r=30000/1001:d=17.684333,format=yuv420p[base]"), "{f}");
    assert!((g.seconds - 530.0 * 1001.0 / 30000.0).abs() < 1e-9);
    // Clip A: seek to its in point, trim to the frame, normalise, place at 0.
    assert_eq!(g.inputs[0], ["-ss", "2.002", "-t", "6.005", "-i", "C:/films/demo\\assets/A.mov"]);
    assert!(f.contains("[0:v]trim=duration=5.005,setpts=PTS-STARTPTS,fps=30000/1001,trim=end_frame=150,scale=1920:1080:force_original_aspect_ratio=decrease,setsar=1,format=yuva420p,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black@0[v1]"), "{f}");
    // A and B are one run: B dissolves in at 135 frames (4.5045 s) for 15 frames (0.5005 s).
    assert!(f.contains("xfade=transition=fade:duration=0.5005:offset=4.5045"), "{f}");
    // C plays at 2x: twice the source per frame, its look from Finish's builder.
    assert!(f.contains("trim=duration=3.003,setpts=PTS-STARTPTS,setpts=PTS/2,fps=30000/1001,trim=end_frame=45"), "{f}");
    assert!(f.contains("colorchannelmixer=rr=1.1892:gg=1.1892:bb=1.1892"), "{f}");
    assert!(f.contains("setpts=PTS-STARTPTS+400["), "{f}");
    assert!(f.contains(":eof_action=pass:enable='between(t,13.346667,14.848167)'"), "{f}");
    // The title is drawn like Finish's Layers, from text files, sliding in.
    assert!(f.contains("drawbox=") && f.contains("color=0x080f26@0.84:t=fill:replace=1"), "{f}");
    assert!(f.contains("drawtext=fontfile='C\\:/Windows/Fonts/seguisb.ttf':textfile="), "{f}");
    assert!(f.contains("expansion=none:fontsize=49:fontcolor=0xf3f6ff"), "{f}");
    assert!(f.contains("fade=t=in:st=0:d=0.4:alpha=1"), "{f}");
    assert!(f.contains("overlay=x=0:y='H*0.04*(1-min(1,max(0,(t-1.001)/0.4)))"), "{f}");
    assert_eq!(g.files.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["Ada Lovelace", "Engineer"]);
    // The logo, scaled, at its place and opacity.
    assert!(f.contains("scale=180:80,setsar=1,format=rgba,colorchannelmixer=aa=0.85"), "{f}");
    assert!(f.contains("overlay=x=1700:y=40:format=yuv420"), "{f}");
    // Sound: trimmed, retimed with atempo, delayed to its place in samples, mixed over silence.
    assert!(f.contains("atempo=2,aresample=48000"), "{f}");
    assert!(f.contains("adelay=delays=640640S:all=1"), "{f}");
    assert!(f.contains("volume=-6dB"), "{f}");
    // The crossfade: A's sound fades out over the overlap, B's fades in.
    assert!(f.contains("afade=t=out:st=4.5045:d=0.5005"), "{f}");
    assert!(f.contains("afade=t=in:st=0:d=0.5005"), "{f}");
    assert!(f.contains("[silence]") && f.contains("amix=inputs=5:duration=first:dropout_transition=0:normalize=0[aout]"), "{f}");
    // Encoded like Finish: H.264 delivery, or a master's codec and depth.
    let out = Path::new("out/timeline-1.mp4");
    let a = render::arguments(&g, Quality::Final, Format::H264, 48000, Path::new("g.txt"), out).join(" ");
    assert!(a.contains("-/filter_complex g.txt -map [vout] -map [aout] -c:v libx264 -preset medium -crf 16 -pix_fmt yuv420p -c:a aac -b:a 320k -ar 48000 -t 17.684333"), "{a}");
    let g10 = render::graph(film, &t, Quality::Final, Format::ProresHq, &media(), &fonts, scratch.path()).unwrap();
    assert!(g10.filter.contains("format=yuva422p10le") && g10.filter.contains("format=yuv422p10"), "{}", g10.filter);
    let a = render::arguments(&g10, Quality::Final, Format::ProresHq, 48000, Path::new("g.txt"), Path::new("o.mov")).join(" ");
    assert!(a.contains("-c:v prores_ks -profile:v 3") && a.contains("-c:a pcm_s24le"), "{a}");
    // The preview: 960 wide, fast, 8-bit; image sizes scale with it.
    let p = render::graph(film, &t, Quality::Preview, Format::ProresHq, &media(), &fonts, scratch.path()).unwrap();
    assert_eq!((p.width, p.height, p.pix_fmt), (960, 540, "yuv420p"));
    assert!(p.filter.contains("scale=90:40") && p.filter.contains("overlay=x=850:y=20"), "{}", p.filter);
    let a = render::arguments(&p, Quality::Preview, Format::ProresHq, 48000, Path::new("g.txt"), Path::new("p.mp4")).join(" ");
    assert!(a.contains("-preset veryfast -crf 23 -pix_fmt yuv420p"), "{a}");
    // A 10-bit source keeps H.264 at 10-bit.
    let mut ten = t.clone();
    if let Item::Clip(c) = &mut ten.tracks[0].items[0] {
        c.source = "assets/ten.mov".into();
    }
    let g = render::graph(film, &ten, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap();
    assert_eq!(g.pix_fmt, "yuv420p10le");
    // Log footage gets the LUT first.
    let mut log = t.clone();
    if let Item::Clip(c) = &mut log.tracks[0].items[0] {
        c.effects.insert("log".into(), json!("slog3_cine"));
    }
    let g = render::graph(film, &log, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap();
    assert!(g.filter.contains("lut3d=file=") && scratch.path().join("slog3-sgamut3cine-to-rec709.cube").is_file());
    // A missing source is named.
    let mut gone = t.clone();
    if let Item::Clip(c) = &mut gone.tracks[0].items[0] {
        c.source = "assets/gone.mov".into();
    }
    let e = render::graph(film, &gone, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap_err();
    assert!(e.detail.contains("assets/gone.mov"), "{e:?}");
    assert_eq!(render::output_for(Path::new("C:/nowhere"), &t, Quality::Final, Format::ProresHq).unwrap(), "out/timeline-1.mov");
    assert!(render::output_for(Path::new("C:/nowhere"), &t, Quality::Preview, Format::H264).unwrap().starts_with("edit/previews/preview-"));
}

/// Every clip on every track (or the first video track) as frames: (track, source, at, in, out, dissolve).
fn frames_of(t: &Timeline, only_v1: bool) -> Vec<(String, String, i64, i64, i64, i64)> {
    let r = t.rate();
    let mut out = Vec::new();
    for (k, track) in t.tracks.iter().enumerate() {
        if only_v1 && k > 0 {
            break;
        }
        for item in &track.items {
            if let Item::Clip(c) = item {
                out.push((track.id.clone(), c.source.clone(), r.frames(c.at), r.frames(c.src_in), r.frames(c.out), c.transition_in.as_ref().map(|t| r.frames(t.duration)).unwrap_or(0)));
            }
        }
    }
    out.sort();
    out
}

fn probed() -> Probed {
    media().into_iter().collect()
}

#[test]
fn otio_round_trips_to_the_frame() {
    let film = Path::new("C:/films/demo");
    for fps in [29.97, 23.976, 30.0] {
        let t = sample(fps);
        let text = interchange::write(film, &t, Kind::Otio, &probed());
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["OTIO_SCHEMA"], "Timeline.1");
        let v1 = &doc["tracks"]["children"][0];
        assert_eq!(v1["kind"], "Video");
        // A, the dissolve centred on the cut, B; the clip's media is an absolute file URL.
        assert_eq!(v1["children"][0]["source_range"]["duration"]["value"], 142.0);
        assert_eq!(v1["children"][1]["OTIO_SCHEMA"], "Transition.1");
        assert_eq!((v1["children"][1]["in_offset"]["value"].as_f64(), v1["children"][1]["out_offset"]["value"].as_f64()), (Some(7.0), Some(8.0)));
        assert_eq!(v1["children"][2]["source_range"]["start_time"]["value"], 37.0);
        assert_eq!(v1["children"][0]["media_reference"]["target_url"], "file:///C:/films/demo/assets/A.mov");
        assert_eq!(v1["children"][0]["source_range"]["start_time"]["rate"].as_f64(), Some(Rate::of(fps).fps()));
        let back = interchange::read_otio(film, &text).unwrap();
        assert_eq!(frames_of(&back, false), frames_of(&t, false), "{fps}");
        // Everything else comes back too: ids, links, effects, titles, images, markers, tracks.
        assert_eq!(back, t, "{fps}");
    }
    // Resolve's shape: Clip.2 with media_references, its own rate, no Reelwright metadata.
    let resolve = r#"{"OTIO_SCHEMA":"Timeline.1","name":"R","global_start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":23.976,"value":86313.0},
      "tracks":{"OTIO_SCHEMA":"Stack.1","children":[{"OTIO_SCHEMA":"Track.1","kind":"Video","name":"Video 1","children":[
        {"OTIO_SCHEMA":"Gap.1","source_range":{"OTIO_SCHEMA":"TimeRange.1","start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":23.976,"value":0},"duration":{"OTIO_SCHEMA":"RationalTime.1","rate":23.976,"value":24}}},
        {"OTIO_SCHEMA":"Clip.2","name":"A","source_range":{"OTIO_SCHEMA":"TimeRange.1","start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":23.976,"value":48},"duration":{"OTIO_SCHEMA":"RationalTime.1","rate":23.976,"value":96}},
         "active_media_reference_key":"DEFAULT_MEDIA","media_references":{"DEFAULT_MEDIA":{"OTIO_SCHEMA":"ExternalReference.1","target_url":"file:///D:/Shoot/A001.mov"}}}]}]}}"#;
    let r = interchange::read_otio(film, resolve).unwrap();
    assert_eq!(r.fps, 23.976);
    assert!(matches!(&r.tracks[0].items[0], Item::Clip(c) if c.source == "D:/Shoot/A001.mov" && r.rate().frames(c.at) == 24 && r.rate().frames(c.src_in) == 48 && r.rate().frames(c.out) == 144));
}

#[test]
fn fcpxml_round_trips_to_the_frame() {
    let film = Path::new("C:/films/demo");
    for fps in [29.97, 23.976, 25.0] {
        let t = sample(fps);
        let text = interchange::write(film, &t, Kind::Fcpxml, &probed());
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">"), "{text}");
        if fps == 29.97 {
            assert!(text.contains("frameDuration=\"1001/30000s\""), "{text}");
            // A ends at the cut (142 frames); the dissolve starts at 135 for 15 frames.
            assert!(text.contains("<asset-clip ref=\"r5\" offset=\"0s\" name=\"A\" start=\"60060/30000s\" duration=\"142142/30000s\""), "{text}");
            assert!(text.contains("<transition name=\"Cross Dissolve\" offset=\"135135/30000s\" duration=\"15015/30000s\">"), "{text}");
            assert!(text.contains("<media-rep kind=\"original-media\" src=\"file:///C:/films/demo/assets/A.mov\"/>"), "{text}");
            assert!(text.contains("lane=\"-2\""), "{text}");
        }
        let back = interchange::read_fcpxml(film, &text).unwrap();
        assert_eq!(frames_of(&back, false), frames_of(&t, false), "{fps}");
        assert_eq!(back.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["V1", "V2", "A1", "A2"]);
        assert_eq!(back, t, "{fps}");
    }
    // Final Cut's own shape: a tcStart, an asset with its own start, the clip's sound inside it, and a connected title.
    let fcp = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.10"><resources>
  <format id="r1" name="FFVideoFormat1080p2398" frameDuration="1001/24000s" width="1920" height="1080"/>
  <asset id="r2" name="A001" start="3600s" duration="240240/24000s" hasVideo="1" hasAudio="1" format="r1"><media-rep kind="original-media" src="file:///D:/Shoot/A001.mov"/></asset>
  <effect id="r3" name="Basic Title" uid=".../Basic Title.moti"/>
</resources><library><event name="E"><project name="P"><sequence format="r1" tcStart="3600s" tcFormat="NDF">
  <spine>
    <gap name="Gap" offset="3600s" start="3600s" duration="24024/24000s"/>
    <asset-clip ref="r2" offset="86424024/24000s" name="A001" start="86448048/24000s" duration="96096/24000s">
      <title ref="r3" lane="1" offset="86472072/24000s" name="Hi" duration="48048/24000s"><text><text-style ref="ts1">Hello</text-style></text></title>
    </asset-clip>
  </spine>
</sequence></project></event></library></fcpxml>"#;
    let r = interchange::read_fcpxml(film, fcp).unwrap();
    let rate = r.rate();
    assert_eq!(r.fps, 23.976);
    let Item::Clip(c) = &r.tracks[0].items[0] else { panic!("{r:?}") };
    assert_eq!((c.source.as_str(), rate.frames(c.at), rate.frames(c.src_in), rate.frames(c.out)), ("D:/Shoot/A001.mov", 24, 48, 144));
    assert!(matches!(&r.tracks[1].items[0], Item::Title(x) if x.text == "Hello" && rate.frames(x.at) == 48 && rate.frames(x.duration) == 48));
    // The clip's own sound is linked on an audio track.
    let Item::Clip(s) = &r.tracks[2].items[0] else { panic!("{r:?}") };
    assert_eq!((s.link.as_deref(), c.link.as_deref()), (Some(c.id.as_str()), Some(s.id.as_str())));
}

#[test]
fn premiere_xml_round_trips_clips_to_the_frame() {
    let film = Path::new("C:/films/demo");
    for fps in [29.97, 23.976] {
        let t = sample(fps);
        let text = interchange::write(film, &t, Kind::Xml, &probed());
        assert!(text.contains("<!DOCTYPE xmeml>\n<xmeml version=\"4\">"), "{text}");
        assert!(text.contains("<pathurl>file://localhost/C%3a/films/demo/assets/A.mov</pathurl>"), "{text}");
        assert!(text.contains(if fps == 29.97 { "<timebase>30</timebase>" } else { "<timebase>24</timebase>" }) && text.contains("<ntsc>TRUE</ntsc>"), "{text}");
        assert!(text.contains("<transitionitem>") && text.contains("<alignment>center</alignment>"), "{text}");
        assert!(text.contains("<linkclipref>"), "{text}");
        let back = interchange::read_xmeml(film, &text).unwrap();
        // Titles and stills are generators Premiere makes itself; every clip comes back to the frame, linked.
        assert_eq!(frames_of(&back, false), frames_of(&t, false), "{fps}");
        let pairs = |t: &Timeline| t.tracks.iter().flat_map(|tr| tr.items.iter()).filter_map(|i| if let Item::Clip(c) = i { c.link.as_ref().map(|l| (c.source.clone(), t.find(l).map(|p| p.at()))) } else { None }).count();
        assert_eq!(pairs(&back), 6);
    }
}

#[test]
fn edl_round_trips_the_first_video_track_to_the_frame() {
    let film = Path::new("C:/films/demo");
    for fps in [29.97, 23.976, 24.0] {
        let t = sample(fps);
        let text = interchange::write(film, &t, Kind::Edl, &probed());
        assert!(text.starts_with("TITLE: demo\nFCM: NON-DROP FRAME\n"), "{text}");
        if fps == 29.97 {
            assert!(text.contains("001  AX       V     C        00:00:02:00 00:00:06:15 00:00:00:00 00:00:04:15\n* FROM CLIP NAME: A.mov\n"), "{text}");
            assert!(text.contains("002  AX       V     C        00:00:06:15 00:00:06:15 00:00:04:15 00:00:04:15\n002  AX       V     D    015 00:00:01:00 00:00:06:00 00:00:04:15 00:00:09:15\n"), "{text}");
            assert!(text.contains("M2   AX       060.0"), "{text}");
            assert!(text.contains("* SOURCE FILE: C:/films/demo/assets/B.mov"), "{text}");
        }
        let back = interchange::read_edl(film, &text, 30.0).unwrap();
        assert_eq!(back.fps, t.fps);
        assert_eq!(frames_of(&back, true), frames_of(&t, true), "{fps}");
    }
    // Drop-frame timecode counts the dropped frames out.
    let r = Rate::of(29.97);
    assert_eq!(super::interchange::tests_tc("00:01:00;02", r), Some(1800));
    assert_eq!(super::interchange::tests_tc("00:10:00;00", r), Some(17982));
}

#[test]
fn import_reads_by_extension_and_keeps_the_edit_before() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let t = sample(29.97);
    save(film, &t, "").unwrap();
    std::fs::create_dir_all(film.join("out")).unwrap();
    for kind in [Kind::Otio, Kind::Fcpxml, Kind::Xml, Kind::Edl] {
        let rel = interchange::export(film, kind, |_| None).unwrap();
        assert!(rel.starts_with("out/") && rel.ends_with(kind.extension()), "{rel}");
        let o = interchange::import(film, &rel).unwrap();
        let back = o.timeline.unwrap();
        assert_eq!(frames_of(&back, true), frames_of(&t, true), "{kind:?}");
        // The saved edit is what came back (an unchanged edit saves nothing new).
        assert_eq!(load(film).unwrap().revision, o.revision);
    }
    // The EDL carries V1 only, so that import changed the edit and the edit before is kept.
    assert!(!versions(film).is_empty());
    assert!(interchange::import(film, "../x.otio").is_err());
}
