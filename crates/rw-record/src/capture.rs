use crate::{
    audio::{self, Converter, MAX_FRAMES, Pcm, RATE},
    store::{Annotation, Clip, Store},
};
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    FromSample, Sample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub const DEFAULT_SECONDS: u32 = 60;
const PACKET_FRAMES: usize = 2048;
const QUEUE_PACKETS: usize = 32;

mod fixture;
pub use fixture::{FixtureInput, FixtureSender, record_from};

/// Terminal capture error. A short, usable clip has already been finalized on disk.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename = "capture_stalled")]
pub struct CaptureStalled {
    pub recorded_ms: u64,
    pub limit_seconds: u32,
    pub clip: Option<Clip>,
}
impl std::fmt::Display for CaptureStalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "capture stalled: recorded {} ms by the {} s deadline",
            self.recorded_ms, self.limit_seconds
        )
    }
}
impl std::error::Error for CaptureStalled {}

#[derive(Debug, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}
/// Enumerates WASAPI endpoints without constructing or starting an input stream.
pub fn devices() -> Result<Vec<Device>> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.id().ok());
    host.input_devices()?
        .map(|d| {
            let id = d.id()?;
            Ok(Device {
                default: default.as_ref() == Some(&id),
                id: id.to_string(),
                name: d.description()?.name().to_owned(),
            })
        })
        .collect()
}
#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Stop,
    Cancel,
    Extend { seconds: u32 },
}
#[derive(Debug, Serialize)]
pub struct Live {
    pub device: String,
    pub elapsed_ms: u64,
    pub recorded_ms: u64,
    pub limit_seconds: u32,
    pub level: f32,
    pub rms: f32,
    pub waveform: Vec<f32>,
}
pub(crate) struct Sink {
    store: Store,
    file: NamedTempFile,
    converter: Converter,
    pcm: Pcm,
    rate: u32,
    channels: u16,
    annotation: Annotation,
    device: String,
    received: u64,
}
impl Sink {
    pub(crate) fn new(
        store: &Store,
        rate: u32,
        channels: u16,
        annotation: Annotation,
        device: String,
    ) -> Result<Self> {
        audio::validate(rate, channels)?;
        store.validate_annotation(&annotation)?;
        let file = store.temporary()?;
        let pcm = Pcm::new(file.reopen()?)?;
        Ok(Self {
            store: store.clone(),
            file,
            pcm,
            converter: Converter::new(rate),
            rate,
            channels,
            annotation,
            device,
            received: 0,
        })
    }
    pub(crate) fn push(&mut self, mono: &[f32]) -> Result<()> {
        self.converter.push(mono, false, &mut self.pcm)?;
        self.received += mono.len() as u64;
        Ok(())
    }
    pub(crate) fn finish(self) -> Result<Clip> {
        self.finish_at(None)
    }
    fn finish_at(mut self, stalled_at_limit_seconds: Option<u32>) -> Result<Clip> {
        self.converter.push(&[], true, &mut self.pcm)?;
        self.pcm.writer.finalize()?;
        self.store.save(
            self.file,
            self.device,
            self.rate,
            self.channels,
            self.annotation,
            stalled_at_limit_seconds,
        )
    }
    fn progress(&self, start: Instant, limit_seconds: u32) -> Live {
        Live {
            device: self.device.clone(),
            elapsed_ms: start.elapsed().as_millis() as u64,
            recorded_ms: self.received * 1000 / u64::from(self.rate),
            limit_seconds,
            level: self.pcm.level,
            rms: self.pcm.rms,
            waveform: self.pcm.peaks.iter().copied().collect(),
        }
    }
}

type Packet = Result<Vec<f32>>;
fn input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: SyncSender<Packet>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    T: SizedSample + Sample + Copy,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let errors = tx.clone();
    let error_flag = failed.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| {
            for group in data.chunks(channels * PACKET_FRAMES) {
                if failed.load(Ordering::Relaxed) {
                    break;
                }
                let block = audio::downmix(group, channels, |s| s.to_sample::<f32>());
                if tx.try_send(block).is_err() {
                    failed.store(true, Ordering::Release);
                    break;
                }
            }
        },
        move |e| {
            if errors
                .try_send(Err(anyhow::anyhow!("input stream: {e}")))
                .is_err()
            {
                error_flag.store(true, Ordering::Release);
            }
        },
        None,
    )?)
}
/// Open only after an explicit Start. Returns None on cancellation or controller disconnect.
/// Run on a worker thread. The microphone is released before disk finalization or routing.
pub fn record(
    store: &Store,
    device_id: Option<&str>,
    annotation: Annotation,
    control: Receiver<Control>,
    progress: impl FnMut(Live) -> Result<()> + Send,
) -> Result<Option<Clip>> {
    let host = cpal::default_host();
    let device = match device_id {
        Some(id) => host.device_by_id(&id.parse()?),
        None => host.default_input_device(),
    }
    .context("no input device available")?;
    ensure!(device.supports_input(), "chosen device has no input");
    let cfg = device.default_input_config()?;
    let sink = Sink::new(
        store,
        cfg.sample_rate(),
        cfg.channels(),
        annotation,
        device.description()?.name().to_owned(),
    )?;
    let (tx, rx) = mpsc::sync_channel(QUEUE_PACKETS);
    let fault = Arc::new(AtomicBool::new(false));
    macro_rules! build {
        ($t:ty) => {
            input::<$t>(&device, cfg.config(), tx, fault.clone())?
        };
    }
    let stream = match cfg.sample_format() {
        SampleFormat::I8 => build!(i8),
        SampleFormat::U8 => build!(u8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::U16 => build!(u16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::U24 => build!(cpal::U24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::U32 => build!(u32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U64 => build!(u64),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        fmt => bail!("unsupported microphone format {fmt}"),
    };
    let start = Instant::now();
    stream.play()?;
    record_active(
        ActiveInput {
            stream,
            packets: rx,
            fault,
            limit: DEFAULT_SECONDS,
        },
        start,
        sink,
        control,
        progress,
    )
}

struct ActiveInput<G> {
    stream: G,
    packets: Receiver<Packet>,
    fault: Arc<AtomicBool>,
    limit: u32,
}

fn record_active<G>(
    input: ActiveInput<G>,
    start: Instant,
    sink: Sink,
    control: Receiver<Control>,
    mut progress: impl FnMut(Live) -> Result<()> + Send,
) -> Result<Option<Clip>> {
    // A stalled event consumer must never keep the microphone alive past its deadline.
    // Meter updates may coalesce. Audio packets and stop controls never use this channel.
    std::thread::scope(|scope| {
        let (send, updates) = mpsc::sync_channel(1);
        let reporter = scope.spawn(move || -> Result<()> {
            for update in updates {
                progress(update)?;
            }
            Ok(())
        });
        let result = drive(input, start, sink, control, |update| {
            match send.try_send(update) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    bail!("recording event consumer closed")
                }
            }
        });
        drop(send);
        reporter
            .join()
            .map_err(|_| anyhow::anyhow!("recording event consumer stopped"))??;
        result
    })
}
fn drive<G>(
    input: ActiveInput<G>,
    start: Instant,
    mut sink: Sink,
    control: Receiver<Control>,
    mut progress: impl FnMut(Live) -> Result<()>,
) -> Result<Option<Clip>> {
    let ActiveInput {
        stream,
        packets: rx,
        fault,
        mut limit,
    } = input;
    progress(sink.progress(start, limit))?;
    let mut last = start;
    let mut stopped = false;
    while !stopped {
        loop {
            match control.try_recv() {
                Ok(Control::Cancel) | Err(TryRecvError::Disconnected) => return Ok(None),
                Ok(Control::Stop) => {
                    stopped = true;
                    break;
                }
                Ok(Control::Extend { seconds }) => {
                    limit = limit
                        .checked_add(seconds)
                        .context("recording duration too long")?;
                    ensure!(
                        seconds > 0 && u64::from(limit) * u64::from(RATE) <= MAX_FRAMES,
                        "invalid recording extension"
                    );
                    progress(sink.progress(start, limit))?;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        ensure!(
            !fault.load(Ordering::Acquire),
            "microphone input overrun; recording discarded"
        );
        if stopped || start.elapsed() >= Duration::from_secs(u64::from(limit)) {
            break;
        }
        let remaining = u64::from(limit) * u64::from(sink.rate) - sink.received;
        if remaining == 0 {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(packet) => {
                let packet = packet?;
                let n = packet.len().min(remaining as usize);
                sink.push(&packet[..n])?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("microphone input disconnected"),
        }
        if last.elapsed() >= Duration::from_millis(75) {
            progress(sink.progress(start, limit))?;
            last = Instant::now();
        }
    }
    drop(stream);
    ensure!(
        !fault.load(Ordering::Acquire),
        "microphone input overrun; recording discarded"
    );
    for packet in rx.try_iter() {
        let packet = packet?;
        let remaining = u64::from(limit) * u64::from(sink.rate) - sink.received;
        let n = packet.len().min(remaining as usize);
        sink.push(&packet[..n])?;
    }
    // A packet can straddle the deadline. Allow one callback block or 250 ms
    // of device latency. Count only input actually delivered, including the
    // final queue drain, and do not classify an explicit Stop as a stall.
    let expected = u64::from(limit) * u64::from(sink.rate);
    let tolerance = u64::from((sink.rate / 4).max(2048));
    if !stopped && expected.saturating_sub(sink.received) > tolerance {
        let clip = if sink.received > 0 {
            Some(sink.finish_at(Some(limit))?)
        } else {
            None
        };
        let recorded_ms = clip.as_ref().map_or(0, |c| crate::store::ms(c.frames));
        return Err(CaptureStalled {
            recorded_ms,
            limit_seconds: limit,
            clip,
        }
        .into());
    }
    Ok(Some(sink.finish()?))
}

#[cfg(test)]
fn test_input(packets: Receiver<Packet>) -> ActiveInput<()> {
    ActiveInput {
        stream: (),
        packets,
        fault: Arc::new(AtomicBool::new(false)),
        limit: DEFAULT_SECONDS,
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "review_tests.rs"]
mod review_tests;
