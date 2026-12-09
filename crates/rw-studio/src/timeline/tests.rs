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
    // A chat change the Studio reads (or undoes) before the watcher looks is still kept first.
    std::fs::write(film.join(FILE), to_bytes(&chat).unwrap()).unwrap();
    assert_eq!(load(film).unwrap().revision, r3);
    assert_eq!(versions(film).len(), 1);
    assert_eq!(undo(film).unwrap().revision, r1);
    std::fs::write(film.join(FILE), to_bytes(&chat).unwrap()).unwrap();
    assert_eq!(undo(film).unwrap().revision, r1, "undoing an unseen chat change puts back what was there");
    assert!(versions(film).is_empty());
    // A broken file is reported, not overwritten.
    std::fs::write(film.join(FILE), b"{ not json").unwrap();
    assert_eq!(load(film).unwrap_err().kind, "timeline");
}

/// Undo never gets stuck on a version it can't read, the chat's broken writes are never kept as
/// versions, and a save that can't replace the file leaves no Undo step behind.
#[test]
fn undo_steps_over_unreadable_versions_and_failed_saves_keep_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let r1 = save(film, &t, "").unwrap().revision;
    t.markers[0].name = "Bridge".into();
    let r2 = save(film, &t, &r1).unwrap().revision;
    // An unreadable version on top (a torn write, or a hand edit): Undo sets it aside and goes on
    // to the one before.
    std::fs::write(film.join(VERSIONS).join("timeline-2.json"), b"{ torn").unwrap();
    let u = undo(film).unwrap();
    assert_eq!(u.revision, r1);
    assert_eq!(revision_of(&std::fs::read(film.join(FILE)).unwrap()), r1);
    assert!(versions(film).is_empty(), "{:?}", versions(film));
    assert!(undo(film).is_err());
    // The chat writes a broken file (the watcher remembers it), then a good one: only good edits
    // become versions.
    assert_eq!(changed_outside(film), None);
    std::fs::write(film.join(FILE), b"{ half written").unwrap();
    assert!(changed_outside(film).is_some());
    let good = to_bytes(&t).unwrap();
    std::fs::write(film.join(FILE), &good).unwrap();
    assert_eq!(changed_outside(film), Some(r2.clone()));
    let kept: Vec<_> = versions(film).iter().map(|(_, p)| parse(&std::fs::read(p).unwrap()).map(|_| ()).is_ok()).collect();
    assert_eq!(kept, [true], "versions: {:?}", versions(film));
    // A save that can't replace the file (here: read-only; on users' machines OneDrive or an
    // antivirus holding it) fails without leaving a version that would make Undo do nothing.
    #[cfg(windows)]
    {
        let before = versions(film).len();
        let path = film.join(FILE);
        let mut p = std::fs::metadata(&path).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&path, p.clone()).unwrap();
        t.markers[0].name = "Outro".into();
        let e = save(film, &t, &r2);
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        std::fs::set_permissions(&path, p).unwrap();
        assert!(e.is_err(), "the read-only file was replaced");
        assert_eq!(versions(film).len(), before, "a failed save kept a version");
        assert_eq!(revision_of(&std::fs::read(&path).unwrap()), r2);
        assert_eq!(changed_outside(film), None);
    }
}

/// Set by hand (docs/TIMELINE.md): a clip, its linked sound and a title each carry
/// `effects.set_by_hand`. A load and a save through the model keep every list (and the values
/// beside it) as written, a second round trip changes nothing, and Finish's edits still read the
/// clips: the list is not an effect the renderer knows.
#[test]
fn set_by_hand_lists_survive_load_and_save_and_the_clips_still_render() {
    const BY_HAND: &str = r#"{
  "version": 1, "fps": 30, "width": 1920, "height": 1080, "sample_rate": 48000,
  "tracks": [
    { "id": "V1", "kind": "video", "items": [
      { "id": "c1", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 0.0, "speed": 0.5, "link": "c1a",
        "effects": { "exposure": 0.2, "log": "slog3",
                     "color": { "gain": { "r": 0.1, "g": 0, "b": -0.05, "y": 0 }, "curves": { "r": [[0, 0], [0.5, 0.6], [1, 1]] } },
                     "set_by_hand": ["color.curves.r", "color.gain", "exposure", "item.speed"] } }
    ] },
    { "id": "V2", "kind": "video", "items": [
      { "id": "t1", "kind": "title", "text": "Opening day", "at": 1, "duration": 4,
        "effects": { "set_by_hand": ["item.duration", "item.text"] } }
    ] },
    { "id": "A1", "kind": "audio", "items": [
      { "id": "c1a", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 0.0, "speed": 0.5, "link": "c1",
        "effects": { "gain_db": -3, "fade_in": 0.5, "audio": { "cleanup": 1, "deess": 0.4 },
                     "set_by_hand": ["audio.cleanup", "audio.deess", "gain_db", "item.speed"] } }
    ] }
  ]
}"#;
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let path = film.join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, BY_HAND).unwrap();
    let written: Value = serde_json::from_str(BY_HAND).unwrap();
    let item = |v: &Value, track: usize| v["tracks"][track]["items"][0].clone();

    // Load: the model holds each list where the file has it (a clip's effects; a title's extra).
    let opened = load(film).unwrap();
    let t = opened.timeline.clone().unwrap();
    let Item::Clip(pic) = &t.tracks[0].items[0] else { panic!("c1 is a clip") };
    let Item::Title(title) = &t.tracks[1].items[0] else { panic!("t1 is a title") };
    let Item::Clip(snd) = &t.tracks[2].items[0] else { panic!("c1a is a clip") };
    assert_eq!(pic.effects["set_by_hand"], json!(["color.curves.r", "color.gain", "exposure", "item.speed"]));
    assert_eq!(snd.effects["set_by_hand"], json!(["audio.cleanup", "audio.deess", "gain_db", "item.speed"]));
    assert_eq!(title.extra["effects"], json!({ "set_by_hand": ["item.duration", "item.text"] }));

    // Save over the revision it was opened at: every item's effects come back exactly as written.
    let saved = save(film, &t, &opened.revision).unwrap();
    let back: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (track, id) in [(0, "c1"), (1, "t1"), (2, "c1a")] {
        assert_eq!(item(&back, track)["id"], id);
        assert_eq!(item(&back, track)["effects"], item(&written, track)["effects"], "{id}'s effects after a save");
    }
    // The values the lists name are the file's own: speed, the title's text and length.
    assert_eq!((item(&back, 0)["speed"].clone(), item(&back, 2)["speed"].clone()), (json!(0.5), json!(0.5)));
    assert_eq!((item(&back, 1)["text"].clone(), item(&back, 1)["duration"].clone()), (json!("Opening day"), json!(4.0)));

    // A second load and save: the same bytes, no new version.
    let again = load(film).unwrap();
    assert_eq!(again.revision, saved.revision);
    assert_eq!(again.timeline.as_ref(), Some(&t));
    assert_eq!(save(film, again.timeline.as_ref().unwrap(), &again.revision).unwrap().revision, saved.revision);
    assert_eq!(versions(film).len(), 1);

    // Finish's edits read both clips with the list in place, and the list is still there after.
    let e = render::edits("c1", &pic.effects).unwrap();
    assert_eq!((e.exposure, e.log), (0.2, Some(crate::logfootage::Log::Slog3)));
    let a = render::edits("c1a", &snd.effects).unwrap();
    assert_eq!((a.gain_db, a.fade_in), (-3.0, 0.5));
    assert_eq!(pic.effects["set_by_hand"].as_array().map(Vec::len), Some(4));
}

/// Set by hand, kept (docs/TIMELINE.md section 2): when the chat writes the edit itself and
/// changes a value the user set by hand while its path is still listed, the watcher puts the
/// user's value back in the file and says so; a write that also takes the path off the list (the
/// user asked the chat) stays; items with hand-set values that the write took away are named.
/// Undo still takes the chat's whole change back.
#[test]
fn the_watcher_keeps_hand_set_values_the_chat_changed_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let path = film.join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{ "version": 1, "fps": 30, "tracks": [
  { "id": "V1", "kind": "video", "items": [
    { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0, "speed": 1, "link": "c1a",
      "effects": { "exposure": 0.4, "warmth": 0.1, "set_by_hand": ["exposure", "item.speed"] } } ] },
  { "id": "V2", "kind": "video", "items": [
    { "id": "t1", "kind": "title", "text": "Opening day", "at": 0, "duration": 3, "effects": { "set_by_hand": ["item.text"] } } ] },
  { "id": "A1", "kind": "audio", "items": [
    { "id": "c1a", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0, "link": "c1",
      "effects": { "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup"] } } ] } ] }"#,
    )
    .unwrap();
    let opened = load(film).unwrap();
    let user = opened.timeline.unwrap();
    let json = |b: &[u8]| -> Value { serde_json::from_slice(b).unwrap() };
    let on_disk = || json(&std::fs::read(&path).unwrap());
    let chat_writes = |f: &dyn Fn(&mut Value)| {
        let mut v = on_disk();
        f(&mut v);
        std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    };

    // 1. The chat makes the sound "clean" and warmer, slows the clip down and retitles: cleanup,
    // speed and the title's text were the user's, so they come back; warmth wasn't, so it stays.
    chat_writes(&|v| {
        v["tracks"][0]["items"][0]["speed"] = json!(0.5);
        v["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.5);
        v["tracks"][1]["items"][0]["text"] = json!("Grand opening");
        v["tracks"][2]["items"][0]["effects"]["audio"]["cleanup"] = json!(0.35);
    });
    let o = outside_change(film).expect("the chat's write is seen");
    let kept: Vec<(&str, &str, Value)> = o.by_hand.kept.iter().map(|k| (k.item.as_str(), k.field.as_str(), k.value.clone())).collect();
    // A clip and its linked sound are one clip: their values are reported together.
    assert_eq!(kept, vec![("c1", "item.speed", json!(1.0)), ("c1a", "audio.cleanup", json!(1)), ("t1", "item.text", json!("Opening day"))]);
    assert!(o.by_hand.replaced.is_empty());
    let now = on_disk();
    assert_eq!(now["tracks"][0]["items"][0]["speed"], json!(1.0));
    assert_eq!(now["tracks"][1]["items"][0]["text"], json!("Opening day"));
    assert_eq!(now["tracks"][2]["items"][0]["effects"]["audio"]["cleanup"], json!(1));
    assert_eq!(now["tracks"][0]["items"][0]["effects"]["warmth"], json!(0.5), "the chat's own setting stays");
    assert_eq!(now["tracks"][2]["items"][0]["effects"]["set_by_hand"], json!(["audio.cleanup"]));
    assert_eq!(o.revision, revision_of(&std::fs::read(&path).unwrap()), "the revision is the file as put back");
    // The app's own write is not an outside change, and a save over that revision works.
    assert_eq!(outside_change(film), None);
    assert!(save(film, &parse(&std::fs::read(&path).unwrap()).unwrap(), &o.revision).is_ok());
    // Undo takes the chat's change back to the user's edit.
    assert_eq!(undo(film).unwrap().timeline.unwrap(), user);
    assert!(undo(film).is_err(), "one Undo step for the chat's write and the app's putting back");
    assert_eq!(outside_change(film), None);

    // 2. The user asked the chat for less cleanup: it changed the value and took the path off the
    // list, so the write stays as it is. The release is said, quietly: the app can't tell it from a
    // chat that rewrote the edit without the list.
    chat_writes(&|v| {
        let fx = &mut v["tracks"][2]["items"][0]["effects"];
        fx["audio"]["cleanup"] = json!(0.5);
        fx.as_object_mut().unwrap().remove("set_by_hand");
    });
    let written = std::fs::read(&path).unwrap();
    let o = outside_change(film).expect("seen");
    assert!(o.by_hand.kept.is_empty() && o.by_hand.not_kept.is_empty() && o.by_hand.replaced.is_empty(), "{:?}", o.by_hand);
    assert_eq!(o.by_hand.released, vec![byhand::Released { item: "c1a".into(), field: "audio.cleanup".into(), value: json!(1), changed: true }]);
    assert_eq!(std::fs::read(&path).unwrap(), written, "the chat's write is left as it is");

    // 3. The chat makes the edit anew: the clip and the title with hand-set values go. Nothing is
    // put back into the new edit; both are named, and Undo brings them back.
    let before = std::fs::read(&path).unwrap();
    chat_writes(&|v| {
        v["tracks"][0]["items"] = json!([{ "id": "n1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 2, "at": 0 }]);
        v["tracks"][1]["items"] = json!([]);
    });
    let written = std::fs::read(&path).unwrap();
    let o = outside_change(film).expect("seen");
    let gone: Vec<(&str, &str, Vec<String>)> = o.by_hand.replaced.iter().map(|r| (r.item.as_str(), r.kind.as_str(), r.fields.clone())).collect();
    assert_eq!(gone, vec![("c1", "clip", vec!["exposure".to_owned(), "item.speed".to_owned()]), ("t1", "title", vec!["item.text".to_owned()])]);
    assert!(o.by_hand.kept.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), written);
    undo(film).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before, "Undo brings the items back");
}

/// For a test: something that happens while the app is writing a film's edit, after its
/// temporary file is written and before it replaces the edit (the chat writing again, say).
pub(super) static WHILE_WRITING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Meanwhile>>> =
    std::sync::LazyLock::new(Default::default);
pub(super) type Meanwhile = Box<dyn FnOnce() + Send>;

/// The film the by-hand review cases start from (te-byhand-fixes): c1 slowed to 0.5x by hand (in
/// 0, out 2, so 4 s long), c2 right after it at 4 s with Exposure and Clean up set by hand.
mod by_hand_cases {
    use super::*;

    fn base() -> Value {
        json!({ "version": 1, "fps": 30, "tracks": [
            { "id": "V1", "kind": "video", "items": [
                { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 2, "at": 0, "speed": 0.5,
                  "effects": { "set_by_hand": ["item.speed"] } },
                { "id": "c2", "kind": "clip", "source": "assets/B.mov", "in": 0, "out": 3, "at": 4,
                  "effects": { "exposure": 0.2, "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup", "exposure"] } } ] } ] })
    }
    struct Film(tempfile::TempDir);
    impl Film {
        fn new(edit: &Value) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(FILE);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_vec_pretty(edit).unwrap()).unwrap();
            load(dir.path()).unwrap();
            Self(dir)
        }
        fn dir(&self) -> &Path {
            self.0.path()
        }
        fn disk(&self) -> Value {
            serde_json::from_slice(&std::fs::read(self.dir().join(FILE)).unwrap()).unwrap()
        }
        /// The chat writes the file, a little later than the last write, as a chat's tool does.
        fn chat_writes(&self, bytes: &[u8]) {
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::write(self.dir().join(FILE), bytes).unwrap();
        }
        /// The chat changes the edit as it last read it (`from`, or the file now).
        fn chat_edits(&self, from: Option<&[u8]>, f: impl Fn(&mut Value)) {
            let mut v = from.map_or_else(|| self.disk(), |b| serde_json::from_slice(b).unwrap());
            f(&mut v);
            self.chat_writes(&serde_json::to_vec_pretty(&v).unwrap());
        }
    }
    fn item(v: &Value, i: usize) -> &Value {
        &v["tracks"][0]["items"][i]
    }

    /// Finding 1. The chat speeds c1 up to 1x and closes the gap (c2 moves up to 2 s), and sets
    /// c2's Clean up. Putting 0.5x back would make c1 overlap c2, so it can't be kept; c2's Clean up
    /// has nothing to do with that and is put back, and the user is told about both.
    #[test]
    fn a_put_back_that_would_break_the_edit_leaves_the_others_and_is_said() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| {
            v["tracks"][0]["items"][0]["speed"] = json!(1.0);
            v["tracks"][0]["items"][1]["at"] = json!(2.0);
            v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35);
        });
        let o = outside_change(f.dir()).expect("seen");
        let now = f.disk();
        assert_eq!(item(&now, 1)["effects"]["audio"]["cleanup"], json!(1), "c2's Clean up is put back");
        assert_eq!(item(&now, 0)["speed"], json!(1.0), "c1's speed stays the chat's: the edit would break");
        assert_eq!(item(&now, 1)["at"], json!(2.0));
        assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "audio.cleanup"), "{:?}", o.by_hand);
        assert!(!o.by_hand.kept.iter().any(|k| k.field == "item.speed"), "{:?}", o.by_hand);
        let [nk] = o.by_hand.not_kept.as_slice() else { panic!("{:?}", o.by_hand) };
        assert_eq!((nk.item.as_str(), nk.field.as_str(), &nk.value), ("c1", "item.speed", &json!(0.5)));
        assert!(nk.why.contains("overlaps"), "{}", nk.why);
    }

    /// Finding 2. The watcher sees a write it can't read (torn, or bad JSON the chat fixes a moment
    /// later), then a good one that changes c2's Clean up: compared with the last edit it could
    /// read, the Clean up is put back.
    #[test]
    fn an_unreadable_write_seen_in_between_leaves_the_protection_on() {
        let f = Film::new(&base());
        let good = std::fs::read(f.dir().join(FILE)).unwrap();
        f.chat_writes(&good[..good.len() / 2]);
        let torn = outside_change(f.dir()).expect("the torn write is seen");
        assert!(torn.by_hand.kept.is_empty());
        f.chat_edits(Some(&good), |v| v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35));
        let o = outside_change(f.dir()).expect("seen");
        assert_eq!(item(&f.disk(), 1)["effects"]["audio"]["cleanup"], json!(1), "{:?}", o.by_hand);
        assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "audio.cleanup"));
    }

    /// Finding 3. The chat rebuilds the edit with the same ids and leaves the list out. That reads
    /// as the user releasing both values, which the app can't tell from a real release, so it says
    /// so instead of staying silent.
    #[test]
    fn a_same_id_rewrite_without_the_list_is_said() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"] = json!({ "exposure": 0.0, "audio": { "cleanup": 0.35 } }));
        let o = outside_change(f.dir()).expect("seen");
        assert!(!o.by_hand.is_empty(), "two values set by hand went, unsaid");
        let released: Vec<(&str, &str, &Value, bool)> = o.by_hand.released.iter().map(|r| (r.item.as_str(), r.field.as_str(), &r.value, r.changed)).collect();
        assert_eq!(released, vec![("c2", "audio.cleanup", &json!(1), true), ("c2", "exposure", &json!(0.2), true)]);
        assert_eq!(item(&f.disk(), 1)["effects"]["audio"]["cleanup"], json!(0.35), "a release isn't put back");
    }

    /// Finding 4. The user sets c2's Clean up in the Mixer while the chat works from the edit it
    /// read before; its write leaves out the path the app just listed.
    #[test]
    fn a_write_from_an_older_read_is_said() {
        let mut b = base();
        b["tracks"][0]["items"][1]["effects"] = json!({ "audio": { "cleanup": 0.5 } });
        let f = Film::new(&b);
        let chat_read = std::fs::read(f.dir().join(FILE)).unwrap();
        let opened = load(f.dir()).unwrap();
        let mut user = f.disk();
        user["tracks"][0]["items"][1]["effects"] = json!({ "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup"] });
        save(f.dir(), &parse(&serde_json::to_vec(&user).unwrap()).unwrap(), &opened.revision).unwrap();
        f.chat_edits(Some(&chat_read), |v| v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35));
        let o = outside_change(f.dir()).expect("seen");
        assert!(!o.by_hand.is_empty(), "the Clean up the user set a moment ago went, unsaid");
        let released: Vec<(&str, &str, &Value)> = o.by_hand.released.iter().map(|r| (r.item.as_str(), r.field.as_str(), &r.value)).collect();
        assert_eq!(released, vec![("c2", "audio.cleanup", &json!(1))]);
    }

    /// Finding 5. The chat writes again while the app is writing its put-back: the app's copy
    /// mustn't replace the chat's newer write. The next look puts the value back into that one.
    #[test]
    fn a_chat_write_during_the_put_back_is_not_overwritten() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35));
        let mut newer = f.disk();
        newer["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35);
        newer["tracks"][0]["items"][1]["effects"]["warmth"] = json!(0.7);
        let path = f.dir().join(FILE);
        WHILE_WRITING.lock().unwrap().insert(f.dir().to_path_buf(), Box::new(move || std::fs::write(&path, serde_json::to_vec_pretty(&newer).unwrap()).unwrap()));
        let _ = outside_change(f.dir());
        assert_eq!(item(&f.disk(), 1)["effects"]["warmth"], json!(0.7), "the chat's newer write was replaced");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let _ = outside_change(f.dir());
        let now = f.disk();
        assert_eq!(item(&now, 1)["effects"]["warmth"], json!(0.7));
        assert_eq!(item(&now, 1)["effects"]["audio"]["cleanup"], json!(1), "put back into the newer write");
    }

    /// The user's speed and the `out` it trimmed are one change (both listed). The chat sets 1x with
    /// its end at 3 s and moves c2 up to 3 s. Both can't come back (4 s at 0.5x would overlap c2),
    /// so neither does, with one reason: the clip is never half the user's and half the chat's (1x
    /// to 2 s, a second's gap before c2 that neither made).
    #[test]
    fn a_speed_and_its_trimmed_out_are_not_split() {
        let mut b = base();
        b["tracks"][0]["items"][0]["effects"]["set_by_hand"] = json!(["item.out", "item.speed"]);
        let f = Film::new(&b);
        f.chat_edits(None, |v| {
            v["tracks"][0]["items"][0]["speed"] = json!(1.0);
            v["tracks"][0]["items"][0]["out"] = json!(3.0);
            v["tracks"][0]["items"][1]["at"] = json!(3.0);
        });
        let o = outside_change(f.dir()).expect("seen");
        let now = f.disk();
        let c1 = (item(&now, 0)["speed"].as_f64(), item(&now, 0)["out"].as_f64());
        assert_eq!(c1, (Some(1.0), Some(3.0)), "c1 is neither the chat's nor the user's: {:?}", o.by_hand);
        let mut fields: Vec<_> = o.by_hand.not_kept.iter().map(|k| (k.item.as_str(), k.field.as_str(), k.value.as_f64())).collect();
        fields.sort_by(|a, b| a.1.cmp(b.1));
        assert_eq!(fields, [("c1", "item.out", Some(2.0)), ("c1", "item.speed", Some(0.5))], "{:?}", o.by_hand);
        assert_eq!(o.by_hand.not_kept[0].why, o.by_hand.not_kept[1].why, "one reason");
        assert!(o.by_hand.kept.is_empty(), "{:?}", o.by_hand);
    }

    /// A clip and its linked sound are one clip, and Edit's Speed sets both. The user's speed (and
    /// the end it trimmed) could go back on the sound's track, where nothing follows, but not on the
    /// picture's: neither half goes back, so the picture and its sound keep one speed.
    #[test]
    fn a_linked_clip_s_speed_goes_back_on_both_halves_or_neither() {
        let hand = json!({ "set_by_hand": ["item.out", "item.speed"] });
        let b = json!({ "version": 1, "fps": 30, "tracks": [
            { "id": "V1", "kind": "video", "items": [
                { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 2, "at": 0, "speed": 0.5, "link": "s1", "effects": hand },
                { "id": "c2", "kind": "clip", "source": "assets/B.mov", "in": 0, "out": 3, "at": 4 } ] },
            { "id": "A1", "kind": "audio", "items": [
                { "id": "s1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 2, "at": 0, "speed": 0.5, "link": "c1", "effects": hand } ] } ] });
        let f = Film::new(&b);
        f.chat_edits(None, |v| {
            for t in [0, 1] {
                v["tracks"][t]["items"][0]["speed"] = json!(1.0);
                v["tracks"][t]["items"][0]["out"] = json!(3.0);
            }
            v["tracks"][0]["items"][1]["at"] = json!(3.0);
        });
        let o = outside_change(f.dir()).expect("seen");
        let now = f.disk();
        let half = |t: usize| (now["tracks"][t]["items"][0]["speed"].as_f64(), now["tracks"][t]["items"][0]["out"].as_f64());
        assert_eq!((half(0), half(1)), ((Some(1.0), Some(3.0)), (Some(1.0), Some(3.0))), "picture, then sound: {:?}", o.by_hand);
        assert_eq!(o.by_hand.not_kept.len(), 4, "{:?}", o.by_hand);
        assert!(o.by_hand.kept.is_empty(), "{:?}", o.by_hand);
    }

    /// The reason a value couldn't go back names clips the way the docks do, by file and where they
    /// start on the edit, not by the ids the docks never show; the chat's own reason keeps the ids.
    #[test]
    fn a_reason_names_clips_as_the_docks_do() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| {
            v["tracks"][0]["items"][0]["speed"] = json!(1.0);
            v["tracks"][0]["items"][1]["at"] = json!(3.0);
        });
        let o = outside_change(f.dir()).expect("seen");
        let [nk] = o.by_hand.not_kept.as_slice() else { panic!("{:?}", o.by_hand) };
        assert_eq!(nk.why, "On track V1, B.mov at 00:00:03:00 overlaps A.mov at 00:00:00:00 by 1.00 s; items on a track only overlap inside a transition.");
        let mut edit = f.disk();
        edit["tracks"][0]["items"][0]["speed"] = json!(0.5);
        let e = validate(&serde_json::from_value(edit).unwrap()).unwrap_err();
        assert!(e.detail.contains("c2 overlaps c1"), "{}", e.detail);
    }

    /// Control: the user's speed and the `out` it trimmed are listed together (the inspector lists
    /// both); the chat sets 1x and raises `out` to keep the length. Both come back together.
    #[test]
    fn a_speed_and_its_trimmed_out_come_back_together() {
        let mut b = base();
        b["tracks"][0]["items"][0]["effects"]["set_by_hand"] = json!(["item.out", "item.speed"]);
        let f = Film::new(&b);
        f.chat_edits(None, |v| {
            v["tracks"][0]["items"][0]["speed"] = json!(1.0);
            v["tracks"][0]["items"][0]["out"] = json!(4.0);
        });
        let o = outside_change(f.dir()).expect("seen");
        let now = f.disk();
        assert_eq!((item(&now, 0)["speed"].as_f64(), item(&now, 0)["out"].as_f64()), (Some(0.5), Some(2.0)), "{:?}", o.by_hand);
    }

    /// Control: a released path stays the chat's, a listed one comes back, and one Undo lands on
    /// the edit from before the chat's write.
    #[test]
    fn a_release_and_a_put_back_in_one_write_then_one_undo() {
        let f = Film::new(&base());
        let before = f.disk();
        f.chat_edits(None, |v| {
            let e = &mut v["tracks"][0]["items"][1]["effects"];
            e["exposure"] = json!(0.6);
            e["set_by_hand"] = json!(["audio.cleanup"]);
            e["audio"]["cleanup"] = json!(0.35);
        });
        outside_change(f.dir()).expect("seen");
        let now = f.disk();
        assert_eq!(item(&now, 1)["effects"]["exposure"], json!(0.6));
        assert_eq!(item(&now, 1)["effects"]["audio"]["cleanup"], json!(1));
        let back = undo(f.dir()).unwrap();
        assert_eq!(serde_json::to_value(back.timeline.unwrap()).unwrap(), serde_json::to_value(parse(&serde_json::to_vec(&before).unwrap()).unwrap()).unwrap());
        assert!(undo(f.dir()).is_err(), "one Undo step, not two");
    }

    /// Control: two chat writes between looks are both compared with the edit from before them.
    #[test]
    fn two_writes_between_looks_compare_with_the_edit_before_both() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["warmth"] = json!(0.3));
        let o = outside_change(f.dir()).expect("seen");
        let now = f.disk();
        assert_eq!(item(&now, 1)["effects"]["exposure"], json!(0.2), "{:?}", o.by_hand);
        assert_eq!(item(&now, 1)["effects"]["warmth"], json!(0.3));
    }
}

/// A chat that saves its own copy of the edit in edit/.versions before it writes (a real Codex
/// film chat did) leaves one Undo step, not two: the watcher doesn't keep the same edit again.
#[test]
fn a_chat_that_keeps_its_own_copy_of_the_edit_leaves_one_undo_step() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let path = film.join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, SAMPLE).unwrap();
    load(film).unwrap();
    let user = std::fs::read(&path).unwrap();
    std::fs::create_dir_all(versions_dir(film)).unwrap();
    std::fs::write(versions_dir(film).join("timeline-1.json"), &user).unwrap();
    let mut v: Value = serde_json::from_slice(&user).unwrap();
    v["fps"] = json!(25);
    std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    assert!(outside_change(film).is_some());
    assert_eq!(versions(film).len(), 1, "the same edit was kept twice");
    undo(film).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), user, "Undo didn't land on the edit before the chat's");
    assert!(undo(film).is_err(), "a second Undo found the same edit again");
}

/// docs/SETTINGS.md, the film chat's reference for every setting: each control the docks pin
/// (app/src/state/byhand.ts: SPOTS and the Edit inspector's fields) has an entry; each entry is a
/// field the files really have (Finish's `Edits` for effects paths, a clip, title or picture for
/// `item.` paths, the edit for its top); and every setting Finish's `Edits` has is in it.
#[test]
fn the_settings_reference_covers_every_control_and_names_real_fields() {
    const DOC: &str = include_str!("../../../../docs/SETTINGS.md");
    const UI: &str = include_str!("../../../../app/src/state/byhand.ts");
    // The reference's entries, by table: a row's first cell is the path in backticks.
    let mut section = "";
    let mut entries: Vec<(&str, &str)> = vec![];
    for line in DOC.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            section = h;
        } else if let Some(path) = line.strip_prefix("| `").and_then(|r| r.split_once('`')).map(|(p, _)| p) {
            entries.push((section, path));
        }
    }
    let documented: HashSet<&str> = entries.iter().map(|(_, p)| *p).collect();
    assert!(entries.len() > 50, "only {} entries read from SETTINGS.md", entries.len());

    // 1. Every control the docks know by path has an entry.
    let mut ui: Vec<String> = vec![];
    for (open, close) in [("at(\"", "\""), ("\"item.", "\":")] {
        for piece in UI.split(open).skip(1) {
            if let Some((p, _)) = piece.split_once(close) {
                ui.push(if open.starts_with("\"item") { format!("item.{p}") } else { p.to_owned() });
            }
        }
    }
    assert!(ui.len() > 40, "only {} controls read from byhand.ts: {ui:?}", ui.len());
    let missing: Vec<&String> = ui.iter().filter(|p| !documented.contains(p.as_str())).collect();
    assert!(missing.is_empty(), "controls with no entry in docs/SETTINGS.md: {missing:?}");

    // 2. Every entry is a real field: what each kind of thing has when written out.
    let edits = serde_json::to_value(crate::finish::Edits::default()).unwrap();
    let items: Vec<Value> = [
        r#"{ "id": "c", "kind": "clip", "source": "assets/a.mov", "in": 0, "out": 1, "at": 0 }"#,
        r#"{ "id": "t", "kind": "title", "text": "T", "at": 0, "duration": 1 }"#,
        r#"{ "id": "i", "kind": "image", "source": "assets/a.png", "at": 0, "duration": 1, "x": 0, "y": 0, "w": 1, "h": 1 }"#,
    ]
    .iter()
    .map(|j| serde_json::to_value(serde_json::from_str::<Item>(j).unwrap()).unwrap())
    .collect();
    let edit = serde_json::to_value(parse(SAMPLE.as_bytes()).unwrap()).unwrap();
    let has = |v: &Value, path: &str| path.split('.').try_fold(v, |v, k| v.get(k)).is_some();
    let mut unreal = vec![];
    for (section, path) in &entries {
        let real = if let Some(own) = path.strip_prefix("item.") {
            items.iter().any(|i| has(i, own))
        } else if section.starts_with("The edit as a whole") {
            has(&edit, path)
        } else {
            has(&edits, path)
        };
        if !real {
            unreal.push(format!("{section}: {path}"));
        }
    }
    assert!(unreal.is_empty(), "entries in docs/SETTINGS.md that no file has: {unreal:?}");

    // 3. Every setting in Finish's Edits is in the reference (a group, like `color`, by its parts).
    fn leaves(v: &Value, at: String, documented: &HashSet<&str>, out: &mut Vec<String>) {
        if documented.contains(at.as_str()) {
            return;
        }
        match v.as_object() {
            Some(o) if !o.is_empty() => {
                for (k, v) in o {
                    leaves(v, if at.is_empty() { k.clone() } else { format!("{at}.{k}") }, documented, out);
                }
            }
            _ => out.push(at),
        }
    }
    let mut undocumented = vec![];
    leaves(&edits, String::new(), &documented, &mut undocumented);
    assert!(undocumented.is_empty(), "settings in finish::Edits with no entry in docs/SETTINGS.md: {undocumented:?}");

    // 4. The choices it lists are the ones the files take: each of `format`'s and `log`'s.
    for (key, n) in [("format", 5), ("log", 3)] {
        let row = DOC.lines().find(|l| l.starts_with(&format!("| `{key}` |"))).unwrap_or_else(|| panic!("no {key} row"));
        let choices: Vec<&str> = row.split('|').nth(3).unwrap().split('`').skip(1).step_by(2).collect();
        assert_eq!(choices.len(), n, "{key}: {choices:?}");
        let bad: Vec<&&str> = choices.iter().filter(|c| serde_json::from_value::<crate::finish::Edits>(json!({ key: serde_json::from_str::<Value>(c).unwrap() })).is_err()).collect();
        assert!(bad.is_empty(), "{key} choices Finish's Edits refuse: {bad:?}");
    }
    // 5. And the docks' own choices: each format Finish's Save as offers (state/finish.ts).
    const FINISH_UI: &str = include_str!("../../../../app/src/state/finish.ts");
    let union = FINISH_UI.split("export type Format = ").nth(1).and_then(|r| r.split_once(';')).map(|(u, _)| u).expect("the Format type in finish.ts");
    let offered: Vec<&str> = union.split('|').map(str::trim).collect();
    assert_eq!(offered.len(), 5, "{offered:?}");
    let refused: Vec<&&str> = offered.iter().filter(|f| serde_json::from_str::<Format>(f).is_err()).collect();
    assert!(refused.is_empty(), "formats Save as offers that finish::Format refuses: {refused:?}");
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
            "shot-2.mp4" => Media { seconds: 3.0, width: 1280, height: 720, fps: Some(23.976), video: true, audio: false, ..Default::default() },
            _ => Media { seconds: 2.5, width: 1280, height: 720, fps: Some(23.976), video: true, audio: true, ..Default::default() },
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

/// A new edit's audio tracks are named by what is on them (docs/TIMELINE.md section 3), so a
/// stems export finds dialogue, music and effects; ids stay A1, A2, ...
#[test]
fn new_edits_name_audio_tracks_by_what_is_on_them() {
    let tracks = |t: &Timeline| t.tracks.iter().map(|tr| format!("{} {}", tr.id, tr.name)).collect::<Vec<_>>();
    let placed = |t: &Timeline| {
        let mut out = Vec::new();
        for tr in t.tracks.iter().filter(|tr| tr.id != "V1") {
            for i in &tr.items {
                if let Item::Clip(c) = i {
                    out.push(format!("{} {} {}", tr.id, c.source, c.at));
                }
            }
        }
        out
    };
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let seconds = [("A.mov", 4.0), ("bed.wav", 20.0), ("hit.wav", 2.0), ("vocals.wav", 8.0), ("door.wav", 1.0), ("song.wav", 10.0), ("voice.wav", 3.0)];
    for f in ["out/shot-1.mp4", "assets/A.mov", "assets/bed.wav", "assets/effects/hit.wav", "assets/music/vocals.wav", "assets/sfx/door.wav", "assets/song.wav", "assets/voice.wav"] {
        std::fs::create_dir_all(film.join(f).parent().unwrap()).unwrap();
        std::fs::write(film.join(f), b"x").unwrap();
    }
    let probe = |p: &Path| -> Option<Media> {
        let name = p.file_name()?.to_str()?;
        let video = name.ends_with(".mov") || name.ends_with(".mp4");
        let seconds = seconds.iter().find(|(n, _)| *n == name).map_or(2.0, |(_, s)| *s);
        Some(Media { seconds, width: 1280, height: 720, fps: Some(25.0), video, audio: true, ..Default::default() })
    };
    // From the chat's clips: their own sound is dialogue.
    let t = starting(film, Start::Clips, probe);
    assert_eq!(tracks(&t), ["V1 V1", "A1 Dialogue"]);
    assert_eq!(placed(&t), ["A1 out/shot-1.mp4 0"]);
    validate(&t).unwrap();
    // From the assets, before they are indexed: audio files are music, unless they are in an
    // effects or sfx folder.
    let t = starting(film, Start::Assets, probe);
    assert_eq!(tracks(&t), ["V1 V1", "A1 Dialogue", "A2 Music", "A3 Effects"]);
    validate(&t).unwrap();
    // Once the index has heard speech in a file, it is dialogue; the music folder stays music
    // (sung words); a transcript that failed says nothing. Every file keeps its place: one after
    // another in name order, as before.
    let row = |file: &str, status: &str, words: Value| json!({ "file": file, "kind": "audio", "transcript": { "status": status, "language": "en-US", "words": words } });
    let said = json!([{ "text": "Hello", "start_ms": 100, "end_ms": 400 }]);
    let index = json!({ "version": 1, "assets": [
        row("assets/voice.wav", "ready", said.clone()),
        row("assets/music/vocals.wav", "ready", said.clone()),
        row("assets/song.wav", "no_speech", json!([])),
        row("assets/bed.wav", "unavailable", json!([])),
        row("assets/sfx/door.wav", "ready", said),
    ] });
    std::fs::write(film.join("asset-index.json"), index.to_string()).unwrap();
    let t = starting(film, Start::Assets, probe);
    assert_eq!(tracks(&t), ["V1 V1", "A1 Dialogue", "A2 Dialogue", "A3 Music", "A4 Effects"]);
    assert_eq!(
        placed(&t),
        [
            "A1 assets/A.mov 0",
            "A2 assets/voice.wav 41",
            "A3 assets/bed.wav 0",
            "A3 assets/music/vocals.wav 22",
            "A3 assets/song.wav 31",
            "A4 assets/effects/hit.wav 20",
            "A4 assets/sfx/door.wav 30",
        ]
    );
    validate(&t).unwrap();
    // One song is one Music track, as before (same id, same place).
    std::fs::remove_dir_all(film.join("assets")).unwrap();
    std::fs::create_dir_all(film.join("assets")).unwrap();
    std::fs::write(film.join("assets/song.wav"), b"x").unwrap();
    let t = starting(film, Start::Assets, probe);
    assert_eq!(tracks(&t), ["V1 V1", "A1 Dialogue", "A2 Music"]);
    assert_eq!(placed(&t), ["A2 assets/song.wav 0"]);
    // Effects alone are one Effects track, also A2.
    std::fs::remove_file(film.join("assets/song.wav")).unwrap();
    std::fs::create_dir_all(film.join("assets/sfx")).unwrap();
    std::fs::write(film.join("assets/sfx/door.wav"), b"x").unwrap();
    let t = starting(film, Start::Assets, probe);
    assert_eq!(tracks(&t), ["V1 V1", "A1 Dialogue", "A2 Effects"]);
    assert_eq!(placed(&t), ["A2 assets/sfx/door.wav 0"]);
    validate(&t).unwrap();
    // An empty edit has nothing on its tracks to name them by.
    assert_eq!(tracks(&starting(film, Start::Empty, probe)), ["V1 V1", "A1 A1"]);
}

#[test]
fn reads_ffmpegs_description_of_a_source() {
    let text = "Input #0, mov,mp4\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High 4:2:2) (avc1 / 0x31637661), yuv422p10le(tv, bt709, progressive), 3840x2160 [SAR 1:1 DAR 16:9], 45000 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo, fltp, 320 kb/s\n";
    assert_eq!(parse_media(text), Media { seconds: 62.5, width: 3840, height: 2160, fps: Some(29.97), video: true, audio: true, pix_fmt: Some("yuv422p10le".into()), start: 0.0, timecode: None });
    // An MPEG-TS's timestamps start later: in points count from there.
    assert_eq!(parse_media("  Duration: 00:00:30.03, start: 1.400000, bitrate: 9 kb/s\n").start, 1.4);
    let mp3 = "  Duration: 00:00:10.00, start: 0\n  Stream #0:0: Audio: mp3, 44100 Hz\n  Stream #0:1: Video: mjpeg (Baseline), yuvj420p(pc), 500x500, 90k tbr (attached pic)\n";
    let m = parse_media(mp3);
    assert!(m.audio && !m.video);
}

/// ffmpeg prints rates to two decimals (23.976 as "23.98", 47.952 as "47.95"); each is read as
/// the NTSC rate it stands for, whether it comes as fps or only as tbr.
#[test]
fn reads_ffmpegs_two_decimal_rates_as_ntsc() {
    let cases = [("23.98", 24000, 1001, 23.976), ("29.97", 30000, 1001, 29.97), ("59.94", 60000, 1001, 59.94), ("47.95", 48000, 1001, 47.952), ("119.88", 120000, 1001, 119.88), ("25", 25, 1, 25.0), ("24", 24, 1, 24.0), ("12.50", 25, 2, 12.5)];
    for (printed, num, den, label) in cases {
        for unit in ["fps", "tbr"] {
            let text = format!("  Duration: 00:00:10.00, start: 0.000000, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 8000 kb/s, {printed} {unit}, 90k tbn (default)\n");
            let fps = parse_media(&text).fps.unwrap();
            let r = Rate::of(fps);
            assert_eq!((r.num, r.den, r.label(), fps), (num, den, label, label), "\"{printed} {unit}\"");
        }
    }
    // A new edit from 23.976 footage is a 23.976 edit.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    std::fs::write(dir.path().join("out/a.mp4"), b"x").unwrap();
    let t = starting(dir.path(), Start::Clips, |_| Some(Media { seconds: 2.0, width: 1920, height: 1080, fps: Some(23.98), video: true, ..Default::default() }));
    assert_eq!((t.fps, t.rate()), (23.976, Rate { num: 24000, den: 1001 }));
}

fn media() -> HashMap<String, Media> {
    let v = Media { seconds: 60.0, width: 1920, height: 1080, fps: Some(29.97), video: true, audio: true, pix_fmt: Some("yuv420p".into()), start: 0.0, timecode: None };
    let mut m = HashMap::new();
    for s in ["assets/A.mov", "assets/B.mov", "assets/C.mov"] {
        m.insert(s.to_owned(), v.clone());
    }
    // B's timestamps start at 1.4 s, as an MPEG-TS's do.
    m.insert("assets/B.mov".into(), Media { start: 1.4, ..v.clone() });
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

/// 0.8.0: a clip's color, sound and motion effects reach the render with what
/// `finish::prepare` found for it, on the source's frames, and Finish's speed never doubles the
/// clip's own.
#[test]
fn clip_effects_render_with_what_prepare_found() {
    use crate::effects::Ready;
    let e = render::edits("c1", json!({ "color": { "lut": "assets/Film.cube" }, "audio": { "cleanup": 0.4 }, "motion": { "stabilize": 0.5, "speed": 2.0, "smooth": true } }).as_object().unwrap()).unwrap();
    assert_eq!((e.color.lut.as_deref(), e.audio.cleanup, e.motion.stabilize), (Some("assets/Film.cube"), 0.4, 0.5));
    assert_eq!((e.motion.speed, e.motion.smooth), (1.0, false));

    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let mut t = sample(29.97);
    for track in &mut t.tracks {
        for item in &mut track.items {
            match item {
                // C (2x, its exposure from before) gets a LUT, stabilizing and a speed of its own in Fix.
                Item::Clip(c) if c.id == "c" => {
                    c.effects.insert("color".into(), json!({ "lut": "assets/Film.cube" }));
                    c.effects.insert("motion".into(), json!({ "stabilize": 0.6, "speed": 3.0 }));
                }
                Item::Clip(c) if c.id == "cs" => {
                    c.effects.insert("audio".into(), json!({ "cleanup": 0.5 }));
                }
                // A blur box on A from 3 to 4 s of its source; A starts at 2.002 s of it.
                Item::Clip(c) if c.id == "a" => {
                    c.effects.insert("motion".into(), json!({ "blur": [{ "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.2, "start": 3.0, "end": 4.0, "strength": 1.0 }] }));
                }
                _ => {}
            }
        }
    }
    let ready = HashMap::from([
        ("c".to_owned(), Ready { look_lut: Some(film.join("assets/Film.cube")), transforms: Some(film.join("work/.stabilize/k.trf")), ..Default::default() }),
        ("cs".to_owned(), Ready { noise_floor: Some(-41.0), ..Default::default() }),
    ]);
    let g = render::graph_ready(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), &ready).unwrap();
    let f = &g.filter;
    // The look right after the trim, before the clip's own 2x (and no 3x from Fix), the frame rate and the scale.
    assert!(
        f.contains("setpts=PTS-STARTPTS,colorchannelmixer=rr=1.1892:gg=1.1892:bb=1.1892,lut3d=file=C\\\\:/films/demo/assets/Film.cube:interp=tetrahedral,format=pix_fmts=yuv444p|yuv422p|yuv420p,vidstabtransform=input=C\\\\:/films/demo/work/.stabilize/k.trf:smoothing=26:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15,setpts=PTS/2,fps=30000/1001,trim=end_frame=45,scale="),
        "{f}"
    );
    assert!(!f.contains("setpts=PTS/3") && !f.contains("minterpolate"), "{f}");
    // The sound's cleanup at its measured floor.
    assert!(f.contains("afftdn=nr=21:nf=-41"), "{f}");
    // The blur box counts from A's in point: 3-4 s of the source is 0.998-1.998 s of the clip.
    assert!(f.contains("enable='between(t,0.998,1.998)'"), "{f}");
    // Without prepare's findings: no LUT, and stabilizing falls back to deshake.
    let bare = render::graph(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap().filter;
    assert!(!bare.contains("Film.cube") && bare.contains("deshake=rx=32:ry=32:edge=mirror") && bare.contains("afftdn=nr=21:nf=-50"), "{bare}");
}

/// The graphics card: previews whenever it works, finals only when asked and only for an 8-bit
/// 4:2:0 picture as H.264 or HEVC (TIMELINE.md section 3).
#[test]
fn the_card_takes_previews_and_asked_for_4_2_0_finals() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let t = sample(29.97);
    let g = |q, f| render::graph(film, &t, q, f, &media(), &fonts, scratch.path()).unwrap();
    let (preview, h264, hevc, prores) = (g(Quality::Preview, Format::H264), g(Quality::Final, Format::H264), g(Quality::Final, Format::Hevc10), g(Quality::Final, Format::ProresHq));
    assert_eq!(render::card_encoder(&preview, Quality::Preview, Format::H264, false), Some("h264_nvenc"));
    assert_eq!(render::card_encoder(&h264, Quality::Final, Format::H264, false), None);
    assert_eq!(render::card_encoder(&h264, Quality::Final, Format::H264, true), Some("h264_nvenc"));
    // HEVC is composed in 10-bit 4:2:0 and goes to the card as Main 10 when asked; a master
    // (4:2:2 ProRes) stays on the processor.
    assert_eq!((hevc.pix_fmt, render::card_encoder(&hevc, Quality::Final, Format::Hevc10, true)), ("yuv420p10le", Some("hevc_nvenc")));
    assert_eq!(render::card_encoder(&hevc, Quality::Final, Format::Hevc10, false), None);
    assert_eq!((prores.pix_fmt, render::card_encoder(&prores, Quality::Final, Format::ProresHq, true)), ("yuv422p10le", None));
    let dnx = g(Quality::Final, Format::DnxhrHqx);
    assert_eq!(render::card_encoder(&dnx, Quality::Final, Format::DnxhrHqx, true), None);
    let hevc_args = render::arguments_on(&hevc, Quality::Final, Format::Hevc10, 48000, Path::new("g.txt"), Path::new("o.mp4"), true).join(" ");
    assert!(hevc_args.contains("-c:v hevc_nvenc") && hevc_args.contains("-pix_fmt p010le") && !hevc_args.contains("libx265"), "{hevc_args}");
    let hevc_cpu = render::arguments_on(&hevc, Quality::Final, Format::Hevc10, 48000, Path::new("g.txt"), Path::new("o.mp4"), false).join(" ");
    assert!(hevc_cpu.contains("libx265") && !hevc_cpu.contains("nvenc"), "{hevc_cpu}");
    let mut ten = t.clone();
    if let Item::Clip(c) = &mut ten.tracks[0].items[0] {
        c.source = "assets/ten.mov".into();
    }
    let ten = render::graph(film, &ten, Quality::Final, Format::H264, &media(), &fonts, scratch.path()).unwrap();
    assert_eq!(render::card_encoder(&ten, Quality::Final, Format::H264, true), None);
    let args = |g: &render::Graph, q, card| render::arguments_on(g, q, Format::H264, 48000, Path::new("g.txt"), Path::new("o.mp4"), card).join(" ");
    let p = args(&preview, Quality::Preview, true);
    assert!(p.contains("-c:v h264_nvenc -preset p4 -rc vbr -cq 23 -b:v 0 -pix_fmt yuv420p -c:a aac") && !p.contains("libx264"), "{p}");
    let f = args(&h264, Quality::Final, true);
    assert!(f.contains("-c:v h264_nvenc -preset p5 -tune hq -rc vbr -cq 17") && f.contains("-c:a aac -b:a 320k") && !f.contains("libx264"), "{f}");
    // Without the card, as before.
    assert_eq!(args(&h264, Quality::Final, false), render::arguments(&h264, Quality::Final, Format::H264, 48000, Path::new("g.txt"), Path::new("o.mp4")).join(" "));
    assert!(args(&h264, Quality::Final, false).contains("-c:v libx264 -preset medium -crf 16"));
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
    // Read in the graph (no -i), the path escaped for the option and again for the graph.
    assert!(f.contains("\nmovie=C\\\\:/films/demo/assets/A.mov:seek_point=2.002:dec_threads=2,trim=start=2.002:duration=5.005,tpad=stop_mode=clone:stop=1,setpts=PTS-STARTPTS,fps=30000/1001,trim=end_frame=150,scale=1920:1080:force_original_aspect_ratio=decrease,setsar=1,format=yuva420p,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black@0[v1]"), "{f}");
    // A and B are one run: B dissolves in at 135 frames (4.5045 s) for 15 frames (0.5005 s).
    assert!(f.contains("xfade=transition=fade:duration=0.5005:offset=4.5045"), "{f}");
    // B's in point counts from its first timestamp, for its picture and its sound.
    assert!(f.contains("movie=C\\\\:/films/demo/assets/B.mov:seek_point=1.001:dec_threads=2,trim=start=2.401:duration=5.005,"), "{f}");
    assert!(f.contains("amovie=C\\\\:/films/demo/assets/B.mov:seek_point=1.001:dec_threads=2,atrim=start=2.401:duration=5.005,asetpts=PTS-STARTPTS,"), "{f}");
    // C plays at 2x: twice the source per frame. Its look (exposure, from Finish's builder)
    // neither stabilizes nor blurs, so it comes after the speed, the frame rate and the scale,
    // at the edit's size and rate, as in 0.7.0.
    assert!(f.contains("trim=start=0:duration=3.003,tpad=stop_mode=clone:stop=1,setpts=PTS-STARTPTS,setpts=PTS/2,fps=30000/1001,trim=end_frame=45,scale="), "{f}");
    assert!(f.contains(":force_original_aspect_ratio=decrease,setsar=1,colorchannelmixer=rr=1.1892:gg=1.1892:bb=1.1892,format=yuva420p,pad="), "{f}");
    assert!(f.contains("setpts=PTS-STARTPTS+400["), "{f}");
    assert!(f.contains(":eof_action=pass:enable='between(t,13.329983,14.831483)'"), "{f}");
    // The title is drawn like Finish's Layers, from text files, sliding in.
    assert!(f.contains("drawbox=") && f.contains("color=0x080f26@0.84:t=fill:replace=1"), "{f}");
    assert!(f.contains("drawtext=fontfile=C\\\\:/Windows/Fonts/seguisb.ttf:textfile="), "{f}");
    assert!(f.contains("expansion=none:fontsize=49:fontcolor=0xf3f6ff"), "{f}");
    assert!(f.contains("fade=t=in:st=0:d=0.4:alpha=1"), "{f}");
    assert!(f.contains("overlay=x=0:y='H*0.04*(1-min(1,max(0,(t-1.001)/0.4)))"), "{f}");
    assert_eq!(g.files.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["Ada Lovelace", "Engineer"]);
    // The logo, one picture repeated at the edit's rate, scaled, at its place and opacity.
    assert!(f.contains("movie=C\\\\:/films/demo/assets/logo.png,loop=loop=-1:size=1,settb=expr=1001/30000,setpts=N,trim=end_frame=30,"), "{f}");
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
    assert!(a.starts_with("-hide_banner -y -nostats -progress pipe:1 -/filter_complex g.txt -map"), "{a}");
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

/// A preview is named for the edit and for the LUT files its clips use as they are now: a LUT
/// changed under the same name makes a new preview; the same files give the same name.
#[test]
fn a_changed_lut_file_makes_a_new_preview() {
    let film = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(film.path().join("assets")).unwrap();
    let cube = film.path().join("assets/Film.cube");
    std::fs::write(&cube, "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
    let mut t = sample(29.97);
    let name = |t: &Timeline| render::output_for(film.path(), t, Quality::Preview, Format::H264).unwrap();
    let plain = name(&t);
    if let Item::Clip(c) = &mut t.tracks[0].items[0] {
        c.effects.insert("color".into(), json!({ "lut": "assets/Film.cube" }));
    }
    let with_lut = name(&t);
    assert_ne!(plain, with_lut);
    assert_eq!(name(&t), with_lut, "the same files gave another name");
    std::fs::write(&cube, "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n0.5 0.5 0.5\n").unwrap();
    assert_ne!(name(&t), with_lut, "the LUT changed and the preview kept its name");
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
        // Nothing but TITLE and FCM before the first event (strict readers refuse anything else).
        assert!(text.starts_with("TITLE: demo\nFCM: NON-DROP FRAME\n\n001  "), "{text}");
        if fps == 29.97 {
            assert!(text.contains("001  AX       V     C        00:00:02:00 00:00:06:15 00:00:00:00 00:00:04:15\n* FROM CLIP NAME: A.mov\n"), "{text}");
            assert!(text.contains("002  AX       V     C        00:00:06:15 00:00:06:15 00:00:04:15 00:00:04:15\n002  AX       V     D    015 00:00:01:00 00:00:06:00 00:00:04:15 00:00:09:15\n"), "{text}");
            // C at 2x: 90 source frames over 45 record frames, and the speed in M2.
            assert!(text.contains("003  AX       V     C        00:00:00:00 00:00:03:00 00:00:13:10 00:00:14:25\n"), "{text}");
            assert!(text.contains("M2   AX       060.0"), "{text}");
            assert!(text.contains("* SOURCE FILE: C:/films/demo/assets/B.mov"), "{text}");
        }
        let back = interchange::read_edl(film, &text, 30.0, |_| None).unwrap();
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
        let o = interchange::import(film, &rel, |_| None).unwrap();
        let back = o.timeline.unwrap();
        assert_eq!(frames_of(&back, true), frames_of(&t, true), "{kind:?}");
        // The saved edit is what came back (an unchanged edit saves nothing new).
        assert_eq!(load(film).unwrap().revision, o.revision);
    }
    // The EDL carries V1 only, so that import changed the edit and the edit before is kept.
    assert!(!versions(film).is_empty());
    assert!(interchange::import(film, "../x.otio", |_| None).is_err());
}

/// Writes the sample edit's exports at 29.97, 23.976 and 25 for other readers to check (the official
/// OpenTimelineIO adapters, an editor): RW_INTERCHANGE_OUT=<folder> cargo test -p rw-studio --lib
/// timeline::tests::writes_the_sample_exports -- --ignored
#[test]
#[ignore]
fn writes_the_sample_exports() {
    let dir = PathBuf::from(std::env::var("RW_INTERCHANGE_OUT").expect("RW_INTERCHANGE_OUT names a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    // 25 too: the official FCPXML adapter truncates 29.97 and 23.976 to whole rates.
    for (fps, label) in [(29.97, "2997"), (23.976, "23976"), (25.0, "25")] {
        let t = sample(fps);
        for kind in [Kind::Otio, Kind::Fcpxml, Kind::Xml, Kind::Edl] {
            let name = format!("sample-{label}.{}", if kind == Kind::Xml { "premiere.xml" } else { kind.extension() });
            std::fs::write(dir.join(&name), interchange::write(&dir, &t, kind, &probed())).unwrap();
            println!("wrote {name}");
        }
    }
}

/// Real renders with ffmpeg (synthetic sources):
/// RW_FFMPEG=<ffmpeg.exe> cargo test -p rw-studio --lib timeline::tests::real -- --ignored --nocapture
mod real {
    use super::*;
    use std::process::Command;

    fn ff() -> PathBuf {
        PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"))
    }

    fn make(ff: &Path, out: &Path, args: &[&str]) {
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let ok = Command::new(ff).args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap();
        assert!(ok.success(), "making {}", out.display());
    }

    /// The average colour of a region of frame `n`.
    fn color(ff: &Path, video: &Path, n: u32, (x, y, w, h): (u32, u32, u32, u32)) -> [u8; 3] {
        let vf = format!("select=eq(n\\,{n}),crop={w}:{h}:{x}:{y},scale=1:1:flags=area,format=rgb24");
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-vf", &vf, "-frames:v", "1", "-f", "rawvideo", "pipe:1"]).output().unwrap();
        assert_eq!(out.stdout.len(), 3, "frame {n}: {}", String::from_utf8_lossy(&out.stderr));
        [out.stdout[0], out.stdout[1], out.stdout[2]]
    }

    /// RMS (0..1) and zero crossings per second of the mono sound from `at` for `len` seconds.
    fn sound(ff: &Path, video: &Path, at: f64, len: f64) -> (f64, f64) {
        let out = Command::new(ff).args(["-v", "error", "-ss", &at.to_string(), "-t", &len.to_string(), "-i"]).arg(video).args(["-vn", "-ac", "1", "-ar", "48000", "-f", "s16le", "pipe:1"]).output().unwrap();
        let s: Vec<f64> = out.stdout.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f64 / 32768.0).collect();
        assert!(s.len() > 1000, "sound at {at}");
        let rms = (s.iter().map(|v| v * v).sum::<f64>() / s.len() as f64).sqrt();
        let crossings = s.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count() as f64 / (s.len() as f64 / 48000.0);
        (rms, crossings)
    }

    /// How many video frames the file holds (counted by decoding, not from the container).
    fn frame_count(ff: &Path, video: &Path) -> u64 {
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v", "-f", "framemd5", "pipe:1"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count() as u64
    }

    fn clip(id: &str, source: &str, src_in: f64, out: f64, at: f64) -> Clip {
        Clip { id: id.into(), source: source.into(), src_in, out, at, speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Map::new(), extra: Map::new() }
    }

    #[test]
    #[ignore]
    fn real_render_two_video_and_two_audio_tracks() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        // RW_KEEP_FILM=1 leaves the film folder behind to look at.
        let film = &if std::env::var_os("RW_KEEP_FILM").is_some() { dir.keep() } else { dir.path().to_path_buf() };
        println!("film folder: {}", film.display());
        let a = |p: &str| film.join(p);
        make(&ff, &a("assets/red.mp4"), &["-f", "lavfi", "-i", "color=c=red:s=320x180:r=30:d=4", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        make(&ff, &a("assets/blue.mp4"), &["-f", "lavfi", "-i", "color=c=blue:s=320x180:r=30:d=4", "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        make(&ff, &a("assets/green.mp4"), &["-f", "lavfi", "-i", "color=c=0x00ff00:s=320x180:r=30:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        make(&ff, &a("assets/bars.mp4"), &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        make(&ff, &a("assets/music.wav"), &["-f", "lavfi", "-i", "sine=frequency=220:sample_rate=48000:duration=4"]);
        make(&ff, &a("assets/logo.png"), &["-f", "lavfi", "-i", "color=c=yellow:s=80x80", "-frames:v", "1"]);

        // V1: red 0-3 dissolving (0.5 s) into blue 2.5-5.5, a hard cut to a gap, green 6.5-7.5.
        // V2: a title 1.0-2.5, the logo 4-5, colour bars 5.6-6.4. A1: red's and blue's sound with
        // the same crossfade. A2: music 3.5-5.5.
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
        let (mut red, mut blue) = (clip("red", "assets/red.mp4", 0.0, 3.0, 0.0), clip("blue", "assets/blue.mp4", 0.0, 3.0, 2.5));
        blue.transition_in = Some(Transition::dissolve(0.5));
        let (mut red_s, mut blue_s) = (red.clone(), blue.clone());
        red_s.id = "red_s".into();
        blue_s.id = "blue_s".into();
        red.link = Some("red_s".into());
        red_s.link = Some("red".into());
        blue.link = Some("blue_s".into());
        blue_s.link = Some("blue".into());
        t.tracks[0].items = vec![Item::Clip(red), Item::Clip(blue), Item::Clip(clip("green", "assets/green.mp4", 0.0, 1.0, 6.5))];
        let mut v2 = Track::new("V2", TrackKind::Video);
        v2.items = vec![
            Item::Title(Title { id: "hello".into(), text: "Hello".into(), sub: String::new(), style: "title".into(), pos: "mc".into(), at: 1.0, duration: 1.5, anim: "none".into(), extra: Map::new() }),
            Item::Image(Image { id: "logo".into(), source: "assets/logo.png".into(), at: 4.0, duration: 1.0, x: 10.0, y: 10.0, w: 80.0, h: 80.0, opacity: 1.0, extra: Map::new() }),
            Item::Clip(clip("bars", "assets/bars.mp4", 0.0, 0.8, 5.6)),
        ];
        t.tracks.insert(1, v2);
        t.tracks[2].items = vec![Item::Clip(red_s), Item::Clip(blue_s)];
        let mut a2 = Track::new("A2", TrackKind::Audio);
        a2.items = vec![Item::Clip(clip("music", "assets/music.wav", 0.0, 2.0, 3.5))];
        t.tracks.push(a2);
        validate(&t).unwrap();

        let mut pcts = Vec::new();
        let started = std::time::Instant::now();
        let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |p| pcts.push(p)).unwrap();
        println!("rendered {rel} in {:.1}s, progress {:?}..{:?} ({} updates)", started.elapsed().as_secs_f64(), pcts.first(), pcts.last(), pcts.len());
        assert_eq!(rel, "out/timeline-1.mp4");
        assert_eq!(pcts.last(), Some(&100));
        let out = film.join(&rel);
        let p = crate::finish::probe(&ff, &out).unwrap();
        println!("probe: {:.3}s {:?} {:?} audio {}", p.seconds, p.vcodec, p.pix_fmt, p.audio);
        assert!((p.seconds - 7.5).abs() < 0.05, "{}", p.seconds);
        assert!(p.audio && p.vcodec.as_deref() == Some("h264"));

        let corner = (0, 140, 40, 40);
        let px = |n: u32, region: (u32, u32, u32, u32)| {
            let c = color(&ff, &out, n, region);
            println!("frame {n:3} {region:?}: {c:?}");
            c
        };
        let red_px = |c: [u8; 3]| c[0] > 200 && c[1] < 40 && c[2] < 40;
        let blue_px = |c: [u8; 3]| c[2] > 200 && c[0] < 40 && c[1] < 40;
        assert!(red_px(px(30, corner)), "red at 1.0 s");
        // The dissolve runs over frames 75-89: red just before, half and half in the middle, blue after.
        assert!(red_px(px(74, corner)), "red just before the dissolve");
        let mid = px(82, corner);
        assert!((70..190).contains(&mid[0]) && (70..190).contains(&mid[2]) && mid[1] < 40, "mid-dissolve {mid:?}");
        assert!(blue_px(px(90, corner)), "blue after the dissolve");
        // The hard cut at 5.5 s (frame 165): the last blue frame, then the black gap.
        assert!(blue_px(px(164, corner)), "blue on the last frame before the cut");
        let gap = px(165, corner);
        assert!(gap.iter().all(|v| *v < 20), "black after the cut {gap:?}");
        // The title: white text in the middle of red from 1.0 s, not before (15 px "Hello" at 320x180).
        let centre = (142, 84, 36, 11);
        let before = px(20, centre);
        let during = px(45, centre);
        assert!(before[1] < 20 && during[1] > 30, "title: before {before:?}, during {during:?}");
        let after = px(80, centre);
        assert!(after[1] < 20, "title gone by 2.67 s: {after:?}");
        // The logo, yellow, top left over blue from 4.0 s; blue elsewhere.
        let logo = px(135, (20, 20, 40, 40));
        assert!(logo[0] > 200 && logo[1] > 200 && logo[2] < 60, "logo {logo:?}");
        assert!(blue_px(px(135, (240, 120, 40, 40))), "blue beside the logo");
        assert!(px(105, (20, 20, 40, 40))[2] > 200, "no logo before 4.0 s");
        // Colour bars on V2 over the gap at 6.0 s; green at 7.0 s.
        let bars = px(180, (0, 0, 320, 180));
        assert!(bars.iter().map(|v| *v as u32).sum::<u32>() > 150, "bars over the gap {bars:?}");
        let green = px(210, corner);
        assert!(green[1] > 200 && green[0] < 40 && green[2] < 40, "green {green:?}");

        // Sound: red's 440 Hz, blue's 880 Hz with the music, and silence in the gap.
        let (rms, zc) = sound(&ff, &out, 0.5, 0.5);
        println!("0.5-1.0 s: rms {rms:.3}, {zc:.0} crossings/s");
        assert!(rms > 0.05 && (800.0..960.0).contains(&zc), "440 Hz expected");
        let (rms, zc) = sound(&ff, &out, 3.2, 0.25);
        println!("3.2-3.45 s: rms {rms:.3}, {zc:.0} crossings/s");
        assert!(rms > 0.05 && (1650.0..1900.0).contains(&zc), "880 Hz expected");
        let (rms, _) = sound(&ff, &out, 4.0, 0.5);
        println!("4.0-4.5 s: rms {rms:.3}");
        assert!(rms > 0.08, "blue's sound and the music");
        let (rms, _) = sound(&ff, &out, 5.8, 1.5);
        println!("5.8-7.3 s: rms {rms:.5}");
        assert!(rms < 0.002, "silence in the gap and under green");

        // A ProRes master of the same edit, and a preview (rendered once per revision).
        let rel = render::render(&ff, film, &t, Quality::Final, Format::ProresHq, |_| {}).unwrap();
        let m = crate::finish::probe(&ff, &film.join(&rel)).unwrap();
        println!("master {rel}: {:.3}s {:?} {:?} {:?}", m.seconds, m.vcodec, m.pix_fmt, m.acodec);
        assert_eq!((rel.as_str(), m.vcodec.as_deref(), m.pix_fmt.as_deref(), m.acodec.as_deref()), ("out/timeline-1.mov", Some("prores"), Some("yuv422p10le"), Some("pcm_s24le")));
        assert!((m.seconds - 7.5).abs() < 0.05);
        assert!(blue_px(color(&ff, &film.join(&rel), 90, corner)));
        let started = std::time::Instant::now();
        let preview = render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {}).unwrap();
        println!("preview {preview} in {:.1}s", started.elapsed().as_secs_f64());
        assert!(preview.starts_with("edit/previews/preview-") && film.join(&preview).is_file());
        let started = std::time::Instant::now();
        assert_eq!(render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {}).unwrap(), preview);
        assert!(started.elapsed().as_secs_f64() < 0.5, "an unchanged edit's preview is reused");
    }

    #[test]
    #[ignore]
    fn real_render_ntsc_speed_name_title_and_log() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = &if std::env::var_os("RW_KEEP_FILM").is_some() { dir.keep() } else { dir.path().to_path_buf() };
        println!("film folder: {}", film.display());
        // 4 s at 29.97: blue for the first 2 s, then red; a 440 Hz tone throughout.
        make(&ff, &film.join("assets/turn.mp4"), &["-f", "lavfi", "-i", "color=c=black:s=640x360:r=30000/1001:d=4,format=rgb24,geq=r='255*gte(T\\,2)':g=0:b='255*lt(T\\,2)'", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        make(&ff, &film.join("assets/grey.mp4"), &["-f", "lavfi", "-i", "color=c=0x808080:s=640x360:r=30000/1001:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        let mut t = Timeline { fps: 29.97, width: 640, height: 360, ..Timeline::default() };
        let rate = t.rate();
        // The 4 s source at 2x fills 2 s (59.94 frames, so 60): blue to frame 29, red from frame 30.
        let mut fast = clip("fast", "assets/turn.mp4", 0.0, rate.seconds(120), 0.0);
        fast.speed = 2.0;
        fast.link = Some("fast_s".into());
        let mut fast_s = fast.clone();
        fast_s.id = "fast_s".into();
        fast_s.link = Some("fast".into());
        let mut log = clip("log", "assets/grey.mp4", 0.0, rate.seconds(30), rate.seconds(60));
        log.effects.insert("log".into(), json!("slog3_cine"));
        let plain = clip("plain", "assets/grey.mp4", 0.0, rate.seconds(30), rate.seconds(90));
        t.tracks[0].items = vec![Item::Clip(fast), Item::Clip(log), Item::Clip(plain)];
        t.tracks[1].items = vec![Item::Clip(fast_s)];
        let mut v2 = Track::new("V2", TrackKind::Video);
        v2.items = vec![Item::Title(Title { id: "name".into(), text: "Ada Lovelace".into(), sub: "Engineer".into(), style: "lower".into(), pos: "bl".into(), at: 0.0, duration: rate.seconds(60), anim: "slide".into(), extra: Map::new() })];
        t.tracks.insert(1, v2);
        let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
        let out = film.join(&rel);
        let p = crate::finish::probe(&ff, &out).unwrap();
        println!("{rel}: {:.4}s (120 frames at 29.97 is {:.4}s)", p.seconds, rate.seconds(120));
        assert!((p.seconds - rate.seconds(120)).abs() < 0.02, "{}", p.seconds);
        assert_eq!(frame_count(&ff, &out), 120, "every frame of the edit, none extra");
        let corner = (560, 20, 40, 40);
        let at = |n: u32, r| {
            let c = color(&ff, &out, n, r);
            println!("frame {n:3} {r:?}: {c:?}");
            c
        };
        assert!(at(29, corner)[2] > 200, "still blue on frame 29 (source 1.935 s at 2x)");
        assert!(at(30, corner)[0] > 200, "red from frame 30 (source 2.002 s at 2x)");
        // The name title's dark box sits bottom left once it has slid in (sampled right of "Engineer").
        let boxed = at(30, (100, 318, 40, 12));
        assert!(boxed.iter().all(|v| *v < 70), "name title box {boxed:?}");
        // S-Log3 grey is converted (brighter than the plain grey after it).
        let (converted, plain) = (at(70, corner), at(100, corner));
        assert!(converted[0] as i32 - plain[0] as i32 > 20, "log conversion: {converted:?} vs {plain:?}");
        // atempo keeps the pitch: 440 Hz at 2x is still 440 Hz, and stops with the clip at 2 s.
        let (rms, zc) = sound(&ff, &out, 0.5, 1.0);
        println!("0.5-1.5 s: rms {rms:.3}, {zc:.0} crossings/s");
        assert!(rms > 0.05 && (800.0..960.0).contains(&zc));
        let (rms, _) = sound(&ff, &out, 2.2, 1.5);
        assert!(rms < 0.002, "silence after the clip: {rms}");
    }

    /// Every decoded frame's average colour.
    fn frame_colors(ff: &Path, video: &Path) -> Vec<[u8; 3]> {
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v", "-vf", "scale=1:1:flags=area,format=rgb24", "-f", "rawvideo", "pipe:1"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout.as_chunks::<3>().0.to_vec()
    }

    /// Clips placed at frames whose times don't round evenly keep their first and last frame,
    /// at 30 and 29.97: the frame before and after each one is the clip next to it, or black.
    #[test]
    #[ignore]
    fn real_render_places_clips_on_their_first_and_last_frame() {
        let ff = ff();
        for (fps, r) in [(30.0, "30"), (29.97, "30000/1001")] {
            let dir = tempfile::tempdir().unwrap();
            let film = dir.path();
            for c in ["red", "blue"] {
                make(&ff, &film.join(format!("assets/{c}.mp4")), &["-f", "lavfi", "-i", &format!("color=c={c}:s=64x36:r={r}:d=20"), "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
            }
            let mut t = Timeline { fps, width: 64, height: 36, ..Timeline::default() };
            let rate = t.rate();
            // (colour, at, frames): odd starts, a cut from one clip to the next, and one far in.
            let spans = [("red", 62, 13), ("blue", 75, 10), ("red", 101, 7), ("blue", 302, 9), ("red", 400, 11)];
            t.tracks[0].items = spans.iter().enumerate().map(|(k, (c, at, n))| Item::Clip(clip(&format!("c{k}"), &format!("assets/{c}.mp4"), 0.0, rate.seconds(*n), rate.seconds(*at)))).collect();
            let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
            let got = frame_colors(&ff, &film.join(rel));
            assert_eq!(got.len(), 411, "{fps}: every frame of the edit");
            let want = |n: i64| spans.iter().find(|(_, at, len)| (*at..at + len).contains(&n)).map(|s| s.0).unwrap_or("black");
            let seen = |c: [u8; 3]| match c {
                [r, g, b] if r > 150 && g < 80 && b < 80 => "red",
                [r, g, b] if b > 150 && r < 80 && g < 80 => "blue",
                [r, g, b] if r < 40 && g < 40 && b < 40 => "black",
                _ => "other",
            };
            let mut wrong = Vec::new();
            for (_, at, n) in spans {
                for f in [at - 1, at, at + n - 1, at + n] {
                    if let Some(c) = got.get(f as usize)
                        && seen(*c) != want(f)
                    {
                        wrong.push(format!("frame {f}: {} {c:?}, expected {}", seen(*c), want(f)));
                    }
                }
            }
            println!("{fps} fps: {} frames, {} wrong", got.len(), wrong.len());
            assert!(wrong.is_empty(), "{fps} fps:\n{}", wrong.join("\n"));
        }
    }

    /// A long edit (300 clips with their sound, from 2 files: what pause removal makes of one
    /// interview) renders: the command line doesn't grow with the clips.
    #[test]
    #[ignore]
    fn real_render_300_clips_from_two_sources() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        for (c, hz) in [("red", 440), ("blue", 880)] {
            make(&ff, &film.join(format!("assets/{c}.mp4")), &["-f", "lavfi", "-i", &format!("color=c={c}:s=64x36:r=30:d=40"), "-f", "lavfi", "-i", &format!("sine=frequency={hz}:sample_rate=48000:duration=40"), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        }
        let mut t = Timeline { fps: 30.0, width: 64, height: 36, ..Timeline::default() };
        let rate = t.rate();
        let (mut v, mut a) = (Vec::new(), Vec::new());
        // Clip k: 4 frames from 4k frames into red (even k) or blue (odd k), at 4k frames.
        for k in 0..300i64 {
            let source = if k % 2 == 0 { "assets/red.mp4" } else { "assets/blue.mp4" };
            let mut c = clip(&format!("v{k}"), source, rate.seconds(4 * k), rate.seconds(4 * k + 4), rate.seconds(4 * k));
            let mut s = c.clone();
            s.id = format!("a{k}");
            c.link = Some(s.id.clone());
            s.link = Some(c.id.clone());
            v.push(Item::Clip(c));
            a.push(Item::Clip(s));
        }
        t.tracks[0].items = v;
        t.tracks[1].items = a;
        let started = std::time::Instant::now();
        let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
        println!("300 clips + 300 sounds rendered in {:.1}s", started.elapsed().as_secs_f64());
        let out = film.join(rel);
        let got = frame_colors(&ff, &out);
        assert_eq!(got.len(), 1200);
        for k in [0usize, 1, 137, 298, 299] {
            for f in [4 * k, 4 * k + 3] {
                let c = got[f];
                let ok = if k % 2 == 0 { c[0] > 150 && c[2] < 80 } else { c[2] > 150 && c[0] < 80 };
                assert!(ok, "clip {k}, frame {f}: {c:?}");
            }
        }
        // Each clip's own tone: red's 440 Hz, blue's 880 Hz (inside one 4-frame clip each).
        let (rms, zc) = sound(&ff, &out, rate.seconds(4 * 100) + 0.01, 0.1);
        assert!(rms > 0.05 && (800.0..960.0).contains(&zc), "red's 440 Hz at clip 100: {rms} {zc}");
        let (rms, zc) = sound(&ff, &out, rate.seconds(4 * 101) + 0.01, 0.1);
        assert!(rms > 0.05 && (1650.0..1900.0).contains(&zc), "blue's 880 Hz at clip 101: {rms} {zc}");
    }

    /// Folders with an apostrophe, brackets, a comma and a semicolon in their names: the film's,
    /// and the scratch folder where titles and LUTs go (a user folder like O'Brien's %TEMP%).
    #[test]
    #[ignore]
    fn real_render_from_folders_with_quotes_and_brackets() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("it's [a], b;c");
        let scratch = dir.path().join("O'Brien [x], y;z").join("Temp");
        std::fs::create_dir_all(&scratch).unwrap();
        make(&ff, &film.join("assets/grey's.mp4"), &["-f", "lavfi", "-i", "color=c=0x808080:s=320x180:r=30:d=2", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
        let mut log = clip("log", "assets/grey's.mp4", 0.0, 1.0, 0.0);
        log.effects.insert("log".into(), json!("slog3_cine"));
        let plain = clip("plain", "assets/grey's.mp4", 0.0, 1.0, 1.0);
        t.tracks[0].items = vec![Item::Clip(log), Item::Clip(plain)];
        t.tracks[1].items = vec![Item::Clip(clip("s", "assets/grey's.mp4", 0.0, 2.0, 0.0))];
        let mut v2 = Track::new("V2", TrackKind::Video);
        v2.items = vec![Item::Title(Title { id: "hi".into(), text: "Hello".into(), sub: String::new(), style: "title".into(), pos: "mc".into(), at: 0.0, duration: 2.0, anim: "none".into(), extra: Map::new() })];
        t.tracks.insert(1, v2);
        let rel = render::render_in(&scratch, &ff, &film, &t, Quality::Final, Format::H264, false, |_| {}).unwrap();
        let out = film.join(rel);
        let corner = (0, 0, 40, 40);
        let (converted, plain) = (color(&ff, &out, 15, corner), color(&ff, &out, 45, corner));
        assert!(converted[0] as i32 - plain[0] as i32 > 20, "log conversion: {converted:?} vs {plain:?}");
        assert!(color(&ff, &out, 45, (142, 84, 36, 11))[1] > 160, "the title's white text over grey");
        assert!(sound(&ff, &out, 0.5, 1.0).0 > 0.05, "the sound");
    }
}
