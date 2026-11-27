//! A device-free source for hosts that exercise the native recorder.
use super::*;
use std::sync::Mutex;

/// A bounded queue of interleaved floating-point samples for [`record_from`].
pub struct FixtureInput {
    rate: u32,
    channels: u16,
    limit_seconds: u32,
    packets: Receiver<Packet>,
    stream: FixtureStream,
}

struct FixtureLink {
    sender: Mutex<Option<SyncSender<Packet>>>,
    fault: Arc<AtomicBool>,
}

struct FixtureStream(Arc<FixtureLink>);

impl Drop for FixtureStream {
    fn drop(&mut self) {
        // Closing under the producer's lock leaves only already-accepted packets to drain.
        self.0
            .sender
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
    }
}

/// Send packets from a host or a synthetic producer on another thread.
pub struct FixtureSender {
    link: Arc<FixtureLink>,
    channels: u16,
}

impl FixtureInput {
    /// The limit uses real wall time and the input sample clock, in whole seconds.
    /// Use [`DEFAULT_SECONDS`] to match microphone capture. Withholding packets
    /// (including dropping the sender) exercises the normal stall deadline.
    pub fn new(rate: u32, channels: u16, limit_seconds: u32) -> Result<(Self, FixtureSender)> {
        audio::validate(rate, channels)?;
        ensure!(
            limit_seconds > 0 && u64::from(limit_seconds) * u64::from(RATE) <= MAX_FRAMES,
            "invalid fixture recording limit"
        );
        let (sender, packets) = mpsc::sync_channel(QUEUE_PACKETS);
        let link = Arc::new(FixtureLink {
            sender: Mutex::new(Some(sender)),
            fault: Arc::new(AtomicBool::new(false)),
        });
        let input = Self {
            rate,
            channels,
            limit_seconds,
            packets,
            stream: FixtureStream(link.clone()),
        };
        Ok((input, FixtureSender { link, channels }))
    }
}

impl FixtureSender {
    /// Submit one callback block (1–2,048 complete interleaved frames).
    /// Returns an error if capture has stopped or its 32-block queue overruns.
    pub fn try_send(&self, interleaved: &[f32]) -> Result<()> {
        let channels = usize::from(self.channels);
        ensure!(
            !interleaved.is_empty() && interleaved.len() <= PACKET_FRAMES * channels,
            "fixture packet must contain 1 to 2048 frames"
        );
        let mono = audio::downmix(interleaved, channels, |s| s)?;
        let guard = self
            .link
            .sender
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture input stopped"))?;
        let tx = guard.as_ref().context("fixture input closed")?;
        match tx.try_send(Ok(mono)) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => {
                self.link.fault.store(true, Ordering::Release);
                bail!("fixture input overrun; recording discarded")
            }
            Err(mpsc::TrySendError::Disconnected(_)) => bail!("fixture input closed"),
        }
    }
}

/// Run the same timer, controls, metering, queue drain and WAV writer as [`record`]
/// on host-supplied packets. This entry point does not access an audio device.
pub fn record_from(
    store: &Store,
    input: FixtureInput,
    annotation: Annotation,
    control: Receiver<Control>,
    progress: impl FnMut(Live) -> Result<()> + Send,
) -> Result<Option<Clip>> {
    let sink = Sink::new(
        store,
        input.rate,
        input.channels,
        annotation,
        "Fixture input (no device)".into(),
    )?;
    let source = ActiveInput {
        fault: input.stream.0.fault.clone(),
        stream: input.stream,
        packets: input.packets,
        limit: input.limit_seconds,
    };
    record_active(source, Instant::now(), sink, control, progress)
}
