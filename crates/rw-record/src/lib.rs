//! Local snippet capture, non-destructive edits and recording handoffs.
mod audio;
pub mod capture;
#[allow(dead_code)]
#[path = "../../rw-components/src/disk.rs"]
mod disk;
mod store;

use anyhow::{Result, ensure};
pub use audio::RATE;
use hound::{SampleFormat, WavReader};
use std::path::Path;
pub use store::{Annotation, Clip, Destination, Label, Store, WordTiming};

/// Import an existing PCM WAV through the same downmix, resampler and persistence path as capture.
pub fn import_wav(store: &Store, path: &Path, annotation: Annotation) -> Result<Clip> {
    let path = store::local_path(path)?;
    let _input_dir = disk::Dir::root(
        path.parent()
            .ok_or_else(|| anyhow::anyhow!("input WAV needs a parent directory"))?,
        false,
    )?;
    let mut reader = WavReader::new(std::io::BufReader::new(disk::regular(
        &path, false, false, false,
    )?))?;
    let spec = reader.spec();
    let mut sink = capture::Sink::new(
        store,
        spec.sample_rate,
        spec.channels,
        annotation,
        "WAV file".into(),
    )?;
    let channels = usize::from(spec.channels);
    fn transfer<T: Copy>(
        samples: impl Iterator<Item = hound::Result<T>>,
        channels: usize,
        convert: impl Fn(T) -> f32,
        sink: &mut capture::Sink,
    ) -> Result<()> {
        let mut samples = samples;
        loop {
            let block: Vec<_> = samples
                .by_ref()
                .take(2048 * channels)
                .collect::<hound::Result<_>>()?;
            if block.is_empty() {
                return Ok(());
            }
            sink.push(&audio::downmix(&block, channels, &convert)?)?;
        }
    }
    match spec.sample_format {
        SampleFormat::Float => transfer(reader.samples::<f32>(), channels, |s| s, &mut sink)?,
        SampleFormat::Int => {
            ensure!(
                (1..=32).contains(&spec.bits_per_sample),
                "unsupported PCM depth"
            );
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            transfer(
                reader.samples::<i32>(),
                channels,
                |s| s as f32 / scale,
                &mut sink,
            )?;
        }
    }
    drop(reader);
    drop(_input_dir);
    sink.finish()
}
