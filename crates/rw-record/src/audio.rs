use anyhow::{Result, ensure};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufReader, BufWriter},
};

pub const RATE: u32 = 48_000;
pub const MAX_FRAMES: u64 = (u32::MAX as u64 - 128) / 2; // standard PCM RIFF size
pub(crate) type Reader = WavReader<BufReader<File>>;
pub(crate) type Writer = WavWriter<BufWriter<File>>;
pub(crate) fn writer(file: File) -> Result<Writer> {
    Ok(WavWriter::new(
        BufWriter::new(file),
        WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        },
    )?)
}
pub(crate) fn validate(rate: u32, channels: u16) -> Result<()> {
    ensure!(
        (8_000..=384_000).contains(&rate) && (1..=64).contains(&channels),
        "unsupported input rate or channel count"
    );
    Ok(())
}

pub(crate) fn downmix<T: Copy>(
    values: &[T],
    channels: usize,
    convert: impl Fn(T) -> f32,
) -> Result<Vec<f32>> {
    ensure!(
        channels > 0 && values.len() % channels == 0,
        "incomplete interleaved audio frame"
    );
    values
        .chunks_exact(channels)
        .map(|frame| {
            let mut total = 0.0f64;
            for &value in frame {
                let sample = convert(value);
                ensure!(sample.is_finite(), "non-finite input sample");
                total += f64::from(sample.clamp(-1.0, 1.0));
            }
            Ok((total / channels as f64) as f32)
        })
        .collect()
}

// The converter retains only the filter history and one input block. A low-pass
// windowed sinc suppresses frequencies above the destination Nyquist limit.
pub(crate) struct Converter {
    rate: u32,
    radius: i64,
    kernel: Vec<Vec<f32>>,
    samples: VecDeque<f32>,
    first: i64,
    input: i64,
    output: u64,
}
impl Converter {
    pub(crate) fn new(rate: u32) -> Self {
        let cutoff = (RATE as f64 / rate as f64).min(1.0) * 0.95;
        let radius = (16.0 / cutoff).ceil() as i64;
        let kernel = if rate == RATE {
            vec![]
        } else {
            (0..512)
                .map(|phase| {
                    let mut weights = (-radius..=radius)
                        .map(|i| {
                            let t = i as f64 - phase as f64 / 512.0;
                            let a = std::f64::consts::PI * t;
                            let sinc = if t == 0.0 {
                                cutoff
                            } else {
                                (a * cutoff).sin() / a
                            };
                            let window = if t.abs() >= radius as f64 {
                                0.0
                            } else {
                                0.5 + 0.5 * (a / radius as f64).cos()
                            };
                            (sinc * window) as f32
                        })
                        .collect::<Vec<_>>();
                    let sum: f32 = weights.iter().sum();
                    for weight in &mut weights {
                        *weight /= sum;
                    }
                    weights
                })
                .collect()
        };
        Self {
            rate,
            radius,
            kernel,
            samples: VecDeque::new(),
            first: 0,
            input: 0,
            output: 0,
        }
    }
    pub(crate) fn push(&mut self, mono: &[f32], finish: bool, into: &mut Pcm) -> Result<()> {
        if self.rate == RATE {
            for &s in mono {
                into.write(s)?;
            }
            return Ok(());
        }
        self.samples.extend(mono);
        self.input += mono.len() as i64;
        let target =
            (self.input as u64 * u64::from(RATE) + u64::from(self.rate) / 2) / u64::from(self.rate);
        while self.output < target {
            let pos = self.output * u64::from(self.rate);
            let center = (pos / u64::from(RATE)) as i64;
            if !finish && center + self.radius >= self.input {
                break;
            }
            let phase = ((pos % u64::from(RATE)) * 512 / u64::from(RATE)) as usize;
            let mut sum = 0.0;
            for (k, weight) in self.kernel[phase].iter().enumerate() {
                let index = (center + k as i64 - self.radius).clamp(0, self.input - 1);
                sum += self.samples[(index - self.first) as usize] * weight;
            }
            into.write(sum)?;
            self.output += 1;
            let next = (self.output * u64::from(self.rate) / u64::from(RATE)) as i64;
            while self.first < next - self.radius && !self.samples.is_empty() {
                self.samples.pop_front();
                self.first += 1;
            }
        }
        Ok(())
    }
}

pub(crate) struct Pcm {
    pub writer: Writer,
    pub frames: u64,
    block_count: u32,
    peak: f32,
    squares: f64,
    pub level: f32,
    pub rms: f32,
    pub peaks: VecDeque<f32>,
}
impl Pcm {
    pub fn new(file: File) -> Result<Self> {
        Ok(Self {
            writer: writer(file)?,
            frames: 0,
            block_count: 0,
            peak: 0.0,
            squares: 0.0,
            level: 0.0,
            rms: 0.0,
            peaks: VecDeque::new(),
        })
    }
    fn write(&mut self, sample: f32) -> Result<()> {
        ensure!(self.frames < MAX_FRAMES, "WAV RIFF duration limit reached");
        let s = sample.clamp(-1.0, 1.0);
        self.writer.write_sample((s * 32768.0).round() as i16)?;
        self.frames += 1;
        self.block_count += 1;
        self.peak = self.peak.max(s.abs());
        self.squares += f64::from(s).powi(2);
        if self.block_count == RATE / 50 {
            self.level = self.peak;
            self.rms = (self.squares / f64::from(self.block_count)).sqrt() as f32;
            if self.peaks.len() == 64 {
                self.peaks.pop_front();
            }
            self.peaks.push_back(self.peak);
            self.block_count = 0;
            self.peak = 0.0;
            self.squares = 0.0;
        }
        Ok(())
    }
}
pub(crate) fn peaks(reader: &mut Reader, start: u32, end: u32) -> Result<Vec<f32>> {
    ensure!(
        start < end && end <= reader.duration(),
        "invalid trim range"
    );
    reader.seek(start)?;
    let bins = (end - start).min(128) as usize;
    let mut waveform = vec![0.0f32; bins];
    let mut samples = reader.samples::<i16>();
    for index in 0..end - start {
        let sample = samples
            .next()
            .ok_or_else(|| anyhow::anyhow!("short PCM data"))??;
        let bin = (u64::from(index) * bins as u64 / u64::from(end - start)) as usize;
        waveform[bin] = waveform[bin].max((f32::from(sample) / 32768.0).abs());
    }
    Ok(waveform)
}
