use super::*;
use crate::{Destination, Label, WordTiming};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn make_clip(store: &Store, annotation: Annotation) -> Result<Clip> {
    let mut sink = Sink::new(store, RATE, 1, annotation, "mock packets".into())?;
    let samples = (0..RATE)
        .map(|i| ((i % 43) as f32 - 21.0) / 50.0)
        .collect::<Vec<_>>();
    sink.push(&samples)?;
    sink.finish()
}

#[test]
fn stalled_partial_is_reported_with_actual_wav_duration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), false)?;
    let mut sink = Sink::new(
        &store,
        RATE,
        1,
        Annotation::default(),
        "mock packets".into(),
    )?;
    sink.push(&vec![0.2; 4800])?;
    let (_input, packets) = mpsc::sync_channel(1);
    let (_ctl, controls) = mpsc::channel();
    let outcome = drive(
        test_input(packets),
        Instant::now() - Duration::from_secs(61),
        sink,
        controls,
        |_| Ok(()),
    );
    assert!(
        outcome.is_err(),
        "a 100 ms partial at the 60 s deadline was reported as an ordinary take"
    );
    let stalled = outcome.unwrap_err().downcast::<CaptureStalled>()?;
    let event = serde_json::to_value(&stalled)?;
    assert_eq!(event["event"], "capture_stalled");
    assert_eq!(event["recorded_ms"], 100);
    assert_eq!(event["limit_seconds"], 60);
    assert_eq!(event["clip"]["frames"], 4800);
    let clips = store.list()?;
    assert_eq!(clips.len(), 1);
    let clip = &clips[0];
    assert_eq!(clip.frames, 4800);
    assert_eq!(store.get(&clip.id)?.stalled_at_limit_seconds, Some(60));
    println!(
        "PASS capture_stalled at the 60 s deadline; persisted 4800 PCM frames, reported 100 ms, WAV reopened"
    );
    let local = store.route(&clip.id, Destination::Local)?;
    assert_eq!(local["duration_ms"], 100);
    assert_eq!(
        hound::WavReader::open(local["path"].as_str().unwrap())?.duration(),
        4800
    );
    Ok(())
}

#[test]
fn empty_stall_and_voluntary_stop_have_distinct_results() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), false)?;
    for (frames, stop) in [(0, false), (4800, true), (60 * RATE - 4800, false)] {
        let sink = Sink::new(
            &store,
            RATE,
            1,
            Annotation::default(),
            "mock packets".into(),
        )?;
        let (tx, rx) = mpsc::sync_channel(1);
        let (ct, ctl) = mpsc::channel();
        if frames > 0 {
            tx.send(Ok(vec![0.2; frames as usize]))?;
        }
        if stop {
            ct.send(Control::Stop)?;
        }
        let outcome = drive(
            test_input(rx),
            Instant::now() - Duration::from_secs(60),
            sink,
            ctl,
            |_| Ok(()),
        );
        if frames == 0 {
            let stalled = outcome.unwrap_err().downcast::<CaptureStalled>()?;
            assert_eq!(stalled.recorded_ms, 0);
            assert!(stalled.clip.is_none());
            assert!(store.list()?.is_empty());
        } else {
            let c = outcome?.unwrap();
            assert_eq!(c.frames, frames);
            assert!(c.stalled_at_limit_seconds.is_none());
        }
    }
    println!(
        "PASS no samples gave capture_stalled with zero duration and no file; explicit Stop and a 59.9 s queued take remained ordinary saves"
    );
    Ok(())
}

fn samples(path: &Path) -> Result<Vec<i16>> {
    Ok(hound::WavReader::open(path)?
        .samples::<i16>()
        .collect::<hound::Result<_>>()?)
}

#[test]
fn cached_trim_is_recreated_from_exact_original_samples_on_every_handoff() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), false)?;
    let c = make_clip(&store, Annotation::default())?;
    let original = PathBuf::from(
        store.route(&c.id, Destination::Local)?["path"]
            .as_str()
            .unwrap(),
    );
    let full = samples(&original)?;
    store.trim(&c.id, 1000, 10000)?;
    let edited = PathBuf::from(
        store.route(&c.id, Destination::Chat)?["path"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(samples(&edited)?, &full[1000..10000]);
    let mut wrong = std::fs::read(&edited)?;
    let last = wrong.len() - 2;
    wrong[last] ^= 0x40;
    fs::write(&edited, &wrong)?;
    store.trim(&c.id, 1000, 10000)?;
    assert!(
        samples(&edited)? == full[1000..10000],
        "same-format, same-length cache returned wrong PCM on unchanged trim"
    );
    fs::remove_file(&edited)?;
    store.trim(&c.id, 1000, 10000)?;
    assert_eq!(samples(&edited)?, &full[1000..10000]);
    fs::write(&edited, &wrong)?;
    store.route(&c.id, Destination::Chat)?;
    assert_eq!(samples(&edited)?, &full[1000..10000]);
    store.trim(&c.id, 2000, 5000)?;
    fs::write(&edited, &wrong)?;
    store.trim(&c.id, 1000, 10000)?;
    assert_eq!(samples(&edited)?, &full[1000..10000]);
    fs::write(&edited, b"invalid cached header")?;
    store.route(&c.id, Destination::Local)?;
    assert_eq!(samples(&edited)?, &full[1000..10000]);
    assert_eq!(samples(&original)?, full);
    println!(
        "PASS rebuilt missing/incorrect 9000-frame edits on unchanged trim, cached range and chat route; original 48000 samples matched"
    );
    Ok(())
}

fn request(store: &Store, id: &str, root: &Path) -> Result<rw_pronounce::rank::RankRequest> {
    store.pronunciation_rank_request(
        id,
        vec!["Reel right".into()],
        root.join("candidates"),
        rw_pronounce::rank::Narrator {
            voice_exe: "unused".into(),
            weights: "unused".into(),
            anchor: "unused".into(),
            threads: 1,
            seed: 7,
        },
    )
}

#[test]
fn unmatched_word_needs_selection_before_pronunciation_routing_or_ranking() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), true)?;
    let c = make_clip(
        &store,
        Annotation {
            label: Label::Pronunciation {
                word: "Reelwright".into(),
            },
            words: vec![WordTiming {
                word: "Reel".into(),
                start_ms: 0,
                end_ms: 300,
            }],
            ..Default::default()
        },
    )?;
    assert!(
        store.route(&c.id, Destination::Pronunciation).is_err(),
        "unmatched word was routed as the whole recording"
    );
    assert!(
        request(&store, &c.id, root.path()).is_err(),
        "unmatched word was accepted for whole-recording ranking"
    );
    store.trim(&c.id, 4800, 24000)?;
    let routed = store.route(&c.id, Destination::Pronunciation)?;
    let req = request(&store, &c.id, root.path())?;
    assert_eq!(routed["duration_ms"], 400);
    assert_eq!((req.trim_start, req.trim_end), (None, None));
    assert_eq!(hound::WavReader::open(&req.reference)?.duration(), 19200);
    let original = PathBuf::from(routed["original_path"].as_str().unwrap());
    let full = samples(&original)?;
    let mut wrong = fs::read(&req.reference)?;
    let last = wrong.len() - 2;
    wrong[last] ^= 0x40;
    fs::write(&req.reference, wrong)?;
    let repaired = request(&store, &c.id, root.path())?;
    assert_eq!(samples(&repaired.reference)?, &full[4800..24000]);
    let mut repeated = store.get(&c.id)?.annotation;
    repeated.words = vec![
        WordTiming {
            word: "Reelwright".into(),
            start_ms: 0,
            end_ms: 50,
        },
        WordTiming {
            word: "REELWRIGHT".into(),
            start_ms: 80,
            end_ms: 200,
        },
    ];
    store.annotate(&c.id, repeated.clone())?;
    assert!(request(&store, &c.id, root.path()).is_err());
    repeated.words.remove(0);
    store.annotate(&c.id, repeated)?;
    let req = request(&store, &c.id, root.path())?;
    assert_eq!((req.trim_start, req.trim_end), (Some(0.08), Some(0.2)));
    println!(
        "PASS mismatched timings refused by route and ranking; explicitly selected 400 ms reference accepted"
    );
    Ok(())
}
