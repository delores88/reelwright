use super::*;
use crate::{Destination, Label, WordTiming};

// Exercise the control/timer and WAV writing path without opening any input endpoint.
#[test]
fn sample_clock_limit_extension_and_cancellation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), false)?;
    for (extra, seconds) in [(0, 60), (1, 61)] {
        let sink = Sink::new(&store, RATE, 1, Annotation::default(), "synthetic".into())?;
        let (input, packets) = mpsc::sync_channel(1);
        let (sender, control) = mpsc::channel();
        if extra > 0 {
            sender.send(Control::Extend { seconds: extra })?;
        }
        input.send(Ok(vec![0.2; RATE as usize * 62]))?;
        let mut events = Vec::new();
        let clip = drive(test_input(packets), Instant::now(), sink, control, |v| {
            events.push(v);
            Ok(())
        })?
        .unwrap();
        assert_eq!(clip.frames, RATE * seconds);
        assert_eq!(events[0].limit_seconds, 60);
        assert!(events.iter().any(|e| e.limit_seconds == seconds));
        assert!(
            events
                .iter()
                .filter(|e| !e.waveform.is_empty())
                .all(|e| e.level > 0.19 && e.rms > 0.19)
        );
    }
    let mut probe = Sink::new(&store, RATE, 1, Annotation::default(), "synthetic".into())?;
    probe.push(&vec![0.25; 4800])?;
    let meter = probe.progress(Instant::now(), 60);
    assert_eq!(meter.recorded_ms, 100);
    assert_eq!(meter.waveform.len(), 5);
    assert_eq!((meter.level, meter.rms), (0.25, 0.25));
    let (_packets, rx) = mpsc::sync_channel(1);
    let (_sender, control) = mpsc::channel();
    let timed = drive(
        test_input(rx),
        Instant::now() - Duration::from_secs(61),
        probe,
        control,
        |_| Ok(()),
    )
    .unwrap_err();
    let stalled = timed.downcast::<CaptureStalled>()?;
    assert_eq!(stalled.recorded_ms, 100);
    assert_eq!(stalled.clip.unwrap().frames, 4800);
    let count = store.list()?.len();
    let (input, packets) = mpsc::sync_channel(1);
    input.send(Ok(vec![0.1; 4800]))?;
    let (sender, control) = mpsc::channel();
    sender.send(Control::Cancel)?;
    let sink = Sink::new(&store, RATE, 1, Annotation::default(), "synthetic".into())?;
    assert!(
        drive(test_input(packets), Instant::now(), sink, control, |_| Ok(
            ()
        ))?
        .is_none()
    );
    assert_eq!(store.list()?.len(), count);
    Ok(())
}

#[test]
fn edited_reference_builds_native_rank_request_and_decodes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(root.path(), true)?;
    let label = Label::Pronunciation {
        word: "Reelwright".into(),
    };
    let mut sink = Sink::new(
        &store,
        48000,
        1,
        Annotation {
            label: label.clone(),
            ..Default::default()
        },
        "synthetic".into(),
    )?;
    let mono: Vec<f32> = (0..48000).map(|i| (i as f32 * 0.13).sin() * 0.2).collect();
    sink.push(&mono)?;
    let clip = sink.finish()?;
    let clip = store.trim(&clip.id, 4800, 43200)?;
    store.annotate(
        &clip.id,
        Annotation {
            label,
            description: "reference".into(),
            transcript: Some("Reelwright".into()),
            words: vec![WordTiming {
                word: "Reelwright".into(),
                start_ms: 100,
                end_ms: 600,
            }],
        },
    )?;
    let req = store.pronunciation_rank_request(
        &clip.id,
        vec!["Reel right".into()],
        root.path().join("candidates"),
        rw_pronounce::rank::Narrator {
            voice_exe: "unused".into(),
            weights: "unused".into(),
            anchor: "unused".into(),
            threads: 1,
            seed: 7,
        },
    )?;
    assert_eq!((req.trim_start, req.trim_end), (Some(0.1), Some(0.6)));
    let reference = rw_pronounce::audio::read_clip(&req.reference, None)?;
    assert!((reference.seconds() - 0.8).abs() < 0.001);
    assert!(store.route(&clip.id, Destination::Note).is_err());
    assert!(store.get("../outside").is_err());
    Ok(())
}
