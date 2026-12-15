//! The interview tools on a synthetic recording whose pauses are known to the millisecond.
use super::*;

const RATE: u32 = 16_000;

/// Words of "speech" (a buzzy 180 Hz tone with harmonics, loud) over room tone (quiet noise).
/// Three sentences; inside a sentence the words are 40 ms apart (a dip, not a pause).
const WORDS: [(&str, f64, f64); 7] = [
    ("So", 0.50, 0.80),
    ("it", 0.84, 1.20),
    ("began.", 1.24, 1.70),
    // pause 1.70 - 2.40
    ("Then", 2.40, 2.90),
    ("waited.", 2.94, 3.50),
    // pause 3.50 - 4.30
    ("Done", 4.30, 5.10),
    ("now.", 5.14, 5.80),
];

fn samples() -> Vec<f32> {
    let n = (6.5 * RATE as f64) as usize;
    let mut seed: u32 = 12345;
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE as f64;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.002; // about -60 dB
            let speaking = WORDS.iter().any(|(_, s, e)| t >= *s && t < *e);
            let voice = if speaking {
                let w = std::f64::consts::TAU * 180.0 * t;
                (0.3 * (w.sin() + 0.5 * (2.0 * w).sin() + 0.25 * (3.0 * w).sin())) as f32
            } else {
                0.0
            };
            noise + voice
        })
        .collect()
}

fn write_wav(path: &Path) {
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in samples() {
        w.write_sample((s * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// What a transcriber says: every time off by up to 250 ms, as Whisper's are.
fn whisper_words() -> Value {
    let off = [0.12, -0.10, 0.15, 0.25, -0.2, -0.24, 0.19];
    let words: Vec<Value> = WORDS.iter().zip(off).map(|((w, s, e), o)| json!({"word": format!(" {w}"), "start": s + o, "end": e + o})).collect();
    json!({"segments": [{"words": words}]})
}

fn film() -> (tempfile::TempDir, Film) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    write_wav(&dir.path().join("assets/talk.wav"));
    std::fs::write(dir.path().join("words.json"), whisper_words().to_string()).unwrap();
    let f = Film::open(dir.path(), None).unwrap();
    (dir, f)
}

fn env() -> Envelope {
    Envelope::from_samples(&samples(), RATE)
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn a_late_or_early_start_snaps_to_just_before_the_first_word() {
    let e = env();
    // "Then" starts at 2.40; the transcript says 2.62 (late, inside the word) or 2.15 (early, in the pause).
    for asked in [2.62, 2.15, 2.40] {
        let s = e.snap_in(asked);
        assert_eq!(s.how, "pause", "{asked}");
        assert!(near(s.at, 2.40 - LEAD, 0.011), "asked {asked}: snapped to {} not {}", s.at, 2.40 - LEAD);
        assert!(!e.speech_at(s.at, true), "asked {asked}: the cut lands in a word");
        assert!(near(s.room, 0.70 - LEAD, 0.02), "room before {asked}: {}", s.room);
    }
}

#[test]
fn a_late_or_early_end_snaps_to_just_after_the_last_word() {
    let e = env();
    // "waited." ends at 3.50; the transcript says 3.30 (early: the word would be cut) or 3.70.
    for asked in [3.30, 3.70] {
        let s = e.snap_out(asked);
        assert_eq!(s.how, "pause", "{asked}");
        assert!(near(s.at, 3.50 + TAIL, 0.011), "asked {asked}: snapped to {}", s.at);
        assert!(!e.speech_at(s.at, false), "asked {asked}: the cut ends in a word");
    }
}

#[test]
fn a_dip_between_words_is_not_a_pause() {
    let e = env();
    // "So it began." has 40 ms dips at 0.80 and 1.20: an end asked at 1.0 must not stop in "it",
    // nor at the 40 ms dip; the nearest real pause within reach is none, so it says so.
    let s = e.snap_out(1.0);
    assert!(s.how == "quietest" || near(s.at, 1.70 + TAIL, 0.011) || s.at <= 0.5, "stopped at {} ({})", s.at, s.how);
    assert_eq!(e.pauses(0.75, 1.25).iter().filter(|(a, b)| *a > 0.6 && *b < 1.3).count(), 0, "a 40 ms dip counted as a pause");
}

#[test]
fn the_join_check_finds_dead_air_and_half_words() {
    let e = env();
    // Clean: after "began." (1.70) + TAIL, into "Done" (4.30) - LEAD.
    let (dead, p) = check_join(&e, 1.70 + TAIL, &e, 4.30 - LEAD, 0.0);
    assert!(p.is_empty(), "{p:?}");
    assert!(near(dead, TAIL + LEAD, 0.02), "{dead}");
    // Ends inside "it" (0.84-1.20).
    let (_, p) = check_join(&e, 1.0, &e, 4.30 - LEAD, 0.0);
    assert!(p.iter().any(|x| x.contains("ends inside a word")), "{p:?}");
    // Starts inside "Done".
    let (_, p) = check_join(&e, 1.70 + TAIL, &e, 4.5, 0.0);
    assert!(p.iter().any(|x| x.contains("starts inside a word")), "{p:?}");
    // 0.6 s of pause left after "began." plus the lead: dead air.
    let (dead, p) = check_join(&e, 2.30, &e, 4.30 - LEAD, 0.0);
    assert!(dead > DEAD_AIR && p.iter().any(|x| x.contains("dead air")), "{dead} {p:?}");
    // A crossfade's overlap counts against the dead air.
    let (dead2, _) = check_join(&e, 1.70 + TAIL, &e, 4.30 - LEAD - 0.1, 0.1);
    assert!(near(dead2, dead.min(TAIL + LEAD), 0.25) && dead2 <= DEAD_AIR, "{dead2}");
}

#[test]
fn sentences_come_from_punctuation_and_text_finds_a_passage() {
    let w = words_from_json(&whisper_words());
    assert_eq!(w.len(), 7);
    let s = sentences(&w);
    assert_eq!(s.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["So it began.", "Then waited.", "Done now."]);
    let (a, b, text) = keep_range("text:Then ... now", &w).unwrap();
    assert_eq!(text, "Then waited. Done now.");
    assert!(near(a, 2.65, 1e-9) && near(b, 5.99, 1e-9));
    let (a, b, _) = keep_range("s2-3", &w).unwrap();
    assert!(near(a, 2.65, 1e-9) && near(b, 5.99, 1e-9));
    assert!(keep_range("text:never said", &w).is_err());
    assert!(keep_range("s4", &w).is_err());
    let (a, b, _) = keep_range("2.5-3.6", &w).unwrap();
    assert!(near(a, 2.5, 1e-9) && near(b, 3.6, 1e-9));
}

/// The whole tool: Whisper's times (off by up to 250 ms) in, clips snapped to the pauses out,
/// on the frame grid, the sound crossfaded 3 frames in the room tone, and every join clean.
#[test]
fn a_cut_by_sentences_writes_snapped_clips_with_crossfades_and_clean_joins() {
    let (dir, mut f) = film();
    let keep = vec!["s1".to_owned(), "s3".to_owned()];
    let plan = CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 3, replace: false, dry_run: false };
    let r = cut(&mut f, &plan).unwrap();
    assert!(r["summary"].as_str().unwrap().contains("all clean"), "{r:#}");
    let edit: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("edit/timeline.json")).unwrap()).unwrap();
    let items = |id: &str| edit["tracks"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap()["items"].as_array().unwrap().clone();
    let (v, a) = (items("V1"), items("A1"));
    assert_eq!((v.len(), a.len()), (2, 2));
    let rate = Rate::of(30.0);
    for c in v.iter().chain(&a) {
        for k in ["in", "out", "at"] {
            let x = c[k].as_f64().unwrap();
            assert!(near(rate.seconds(rate.frames(x)), x, 1e-6), "{} {k} {x} is not on a frame", c["id"]);
        }
    }
    // Sentence 1 starts at its first word (0.50) less the lead, on the frame at or before it.
    assert!(near(v[0]["in"].as_f64().unwrap(), 0.40, 0.034) && v[0]["in"].as_f64().unwrap() <= 0.42, "{}", v[0]["in"]);
    // ... and ends after "began." (1.70), with no word cut.
    let out0 = v[0]["out"].as_f64().unwrap();
    assert!(out0 >= 1.70 && out0 <= 1.70 + TAIL + 0.034, "{out0}");
    // Sentence 3 starts just before "Done" (4.30), not where Whisper said (4.06).
    let in1 = v[1]["in"].as_f64().unwrap();
    assert!(in1 < 4.30 && in1 >= 4.30 - LEAD - 0.034, "{in1}");
    // Picture butts; the sound comes in 3 frames early with a dissolve, in sync with its picture.
    assert!(near(v[1]["at"].as_f64().unwrap(), item_end(&v[0]), 1e-6));
    assert_eq!(a[1]["transition_in"]["duration"].as_f64().map(|d| rate.frames(d)), Some(3));
    assert!(near(v[1]["at"].as_f64().unwrap() - a[1]["at"].as_f64().unwrap(), v[1]["in"].as_f64().unwrap() - a[1]["in"].as_f64().unwrap(), 1e-6));
    assert_eq!(v[0]["link"], a[0]["id"]);
    // The join check over the written edit agrees: one join, clean, under the dead-air limit.
    let j = joins(&mut f).unwrap();
    assert_eq!(j["clean"], true, "{j:#}");
    assert_eq!(j["joins"].as_array().unwrap().len(), 1);
    assert!(j["joins"][0]["dead_air"].as_f64().unwrap() <= DEAD_AIR);
}

/// The formula edit Ben rejected: the transcript's own times, unsnapped. The join check catches it.
#[test]
fn the_join_check_catches_a_cut_on_the_transcripts_times() {
    let (dir, mut f) = film();
    let w = words_from_json(&whisper_words());
    let (a1, b1, _) = keep_range("s2", &w).unwrap();
    let (a3, b3, _) = keep_range("s3", &w).unwrap();
    let clip = |id: &str, link: &str, a: f64, b: f64, at: f64| json!({"id": id, "kind": "clip", "source": "assets/talk.wav", "in": a, "out": b, "at": at, "link": link, "effects": {}});
    let edit = json!({"version": 1, "fps": 30, "tracks": [
        {"id": "V1", "kind": "video", "items": [clip("v1", "a1", a1, b1, 0.0), clip("v2", "a2", a3, b3, b1 - a1)]},
        {"id": "A1", "kind": "audio", "items": [clip("a1", "v1", a1, b1, 0.0), clip("a2", "v2", a3, b3, b1 - a1)]}]});
    std::fs::create_dir_all(dir.path().join("edit")).unwrap();
    std::fs::write(dir.path().join("edit/timeline.json"), edit.to_string()).unwrap();
    let j = joins(&mut f).unwrap();
    assert_eq!(j["clean"], false, "{j:#}");
    let p = j["joins"][0]["problems"].as_array().unwrap();
    assert!(p.iter().any(|x| x.as_str().unwrap().contains("inside a word")), "{p:?}");
}

#[test]
fn look_sets_a_lut_on_chosen_clips_and_leaves_hand_set_values() {
    let (dir, mut f) = film();
    let keep = vec!["s1".to_owned(), "s2".to_owned(), "s3".to_owned()];
    cut(&mut f, &CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 2, replace: false, dry_run: false }).unwrap();
    std::fs::write(dir.path().join("assets/Film.cube"), "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
    // The user set cut2-v's LUT by hand.
    let mut e = f.edit().unwrap().unwrap();
    e["tracks"][0]["items"][1]["effects"] = json!({"color": {"lut": null}, "set_by_hand": ["color.lut"]});
    f.write_edit(&e).unwrap();
    let r = look(&f, "all", &[("color.lut".into(), json!("assets/Film.cube")), ("log".into(), json!("slog3_cine"))], false).unwrap();
    assert_eq!(r["clips"].as_array().unwrap().len(), 3);
    assert_eq!(r["left_as_set_by_hand"], json!(["cut2-v color.lut"]));
    let e = f.edit().unwrap().unwrap();
    let fx = |i: usize| e["tracks"][0]["items"][i]["effects"].clone();
    assert_eq!(fx(0)["color"]["lut"], "assets/Film.cube");
    assert_eq!(fx(1)["color"]["lut"], Value::Null);
    assert_eq!(fx(1)["log"], "slog3_cine");
    // The sound clips are not touched; a LUT that isn't in the film is refused.
    assert_eq!(e["tracks"][1]["items"][0]["effects"], json!({}));
    assert!(look(&f, "cut1-v", &[("color.lut".into(), json!("assets/none.cube"))], false).is_err());
    let one = look(&f, "cut3-v", &[("exposure".into(), json!(0.2))], false).unwrap();
    assert_eq!(one["clips"], json!(["cut3-v"]));
}

/// 0.9.2: each clip's own LUT. Asked with nothing to set, look reads every clip's look; a clip
/// whose value is the user's is not counted as changed; a LUT the render would refuse is refused
/// when it is set; null takes a LUT off.
#[test]
fn look_reads_each_clips_look_and_counts_only_the_clips_it_changed() {
    let (dir, mut f) = film();
    let keep = vec!["s1".to_owned(), "s2".to_owned(), "s3".to_owned()];
    cut(&mut f, &CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 2, replace: false, dry_run: false }).unwrap();
    let cube = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    std::fs::write(dir.path().join("assets/Camera.cube"), cube).unwrap();
    std::fs::write(dir.path().join("assets/Graphics.cube"), cube).unwrap();
    std::fs::write(dir.path().join("assets/Flat.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
    // The user set cut2-v's LUT (none) by hand.
    let mut e = f.edit().unwrap().unwrap();
    e["tracks"][0]["items"][1]["effects"] = json!({"color": {"lut": null}, "set_by_hand": ["color.lut"]});
    f.write_edit(&e).unwrap();

    // One LUT on every clip: two are changed, the user's is left and said.
    let r = look(&f, "all", &[("color.lut".into(), json!("assets/Camera.cube"))], false).unwrap();
    assert_eq!(r["clips"], json!(["cut1-v", "cut3-v"]), "{r}");
    assert_eq!(r["left_as_set_by_hand"], json!(["cut2-v color.lut"]));
    let said = r["summary"].as_str().unwrap();
    assert!(said.contains("on 2 clips") && said.contains("Left as the user set by hand: cut2-v color.lut"), "{said}");
    // Asked for the user's clip alone: nothing is set, the file is not written, and it is said.
    let before = std::fs::read(f.edit_path()).unwrap();
    let only = look(&f, "cut2-v", &[("color.lut".into(), json!("assets/Camera.cube"))], false).unwrap();
    assert_eq!((only["ok"].clone(), only["clips"].clone()), (json!(true), json!([])), "{only}");
    assert!(only["summary"].as_str().unwrap().starts_with("Nothing set"), "{only}");
    // Another LUT on one clip is that clip's alone.
    look(&f, "cut3-v", &[("color.lut".into(), json!("assets/Graphics.cube")), ("exposure".into(), json!(0.2))], false).unwrap();
    // A .cube the render would refuse (no 3D table) is refused now, and changes nothing.
    let changed = std::fs::read(f.edit_path()).unwrap();
    assert_ne!(before, changed);
    let flat = look(&f, "cut1-v", &[("color.lut".into(), json!("assets/Flat.cube"))], false).unwrap_err().to_string();
    assert!(flat.contains("not a 3D .cube LUT"), "{flat}");

    // Reading: every clip's own LUT and values, which are the user's, and nothing written.
    let read = look(&f, "all", &[], false).unwrap();
    assert_eq!(std::fs::read(f.edit_path()).unwrap(), changed, "reading wrote the edit");
    let looks = read["looks"].as_array().unwrap();
    assert_eq!(looks.iter().map(|l| (l["id"].as_str().unwrap(), l["lut"].clone())).collect::<Vec<_>>(), [("cut1-v", json!("assets/Camera.cube")), ("cut2-v", Value::Null), ("cut3-v", json!("assets/Graphics.cube"))]);
    assert_eq!((looks[1]["set_by_hand"].clone(), looks[0]["set_by_hand"].clone()), (json!(["color.lut"]), json!([])));
    assert_eq!(looks[2]["effects"]["exposure"], 0.2);
    assert_eq!(looks[0]["source"], "assets/talk.wav");
    assert_eq!(read["summary"], "3 clips: 2 with a LUT, 1 without.");
    let one = look(&f, "cut3-v", &[], false).unwrap();
    assert_eq!((one["looks"].as_array().unwrap().len(), one["summary"].clone()), (1, json!("1 clip: 1 with a LUT, 0 without.")));
    assert!(look(&f, "nobody", &[], false).is_err());

    // null takes a clip's LUT off; the others keep theirs.
    look(&f, "cut3-v", &[("color.lut".into(), Value::Null)], false).unwrap();
    let after = look(&f, "all", &[], false).unwrap();
    assert_eq!(after["looks"].as_array().unwrap().iter().map(|l| l["lut"].clone()).collect::<Vec<_>>(), [json!("assets/Camera.cube"), Value::Null, Value::Null]);
}

/// A value the user set by hand stays when the chat sets the group it is in (`color={"lut": ...}`
/// over the user's `color.lut`), clears that group, or sets a value inside a group that is the
/// user's. The answer names the user's value, the clip is not counted, and the other clips are set.
#[test]
fn look_leaves_a_hand_set_value_asked_for_through_its_group() {
    let (dir, mut f) = film();
    let keep = vec!["s1".to_owned(), "s2".to_owned(), "s3".to_owned()];
    cut(&mut f, &CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 2, replace: false, dry_run: false }).unwrap();
    std::fs::write(dir.path().join("assets/Camera.cube"), "LUT_3D_SIZE 2
0 0 0
1 0 0
0 1 0
1 1 0
0 0 1
1 0 1
0 1 1
1 1 1
").unwrap();
    // The user set cut2-v's LUT (none) and exposure by hand; its temperature is the chat's.
    let users = json!({"color": {"lut": null, "temperature": 0.1}, "exposure": 0.1, "set_by_hand": ["color.lut", "exposure"]});
    let mut e = f.edit().unwrap().unwrap();
    e["tracks"][0]["items"][1]["effects"] = users.clone();
    f.write_edit(&e).unwrap();
    let fx = |f: &Film, i: usize| f.edit().unwrap().unwrap()["tracks"][0]["items"][i]["effects"].clone();

    // The whole color group on every clip: the user's clip is left as it is and named.
    let r = look(&f, "all", &[("color".into(), json!({"lut": "assets/Camera.cube"}))], false).unwrap();
    assert_eq!(r["clips"], json!(["cut1-v", "cut3-v"]), "{r}");
    assert_eq!(r["left_as_set_by_hand"], json!(["cut2-v color (the user set color.lut)"]), "{r}");
    assert!(r["summary"].as_str().unwrap().contains("on 2 clips"), "{r}");
    assert_eq!(fx(&f, 1), users, "the user's clip changed");
    assert_eq!((fx(&f, 0)["color"]["lut"].clone(), fx(&f, 2)["color"]["lut"].clone()), (json!("assets/Camera.cube"), json!("assets/Camera.cube")));
    // Clearing the group on the user's clip alone: nothing is set, and it is said.
    let cleared = look(&f, "cut2-v", &[("color".into(), Value::Null)], false).unwrap();
    assert_eq!(cleared["clips"], json!([]), "{cleared}");
    assert!(cleared["summary"].as_str().unwrap().starts_with("Nothing set"), "{cleared}");
    assert_eq!(fx(&f, 1), users);
    // A value beside the user's in the same group is the chat's to set; so is a name that only
    // starts like the user's.
    let beside = look(&f, "cut2-v", &[("color.temperature".into(), json!(0.3)), ("exposure_note".into(), json!(1))], false).unwrap();
    assert_eq!((beside["clips"].clone(), beside["left_as_set_by_hand"].clone()), (json!(["cut2-v"]), json!([])), "{beside}");
    assert_eq!((fx(&f, 1)["color"]["temperature"].clone(), fx(&f, 1)["color"]["lut"].clone()), (json!(0.3), Value::Null));
    // A group that is the user's: a value inside it is left.
    let mut e = f.edit().unwrap().unwrap();
    e["tracks"][0]["items"][2]["effects"]["set_by_hand"] = json!(["color"]);
    f.write_edit(&e).unwrap();
    let inside = look(&f, "cut3-v", &[("color.lut".into(), Value::Null)], false).unwrap();
    assert_eq!((inside["clips"].clone(), inside["left_as_set_by_hand"].clone()), (json!([]), json!(["cut3-v color.lut (the user set color)"])), "{inside}");
    assert_eq!(fx(&f, 2)["color"]["lut"], "assets/Camera.cube");
    // A LUT named through the group is checked as `color.lut` is: one that isn't in the film is refused.
    assert!(look(&f, "cut1-v", &[("color".into(), json!({"lut": "assets/none.cube"}))], false).is_err());
}

#[test]
fn a_short_puts_every_clip_in_one_portrait_crop_window() {
    let (dir, mut f) = film();
    std::fs::write(dir.path().join("asset-index.json"), json!({"assets": [{"file": "assets/talk.mp4", "width": 3840, "height": 2160, "fps": 29.97}]}).to_string()).unwrap();
    let clip = |id: &str, a: f64, b: f64, at: f64| json!({"id": id, "kind": "clip", "source": "assets/talk.mp4", "in": a, "out": b, "at": at, "effects": {"log": "slog3_cine"}});
    let edit = json!({"version": 1, "fps": 29.97, "width": 3840, "height": 2160, "tracks": [
        {"id": "V1", "kind": "video", "items": [clip("v1", 10.0, 20.0, 0.0), clip("v2", 40.0, 50.0, 10.0), clip("v3", 70.0, 80.0, 20.0)]},
        {"id": "T1", "kind": "video", "items": [{"id": "t1", "kind": "title", "text": "Hello", "at": 1.0, "duration": 30.0}]}]});
    f.write_edit(&edit).unwrap();
    let r = short(&mut f, &ShortPlan { name: "one", from: 5.0, to: 25.0, aspect: "4:5", width: 1080, center: 0.62, render: false }).unwrap();
    assert_eq!(r["size"], json!([1080, 1350]));
    let s: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("edit/shorts/one.json")).unwrap()).unwrap();
    let v = s["tracks"][0]["items"].as_array().unwrap();
    assert_eq!(v.len(), 3);
    // 2160 x 4/5 = 1728 of 3840 wide: 0.45 of the width, centred at 0.62.
    for c in v {
        assert_eq!(c["crop"], json!({"x": 0.395, "y": 0.0, "w": 0.45, "h": 1.0}), "{}", c["id"]);
    }
    // Trimmed to the range and moved to the short's start.
    assert_eq!((v[0]["in"].as_f64(), v[0]["at"].as_f64()), (Some(15.0), Some(0.0)));
    assert_eq!((v[2]["out"].as_f64(), v[2]["at"].as_f64()), (Some(75.0), Some(15.0)));
    assert_eq!(s["tracks"][1]["items"][0]["duration"].as_f64(), Some(20.0));
    // The edit itself is unchanged.
    assert_eq!(f.edit().unwrap().unwrap(), edit);
}

/// Windows' recognizer writes no punctuation and stretches a word over the pause after it, so
/// the words' own times show no pause: the sound says where each sentence ends.
#[test]
fn without_punctuation_the_sound_says_where_sentences_end() {
    let e = env();
    // Each word runs on to the next one's start, as the recognizer has them.
    let words: Vec<Word> = WORDS.iter().enumerate().map(|(i, (w, s, _))| Word { w: w.trim_end_matches('.').to_lowercase(), s: *s, e: WORDS.get(i + 1).map_or(6.0, |n| n.1) }).collect();
    assert_eq!(sentences(&words).len(), 1, "the words' times alone show no pause");
    let heard = sentences_heard(&words, Some(&e));
    assert_eq!(heard.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["so it began", "then waited", "done now"]);
    let (a, _, _) = keep_range_in("s3", &words, &heard).unwrap();
    assert!(near(a, 4.30, 1e-9));
    // With punctuation the transcript's own sentences stand.
    let punctuated = words_from_json(&whisper_words());
    assert_eq!(sentences_heard(&punctuated, Some(&e)).len(), 3);
}
