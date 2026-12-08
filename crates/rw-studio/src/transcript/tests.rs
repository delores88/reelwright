use super::*;
use serde_json::json;

fn clip(id: &str, source: &str, inn: f64, out: f64, at: f64, link: Option<&str>) -> Value {
    json!({ "id": id, "kind": "clip", "source": source, "in": inn, "out": out, "at": at, "speed": 1.0,
        "volume_db": 0, "muted": false, "link": link, "transition_in": null, "effects": {} })
}

fn timeline(v1: Vec<Value>, a1: Vec<Value>) -> Value {
    json!({ "version": 1, "fps": 30, "width": 1920, "height": 1080, "sample_rate": 48000,
        "tracks": [
            { "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": v1 },
            { "id": "A1", "kind": "audio", "name": "A1", "muted": false, "locked": false, "items": a1 }
        ],
        "markers": [] })
}

/// The usual pair: picture on V1 and its sound on A1, linked, then one more pair after it.
fn pair(inn: f64, out: f64, at: f64) -> Value {
    let end = at + (out - inn);
    timeline(
        vec![clip("v", "assets/talk.mov", inn, out, at, Some("a")), clip("v9", "assets/next.mov", 0.0, 4.0, end, Some("a9"))],
        vec![clip("a", "assets/talk.mov", inn, out, at, Some("v")), clip("a9", "assets/next.mov", 0.0, 4.0, end, Some("v9"))],
    )
}

fn items(tl: &Value, track: usize) -> Vec<Value> {
    tl["tracks"][track]["items"].as_array().unwrap().clone()
}

/// `(id, in, out, at)` for each item on a track.
fn spans(tl: &Value, track: usize) -> Vec<(String, f64, f64, f64)> {
    items(tl, track)
        .iter()
        .map(|i| (i["id"].as_str().unwrap().to_owned(), num(i, "in").unwrap_or(-1.0), num(i, "out").unwrap_or(-1.0), num(i, "at").unwrap()))
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn adjacent_and_overlapping_ranges_merge_into_one_cut() {
    for remove in [
        vec![[2.0, 3.0], [3.0, 4.0]],
        // Less than 0.1 s between them is a blip, not worth keeping.
        vec![[2.0, 3.0], [3.05, 4.0]],
        vec![[2.0, 3.5], [3.0, 4.0]],
        // Out of order and reversed.
        vec![[4.0, 3.0], [2.0, 3.0]],
    ] {
        let mut tl = pair(0.0, 10.0, 0.0);
        let done = cut_timeline(&mut tl, "v", &remove, None).unwrap();
        assert_eq!(done, Cut { removed: 2.0, pieces: 2 }, "{remove:?}");
        let v = spans(&tl, 0);
        assert_eq!(v[0], ("v".into(), 0.0, 2.0, 0.0));
        assert_eq!(v[1], ("v-2".into(), 4.0, 10.0, 2.0));
        // The clip after moves up by what was removed.
        assert_eq!(v[2], ("v9".into(), 0.0, 4.0, 8.0));
    }
    // 0.1 s or more between two cuts stays.
    let mut tl = pair(0.0, 10.0, 0.0);
    let done = cut_timeline(&mut tl, "v", &[[2.0, 3.0], [3.1, 4.0]], None).unwrap();
    assert_eq!(done.pieces, 3);
    assert!(close(done.removed, 1.9));
}

#[test]
fn cut_points_snap_to_the_source_frames() {
    let mut tl = pair(0.0, 10.0, 0.0);
    // 2.01 and 3.99 are not on a frame at 30 fps; the nearest frames are 2.0 and 4.0.
    cut_timeline(&mut tl, "v", &[[2.01, 3.99]], None).unwrap();
    assert_eq!(spans(&tl, 0)[1], ("v-2".into(), 4.0, 10.0, 2.0));
    // At the source's own 25 fps, 2.01 is nearest 2.0 and 3.99 nearest 4.0 as well; 2.03 is nearest 2.04.
    let mut tl = pair(0.0, 10.0, 0.0);
    cut_timeline(&mut tl, "v", &[[2.03, 3.0]], Some(25.0)).unwrap();
    assert!(close(spans(&tl, 0)[0].2, 2.04));
}

#[test]
fn ranges_at_the_clip_edges_trim_the_ends() {
    // The clip uses source 1..9 at timeline 5..13.
    let mut tl = pair(1.0, 9.0, 5.0);
    // Starts before the clip: only the clip's part goes, and the clip keeps its place.
    let done = cut_timeline(&mut tl, "v", &[[0.0, 2.0]], None).unwrap();
    assert_eq!(done, Cut { removed: 1.0, pieces: 1 });
    assert_eq!(spans(&tl, 0)[0], ("v".into(), 2.0, 9.0, 5.0));
    assert_eq!(spans(&tl, 1)[0], ("a".into(), 2.0, 9.0, 5.0));
    // The new start is a join: a 10 ms fade on the sound only.
    assert_eq!(items(&tl, 1)[0]["effects"]["fade_in"], json!(JOIN_FADE));
    assert!(items(&tl, 1)[0]["effects"].get("fade_out").is_none());
    assert!(items(&tl, 0)[0]["effects"].get("fade_in").is_none());
    assert_eq!(spans(&tl, 0)[1].3, 12.0);

    // Runs past the end: the end goes, the next clip follows on.
    let mut tl = pair(1.0, 9.0, 5.0);
    cut_timeline(&mut tl, "a", &[[8.5, 20.0]], None).unwrap();
    assert_eq!(spans(&tl, 0)[0], ("v".into(), 1.0, 8.5, 5.0));
    assert_eq!(spans(&tl, 1)[0], ("a".into(), 1.0, 8.5, 5.0));
    assert_eq!(items(&tl, 1)[0]["effects"]["fade_out"], json!(JOIN_FADE));
    assert_eq!(spans(&tl, 1)[1].3, 12.5);

    // Entirely outside the clip: nothing to cut, nothing changed.
    let mut tl = pair(1.0, 9.0, 5.0);
    let before = tl.clone();
    let e = cut_timeline(&mut tl, "v", &[[10.0, 12.0], [0.0, 0.5]], None).unwrap_err();
    assert_eq!(e.title, "Nothing to cut there");
    assert_eq!(tl, before);
}

#[test]
fn linked_audio_stays_in_sync_and_everything_after_ripples() {
    let mut tl = pair(2.0, 12.0, 10.0);
    // A title on its own track over the second cut's far side, and a marker inside the second cut.
    tl["tracks"].as_array_mut().unwrap().push(json!({ "id": "V2", "kind": "video", "name": "V2", "muted": false, "locked": false,
        "items": [{ "id": "t1", "kind": "title", "text": "Hello", "sub": "", "style": "lower", "pos": "bc", "at": 15.0, "duration": 2.0, "anim": "fade" }] }));
    tl["markers"] = json!([{ "at": 16.5, "name": "Beat", "color": "blue" }, { "at": 1.0, "name": "Open", "color": "blue" }]);
    tl["tracks"][0]["items"][0]["effects"] = json!({ "exposure": 0.2, "fade_in": 0.5 });
    tl["tracks"][1]["items"][0]["effects"] = json!({ "gain_db": -3, "fade_out": 1.0 });

    // Source 4..5 and 8..9 are timeline 12..13 and 16..17.
    let done = cut_timeline(&mut tl, "a", &[[4.0, 5.0], [8.0, 9.0]], None).unwrap();
    assert_eq!(done, Cut { removed: 2.0, pieces: 3 });
    let (v, a) = (spans(&tl, 0), spans(&tl, 1));
    assert_eq!(v.len(), 4);
    assert_eq!(a.len(), 4);
    for k in 0..3 {
        // Same source times at the same timeline times.
        assert_eq!((v[k].1, v[k].2, v[k].3), (a[k].1, a[k].2, a[k].3), "piece {k}");
    }
    assert_eq!(v[0], ("v".into(), 2.0, 4.0, 10.0));
    assert_eq!(v[1], ("v-2".into(), 5.0, 8.0, 12.0));
    assert_eq!(v[2], ("v-3".into(), 9.0, 12.0, 15.0));
    assert_eq!(v[3], ("v9".into(), 0.0, 4.0, 18.0));
    assert_eq!(a[3], ("a9".into(), 0.0, 4.0, 18.0));
    // Each picture piece is linked to its own sound piece.
    let (vi, ai) = (items(&tl, 0), items(&tl, 1));
    for k in 0..3 {
        assert_eq!(vi[k]["link"], ai[k]["id"]);
        assert_eq!(ai[k]["link"], vi[k]["id"]);
        assert_eq!(vi[k]["effects"]["exposure"], json!(0.2));
        assert_eq!(ai[k]["effects"]["gain_db"], json!(-3));
    }
    assert_eq!(vi[3]["link"], json!("a9"));
    // Sound: the clip's own fade-out stays on the last piece, 10 ms fades at every join.
    assert!(ai[0]["effects"].get("fade_in").is_none());
    assert_eq!(ai[0]["effects"]["fade_out"], json!(JOIN_FADE));
    assert_eq!((ai[1]["effects"]["fade_in"].clone(), ai[1]["effects"]["fade_out"].clone()), (json!(JOIN_FADE), json!(JOIN_FADE)));
    assert_eq!((ai[2]["effects"]["fade_in"].clone(), ai[2]["effects"]["fade_out"].clone()), (json!(JOIN_FADE), json!(1.0)));
    // Picture: the clip's fade-in stays at its start and is gone from the joins.
    assert_eq!(vi[0]["effects"]["fade_in"], json!(0.5));
    assert_eq!(vi[1]["effects"]["fade_in"], json!(0.0));
    // The title and the markers move by what was removed before them.
    assert_eq!(items(&tl, 2)[0]["at"], json!(14.0));
    assert_eq!(tl["markers"][0]["at"], json!(15.0));
    assert_eq!(tl["markers"][1]["at"], json!(1.0));
    // No two items on a track overlap.
    for t in 0..3 {
        let mut s = items(&tl, t);
        s.sort_by(|x, y| num(x, "at").unwrap().total_cmp(&num(y, "at").unwrap()));
        for w in s.windows(2) {
            assert!(num(&w[1], "at").unwrap() >= item_end(&w[0]) - 1e-9);
        }
    }
}

#[test]
fn a_later_cut_reaches_every_piece_of_the_take_in_one_change() {
    let mut tl = pair(0.0, 10.0, 0.0);
    cut_timeline(&mut tl, "v", &[[2.0, 4.0]], None).unwrap();
    // v is source 0..2 at 0, v-2 source 4..10 at 2. Source 1..5 spans the earlier cut.
    let done = cut_timeline(&mut tl, "v", &[[1.0, 5.0], [8.0, 9.0]], None).unwrap();
    assert_eq!(done, Cut { removed: 3.0, pieces: 3 });
    for (t, ids) in [(0, ["v", "v-2", "v-3", "v9"]), (1, ["a", "a-2", "a-3", "a9"])] {
        let s = spans(&tl, t);
        assert_eq!(s.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ids);
        assert_eq!((s[0].1, s[0].2, s[0].3), (0.0, 1.0, 0.0));
        assert_eq!((s[1].1, s[1].2, s[1].3), (5.0, 8.0, 1.0));
        assert_eq!((s[2].1, s[2].2, s[2].3), (9.0, 10.0, 4.0));
        assert_eq!(s[3].3, 5.0);
    }
    let (v, a) = (items(&tl, 0), items(&tl, 1));
    for k in 0..3 {
        assert_eq!(v[k]["link"], a[k]["id"]);
    }
    // Asking through a later piece reaches the same take.
    let mut again = tl.clone();
    assert_eq!(cut_timeline(&mut again, "a-3", &[[0.5, 0.6]], None).unwrap().pieces, 4);
    assert_eq!(spans(&again, 0)[0].2, 0.5);
}

#[test]
fn a_take_placed_twice_on_purpose_is_cut_only_where_asked() {
    // The same three seconds twice, end to end (a deliberate repeat).
    let mut tl = timeline(
        vec![clip("v", "assets/talk.mov", 2.0, 5.0, 0.0, Some("a")), clip("v2", "assets/talk.mov", 2.0, 5.0, 3.0, Some("a2"))],
        vec![clip("a", "assets/talk.mov", 2.0, 5.0, 0.0, Some("v")), clip("a2", "assets/talk.mov", 2.0, 5.0, 3.0, Some("v2"))],
    );
    let done = cut_timeline(&mut tl, "v2", &[[3.0, 4.0]], None).unwrap();
    assert_eq!(done, Cut { removed: 1.0, pieces: 2 });
    let s = spans(&tl, 0);
    assert_eq!(s[0], ("v".into(), 2.0, 5.0, 0.0));
    assert_eq!(s[1], ("v2".into(), 2.0, 3.0, 3.0));
    assert_eq!(s[2], ("v2-2".into(), 4.0, 5.0, 4.0));
}

#[test]
fn speed_other_than_one_cuts_in_source_time() {
    let mut tl = pair(0.0, 10.0, 0.0);
    for t in 0..2 {
        tl["tracks"][t]["items"][0]["speed"] = json!(2.0);
        // The next pair starts where the fast clip ends (10 source seconds at 2x).
        tl["tracks"][t]["items"][1]["at"] = json!(5.0);
    }
    let done = cut_timeline(&mut tl, "v", &[[2.0, 4.0]], None).unwrap();
    // Two source seconds at 2x are one timeline second.
    assert_eq!(done, Cut { removed: 1.0, pieces: 2 });
    for t in 0..2 {
        let s = spans(&tl, t);
        assert_eq!((s[0].1, s[0].2, s[0].3), (0.0, 2.0, 0.0));
        assert_eq!((s[1].1, s[1].2, s[1].3), (4.0, 10.0, 1.0));
        assert_eq!(s[2].3, 4.0);
        assert_eq!(items(&tl, t)[1]["speed"], json!(2.0));
    }
}

#[test]
fn nothing_left_removes_the_clip_and_its_partner() {
    let mut tl = pair(1.0, 9.0, 5.0);
    let done = cut_timeline(&mut tl, "v", &[[0.0, 4.0], [4.0, 100.0]], None).unwrap();
    assert_eq!(done, Cut { removed: 8.0, pieces: 0 });
    assert_eq!(spans(&tl, 0), vec![("v9".to_owned(), 0.0, 4.0, 5.0)]);
    assert_eq!(spans(&tl, 1), vec![("a9".to_owned(), 0.0, 4.0, 5.0)]);
}

#[test]
fn a_split_edit_keeps_its_overhang_in_sync() {
    // The sound runs a second past the picture (an L-cut); the next sound starts after it.
    let mut tl = timeline(
        vec![clip("v", "assets/talk.mov", 0.0, 10.0, 0.0, Some("a")), clip("v9", "assets/next.mov", 0.0, 4.0, 10.0, None)],
        vec![clip("a", "assets/talk.mov", 0.0, 11.0, 0.0, Some("v")), clip("m", "assets/next.wav", 0.0, 4.0, 11.0, None)],
    );
    cut_timeline(&mut tl, "v", &[[9.5, 10.0]], None).unwrap();
    assert_eq!(spans(&tl, 0), vec![("v".to_owned(), 0.0, 9.5, 0.0), ("v9".to_owned(), 0.0, 4.0, 9.5)]);
    assert_eq!(spans(&tl, 1), vec![("a".to_owned(), 0.0, 9.5, 0.0), ("a-2".to_owned(), 10.0, 11.0, 9.5), ("m".to_owned(), 0.0, 4.0, 10.5)]);
    let a = items(&tl, 1);
    assert_eq!((a[0]["link"].clone(), a[1]["link"].clone()), (json!("v"), Value::Null));
}

#[test]
fn a_transition_into_the_next_clip_keeps_its_overlap() {
    let mut tl = pair(0.0, 10.0, 0.0);
    for t in 0..2 {
        tl["tracks"][t]["items"][1]["at"] = json!(9.5);
        tl["tracks"][t]["items"][1]["transition_in"] = json!({ "type": "dissolve", "duration": 0.5 });
    }
    // The cut ends inside the dissolve's overlap.
    cut_timeline(&mut tl, "v", &[[9.6, 9.8]], None).unwrap();
    for t in 0..2 {
        let s = spans(&tl, t);
        let end = s[1].3 + (s[1].2 - s[1].1);
        assert!(close(end, 9.8));
        assert!(close(s[2].3, end - 0.5), "{s:?}");
    }
}

#[test]
fn locked_tracks_are_refused_or_left_alone() {
    let mut tl = pair(0.0, 10.0, 0.0);
    tl["tracks"][1]["locked"] = json!(true);
    let e = cut_timeline(&mut tl, "v", &[[2.0, 3.0]], None).unwrap_err();
    assert_eq!(e.title, "This clip's track is locked");

    // A locked music track elsewhere stays exactly where it was.
    let mut tl = pair(0.0, 10.0, 0.0);
    tl["tracks"].as_array_mut().unwrap().push(json!({ "id": "A2", "kind": "audio", "name": "Music", "muted": false, "locked": true,
        "items": [clip("bed", "assets/music/bed.mp3", 0.0, 30.0, 12.0, None)] }));
    cut_timeline(&mut tl, "v", &[[2.0, 3.0]], None).unwrap();
    assert_eq!(items(&tl, 2)[0]["at"], json!(12.0));
}

#[test]
fn items_on_other_tracks_never_move_onto_each_other() {
    let mut tl = pair(0.0, 10.0, 0.0);
    // A music bed spans the cut; the sting after it would land on the bed's tail.
    tl["tracks"].as_array_mut().unwrap().push(json!({ "id": "A2", "kind": "audio", "name": "Music", "muted": false, "locked": false,
        "items": [clip("bed", "assets/music/bed.mp3", 0.0, 8.0, 0.0, None), clip("sting", "assets/music/sting.mp3", 0.0, 2.0, 8.0, None)] }));
    cut_timeline(&mut tl, "v", &[[2.0, 5.0]], None).unwrap();
    let m = spans(&tl, 2);
    assert_eq!(m[0].3, 0.0);
    // Moved as far as it can without overlapping the bed (which ends at 8).
    assert_eq!(m[1].3, 8.0);
}

#[test]
fn bad_requests_are_refused_without_changes() {
    let mut tl = pair(0.0, 10.0, 0.0);
    let before = tl.clone();
    assert_eq!(cut_timeline(&mut tl, "nope", &[[1.0, 2.0]], None).unwrap_err().title, "That clip is not on the timeline any more");
    assert_eq!(cut_timeline(&mut tl, "v", &[], None).unwrap_err().kind, "refused");
    assert_eq!(cut_timeline(&mut tl, "v", &[[f64::NAN, 2.0]], None).unwrap_err().kind, "refused");
    let mut v2 = tl.clone();
    v2["version"] = json!(2);
    assert_eq!(cut_timeline(&mut v2, "v", &[[1.0, 2.0]], None).unwrap_err().kind, "transcript");
    assert_eq!(tl, before);
}

fn row(words: &[(&str, u64, u64)]) -> Value {
    json!({ "file": "assets/talk.mov", "kind": "video", "fps": 25.0,
        "transcript": { "status": "ready", "language": "en-US",
            "words": words.iter().map(|(t, s, e)| json!({ "text": t, "start_ms": s, "end_ms": e })).collect::<Vec<_>>() } })
}

fn w(list: &[(&str, f64, f64)]) -> Vec<Word> {
    list.iter().map(|(t, s, e)| Word { w: (*t).into(), s: *s, e: *e }).collect()
}

#[test]
fn words_come_from_the_index_in_seconds() {
    let r = row(&[("Hello", 120, 480), ("  ", 500, 600), ("world.", 520, 900)]);
    assert_eq!(words_from_row(&r).unwrap(), w(&[("Hello", 0.12, 0.48), ("world.", 0.52, 0.9)]));
    let mut quiet = r.clone();
    quiet["transcript"] = json!({ "status": "no_speech", "language": "en-US", "words": [] });
    assert!(words_from_row(&quiet).unwrap().is_empty());
    let mut failed = r;
    failed["transcript"] = json!({ "status": "unavailable", "language": "en-US", "words": [] });
    assert_eq!(words_from_row(&failed).unwrap_err().title, "This clip has no transcript yet");
}

#[test]
fn filler_words_are_found_conservatively() {
    let words = w(&[
        ("So", 0.0, 0.2), ("um", 0.3, 0.5), ("I", 0.6, 0.7), ("think", 0.7, 0.9), ("uh,", 1.0, 1.2),
        ("you", 1.3, 1.4), ("know,", 1.4, 1.6), ("the", 1.7, 1.8), ("plan,", 1.8, 2.1), ("I", 2.2, 2.3), ("mean,", 2.3, 2.5),
        ("works.", 2.6, 3.0), ("Do", 3.1, 3.2), ("you", 3.2, 3.3), ("know", 3.3, 3.5), ("the", 3.5, 3.6), ("way?", 3.6, 3.9),
        ("Ah", 4.5, 4.7), ("error", 4.8, 5.1), ("I", 5.2, 5.3), ("mean", 5.3, 5.5), ("it", 5.5, 5.6),
    ]);
    let found: Vec<(String, f64, f64)> = suggest_fillers(&words).into_iter().map(|s| (s.text, s.s, s.e)).collect();
    assert_eq!(
        found,
        vec![
            ("um".to_owned(), 0.3, 0.5),
            ("uh,".to_owned(), 1.0, 1.2),
            ("you know,".to_owned(), 1.3, 1.6),
            ("I mean,".to_owned(), 2.2, 2.5),
            ("Ah".to_owned(), 4.5, 4.7),
        ]
    );
}

#[test]
fn long_pauses_keep_some_air_either_side() {
    let words = w(&[("One", 0.0, 0.5), ("two", 0.9, 1.2), ("three", 2.7, 3.0), ("four", 6.0, 6.4)]);
    let p = suggest_pauses(&words, 1.0);
    assert_eq!(p.len(), 2);
    assert_eq!((p[0].s, p[0].e), (1.35, 2.55));
    assert_eq!((p[1].s, p[1].e), (3.15, 5.85));
    assert_eq!(p[1].text, "3.0 s pause");
    // A threshold under the air kept either side still finds only pauses worth shortening.
    assert_eq!(suggest_pauses(&words, 0.1).len(), 3);
    assert!(suggest_pauses(&words, 5.0).is_empty());
}

/// A film folder with an asset index and an edit, for the file-level commands.
fn film_with(tl: &Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("edit")).unwrap();
    fs::write(dir.path().join("edit/timeline.json"), serde_json::to_vec_pretty(tl).unwrap()).unwrap();
    let index = json!({ "version": 1, "assets": [row(&[("Hello", 100, 400), ("um", 500, 700), ("there.", 800, 1200), ("Next", 3000, 3400)])] });
    fs::write(dir.path().join(INDEX), serde_json::to_vec(&index).unwrap()).unwrap();
    dir
}

#[test]
fn a_cut_is_saved_with_its_revision_and_the_previous_version() {
    let film = film_with(&pair(0.0, 10.0, 0.0));
    let path = timeline::file(film.path());
    let first = fs::read(&path).unwrap();
    let r1 = timeline::revision_of(&first);

    let saved = cut(film.path(), "v", &[[0.49, 0.69]], Some(&r1)).unwrap();
    let now = fs::read(&path).unwrap();
    assert_eq!(saved["revision"], json!(timeline::revision_of(&now)));
    assert_eq!(serde_json::from_slice::<Value>(&now).unwrap(), saved["timeline"]);
    assert_eq!(fs::read(film.path().join("edit/.versions/timeline-1.json")).unwrap(), first);
    // The source's own frame rate (25 fps in the index) placed the cut: 0.49..0.69 snaps to 0.48..0.68.
    assert_eq!(saved["timeline"]["tracks"][0]["items"][1]["in"], json!(0.68));
    assert_eq!(saved["pieces"], json!(2));

    // The window still holding the first revision is refused, and nothing changes.
    let e = cut(film.path(), "v", &[[2.0, 3.0]], Some(&r1)).unwrap_err();
    assert_eq!((e.kind, e.title.as_str()), ("stale", "The edit changed since you opened it"));
    assert_eq!(fs::read(&path).unwrap(), now);

    // The cut is the Studio's own save: the watcher does not take it for the chat's change.
    assert_eq!(timeline::changed_outside(film.path()), None);

    // The next cut keeps the one before it as version 2.
    cut(film.path(), "v-2", &[[2.0, 3.0]], saved["revision"].as_str()).unwrap();
    assert_eq!(fs::read(film.path().join("edit/.versions/timeline-2.json")).unwrap(), now);
    assert_eq!(timeline::changed_outside(film.path()), None);

    // So each Undo takes back one cut.
    timeline::undo(film.path()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), now);
    timeline::undo(film.path()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
}

#[test]
fn words_and_suggestions_read_the_film_index() {
    let film = film_with(&pair(0.0, 10.0, 0.0));
    let got = words(film.path(), "assets/talk.mov").unwrap();
    assert_eq!(got.len(), 4);
    assert_eq!(got[1], Word { w: "um".into(), s: 0.5, e: 0.7 });
    assert_eq!(suggest(film.path(), "assets/talk.mov", "filler", None).unwrap().len(), 1);
    let pauses = suggest(film.path(), "assets/talk.mov", "silence", Some(1.0)).unwrap();
    assert_eq!((pauses[0].s, pauses[0].e), (1.35, 2.85));
    assert_eq!(words(film.path(), "out/film.mp4").unwrap_err().title, "This clip has no words to edit");
    assert_eq!(words(film.path(), "../secret.mov").unwrap_err().kind, "refused");
    assert_eq!(words(film.path(), "C:/secret.mov").unwrap_err().kind, "refused");
    assert_eq!(suggest(film.path(), "assets/talk.mov", "music", None).unwrap_err().kind, "refused");
}

/// Renders a cut clip with FFmpeg the way the timeline does (each piece
/// trimmed from the source, the track's pieces one after another) and checks
/// the result is exactly the kept time, with every kept frame and sample
/// taken from the source time the timeline says.
///
/// Run with `RW_FFMPEG=<ffmpeg.exe> cargo test -p rw-studio -- --ignored transcript`.
#[test]
#[ignore = "needs FFmpeg: set RW_FFMPEG"]
fn a_rendered_cut_is_the_kept_time_with_picture_and_sound_in_sync() {
    use std::process::{Command, Stdio};
    let ffmpeg = std::env::var_os("RW_FFMPEG").expect("set RW_FFMPEG to ffmpeg.exe");
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("talk.mkv");
    // Ten seconds at 30 fps whose brightness is the frame number (mod 256), and
    // 48 kHz sound whose level is the time (t / 16): every frame and sample says where it came from.
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=black:s=64x36:r=30:d=10,format=gray,geq=lum='mod(N,256)'"])
        .args(["-f", "lavfi", "-i", "aevalsrc='t/16':s=48000:d=10", "-c:v", "ffv1", "-c:a", "pcm_s16le"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(made.success());

    let mut tl = pair(0.0, 10.0, 0.0);
    let done = cut_timeline(&mut tl, "v", &[[1.2, 2.5], [6.0, 7.3], [9.9, 12.0]], Some(30.0)).unwrap();
    let kept = 10.0 - done.removed;
    assert!(close(kept, 7.3));

    // Each track's own pieces, in timeline order, end to end.
    let track = |t: usize| -> Vec<Value> {
        let mut s: Vec<Value> = items(&tl, t).into_iter().filter(|i| i["source"] == "assets/talk.mov").collect();
        s.sort_by(|x, y| num(x, "at").unwrap().total_cmp(&num(y, "at").unwrap()));
        let mut end = 0.0;
        for p in &s {
            assert!(close(num(p, "at").unwrap(), end), "pieces leave no gap");
            end = item_end(p);
        }
        s
    };
    let (video, audio) = (track(0), track(1));
    let mut graph = Vec::new();
    for (k, p) in video.iter().enumerate() {
        graph.push(format!("[0:v]trim=start={}:end={},setpts=PTS-STARTPTS[v{k}]", p["in"], p["out"]));
    }
    for (k, p) in audio.iter().enumerate() {
        let mut f = format!("[0:a]atrim=start={}:end={},asetpts=PTS-STARTPTS", p["in"], p["out"]);
        let d = num(p, "out").unwrap() - num(p, "in").unwrap();
        if let Some(x) = num(&p["effects"], "fade_in") {
            f += &format!(",afade=t=in:st=0:d={x}");
        }
        if let Some(x) = num(&p["effects"], "fade_out") {
            f += &format!(",afade=t=out:st={}:d={x}", d - x);
        }
        graph.push(format!("{f}[a{k}]"));
    }
    let vin: String = (0..video.len()).map(|k| format!("[v{k}]")).collect();
    let ain: String = (0..audio.len()).map(|k| format!("[a{k}]")).collect();
    graph.push(format!("{vin}concat=n={}:v=1:a=0[v]", video.len()));
    graph.push(format!("{ain}concat=n={}:v=0:a=1[a]", audio.len()));
    let out = dir.path().join("cut.mkv");
    let rendered = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(&src)
        .args(["-filter_complex", &graph.join(";"), "-map", "[v]", "-map", "[a]", "-c:v", "ffv1", "-c:a", "pcm_s16le"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(rendered.success());

    let decode = |args: &[&str]| -> Vec<u8> {
        let o = Command::new(&ffmpeg).args(["-v", "error", "-i"]).arg(&out).args(args).arg("-").stdout(Stdio::piped()).output().unwrap();
        assert!(o.status.success());
        o.stdout
    };
    let frames = decode(&["-map", "0:v", "-f", "rawvideo", "-pix_fmt", "gray"]);
    let samples: Vec<i16> = decode(&["-map", "0:a", "-f", "s16le", "-ac", "1", "-ar", "48000"]).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let frame_count = frames.len() / (64 * 36);
    eprintln!("kept {kept:.3} s: {frame_count} frames ({:.3} s), {} samples ({:.4} s)", frame_count as f64 / 30.0, samples.len(), samples.len() as f64 / 48000.0);
    assert_eq!(frame_count, (kept * 30.0).round() as usize);
    assert!((samples.len() as f64 - kept * 48000.0).abs() <= 1.0, "{} samples", samples.len());

    // Source time at timeline time u, by the timeline's pieces.
    let source_at = |pieces: &[Value], u: f64| -> f64 {
        let p = pieces.iter().rev().find(|p| num(p, "at").unwrap() <= u + 1e-9).unwrap();
        num(p, "in").unwrap() + (u - num(p, "at").unwrap())
    };
    for j in 0..frame_count {
        let u = j as f64 / 30.0;
        let want = ((source_at(&video, u) * 30.0).round() as i64).rem_euclid(256) as i64;
        let got = frames[j * 64 * 36 + 18 * 64 + 32] as i64;
        assert!((got - want).abs() <= 1, "frame {j}: brightness {got}, source frame {want}");
    }
    // Every 10 ms away from the joins' fades, the sound is from the same source time as the picture.
    let joins: Vec<f64> = audio.iter().map(|p| num(p, "at").unwrap()).collect();
    let mut checked = 0;
    for i in (0..samples.len()).step_by(480) {
        let u = i as f64 / 48000.0;
        if joins.iter().any(|j| (u - j).abs() < 0.02) || u > kept - 0.02 {
            continue;
        }
        let t = samples[i] as f64 / 32768.0 * 16.0;
        let (sound, picture) = (source_at(&audio, u), source_at(&video, u));
        assert!((t - sound).abs() < 0.002 && (sound - picture).abs() < 1e-9, "at {u:.3}: sound from {t:.4}, timeline says {sound:.4}");
        checked += 1;
    }
    assert!(checked > 600);
}
