use anyhow::{Context, Result, anyhow};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Sample rate used for all comparisons.
pub const SR: u32 = 16_000;

/// Mono samples at [`SR`].
pub struct Clip {
    pub samples: Vec<f32>,
}

impl Clip {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / SR as f64
    }
}

pub fn no_window(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Check that `path` is a native Windows executable (suffix, resolved suffix, MZ and PE headers),
/// the same check rw-core's film stage applies to its helper programs. Returns the resolved path.
pub fn native_exe(path: &Path, name: &str) -> Result<PathBuf> {
    use std::io::{Read, Seek, SeekFrom};
    if !path.is_file() {
        return Err(anyhow!("missing {name} executable at {}", path.display()));
    }
    let exe = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let resolved = path.canonicalize()?;
    if !(exe(path) && exe(&resolved)) {
        return Err(anyhow!("{name} must be a native Windows .exe"));
    }
    let mut f = std::fs::File::open(&resolved)?;
    let mut dos = [0u8; 64];
    if f.read_exact(&mut dos).is_err() || &dos[..2] != b"MZ" {
        return Err(anyhow!("{name} has no executable header"));
    }
    f.seek(SeekFrom::Start(u32::from_le_bytes(dos[60..64].try_into()?).into()))?;
    let mut pe = [0u8; 24];
    if f.read_exact(&mut pe).is_err() || &pe[..4] != b"PE\0\0" {
        return Err(anyhow!("{name} is not a Windows executable"));
    }
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    if flags & 0x0002 == 0 || flags & 0x2000 != 0 {
        return Err(anyhow!("{name} must be an executable image"));
    }
    Ok(resolved)
}

/// Run a child process to completion, killing it if it runs past `limit`. No console window.
pub fn run_limited(cmd: &mut Command, limit: std::time::Duration, what: &str) -> Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = no_window(cmd).spawn().with_context(|| format!("starting {what}"))?;
    let (mut so, mut se) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let t_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("{what} did not finish within {} s and was stopped", limit.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    Ok(std::process::Output { status, stdout: t_out.join().unwrap_or_default(), stderr: t_err.join().unwrap_or_default() })
}

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A name no other call or process uses: process id, a counter and the clock.
pub fn unique_tag() -> String {
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{}-{n}-{t:x}", std::process::id())
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Read a clip. WAV is read directly; anything else is converted with `ffmpeg` (required then,
/// and checked to be a native executable), into a private temporary file that is always removed.
pub fn read_clip(path: &Path, ffmpeg: Option<&Path>) -> Result<Clip> {
    let is_wav = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if is_wav {
        if let Ok(c) = read_wav(path) {
            return Ok(c);
        }
    }
    let ffmpeg = ffmpeg.ok_or_else(|| anyhow!("{} needs converting; pass --ffmpeg PATH", path.display()))?;
    let ffmpeg = native_exe(ffmpeg, "ffmpeg")?;
    let tmp = TempFile(std::env::temp_dir().join(format!("rw-pronounce-{}.wav", unique_tag())));
    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-y", "-loglevel", "error", "-i"]).arg(path).args(["-vn", "-ac", "1", "-ar", &SR.to_string(), "-c:a", "pcm_s16le"]).arg(&tmp.0);
    let out = run_limited(&mut cmd, std::time::Duration::from_secs(120), "ffmpeg")?;
    if !out.status.success() {
        return Err(anyhow!("ffmpeg could not read {}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    read_wav(&tmp.0)
}

/// Refuse a clip with no usable speech: digital silence, near silence (loud frames under
/// -65 dBFS RMS), or under 0.15 s of frames within 25 dB of its loud frames.
pub fn require_speech(c: &Clip) -> Result<()> {
    let hop = (SR / 100) as usize;
    let db: Vec<f32> = c.samples.chunks(hop).map(|f| 10.0 * ((f.iter().map(|v| v * v).sum::<f32>() / f.len() as f32) + 1e-12).log10()).collect();
    if db.is_empty() {
        return Err(anyhow!("the reference holds no audio"));
    }
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let loud = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    if loud < -65.0 {
        return Err(anyhow!("the reference is silent or near silent (loud frames at {loud:.0} dBFS, limit -65); nothing was voiced"));
    }
    if db.iter().filter(|v| **v > loud - 25.0).count() < 15 {
        return Err(anyhow!("the reference holds under 0.15 s of speech; nothing was voiced"));
    }
    Ok(())
}

pub fn read_wav(path: &Path) -> Result<Clip> {
    let mut r = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>()?
        }
    };
    let mono: Vec<f32> = all.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    if mono.is_empty() {
        return Err(anyhow!("{} holds no audio", path.display()));
    }
    Ok(Clip { samples: resample(&mono, spec.sample_rate, SR) })
}

/// Box-filtered linear resampler (adequate for speech features at 16 kHz).
fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return x.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = (x.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let (a, b) = (i as f64 * ratio, (i as f64 + 1.0) * ratio);
            let (ia, ib) = (a.floor() as usize, (b.ceil() as usize).min(x.len()));
            let (mut s, mut w) = (0.0f64, 0.0f64);
            for (k, v) in x.iter().enumerate().take(ib).skip(ia) {
                let wt = (((k + 1) as f64).min(b) - (k as f64).max(a)).max(0.0);
                s += *v as f64 * wt;
                w += wt;
            }
            if w > 0.0 { (s / w) as f32 } else { 0.0 }
        })
        .collect()
}

/// Cut to `[start, end]` seconds (either optional).
pub fn cut(c: &Clip, start: Option<f64>, end: Option<f64>) -> Clip {
    let a = (start.unwrap_or(0.0).max(0.0) * SR as f64) as usize;
    let b = end.map_or(c.samples.len(), |e| (e.max(0.0) * SR as f64) as usize).min(c.samples.len());
    Clip { samples: if a < b { c.samples[a..b].to_vec() } else { Vec::new() } }
}

/// Keep the speech: frames of 10 ms more than 25 dB under the clip's loud frames count as
/// voiced; voiced stretches closer than 400 ms are one stretch; the stretch with the most energy
/// is kept (so a click or a breath far from the word is dropped), with 40 ms of margin.
pub fn trim_silence(c: &Clip) -> Clip {
    let hop = (SR / 100) as usize;
    let db: Vec<f32> = c.samples.chunks(hop).map(|f| 10.0 * ((f.iter().map(|v| v * v).sum::<f32>() / f.len() as f32) + 1e-12).log10()).collect();
    if db.is_empty() {
        return Clip { samples: Vec::new() };
    }
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let loud = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let thr = loud - 25.0;
    let mut segs: Vec<(usize, usize, f64)> = Vec::new(); // first, last+1, energy
    for (i, v) in db.iter().enumerate() {
        if *v <= thr {
            continue;
        }
        let e = 10f64.powf(*v as f64 / 10.0);
        match segs.last_mut() {
            Some(s) if i - s.1 <= 40 => {
                s.1 = i + 1;
                s.2 += e;
            }
            _ => segs.push((i, i + 1, e)),
        }
    }
    match segs.iter().max_by(|a, b| a.2.total_cmp(&b.2)) {
        Some(&(f, l, _)) => {
            let a = (f * hop).saturating_sub(SR as usize / 25);
            let b = (l * hop + SR as usize / 25).min(c.samples.len());
            Clip { samples: c.samples[a..b].to_vec() }
        }
        None => Clip { samples: Vec::new() },
    }
}

/// Cut leading and trailing silence only (first to last voiced frame, 25 dB under the loud
/// frames, 40 ms margin). For the narrator's own clean clips, where nothing but the edges needs removing.
pub fn trim_edges(c: &Clip) -> Clip {
    let hop = (SR / 100) as usize;
    let db: Vec<f32> = c.samples.chunks(hop).map(|f| 10.0 * ((f.iter().map(|v| v * v).sum::<f32>() / f.len() as f32) + 1e-12).log10()).collect();
    if db.is_empty() {
        return Clip { samples: Vec::new() };
    }
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let thr = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)] - 25.0;
    match (db.iter().position(|v| *v > thr), db.iter().rposition(|v| *v > thr)) {
        (Some(f), Some(l)) => {
            let a = (f * hop).saturating_sub(SR as usize / 25);
            let b = ((l + 1) * hop + SR as usize / 25).min(c.samples.len());
            Clip { samples: c.samples[a..b].to_vec() }
        }
        _ => Clip { samples: Vec::new() },
    }
}

/// Scale to a fixed RMS so quiet phone recordings and the narrator's clips meet the features alike.
pub fn normalize(c: &Clip) -> Clip {
    let rms = (c.samples.iter().map(|v| v * v).sum::<f32>() / c.samples.len().max(1) as f32).sqrt();
    let g = if rms > 1e-6 { 0.05 / rms } else { 1.0 };
    Clip { samples: c.samples.iter().map(|v| v * g).collect() }
}

pub fn write_wav(path: &Path, c: &Clip) -> Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: SR, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    for s in &c.samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

pub fn abs(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}
