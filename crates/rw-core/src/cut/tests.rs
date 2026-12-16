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

/// The formula edit the owner rejected: the transcript's own times, unsnapped. The join check catches it.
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
    std::fs::write(dir.path().join("assets/Camera.cube"), "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n").unwrap();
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

/* ------------------------------------------------------------ r1: the review's hard cases */

/// A recording for the hard cases: voiced words (loud), breaths (noise well over the room, as
/// loud as soft speech) and room tone, each where the case puts it.
fn talk(words: &[(&str, f64, f64)], breaths: &[(f64, f64)]) -> Vec<f32> {
    let n = (8.0 * RATE as f64) as usize;
    let mut seed: u32 = 777;
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE as f64;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            let mut v = r * 0.002;
            if words.iter().any(|(_, s, e)| t >= *s && t < *e) {
                let w = std::f64::consts::TAU * 180.0 * t;
                v += (0.3 * (w.sin() + 0.5 * (2.0 * w).sin() + 0.25 * (3.0 * w).sin())) as f32;
            }
            if breaths.iter().any(|(s, e)| t >= *s && t < *e) {
                v += r * 0.02;
            }
            v
        })
        .collect()
}

/// "Alpha beta gamma." then `gap` seconds, "So then delta." (a 100 ms pause after the short
/// first word), then "Echo foxtrot.".
fn three(gap: f64) -> Vec<(&'static str, f64, f64)> {
    let b = 2.50 + gap;
    vec![
        ("Alpha", 1.00, 1.45),
        ("beta", 1.49, 1.95),
        ("gamma.", 2.05, 2.50),
        ("So", b, b + 0.15),
        ("then", b + 0.25, b + 0.60),
        ("delta.", b + 0.64, b + 1.20),
        ("Echo", b + 2.00, b + 2.50),
        ("foxtrot.", b + 2.54, b + 3.20),
    ]
}

/// A film with that recording, a transcript whose every time is `late` seconds late, and an
/// empty edit at `fps`.
fn film_of(words: &[(&str, f64, f64)], breaths: &[(f64, f64)], late: f64, fps: f64) -> (tempfile::TempDir, Film) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::create_dir_all(dir.path().join("edit")).unwrap();
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(dir.path().join("assets/talk.wav"), spec).unwrap();
    for s in talk(words, breaths) {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
    let list: Vec<Value> = words.iter().map(|(w, s, e)| json!({"word": w, "start": s + late, "end": e + late})).collect();
    std::fs::write(dir.path().join("words.json"), Value::Array(list).to_string()).unwrap();
    std::fs::write(dir.path().join("edit/timeline.json"), json!({"version": 1, "fps": fps, "width": 1920, "height": 1080, "sample_rate": 48000, "tracks": [], "markers": []}).to_string()).unwrap();
    let f = Film::open(dir.path(), None).unwrap();
    (dir, f)
}

fn cut_of(f: &mut Film, keep: &[&str], replace: bool) -> Result<Value> {
    let keep: Vec<String> = keep.iter().map(|s| s.to_string()).collect();
    cut(f, &CutPlan { source: "assets/talk.wav", keep: &keep, words: Some(Path::new("words.json")), video_track: "V1", audio_track: "A1", crossfade_frames: 3, replace, dry_run: false })
}

/// Each picture clip's (in, out) in the source.
fn kept(f: &Film) -> Vec<(f64, f64)> {
    let e = f.edit().unwrap().unwrap();
    e["tracks"].as_array().unwrap().iter().find(|t| t["id"] == "V1").unwrap()["items"].as_array().unwrap().iter().map(|c| (c["in"].as_f64().unwrap(), c["out"].as_f64().unwrap())).collect()
}

fn texts(v: &Value) -> String {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" | ")
}

/// The review's first blocker: a breath in the pause before "So" (2.80-3.05, the word at 3.10),
/// the transcript's times exact. The nearest pause is the one after "So"; the passage must
/// still start before "So", and the answer's text must be what the clip holds.
#[test]
fn a_breath_before_a_passage_does_not_cost_its_first_word() {
    let words = three(0.60);
    let (_d, mut f) = film_of(&words, &[(2.80, 3.05)], 0.0, 24.0);
    let r = cut_of(&mut f, &["s1", "s2", "s3"], true).unwrap();
    let clips = kept(&f);
    let (so, delta) = (words[3], words[5]);
    assert!(clips[1].0 <= so.1 && clips[1].0 > words[2].2, "\"So then delta.\" starts at {} s: \"So\" is at {}-{} s\n{r:#}", clips[1].0, so.1, so.2);
    assert!(clips[1].1 >= delta.2 && clips[1].1 < words[6].1, "\"So then delta.\" ends at {} s", clips[1].1);
    assert_eq!(r["clean"], true, "{r:#}");
    assert_eq!(joins(&mut f).unwrap()["clean"], true);
}

/// The same loss with no breath: a transcript 200 or 300 ms late puts the asked start in or
/// past the short first word, nearer the pause after it than the pause before it.
#[test]
fn a_late_transcript_does_not_cost_a_passage_its_first_word() {
    let words = three(0.60);
    for late in [0.0, 0.2, 0.3, -0.2, -0.3] {
        let (_d, mut f) = film_of(&words, &[], late, 24.0);
        let r = cut_of(&mut f, &["s2", "s3"], true).unwrap();
        let clips = kept(&f);
        assert!(clips[0].0 <= words[3].1 && clips[0].0 > words[2].2, "transcript {late} s late: \"So then delta.\" starts at {} s, \"So\" is at {} s\n{r:#}", clips[0].0, words[3].1);
        assert!(clips[0].1 >= words[5].2 && clips[0].1 < words[6].1, "transcript {late} s late: it ends at {} s", clips[0].1);
        assert!(clips[1].0 <= words[6].1 && clips[1].0 > words[5].2 && clips[1].1 >= words[7].2, "transcript {late} s late: \"Echo foxtrot.\" is {:?}", clips[1]);
        assert_eq!(r["clean"], true, "transcript {late} s late: {r:#}");
    }
}

/// A pause of 70-100 ms between sentences is shorter than the room a cut likes (120 ms) and
/// near a frame's length: the cut stays inside the pause, in neither word.
#[test]
fn a_short_pause_holds_the_cut_between_the_two_words() {
    for gap in [0.07, 0.10, 0.14] {
        for fps in [24.0, 30.0] {
            let words = three(gap);
            let (gamma_end, so_start) = (words[2].2, words[3].1);
            let (_d, mut f) = film_of(&words, &[], 0.0, fps);
            let r = cut_of(&mut f, &["s1", "s3"], true).unwrap();
            let out = kept(&f)[0].1;
            assert!(out >= gamma_end - 1e-6 && out <= so_start + 1e-6, "pause of {gap} s at {fps} fps: \"gamma.\" ends at {gamma_end}, the clip at {out}, \"So\" starts at {so_start}\n{r:#}");
            assert_eq!(r["clean"], true, "pause of {gap} s at {fps} fps: {r:#}");
            let (_d, mut f) = film_of(&words, &[], 0.0, fps);
            let r = cut_of(&mut f, &["s2"], true).unwrap();
            let start = kept(&f)[0].0;
            assert!(start >= gamma_end - 1e-6 && start <= so_start + 1e-6, "pause of {gap} s at {fps} fps: the clip starts at {start}\n{r:#}");
            assert_eq!(r["clean"], true, "pause of {gap} s at {fps} fps: {r:#}");
        }
    }
}

/// No pause at all between two sentences, only a 40 ms dip: the passage must not carry the next
/// sentence's first word, and the answer says the cut is tight instead of "all clean" alone.
#[test]
fn a_dip_between_sentences_is_cut_in_the_dip_and_said() {
    let words = three(0.04);
    let (_d, mut f) = film_of(&words, &[], 0.0, 24.0);
    let r = cut_of(&mut f, &["s1", "s3"], true).unwrap();
    let out = kept(&f)[0].1;
    assert!(out >= words[2].2 - 0.021 && out <= words[3].1 + 0.021, "the clip ends at {out}: \"gamma.\" ends at {}, \"So\" runs {}-{}\n{r:#}", words[2].2, words[3].1, words[3].2);
    assert!(texts(&r["warnings"]).contains("only a dip"), "{r:#}");
    assert!(r["summary"].as_str().unwrap().contains("warning"), "{r:#}");
}

/// A dip is taken for the cut only where the transcript points right at it. A transcript whose
/// words run on with no gap (Whisper inside a segment, Windows' recognizer) and whose boundary
/// is 50 ms late, inside a short first word that has a dip after it, must not send the cut to
/// that dip and lose the word.
#[test]
fn a_dip_after_a_short_first_word_is_not_taken_for_the_sentence_boundary() {
    // "So" 3.10-3.25, then a 40 ms dip (not a pause), "then delta." running on.
    let words = [("Alpha", 1.00, 1.45), ("beta", 1.49, 1.95), ("gamma.", 2.05, 2.50), ("So", 3.10, 3.25), ("then", 3.29, 3.70), ("delta.", 3.74, 4.30), ("Echo", 5.10, 5.60), ("foxtrot.", 5.64, 6.30)];
    let (dir, mut f) = film_of(&words, &[], 0.0, 24.0);
    // The transcript: each word runs to the next one's start, and "So" starts 50 ms late.
    let said = [("Alpha", 1.00, 1.49), ("beta", 1.49, 2.05), ("gamma.", 2.05, 3.15), ("So", 3.15, 3.29), ("then", 3.29, 3.74), ("delta.", 3.74, 5.10), ("Echo", 5.10, 5.64), ("foxtrot.", 5.64, 6.30)];
    let list: Vec<Value> = said.iter().map(|(w, s, e)| json!({"word": w, "start": s, "end": e})).collect();
    std::fs::write(dir.path().join("words.json"), Value::Array(list).to_string()).unwrap();
    let r = cut_of(&mut f, &["s2"], true).unwrap();
    let (a, b) = kept(&f)[0];
    assert!(a <= 3.10 && a > 2.50, "\"So then delta.\" starts at {a} s: \"So\" is at 3.10 s
{r:#}");
    assert!(b >= 4.30 && b < 5.10, "it ends at {b} s");
}

/// A transcript scrambled word by word (each 300 ms late or early in turn, so words overlap and
/// change places) still keeps each passage whole: the passage's last word is not cut off at a
/// dip because the next word's time falls before it.
#[test]
fn a_scrambled_transcript_still_keeps_each_passage_whole() {
    let words = three(0.60);
    let (dir, mut f) = film_of(&words, &[], 0.0, 24.0);
    let list: Vec<Value> = words.iter().enumerate().map(|(i, (w, s, e))| (w, s + if i % 2 == 0 { 0.3 } else { -0.3 }, e + if i % 2 == 0 { 0.3 } else { -0.3 })).map(|(w, s, e)| json!({"word": w, "start": s, "end": e})).collect();
    std::fs::write(dir.path().join("words.json"), Value::Array(list).to_string()).unwrap();
    let r = cut_of(&mut f, &["s1", "s2"], true).unwrap();
    let clips = kept(&f);
    assert!(clips[0].0 <= 1.00 && clips[0].1 >= 2.50 && clips[0].1 <= 3.10, "the first passage is {:?}
{r:#}", clips[0]);
    assert!(clips[1].0 <= 3.10 && clips[1].0 > 2.50 && clips[1].1 >= 4.30 && clips[1].1 < 5.10, "the second passage is {:?}: \"So\" starts at 3.10, \"delta.\" ends at 4.30
{r:#}", clips[1]);
}

/// A clip's own start and end are checked where no other clip meets them: one clip alone that
/// ends inside a word is not "No joins ... clean". Music (no picture linked) is not speech.
#[test]
fn a_clip_alone_that_ends_inside_a_word_is_caught() {
    let words = three(0.60);
    let (dir, mut f) = film_of(&words, &[], 0.0, 24.0);
    // 3.0-3.5 s: starts in the pause, ends inside "then" (3.35-3.70).
    let clip = |id: &str, link: Value, a: f64, b: f64, at: f64| json!({"id": id, "kind": "clip", "source": "assets/talk.wav", "in": a, "out": b, "at": at, "link": link, "effects": {}});
    let edit = |items: Vec<Value>| json!({"version": 1, "fps": 24, "tracks": [{"id": "A1", "kind": "audio", "items": items}]});
    std::fs::write(dir.path().join("edit/timeline.json"), edit(vec![clip("a1", json!("v1"), 3.0, 3.5, 0.0)]).to_string()).unwrap();
    let j = joins(&mut f).unwrap();
    assert_eq!(j["clean"], false, "{j:#}");
    assert_eq!(j["ends"][0]["clip"], "a1");
    assert_eq!(j["ends"][0]["end"], "end");
    assert!(texts(&j["ends"][0]["problems"]).contains("ends inside a word"), "{j:#}");
    assert!(!j["summary"].as_str().unwrap().contains("No joins"), "{j:#}");
    // The first clip's start, and a clip before a gap.
    std::fs::write(dir.path().join("edit/timeline.json"), edit(vec![clip("a1", json!("v1"), 1.2, 2.3, 0.0), clip("a2", json!("v2"), 5.0, 6.42, 5.0)]).to_string()).unwrap();
    let j = joins(&mut f).unwrap();
    let said: Vec<String> = j["ends"].as_array().unwrap().iter().map(|e| format!("{} {}", e["clip"].as_str().unwrap(), e["end"].as_str().unwrap())).collect();
    assert_eq!(said, ["a1 start", "a1 end"], "{j:#}");
    // The same sound with no picture linked (music, an effect) is not checked for words.
    std::fs::write(dir.path().join("edit/timeline.json"), edit(vec![clip("m1", Value::Null, 3.0, 3.5, 0.0)]).to_string()).unwrap();
    assert_eq!(joins(&mut f).unwrap()["clean"], true);
    // And the cutter's own one-word passage ends in the 100 ms pause after the word, not in the next.
    let (_d, mut f) = film_of(&words, &[], 0.0, 24.0);
    cut_of(&mut f, &["text:So"], true).unwrap();
    let (a, b) = kept(&f)[0];
    assert!(a <= words[3].1 && b >= words[3].2 && b <= words[4].1 + 1e-6, "\"So\" ({}-{}) was kept as {a}-{b}; \"then\" starts at {}", words[3].1, words[3].2, words[4].1);
    assert_eq!(joins(&mut f).unwrap()["clean"], true);
}

/// The recipe's rules the cutter can see: the speaker's own order, nothing twice, long takes.
#[test]
fn keeps_out_of_order_overlapping_or_short_are_said() {
    let words = three(0.60);
    let warned = |keep: &[&str]| {
        let (_d, mut f) = film_of(&words, &[], 0.0, 24.0);
        let r = cut_of(&mut f, keep, true).unwrap();
        (texts(&r["warnings"]), r["summary"].as_str().unwrap().to_owned())
    };
    let (w, summary) = warned(&["s3", "s1", "s2"]);
    assert!(w.contains("out of the speaker's own order"), "{w}");
    assert!(summary.contains("warning"), "{summary}");
    let (w, _) = warned(&["s1-2", "s2-3"]);
    assert!(w.contains("play twice"), "{w}");
    let (w, _) = warned(&["s2", "s2"]);
    assert!(w.contains("play twice"), "{w}");
    let (w, _) = warned(&["text:Alpha", "text:gamma", "text:then", "text:Echo"]);
    assert_eq!(w.matches("jump cut").count(), 4, "{w}");
    // The whole talk in order, one long take: nothing to say.
    let (w, summary) = warned(&["s1-3"]);
    assert_eq!(w, "", "{summary}");
    assert!(!summary.contains("warning"), "{summary}");
}

/// `--replace` leaves a locked track alone (the whole cut stops, nothing is written) and names
/// what it took off, with the values the user had set by hand.
#[test]
fn replace_refuses_a_locked_track_and_names_what_it_took_off() {
    let words = three(0.60);
    let (_d, mut f) = film_of(&words, &[], 0.0, 24.0);
    cut_of(&mut f, &["s1-3"], true).unwrap();
    let mut e = f.edit().unwrap().unwrap();
    e["tracks"][0]["items"][0]["effects"] = json!({"exposure": 0.3, "set_by_hand": ["exposure"]});
    e["tracks"][1]["locked"] = json!(true);
    f.write_edit(&e).unwrap();
    for replace in [true, false] {
        let err = cut_of(&mut f, &["s2"], replace).expect_err("a locked track was cut");
        assert!(format!("{err:#}").contains("locked"), "{err:#}");
        assert_eq!(f.edit().unwrap().unwrap(), e, "the edit changed though A1 is locked");
    }
    e["tracks"][1]["locked"] = json!(false);
    f.write_edit(&e).unwrap();
    let r = cut_of(&mut f, &["s2-3"], true).unwrap();
    assert_eq!(r["removed"], json!({"V1": ["cut1-v"], "A1": ["cut1-a"]}), "{r:#}");
    assert!(r["summary"].as_str().unwrap().starts_with("Took 2 items off V1/A1 first."), "{r:#}");
    assert!(texts(&r["warnings"]).contains("cut1-v (exposure)"), "{r:#}");
}

/// Words that start more than one passage don't say which is meant: the first match is not taken.
#[test]
fn words_that_start_two_passages_are_refused_with_their_places() {
    let said = [("So", 1.0), ("the", 1.3), ("first", 1.6), ("thing.", 1.9), ("So", 40.0), ("the", 40.3), ("second", 40.6), ("thing.", 40.9), ("Done.", 60.0)];
    let w: Vec<Word> = said.iter().map(|(w, s)| Word { w: w.to_string(), s: *s, e: s + 0.25 }).collect();
    let err = keep_range("text:So the", &w).expect_err("\"So the\" starts two passages");
    let err = format!("{err:#}");
    assert!(err.contains("2 times") && err.contains("1.0 s") && err.contains("40.0 s"), "{err}");
    let (a, b, text) = keep_range("text:So the second ... thing", &w).unwrap();
    assert!(near(a, 40.0, 1e-9) && near(b, 41.15, 1e-9) && text == "So the second thing.", "{a} {b} {text}");
    // The last words coming again later is said; the first place after the start is the end.
    let k = keep_in("text:So the first ... thing", &w, &sentences(&w)).unwrap();
    assert!(near(k.b, 2.15, 1e-9), "{}", k.b);
    assert!(k.notes.iter().any(|n| n.contains("2 times")), "{:?}", k.notes);
}
