//! The Recorder (app/design/BRIEF.md item 7) over `crates/rw-record`: one
//! capture at a time into `<film>\recordings\`, its live level and timer, a
//! stalled capture reported with the length that was really recorded, and
//! then the clip's trim, label and route.
//!
//! The microphone is opened only by [`Input::Microphone`], only from the
//! user's Record action, and only until Stop, Cancel or the time limit
//! (`rw_record::capture::record`). [`Input::Fixture`] is a scripted input
//! that never touches an audio device: tests and headless runs use it, and it
//! saves its clip through rw-record's own WAV import, so the clip, its
//! sidecar and every later edit are rw-record's.
//!
//! TODO(engine): rw-record keeps its packet-driven capture loop private, so
//! the fixture cannot drive rw-record's own timer and stall detection; it
//! reproduces their events instead (see the request in spikes/ui-slice4).

use crate::StudioError;
use rw_record::{
    Annotation, Clip, Destination, Label, Store,
    capture::{self, CaptureStalled, Control, Live},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

/// Samples a second in every clip rw-record writes (48 kHz mono).
pub const RATE: u32 = rw_record::RATE;

fn failed(title: &str, error: &anyhow::Error) -> StudioError {
    // rw-record's messages are written for people ("pronunciation needs a word",
    // "invalid trim bounds"); keep the first line, never a path or an OS dump.
    let first = error.to_string().lines().next().unwrap_or("").to_owned();
    StudioError::new("recorder", title, if first.is_empty() { "The Recorder stopped.".into() } else { format!("{}{}.", first[..1].to_uppercase(), &first[1..]) }, "Try again. Your other recordings are kept.")
}

/// A clip as the Recorder card and the Library show it.
#[derive(Debug, Clone, Serialize)]
pub struct ClipView {
    pub id: String,
    /// The file to play and to send: the trimmed copy when trimmed.
    pub path: String,
    /// The original recording, never changed by a trim.
    pub original: String,
    pub device: String,
    pub created_ms: u64,
    /// The whole recording, and the kept part.
    pub frames: u32,
    pub seconds: f64,
    pub trim_start_ms: u64,
    pub trim_end_ms: u64,
    pub kept_seconds: f64,
    pub waveform: Vec<f32>,
    /// "pronunciation", "sound", "note" or "audio".
    pub label: &'static str,
    pub word: Option<String>,
    pub position_ms: Option<u64>,
    pub description: String,
    /// Set when the capture stalled: the limit it was meant to reach.
    pub stalled_at_limit_seconds: Option<u32>,
    pub bytes: u64,
}

fn ms(frames: u32) -> u64 {
    u64::from(frames) * 1000 / u64::from(RATE)
}

fn label_of(label: &Label) -> (&'static str, Option<String>, Option<u64>) {
    match label {
        Label::JustAudio => ("audio", None, None),
        Label::Pronunciation { word } => ("pronunciation", Some(word.clone()), None),
        Label::Sound => ("sound", None, None),
        Label::Note { position_ms } => ("note", None, Some(*position_ms)),
    }
}

/// The view of a clip, with the path that plays (rw-record's route to Local
/// builds and checks the trimmed copy).
fn view(store: &Store, clip: &Clip, film: &Path) -> ClipView {
    let original = film.join("recordings").join(format!("{}.wav", clip.id));
    let path = store
        .route(&clip.id, Destination::Local)
        .ok()
        .and_then(|r| r.get("path").and_then(Value::as_str).map(PathBuf::from))
        .unwrap_or_else(|| original.clone());
    let (label, word, position_ms) = label_of(&clip.annotation.label);
    ClipView {
        id: clip.id.clone(),
        bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
        path: crate::library::display(&path),
        original: crate::library::display(&original),
        device: clip.device.clone(),
        created_ms: clip.created_ms,
        frames: clip.frames,
        seconds: clip.frames as f64 / f64::from(RATE),
        trim_start_ms: ms(clip.trim_start_frame),
        trim_end_ms: ms(clip.trim_end_frame),
        kept_seconds: (clip.trim_end_frame - clip.trim_start_frame) as f64 / f64::from(RATE),
        waveform: clip.waveform.clone(),
        label,
        word,
        position_ms,
        description: clip.annotation.description.clone(),
        stalled_at_limit_seconds: clip.stalled_at_limit_seconds,
    }
}

/// The label the user chose, as the interface sends it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", tag = "label")]
pub enum LabelChoice {
    Audio,
    Sound,
    Note { position_ms: u64 },
    /// Pronunciation always names its word: the interface asks for it.
    Pronunciation { word: String },
}
impl LabelChoice {
    fn label(&self) -> Result<Label, StudioError> {
        Ok(match self {
            Self::Audio => Label::JustAudio,
            Self::Sound => Label::Sound,
            Self::Note { position_ms } => Label::Note { position_ms: *position_ms },
            Self::Pronunciation { word } => {
                let word = word.trim();
                if word.is_empty() {
                    return Err(StudioError::new("recorder", "Which word is this?", "A pronunciation clip needs the word it shows how to say.", "Type the word, then choose Pronunciation again."));
                }
                Label::Pronunciation { word: crate::pronounce::check_word(word)? }
            }
        })
    }
}

/// Where a recording comes from.
#[derive(Debug, Clone)]
pub enum Input {
    /// The input device (None: Windows' default). Opened by rw-record only.
    Microphone(Option<String>),
    /// A scripted input that opens no device (tests and headless runs).
    Fixture(Fixture),
}

/// A scripted input: a steady tone with a speaking-like level, reported every
/// `tick`, until Stop, Cancel or `limit`. With `stall_after`, input stops
/// arriving after that much audio and the capture ends as rw-record's does
/// when the device goes quiet: stalled at the limit, with what was recorded.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub limit: Duration,
    pub tick: Duration,
    pub stall_after: Option<Duration>,
    pub device: String,
}
impl Default for Fixture {
    fn default() -> Self {
        Self { limit: Duration::from_secs(capture::DEFAULT_SECONDS.into()), tick: Duration::from_millis(75), stall_after: None, device: "Fixture input (no device)".into() }
    }
}

/// What the Recorder tells the interface (the `record-event` event).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Recording { session: String, device: String, elapsed_ms: u64, recorded_ms: u64, limit_seconds: u32, level: f32, rms: f32, waveform: Vec<f32> },
    Saved { session: String, clip: ClipView },
    Cancelled { session: String },
    /// The input stopped delivering before the limit. `recorded_ms` is what was
    /// really captured; `clip` is the usable part, when there was one.
    Stalled { session: String, recorded_ms: u64, limit_seconds: u32, clip: Option<ClipView> },
    Failed { session: String, error: StudioError },
}

/// The interface's controls for a running capture.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Stop,
    Cancel,
    /// Thirty more seconds.
    Extend,
}

/// The one capture that may run, by session id.
#[derive(Default)]
pub struct Recorder {
    running: Mutex<Option<(String, Sender<Control>)>>,
}

impl Recorder {
    /// Start a capture into `film`'s recordings folder, labelled as chosen.
    /// Returns the session id at once; everything else arrives through `emit`.
    pub fn start(self: &Arc<Self>, film: &Path, label: LabelChoice, input: Input, emit: impl Fn(Event) + Send + Sync + 'static) -> Result<String, StudioError> {
        let annotation = Annotation { label: label.label()?, ..Default::default() };
        let store = Store::open(film, false).map_err(|e| failed("The recordings folder could not be used", &e))?;
        let mut running = self.running.lock().map_err(|_| StudioError::new("recorder", "The Recorder is unavailable", "Its state could not be read.", "Restart Reelwright."))?;
        if running.is_some() {
            return Err(StudioError::new("recorder", "Already recording", "Only one clip records at a time.", "Stop the clip that is recording first."));
        }
        let session = format!("rec-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
        let (control, controls) = mpsc::channel();
        *running = Some((session.clone(), control));
        drop(running);
        let me = Arc::clone(self);
        let film = film.to_path_buf();
        let id = session.clone();
        std::thread::spawn(move || {
            let emit = Arc::new(emit);
            let live = {
                let emit = Arc::clone(&emit);
                let id = id.clone();
                move |l: Live| {
                    emit(Event::Recording { session: id.clone(), device: l.device, elapsed_ms: l.elapsed_ms, recorded_ms: l.recorded_ms, limit_seconds: l.limit_seconds, level: l.level, rms: l.rms, waveform: l.waveform });
                    Ok(())
                }
            };
            let outcome = match input {
                Input::Microphone(device) => capture::record(&store, device.as_deref(), annotation, controls, live),
                Input::Fixture(f) => fixture(&store, &f, annotation, controls, live),
            };
            // The capture is over (the device, if any, is closed): another may start.
            if let Ok(mut running) = me.running.lock() {
                *running = None;
            }
            let event = match outcome {
                Ok(Some(clip)) => Event::Saved { session: id.clone(), clip: view(&store, &clip, &film) },
                Ok(None) => Event::Cancelled { session: id.clone() },
                Err(error) => match error.downcast::<CaptureStalled>() {
                    Ok(stalled) => Event::Stalled { session: id.clone(), recorded_ms: stalled.recorded_ms, limit_seconds: stalled.limit_seconds, clip: stalled.clip.as_ref().map(|c| view(&store, c, &film)) },
                    Err(error) => Event::Failed { session: id.clone(), error: failed("The recording stopped", &error) },
                },
            };
            emit(event);
        });
        Ok(session)
    }

    /// Stop, cancel or extend the capture `session`.
    pub fn control(&self, session: &str, command: Command) -> Result<(), StudioError> {
        let running = self.running.lock().map_err(|_| StudioError::new("recorder", "The Recorder is unavailable", "Its state could not be read.", "Restart Reelwright."))?;
        let Some((_, control)) = running.as_ref().filter(|(id, _)| id == session) else {
            return Err(StudioError::new("recorder", "That recording has ended", "There is no clip recording now.", "Look for it in the Recorder."));
        };
        let control_message = match command {
            Command::Stop => Control::Stop,
            Command::Cancel => Control::Cancel,
            Command::Extend => Control::Extend { seconds: 30 },
        };
        control.send(control_message).map_err(|_| StudioError::new("recorder", "That recording has ended", "It finished as the control was sent.", "Look for it in the Recorder."))
    }

    /// True while a capture runs (the microphone may be open).
    pub fn busy(&self) -> bool {
        self.running.lock().map(|r| r.is_some()).unwrap_or(true)
    }
}

/// The scripted input: rw-record's control protocol, its live events and its
/// end states, with no audio device. Its clip is saved by rw-record's import.
fn fixture(store: &Store, f: &Fixture, annotation: Annotation, controls: Receiver<Control>, mut live: impl FnMut(Live) -> anyhow::Result<()>) -> anyhow::Result<Option<Clip>> {
    let start = Instant::now();
    let mut limit = f.limit;
    let mut samples: Vec<i16> = Vec::new();
    let mut peaks: Vec<f32> = Vec::new();
    let stall_at = f.stall_after.map(|d| (d.as_secs_f64() * f64::from(RATE)) as usize);
    let mut stopped = false;
    loop {
        match controls.try_recv() {
            Ok(Control::Cancel) | Err(mpsc::TryRecvError::Disconnected) => return Ok(None),
            Ok(Control::Stop) => stopped = true,
            Ok(Control::Extend { seconds }) => limit += Duration::from_secs(seconds.into()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let elapsed = start.elapsed();
        let due = ((elapsed.min(limit)).as_secs_f64() * f64::from(RATE)) as usize;
        let until = stall_at.map_or(due, |s| due.min(s));
        let mut block_peak = 0f32;
        while samples.len() < until {
            let t = samples.len() as f64 / f64::from(RATE);
            let level = 0.25 + 0.2 * (t * 2.7).sin().abs();
            let v = (level * (t * 2.0 * std::f64::consts::PI * 220.0).sin()) as f32;
            block_peak = block_peak.max(v.abs());
            samples.push((v * f32::from(i16::MAX)) as i16);
        }
        if block_peak > 0.0 {
            peaks.push(block_peak);
        }
        let recent: Vec<f32> = peaks.iter().rev().take(5).rev().copied().collect();
        live(Live {
            device: f.device.clone(),
            elapsed_ms: elapsed.as_millis() as u64,
            recorded_ms: samples.len() as u64 * 1000 / u64::from(RATE),
            limit_seconds: limit.as_secs() as u32,
            level: recent.last().copied().unwrap_or(0.0),
            rms: recent.last().copied().unwrap_or(0.0) * std::f32::consts::FRAC_1_SQRT_2,
            waveform: recent,
        })?;
        if stopped || elapsed >= limit {
            break;
        }
        std::thread::sleep(f.tick);
    }
    let full = (limit.as_secs_f64() * f64::from(RATE)) as usize;
    let stalled = !stopped && samples.len() + (RATE as usize / 4).max(2048) < full;
    let clip = if samples.is_empty() { None } else { Some(save(store, &samples, annotation)?) };
    if stalled {
        let recorded_ms = clip.as_ref().map_or(0, |c| ms(c.frames));
        return Err(CaptureStalled { recorded_ms, limit_seconds: limit.as_secs() as u32, clip }.into());
    }
    clip.map(Some).ok_or_else(|| anyhow::anyhow!("no input frames received"))
}

/// Write `samples` as a 48 kHz mono WAV beside the store and import it, so
/// the clip is made by rw-record's own conversion and persistence.
fn save(store: &Store, samples: &[i16], annotation: Annotation) -> anyhow::Result<Clip> {
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("fixture.wav");
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(&wav, spec)?;
    for s in samples {
        writer.write_sample(*s)?;
    }
    writer.finalize()?;
    rw_record::import_wav(store, &wav, annotation)
}

/* ------------------------------------------------------------ after the capture */

/// Every clip of a film, newest first.
pub fn list(film: &Path) -> Result<Vec<ClipView>, StudioError> {
    if !film.join("recordings").is_dir() {
        return Ok(Vec::new());
    }
    let store = Store::open(film, false).map_err(|e| failed("The recordings could not be read", &e))?;
    let clips = store.list().map_err(|e| failed("The recordings could not be read", &e))?;
    Ok(clips.iter().map(|c| view(&store, c, film)).collect())
}

/// Keep `start_ms..end_ms` of the original (non-destructive: the original stays).
pub fn trim(film: &Path, id: &str, start_ms: u64, end_ms: u64) -> Result<ClipView, StudioError> {
    let store = Store::open(film, false).map_err(|e| failed("The recordings could not be read", &e))?;
    let frame = |ms: u64| u32::try_from(ms * u64::from(RATE) / 1000).unwrap_or(u32::MAX);
    let clip = store.trim(id, frame(start_ms), frame(end_ms)).map_err(|e| failed("The clip could not be trimmed", &e))?;
    Ok(view(&store, &clip, film))
}

/// Relabel a clip, with the user's few words about it.
pub fn label(film: &Path, id: &str, choice: LabelChoice, description: &str) -> Result<ClipView, StudioError> {
    let store = Store::open(film, false).map_err(|e| failed("The recordings could not be read", &e))?;
    let current = store.get(id).map_err(|e| failed("The clip could not be read", &e))?;
    let annotation = Annotation { label: choice.label()?, description: description.trim().chars().take(500).collect(), ..current.annotation };
    let clip = store.annotate(id, annotation).map_err(|e| failed("The clip's label could not be saved", &e))?;
    Ok(view(&store, &clip, film))
}

/// Where a clip goes, by its label: the chat (any clip), a note, the
/// pronunciation step, or the sound step (as is, or as a reference).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteTo {
    Chat,
    Note,
    Pronunciation,
    SoundClip,
    SoundReference,
}

/// rw-record's hand-off for a clip: the file and what the next step needs.
/// A label that does not match the destination is refused by rw-record.
pub fn route(film: &Path, id: &str, to: RouteTo) -> Result<Value, StudioError> {
    let store = Store::open(film, false).map_err(|e| failed("The recordings could not be read", &e))?;
    let to = match to {
        RouteTo::Chat => Destination::Chat,
        RouteTo::Note => Destination::Note,
        RouteTo::Pronunciation => Destination::Pronunciation,
        RouteTo::SoundClip => Destination::SoundClip,
        RouteTo::SoundReference => Destination::SoundReference,
    };
    store.route(id, to).map_err(|e| failed("The clip could not be handed on", &e))
}

/// The input devices Windows lists (no stream is opened).
#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}
pub fn devices() -> Result<Vec<Device>, StudioError> {
    capture::devices()
        .map(|list| list.into_iter().map(|d| Device { id: d.id, name: d.name, default: d.default }).collect())
        .map_err(|e| failed("The microphones could not be listed", &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Film");
        std::fs::create_dir_all(&film).unwrap();
        (dir, film)
    }
    fn wait(seen: &Arc<Mutex<Vec<Event>>>, done: impl Fn(&Event) -> bool) -> Event {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(e) = seen.lock().unwrap().iter().find(|e| done(e)) {
                return e.clone();
            }
            assert!(Instant::now() < end, "the recorder never finished");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn collect() -> (Arc<Mutex<Vec<Event>>>, impl Fn(Event) + Send + Sync + 'static) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        (seen, move |e| s.lock().unwrap().push(e))
    }
    fn ended(e: &Event) -> bool {
        !matches!(e, Event::Recording { .. })
    }

    #[test]
    fn a_fixture_capture_records_live_stops_trims_relabels_and_routes() {
        let (_dir, film) = film();
        let recorder = Arc::new(Recorder::default());
        let (seen, emit) = collect();
        let fixture = Fixture { limit: Duration::from_secs(60), tick: Duration::from_millis(40), ..Default::default() };
        let session = recorder.start(&film, LabelChoice::Note { position_ms: 12_345 }, Input::Fixture(fixture), emit).unwrap();
        // One capture at a time.
        let (_s2, emit2) = collect();
        assert_eq!(recorder.start(&film, LabelChoice::Audio, Input::Fixture(Fixture::default()), emit2).unwrap_err().title, "Already recording");
        std::thread::sleep(Duration::from_millis(500));
        recorder.control(&session, Command::Extend).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        recorder.control(&session, Command::Stop).unwrap();
        let Event::Saved { clip, .. } = wait(&seen, ended) else { panic!("not saved: {:?}", seen.lock().unwrap().last()) };
        let live: Vec<Event> = seen.lock().unwrap().iter().filter(|e| matches!(e, Event::Recording { .. })).cloned().collect();
        assert!(live.len() >= 5, "live level and timer events: {}", live.len());
        assert!(live.iter().any(|e| matches!(e, Event::Recording { limit_seconds: 90, .. })), "Extend added 30 s");
        assert!(live.iter().any(|e| matches!(e, Event::Recording { level, .. } if *level > 0.2)));
        assert!(!recorder.busy());
        assert_eq!(clip.label, "note");
        assert_eq!(clip.position_ms, Some(12_345));
        assert!(clip.seconds > 0.6 && clip.seconds < 3.0, "{}", clip.seconds);
        assert!(clip.path.ends_with(".wav") && clip.path.contains("recordings"));
        assert!(std::path::Path::new(&clip.original).is_file());
        // Trim keeps 200..600 ms of the original.
        let trimmed = trim(&film, &clip.id, 200, 600).unwrap();
        assert_eq!((trimmed.trim_start_ms, trimmed.trim_end_ms), (200, 600));
        assert!((trimmed.kept_seconds - 0.4).abs() < 0.01);
        assert_ne!(trimmed.path, trimmed.original, "the trimmed copy plays; the original is kept");
        // Pronunciation needs its word.
        assert_eq!(label(&film, &clip.id, LabelChoice::Pronunciation { word: "  ".into() }, "").unwrap_err().title, "Which word is this?");
        let p = label(&film, &clip.id, LabelChoice::Pronunciation { word: "Worcestershire".into() }, "said slowly").unwrap();
        assert_eq!((p.label, p.word.as_deref(), p.description.as_str()), ("pronunciation", Some("Worcestershire"), "said slowly"));
        let r = route(&film, &clip.id, RouteTo::Pronunciation).unwrap();
        assert_eq!(r["route"]["word"], "Worcestershire");
        assert_eq!(r["path"].as_str().unwrap(), trimmed.path, "the trimmed audio is what goes on");
        // A label that does not match the destination is refused.
        assert!(route(&film, &clip.id, RouteTo::SoundClip).is_err());
        assert_eq!(route(&film, &clip.id, RouteTo::Chat).unwrap()["route"]["target"], "chat_attachment");
        assert_eq!(list(&film).unwrap().len(), 1);
    }

    #[test]
    fn a_stalled_capture_reports_what_was_really_recorded() {
        let (_dir, film) = film();
        let recorder = Arc::new(Recorder::default());
        let (seen, emit) = collect();
        let fixture = Fixture { limit: Duration::from_secs(2), tick: Duration::from_millis(40), stall_after: Some(Duration::from_millis(700)), ..Default::default() };
        recorder.start(&film, LabelChoice::Sound, Input::Fixture(fixture), emit).unwrap();
        let Event::Stalled { recorded_ms, limit_seconds, clip, .. } = wait(&seen, ended) else { panic!("not stalled: {:?}", seen.lock().unwrap().last()) };
        assert_eq!(limit_seconds, 2);
        assert!((690..=710).contains(&recorded_ms), "{recorded_ms}");
        let clip = clip.expect("the usable part is kept");
        assert_eq!(clip.label, "sound");
        assert!((clip.seconds - 0.7).abs() < 0.02);
    }

    #[test]
    fn cancel_keeps_nothing() {
        let (_dir, film) = film();
        let recorder = Arc::new(Recorder::default());
        let (seen, emit) = collect();
        let session = recorder.start(&film, LabelChoice::Audio, Input::Fixture(Fixture::default()), emit).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        recorder.control(&session, Command::Cancel).unwrap();
        assert!(matches!(wait(&seen, ended), Event::Cancelled { .. }));
        assert!(list(&film).unwrap().is_empty());
        assert!(recorder.control(&session, Command::Stop).is_err(), "an ended session takes no control");
    }
}
