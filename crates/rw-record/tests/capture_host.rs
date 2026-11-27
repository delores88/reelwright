use anyhow::Result;
use rw_record::{
    Annotation, Destination, RATE, Store,
    capture::{self, CaptureStalled, Control, FixtureInput},
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
fn host_observes_stall_then_stops_and_drains_a_new_capture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path(), false)?;
    // Stereo 24 kHz packets become 48 kHz mono WAVs through the production converter.
    let stereo = [0.5f32, 0.0].repeat(1200);
    let (source, writer) = FixtureInput::new(24_000, 2, 1)?;
    writer.try_send(&stereo)?;
    let (controls, receiver) = mpsc::channel();
    let started = Instant::now();
    let mut progress = Vec::new();
    let error = capture::record_from(&store, source, Annotation::default(), receiver, |v| {
        if progress.is_empty() {
            controls.send(Control::Extend { seconds: 1 })?;
        }
        progress.push(v);
        Ok(())
    })
    .unwrap_err();
    let elapsed = started.elapsed();
    let stalled = error.downcast::<CaptureStalled>()?;
    assert_eq!(stalled.recorded_ms, 50);
    assert_eq!(stalled.limit_seconds, 2);
    assert!(elapsed >= Duration::from_secs(2));
    assert_eq!(progress.first().unwrap().recorded_ms, 0);
    assert!(progress.iter().any(|v| v.limit_seconds == 2
        && v.elapsed_ms >= 75
        && v.recorded_ms == 50
        && v.rms > 0.24
        && !v.waveform.is_empty()));
    let clip = stalled.clip.unwrap();
    assert_eq!(store.get(&clip.id)?.stalled_at_limit_seconds, Some(2));
    let route = store.route(&clip.id, Destination::Local)?;
    let mut wav = hound::WavReader::open(route["path"].as_str().unwrap())?;
    assert_eq!(wav.spec().sample_rate, RATE);
    assert_eq!(wav.spec().channels, 1);
    assert_eq!(wav.duration(), 2400);
    assert!((8180..=8200).contains(&wav.samples::<i16>().nth(1200).unwrap()?));
    assert!(writer.try_send(&stereo).is_err());
    drop(controls);
    println!(
        "stall: wall={} ms, meter events={}, last elapsed={} ms, reported={} ms, decoded={} mono frames at {} Hz, stalled_at_limit_seconds=2",
        elapsed.as_millis(),
        progress.len(),
        progress.last().unwrap().elapsed_ms,
        stalled.recorded_ms,
        wav.duration(),
        wav.spec().sample_rate
    );

    // Stop is already queued: these samples must come from the final drain.
    let (source, writer) = FixtureInput::new(24_000, 2, capture::DEFAULT_SECONDS)?;
    writer.try_send(&stereo)?;
    let (controls, receiver) = mpsc::channel();
    controls.send(Control::Stop)?;
    let clip =
        capture::record_from(&store, source, Annotation::default(), receiver, |_| Ok(()))?.unwrap();
    assert_eq!(clip.frames, 2400);
    assert!(clip.stalled_at_limit_seconds.is_none());
    assert!(writer.try_send(&stereo).is_err());
    let (source, writer) = FixtureInput::new(24_000, 2, 1)?;
    writer.try_send(&stereo)?;
    let (controls, receiver) = mpsc::channel();
    controls.send(Control::Cancel)?;
    let cancelled =
        capture::record_from(&store, source, Annotation::default(), receiver, |_| Ok(()))?;
    assert!(cancelled.is_none());
    assert!(writer.try_send(&stereo).is_err());
    assert_eq!(store.list()?.len(), 2);
    println!("stop: drained 2400 queued frames; cancel: no clip; all three input writers closed");
    Ok(())
}
