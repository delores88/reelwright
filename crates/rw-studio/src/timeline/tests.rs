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
    assert_eq!(load(film).unwrap(), Opened { timeline: None, revision: String::new(), can_undo: false, not_kept: None });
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

/// Undo's answer carries the edit it took back, which Redo saves again: a change the chat made that
/// the Studio hadn't seen yet (no version keeps that one, so only the answer has it), the Studio's
/// own save, or no edit when the file wasn't one (0.8.2; before, Redo put back what the dock showed,
/// and a chat change Undo took back before the watcher looked was lost).
#[test]
fn undo_answers_with_what_it_took_back() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Second".into();
    let second = save(film, &t, &first.revision).unwrap();
    // The chat changes the edit, and the watcher hasn't looked yet.
    let mut chat = t.clone();
    chat.markers[0].name = "The chat's".into();
    let chat_bytes = to_bytes(&chat).unwrap();
    std::fs::write(file(film), &chat_bytes).unwrap();
    let u = undo(film).unwrap();
    assert_eq!(u.revision, second.revision, "Undo takes back the chat's change");
    assert_eq!(u.took_back.as_ref(), Some(&chat), "and says what it took back");
    assert_eq!(u.took_back_revision, revision_of(&chat_bytes));
    assert!(u.can_undo);
    assert!(versions(film).iter().all(|(_, f)| std::fs::read(f).unwrap() != chat_bytes), "a version kept the chat's change");
    // Redo, as the Edit dock does it: save what Undo took back, on the revision Undo answered with.
    let redone = save(film, u.took_back.as_ref().unwrap(), &u.revision).unwrap();
    assert_eq!(redone.revision, revision_of(&chat_bytes), "Redo put back the chat's change");
    // The Studio's own save taken back: the answer has it, at the revision the Studio had.
    let u = undo(film).unwrap();
    assert_eq!((u.revision.as_str(), u.took_back.as_ref(), u.took_back_revision.as_str()), (second.revision.as_str(), Some(&chat), redone.revision.as_str()));
    let u = undo(film).unwrap();
    assert_eq!((u.revision.as_str(), u.took_back.as_ref(), u.took_back_revision.as_str()), (first.revision.as_str(), Some(&t), second.revision.as_str()));
    // A file that isn't an edit (a torn write): Undo takes it back, and says so with no edit to put back.
    save(film, &t, &first.revision).unwrap();
    std::fs::write(file(film), b"{ torn").unwrap();
    let u = undo(film).unwrap();
    assert_eq!(u.revision, second.revision);
    assert_eq!(u.took_back, None);
    assert_eq!(u.took_back_revision, revision_of(b"{ torn"));
}

/// pp-082-redo-pin (0.8.2): the chat changes a value the user set by hand (and one they didn't),
/// and Ctrl+Z comes before the watcher's look, then Ctrl+Y. Redo puts the chat's change back as the
/// watcher would have taken it in: the user's value, still pinned, and the chat's other change. The
/// same edit, byte for byte, as when the watcher looks first. (Before, Undo answered with the
/// chat's write as it was, and Redo saved the chat's speed over the user's, the pin kept on it;
/// pro-post's review test, made one here.)
#[test]
fn redo_of_a_chat_change_undo_took_back_unseen_keeps_hand_set_values() {
    const PINNED: &str = r#"{ "version": 1, "fps": 30, "tracks": [
  { "id": "V1", "kind": "video", "items": [
    { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0, "speed": 1,
      "effects": { "exposure": 0.4, "warmth": 0.1, "set_by_hand": ["exposure", "item.speed"] } } ] } ] }"#;
    // The film's edit after Ctrl+Z and Ctrl+Y, the watcher looking first or not, and Undo's answer.
    let redo = |watcher_first: bool| -> (Vec<u8>, Undone, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        std::fs::create_dir_all(file(film).parent().unwrap()).unwrap();
        std::fs::write(file(film), PINNED).unwrap();
        load(film).unwrap();
        // The chat slows the clip (the user's hand-set speed) and warms it (not set by hand).
        let mut v: Value = serde_json::from_str(PINNED).unwrap();
        v["tracks"][0]["items"][0]["speed"] = json!(0.5);
        v["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.5);
        let chat = serde_json::to_vec_pretty(&v).unwrap();
        std::fs::write(file(film), &chat).unwrap();
        if watcher_first {
            let o = outside_change(film).expect("the watcher sees the chat's change");
            assert_eq!(o.by_hand.kept.len(), 1, "the watcher put the hand-set speed back");
        }
        let u = undo(film).unwrap();
        assert_eq!(std::fs::read(file(film)).unwrap(), PINNED.as_bytes(), "Undo put the user's edit back");
        save(film, u.took_back.as_ref().expect("Undo says what it took back"), &u.revision).unwrap();
        (std::fs::read(file(film)).unwrap(), u, chat)
    };
    let (unseen, u, chat) = redo(false);
    let now: Value = serde_json::from_slice(&unseen).unwrap();
    let clip = &now["tracks"][0]["items"][0];
    assert_eq!(clip["speed"], json!(1.0), "Redo put the chat's speed over the user's hand-set one");
    assert_eq!(clip["effects"]["set_by_hand"], json!(["exposure", "item.speed"]), "still listed as set by hand");
    assert_eq!(clip["effects"]["warmth"], json!(0.5), "the chat's own change is back");
    // The revision Undo answers with is still the file's (the chat's write), which the dock compares
    // with its own to say Undo took back a change it never showed.
    assert_eq!(u.took_back_revision, revision_of(&chat));
    let (seen_first, _, _) = redo(true);
    assert_eq!(String::from_utf8(unseen).unwrap(), String::from_utf8(seen_first).unwrap(), "Redo's edit is the one the watcher would have written");
}

/// fix/083-redo-relist (0.8.3): the chat writes the clip's effects without `set_by_hand` and changes
/// nothing the user set by hand, and Ctrl+Z comes before the watcher's look, then Ctrl+Y. A write
/// that leaves the list out releases nothing (keep-list): the watcher writes the list back, and Redo
/// must put the change back the same way, the list and the user's values with it. (Before, Redo kept
/// the watcher's merge only when a value was put back, so it saved the chat's write as it was and
/// the pins were gone without a word.)
#[test]
fn redo_of_a_chat_write_without_the_list_undo_took_back_unseen_keeps_the_list() {
    const PINNED: &str = r#"{ "version": 1, "fps": 30, "tracks": [
  { "id": "V1", "kind": "video", "items": [
    { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0, "speed": 1,
      "effects": { "exposure": 0.4, "warmth": 0.1, "set_by_hand": ["exposure", "item.speed"] } } ] } ] }"#;
    // The film's edit after Ctrl+Z and Ctrl+Y, the watcher looking first or not.
    let redo = |watcher_first: bool| -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        std::fs::create_dir_all(file(film).parent().unwrap()).unwrap();
        std::fs::write(file(film), PINNED).unwrap();
        load(film).unwrap();
        // The chat warms the clip (not set by hand) and writes its effects without the list.
        let mut v: Value = serde_json::from_str(PINNED).unwrap();
        v["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.5);
        v["tracks"][0]["items"][0]["effects"].as_object_mut().unwrap().remove("set_by_hand");
        std::fs::write(file(film), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
        if watcher_first {
            let o = outside_change(film).expect("the watcher sees the chat's change");
            assert_eq!(o.by_hand.relisted, ["c1"], "the watcher put the list back");
            assert!(o.by_hand.kept.is_empty(), "no value to put back");
        }
        let u = undo(film).unwrap();
        assert_eq!(std::fs::read(file(film)).unwrap(), PINNED.as_bytes(), "Undo put the user's edit back");
        save(film, u.took_back.as_ref().expect("Undo says what it took back"), &u.revision).unwrap();
        std::fs::read(file(film)).unwrap()
    };
    let unseen = redo(false);
    let now: Value = serde_json::from_slice(&unseen).unwrap();
    let clip = &now["tracks"][0]["items"][0];
    assert_eq!(clip["effects"]["set_by_hand"], json!(["exposure", "item.speed"]), "Redo left the list out: the user's pins are gone");
    assert_eq!((clip["effects"]["exposure"].clone(), clip["speed"].clone()), (json!(0.4), json!(1.0)), "the user's hand-set values");
    assert_eq!(clip["effects"]["warmth"], json!(0.5), "the chat's own change is back");
    let seen_first = redo(true);
    assert_eq!(String::from_utf8(unseen).unwrap(), String::from_utf8(seen_first).unwrap(), "Redo's edit is the one the watcher would have written");
}

/// For a test: Windows refuses new files in `dir` (a deny rule for everyone) until this is dropped.
#[cfg(windows)]
struct NoNewFiles(std::path::PathBuf);

#[cfg(windows)]
impl NoNewFiles {
    fn on(dir: &Path) -> Self {
        let out = std::process::Command::new("icacls").arg(dir).args(["/deny", "*S-1-1-0:(WD)"]).output().unwrap();
        assert!(out.status.success(), "icacls: {}", String::from_utf8_lossy(&out.stdout));
        let guard = NoNewFiles(dir.to_path_buf());
        assert!(std::fs::write(dir.join("probe"), b"").is_err(), "Windows still lets a file be made in {}", dir.display());
        guard
    }
}

#[cfg(windows)]
impl Drop for NoNewFiles {
    fn drop(&mut self) {
        let _ = std::process::Command::new("icacls").arg(&self.0).args(["/remove:d", "*S-1-1-0"]).output();
    }
}

#[cfg(windows)]
const NOT_KEPT_BEFORE_CHAT: &str =
    "Your edit from before the chat's change couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.";

/// pp-082-kept-before-chat (0.8.2): the edit as it was before the chat's change can't be kept as a
/// version (Windows refuses new files in edit\.versions). Reading the edit says so, and Undo still
/// goes back to it: to your own last change, not past it to the one before (before 0.8.2 nothing
/// said so, and Undo put back the one before).
#[cfg(windows)]
#[test]
fn an_edit_before_the_chats_change_that_cant_be_kept_is_said_and_undo_still_goes_back_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    assert_eq!(versions(film).len(), 1);
    let mut chat = t.clone();
    chat.markers[0].name = "The chat's".into();
    let blocked = NoNewFiles::on(&versions_dir(film));
    std::fs::write(file(film), to_bytes(&chat).unwrap()).unwrap();
    let opened = load(film).unwrap();
    assert_eq!(opened.timeline.as_ref(), Some(&chat));
    assert_eq!(opened.not_kept.as_deref(), Some(NOT_KEPT_BEFORE_CHAT), "reading the edit didn't say the edit before the chat's change wasn't kept");
    assert!(opened.can_undo);
    assert_eq!(versions(film).len(), 1, "a version was kept after all");
    let u = undo(film).unwrap();
    assert_eq!(u.revision, mine.revision, "Undo went past your own last change");
    assert_eq!(u.took_back.as_ref(), Some(&chat));
    assert!(u.can_undo);
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision);
    assert!(!u.can_undo);
    drop(blocked);
}

/// The same through the watcher, which says it with the change it reports. Once Windows lets files
/// be made there again, your next change keeps the held edit first and then the chat's, so Undo
/// goes back through them in order.
#[cfg(windows)]
#[test]
fn the_watcher_says_an_edit_it_couldnt_keep_and_the_next_keep_puts_it_first() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    let mut chat = t.clone();
    chat.markers[0].name = "The chat's".into();
    let blocked = NoNewFiles::on(&versions_dir(film));
    std::fs::write(file(film), to_bytes(&chat).unwrap()).unwrap();
    let o = outside_change(film).expect("the watcher didn't see the chat's change");
    assert_eq!(o.revision, revision_of(&to_bytes(&chat).unwrap()));
    assert_eq!(o.not_kept.as_deref(), Some(NOT_KEPT_BEFORE_CHAT), "the watcher didn't say the edit before the chat's change wasn't kept");
    drop(blocked);
    let mut next = chat.clone();
    next.markers[0].name = "Next".into();
    let saved = save(film, &next, &o.revision).unwrap();
    assert_eq!(saved.not_kept, None);
    assert_eq!(versions(film).len(), 3, "the held edit and the chat's weren't both kept");
    let back: Vec<String> = (0..3).map(|_| undo(film).unwrap().revision).collect();
    assert_eq!(back, vec![o.revision.clone(), mine.revision.clone(), first.revision.clone()], "Undo didn't go back through them in order");
}

/// A save whose earlier edit can't be made a version once the new edit has replaced it (here the
/// earlier edit written beside the versions is gone by then: another program cleared it away): the
/// save stands and says so, and Undo goes back to that earlier edit (before 0.8.2 the save failed
/// though it had written the edit, and Undo lost the earlier one).
#[test]
fn an_edit_a_save_replaced_that_cant_be_kept_is_said_and_undo_still_goes_back_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    let versions_at = versions_dir(film);
    WHILE_WRITING.lock().unwrap().insert(
        film.to_path_buf(),
        Box::new(move || {
            for e in std::fs::read_dir(&versions_at).unwrap().flatten() {
                if !e.file_name().to_string_lossy().starts_with("timeline-") {
                    std::fs::remove_file(e.path()).unwrap();
                }
            }
        }),
    );
    t.markers[0].name = "Next".into();
    let next = save(film, &t, &mine.revision).expect("the save failed, though it wrote the edit");
    assert_eq!(std::fs::read(file(film)).unwrap(), to_bytes(&t).unwrap());
    let words = next.not_kept.expect("the save didn't say its earlier edit wasn't kept");
    assert!(
        words.starts_with("Your edit from before this change couldn't be kept in edit\\.versions: ") && words.ends_with(" Undo still goes back to it until you close Reelwright."),
        "the save said {words:?}"
    );
    assert!(next.can_undo);
    assert_eq!(versions(film).len(), 1, "the earlier edit was kept after all");
    let u = undo(film).unwrap();
    assert_eq!(u.revision, mine.revision, "Undo went past the edit the save replaced");
    assert_eq!(undo(film).unwrap().revision, first.revision);
}

/// Two chat changes in a row while edit\.versions takes no new files: both earlier edits are
/// held, and Undo goes back one step at a time, newest first, never bringing back a chat change it
/// already went past (pro-post's review of cc94bbe: Undo taking the oldest held edit passed every
/// other test).
#[cfg(windows)]
#[test]
fn two_held_edits_undo_goes_back_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    let mut c1 = t.clone();
    c1.markers[0].name = "Chat 1".into();
    let mut c2 = t.clone();
    c2.markers[0].name = "The chat's second".into();
    let blocked = NoNewFiles::on(&versions_dir(film));
    std::fs::write(file(film), to_bytes(&c1).unwrap()).unwrap();
    let o1 = outside_change(film).expect("the watcher didn't see the chat's first change");
    assert!(o1.not_kept.is_some(), "the first change didn't say its earlier edit wasn't kept");
    std::fs::write(file(film), to_bytes(&c2).unwrap()).unwrap();
    let o2 = outside_change(film).expect("the watcher didn't see the chat's second change");
    assert!(o2.not_kept.is_some(), "the second change didn't say its earlier edit wasn't kept");
    let back: Vec<String> = (0..3).map(|_| undo(film).unwrap().revision).collect();
    assert_eq!(back, vec![o1.revision.clone(), mine.revision.clone(), first.revision.clone()], "Undo didn't go back one step at a time, newest first");
    drop(blocked);
}

/// The same two held edits, then Windows lets files be made again and your next change keeps
/// them, oldest first, before the edit it replaced: Undo then goes back through all four in order
/// (pro-post's review of cc94bbe: held edits kept newest first passed every other test).
#[cfg(windows)]
#[test]
fn two_held_edits_are_kept_in_order_once_files_can_be_made() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    let mut c1 = t.clone();
    c1.markers[0].name = "Chat 1".into();
    let mut c2 = t.clone();
    c2.markers[0].name = "The chat's second".into();
    let blocked = NoNewFiles::on(&versions_dir(film));
    std::fs::write(file(film), to_bytes(&c1).unwrap()).unwrap();
    let o1 = outside_change(film).expect("the watcher didn't see the chat's first change");
    std::fs::write(file(film), to_bytes(&c2).unwrap()).unwrap();
    let o2 = outside_change(film).expect("the watcher didn't see the chat's second change");
    drop(blocked);
    let mut next = c2.clone();
    next.markers[0].name = "Next".into();
    let saved = save(film, &next, &o2.revision).unwrap();
    assert_eq!(saved.not_kept, None);
    assert_eq!(versions(film).len(), 4, "the held edits weren't all kept");
    let back: Vec<String> = (0..4).map(|_| undo(film).unwrap().revision).collect();
    assert_eq!(back, vec![o2.revision.clone(), o1.revision.clone(), mine.revision.clone(), first.revision.clone()], "the held edits weren't kept in order");
}

/// A film with no kept version yet, whose first chat change can't keep the edit before it: the
/// held edit is Undo's only step. can_undo says so (the dock's Undo button follows it), Undo puts
/// it back, and then there is nothing left (pro-post's review of cc94bbe: can_undo ignoring held
/// edits passed every other test).
#[cfg(windows)]
#[test]
fn a_held_edit_alone_is_an_undo_step_and_can_undo_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    assert!(versions(film).is_empty());
    std::fs::create_dir_all(versions_dir(film)).unwrap();
    let blocked = NoNewFiles::on(&versions_dir(film));
    t.markers[0].name = "The chat's".into();
    std::fs::write(file(film), to_bytes(&t).unwrap()).unwrap();
    let opened = load(film).unwrap();
    assert!(opened.not_kept.is_some(), "reading the edit didn't say the edit before the chat's change wasn't kept");
    assert!(opened.can_undo, "Undo has the held edit to put back, but can_undo said no");
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision);
    assert!(!u.can_undo);
    drop(blocked);
}

/// An earlier edit Undo can't read as an edit, which Windows won't let it move aside (another
/// program has it open, letting it be read but not moved), with a readable one behind it: Undo
/// passes it by where it is and puts back the one behind, and can_undo agrees at every step (before
/// 0.8.2 Undo stopped there with the move's error, "could not use a folder", while Undo stayed on).
#[cfg(windows)]
#[test]
fn an_unreadable_earlier_edit_that_cant_be_moved_aside_is_passed_by_and_can_undo_agrees() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).unwrap();
    t.markers[0].name = "Next".into();
    save(film, &t, &mine.revision).unwrap();
    // The newest version (your edit "Mine") torn, and held open: read sharing only, so it can be
    // read but not moved.
    let newest = versions(film).last().unwrap().1.clone();
    std::fs::write(&newest, b"{\"version\": 1, \"tra").unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&newest).unwrap();
    assert!(std::fs::rename(&newest, film.join("probe.json")).is_err(), "Windows let the held version be moved");
    assert!(can_undo(film), "can_undo says no though a readable edit is behind the torn one");
    let u = undo(film).expect("Undo stopped at the version it can't read or move");
    assert_eq!(u.revision, first.revision, "Undo didn't put back the readable edit behind the torn one");
    assert!(newest.exists(), "the held version was moved");
    // Only the torn one is left: the button is off, and Undo says Nothing to undo.
    assert!(!u.can_undo, "Undo's answer offers Undo with only the torn version left");
    assert!(!can_undo(film));
    let e = undo(film).unwrap_err();
    assert_eq!(e.title, "Nothing to undo", "{}: {}", e.title, e.detail);
    // Once it can be moved, Undo sets it aside as before.
    drop(held);
    assert_eq!(undo(film).unwrap_err().title, "Nothing to undo");
    assert!(!newest.exists() && film.join(VERSIONS).join(format!("unreadable-{}", newest.file_name().unwrap().to_string_lossy())).exists());
}

/// The edit's JSON with every object's keys written in reverse order, compact.
fn keys_reversed(v: &Value) -> String {
    match v {
        Value::Object(m) => format!("{{{}}}", m.iter().rev().map(|(k, v)| format!("{}:{}", Value::String(k.clone()), keys_reversed(v))).collect::<Vec<_>>().join(",")),
        Value::Array(a) => format!("[{}]", a.iter().map(keys_reversed).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

/// The chat writes the edit as it already is, laid out its own way: compact, with every object's
/// fields in another order, and pretty with Windows line ends. Nothing changed, so the watcher
/// reports nothing, no version is kept, Undo isn't offered for it, the revision stays (the
/// preview isn't an older edit), and the dock's next save, on the revision it had, is taken
/// (before 0.8.2 the engine compared the file's bytes: each was "The chat changed the edit", with
/// an Undo step that changed nothing).
#[test]
fn the_chat_writing_the_edit_as_it_is_laid_out_its_own_way_is_no_change() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    assert_eq!(outside_change(film), None, "the first look only remembers the edit");
    let as_value = serde_json::to_value(&t).unwrap();
    let pretty_crlf = String::from_utf8(to_bytes(&t).unwrap()).unwrap().replace('\n', "\r\n");
    let layouts = [("compact", serde_json::to_vec(&t).unwrap()), ("with its fields in another order", keys_reversed(&as_value).into_bytes()), ("pretty, with Windows line ends", pretty_crlf.into_bytes())];
    for (how, bytes) in layouts {
        assert_ne!(bytes, std::fs::read(file(film)).unwrap(), "{how}: the layout is the file's own");
        std::fs::write(file(film), &bytes).unwrap();
        assert_eq!(outside_change(film), None, "the watcher reported the edit written {how} as the chat's change");
        let opened = load(film).unwrap();
        assert_eq!(opened.revision, first.revision, "the edit written {how} has another revision");
        assert!(!opened.can_undo, "the edit written {how} made an Undo step");
        assert!(versions(film).is_empty(), "the edit written {how} was kept as a version");
    }
    // The dock saves the edit as it is (over the chat's layout): no change, no Undo step.
    let same = save(film, &t, &first.revision).expect("the dock's save of the same edit was refused");
    assert_eq!(same.revision, first.revision);
    assert!(!same.can_undo && versions(film).is_empty(), "the dock's save of the same edit made an Undo step");
    t.markers[0].name = "Mine".into();
    let mine = save(film, &t, &first.revision).expect("the dock's next save, on the revision it had, was refused");
    assert!(mine.can_undo);
    assert_eq!(versions(film).len(), 1);
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision);
    assert_eq!(parse(&std::fs::read(file(film)).unwrap()).unwrap(), parse(SAMPLE.as_bytes()).unwrap());
    // A real change by the chat is still one. The chat kept its own copy of the edit first (compact):
    // that is the Undo step, and the watcher doesn't keep the same edit again.
    let ours = std::fs::read(file(film)).unwrap();
    std::fs::create_dir_all(film.join(VERSIONS)).unwrap();
    std::fs::write(film.join(VERSIONS).join("timeline-1.json"), serde_json::to_vec(&parse(&ours).unwrap()).unwrap()).unwrap();
    let mut chat = parse(SAMPLE.as_bytes()).unwrap();
    chat.markers[0].name = "The chat's".into();
    std::fs::write(file(film), serde_json::to_vec(&chat).unwrap()).unwrap();
    let o = outside_change(film).expect("the watcher missed a real change by the chat");
    assert_eq!(o.revision, revision_of(&to_bytes(&chat).unwrap()));
    assert_eq!(versions(film).len(), 1, "the edit the chat had already kept was kept again: an Undo step that changes nothing");
}

/// The chat writes the edit as it is with its whole numbers written as floats (`6.0`, `2e0`, as a
/// writer that keeps numbers as floats does) where the model keeps values as they are: an item of a
/// kind it doesn't know, a key it doesn't know, a clip's effects. The same edit: the watcher reports
/// nothing and no version is kept (before, `6` and `6.0` hashed apart there, so this was "The chat
/// changed the edit" with an Undo step that changed nothing). Another number is still a change.
#[test]
fn the_chat_writing_whole_numbers_as_floats_is_no_change() {
    let floats = SAMPLE
        .replacen(r#""at": 3, "duration": 2, "sides": 6"#, r#""at": 3.0, "duration": 2e0, "sides": 6.0"#, 1)
        .replacen(r#""keep": [1, 2]"#, r#""keep": [1.0, 2.0]"#, 1)
        .replacen(r#""gain_db": -3"#, r#""gain_db": -3.0"#, 1);
    assert_eq!(floats.matches(".0").count() - SAMPLE.matches(".0").count(), 5, "the sample changed: {floats}");
    assert_eq!(revision_of(floats.as_bytes()), revision_of(SAMPLE.as_bytes()));
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    assert_eq!(outside_change(film), None, "the first look only remembers the edit");
    std::fs::write(file(film), &floats).unwrap();
    assert_eq!(outside_change(film), None, "the watcher reported whole numbers written as floats as the chat's change");
    assert_eq!(load(film).unwrap().revision, first.revision);
    assert!(versions(film).is_empty(), "the same edit was kept as a version");
    // Another number is another edit.
    let other = floats.replacen(r#""sides": 6.0"#, r#""sides": 6.25"#, 1);
    std::fs::write(file(film), &other).unwrap();
    assert!(outside_change(film).is_some(), "the watcher missed the chat's change of a number");
    assert_ne!(revision_of(other.as_bytes()), first.revision);
}

/// Every answer says whether Undo can go back, so the Edit dock's Undo is offered exactly when
/// Ctrl+Z would put an earlier edit back: after a change, after the chat's change, on opening a film
/// that kept versions from before; not for a film's first edit (the Studio's or the chat's), not
/// once Undo has gone all the way back, and not when the only kept version can't be read.
#[test]
fn every_answer_says_whether_undo_can_go_back() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    assert!(!load(film).unwrap().can_undo, "a film with no edit");
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    assert!(!first.can_undo, "a film's first edit has nothing before it");
    t.markers[0].name = "Bridge".into();
    let second = save(film, &t, &first.revision).unwrap();
    assert!(second.can_undo, "a change keeps the edit before it");
    assert!(save(film, &t, &second.revision).unwrap().can_undo, "the same edit saved again");
    // Opened again (as in a new session): the versions on disk are Undo's steps.
    assert!(load(film).unwrap().can_undo);
    // Undo all the way back says so with its answer, and Undo again is refused.
    let back = undo(film).unwrap();
    assert_eq!(back.revision, first.revision);
    assert!(!back.can_undo, "Undo back to the first edit has nothing further back");
    assert_eq!(undo(film).unwrap_err().title, "Nothing to undo");
    assert!(!load(film).unwrap().can_undo);
    // Redo (the Studio saves the undone edit again) gives the same revision, and a step back.
    let again = save(film, &t, &first.revision).unwrap();
    assert_eq!(again.revision, second.revision, "the same edit has the same revision");
    assert!(again.can_undo);
    // The chat's change keeps the edit before it.
    assert_eq!(changed_outside(film), None);
    // (A name of another length: the watcher notices a write by its size and time.)
    let mut chat = t.clone();
    chat.markers[0].name = "The chat's own name".into();
    std::fs::write(film.join(FILE), to_bytes(&chat).unwrap()).unwrap();
    assert!(changed_outside(film).is_some());
    assert!(load(film).unwrap().can_undo);
    assert_eq!(undo(film).unwrap().revision, second.revision);

    // The chat writes a film's first edit: no earlier edit is kept, so there is nothing to undo.
    let first_by_chat = tempfile::tempdir().unwrap();
    let other = first_by_chat.path();
    assert!(!load(other).unwrap().can_undo);
    std::fs::create_dir_all(other.join("edit")).unwrap();
    std::fs::write(other.join(FILE), to_bytes(&t).unwrap()).unwrap();
    assert!(changed_outside(other).is_some());
    let opened = load(other).unwrap();
    assert!(opened.timeline.is_some() && !opened.can_undo, "the chat's first edit has nothing before it");
    assert_eq!(undo(other).unwrap_err().title, "Nothing to undo");

    // A kept version this Reelwright can't read is no step back: Undo would set it aside and find
    // nothing. Under a readable one, the readable one counts.
    let torn = tempfile::tempdir().unwrap();
    let broken = torn.path();
    let r = save(broken, &t, "").unwrap();
    std::fs::create_dir_all(broken.join(VERSIONS)).unwrap();
    std::fs::write(broken.join(VERSIONS).join("timeline-1.json"), b"{ not json").unwrap();
    assert!(!load(broken).unwrap().can_undo, "only an unreadable version");
    assert_eq!(undo(broken).unwrap_err().title, "Nothing to undo");
    assert!(broken.join(VERSIONS).join("unreadable-timeline-1.json").exists());
    std::fs::write(broken.join(VERSIONS).join("timeline-2.json"), to_bytes(&chat).unwrap()).unwrap();
    std::fs::write(broken.join(VERSIONS).join("timeline-3.json"), b"{ torn").unwrap();
    assert!(load(broken).unwrap().can_undo, "a readable version under an unreadable newer one");
    let u = undo(broken).unwrap();
    assert_ne!(u.revision, r.revision);
    assert!(!u.can_undo);
}

/// A kept version that is there but can't be opened (another program has it open, as Windows lets a
/// program do) stops Undo, which says so, and counts as a step for can_undo. Undo skipping it would
/// put back an older edit, and this one would come back after that once it could be opened.
#[cfg(windows)]
#[test]
fn a_version_another_program_has_open_stops_undo_and_still_counts() {
    use std::os::windows::fs::OpenOptionsExt;
    // Opened with no sharing: until it is closed, nothing else can open it.
    let hold = |f: &Path| std::fs::OpenOptions::new().read(true).share_mode(0).open(f).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Second".into();
    let second = save(film, &t, &first.revision).unwrap();
    t.markers[0].name = "Third".into();
    let third = save(film, &t, &second.revision).unwrap();
    let newest = film.join(VERSIONS).join("timeline-2.json");
    assert_eq!(revision_of(&std::fs::read(&newest).unwrap()), second.revision, "the newest version is the second edit");
    let held = hold(&newest);
    assert!(std::fs::read(&newest).is_err(), "the version can still be opened, so this shows nothing");
    assert!(can_undo(film), "a version Undo stops at counts");
    assert!(load(film).unwrap().can_undo);
    let e = undo(film).unwrap_err();
    assert_eq!(e.title, "Undo can't open the earlier edit");
    assert!(e.detail.contains("timeline-2.json") && e.detail.contains("another program has it open"), "{}", e.detail);
    // Nothing skipped, nothing set aside, the edit as it was.
    assert_eq!(load(film).unwrap().revision, third.revision);
    assert_eq!(versions(film).len(), 2);
    assert!(!film.join(VERSIONS).join("unreadable-timeline-2.json").exists());
    drop(held);
    // Once it can be opened, Undo goes back a step at a time, in order.
    let u = undo(film).unwrap();
    assert_eq!(u.revision, second.revision);
    assert!(u.can_undo);
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision);
    assert!(!u.can_undo);

    // The only version, held open: Undo is offered (Ctrl+Z doesn't say "Nothing to undo") and says why.
    let only = tempfile::tempdir().unwrap();
    let film = only.path();
    let a = save(film, &t, "").unwrap();
    t.markers[0].name = "Fourth".into();
    save(film, &t, &a.revision).unwrap();
    let held = hold(&film.join(VERSIONS).join("timeline-1.json"));
    assert!(load(film).unwrap().can_undo, "the only version, held open");
    assert_eq!(undo(film).unwrap_err().title, "Undo can't open the earlier edit");
    drop(held);
    let u = undo(film).unwrap();
    assert_eq!(u.revision, a.revision);
    assert!(!u.can_undo);
}

/// A folder by a version's name stops Undo like a version it can't open, in its own words (move the
/// folder, not "close the other program"), and counts for can_undo the same way.
#[test]
fn a_folder_named_as_a_version_stops_undo_in_its_own_words() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Second".into();
    let second = save(film, &t, &first.revision).unwrap();
    let folder = film.join(VERSIONS).join("timeline-9.json");
    std::fs::create_dir(&folder).unwrap();
    assert!(can_undo(film) && load(film).unwrap().can_undo, "Undo is offered, so Ctrl+Z says why");
    let e = undo(film).unwrap_err();
    assert_eq!(e.title, "Undo can't open the earlier edit");
    assert!(e.detail.contains("timeline-9.json is a folder"), "{}", e.detail);
    assert!(e.fix.starts_with("Move that folder out of edit") && !e.fix.contains("another program"), "{}", e.fix);
    // Nothing skipped: the edit is as it was, and the earlier edit is still kept.
    assert_eq!(load(film).unwrap().revision, second.revision);
    assert_eq!(versions(film).len(), 2);
    std::fs::remove_dir(&folder).unwrap();
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision);
    assert!(!u.can_undo);
}

/// Set for the copy of this test program that `run_on_its_own` starts.
const ON_ITS_OWN: &str = "RW_TIMELINE_TEST_ON_ITS_OWN";

/// Runs `test` (an ignored test in this module) in a copy of this test program, and stops it if it
/// hasn't finished in `secs`: an Undo that went round for ever would otherwise hold the timeline's
/// lock and stall every test after it. Panics with the copy's output when it fails or runs over.
fn run_on_its_own(test: &str, secs: u64) -> String {
    let module = module_path!().split_once("::").map_or(module_path!(), |(_, m)| m);
    let name = format!("{module}::{test}");
    let out = tempfile::NamedTempFile::new().unwrap();
    let mut copy = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name.as_str(), "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env(ON_ITS_OWN, "1")
        // One handle for both (a clone shares its place in the file), so neither writes over the other.
        .stdout(out.as_file().try_clone().unwrap())
        .stderr(out.as_file().try_clone().unwrap())
        .spawn()
        .unwrap();
    let began = std::time::Instant::now();
    let finished = loop {
        if let Some(status) = copy.try_wait().unwrap() {
            break Some(status);
        }
        if began.elapsed() > std::time::Duration::from_secs(secs) {
            let _ = copy.kill();
            let _ = copy.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let said = std::fs::read_to_string(out.path()).unwrap_or_default();
    match finished {
        Some(s) if s.success() && said.contains("1 passed") => said,
        Some(s) => panic!("{name} failed on its own ({s}):\n{said}"),
        None => panic!("{name} was still going after {secs} s, so it was stopped (an Undo that never ends would do this):\n{said}"),
    }
}

/// The newest kept versions are links to nothing (listed, but what they point at isn't there): a
/// folder junction always, and a file link where the account may make one. Undo passes each by once
/// and puts back the one before, within a few seconds, and can_undo agrees
/// with Undo before and after. Undo used to list the versions again after each one it passed, find
/// the link again, and go round for ever holding the timeline's lock.
#[cfg(windows)]
#[test]
fn undo_passes_a_link_to_nothing_once() {
    let said = run_on_its_own("undo_with_a_link_to_nothing", 10);
    print!("{said}");
}

#[cfg(windows)]
#[test]
#[ignore = "run on its own, with a time limit, by undo_passes_a_link_to_nothing_once"]
fn undo_with_a_link_to_nothing() {
    if std::env::var_os(ON_ITS_OWN).is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let mut t = parse(SAMPLE.as_bytes()).unwrap();
    let first = save(film, &t, "").unwrap();
    t.markers[0].name = "Second".into();
    let second = save(film, &t, &first.revision).unwrap();
    // The newest versions are links to nothing, of both kinds Undo meets: timeline-8.json a folder
    // junction (anyone can make one; it reads as not allowed, and only its target says it's gone),
    // and timeline-9.json a file link (it reads as not found), where the account may make one
    // (Windows wants Developer Mode or an elevated prompt for it).
    let gone = film.join("not-there.json");
    let junction = film.join(VERSIONS).join("timeline-8.json");
    // cmd reads the "/" in edit/.versions as a switch: give it the path with "\" only.
    let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(win(&junction)).arg(win(&gone)).output().unwrap();
    assert!(made.status.success(), "mklink /J: {}", String::from_utf8_lossy(&made.stderr));
    let file_link = film.join(VERSIONS).join("timeline-9.json");
    let mut links = vec![junction];
    match std::os::windows::fs::symlink_file(&gone, &file_link) {
        Ok(()) => {
            links.push(file_link);
            println!("timeline-8.json is a folder junction to nothing, timeline-9.json a file link to nothing");
        }
        Err(e) if e.raw_os_error() == Some(1314) => println!("timeline-8.json is a folder junction to nothing (this account may not make file links)"),
        Err(e) => panic!("making the file link: {e}"),
    }
    for l in &links {
        assert!(std::fs::symlink_metadata(l).is_ok() && std::fs::metadata(l).is_err(), "{} points at something", l.display());
    }
    let newest = if links.len() == 2 { 9 } else { 8 };
    assert_eq!(versions(film).last().map(|(n, _)| *n), Some(newest), "a link is the newest version listed");
    // The first edit is kept behind them: a step back, which Undo takes.
    let opened = load(film).unwrap();
    assert!(opened.revision == second.revision && opened.can_undo && can_undo(film));
    let u = undo(film).unwrap();
    assert_eq!(u.revision, first.revision, "Undo put back the edit before the links");
    // Only the links are left: no step back, and Undo says so.
    assert!(!u.can_undo && !can_undo(film) && !load(film).unwrap().can_undo);
    assert_eq!(undo(film).unwrap_err().title, "Nothing to undo");
    assert_eq!(load(film).unwrap().revision, first.revision);
    // The links are left where they were: Undo doesn't tidy what it didn't make.
    assert!(links.iter().all(|l| std::fs::symlink_metadata(l).is_ok()));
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

    // Save over the revision it was opened at, with a marker added so the save writes the file
    // through the model (the edit as it is, laid out another way, is no change since 0.8.2): every
    // item's effects come back exactly as written.
    let mut changed = t.clone();
    changed.markers.push(Marker { at: 1.0, name: "Doors open".into(), color: String::new(), extra: Map::new() });
    let saved = save(film, &changed, &opened.revision).unwrap();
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
    assert_eq!(again.timeline.as_ref(), Some(&changed));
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

    // 2. The chat rewrites the sound's effects without the list (0.9.0): leaving the list out
    // releases nothing, so the user's cleanup comes back and the list is written back.
    chat_writes(&|v| {
        let fx = &mut v["tracks"][2]["items"][0]["effects"];
        fx["audio"]["cleanup"] = json!(0.5);
        fx.as_object_mut().unwrap().remove("set_by_hand");
    });
    let o = outside_change(film).expect("seen");
    assert!(o.by_hand.released.is_empty(), "released by leaving the list out: {:?}", o.by_hand.released);
    assert_eq!(o.by_hand.kept.iter().map(|k| (k.item.as_str(), k.field.as_str())).collect::<Vec<_>>(), vec![("c1a", "audio.cleanup")]);
    assert_eq!(on_disk()["tracks"][2]["items"][0]["effects"], json!({ "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup"] }));
    assert_eq!(outside_change(film), None);

    // 2b. The user asked the chat for less cleanup: it changed the value and wrote the list without
    // the path, so the write stays as it is, and the release is said, quietly.
    chat_writes(&|v| {
        let fx = &mut v["tracks"][2]["items"][0]["effects"];
        fx["audio"]["cleanup"] = json!(0.5);
        fx["set_by_hand"] = json!([]);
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

/// 0.8.3: the chat's short write of a clip's effects (only what it set, no `set_by_hand`) keeps the
/// user's values and the list; a write that keeps the list but leaves a listed value out has it put
/// back. Before, leaving the list out released every pin and the user's values were lost.
#[test]
fn a_short_chat_write_keeps_the_users_values() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let path = film.join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{ "version": 1, "fps": 30, "tracks": [
  { "id": "V1", "kind": "video", "items": [
    { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0,
      "effects": { "exposure": 0.4, "warmth": 0.2, "set_by_hand": ["exposure", "warmth"] } } ] } ] }"#,
    )
    .unwrap();
    load(film).unwrap();
    let on_disk = || -> Value { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
    let chat_writes = |fx: Value| {
        let mut v = on_disk();
        v["tracks"][0]["items"][0]["effects"] = fx;
        std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    };
    // Only the value it set, no list.
    chat_writes(json!({ "contrast": 0.2 }));
    let o = outside_change(film).expect("seen");
    assert_eq!(on_disk()["tracks"][0]["items"][0]["effects"], json!({ "contrast": 0.2, "exposure": 0.4, "warmth": 0.2, "set_by_hand": ["exposure", "warmth"] }), "the user's values were lost");
    assert!(o.by_hand.released.is_empty(), "released by leaving the list out: {:?}", o.by_hand.released);
    assert_eq!(o.by_hand.kept.len(), 2);
    // K7: a list that isn't a list (null, a string) is one left out.
    for odd in [Value::Null, json!("exposure")] {
        chat_writes(json!({ "contrast": 0.3, "exposure": 0.9, "set_by_hand": odd }));
        let o = outside_change(film).expect("seen");
        assert!(o.by_hand.released.is_empty(), "{odd} released {:?}", o.by_hand.released);
        assert_eq!(on_disk()["tracks"][0]["items"][0]["effects"]["exposure"], json!(0.4), "{odd}");
    }
    // An empty list it writes takes them all off: the chat's from then.
    chat_writes(json!({ "contrast": 0.3, "set_by_hand": [] }));
    let o = outside_change(film).expect("seen");
    assert_eq!((o.by_hand.released.len(), on_disk()["tracks"][0]["items"][0]["effects"].get("exposure").cloned()), (2, None));
}

/// 0.8.3: a chat write that keeps the list as it read it but leaves a listed value out has it put back.
#[test]
fn a_write_that_keeps_the_list_but_leaves_a_value_out_has_it_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let film = dir.path();
    let path = film.join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{ "version": 1, "fps": 30, "tracks": [
  { "id": "V1", "kind": "video", "items": [
    { "id": "c1", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 4, "at": 0,
      "effects": { "exposure": 0.4, "warmth": 0.2, "set_by_hand": ["exposure", "warmth"] } } ] } ] }"#,
    )
    .unwrap();
    load(film).unwrap();
    let mut v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    v["tracks"][0]["items"][0]["effects"] = json!({ "contrast": 0.3, "warmth": 0.2, "set_by_hand": ["exposure", "warmth"] });
    std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    let o = outside_change(film).expect("seen");
    let now: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(now["tracks"][0]["items"][0]["effects"], json!({ "contrast": 0.3, "exposure": 0.4, "warmth": 0.2, "set_by_hand": ["exposure", "warmth"] }));
    assert_eq!(o.by_hand.kept.iter().map(|k| k.field.as_str()).collect::<Vec<_>>(), vec!["exposure"]);
}

/// For a test: something that happens while the app is writing a film's edit, after its
/// temporary file is written and before it replaces the edit (the chat writing again, say).
pub(crate) static WHILE_WRITING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Meanwhile>>> =
    std::sync::LazyLock::new(Default::default);
pub(crate) type Meanwhile = Box<dyn FnOnce() + Send>;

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

    /// 0.9.0 review: the chat changes c2's Clean up and keeps the edit open (a reader that doesn't
    /// let it be replaced). Let go within a second, the put-back waits for it; held on, the user is
    /// told plainly, and the next look puts it back once it's let go (before, never).
    #[cfg(windows)]
    #[test]
    fn a_put_back_over_an_edit_the_chat_holds_open_is_tried_again() {
        let f = Film::new(&base());
        let path = f.dir().join(FILE);
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35));
        let held = crate::replace::tests::hold(&path);
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        let o = outside_change(f.dir()).expect("seen");
        release.join().unwrap();
        assert_eq!(item(&f.disk(), 1)["effects"]["audio"]["cleanup"], json!(1), "{:?}", o.by_hand);
        // Held on past the retry.
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let held = crate::replace::tests::hold(&path);
        let o = outside_change(f.dir()).expect("said");
        let [nk] = o.by_hand.not_kept.as_slice() else { panic!("{:?}", o.by_hand) };
        assert!(nk.why.contains("another program has it open") && !nk.why.contains("folder"), "{}", nk.why);
        assert!(outside_change(f.dir()).is_none(), "said again while still held");
        drop(held);
        let o = outside_change(f.dir()).expect("tried again once let go");
        assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "{:?}", o.by_hand);
        assert_eq!(item(&f.disk(), 1)["effects"]["exposure"], json!(0.2));
        // The user's save over a held edit says so plainly.
        let opened = load(f.dir()).unwrap();
        let _held = crate::replace::tests::hold(&path);
        let mut user = f.disk();
        user["tracks"][0]["items"][1]["effects"]["warmth"] = json!(0.1);
        let e = save(f.dir(), &parse(&serde_json::to_vec(&user).unwrap()).unwrap(), &opened.revision).unwrap_err();
        assert_eq!(e.kind, "held", "{e:?}");
    }

    /// 0.9.0 review W1: a put-back already tried for a second while another program holds the edit
    /// is tried once by each later look. The watcher looks twice a second and the docks before
    /// every command, all under the lock every film's edit shares: a second's retry each time
    /// stalled every other film (te measured 19 opens of another film in 5 s instead of about 50).
    /// The quickest of five looks is measured, so a busy test run can't decide it alone.
    #[cfg(windows)]
    #[test]
    fn a_held_put_back_is_tried_once_by_each_later_look() {
        use std::time::{Duration, Instant};
        let f = Film::new(&base());
        let path = f.dir().join(FILE);
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let held = crate::replace::tests::hold(&path);
        let t0 = Instant::now();
        outside_change(f.dir()).expect("said");
        assert!(t0.elapsed() >= Duration::from_millis(900), "the first look tried for {:?}, not a second", t0.elapsed());
        let quickest = (0..5)
            .map(|_| {
                let t = Instant::now();
                assert!(outside_change(f.dir()).is_none(), "said again while still held");
                t.elapsed()
            })
            .min()
            .unwrap();
        assert!(quickest < Duration::from_millis(300), "a look while it's still held took {quickest:?}");
        drop(held);
        let o = outside_change(f.dir()).expect("tried again once let go");
        assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "{:?}", o.by_hand);
        assert_eq!(item(&f.disk(), 1)["effects"]["exposure"], json!(0.2));
    }

    /// W1 as te measured it: film A's put-back is owed and A stays held while the watcher looks at
    /// it twice a second; film B is opened every 100 ms for 5 s. Timing on a quiet machine:
    ///   cargo test -p rw-studio --lib held_film_doesnt_stall -- --ignored --test-threads=1 --nocapture
    #[cfg(windows)]
    #[test]
    #[ignore = "timing: run alone"]
    fn a_held_film_doesnt_stall_another_films_opens() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let a = Film::new(&base());
        let b = Film::new(&base());
        a.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let held = crate::replace::tests::hold(&a.dir().join(FILE));
        outside_change(a.dir()).expect("said");
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let watcher = {
            let (dir, stop) = (a.dir().to_path_buf(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = outside_change(&dir);
                    std::thread::sleep(Duration::from_millis(500));
                }
            })
        };
        let (t0, mut opens, mut waited) = (Instant::now(), 0, Duration::ZERO);
        while t0.elapsed() < Duration::from_secs(5) {
            let t = Instant::now();
            load(b.dir()).unwrap();
            waited += t.elapsed();
            opens += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Ordering::Relaxed);
        watcher.join().unwrap();
        drop(held);
        println!("film B: {opens} opens in 5 s, waiting {:.0}% of the time", waited.as_secs_f64() / 5.0 * 100.0);
        assert!(opens >= 40, "{opens} opens of film B in 5 s");
    }

    /// 0.9.0 review G2: the chat rewrites c2 without its list while another program holds the edit,
    /// so the user's Exposure is owed. The docks show the chat's write, with no list for c2, and the
    /// user changes c2's warmth there: the dock's save lists only "warmth". Once let go, the next
    /// look puts the user's Exposure back, still listed, and says it kept it (before: Exposure
    /// stayed the chat's 0.9 and the dock said the chat took it over, which Undo didn't mend). A
    /// second save from the app's same copy of the edit (it keeps what it sent) carries it too.
    #[cfg(windows)]
    #[test]
    fn a_save_while_a_put_back_is_owed_keeps_the_paths_the_docks_couldnt_show() {
        for saves in [1, 2] {
            let f = Film::new(&base());
            let path = f.dir().join(FILE);
            f.chat_edits(None, |v| {
                let e = &mut v["tracks"][0]["items"][1]["effects"];
                e["exposure"] = json!(0.9);
                e.as_object_mut().unwrap().remove(byhand::BY_HAND);
            });
            let held = crate::replace::tests::hold(&path);
            let o = outside_change(f.dir()).expect("said");
            assert!(!o.by_hand.not_kept.is_empty(), "{:?}", o.by_hand);
            drop(held);
            // The docks read the chat's write; each change lists warmth on c2, as byhand.ts does.
            let opened = load(f.dir()).unwrap();
            let (mut mine, mut revision) = (serde_json::to_value(opened.timeline.unwrap()).unwrap(), opened.revision);
            for n in 1..=saves {
                let e = &mut mine["tracks"][0]["items"][1]["effects"];
                e["warmth"] = json!(0.1 * f64::from(n));
                e[byhand::BY_HAND] = json!(["warmth"]);
                revision = save(f.dir(), &serde_json::from_value(mine.clone()).unwrap(), &revision).unwrap().revision;
            }
            let o = outside_change(f.dir()).expect("looked");
            assert!(o.by_hand.released.is_empty(), "{saves} saves: said as released: {:?}", o.by_hand.released);
            assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "{saves} saves: {:?}", o.by_hand);
            let c2 = item(&f.disk(), 1).clone();
            assert_eq!(c2["effects"]["exposure"], json!(0.2), "{saves} saves");
            assert_eq!(c2["effects"][byhand::BY_HAND], json!(["audio.cleanup", "exposure", "warmth"]), "{saves} saves");
            assert_eq!(c2["effects"]["warmth"], json!(0.1 * f64::from(saves)));
        }
    }

    /// G2's other side: a path the docks did show (the chat's write listed it) and the user took
    /// off in a dock while the put-back was owed stays off: the save doesn't put it back.
    #[cfg(windows)]
    #[test]
    fn a_release_in_a_dock_while_a_put_back_is_owed_stays_a_release() {
        let f = Film::new(&base());
        let path = f.dir().join(FILE);
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let held = crate::replace::tests::hold(&path);
        outside_change(f.dir()).expect("said");
        drop(held);
        let opened = load(f.dir()).unwrap();
        let mut mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
        // Let the AI set Clean up: off the list, the value as it is.
        mine["tracks"][0]["items"][1]["effects"][byhand::BY_HAND] = json!(["exposure"]);
        save(f.dir(), &serde_json::from_value(mine).unwrap(), &opened.revision).unwrap();
        let o = outside_change(f.dir()).expect("looked");
        assert!(o.by_hand.kept.iter().any(|k| k.field == "exposure"), "{:?}", o.by_hand);
        let c2 = item(&f.disk(), 1).clone();
        assert_eq!((c2["effects"]["exposure"].clone(), c2["effects"][byhand::BY_HAND].clone()), (json!(0.2), json!(["exposure"])));
    }

    /// The chat changes c2's Exposure to 0.9 and its Contrast to 0.3, keeping c2's list or leaving
    /// it out, while another program holds the edit: the user's Exposure 0.2 is owed. Then it's let
    /// go. Returns the film and the edit as it was at the start.
    #[cfg(windows)]
    fn owed_after_a_held_chat_write(list_kept: bool) -> (Film, Value) {
        let f = Film::new(&base());
        let start = f.disk();
        f.chat_edits(None, |v| {
            let e = &mut v["tracks"][0]["items"][1]["effects"];
            e["exposure"] = json!(0.9);
            e["contrast"] = json!(0.3);
            if !list_kept {
                e.as_object_mut().unwrap().remove(byhand::BY_HAND);
            }
        });
        let held = crate::replace::tests::hold(&f.dir().join(FILE));
        let o = outside_change(f.dir()).expect("said");
        assert!(!o.by_hand.not_kept.is_empty(), "{:?}", o.by_hand);
        drop(held);
        (f, start)
    }
    /// A dock change on c2's warmth, listed as byhand.ts lists it (`mine` is the docks' copy of the
    /// edit), saved over `revision`.
    #[cfg(windows)]
    fn warmth_by_hand(f: &Film, mine: &mut Value, revision: &str, warmth: f64) -> String {
        let e = &mut mine["tracks"][0]["items"][1]["effects"];
        e["warmth"] = json!(warmth);
        let mut list: Vec<String> = e.get(byhand::BY_HAND).and_then(Value::as_array).map(|l| l.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        if !list.iter().any(|p| p == "warmth") {
            list.push("warmth".into());
            list.sort();
        }
        e[byhand::BY_HAND] = json!(list);
        save(f.dir(), &serde_json::from_value(mine.clone()).unwrap(), revision).unwrap().revision
    }

    /// 0.9.3, G1: after a held chat write, the docks read it and the user changes c2's warmth. Undo
    /// takes back that save and brings back the chat's write with the user's Exposure put back,
    /// listed, and nothing owed (before: the chat's 0.9, still listed as the user's, nothing owed);
    /// the chat's Contrast stays. Undo again takes back the chat's write. With the chat's list kept
    /// and left out, and with Undo before the next look and after it.
    #[cfg(windows)]
    #[test]
    fn undo_after_a_save_while_a_put_back_is_owed_brings_back_the_users_values() {
        for (list_kept, looked) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("list kept: {list_kept}, looked before Undo: {looked}");
            let (f, start) = owed_after_a_held_chat_write(list_kept);
            let opened = load(f.dir()).unwrap();
            let mut mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
            warmth_by_hand(&f, &mut mine, &opened.revision, 0.1);
            if looked {
                let o = outside_change(f.dir()).expect("the look puts Exposure back");
                assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "{case}: {:?}", o.by_hand);
            }
            undo(f.dir()).unwrap();
            let c2 = item(&f.disk(), 1).clone();
            let fx = &c2["effects"];
            assert_eq!((fx["exposure"].clone(), fx["contrast"].clone()), (json!(0.2), json!(0.3)), "{case}: {fx}");
            assert_eq!(fx[byhand::BY_HAND], json!(["audio.cleanup", "exposure"]), "{case}");
            assert!(fx.get("warmth").is_none_or(Value::is_null), "{case}: the save wasn't undone: {fx}");
            assert!(outside_change(f.dir()).is_none(), "{case}: still owed after Undo");
            let again = undo(f.dir()).unwrap();
            assert_eq!(item(&f.disk(), 1), item(&start, 1), "{case}: Undo again");
            assert!(!again.can_undo, "{case}: a third Undo step");
        }
    }

    /// 0.9.3, G3: a dock change saved while the user's values are owed, then the app's same copy
    /// saved again before the next look. The second save writes nothing and leaves them owed, so
    /// the next look puts them back (before: forgotten, and the chat's 0.9 stayed, listed as the
    /// user's). With the chat's list left out, the owed paths the docks couldn't show go on the
    /// second save too, so it is the same edit again.
    #[cfg(windows)]
    #[test]
    fn an_identical_save_while_a_put_back_is_owed_keeps_it_owed() {
        for list_kept in [true, false] {
            let (f, _) = owed_after_a_held_chat_write(list_kept);
            let opened = load(f.dir()).unwrap();
            let mut mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
            let revision = warmth_by_hand(&f, &mut mine, &opened.revision, 0.1);
            let again = save(f.dir(), &serde_json::from_value(mine).unwrap(), &revision).unwrap();
            assert_eq!(again.revision, revision, "list kept: {list_kept}: the identical save wrote");
            let o = outside_change(f.dir()).expect("still owed");
            assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "list kept: {list_kept}: {:?}", o.by_hand);
            assert!(o.by_hand.released.is_empty(), "{:?}", o.by_hand.released);
            let c2 = item(&f.disk(), 1).clone();
            assert_eq!((c2["effects"]["exposure"].clone(), c2["effects"]["contrast"].clone(), c2["effects"]["warmth"].clone()), (json!(0.2), json!(0.3), json!(0.1)), "list kept: {list_kept}");
        }
    }

    /// 0.9.3, G4: the chat's write left c2's list out while the edit was held, so the user's first
    /// save puts Exposure on c2's list for the docks, which couldn't show it. The edit is held
    /// again (the look tries once and says nothing), and the Edit view reloads: it now shows
    /// Exposure pinned. The user lets the AI set it (off the list) and changes warmth. That release
    /// stays (before: the save put Exposure back on the list, and the next look pinned 0.2 again).
    /// The same save from the docks' earlier copy, which never showed the pin, still carries it,
    /// though something else (a render, the Transcript dock) read the edit in between.
    #[cfg(windows)]
    #[test]
    fn a_release_after_the_docks_reload_a_save_made_while_owed_stays_a_release() {
        for reloaded in [true, false] {
            let (f, _) = owed_after_a_held_chat_write(false);
            let opened = load_shown(f.dir()).unwrap();
            let mut mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
            let revision = warmth_by_hand(&f, &mut mine, &opened.revision, 0.1);
            let held = crate::replace::tests::hold(&f.dir().join(FILE));
            assert!(outside_change(f.dir()).is_none(), "reloaded: {reloaded}: said again while held");
            load(f.dir()).unwrap();
            if reloaded {
                let opened = load_shown(f.dir()).unwrap();
                assert_eq!(opened.revision, revision);
                mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
                assert_eq!(item(&mine, 1)["effects"][byhand::BY_HAND], json!(["audio.cleanup", "exposure", "warmth"]), "what the docks now show");
            }
            drop(held);
            let e = &mut mine["tracks"][0]["items"][1]["effects"];
            e["warmth"] = json!(0.2);
            e[byhand::BY_HAND] = if reloaded { json!(["audio.cleanup", "warmth"]) } else { json!(["warmth"]) };
            save(f.dir(), &serde_json::from_value(mine).unwrap(), &revision).unwrap();
            let o = outside_change(f.dir());
            let kept_exposure = o.as_ref().is_some_and(|o| o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"));
            let c2 = item(&f.disk(), 1).clone();
            let fx = &c2["effects"];
            assert_eq!(fx["warmth"], json!(0.2), "reloaded: {reloaded}");
            if reloaded {
                assert!(!kept_exposure, "the user's release was undone: {o:?}");
                assert_eq!((fx["exposure"].clone(), fx[byhand::BY_HAND].clone()), (json!(0.9), json!(["audio.cleanup", "warmth"])), "{fx}");
            } else {
                assert!(kept_exposure, "the docks' earlier copy: {o:?}");
                assert_eq!((fx["exposure"].clone(), fx[byhand::BY_HAND].clone()), (json!(0.2), json!(["audio.cleanup", "exposure", "warmth"])), "{fx}");
            }
        }
    }

    /// 0.9.3, W2: the user's values are owed (a look tried the held edit for a second) and the edit
    /// is still held. A dock save is refused at once and says the file is still open (before: it
    /// waited another second, under the lock every film's edit shares, and then said it had tried
    /// again). Nothing is lost: once the file is let go the same save goes through, and the next
    /// look puts the user's Exposure back. The quickest of five saves is measured, so a busy test
    /// run can't decide it alone.
    #[cfg(windows)]
    #[test]
    fn a_save_over_an_edit_known_to_be_held_is_refused_at_once() {
        use std::time::{Duration, Instant};
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let held = crate::replace::tests::hold(&f.dir().join(FILE));
        outside_change(f.dir()).expect("said");
        let opened = load(f.dir()).unwrap();
        let mut mine = serde_json::to_value(opened.timeline.unwrap()).unwrap();
        mine["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.1);
        let mine: Timeline = serde_json::from_value(mine).unwrap();
        let (quickest, e) = (0..5)
            .map(|_| {
                let t = Instant::now();
                let e = save(f.dir(), &mine, &opened.revision).map(|_| ()).unwrap_err();
                (t.elapsed(), e)
            })
            .min_by_key(|(took, _)| *took)
            .unwrap();
        assert_eq!(e.kind, "held", "{e:?}");
        assert!(quickest < Duration::from_millis(300), "a save over an edit known to be held took {quickest:?}");
        assert!(e.detail.contains("still has") && !e.detail.contains("tried again") && !e.fix.contains("tries again"), "{e:?}");
        assert_eq!(item(&f.disk(), 1)["effects"]["exposure"], json!(0.9), "written though held");
        drop(held);
        save(f.dir(), &mine, &opened.revision).unwrap();
        let o = outside_change(f.dir()).expect("the next look puts it back");
        assert!(o.by_hand.kept.iter().any(|k| k.item == "c2" && k.field == "exposure"), "{:?}", o.by_hand);
        let now = f.disk();
        assert_eq!((item(&now, 1)["effects"]["exposure"].clone(), item(&now, 0)["effects"]["warmth"].clone()), (json!(0.2), json!(0.1)));
    }

    type Writer = std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>;

    /// The chat's next write as the reviewer's holding writer makes it (contrast 0.77 on c2): it
    /// takes hold of the edit as the app's copy is written, and writes 300 ms into the retries.
    #[cfg(windows)]
    fn chat_holds_and_writes(f: &Film) -> Writer {
        let mut v = f.disk();
        v["tracks"][0]["items"][1]["effects"]["contrast"] = json!(0.77);
        let (path, bytes) = (f.dir().join(FILE), serde_json::to_vec_pretty(&v).unwrap());
        let writer = Writer::default();
        let w = writer.clone();
        WHILE_WRITING.lock().unwrap().insert(
            f.dir().to_path_buf(),
            Box::new(move || *w.lock().unwrap() = Some(crate::replace::tests::write_while_holding(&path, bytes, std::time::Duration::from_millis(300)))),
        );
        writer
    }
    fn written(w: Writer) {
        w.lock().unwrap().take().expect("the app wrote its copy").join().unwrap();
    }

    /// 0.9.0 review M1 (H1): the put-back is tried again while the chat holds the edit, and the chat
    /// writes it 300 ms in (as Python's open "r+" or a .NET writer does), then lets go. Its write
    /// stays; the next look puts the user's value back on it.
    #[cfg(windows)]
    #[test]
    fn a_chat_write_during_a_held_put_back_is_never_replaced() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9));
        let chat = chat_holds_and_writes(&f);
        let o = outside_change(f.dir());
        written(chat);
        assert!(o.is_none(), "{o:?}");
        assert_eq!(item(&f.disk(), 1)["effects"]["contrast"], json!(0.77), "the chat's write was replaced");
        let o = outside_change(f.dir()).expect("its write is looked at");
        assert!(o.by_hand.kept.iter().any(|k| k.field == "exposure"), "{:?}", o.by_hand);
        let c2 = item(&f.disk(), 1).clone();
        assert_eq!((c2["effects"]["contrast"].clone(), c2["effects"]["exposure"].clone()), (json!(0.77), json!(0.2)));
    }

    /// M1 (H3): the user's save is tried again while the chat holds the edit, and the chat writes it
    /// 300 ms in. The save is refused as stale (the dock reloads); the chat's write stays.
    #[cfg(windows)]
    #[test]
    fn a_chat_write_during_a_held_save_is_never_replaced() {
        let f = Film::new(&base());
        let opened = load(f.dir()).unwrap();
        let mut user = f.disk();
        user["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.1);
        let chat = chat_holds_and_writes(&f);
        let r = save(f.dir(), &parse(&serde_json::to_vec(&user).unwrap()).unwrap(), &opened.revision);
        written(chat);
        assert_eq!(r.map(|_| ()).unwrap_err().kind, "stale");
        assert_eq!(item(&f.disk(), 1)["effects"]["contrast"], json!(0.77), "the chat's write was replaced");
    }

    /// S2 (H4): the put-back is held past the retry and the docks reload the chat's write. The
    /// file is let go, and a dock save made from the chat's write lands before the next look: it
    /// changed c2's Clean up (the user's again) and c1's warmth. The next look still puts back the
    /// Exposure the chat changed, and keeps the save's own values.
    #[cfg(windows)]
    #[test]
    fn a_dock_save_before_the_next_look_keeps_the_owed_put_back() {
        let f = Film::new(&base());
        let path = f.dir().join(FILE);
        f.chat_edits(None, |v| {
            v["tracks"][0]["items"][1]["effects"]["exposure"] = json!(0.9);
            v["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.35);
        });
        let held = crate::replace::tests::hold(&path);
        let o = outside_change(f.dir()).expect("said");
        assert_eq!(o.by_hand.not_kept.len(), 2, "{:?}", o.by_hand);
        // The docks reload what the chat wrote (the app's listener does on every outside change).
        let opened = load(f.dir()).unwrap();
        drop(held);
        let mut user = f.disk();
        user["tracks"][0]["items"][1]["effects"]["audio"]["cleanup"] = json!(0.7);
        user["tracks"][0]["items"][0]["effects"]["warmth"] = json!(0.1);
        save(f.dir(), &parse(&serde_json::to_vec(&user).unwrap()).unwrap(), &opened.revision).unwrap();
        let o = outside_change(f.dir()).expect("the next look puts it back");
        assert_eq!(o.by_hand.kept.iter().map(|k| (k.item.as_str(), k.field.as_str())).collect::<Vec<_>>(), [("c2", "exposure")], "{:?}", o.by_hand);
        assert!(o.by_hand.released.is_empty() && o.by_hand.replaced.is_empty(), "{:?}", o.by_hand);
        let now = f.disk();
        assert_eq!(item(&now, 1)["effects"]["exposure"], json!(0.2));
        assert_eq!(item(&now, 1)["effects"]["audio"]["cleanup"], json!(0.7), "the user's save was undone");
        assert_eq!(item(&now, 0)["effects"]["warmth"], json!(0.1));
        assert!(outside_change(f.dir()).is_none(), "looked at again");
        // Undo takes back the save, to the chat's write it was made from with the user's values
        // put back (0.9.3, G1: not the chat's 0.9 and 0.35, still listed and owed to nothing). Here
        // that says what the edit from before the chat's write says (the chat changed only values
        // that go back), so it is the one step: no Undo that changes nothing.
        let undone = undo(f.dir()).unwrap();
        let v = serde_json::to_value(undone.timeline.unwrap()).unwrap();
        let fx = &v["tracks"][0]["items"][1]["effects"];
        assert_eq!((fx["exposure"].clone(), fx["audio"]["cleanup"].clone()), (json!(0.2), json!(1)));
        assert!(v["tracks"][0]["items"][0]["effects"]["warmth"].is_null(), "the save wasn't undone");
        assert!(!undone.can_undo, "an Undo step that changes nothing");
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

    /// Finding 3. The chat rebuilds the edit with the same ids and leaves the list out. Leaving the
    /// list out releases nothing (0.8.3): both values set by hand go back, with the list, and are said.
    #[test]
    fn a_same_id_rewrite_without_the_list_keeps_the_users_values() {
        let f = Film::new(&base());
        f.chat_edits(None, |v| v["tracks"][0]["items"][1]["effects"] = json!({ "exposure": 0.0, "audio": { "cleanup": 0.35 } }));
        let o = outside_change(f.dir()).expect("seen");
        assert!(o.by_hand.released.is_empty(), "released by leaving the list out: {:?}", o.by_hand.released);
        let kept: Vec<(&str, &str, &Value)> = o.by_hand.kept.iter().map(|k| (k.item.as_str(), k.field.as_str(), &k.value)).collect();
        assert_eq!(kept, vec![("c2", "audio.cleanup", &json!(1)), ("c2", "exposure", &json!(0.2))]);
        let disk = f.disk();
        let fx = &item(&disk, 1)["effects"];
        assert_eq!((fx["audio"]["cleanup"].clone(), fx["exposure"].clone(), fx["set_by_hand"].clone()), (json!(1), json!(0.2), json!(["audio.cleanup", "exposure"])));
    }

    /// Finding 4. The user sets c2's Clean up in the Mixer while the chat works from the edit it
    /// read before; its write leaves out the list the app just wrote. That releases nothing (0.8.3):
    /// the user's Clean up goes back, and is said.
    #[test]
    fn a_write_from_an_older_read_keeps_the_users_value() {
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
        assert!(o.by_hand.released.is_empty(), "released by leaving the list out: {:?}", o.by_hand.released);
        let kept: Vec<(&str, &str, &Value)> = o.by_hand.kept.iter().map(|k| (k.item.as_str(), k.field.as_str(), &k.value)).collect();
        assert_eq!(kept, vec![("c2", "audio.cleanup", &json!(1))]);
        assert_eq!(item(&f.disk(), 1)["effects"], json!({ "audio": { "cleanup": 1 }, "set_by_hand": ["audio.cleanup"] }));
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
/// `item.` paths, the edit for its top, film.json's keys for the film); and every setting Finish's
/// `Edits` has is in it.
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
        // `crop` (0.9.2) is a clip's own key, read by `Clip::crop`; nothing writes it by default.
        r#"{ "id": "c", "kind": "clip", "source": "assets/a.mov", "in": 0, "out": 1, "at": 0, "crop": { "x": 0.25, "y": 0, "w": 0.5, "h": 1 } }"#,
        r#"{ "id": "t", "kind": "title", "text": "T", "at": 0, "duration": 1 }"#,
        r#"{ "id": "i", "kind": "image", "source": "assets/a.png", "at": 0, "duration": 1, "x": 0, "y": 0, "w": 1, "h": 1 }"#,
    ]
    .iter()
    .map(|j| serde_json::to_value(serde_json::from_str::<Item>(j).unwrap()).unwrap())
    .collect();
    assert_eq!(serde_json::from_value::<Item>(items[0].clone()).ok().and_then(|i| if let Item::Clip(c) = i { c.crop() } else { None }), Some((0.25, 0.0, 0.5, 1.0)), "item.crop is the key Clip::crop reads");
    let edit = serde_json::to_value(parse(SAMPLE.as_bytes()).unwrap()).unwrap();
    // A path's `[i]` is each item of a list (the view's panes): checked on the first.
    let has = |v: &Value, path: &str| path.split('.').try_fold(v, |v, k| match k.strip_suffix("[i]") {
        Some(list) => v.get(list).and_then(|l| l.get(0)),
        None => v.get(k),
    }).is_some();
    // The film's view file (rw_studio::view, written by the app's state/scopes.ts): as its section's example holds it.
    let view: Value = {
        let at = DOC.find("## The film's view").expect("a section for the film's view");
        let block = DOC[at..].split("```json").nth(1).and_then(|b| b.split("```").next()).expect("the view's example");
        serde_json::from_str(block).expect("the view's example is JSON")
    };
    assert!(crate::view::FILE == "edit/view.json" && DOC.contains("## The film's view (`edit/view.json`)"));
    let mut unreal = vec![];
    for (section, path) in &entries {
        let real = if let Some(own) = path.strip_prefix("item.") {
            items.iter().any(|i| has(i, own))
        } else if section.starts_with("The edit as a whole") {
            has(&edit, path)
        } else if section.starts_with("Recorder") {
            // edit/recorder.json: capture::control's own test checks these against its keys.
            true
        } else if section.starts_with("The film's view") {
            has(&view, path)
        } else if section.starts_with("The film") {
            // film.json's own keys (0.9.0): those the app keeps as set by hand, and their list; and what it
            // keeps with a review (0.9.2: its note and its history).
            crate::film02::FILM_KEYS.contains(path) || *path == "set_by_hand" || crate::film02::REVIEW_KEYS.contains(path)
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
    let all = (0, i64::MAX);
    let g = render::video_ready(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), &ready, all).unwrap();
    let f = &g.filter;
    // C's look right after its input's trim, on its source frames: before the clip's own 2x (and
    // no 3x from Fix), the frame rate and the scale. C is read from a second before its in point
    // (0 s, so from before the file's start), its frames put back that second.
    assert!(
        f.contains("\n[2:v]setpts=PTS-round(1/TB),trim=start=-1:end=3.036367,tpad=stop_mode=clone:stop=1,colorchannelmixer=rr=1.1892:gg=1.1892:bb=1.1892,lut3d=file=C\\\\:/films/demo/assets/Film.cube:interp=tetrahedral,format=pix_fmts=yuv444p|yuv422p|yuv420p,vidstabtransform=input=C\\\\:/films/demo/work/.stabilize/k.trf:smoothing=26:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15,settb=1/30000000,setpts=(PTS-0.001/TB)/2,fps=30000/1001:start_time=0:round=up,trim=end_frame=45,scale="),
        "{f}"
    );
    assert!(!f.contains("setpts=PTS/3") && !f.contains("TB)/3") && !f.contains("minterpolate"), "{f}");
    // The blur box counts from A's in point: 3-4 s of the source is 0.998-1.998 s of the clip,
    // its frames' times not read here: from two frames of A's 29.97 fps before it to 2 ms after it.
    assert!(f.contains("enable='between(t,0.9318,2)'"), "{f}");
    // A window that starts 20 frames into stabilized C still reads C from (a second before) its in point, so
    // vid.stab gets every frame it would whole and its one measurement lines up; the window
    // shows C from frame 20 (0.667333 s on the edit's grid).
    let c = source_path(film, "assets/C.mov").to_string_lossy().into_owned();
    let w = render::video_ready(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), &ready, (420, 530)).unwrap();
    let k = w.inputs.iter().position(|i| i.last() == Some(&c)).expect("C is in the window");
    assert_eq!(w.inputs[k], ["-threads", "2", "-ss", "-1", "-t", "5.036367", "-i", c.as_str()]);
    assert!(w.filter.contains(&format!("\n[{k}:v]setpts=PTS-round(1/TB),trim=start=-1:end=3.036367,tpad=stop_mode=clone:stop=1,colorchannelmixer=")), "{}", w.filter);
    assert!(w.filter.contains("unsharp=5:5:0.3:3:3:0.15,settb=1/30000000,setpts=(PTS-0.001/TB)/2-20020000,fps=30000/1001:start_time=0:round=up,trim=end_frame=25,"), "{}", w.filter);
    // The sound's cleanup at its measured floor, in one pass and in the batches a render mixes.
    let s = render::sound_ready(film, &t, &media(), scratch.path(), &ready).unwrap().filter;
    assert!(s.contains("afftdn=nr=21:nf=-41"), "{s}");
    let batched: Vec<String> = render::sound_batches_ready(film, &t, &media(), scratch.path(), &ready).unwrap().batches.into_iter().map(|b| b.filter).collect();
    assert!(batched.iter().any(|f| f.contains("afftdn=nr=21:nf=-41")) && !batched.iter().any(|f| f.contains("nf=-50")), "{batched:?}");
    // Without prepare's findings: no LUT, stabilizing falls back to deshake, the default floor.
    let bare = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), all).unwrap().filter;
    let bare_sound = render::sound(film, &t, &media(), scratch.path()).unwrap().filter;
    assert!(!bare.contains("Film.cube") && bare.contains("deshake=rx=32:ry=32:edge=mirror") && bare_sound.contains("afftdn=nr=21:nf=-50"), "{bare}");
    let bare_batches = render::sound_batches(film, &t, &media(), scratch.path()).unwrap().batches;
    assert!(bare_batches.iter().any(|b| b.filter.contains("afftdn=nr=21:nf=-50")), "the default floor in the batches");
    // The fast noise reduction (hqdn3d) carries from frame to frame, so it goes on B's source
    // frames too, where a piece's read-ahead reaches it; the slower nlmeans doesn't.
    let denoised = |hq: bool| {
        let mut d = t.clone();
        if let Item::Clip(c) = &mut d.tracks[0].items[1] {
            c.effects.insert("color".into(), json!({ "denoise": 0.5, "denoise_hq": hq }));
        }
        render::video(film, &d, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), all).unwrap().filter
    };
    let fast = denoised(false);
    assert!(fast.contains("\n[1:v]setpts=PTS-round(1/TB),trim=start=-1:end=5.038367,tpad=stop_mode=clone:stop=1,hqdn3d=4.5:3.375:6.75:5.0625,settb=1/30000000,setpts=PTS-0.001/TB,fps="), "{fast}");
    let slow = denoised(true);
    assert!(slow.contains("setsar=1,nlmeans=s=3.5:p=7:r=15,format="), "{slow}");
}

/// The graphics card: previews whenever it works, finals only when asked and only for an 8-bit
/// 4:2:0 picture as H.264 or HEVC (TIMELINE.md section 3).
#[test]
fn the_card_takes_previews_and_asked_for_4_2_0_finals() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let t = sample(29.97);
    let g = |q, f| render::video(film, &t, q, f, &media(), &fonts, scratch.path(), (0, i64::MAX)).unwrap();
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
    let ten = render::video(film, &ten, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, i64::MAX)).unwrap();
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

/// The sound's batches close at 32 clips or about 1 GB of raw sound (32-bit float stereo, saved
/// in the scratch folder before it is added in), whichever comes first, and keep the clips in
/// order: four 2-hour clips are four batches; 40 short ones are 32 and 8; short clips around a
/// 2-hour one and three of 20 minutes (460.8 MB each at 48 kHz: two fit) split at each.
#[test]
fn sound_batches_close_at_32_clips_or_a_gigabyte() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let edit = |lengths: &[f64]| {
        let mut t = Timeline { fps: 30.0, ..Timeline::default() };
        let mut at = 0.0;
        t.tracks[1].items = lengths
            .iter()
            .enumerate()
            .map(|(k, len)| {
                let c = Clip { id: format!("s{k}"), source: "assets/music.wav".into(), src_in: 0.0, out: *len, at, speed: 1.0, volume_db: 0.0, muted: false, link: None, transition_in: None, effects: Map::new(), extra: Map::new() };
                at += len;
                Item::Clip(c)
            })
            .collect();
        validate(&t).unwrap();
        let b = render::sound_batches(film, &t, &media(), scratch.path()).unwrap();
        // Every clip once, in the edit's order.
        let starts: Vec<i64> = b.batches.iter().flat_map(|b| b.outputs.iter().map(|(_, at)| *at)).collect();
        assert!(starts.len() == lengths.len() && starts.windows(2).all(|w| w[0] < w[1]), "{starts:?}");
        b.batches.iter().map(|b| b.outputs.len()).collect::<Vec<_>>()
    };
    let (short, two_hours, twenty_minutes) = (2.0, 7200.0, 1200.0);
    assert_eq!(edit(&[two_hours; 4]), [1, 1, 1, 1]);
    assert_eq!(edit(&[short; 40]), [32, 8]);
    let mixed: Vec<f64> = [vec![short; 5], vec![two_hours], vec![twenty_minutes; 3], vec![short; 5]].concat();
    assert_eq!(edit(&mixed), [5, 1, 2, 6]);
}

/// A frame pipe's name ends in 122 random bits (a UUID v4), so another program can't guess it
/// and take the pipe's one instance before the render opens it: two names differ there, not
/// only in their count.
#[test]
fn frame_pipe_names_end_in_random_bits() {
    let (a, b) = (render::pipe_name(), render::pipe_name());
    let random = |n: &str| n.rsplit('-').next().unwrap().to_owned();
    assert!(a.starts_with(r"\\.\pipe\reelwright-render-") && b.starts_with(r"\\.\pipe\reelwright-render-"), "{a} {b}");
    assert!(random(&a).len() == 32 && random(&a).chars().all(|c| c.is_ascii_hexdigit()), "{a}");
    assert_ne!(random(&a), random(&b));
}

#[test]
fn render_builds_a_window_graph_and_the_sound_graph() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: Some("C:/Windows/Fonts/segoeui.ttf".into()), semibold: Some("C:/Windows/Fonts/seguisb.ttf".into()), bold: None };
    let t = sample(29.97);
    let path = |s: &str| source_path(film, s).to_string_lossy().into_owned();
    let g = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 530)).unwrap();
    let f = &g.filter;
    // All 530 frames in one window, at 30000/1001 on a black 1920x1080 canvas.
    assert!(f.starts_with("color=c=black:s=1920x1080:r=30000/1001,trim=end_frame=530,format=yuv420p[base]"), "{f}");
    assert_eq!(g.frames, 530);
    assert!((g.seconds - 530.0 * 1001.0 / 30000.0).abs() < 1e-9);
    // Each clip is an input, seeked to a second before its in point (so the source frame on
    // screen at the in point, which mostly started before it, is read) and read to one source
    // frame past its last frame (and a second more): A from 2.002 s for 150 frames (5.005 s).
    let a = path("assets/A.mov");
    assert_eq!(g.inputs[0], ["-threads", "2", "-ss", "1.002", "-t", "7.038367", "-i", a.as_str()]);
    // Its times count from the in point (that second put back, the frames before the in point
    // below 0), put on the edit's grid from 0 (where `fps` keeps the last frame at or before
    // each edit frame), the last kept for `fps`, then sized and padded: 4:4:4, as xfade takes
    // it, since it dissolves into B.
    assert!(f.contains("\n[0:v]setpts=PTS-round(1/TB),trim=start=-1:end=5.038367,tpad=stop_mode=clone:stop=1,settb=1/30000000,setpts=PTS-0.001/TB,fps=30000/1001:start_time=0:round=up,trim=end_frame=150,scale=1920:1080:force_original_aspect_ratio=decrease,setsar=1,format=yuva444p,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black@0[v1]"), "{f}");
    // B's file starts at 1.4 s; `-ss` counts from there, so it seeks to a second before its in
    // point as is.
    let b = path("assets/B.mov");
    assert_eq!(g.inputs[1], ["-threads", "2", "-ss", "0.001", "-t", "7.038367", "-i", b.as_str()]);
    // A and B are one run: B dissolves in at 135 frames (4.5045 s) for 15 frames (0.5005 s),
    // placed from frame 0 to frame 284.
    assert!(f.contains("\n[v1][v2]xfade=transition=fade:duration=0.5005:offset=4.5045[x3]"), "{f}");
    assert!(f.contains("\n[x3]setpts=PTS-STARTPTS+0[p4];\n[base][p4]overlay=x=0:y=0:format=yuv420:eof_action=pass:enable='between(t,-0.016683,9.492817)'[c5]"), "{f}");
    // C plays at 2x: 90 source frames for 45, its look from Finish's builder.
    let c = path("assets/C.mov");
    assert_eq!(g.inputs[2], ["-threads", "2", "-ss", "-1", "-t", "5.036367", "-i", c.as_str()]);
    assert!(f.contains("\n[2:v]setpts=PTS-round(1/TB),trim=start=-1:end=3.036367,tpad=stop_mode=clone:stop=1,settb=1/30000000,setpts=(PTS-0.001/TB)/2,fps=30000/1001:start_time=0:round=up,trim=end_frame=45,"), "{f}");
    assert!(f.contains("colorchannelmixer=rr=1.1892:gg=1.1892:bb=1.1892,format=yuva420p,pad="), "{f}");
    assert!(f.contains("setpts=PTS-STARTPTS+400[") && f.contains(":eof_action=pass:enable='between(t,13.329983,14.831483)'"), "{f}");
    // The title is drawn like Finish's Layers, from text files, sliding in and out.
    assert!(f.contains("drawbox=") && f.contains("color=0x080f26@0.84:t=fill:replace=1"), "{f}");
    assert!(f.contains("drawtext=fontfile=C\\\\:/Windows/Fonts/seguisb.ttf:textfile="), "{f}");
    assert!(f.contains("expansion=none:fontsize=49:fontcolor=0xf3f6ff"), "{f}");
    assert!(f.contains("fade=t=in:st=0:d=0.4:alpha=1,fade=t=out:st=1.602:d=0.4:alpha=1,trim=end_frame=60[t9]"), "{f}");
    assert!(f.contains("overlay=x=0:y='H*0.04*(1-min(1,max(0,(t-1.001)/0.4)))+H*0.04*min(1,max(0,(t-2.603)/0.4))'"), "{f}");
    let names = |g: &render::Graph| g.files.iter().map(|(p, t)| (p.file_name().unwrap().to_string_lossy().into_owned(), t.clone())).collect::<Vec<_>>();
    assert_eq!(names(&g), [("title-0-0-0.txt".to_owned(), "Ada Lovelace".to_owned()), ("title-0-0-1.txt".into(), "Engineer".into())]);
    // V2's clip, from 10 frames into C.
    assert_eq!(g.inputs[3], ["-threads", "2", "-ss", "-0.666333", "-t", "4.035367", "-i", c.as_str()]);
    assert_eq!(g.inputs.len(), 4);
    // The logo, one picture repeated at the edit's rate, scaled, at its place and opacity.
    assert!(f.contains("movie=C\\\\:/films/demo/assets/logo.png,loop=loop=-1:size=1,settb=expr=1001/30000,setpts=N,trim=end_frame=30,"), "{f}");
    assert!(f.contains("scale=180:80,setsar=1,format=rgba,colorchannelmixer=aa=0.85"), "{f}");
    assert!(f.contains("overlay=x=1700:y=40:format=yuv420"), "{f}");
    assert!(f.ends_with("format=yuv420p[vout]"), "{f}");
    // The window's ffmpeg writes its frames raw.
    let w = render::window_arguments(&g, Path::new("w.txt")).join(" ");
    assert!(w.starts_with(&format!("-hide_banner -nostats -loglevel error -threads 2 -ss 1.002 -t 7.038367 -i {a} -threads 2")), "{w}");
    assert!(w.ends_with("-/filter_complex w.txt -map [vout] -fps_mode passthrough -frames:v 530 -thread_queue_size 1 -f rawvideo pipe:1"), "{w}");

    // Sound: each clip read in the graph, trimmed, retimed with atempo, delayed to its place in
    // samples, mixed over silence as long as the edit.
    let s = render::sound(film, &t, &media(), scratch.path()).unwrap();
    let f = &s.filter;
    assert!(s.inputs.is_empty() && s.frames == 530);
    // B's sound counts from its first timestamp.
    assert!(f.contains("amovie=C\\\\:/films/demo/assets/B.mov:seek_point=1.001:dec_threads=2,atrim=start=2.401:duration=5.005,asetpts=PTS-STARTPTS,"), "{f}");
    assert!(f.contains("adelay=delays=216216S:all=1"), "{f}");
    assert!(f.contains("atempo=2,aresample=48000") && f.contains("adelay=delays=640640S:all=1"), "{f}");
    assert!(f.contains("volume=-6dB"), "{f}");
    // The crossfade: A's sound fades out over the overlap, B's fades in.
    assert!(f.contains("afade=t=out:st=4.5045:d=0.5005") && f.contains("afade=t=in:st=0:d=0.5005"), "{f}");
    assert!(f.contains("anullsrc=r=48000:cl=stereo,atrim=end_sample=848848[silence]"), "{f}");
    assert!(f.contains("[silence][a1][a2][a3][a4]amix=inputs=5:duration=first:dropout_transition=0:normalize=0[aout]"), "{f}");
    let a = render::sound_arguments(Path::new("s.txt"), &[("aout", Path::new("sound.f32"))]).join(" ");
    assert_eq!(a, "-hide_banner -y -nostats -loglevel error -/filter_complex s.txt -map [aout] -c:a pcm_f32le -f f32le sound.f32");
    // A render makes the same clips in batches, each whole from 0 (no adelay, no amix), and adds
    // them in at their samples, in the same order.
    let b = render::sound_batches(film, &t, &media(), scratch.path()).unwrap();
    assert_eq!((b.batches.len(), b.samples), (1, 848848));
    let one = &b.batches[0];
    assert!(!one.filter.contains("adelay") && !one.filter.contains("amix") && !one.filter.contains("anullsrc"), "{}", one.filter);
    assert!(one.filter.contains("atempo=2,aresample=48000"), "{}", one.filter);
    assert_eq!(one.outputs.iter().map(|(_, at)| *at).collect::<Vec<_>>(), [0, 216216, 640640, 0]);
    for (label, _) in &one.outputs {
        let chain = one.filter.lines().find(|l| l.trim_end_matches(';').ends_with(&format!("[{label}]"))).unwrap_or_else(|| panic!("{label}: {}", one.filter));
        assert!(chain.contains(",aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,apad=whole_dur="), "{chain}");
    }
    let a = render::sound_arguments(Path::new("s0.txt"), &[("a1", Path::new("c0.f32")), ("a2", Path::new("c1.f32"))]).join(" ");
    assert_eq!(a, "-hide_banner -y -nostats -loglevel error -/filter_complex s0.txt -map [a1] -c:a pcm_f32le -f f32le c0.f32 -map [a2] -c:a pcm_f32le -f f32le c1.f32");

    // The encoder reads the windows' frames and the sound, encoded like Finish: H.264 delivery,
    // or a master's codec and depth.
    let out = Path::new("out/timeline-1.mp4");
    let a = render::arguments(&g, Quality::Final, Format::H264, 48000, Path::new("sound.f32"), out).join(" ");
    assert_eq!(a, "-hide_banner -y -nostats -progress pipe:1 -f rawvideo -pixel_format yuv420p -video_size 1920x1080 -framerate 30000/1001 -i pipe:0 -f f32le -sample_rate 48000 -ch_layout stereo -i sound.f32 -map 0:v -map 1:a -c:v libx264 -preset medium -crf 16 -pix_fmt yuv420p -c:a aac -b:a 320k -ar 48000 -t 17.684333 -movflags +faststart out/timeline-1.mp4");
    let g10 = render::video(film, &t, Quality::Final, Format::ProresHq, &media(), &fonts, scratch.path(), (0, 530)).unwrap();
    assert!(g10.filter.contains("format=yuva422p10le") && g10.filter.contains("format=yuv422p10"), "{}", g10.filter);
    let a = render::arguments(&g10, Quality::Final, Format::ProresHq, 48000, Path::new("sound.f32"), Path::new("o.mov")).join(" ");
    assert!(a.contains("-pixel_format yuv422p10le") && a.contains("-c:v prores_ks -profile:v 3") && a.contains("-c:a pcm_s24le"), "{a}");
    // The preview: 960 wide, fast, 8-bit; image sizes scale with it.
    let p = render::video(film, &t, Quality::Preview, Format::ProresHq, &media(), &fonts, scratch.path(), (0, 530)).unwrap();
    assert_eq!((p.width, p.height, p.pix_fmt), (960, 540, "yuv420p"));
    assert!(p.filter.contains("scale=90:40") && p.filter.contains("overlay=x=850:y=20"), "{}", p.filter);
    let a = render::arguments(&p, Quality::Preview, Format::ProresHq, 48000, Path::new("sound.f32"), Path::new("p.mp4")).join(" ");
    assert!(a.contains("-video_size 960x540") && a.contains("-preset veryfast -crf 23 -pix_fmt yuv420p"), "{a}");
    // A 10-bit source keeps H.264 at 10-bit.
    let mut ten = t.clone();
    if let Item::Clip(c) = &mut ten.tracks[0].items[0] {
        c.source = "assets/ten.mov".into();
    }
    let g = render::video(film, &ten, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 530)).unwrap();
    assert_eq!(g.pix_fmt, "yuv420p10le");
    // Log footage gets the LUT first.
    let mut log = t.clone();
    if let Item::Clip(c) = &mut log.tracks[0].items[0] {
        c.effects.insert("log".into(), json!("slog3_cine"));
    }
    let g = render::video(film, &log, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 530)).unwrap();
    assert!(g.filter.contains("lut3d=file=") && scratch.path().join("slog3-sgamut3cine-to-rec709.cube").is_file());
    // A missing source is named.
    let mut gone = t.clone();
    if let Item::Clip(c) = &mut gone.tracks[0].items[0] {
        c.source = "assets/gone.mov".into();
    }
    let e = render::video(film, &gone, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 530)).unwrap_err();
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

/// 0.9.2: each clip wears its own LUT and no other's. Two camera clips with different LUTs and a
/// graphic between them with none: each camera clip's chain names its own LUT once, and the
/// graphic's chain is the same, character for character, as in the edit where no clip has a LUT.
#[test]
fn each_clip_has_its_own_lut_and_a_clip_without_one_has_none() {
    use crate::effects::Ready;
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let rate = Rate::of(30.0);
    let mut plain = Timeline { fps: 30.0, ..Timeline::default() };
    plain.tracks[0].items = vec![Item::Clip(clip("cam-a", "assets/A.mov", 0, 30, 0, rate)), Item::Clip(clip("graphic", "assets/C.mov", 0, 30, 30, rate)), Item::Clip(clip("cam-b", "assets/B.mov", 0, 30, 60, rate))];
    validate(&plain).unwrap();
    let mut graded = plain.clone();
    for (i, lut) in [(0, "assets/luts/camera-a.cube"), (2, "assets/luts/camera-b.cube")] {
        if let Item::Clip(c) = &mut graded.tracks[0].items[i] {
            c.effects.insert("color".into(), json!({ "lut": lut }));
        }
    }
    // What prepare finds: each clip's own LUT file, by the clip's id.
    let ready = HashMap::from([
        ("cam-a".to_owned(), Ready { look_lut: Some(film.join("assets/luts/camera-a.cube")), ..Default::default() }),
        ("cam-b".to_owned(), Ready { look_lut: Some(film.join("assets/luts/camera-b.cube")), ..Default::default() }),
    ]);
    for quality in [Quality::Final, Quality::Preview] {
        let all = (0, i64::MAX);
        let with = render::video_ready(film, &graded, quality, Format::H264, &media(), &fonts, scratch.path(), &ready, all).unwrap();
        let without = render::video(film, &plain, quality, Format::H264, &media(), &fonts, scratch.path(), all).unwrap();
        assert_eq!(with.inputs, without.inputs, "a LUT changed what is read");
        // A clip's chain: the lines that start at its input.
        let chain = |g: &render::Graph, source: &str| {
            let path = source_path(film, source).to_string_lossy().into_owned();
            let k = g.inputs.iter().position(|i| i.last() == Some(&path)).unwrap_or_else(|| panic!("{source} is read"));
            let lines: Vec<&str> = g.filter.lines().filter(|l| l.starts_with(&format!("[{k}:v]"))).collect();
            assert!(!lines.is_empty(), "{source} has no chain in
{}", g.filter);
            lines.join("
")
        };
        let (a, b, graphic) = (chain(&with, "assets/A.mov"), chain(&with, "assets/B.mov"), chain(&with, "assets/C.mov"));
        assert!(a.matches("lut3d=").count() == 1 && a.contains("camera-a.cube") && !a.contains("camera-b.cube"), "{quality:?} camera A: {a}");
        assert!(b.matches("lut3d=").count() == 1 && b.contains("camera-b.cube") && !b.contains("camera-a.cube"), "{quality:?} camera B: {b}");
        assert!(!graphic.contains("lut3d") && !graphic.contains(".cube"), "{quality:?} the graphic: {graphic}");
        assert_eq!(graphic, chain(&without, "assets/C.mov"), "{quality:?}: another clip's LUT changed the graphic's chain");
        assert_eq!(with.filter.matches("lut3d=").count(), 2, "{}", with.filter);
        assert!(!without.filter.contains("lut3d"), "{}", without.filter);
    }
}

/// A window that starts inside a clip and a title shows the frames they show whole: the clip
/// seeks further in and keeps its times from its in point; the title skips its first frames and
/// its slide keeps its times.
#[test]
fn render_windows_cut_clips_and_titles_on_their_own_frames() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let t = sample(29.97);
    let g = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (60, 530)).unwrap();
    let f = &g.filter;
    assert_eq!(g.frames, 470);
    assert!(f.starts_with("color=c=black:s=1920x1080:r=30000/1001,trim=end_frame=470,format=yuv420p[base]"), "{f}");
    // A from 60 frames (2.002 s) in: read from a whole second after its in point (2.002 s in
    // from 2.002 s, so 1.002 s before its first frame and `fps` sees the frames before it), moved
    // back that whole second (rounded, as setpts truncates) to count from its in point, its first
    // frame the one at 2.002 s, 90 frames.
    let a = source_path(film, "assets/A.mov").to_string_lossy().into_owned();
    assert_eq!(g.inputs[0], ["-threads", "2", "-ss", "3.002", "-t", "5.038367", "-i", a.as_str()]);
    assert!(f.contains("\n[0:v]setpts=PTS+round(1/TB),trim=start=0:end=5.038367,tpad=stop_mode=clone:stop=1,settb=1/30000000,setpts=PTS-0.001/TB-60060000,fps=30000/1001:start_time=0:round=up,trim=end_frame=90,"), "{f}");
    // B still dissolves in over A's last 15 frames, now 75 frames into the window.
    assert!(f.contains("\n[v1][v2]xfade=transition=fade:duration=0.5005:offset=2.5025[x3]"), "{f}");
    assert!(f.contains("[base][p4]overlay=x=0:y=0:format=yuv420:eof_action=pass:enable='between(t,-0.016683,7.490817)'[c5]"), "{f}");
    // C moves with the window.
    assert!(f.contains("setpts=PTS-STARTPTS+340["), "{f}");
    // The title's last 30 frames, only those drawn, from its frame 30; its fades where they
    // were, its slide from 1.001 s before the window to 0.601 s into it.
    assert!(f.contains("color=c=black@0:s=1920x1080:r=30000/1001:d=1.001,format=rgba,setpts=PTS+30,drawbox="), "{f}");
    assert!(f.contains("fade=t=in:st=0:d=0.4:alpha=1,fade=t=out:st=1.602:d=0.4:alpha=1,trim=end_frame=30[t"), "{f}");
    assert!(f.contains(":y='H*0.04*(1-min(1,max(0,(t+1.001)/0.4)))+H*0.04*min(1,max(0,(t-0.601)/0.4))':format=yuv420:eof_action=pass:enable='between(t,-0.016683,0.984317)'"), "{f}");
    assert!(g.files.iter().all(|(p, _)| p.file_name().unwrap().to_string_lossy().starts_with("title-60-")), "{:?}", g.files);
    // A window with A and not B still makes A 4:4:4, as the whole edit does (xfade would).
    let g = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 100)).unwrap();
    assert!(g.filter.contains("trim=end_frame=100,scale=1920:1080:force_original_aspect_ratio=decrease,setsar=1,format=yuva444p,pad=") && !g.filter.contains("xfade"), "{}", g.filter);
    // A window after the title has none of it, and no input for what it doesn't show.
    let g = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (300, 530)).unwrap();
    assert!(g.files.is_empty() && !g.filter.contains("drawbox"), "{}", g.filter);
    assert_eq!(g.inputs.len(), 1, "{:?}", g.inputs);
}

/// A clip's crop window (0.9.2, Make a Short): its part of the source picture, cut out
/// before the scale so it fills a portrait frame; a window outside the picture is none.
#[test]
fn a_crop_window_is_cut_before_the_scale() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let mut t = sample(29.97);
    t.width = 1080;
    t.height = 1350;
    if let Item::Clip(c) = &mut t.tracks[0].items[0] {
        c.extra.insert("crop".into(), json!({ "x": 0.395, "y": 0.0, "w": 0.45, "h": 1.0 }));
        assert_eq!(c.crop(), Some((0.395, 0.0, 0.45, 1.0)));
    }
    let g = render::video(film, &t, Quality::Final, Format::H264, &media(), &fonts, scratch.path(), (0, 100)).unwrap();
    assert!(g.filter.contains("crop=w=trunc(iw*0.45/2)*2:h=trunc(ih*1/2)*2:x=trunc(iw*0.395):y=trunc(ih*0),settb="), "{}", g.filter);
    assert!(g.filter.contains("scale=1080:1350:force_original_aspect_ratio=increase,crop=1080:1350,setsar=1"), "{}", g.filter);
    for bad in [json!({ "x": 0.7, "w": 0.45 }), json!({ "w": 0 }), json!({ "x": "left" }), json!({})] {
        if let Item::Clip(c) = &mut t.tracks[0].items[0] {
            c.extra.insert("crop".into(), bad.clone());
            assert_eq!(c.crop(), None, "{bad}");
        }
    }
}

/// A Short's crop window (0.9.2, Make a Short): the largest window of the Short's shape inside
/// the picture, slid across it by Left (0), Centre (0.5), Right (1) or a drag in between.
#[test]
fn a_shorts_window_is_the_largest_of_its_shape_slid_across_the_picture() {
    use short::{frame, window};
    assert_eq!((frame("9:16").unwrap(), frame("4:5").unwrap(), frame(" 1:1 ").unwrap()), ((1080, 1920), (1080, 1350), (1080, 1080)));
    assert!(frame("16:9").is_err() && frame("").is_err());
    // 4:5 of a 1920x1080 picture is 864 of its 1920 pixels wide, all of its height.
    assert_eq!(window((1080, 1350), 1920, 1080, 0.0, 0.5), (0.0, 0.0, 0.45, 1.0));
    assert_eq!(window((1080, 1350), 1920, 1080, 0.5, 0.5), (0.275, 0.0, 0.45, 1.0));
    assert_eq!(window((1080, 1350), 1920, 1080, 1.0, 0.5), (0.55, 0.0, 0.45, 1.0));
    assert_eq!(window((1080, 1350), 1920, 1080, 0.25, 0.0), (0.1375, 0.0, 0.45, 1.0));
    assert_eq!(window((1080, 1920), 1920, 1080, 0.5, 0.5), (0.341797, 0.0, 0.316406, 1.0));
    assert_eq!(window((1080, 1080), 1920, 1080, 1.0, 0.5), (0.4375, 0.0, 0.5625, 1.0));
    // A portrait picture: a square window slides down it instead.
    assert_eq!(window((1080, 1080), 1080, 1920, 0.5, 0.0), (0.0, 0.0, 1.0, 0.5625));
    assert_eq!(window((1080, 1080), 1080, 1920, 0.5, 1.0), (0.0, 0.4375, 1.0, 0.5625));
    // The same shape already: all of it. Outside 0..1 stays inside the picture.
    assert_eq!(window((1080, 1920), 1080, 1920, 0.3, 0.7), (0.0, 0.0, 1.0, 1.0));
    assert_eq!(window((1080, 1350), 1920, 1080, 7.0, -2.0), (0.55, 0.0, 0.45, 1.0));
    assert_eq!(window((1080, 1350), 1920, 1080, f64::NAN, 0.5), (0.275, 0.0, 0.45, 1.0));
}

/// The Short of an edit: the chosen part of it from 0, in the Short's frame, the SAME crop window
/// on every full-frame video clip (no per-shot punch-ins), sound cut to the same part, pictures
/// moved with the window; the result is an edit the renderer takes, with the window in its graph.
#[test]
fn a_short_is_one_part_of_the_edit_through_one_window() {
    use short::{Plan, cut};
    let t = sample(30.0);
    let plan = Plan { aspect: "4:5".into(), across: 0.5, down: 0.5, from: 2.0, to: Some(12.0) };
    let s = cut(&t, &plan).unwrap();
    assert_eq!((s.width, s.height, s.fps), (1080, 1350, 30.0));
    validate(&s).unwrap();
    let clips = |t: &Timeline, kind: TrackKind| -> Vec<Clip> { t.tracks.iter().filter(|k| k.kind == kind).flat_map(|k| k.items.iter()).filter_map(|i| if let Item::Clip(c) = i { Some(c.clone()) } else { None }).collect() };
    let video = clips(&s, TrackKind::Video);
    assert_eq!(video.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b", "d"], "c and the logo start after 12 s");
    for c in &video {
        assert_eq!(c.crop(), Some((0.275, 0.0, 0.45, 1.0)), "{}: one window for every shot", c.id);
    }
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    // a ran 0-5 s from 2 s into its source: the Short starts 2 s in, so 4 s into the source.
    let a = &video[0];
    assert!(near(a.at, 0.0) && near(a.src_in, 4.0) && near(a.out, 7.0), "{a:?}");
    // b keeps its dissolve (its head isn't cut) and moves 2 s earlier.
    let b = &video[1];
    assert!(near(b.at, 2.5) && near(b.src_in, 1.0) && b.transition_in.is_some(), "{b:?}");
    // Sound: the same part, no crop.
    let sound = clips(&s, TrackKind::Audio);
    let by = |id: &str| sound.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} in {sound:?}"));
    assert!(near(by("as").at, 0.0) && near(by("as").src_in, 4.0) && by("as").crop().is_none());
    assert!(near(by("m").src_in, 2.0) && near(by("m").out, 10.0) && near(by("m").at, 0.0), "{:?}", by("m"));
    assert!(sound.iter().all(|c| c.id != "cs"));
    // The title ran 1-3 s: its last second opens the Short.
    let title = s.tracks.iter().flat_map(|k| k.items.iter()).find_map(|i| if let Item::Title(x) = i { Some(x.clone()) } else { None }).unwrap();
    assert!(near(title.at, 0.0) && near(title.duration, 1.0), "{title:?}");
    assert_eq!(s.extra["short"]["crop"], json!({ "x": 0.275, "y": 0.0, "w": 0.45, "h": 1.0 }));
    assert_eq!((s.extra["short"]["from"].as_f64(), s.extra["short"]["to"].as_f64()), (Some(2.0), Some(12.0)));
    // The source edit is untouched, and the renderer cuts the window for the preview and the export.
    assert_eq!(t, sample(30.0));
    let scratch = tempfile::tempdir().unwrap();
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    for quality in [Quality::Final, Quality::Preview] {
        let g = render::video(Path::new("C:/films/demo"), &s, quality, Format::H264, &media(), &fonts, scratch.path(), (0, 100)).unwrap();
        assert!(g.filter.contains("crop=w=trunc(iw*0.45/2)*2:h=trunc(ih*1/2)*2:x=trunc(iw*0.275):y=trunc(ih*0)"), "{}", g.filter);
        let (w, h) = render::size(&s, quality);
        assert!(g.filter.contains(&format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")), "{}", g.filter);
        assert_eq!(w * 5, h * 4, "{w}x{h} is 4:5");
    }

    // A clip at 2x cut at both ends, and a picture that moves with the window or falls outside it.
    let fast = cut(&t, &Plan { aspect: "1:1".into(), across: 1.0, down: 0.5, from: 14.0, to: Some(14.5) }).unwrap();
    let c = clips(&fast, TrackKind::Video).into_iter().find(|c| c.id == "c").unwrap();
    assert!(near(c.at, 0.0) && (c.src_in - 4.0 / 3.0).abs() < 1e-3 && (c.out - 7.0 / 3.0).abs() < 1e-3 && near(c.duration(), 0.5), "{c:?}");
    assert_eq!(c.crop(), Some((0.4375, 0.0, 0.5625, 1.0)));
    let logo = |across: f64| {
        let s = cut(&t, &Plan { aspect: "4:5".into(), across, down: 0.5, from: 16.0, to: None }).unwrap();
        s.tracks.iter().flat_map(|k| k.items.iter()).find_map(|i| if let Item::Image(x) = i { Some((x.x, x.y, x.w, x.h, x.at)) } else { None })
    };
    // Right: the window starts 1056 px in and grows 1.25x to 1080 wide; the logo was at 1700, 40, 180x80.
    let at = logo(1.0).unwrap();
    assert!((at.0, at.1, at.2, at.3) == (805.0, 50.0, 225.0, 100.0) && (at.4 - (500.0 / 30.0 - 16.0)).abs() < 1e-6, "{at:?}");
    assert_eq!(logo(0.0), None, "the logo is outside the left window");
    // Nothing to cut: a range past the end, an end before the start, a shape that isn't a Short's.
    for bad in [Plan { from: 500.0, ..plan.clone() }, Plan { from: 5.0, to: Some(5.0), ..plan.clone() }, Plan { aspect: "16:9".into(), ..plan.clone() }] {
        assert!(cut(&t, &bad).is_err(), "{bad:?}");
    }
}

/// A Short whose part starts or ends inside a dissolve is still an edit the app takes (0.9.2
/// review: a start at 4.7 s, inside b's dissolve from 4.5 to 5 s, left a's tail overlapping b with
/// no transition, which a save refuses). It opens on the clip fading in; the other's tail is left out,
/// picture and sound alike.
#[test]
fn a_short_that_starts_inside_a_dissolve_is_an_edit_the_app_takes() {
    use short::{Plan, cut};
    let t = sample(30.0);
    let ids = |s: &Timeline, track: &str| -> Vec<(String, f64)> { s.tracks.iter().filter(|k| k.id == track).flat_map(|k| k.items.iter()).filter_map(|i| if let Item::Clip(c) = i { Some((c.id.clone(), (c.at * 1000.0).round() / 1000.0)) } else { None }).collect() };
    for from in [4.5 + 1.0 / 30.0, 4.7, 4.95] {
        let s = cut(&t, &Plan { aspect: "4:5".into(), across: 0.5, down: 0.5, from, to: Some(9.0) }).unwrap();
        validate(&s).unwrap_or_else(|e| panic!("from {from}: {}", e.detail));
        assert_eq!(ids(&s, "V1"), [("b".to_owned(), 0.0)], "from {from}: the Short opens on the clip fading in");
        assert_eq!(ids(&s, "A1"), [("bs".to_owned(), 0.0)], "from {from}: and on its sound");
        let b = s.tracks[0].items.iter().find_map(|i| if let Item::Clip(c) = i { Some(c.clone()) } else { None }).unwrap();
        assert!(b.transition_in.is_none() && (b.src_in - (1.0 + from - 4.5)).abs() < 1e-6, "{b:?}");
    }
    // A start before the dissolve keeps both clips and the dissolve; an end inside it is fine too.
    let s = cut(&t, &Plan { aspect: "4:5".into(), across: 0.5, down: 0.5, from: 4.0, to: Some(4.6) }).unwrap();
    validate(&s).unwrap();
    assert_eq!(ids(&s, "V1"), [("a".to_owned(), 0.0), ("b".to_owned(), 0.5)]);
}

/// A Short made from a Short stays inside the first one's window (0.9.2 review: 4:5 Right, then
/// 9:16 Left of that, showed the left of the source picture, which the first Short never showed).
/// The new window is a part of the window each clip already has.
#[test]
fn a_short_of_a_short_stays_inside_the_first_window() {
    use short::{Plan, cut};
    let plan = |aspect: &str, across: f64| Plan { aspect: aspect.into(), across, down: 0.5, from: 0.0, to: Some(12.0) };
    let crops = |s: &Timeline| -> Vec<(f64, f64, f64, f64)> { s.tracks.iter().filter(|k| k.kind == TrackKind::Video).flat_map(|k| k.items.iter()).filter_map(|i| if let Item::Clip(c) = i { c.crop() } else { None }).collect() };
    // Right, to a millionth: 0.55 to 1 of the source picture.
    let right = |s: &Timeline| !crops(s).is_empty() && crops(s).iter().all(|c| (c.0 - 0.55).abs() < 2e-6 && c.1 == 0.0 && (c.2 - 0.45).abs() < 2e-6 && c.3 == 1.0);
    let first = cut(&sample(30.0), &plan("4:5", 1.0)).unwrap();
    assert!(right(&first), "{:?}", crops(&first));
    for (across, x) in [(0.0, 0.55), (0.5, 0.616797), (1.0, 0.683594)] {
        let second = cut(&first, &plan("9:16", across)).unwrap();
        validate(&second).unwrap();
        assert_eq!((second.width, second.height), (1080, 1920));
        let got = crops(&second);
        assert!(!got.is_empty());
        for (cx, cy, cw, ch) in got {
            // 9:16 of a 1080-high picture is 607.5 px wide: 0.316406 of 1920, inside 0.55..1.
            assert!((cx - x).abs() < 2e-6 && cy == 0.0 && (cw - 0.316406).abs() < 2e-6 && ch == 1.0, "across {across}: {cx} {cy} {cw} {ch}");
            assert!(cx >= 0.55 - 1e-6 && cx + cw <= 1.0 + 2e-6, "across {across}: {cx}..{} is outside the first Short's window", cx + cw);
        }
        // What the Short records is the window on the edit it was cut from (the first Short's frame).
        assert_eq!(second.extra["short"]["crop"]["w"], json!(0.703125));
    }
    // The same shape again, whole: the window is unchanged.
    let again = cut(&first, &plan("4:5", 0.5)).unwrap();
    assert!(right(&again), "{:?}", crops(&again));
}

/// The picture is cut into windows, each its own ffmpeg: what a window holds doesn't grow with
/// the edit, no cut falls inside a dissolve, and the windows cover every frame once.
#[test]
fn render_windows_hold_a_few_clips_however_long_the_edit() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let rate = Rate::of(30.0);
    // n two-second clips from one source, every fifth dissolving in from the one before over 15
    // frames, a lower third over every tenth: the edit, its dissolves, its length.
    let long = |n: i64, source: &str| {
        let mut t = Timeline::default();
        let mut v2 = Track::new("V2", TrackKind::Video);
        let (mut end, mut dissolves) = (0, Vec::new());
        for k in 0..n {
            let dissolve = k % 5 == 4;
            let at = if dissolve { end - 15 } else { end };
            let mut c = clip(&format!("c{k}"), source, 30, 90, at, rate);
            if dissolve {
                c.transition_in = Some(Transition::dissolve(rate.seconds(15)));
                dissolves.push((at, end));
            }
            t.tracks[0].items.push(Item::Clip(c));
            if k % 10 == 0 {
                v2.items.push(Item::Title(Title { id: format!("t{k}"), text: "Name".into(), sub: String::new(), style: "lower".into(), pos: "bl".into(), at: rate.seconds(at + 10), duration: rate.seconds(45), anim: "slide".into(), extra: Map::new() }));
            }
            end = at + 60;
        }
        t.tracks.insert(1, v2);
        validate(&t).unwrap();
        (t, dissolves, end)
    };
    let mut media = media();
    media.insert("assets/uhd.mov".into(), Media { width: 3840, height: 2160, pix_fmt: Some("yuv420p10le".into()), ..media["assets/A.mov"].clone() });
    // The windows of an edit of n clips: how many, and the most inputs one has.
    let plan = |n: i64, source: &str, format: Format| {
        let (t, dissolves, end) = long(n, source);
        let w = render::windows(&t, &media, Quality::Final, format);
        assert_eq!((w[0].0, w[w.len() - 1].1), (0, end));
        assert!(w.windows(2).all(|p| p[0].0 < p[0].1 && p[0].1 == p[1].0), "{w:?}");
        for (_, cut) in &w {
            assert!(!dissolves.iter().any(|(s, e)| s < cut && cut < e), "a cut at {cut} inside a dissolve");
        }
        let (mut frames, mut most) = (0, 0);
        for &span in &w {
            let g = render::video(film, &t, Quality::Final, format, &media, &fonts, scratch.path(), span).unwrap();
            frames += g.frames;
            most = most.max(g.inputs.len());
        }
        assert_eq!(frames, end, "every frame once");
        (w.len(), most)
    };
    let (n100, most100) = plan(100, "assets/A.mov", Format::H264);
    let (n300, most300) = plan(300, "assets/A.mov", Format::H264);
    println!("1080p: 100 clips in {n100} windows (at most {most100} inputs), 300 in {n300} (at most {most300})");
    // Three times the clips: about three times the windows, the same few clips in each.
    assert!(n100 > 1 && n300 >= 3 * n100 - 2, "{n100} {n300}");
    assert!(most300 <= most100 + 1 && most300 < 40, "{most100} {most300}");
    // 4K 10-bit sources hold more each: fewer to a window.
    let (n4k, most4k) = plan(300, "assets/uhd.mov", Format::Hevc10);
    println!("4K 10-bit: 300 clips in {n4k} windows (at most {most4k} inputs)");
    assert!(most4k < most300 && n4k > n300, "{most4k} {most300}");
}

/// Titles count in a window's budget as the RGBA frames they hold: a long clip under 360 five-frame
/// titles (burned-in captions) is cut so a window holds at most 7 of them at 1080p and 18 at the
/// preview's size (18 at 1080p when a title counted as two 4:2:0 frames).
#[test]
fn render_windows_count_titles_as_what_they_hold() {
    let rate = Rate::of(30.0);
    let mut t = Timeline::default();
    t.tracks[0].items.push(Item::Clip(clip("long", "assets/A.mov", 0, 1800, 0, rate)));
    let mut v2 = Track::new("V2", TrackKind::Video);
    for k in 0..360 {
        v2.items.push(Item::Title(Title { id: format!("t{k}"), text: "A caption".into(), sub: String::new(), style: "lower".into(), pos: "bc".into(), at: rate.seconds(5 * k), duration: rate.seconds(5), anim: "none".into(), extra: Map::new() }));
    }
    t.tracks.insert(1, v2);
    validate(&t).unwrap();
    for (quality, limit) in [(Quality::Final, 7), (Quality::Preview, 18)] {
        let w = render::windows(&t, &media(), quality, Format::H264);
        assert_eq!((w[0].0, w[w.len() - 1].1), (0, 1800));
        let most = w.iter().map(|&(s, e)| (0..360).filter(|k| 5 * k < e && 5 * k + 5 > s).count()).max().unwrap();
        println!("{quality:?}: {} windows, at most {most} titles in one", w.len());
        assert!(most <= limit, "{quality:?}: {most} titles in a window");
    }
}

/// A clip decodes on threads by its source's size and the render: in a final the encoder sets the
/// pace, 2; in a preview the decoders do, 4 per 1080p of source, 8 at most (a 4K source).
#[test]
fn render_decodes_a_clip_on_threads_by_its_source_and_the_render() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let fonts = Fonts { regular: None, semibold: None, bold: None };
    let rate = Rate::of(30.0);
    let mut media = media();
    media.insert("assets/uhd.mov".into(), Media { width: 3840, height: 2160, ..media["assets/A.mov"].clone() });
    media.insert("assets/small.mov".into(), Media { width: 640, height: 360, ..media["assets/A.mov"].clone() });
    let threads = |source: &str, quality: Quality| {
        let mut t = Timeline::default();
        t.tracks[0].items.push(Item::Clip(clip("c", source, 0, 60, 0, rate)));
        let g = render::video(film, &t, quality, Format::H264, &media, &fonts, scratch.path(), (0, 60)).unwrap();
        assert_eq!(g.inputs[0][0], "-threads");
        g.inputs[0][1].clone()
    };
    assert_eq!(threads("assets/small.mov", Quality::Final), "2");
    assert_eq!(threads("assets/A.mov", Quality::Final), "2");
    assert_eq!(threads("assets/uhd.mov", Quality::Final), "2");
    assert_eq!(threads("assets/small.mov", Quality::Preview), "4");
    assert_eq!(threads("assets/A.mov", Quality::Preview), "4");
    assert_eq!(threads("assets/uhd.mov", Quality::Preview), "8");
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

/// 0.9.2: the preview's stems. Each audio clip's sound before its level, fades and leveller (its
/// timeline volume and voice tools in it), from the same decode as its sound in the mix (which
/// is unchanged); muted clips and muted tracks too, for the stems only; one stem per track and
/// another where clips overlap (the dissolve), so the player can set each clip's level alone.
#[test]
fn preview_stems_carry_each_clip_before_its_level() {
    let scratch = tempfile::tempdir().unwrap();
    let film = Path::new("C:/films/demo");
    let mut t = sample(29.97);
    if let Item::Clip(c) = &mut t.tracks[2].items[1] {
        c.effects = json!({ "gain_db": 4.0, "fade_in": 1.0, "audio": { "highpass": 80.0 } }).as_object().unwrap().clone();
    }
    if let Item::Clip(c) = &mut t.tracks[2].items[2] {
        c.effects = json!({ "gain_db": -2.0, "fade_in": 0.5, "loudness": -16.0 }).as_object().unwrap().clone();
    }
    t.tracks[3].muted = true;
    let ready = HashMap::new();
    let mix = render::sound_batches(film, &t, &media(), scratch.path()).unwrap();
    let s = render::sound_with_stems(film, &t, &media(), scratch.path(), &ready).unwrap();
    // The mix is the same clips at the same samples: the muted music isn't in it.
    let starts = |b: &render::Sound| b.batches.iter().flat_map(|b| b.outputs.iter().map(|(_, at)| *at)).collect::<Vec<_>>();
    assert_eq!(starts(&mix), [0, 216216, 640640]);
    assert_eq!(starts(&s), starts(&mix));
    assert!(mix.lanes.is_empty() && mix.clips.is_empty() && mix.batches.iter().all(|b| b.stems.is_empty()));
    // Stems: A1's clips, the dissolve's second clip on a stem of its own, and the muted music.
    assert_eq!(s.lanes, [2, 2, 3]);
    let ids: Vec<(&str, &str, usize, bool)> = s.clips.iter().map(|c| (c.id.as_str(), c.track.as_str(), c.lane, c.in_mix)).collect();
    assert_eq!(ids, [("as", "A1", 0, true), ("bs", "A1", 1, true), ("cs", "A1", 0, true), ("m", "A2", 2, false)]);
    let (a, b, m) = (&s.clips[0], &s.clips[1], &s.clips[3]);
    assert!((a.xfade_out - 0.5005).abs() < 1e-9 && a.xfade_in == 0.0 && (b.xfade_in - 0.5005).abs() < 1e-9, "{a:?} {b:?}");
    assert!((b.at - 135.0 * 1001.0 / 30000.0).abs() < 1e-9 && (b.len - 150.0 * 1001.0 / 30000.0).abs() < 1e-9, "{b:?}");
    assert_eq!((m.volume_db, b.effects.get("gain_db").and_then(|v| v.as_f64())), (-6.0, Some(4.0)));
    let one = &s.batches[0];
    assert_eq!(one.stems.iter().map(|(_, at, i)| (*at, *i)).collect::<Vec<_>>(), [(0, 0), (216216, 1), (640640, 2), (0, 3)]);
    // bs: its voice tools before the split, its level, fade and leveller after it, in the mix only.
    let line = |label: &str| one.filter.lines().find(|l| l.trim_end_matches(';').contains(&format!("[{label}]"))).unwrap_or_else(|| panic!("{label}: {}", one.filter)).to_owned();
    let stem_b = line(&one.stems[1].0);
    let split = one.filter.lines().find(|l| l.contains("asplit=2") && l.contains("B.mov")).unwrap();
    assert!(split.contains("highpass=f=80:p=2,asplit=2") && !split.contains("volume=4") && !split.contains("afade"), "{split}");
    assert!(stem_b.starts_with("[p") && stem_b.contains("aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,apad=whole_dur=5.005") && !stem_b.contains("afade"), "{stem_b}");
    let mix_b = line(&one.outputs[1].0);
    assert!(mix_b.starts_with("[q") && mix_b.contains("anull,volume=4.00dB,afade=t=in:st=0:d=1.000,afade=t=in:st=0:d=0.5005"), "{mix_b}");
    // cs has a loudness target, which ffmpeg's leveller follows as the sound goes: its stem is its
    // sound after its level, fade and leveller, as the mix has it (the split comes after them), so
    // the player plays it exactly as rendered. Its mix is the same filters in the same order.
    assert_eq!(s.clips.iter().map(|c| c.leveled).collect::<Vec<_>>(), [false, false, true, false]);
    let split_c = one.filter.lines().find(|l| l.contains("asplit=2") && l.contains("C.mov")).unwrap();
    assert!(split_c.contains("volume=-2.00dB,afade=t=in:st=0:d=0.500,loudnorm=I=-16.0:TP=-1:LRA=11,aresample=48000,asplit=2"), "{split_c}");
    let (stem_c, mix_c) = (line(&one.stems[2].0), line(&one.outputs[2].0));
    assert!(stem_c.starts_with("[p") && !stem_c.contains("loudnorm") && stem_c.contains("apad=whole_dur=1.5015"), "{stem_c}");
    assert!(mix_c.starts_with("[q") && mix_c.contains("anull,aformat=") && !mix_c.contains("loudnorm") && !mix_c.contains("volume"), "{mix_c}");
    let plain_c = mix.batches[0].filter.lines().find(|l| l.contains("C.mov")).unwrap();
    assert!(plain_c.contains("volume=-2.00dB,afade=t=in:st=0:d=0.500,loudnorm=I=-16.0:TP=-1:LRA=11,aresample=48000,aformat="), "{plain_c}");
    // The muted music: its stem only, with its timeline volume.
    let stem_m = line(&one.stems[3].0);
    assert!(stem_m.contains("music.wav") && stem_m.contains("volume=-6dB") && !stem_m.contains("asplit"), "{stem_m}");
    // Where the stems go: beside the preview, named by it.
    assert_eq!(render::sound_for("edit/previews/preview-0123456789abcdef.mp4"), "edit/previews/preview-0123456789abcdef.sound.json");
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

    /// Music added by hand (0.9.2): the clip as the app's placeSource() saves it (the film's music/<sha>.mp3 on
    /// its own audio track, 12 dB down, no link) is heard in the export and in the preview where it sits, at
    /// that level, and not before it starts. A clip whose file has left the film is refused in plain words.
    #[test]
    #[ignore]
    fn real_music_placed_by_hand_is_heard_in_the_export() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let a = |p: &str| film.join(p);
        // Footage with a 440 Hz tone for 4 s, then silent footage; the music is a 1000 Hz tone from 2 s to 8 s.
        make(&ff, &a("assets/red.mp4"), &["-f", "lavfi", "-i", "color=c=red:s=320x180:r=30:d=4", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        make(&ff, &a("assets/green.mp4"), &["-f", "lavfi", "-i", "color=c=0x00ff00:s=320x180:r=30:d=4", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        let song = "music/0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a9c0f3a.mp3";
        make(&ff, &a(song), &["-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=44100:duration=6", "-c:a", "libmp3lame", "-b:a", "192k"]);
        let build = |db: f64, mp3: &str| {
            let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
            let mut red = clip("red", "assets/red.mp4", 0.0, 4.0, 0.0);
            let mut red_s = red.clone();
            red_s.id = "red_s".into();
            red.link = Some("red_s".into());
            red_s.link = Some("red".into());
            t.tracks[0].items = vec![Item::Clip(red), Item::Clip(clip("green", "assets/green.mp4", 0.0, 4.0, 4.0))];
            t.tracks[1].items = vec![Item::Clip(red_s)];
            let placed: Item = serde_json::from_value(json!({"id":"clip-9","kind":"clip","source":mp3,"in":0,"out":6,"at":2,"speed":1,"volume_db":db,"muted":false,"link":null,"transition_in":null,"effects":{}})).unwrap();
            let mut a2 = Track::new("A2", TrackKind::Audio);
            a2.items = vec![placed];
            t.tracks.push(a2);
            t
        };
        let t = build(-12.0, song);
        validate(&t).unwrap();
        let out = film.join(render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap());
        let (_, before) = sound(&ff, &out, 0.5, 1.0);
        let (bed, pitch) = sound(&ff, &out, 5.0, 2.0);
        assert!((800.0..960.0).contains(&before), "before the music starts only the footage sounds: {before} crossings a second");
        assert!(bed > 0.005 && (1900.0..2100.0).contains(&pitch), "the music is not in the export where it sits: rms {bed}, {pitch} crossings a second");
        let full = film.join(render::render(&ff, film, &build(0.0, song), Quality::Final, Format::H264, |_| {}).unwrap());
        let (loud, _) = sound(&ff, &full, 5.0, 2.0);
        let down = 20.0 * (bed / loud).log10();
        assert!((-12.6..-11.4).contains(&down), "the music sits {down:.2} dB under its own level, not 12");
        let preview = film.join(render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {}).unwrap());
        let (heard, pitch) = sound(&ff, &preview, 5.0, 2.0);
        assert!(heard > 0.005 && (1900.0..2100.0).contains(&pitch), "the music is not in the preview: rms {heard}, {pitch} crossings a second");
        // Its file left the film while its clip stayed: the export says so and makes nothing.
        let gone = build(-12.0, "music/ffffffff.mp3");
        let refused = format!("{:?}", render::render(&ff, film, &gone, Quality::Final, Format::H264, |_| {}).unwrap_err());
        assert!(refused.contains("file is missing"), "{refused}");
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
        // Every clip's first and last frame (the edit is cut into windows of a few dozen).
        for k in 0..300usize {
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

    /// Each decoded video frame's md5 (ffmpeg's framemd5), in order.
    fn frame_md5s(ff: &Path, video: &Path) -> Vec<String> {
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v", "-f", "framemd5", "pipe:1"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.rsplit(',').next().unwrap().trim().to_owned()).collect()
    }

    /// One unit of a file's video time base, in seconds (the `#tb 0: num/den` line `framecrc`
    /// writes before the packets).
    fn time_base_unit(ff: &Path, video: &Path) -> f64 {
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "framecrc", "pipe:1"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout);
        let tb = text.lines().find_map(|l| l.strip_prefix("#tb 0:")).expect("a time base line");
        let (num, den) = tb.trim().split_once('/').expect("num/den");
        num.parse::<f64>().unwrap() / den.parse::<f64>().unwrap()
    }

    /// When the mono sound first passes `level` after `from` seconds, in seconds.
    fn onset(ff: &Path, video: &Path, from: f64, level: f64) -> f64 {
        let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-vn", "-ac", "1", "-ar", "48000", "-f", "s16le", "pipe:1"]).output().unwrap();
        let s: Vec<f64> = out.stdout.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f64 / 32768.0).collect();
        let k = (from * 48000.0) as usize + s[(from * 48000.0) as usize..].iter().position(|v| v.abs() > level).expect("a sound past the level");
        k as f64 / 48000.0
    }

    /// Cutting the picture into windows, each its own ffmpeg, changes no frame. With joins just
    /// before, at and just after a dissolve, a title, a hard cut and a flash frame (and one
    /// through the middle of a clip), every frame is the one a single window makes, the edit
    /// keeps its frame count, and the flash's beep stays on the flash.
    #[test]
    #[ignore]
    fn real_render_window_joins_change_no_frame() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let r = "30000/1001";
        for (name, src, hz) in [("a", "testsrc2", 440), ("b", "testsrc", 880)] {
            make(&ff, &film.join(format!("assets/{name}.mp4")), &["-f", "lavfi", "-i", &format!("{src}=s=160x90:r={r}:d=12"), "-f", "lavfi", "-i", &format!("sine=frequency={hz}:sample_rate=48000:duration=12"), "-c:v", "libx264", "-g", "48", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        }
        // Black with one white frame, frame 45 (1.5015 s), and a beep from then for 0.1 s.
        make(&ff, &film.join("assets/flash.mp4"), &[
            "-f", "lavfi", "-i", &format!("color=c=black:s=160x90:r={r}:d=4,geq=lum='255*eq(N\\,45)':cb=128:cr=128"),
            "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=48000:duration=4,volume=volume=0:enable='not(between(t\\,1.5015\\,1.6015))'",
            "-c:v", "libx264", "-g", "48", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        ]);
        // V1: a (0-90) dissolving into b (75-195) over 15 frames, a hard cut to the flash clip
        // (195-255, its flash at 225), a again (255-405). V2: a sliding lower third (140-230).
        // A1: their sound, with the same crossfade.
        let mut t = Timeline { fps: 29.97, width: 320, height: 180, ..Timeline::default() };
        let rate = t.rate();
        let s = |f: i64| rate.seconds(f);
        let mut b = clip("b", "assets/b.mp4", s(30), s(150), s(75));
        b.transition_in = Some(Transition::dissolve(s(15)));
        let v1 = vec![clip("a", "assets/a.mp4", s(30), s(120), 0.0), b, clip("f", "assets/flash.mp4", s(15), s(75), s(195)), clip("a2", "assets/a.mp4", s(60), s(210), s(255))];
        let mut a1 = v1.clone();
        for (v, au) in v1.iter().zip(a1.iter_mut()) {
            au.id = format!("{}s", v.id);
        }
        t.tracks[0].items = v1.into_iter().map(Item::Clip).collect();
        t.tracks[1].items = a1.into_iter().map(Item::Clip).collect();
        let mut v2 = Track::new("V2", TrackKind::Video);
        v2.items = vec![Item::Title(Title { id: "n".into(), text: "Join".into(), sub: "Here".into(), style: "lower".into(), pos: "bl".into(), at: s(140), duration: s(90), anim: "slide".into(), extra: Map::new() })];
        t.tracks.insert(1, v2);
        validate(&t).unwrap();
        let cut_at = |cuts: &[i64]| {
            let scratch = tempfile::tempdir().unwrap();
            // ProRes: each frame encoded on its own, so equal frames in are equal frames out.
            let rel = render::render_cut(scratch.path(), &ff, film, &t, Quality::Final, Format::ProresHq, Some(cuts), |_| {}).unwrap();
            film.join(rel)
        };
        let whole = cut_at(&[]);
        let want = frame_md5s(&ff, &whole);
        assert_eq!(want.len(), 405, "every frame of the edit");
        let flash_at = |video: &Path| frame_colors(&ff, video).iter().position(|c| c[0] > 128).expect("the flash");
        assert_eq!(flash_at(&whole), 225);
        // No cut falls inside the dissolve (76-89): the planner never puts one there.
        for (what, cuts) in [("before", vec![74, 139, 194, 224, 300]), ("at", vec![75, 90, 140, 195, 225, 230]), ("after", vec![91, 141, 196, 226, 231, 301])] {
            let out = cut_at(&cuts);
            let got = frame_md5s(&ff, &out);
            let wrong: Vec<usize> = (0..want.len().max(got.len())).filter(|f| want.get(*f) != got.get(*f)).collect();
            println!("joins {what} {cuts:?}: {} frames, {} differ from one window: {wrong:?}", got.len(), wrong.len());
            assert!(got.len() == 405 && wrong.is_empty(), "joins {what} {cuts:?}: frames {wrong:?} differ (of {})", got.len());
            // The beep starts on the flash frame (within a frame).
            let flash = rate.seconds(flash_at(&out) as i64);
            let beep = onset(&ff, &out, s(200), 0.05);
            println!("  flash at {flash:.4} s, beep at {beep:.4} s");
            assert!((beep - flash).abs() < rate.seconds(1), "beep {beep} vs flash {flash}");
        }
    }

    /// A phone's portrait clip (landscape frames with a display rotation of 90 or 270 degrees) is
    /// turned upright like any ffmpeg input: pillarboxed in a landscape edit, its left edge black,
    /// its halves top and bottom, the other way up for the other angle.
    #[test]
    #[ignore]
    fn real_render_turns_a_rotated_phone_clip_upright() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        // Stored 320x180: red left half, blue right half.
        let stored = film.join("work/stored.mp4");
        make(&ff, &stored, &["-f", "lavfi", "-i", "color=c=red:s=160x180:r=30:d=1[l];color=c=blue:s=160x180:r=30:d=1[r];[l][r]hstack", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        let blue = |c: [u8; 3]| c[2] > 150 && c[0] < 80;
        let red = |c: [u8; 3]| c[0] > 150 && c[2] < 80;
        let mut tops = Vec::new();
        for angle in ["90", "270"] {
            let phone = film.join(format!("assets/phone{angle}.mp4"));
            make(&ff, &phone, &["-display_rotation:v:0", angle, "-i", &stored.to_string_lossy(), "-c", "copy"]);
            let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
            t.tracks[0].items = vec![Item::Clip(clip("p", &format!("assets/phone{angle}.mp4"), 0.0, 1.0, 0.0))];
            let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
            let out = film.join(rel);
            let (left, top, bottom) = (color(&ff, &out, 10, (0, 60, 30, 60)), color(&ff, &out, 10, (130, 10, 60, 40)), color(&ff, &out, 10, (130, 130, 60, 40)));
            println!("rotated {angle}: left edge {left:?}, top {top:?}, bottom {bottom:?}");
            assert!(left.iter().all(|v| *v < 40), "{angle}: pillarboxed, so the left edge is black: {left:?}");
            assert!((blue(top) && red(bottom)) || (red(top) && blue(bottom)), "{angle}: top {top:?}, bottom {bottom:?}");
            tops.push(blue(top));
        }
        assert_ne!(tops[0], tops[1], "90 and 270 degrees turn opposite ways");
    }

    /// Make a Short (0.9.2): a 4:5 Short of a 320x180 film whose picture is four bands (red,
    /// green, blue, white, 80 px each) exports 1080x1350 showing the chosen window and nothing
    /// else: Right is the last 144 px (64 of blue, 80 of white), Left the first (80 red, 64 green).
    /// The range is the chosen part: the source turns from the bands to grey at 2 s.
    #[test]
    #[ignore]
    fn real_short_exports_its_shape_and_the_chosen_window() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let bands = "color=c=red:s=80x180:r=30:d=4[a];color=c=0x00ff00:s=80x180:r=30:d=4[b];color=c=blue:s=80x180:r=30:d=4[c];color=c=white:s=80x180:r=30:d=4[d];[a][b][c][d]hstack=inputs=4,drawbox=enable='gte(t,2)':color=gray:t=fill";
        make(&ff, &film.join("assets/bands.mp4"), &["-f", "lavfi", "-i", bands, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]);
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
        let (mut v, mut a) = (clip("v", "assets/bands.mp4", 0.0, 4.0, 0.0), clip("a", "assets/bands.mp4", 0.0, 4.0, 0.0));
        (v.link, a.link) = (Some("a".into()), Some("v".into()));
        t.tracks[0].items = vec![Item::Clip(v)];
        t.tracks[1].items = vec![Item::Clip(a)];
        let red = |c: [u8; 3]| c[0] > 180 && c[1] < 70 && c[2] < 70;
        let green = |c: [u8; 3]| c[1] > 180 && c[0] < 70 && c[2] < 70;
        let blue = |c: [u8; 3]| c[2] > 180 && c[0] < 70 && c[1] < 70;
        let white = |c: [u8; 3]| c.iter().all(|v| *v > 200);
        for (across, shape, size) in [(1.0, "4:5", (1080u32, 1350u32)), (0.0, "4:5", (1080, 1350)), (0.5, "9:16", (1080, 1920)), (0.5, "1:1", (1080, 1080))] {
            replace(film, t.clone()).unwrap();
            let plan = short::Plan { aspect: shape.into(), across, down: 0.5, from: 0.5, to: Some(1.5) };
            let made = short::apply(film, &plan).unwrap().expect("the film has an edit");
            let s = load(film).unwrap().timeline.unwrap();
            let out = film.join(render::render(&ff, film, &s, Quality::Final, Format::H264, |_| {}).unwrap());
            let m = probe(&ff, &out).unwrap();
            println!("{shape} across {across}: {}x{}, {:.2} s, window {}", m.width, m.height, m.seconds, made["crop"]);
            assert_eq!((m.width, m.height), size, "{shape}");
            assert!((m.seconds - 1.0).abs() < 0.1, "1 s of the edit: {}", m.seconds);
            assert_eq!(frame_count(&ff, &out), 30);
            let (w, h) = size;
            // No bars: the corners and the edges' middles are picture, never black.
            for (x, y) in [(0, 0), (w - 8, 0), (0, h - 8), (w - 8, h - 8), (w / 2, 0), (w / 2, h - 8), (0, h / 2), (w - 8, h / 2)] {
                let c = color(&ff, &out, 10, (x, y, 8, 8));
                assert!(c.iter().any(|v| *v > 120), "{shape} across {across}: black at {x},{y}: {c:?}");
            }
            if shape != "4:5" {
                continue;
            }
            // 144 source px fill 1080: 7.5 output px each. The join of the two bands is at 480 (Right,
            // 64 px of blue then white) or 600 (Left, 80 px of red then green), all the way down.
            for y in [100, 675, 1250] {
                let (l, r, near_l, near_r) = if across == 1.0 { (20, 1000, 440, 520) } else { (20, 1000, 560, 640) };
                let at = |x: u32| color(&ff, &out, 10, (x, y, 30, 30));
                if across == 1.0 {
                    assert!(blue(at(l)) && blue(at(near_l - 15)) && white(at(near_r)) && white(at(r)), "Right, y {y}: {:?} {:?} {:?} {:?}", at(l), at(near_l - 15), at(near_r), at(r));
                } else {
                    assert!(red(at(l)) && red(at(near_l - 15)) && green(at(near_r)) && green(at(r)), "Left, y {y}: {:?} {:?} {:?} {:?}", at(l), at(near_l - 15), at(near_r), at(r));
                }
            }
        }
        // The whole edit as a Short runs into the grey part; the 0.5-1.5 s one above never did.
        replace(film, t.clone()).unwrap();
        short::apply(film, &short::Plan { aspect: "4:5".into(), across: 0.0, down: 0.5, from: 1.5, to: None }).unwrap();
        let s = load(film).unwrap().timeline.unwrap();
        let out = film.join(render::render(&ff, film, &s, Quality::Final, Format::H264, |_| {}).unwrap());
        let (early, late) = (color(&ff, &out, 3, (20, 600, 30, 30)), color(&ff, &out, 60, (20, 600, 30, 30)));
        assert!(red(early) && late.iter().all(|v| (100..160).contains(v)), "1.5 s on: red, then grey from 2 s: {early:?} {late:?}");
        assert_eq!(frame_count(&ff, &out), 75);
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

    /// A path that starts with letters and slashes up to an '=' (a share like
    /// \\nas\video\my=film, or a relative my=film) reaches ffmpeg as one file name: a real file
    /// opens, and a share that isn't there fails on that whole name, not as an unknown option.
    #[test]
    #[ignore]
    fn real_filter_paths_with_an_equals_sign_reach_the_file() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        make(&ff, &dir.path().join("my=film/a.mp4"), &["-f", "lavfi", "-i", "color=c=red:s=64x36:r=30:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
        let run = |graph: String| {
            let out = Command::new(&ff).current_dir(dir.path()).args(["-hide_banner", "-v", "error", "-filter_complex", &graph, "-frames:v", "1", "-f", "null", "-"]).output().unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
        };
        let (ok, said) = run(format!("movie={},trim=end_frame=1", crate::logfootage::filter_path(Path::new("my=film/a.mp4"))));
        assert!(ok, "the relative file: {said}");
        let share = Path::new(r"\\localhost\rw-no-such-share\my=film\a.mp4");
        let (ok, said) = run(format!("movie={},trim=end_frame=1", crate::logfootage::filter_path(share)));
        println!("{said}");
        assert!(!ok && !said.contains("Option not found") && said.contains("//localhost/rw-no-such-share/my=film/a.mp4"), "{said}");
    }

    /// Measuring harness for a long edit (prints, checks only the frame count): RW_MEASURE_CLIPS
    /// (150) clips of 60 frames at 29.97, each with its sound, cut out of order from
    /// RW_MEASURE_FILM's assets/src.mp4 (RW_MEASURE_SOURCE_SECONDS long, 600), at RW_MEASURE_SIZE
    /// (1920x1080), RW_MEASURE_QUALITY final|preview, RW_MEASURE_FORMAT h264|hevc10. Memory is
    /// read from outside, by following the ffmpeg processes this test starts.
    #[test]
    #[ignore]
    fn measure_long_edit_from_one_source() {
        let ff = ff();
        let var = |k: &str| std::env::var(k).ok();
        let film = PathBuf::from(var("RW_MEASURE_FILM").expect("RW_MEASURE_FILM"));
        let size = var("RW_MEASURE_SIZE").unwrap_or("1920x1080".into());
        let (w, h) = size.split_once('x').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())).unwrap();
        let quality = if var("RW_MEASURE_QUALITY").as_deref() == Some("preview") { Quality::Preview } else { Quality::Final };
        let format = if var("RW_MEASURE_FORMAT").as_deref() == Some("hevc10") { Format::Hevc10 } else { Format::H264 };
        let n: i64 = var("RW_MEASURE_CLIPS").and_then(|v| v.parse().ok()).unwrap_or(150);
        let src_seconds: f64 = var("RW_MEASURE_SOURCE_SECONDS").and_then(|v| v.parse().ok()).unwrap_or(600.0);
        let mut t = Timeline { fps: 29.97, width: w, height: h, ..Timeline::default() };
        let rate = t.rate();
        let src_frames = rate.frames(src_seconds);
        let (mut v, mut a) = (Vec::new(), Vec::new());
        for k in 0..n {
            // In points spread over the whole source, out of order.
            let from = (k * 7919) % (src_frames - 180);
            let mut c = clip(&format!("v{k}"), "assets/src.mp4", rate.seconds(from), rate.seconds(from + 60), rate.seconds(60 * k));
            let mut s = c.clone();
            s.id = format!("a{k}");
            c.link = Some(s.id.clone());
            s.link = Some(c.id.clone());
            v.push(Item::Clip(c));
            a.push(Item::Clip(s));
        }
        t.tracks[0].items = v;
        t.tracks[1].items = a;
        let _ = std::fs::remove_dir_all(film.join("out"));
        let _ = std::fs::remove_dir_all(film.join("edit"));
        let started = std::time::Instant::now();
        let mut first: Option<f64> = None;
        let rel = render::render(&ff, &film, &t, quality, format, |p| {
            if p > 0 {
                first.get_or_insert(started.elapsed().as_secs_f64());
            }
        })
        .unwrap();
        let took = started.elapsed().as_secs_f64();
        let frames = frame_count(&ff, &film.join(&rel));
        println!("MEASURE {size} {quality:?} {format:?} {n} clips: rendered in {took:.1} s (first progress at {:.1} s), {frames} frames -> {rel}", first.unwrap_or(-1.0));
        assert_eq!(frames, 60 * n as u64);
    }

    /// The peak working set of an ffmpeg run to its end, in MB.
    fn peak_mb(ff: &Path, args: &[String]) -> f64 {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        let mut child = Command::new(ff).args(args).stdin(std::process::Stdio::null()).spawn().unwrap();
        assert!(child.wait().unwrap().success(), "{args:?}");
        // The process's counters stay readable through its handle after it ends.
        let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        assert!(unsafe { K32GetProcessMemoryInfo(child.as_raw_handle() as _, &mut c, c.cb) } != 0);
        c.PeakWorkingSetSize as f64 / 1048576.0
    }

    fn floats(path: &Path) -> Vec<f32> {
        std::fs::read(path).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    /// `n` audio clips of 12 frames on A1 from a 48 kHz noise, every 5th dissolving over 3 frames
    /// into the one before, every 7th at double speed, every 11th at -6 dB, every 13th levelled
    /// to -16 LUFS; under them on A2 a 44.1 kHz noise in clips of 20 s; then a second of silence
    /// and a last clip of 15 frames, at `rate` Hz. Where the last clip starts, in frames.
    fn sound_edit(n: usize, rate: u32) -> (Timeline, i64) {
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, sample_rate: rate, ..Timeline::default() };
        let s = |f: i64| f as f64 / 30.0;
        let (mut a1, mut at) = (Vec::new(), 0i64);
        for k in 0..n {
            let from = (k as i64 * 37) % 3000;
            let mut c = clip(&format!("s{k}"), "assets/talk.wav", s(from), s(from + 12), s(at));
            if k % 5 == 4 {
                at -= 3;
                c.at = s(at);
                c.transition_in = Some(Transition::dissolve(0.1));
            }
            if k % 7 == 6 {
                c.speed = 2.0;
                c.out = s(from + 24);
            }
            if k % 11 == 10 {
                c.volume_db = -6.0;
            }
            if k % 13 == 12 {
                c.effects.insert("loudness".into(), json!(-16.0));
            }
            a1.push(Item::Clip(c));
            at += 12;
        }
        let last = at + 30;
        a1.push(Item::Clip(clip("last", "assets/talk.wav", s(100), s(115), s(last))));
        let mut a2 = Track::new("A2", TrackKind::Audio);
        let mut bed = 0i64;
        while bed < at {
            let len = (at - bed).min(600);
            a2.items.push(Item::Clip(clip(&format!("bed{bed}"), "assets/music.wav", s((bed / 600 * 390) % 2400), s((bed / 600 * 390) % 2400 + len), s(bed))));
            bed += len;
        }
        t.tracks[1].items = a1;
        t.tracks.push(a2);
        validate(&t).unwrap();
        (t, last)
    }

    /// 0.9.2: the preview's stems played at each clip's level (its gain, its fades and the
    /// dissolve's, linear as afade's) add up to the preview's mix, which the stems leave as it
    /// was, to the sample. A muted clip is in its stem, not in the mix. A preview render leaves
    /// the stems beside the preview, with their sound file and each clip's loudness.
    #[test]
    #[ignore]
    fn real_preview_stems_at_each_clips_level_make_the_mix() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        make(&ff, &film.join("assets/talk.wav"), &["-f", "lavfi", "-i", "sine=f=440:r=48000:d=20", "-af", "volume=6dB", "-ac", "2"]);
        make(&ff, &film.join("assets/music.wav"), &["-f", "lavfi", "-i", "anoisesrc=d=20:c=pink:r=48000:a=0.1:s=5", "-ac", "2"]);
        make(&ff, &film.join("assets/pic.mp4"), &["-f", "lavfi", "-i", "testsrc=s=320x180:r=30:d=10", "-pix_fmt", "yuv420p"]);
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
        let mut x = clip("x", "assets/talk.wav", 1.0, 5.0, 0.0);
        x.effects = json!({ "gain_db": -6.0, "fade_in": 0.5 }).as_object().unwrap().clone();
        let mut y = clip("y", "assets/talk.wav", 6.0, 10.5, 3.5);
        y.transition_in = Some(Transition::dissolve(0.5));
        y.volume_db = -3.0;
        y.effects = json!({ "gain_db": 3.0, "fade_out": 1.0 }).as_object().unwrap().clone();
        let mut z = clip("z", "assets/talk.wav", 0.0, 1.0, 8.0);
        z.muted = true;
        let mut m = clip("m", "assets/music.wav", 0.0, 9.0, 0.0);
        m.volume_db = -12.0;
        t.tracks[0].items = vec![Item::Clip(clip("v", "assets/pic.mp4", 0.0, 9.0, 0.0))];
        t.tracks[1].items = vec![Item::Clip(x), Item::Clip(y), Item::Clip(z)];
        let mut a2 = Track::new("A2", TrackKind::Audio);
        a2.items = vec![Item::Clip(m)];
        t.tracks.push(a2);
        validate(&t).unwrap();
        let media: HashMap<String, Media> = ["assets/talk.wav", "assets/music.wav"].into_iter().map(|p| (p.to_owned(), crate::timeline::probe(&ff, &film.join(p)).unwrap())).collect();
        let scratch = tempfile::tempdir().unwrap();
        let sc = scratch.path();
        let scripts = |sound: &render::Sound, tag: &str| -> Vec<PathBuf> {
            sound.batches.iter().enumerate().map(|(k, b)| {
                let p = sc.join(format!("{tag}-{k}.txt"));
                std::fs::write(&p, &b.filter).unwrap();
                p
            }).collect()
        };
        let plain = render::sound_batches(film, &t, &media, sc).unwrap();
        render::mix_sound(&ff, &plain, &scripts(&plain, "plain"), sc, &sc.join("plain.f32")).unwrap();
        let sound = render::sound_with_stems(film, &t, &media, sc, &HashMap::new()).unwrap();
        let lufs = render::mix_sound(&ff, &sound, &scripts(&sound, "stems"), sc, &sc.join("mix.f32")).unwrap();
        let (want, mix) = (floats(&sc.join("plain.f32")), floats(&sc.join("mix.f32")));
        assert_eq!(want, mix, "the stems changed the mix");
        assert_eq!(sound.lanes, [1, 1, 2], "A1, A1's dissolve, A2");
        let lanes: Vec<Vec<f32>> = (0..sound.lanes.len()).map(|k| floats(&render::lane_file(sc, k))).collect();
        // Each clip's level at time t, from its settings as the player reads them.
        let level = |c: &render::StemClip, t: f64| -> f64 {
            let u = t - c.at;
            if u < 0.0 || u >= c.len || !c.in_mix {
                return 0.0;
            }
            let num = |k: &str| c.effects.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let mut g = 10f64.powf(num("gain_db") / 20.0);
            for (d, from) in [(num("fade_in"), u), (num("fade_out"), c.len - u), (c.xfade_in, u), (c.xfade_out, c.len - u)] {
                if d > 0.0 && from < d {
                    g *= (from / d).max(0.0);
                }
            }
            g
        };
        let (mut most, mut peak) = (0.0f64, 0.0f64);
        for n in 0..mix.len() / 2 {
            let t = n as f64 / 48000.0;
            for ch in 0..2 {
                let rebuilt: f64 = sound.clips.iter().map(|c| level(c, t) * lanes[c.lane][2 * n + ch] as f64).sum();
                most = most.max((rebuilt - mix[2 * n + ch] as f64).abs());
                peak = peak.max((mix[2 * n + ch] as f64).abs());
            }
        }
        println!("STEMS {} samples, peak {peak:.3}, rebuilt within {most:.6}; loudness {lufs:?}", mix.len() / 2);
        assert!(peak > 0.1 && most < 2e-3 * peak, "rebuilt within {most} of a {peak} peak");
        // The muted clip: in its stem (the tone), not in the mix (only the quiet music there).
        let z = sound.clips.iter().find(|c| c.id == "z").unwrap();
        let heard = |v: &[f32], from: f64| v[(from * 48000.0) as usize * 2..((from + 0.5) * 48000.0) as usize * 2].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(!z.in_mix && heard(&lanes[z.lane], 8.2) > 0.15 && heard(&mix, 8.2) < 0.03, "z's stem");
        // Loudness of each clip's stem: the 440 Hz tone at +6 dB on the sine's 1/8 is about -16 LUFS;
        // y has 3 dB of timeline volume in it.
        let x = lufs[0].unwrap();
        assert!((-17.0..-14.0).contains(&x), "{lufs:?}");
        assert!((lufs[1].unwrap() - (x - 3.0)).abs() < 0.3, "{lufs:?}");
        // A preview render: the stems beside the preview, named in its sound file.
        let rel = render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {}).unwrap();
        let doc: render::PreviewSound = serde_json::from_slice(&std::fs::read(film.join(render::sound_for(&rel))).unwrap()).unwrap();
        assert_eq!(doc.stems.iter().map(|s| s.track.as_str()).collect::<Vec<_>>(), ["A1", "A1", "A2"]);
        for s in &doc.stems {
            let p = crate::finish::probe(&ff, &film.join(&s.file)).unwrap();
            assert!((p.seconds - 9.0).abs() < 0.1, "{} is {} s", s.file, p.seconds);
        }
        assert!(doc.clips.iter().all(|c| c.lufs.is_some()), "{:?}", doc.clips);
        assert_eq!(render::preview_sound(film, &rel).as_ref(), Some(&doc));
        // Made again, the preview comes from what's there.
        let again = render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {}).unwrap();
        assert_eq!(again, rel);
    }

    /// 0.9.2: a clip rendered with a loudness target plays in the player exactly as rendered. Its
    /// stem is its sound after its level, fades and ffmpeg's leveller, so the stems at each clip's
    /// level still add up to the preview's mix, which they leave as it was. Before, its stem was
    /// its sound before them, and the player played it at one level, the target minus its
    /// loudness: printed here is how far that is from what the leveller makes, second by second
    /// (what a target set after the render is still played with; the Mixer says it is close, not
    /// exact).
    #[test]
    #[ignore]
    fn real_a_clip_rendered_with_a_loudness_target_plays_as_rendered() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        // Speech-like: noise that is quiet for two seconds, then loud for two.
        make(&ff, &film.join("assets/talk.wav"), &["-f", "lavfi", "-i", "anoisesrc=d=24:c=pink:r=48000:a=0.3:s=11", "-af", "volume='if(lt(mod(t,4),2),0.15,0.6)':eval=frame", "-ac", "2"]);
        make(&ff, &film.join("assets/music.wav"), &["-f", "lavfi", "-i", "sine=f=220:r=48000:d=24", "-af", "volume=-20dB", "-ac", "2"]);
        make(&ff, &film.join("assets/pic.mp4"), &["-f", "lavfi", "-i", "testsrc=s=320x180:r=30:d=24", "-pix_fmt", "yuv420p"]);
        let build = |target: bool| {
            let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
            let mut x = clip("x", "assets/talk.wav", 0.0, 10.0, 0.0);
            let mut y = clip("y", "assets/talk.wav", 10.0, 22.0, 9.5);
            y.transition_in = Some(Transition::dissolve(0.5));
            if target {
                x.effects = json!({ "loudness": -16.0 }).as_object().unwrap().clone();
                y.effects = json!({ "gain_db": 3.0, "loudness": -14.0, "fade_in": 3.0, "fade_out": 3.0 }).as_object().unwrap().clone();
            }
            let mut m = clip("m", "assets/music.wav", 0.0, 21.0, 0.0);
            m.effects = json!({ "gain_db": -3.0 }).as_object().unwrap().clone();
            t.tracks[0].items = vec![Item::Clip(clip("v", "assets/pic.mp4", 0.0, 21.0, 0.0))];
            t.tracks[1].items = vec![Item::Clip(x), Item::Clip(y)];
            let mut a2 = Track::new("A2", TrackKind::Audio);
            a2.items = vec![Item::Clip(m)];
            t.tracks.push(a2);
            validate(&t).unwrap();
            t
        };
        let media: HashMap<String, Media> = ["assets/talk.wav", "assets/music.wav"].into_iter().map(|p| (p.to_owned(), crate::timeline::probe(&ff, &film.join(p)).unwrap())).collect();
        let pass = |t: &Timeline, tag: &str| {
            let scratch = tempfile::tempdir().unwrap();
            let sc = scratch.path();
            let scripts = |sound: &render::Sound, tag: &str| -> Vec<PathBuf> {
                sound.batches.iter().enumerate().map(|(k, b)| {
                    let p = sc.join(format!("{tag}-{k}.txt"));
                    std::fs::write(&p, &b.filter).unwrap();
                    p
                }).collect()
            };
            let plain = render::sound_batches(film, t, &media, sc).unwrap();
            render::mix_sound(&ff, &plain, &scripts(&plain, &format!("{tag}-plain")), sc, &sc.join("plain.f32")).unwrap();
            let sound = render::sound_with_stems(film, t, &media, sc, &HashMap::new()).unwrap();
            let lufs = render::mix_sound(&ff, &sound, &scripts(&sound, &format!("{tag}-stems")), sc, &sc.join("mix.f32")).unwrap();
            let lanes: Vec<Vec<f32>> = (0..sound.lanes.len()).map(|k| floats(&render::lane_file(sc, k))).collect();
            (floats(&sc.join("plain.f32")), floats(&sc.join("mix.f32")), sound, lanes, lufs)
        };
        let (want, mix, sound, lanes, _) = pass(&build(true), "target");
        assert_eq!(want, mix, "the stems changed the mix");
        assert_eq!(sound.clips.iter().map(|c| (c.id.as_str(), c.leveled, c.lane)).collect::<Vec<_>>(), [("x", true, 0), ("y", true, 1), ("m", false, 2)]);
        // The level the player plays each clip at while its settings are as rendered: a leveled
        // clip as it is, the dissolve's fades only; another at its gain and fades.
        let level = |c: &render::StemClip, t: f64| -> f64 {
            let u = t - c.at;
            if u < 0.0 || u >= c.len || !c.in_mix {
                return 0.0;
            }
            let num = |k: &str| c.effects.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let (mut g, own) = if c.leveled { (1.0, [(0.0, u), (0.0, u)]) } else { (10f64.powf(num("gain_db") / 20.0), [(num("fade_in"), u), (num("fade_out"), c.len - u)]) };
            for (d, from) in own.into_iter().chain([(c.xfade_in, u), (c.xfade_out, c.len - u)]) {
                if d > 0.0 && from < d {
                    g *= (from / d).max(0.0);
                }
            }
            g
        };
        let (mut most, mut peak) = (0.0f64, 0.0f64);
        for n in 0..mix.len() / 2 {
            let t = n as f64 / 48000.0;
            for ch in 0..2 {
                let rebuilt: f64 = sound.clips.iter().map(|c| level(c, t) * lanes[c.lane][2 * n + ch] as f64).sum();
                most = most.max((rebuilt - mix[2 * n + ch] as f64).abs());
                peak = peak.max((mix[2 * n + ch] as f64).abs());
            }
        }
        println!("LEVELED {} samples, peak {peak:.3}, the stems as the player plays them within {most:.6} of the mix", mix.len() / 2);
        assert!(peak > 0.1 && most < 2e-3 * peak, "rebuilt within {most} of a {peak} peak");
        // One level instead (the target minus the clip's loudness, then its fades), as the player
        // plays a target set after the render: how far from the leveller's, each whole second.
        let (_, _, before, raw, lufs) = pass(&build(false), "plain");
        let rms = |v: &[f32], from: f64, k: &dyn Fn(f64) -> f64| -> f64 {
            let (a, b) = ((from * 48000.0) as usize, ((from + 1.0) * 48000.0) as usize);
            ((a..b).map(|n| (v[2 * n] as f64 * k(n as f64 / 48000.0)).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
        };
        for (id, target, fade) in [("x", -16.0, 0.0), ("y", -14.0, 3.0)] {
            let c = sound.clips.iter().find(|c| c.id == id).unwrap();
            let (b, l) = before.clips.iter().zip(&lufs).find(|(c, _)| c.id == id).map(|(c, l)| (c, l.unwrap())).unwrap();
            assert!(!b.leveled && b.lane == c.lane);
            let one = 10f64.powf((target - l) / 20.0);
            let mut apart: Vec<f64> = Vec::new();
            // Whole seconds clear of the dissolve.
            let mut s = (c.at + 1.0).ceil();
            while s + 1.0 <= c.at + c.len - 1.0 {
                let live = rms(&raw[b.lane], s, &|t| {
                    let u = t - c.at;
                    one * if fade > 0.0 { (u / fade).min((c.len - u) / fade).clamp(0.0, 1.0) } else { 1.0 }
                });
                let made = rms(&lanes[c.lane], s, &|_| 1.0);
                apart.push(20.0 * (live / made).log10());
                s += 1.0;
            }
            let (lo, hi) = apart.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
            println!("ONE LEVEL {id}: stem {l:.1} LUFS, target {target}, fades {fade} s: {lo:+.2} to {hi:+.2} dB from the leveller's, each second {apart:.2?}");
            // Close, not exact: a wrong level (the wrong sign, the gain counted twice) is tens of dB off.
            assert!(lo.abs().max(hi.abs()) < 12.0, "one level is not even close: {apart:.2?}");
        }
    }

    /// 0.9.2: what the preview's stems cost a preview render. A 150 s edit of five 30 s clips
    /// from a 1080p file with sound, music under all of it, rendered as a preview three times with
    /// the stems and three times without (as 0.9.1 made it): with them it may take a quarter
    /// longer, no more. Run alone, in a release build, on a machine doing nothing else:
    ///   cargo test --release -p rw-studio --lib real_preview_stems_cost_a_quarter_at_most -- --ignored --nocapture --test-threads=1
    #[test]
    #[ignore = "timing: run alone"]
    fn real_preview_stems_cost_a_quarter_at_most() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        make(&ff, &film.join("assets/talk.mp4"), &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30:d=40", "-f", "lavfi", "-i", "anoisesrc=d=40:c=pink:r=48000:a=0.2:s=7", "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-ac", "2", "-shortest"]);
        make(&ff, &film.join("assets/music.wav"), &["-f", "lavfi", "-i", "sine=f=220:r=48000:d=150", "-ac", "2"]);
        let mut t = Timeline { fps: 30.0, width: 1920, height: 1080, ..Timeline::default() };
        let (mut pictures, mut sounds) = (Vec::new(), Vec::new());
        for k in 0..5 {
            let (from, at) = (2.0 + k as f64, 30.0 * k as f64);
            pictures.push(Item::Clip(clip(&format!("v{k}"), "assets/talk.mp4", from, from + 30.0, at)));
            let mut a = clip(&format!("a{k}"), "assets/talk.mp4", from, from + 30.0, at);
            a.effects = json!({ "gain_db": k as f64 - 2.0 }).as_object().unwrap().clone();
            sounds.push(Item::Clip(a));
        }
        t.tracks[0].items = pictures;
        t.tracks[1].items = sounds;
        let mut m = clip("m", "assets/music.wav", 0.0, 150.0, 0.0);
        m.volume_db = -12.0;
        let mut a2 = Track::new("A2", TrackKind::Audio);
        a2.items = vec![Item::Clip(m)];
        t.tracks.push(a2);
        validate(&t).unwrap();
        let time = |stems: bool| -> f64 {
            let _ = std::fs::remove_dir_all(film.join("edit"));
            render::NO_STEMS.with(|c| c.set(!stems));
            let from = std::time::Instant::now();
            let made = render::render(&ff, film, &t, Quality::Preview, Format::H264, |_| {});
            let took = from.elapsed().as_secs_f64();
            render::NO_STEMS.with(|c| c.set(false));
            let rel = made.unwrap();
            assert_eq!(render::preview_sound(film, &rel).is_some_and(|d| d.stems.len() == 2), stems, "stems beside {rel}");
            took
        };
        // Once first, unmeasured: the files read into the disk's cache.
        time(false);
        let (mut plain, mut with) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            plain.push(time(false));
            with.push(time(true));
        }
        let middle = |v: &[f64]| {
            let mut v = v.to_vec();
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (p, w) = (middle(&plain), middle(&with));
        println!("STEMS TIME without {plain:.2?} s, with {with:.2?} s: {:+.0}% ({:+.2} s)", (w / p - 1.0) * 100.0, w - p);
        assert!(w <= p * 1.25, "a preview with stems took {w:.2} s, without {p:.2} s: {:+.0}%", (w / p - 1.0) * 100.0);
    }

    /// The sound pass in batches makes the mix one ffmpeg with every clip makes, to the sample,
    /// and holds what a batch holds however many clips there are: 150 and 600 audio clips with
    /// crossfades, double speed, a level change, a loudness target and a 44.1 kHz source, against
    /// one `amix`, in 48, 44.1 and 96 kHz edits (the loudness filter ends at 48 kHz). A
    /// render of it keeps the last clip's sound on its first frame.
    #[test]
    #[ignore]
    fn real_render_sound_batches_mix_what_one_ffmpeg_mixes() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        make(&ff, &film.join("assets/talk.wav"), &["-f", "lavfi", "-i", "anoisesrc=d=120:c=white:r=48000:a=0.2:s=3"]);
        make(&ff, &film.join("assets/music.wav"), &["-f", "lavfi", "-i", "anoisesrc=d=100:c=pink:r=44100:a=0.1:s=5"]);
        let media: HashMap<String, Media> = ["assets/talk.wav", "assets/music.wav"].into_iter().map(|p| (p.to_owned(), crate::timeline::probe(&ff, &film.join(p)).unwrap())).collect();
        let mut batched_peaks = Vec::new();
        for (n, rate) in [(150, 48000), (600, 48000), (150, 44100), (150, 96000)] {
            let (t, _) = sound_edit(n, rate);
            let scratch = tempfile::tempdir().unwrap();
            let sc = scratch.path();
            // One ffmpeg with every clip: what the batches must make.
            let one = render::sound(film, &t, &media, sc).unwrap();
            std::fs::write(sc.join("one.txt"), &one.filter).unwrap();
            let started = std::time::Instant::now();
            let one_peak = peak_mb(&ff, &render::sound_arguments(&sc.join("one.txt"), &[("aout", &sc.join("one.f32"))]));
            let one_took = started.elapsed().as_secs_f64();
            // The batches, as a render runs them.
            let sound = render::sound_batches(film, &t, &media, sc).unwrap();
            let scripts: Vec<PathBuf> = sound.batches.iter().enumerate().map(|(k, b)| {
                let p = sc.join(format!("sound-{k}.txt"));
                std::fs::write(&p, &b.filter).unwrap();
                p
            }).collect();
            let started = std::time::Instant::now();
            render::mix_sound(&ff, &sound, &scripts, sc, &sc.join("mix.f32")).unwrap();
            let took = started.elapsed().as_secs_f64();
            // Each batch's ffmpeg again, for what it holds.
            let mut peak: f64 = 0.0;
            for (k, (b, script)) in sound.batches.iter().zip(&scripts).enumerate() {
                let files: Vec<PathBuf> = (0..b.outputs.len()).map(|i| sc.join(format!("peak-{k}-{i}.f32"))).collect();
                let outs: Vec<(&str, &Path)> = b.outputs.iter().zip(&files).map(|((l, _), f)| (l.as_str(), f.as_path())).collect();
                peak = peak.max(peak_mb(&ff, &render::sound_arguments(script, &outs)));
                for f in files {
                    std::fs::remove_file(f).unwrap();
                }
            }
            let (want, got) = (floats(&sc.join("one.f32")), floats(&sc.join("mix.f32")));
            let differ = want.iter().zip(&got).filter(|(a, b)| a != b).count();
            let most = want.iter().zip(&got).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            println!(
                "SOUND {n} clips at {rate} Hz: one ffmpeg {one_peak:.0} MB in {one_took:.1} s; {} batches, at most {peak:.0} MB each, {took:.1} s; {} samples, {differ} differ (most by {most})",
                sound.batches.len(),
                got.len() / 2
            );
            assert_eq!(got.len() as i64, sound.samples * 2);
            assert_eq!(want.len(), got.len());
            assert_eq!(differ, 0, "most by {most}");
            assert!(peak < one_peak / 2.0 || n < 600, "{peak} MB a batch, {one_peak} MB in one");
            batched_peaks.push(peak);
        }
        assert!(batched_peaks[1] < batched_peaks[0] * 1.15 + 20.0, "{batched_peaks:?}");

        // A render: the last clip's sound starts on its first frame, after a second of silence.
        let (t, last) = sound_edit(150, 48000);
        let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
        let out = film.join(&rel);
        let p = crate::finish::probe(&ff, &out).unwrap();
        let end = (last + 15) as f64 / 30.0;
        assert!((p.seconds - end).abs() < 0.05, "{} s, want {end}", p.seconds);
        let heard = onset(&ff, &out, last as f64 / 30.0 - 0.5, 0.01);
        println!("last clip at {:.4} s, heard from {heard:.4} s", last as f64 / 30.0);
        assert!((heard - last as f64 / 30.0).abs() < 1.0 / 30.0, "heard at {heard}");
    }

    /// A clip at another speed shows, on each edit frame, the source frame on screen at its time
    /// (in + k x speed): 2x, 1.5x, 3x and 0.5x, and 1x around them, from a source with exact
    /// timestamps (MP4) and one with millisecond ones (Matroska). Each source frame's brightness
    /// is 8 x its number.
    #[test]
    #[ignore]
    fn real_render_sped_clips_show_the_frame_on_screen() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let numbered = "color=c=black:s=64x36:r=30000/1001:d=20,format=gray,geq=lum='mod(N*8,256)'";
        make(&ff, &film.join("assets/n.mkv"), &["-f", "lavfi", "-i", numbered, "-c:v", "ffv1"]);
        make(&ff, &film.join("assets/n.mp4"), &["-f", "lavfi", "-i", numbered, "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]);
        let s = |f: i64| f as f64 * 1001.0 / 30000.0;
        // (speed, in point, edit frames): each clip's source frames stay under 32, so its
        // brightness names each one.
        let clips: [(f64, i64, i64); 6] = [(1.0, 3, 6), (2.0, 40, 12), (1.5, 101, 16), (3.0, 150, 10), (0.5, 211, 20), (1.0, 260, 6)];
        for source in ["assets/n.mkv", "assets/n.mp4"] {
            let mut t = Timeline { fps: 29.97, width: 320, height: 180, ..Timeline::default() };
            let mut at = 0;
            for (k, (speed, from, frames)) in clips.iter().enumerate() {
                let mut c = clip(&format!("c{k}"), source, s(*from), s(*from) + s(*frames) * speed, s(at));
                c.speed = *speed;
                t.tracks[0].items.push(Item::Clip(c));
                at += frames;
            }
            validate(&t).unwrap();
            let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
            let out = film.join(&rel);
            let colors = frame_colors(&ff, &out);
            assert_eq!(colors.len() as i64, at, "{source}");
            let (mut k, mut wrong) = (0usize, Vec::new());
            for (speed, from, frames) in clips {
                for n in 0..frames {
                    let want = (from + (n as f64 * speed + 1e-9).floor() as i64) % 32;
                    let got = ((colors[k][1] as f64 / 8.0).round() as i64) % 32;
                    if got != want {
                        wrong.push(format!("{speed}x frame {n}: want {want} got {got}"));
                    }
                    k += 1;
                }
            }
            println!("{source}: {} frames, {} wrong {:?}", colors.len(), wrong.len(), wrong.iter().take(8).collect::<Vec<_>>());
            assert!(wrong.is_empty(), "{source}: {wrong:?}");
            std::fs::remove_file(out).unwrap();
        }
    }

    /// A clip past the end of its file's sound (a phone recording whose sound stops before its
    /// picture) is silent there, as one `amix` has it, and the clips around it keep their sound:
    /// its batch's output for it is silence, not empty (ffmpeg stopped the batch, and the render,
    /// on an empty one). A file of 10 s of picture and 4 s of sound; 1-3 s of it at 0 s, 6-8 s at
    /// 2 s, 2-3 s at 4 s.
    #[test]
    #[ignore]
    fn real_render_a_clip_past_its_sources_sound_is_silent() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let src = "assets/phone.mp4";
        make(&ff, &film.join(src), &["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=30:d=10", "-f", "lavfi", "-i", "anoisesrc=d=4:c=white:r=48000:a=0.2:s=7", "-c:v", "libx264", "-c:a", "aac"]);
        let media = HashMap::from([(src.to_owned(), crate::timeline::probe(&ff, &film.join(src)).unwrap())]);
        let mut t = Timeline { fps: 30.0, width: 320, height: 180, ..Timeline::default() };
        t.tracks[1].items = vec![Item::Clip(clip("a1", src, 1.0, 3.0, 0.0)), Item::Clip(clip("a2", src, 6.0, 8.0, 2.0)), Item::Clip(clip("a3", src, 2.0, 3.0, 4.0))];
        validate(&t).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let sc = scratch.path();
        let one = render::sound(film, &t, &media, sc).unwrap();
        std::fs::write(sc.join("one.txt"), &one.filter).unwrap();
        let said = Command::new(&ff).args(render::sound_arguments(&sc.join("one.txt"), &[("aout", &sc.join("one.f32"))])).output().unwrap();
        assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        let sound = render::sound_batches(film, &t, &media, sc).unwrap();
        let scripts: Vec<PathBuf> = sound.batches.iter().enumerate().map(|(k, b)| {
            let p = sc.join(format!("sound-{k}.txt"));
            std::fs::write(&p, &b.filter).unwrap();
            p
        }).collect();
        render::mix_sound(&ff, &sound, &scripts, sc, &sc.join("mix.f32")).unwrap();
        let (want, got) = (floats(&sc.join("one.f32")), floats(&sc.join("mix.f32")));
        assert_eq!((want.len(), got.len()), (5 * 48000 * 2, 5 * 48000 * 2));
        let differ = want.iter().zip(&got).filter(|(a, b)| a != b).count();
        let rms = |from: f64, to: f64| {
            let s = &got[(from * 96000.0) as usize..(to * 96000.0) as usize];
            (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt()
        };
        let (a1, a2, a3) = (rms(0.1, 1.9), rms(2.0, 4.0), rms(4.1, 4.9));
        println!("PAST THE SOUND: {differ} samples differ from one amix; rms {a1:.3} before, {a2} in the clip past the sound, {a3:.3} after");
        assert_eq!(differ, 0);
        assert!(a1 > 0.05 && a3 > 0.05 && a2 == 0.0, "{a1} {a2} {a3}");
        // And the edit renders.
        render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
    }

    /// A clip from a source at another rate than the edit (25, 23.976 and 60 fps in a 29.97
    /// edit) shows, on each edit frame, the source frame on screen at its time: from +
    /// floor(k x speed x edit frame x source fps), at 1x, 2x and 1.5x, from MP4 (exact timestamps)
    /// and Matroska (millisecond ones). Each source frame's brightness is 4 x its number.
    #[test]
    #[ignore]
    fn real_render_clips_from_other_rates_show_the_frame_on_screen() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let mut wrong = Vec::new();
        for (rate, src_fps) in [("25", 25.0), ("24000/1001", 24000.0 / 1001.0), ("60", 60.0)] {
            let numbered = format!("color=c=black:s=64x36:r={rate}:d=20,format=gray,geq=lum='mod(N*4,256)'");
            for (ext, codec) in [("mkv", vec!["-c:v", "ffv1"]), ("mp4", vec!["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"])] {
                let name = format!("assets/n{}.{ext}", rate.replace('/', "_"));
                let mut args = vec!["-f", "lavfi", "-i", &numbered];
                args.extend(codec);
                make(&ff, &film.join(&name), &args);
                // (speed, from source frame, edit frames): each clip's source frames stay under 64,
                // so its brightness names each one.
                let clips: [(f64, i64, i64); 3] = [(1.0, 3, 12), (2.0, 40, 10), (1.5, 101, 12)];
                let mut t = Timeline { fps: 29.97, width: 64, height: 36, ..Timeline::default() };
                let mut at = 0;
                for (k, (speed, from, frames)) in clips.iter().enumerate() {
                    let src = |f: f64| f / src_fps;
                    let mut c = clip(&format!("c{k}"), &name, src(*from as f64), src(*from as f64) + *frames as f64 * 1001.0 / 30000.0 * speed, at as f64 * 1001.0 / 30000.0);
                    c.speed = *speed;
                    t.tracks[0].items.push(Item::Clip(c));
                    at += frames;
                }
                validate(&t).unwrap();
                let rel = render::render(&ff, film, &t, Quality::Final, Format::H264, |_| {}).unwrap();
                let colors = frame_colors(&ff, &film.join(&rel));
                assert_eq!(colors.len() as i64, at, "{name}");
                let mut k = 0usize;
                for (speed, from, frames) in clips {
                    let (mut bad, mut line) = (Vec::new(), String::new());
                    for n in 0..frames {
                        let want = (from + (n as f64 * speed * 1001.0 / 30000.0 * src_fps + 1e-6).floor() as i64) % 64;
                        let got = ((colors[k][1] as f64 / 4.0).round() as i64) % 64;
                        line.push_str(&format!("{got} "));
                        if got != want {
                            bad.push(format!("{n}: {got} for {want}"));
                        }
                        k += 1;
                    }
                    println!("{name} {speed}x from {from}: {} of {frames} off the frame on screen {bad:?}; shows {line}", bad.len());
                    wrong.extend(bad.into_iter().map(|b| format!("{name} {speed}x frame {b}")));
                }
                std::fs::remove_file(film.join(rel)).unwrap();
            }
        }
        assert!(wrong.is_empty(), "{} off: {wrong:?}", wrong.len());
    }

    /// Clips from sources at 23.976, 25, 29.97, 30 and 60 fps, at 0.5x, 1x, 1.5x, 2x and 3x in a
    /// 29.97 edit, 300 frames each (a piece is read from a lead only from half a second in, and
    /// a lead's rounding first showed at frame 91), from MP4 (exact timestamps) and Matroska
    /// (whole milliseconds): each edit frame shows the source frame on screen at its time, from +
    /// floor(k x speed x edit frame x source fps), the in point's frame first (or the next one,
    /// when it starts within 1 ms and one unit of the source's time base after: the render's
    /// 1 ms advance, plus the half unit each that the stored times and the in point are rounded
    /// to, so 2 ms in Matroska's milliseconds and about 1.08 ms in a 1/12800 MP4); and cut into
    /// windows at every frame (odd joins, then even ones), each piece
    /// starting on its own frame, every frame is the one window's. Each source frame's
    /// brightness is 4 x its number (mod 64).
    #[test]
    #[ignore]
    fn real_render_speeds_and_rates_show_the_frame_on_screen_across_joins() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let (len, speeds, froms) = (300i64, [0.5, 1.0, 1.5, 2.0, 3.0], [5i64, 40, 150, 300, 500]);
        let total = len * speeds.len() as i64;
        let odd: Vec<i64> = (1..total).step_by(2).collect();
        let even: Vec<i64> = (2..total).step_by(2).collect();
        let (mut wrong, mut moved) = (Vec::new(), Vec::new());
        for (rate, src_fps) in [("24000/1001", 24000.0 / 1001.0), ("25", 25.0), ("30000/1001", 30000.0 / 1001.0), ("30", 30.0), ("60", 60.0)] {
            let numbered = format!("color=c=black:s=64x36:r={rate}:d=60,format=gray,geq=lum='mod(N*4,256)'");
            for (ext, codec) in [("mkv", vec!["-c:v", "ffv1"]), ("mp4", vec!["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"])] {
                let name = format!("assets/r{}.{ext}", rate.replace('/', "_"));
                let mut args = vec!["-f", "lavfi", "-i", &numbered];
                args.extend(codec);
                make(&ff, &film.join(&name), &args);
                let allow = 0.001 + time_base_unit(&ff, &film.join(&name)) + 1e-9;
                let mut t = Timeline { fps: 29.97, width: 64, height: 36, ..Timeline::default() };
                for (k, (speed, from)) in speeds.iter().zip(froms).enumerate() {
                    let src = |f: f64| f / src_fps;
                    let at = (k as i64 * len) as f64 * 1001.0 / 30000.0;
                    let mut c = clip(&format!("c{k}"), &name, src(from as f64), src(from as f64) + len as f64 * 1001.0 / 30000.0 * speed, at);
                    c.speed = *speed;
                    t.tracks[0].items.push(Item::Clip(c));
                }
                validate(&t).unwrap();
                let cut_at = |cuts: &[i64]| {
                    let scratch = tempfile::tempdir().unwrap();
                    let rel = render::render_cut(scratch.path(), &ff, film, &t, Quality::Final, Format::ProresHq, Some(cuts), |_| {}).unwrap();
                    let out = film.join(rel);
                    let got = (frame_md5s(&ff, &out), frame_colors(&ff, &out));
                    std::fs::remove_file(out).unwrap();
                    got
                };
                let (want_md5, colors) = cut_at(&[]);
                assert_eq!(colors.len() as i64, total, "{name}");
                for (k, (speed, from)) in speeds.iter().zip(froms).enumerate() {
                    let (mut bad, mut line, mut soon) = (Vec::new(), String::new(), 0);
                    for n in 0..len {
                        let x = n as f64 * speed * 1001.0 / 30000.0 * src_fps;
                        let on = (x + 1e-6).floor();
                        let want = (from + on as i64) % 64;
                        let got = ((colors[k * len as usize + n as usize][1] as f64 / 4.0).round() as i64) % 64;
                        line.push_str(&format!("{got} "));
                        let next_soon = (on + 1.0 - x) / src_fps <= allow && got == (want + 1) % 64;
                        soon += usize::from(got != want && next_soon);
                        if got != want && !next_soon {
                            bad.push(format!("{n}: {got} for {want}"));
                        }
                    }
                    println!("{name} {speed}x from {from}: {} of {len} off {bad:?}, {soon} the next frame within {:.3} ms; shows {line}", bad.len(), allow * 1e3);
                    wrong.extend(bad.into_iter().map(|b| format!("{name} {speed}x frame {b}")));
                }
                for (which, cuts) in [("odd", &odd), ("even", &even)] {
                    let (got, _) = cut_at(cuts);
                    let differ: Vec<usize> = (0..want_md5.len().max(got.len())).filter(|f| want_md5.get(*f) != got.get(*f)).collect();
                    println!("{name} joins at every {which} frame: {} frames, {} differ from one window {differ:?}", got.len(), differ.len());
                    if !differ.is_empty() || got.len() != want_md5.len() {
                        moved.push(format!("{name} {which}: {differ:?} of {}", got.len()));
                    }
                }
            }
        }
        assert!(wrong.is_empty() && moved.is_empty(), "{} off the frame on screen: {wrong:?}; joins changed frames: {moved:?}", wrong.len());
    }

    /// An in point inside a source frame shows that frame first: the frame on screen at the in
    /// point started before it, and a seek to the in point dropped it, so the clip began a
    /// source frame late (transcript-edit: a 25 fps MP4 from 1.2345 s at 1.5x showed 31 first,
    /// not 30). 25 fps MP4 and Matroska, in points at 1.2345 s and 0.3 s (less than the second
    /// read before it), at 0.5x, 1x and 1.5x, 90 frames each: every edit frame shows the source
    /// frame on screen at its time, floor((in + k x speed x edit frame) x 25), or the next one
    /// when it starts within 1 ms and one unit of the file's time base after (as in
    /// `real_render_speeds_and_rates_show_the_frame_on_screen_across_joins`); and windows cut at
    /// every frame change none of them.
    #[test]
    #[ignore]
    fn real_render_an_in_point_inside_a_source_frame_shows_that_frame() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let numbered = "color=c=black:s=64x36:r=25:d=20,format=gray,geq=lum='mod(N*4,256)'";
        let len = 90i64;
        let clips = [(1.2345, 0.5), (1.2345, 1.0), (1.2345, 1.5), (0.3, 0.5), (0.3, 1.0), (0.3, 1.5)];
        let total = len * clips.len() as i64;
        let odd: Vec<i64> = (1..total).step_by(2).collect();
        let even: Vec<i64> = (2..total).step_by(2).collect();
        let (mut wrong, mut moved) = (Vec::new(), Vec::new());
        for (ext, codec) in [("mkv", vec!["-c:v", "ffv1"]), ("mp4", vec!["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"])] {
            let name = format!("assets/in25.{ext}");
            let mut args = vec!["-f", "lavfi", "-i", numbered];
            args.extend(codec);
            make(&ff, &film.join(&name), &args);
            let allow = 0.001 + time_base_unit(&ff, &film.join(&name)) + 1e-9;
            let mut t = Timeline { fps: 29.97, width: 64, height: 36, ..Timeline::default() };
            for (k, (from, speed)) in clips.iter().enumerate() {
                let at = (k as i64 * len) as f64 * 1001.0 / 30000.0;
                let mut c = clip(&format!("c{k}"), &name, *from, from + len as f64 * 1001.0 / 30000.0 * speed, at);
                c.speed = *speed;
                t.tracks[0].items.push(Item::Clip(c));
            }
            validate(&t).unwrap();
            let cut_at = |cuts: &[i64]| {
                let scratch = tempfile::tempdir().unwrap();
                let rel = render::render_cut(scratch.path(), &ff, film, &t, Quality::Final, Format::ProresHq, Some(cuts), |_| {}).unwrap();
                let out = film.join(rel);
                let got = (frame_md5s(&ff, &out), frame_colors(&ff, &out));
                std::fs::remove_file(out).unwrap();
                got
            };
            let (want_md5, colors) = cut_at(&[]);
            assert_eq!(colors.len() as i64, total, "{name}");
            for (k, (from, speed)) in clips.iter().enumerate() {
                let (mut bad, mut line) = (Vec::new(), String::new());
                for n in 0..len {
                    let x = (from + n as f64 * speed * 1001.0 / 30000.0) * 25.0;
                    let on = (x + 1e-6).floor();
                    let want = on as i64 % 64;
                    let got = ((colors[k * len as usize + n as usize][1] as f64 / 4.0).round() as i64) % 64;
                    line.push_str(&format!("{got} "));
                    let next_soon = (on + 1.0 - x) / 25.0 <= allow && got == (want + 1) % 64;
                    if got != want && !next_soon {
                        bad.push(format!("{n}: {got} for {want}"));
                    }
                }
                println!("{name} {speed}x from {from} s: {} of {len} off {bad:?} (next frame allowed within {:.3} ms); shows {line}", bad.len(), allow * 1e3);
                wrong.extend(bad.into_iter().map(|b| format!("{name} {speed}x from {from} frame {b}")));
            }
            for (which, cuts) in [("odd", &odd), ("even", &even)] {
                let (got, _) = cut_at(cuts);
                let differ: Vec<usize> = (0..want_md5.len().max(got.len())).filter(|f| want_md5.get(*f) != got.get(*f)).collect();
                println!("{name} joins at every {which} frame: {} frames, {} differ from one window {differ:?}", got.len(), differ.len());
                if !differ.is_empty() || got.len() != want_md5.len() {
                    moved.push(format!("{name} {which}: {differ:?} of {}", got.len()));
                }
            }
        }
        assert!(wrong.is_empty() && moved.is_empty(), "{} off the frame on screen: {wrong:?}; joins changed frames: {moved:?}", wrong.len());
    }

    /// A case worked out by hand: a 25 fps MP4 with a 1/90000 time base, at 1x from 509/90000 s,
    /// in a 29.97 edit. Source frame 167 starts 1.0111 ms after edit frame 200, a tick past the
    /// render's 1 ms advance, so frame 200 shows 166. A piece read from a lead of 6.173333 s
    /// seeked a tick further than the lead put back (the seek rounds to the nearest tick,
    /// setpts truncated) and showed 167 there; a join at 200, or at 199, changes no frame.
    #[test]
    #[ignore]
    fn real_render_a_join_in_a_90000_time_base_changes_no_frame() {
        let ff = ff();
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path();
        let name = "assets/n25-90k.mp4";
        let numbered = "color=c=black:s=64x36:r=25:d=12,format=gray,geq=lum='mod(N*4,256)'";
        make(&ff, &film.join(name), &["-f", "lavfi", "-i", numbered, "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p", "-video_track_timescale", "90000"]);
        let len = 240i64;
        let mut t = Timeline { fps: 29.97, width: 64, height: 36, ..Timeline::default() };
        let from = 509.0 / 90000.0;
        t.tracks[0].items.push(Item::Clip(clip("c", name, from, from + len as f64 * 1001.0 / 30000.0, 0.0)));
        validate(&t).unwrap();
        let cut_at = |cuts: &[i64]| {
            let scratch = tempfile::tempdir().unwrap();
            let rel = render::render_cut(scratch.path(), &ff, film, &t, Quality::Final, Format::ProresHq, Some(cuts), |_| {}).unwrap();
            let out = film.join(rel);
            let got = (frame_md5s(&ff, &out), frame_colors(&ff, &out));
            std::fs::remove_file(out).unwrap();
            got
        };
        let (whole, colors) = cut_at(&[]);
        assert_eq!(colors.len() as i64, len);
        let shown = |colors: &[[u8; 3]], n: usize| ((colors[n][1] as f64 / 4.0).round() as i64) % 64;
        assert_eq!(shown(&colors, 200), 166 % 64, "one window, frame 200");
        for join in [200i64, 199] {
            let (md5s, cut_colors) = cut_at(&[join]);
            let differ: Vec<usize> = (0..whole.len().max(md5s.len())).filter(|f| whole.get(*f) != md5s.get(*f)).collect();
            println!("join at {join}: {} frames, {} differ from one window {differ:?}; frame 200 shows {}", md5s.len(), differ.len(), shown(&cut_colors, 200));
            assert!(differ.is_empty() && md5s.len() == whole.len(), "join at {join} changed {differ:?}");
        }
    }
}
