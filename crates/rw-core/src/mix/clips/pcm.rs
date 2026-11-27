//! Render unmastered stereo PCM in project-sample coordinates. Each group has at most 16
//! stems. Summing their lossless files never clips or normalizes an intermediate result.
use super::{Mix, Override, Plan, Stem};
use anyhow::{Context, Result, ensure};
use rw_agents::scene_v2::{easing, frame_layer};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    process::Stdio,
};

type Stereo = [f32; 2];
const RATE: u64 = 48_000;
const HOP: usize = 480;
const SEARCH: usize = 240;

fn offset(frame: u64) -> Result<u64> {
    frame.checked_mul(8).context("Clip soundtrack is too long.")
}

fn read_pcm(file: &mut File, start: u64, frames: usize) -> Result<Vec<Stereo>> {
    file.seek(SeekFrom::Start(offset(start)?))?;
    let mut raw = vec![0; frames * 8];
    file.read_exact(&mut raw)?;
    Ok(raw
        .chunks_exact(8)
        .map(|s| {
            [
                f32::from_le_bytes(s[..4].try_into().unwrap()),
                f32::from_le_bytes(s[4..].try_into().unwrap()),
            ]
        })
        .collect())
}

fn add(file: &mut File, start: u64, samples: &[Stereo]) -> Result<()> {
    let existing = read_pcm(file, start, samples.len())?;
    let mut raw = Vec::with_capacity(samples.len() * 8);
    for (a, b) in existing.iter().zip(samples) {
        for channel in 0..2 {
            let v = a[channel] + b[channel];
            ensure!(
                v.is_finite(),
                "The decoded soundtrack contains a non-finite sample."
            );
            raw.extend_from_slice(&v.to_le_bytes());
        }
    }
    file.seek(SeekFrom::Start(offset(start)?))?;
    file.write_all(&raw)?;
    Ok(())
}

struct Decoded {
    id: String,
    file: File,
    start: i64,
    end: i64,
    requested_end: i64,
}

fn source(
    plan: &Plan,
    ffmpeg: &Path,
    cache: &Path,
    id: &str,
    start: i64,
    end: i64,
) -> Result<Decoded> {
    ensure!(0 <= start && start < end, "Invalid clip sample range.");
    let input = plan
        .input_paths
        .get(id)
        .with_context(|| format!("Clip {id} has no indexed audio stream. Re-index the project."))?;
    let path = cache.join(format!("{id}-{start}-{end}.pcm"));
    if !path.try_exists()? {
        let out = File::create_new(&path)?;
        // Seek with decoder preroll and preserve container-relative timestamps.
        // Resample on the original 48 kHz clock before trimming at exact sample
        // positions, so the origin of every PCM file is known even after a seek.
        let seek = start.saturating_sub(RATE as i64).max(0);
        let mut decoder = crate::assets::picture_decoder(ffmpeg, input, seek as f64 / 48.)?;
        let filter = format!(
            "aresample=48000:async=1:first_pts={start},atrim=start_pts={start}:end_pts={end},asetpts=PTS-STARTPTS"
        );
        let result = decoder
            .args([
                "-map",
                "0:a:0",
                "-vn",
                "-sn",
                "-dn",
                "-af",
                &filter,
                "-ac",
                "2",
                "-ar",
                "48000",
                "-c:a",
                "pcm_f32le",
                "-f",
                "f32le",
                "pipe:1",
            ])
            .stdout(Stdio::from(out))
            .output()?;
        ensure!(
            result.status.success(),
            "Could not decode indexed clip {id}: {}",
            String::from_utf8_lossy(&result.stderr)
                .chars()
                .take(400)
                .collect::<String>()
        );
    }
    let file = File::open(path)?;
    let bytes = file.metadata()?.len();
    ensure!(
        bytes % 8 == 0 && bytes / 8 <= (end - start) as u64,
        "Clip {id} produced an invalid stereo sample range."
    );
    Ok(Decoded {
        id: id.into(),
        file,
        start,
        end: start + (bytes / 8) as i64,
        requested_end: end,
    })
}

struct Window {
    from: i64,
    data: Vec<Stereo>,
}
impl Window {
    fn at(&self, t: i64) -> Stereo {
        usize::try_from(t - self.from)
            .ok()
            .and_then(|i| self.data.get(i))
            .copied()
            .unwrap_or([0.; 2])
    }
}

/// Match the incoming grain to the preceding overlap. This varies tempo without changing
/// pitch. The integrated visual playback clock remains the center of the bounded search.
fn phase(window: &Window, nominal: i64, low: i64, high: i64, tail: &[Stereo]) -> i64 {
    let lo = (nominal - SEARCH as i64).max(low);
    let hi = (nominal + SEARCH as i64).min(high - 1);
    if tail.is_empty() || lo >= hi {
        return nominal;
    }
    let ref_power: f64 = tail
        .iter()
        .step_by(8)
        .map(|v| f64::from(v[0]).powi(2) + f64::from(v[1]).powi(2))
        .sum();
    if ref_power < 1e-14 {
        return nominal;
    }
    let score = |pos: i64| {
        let (mut cross, mut energy) = (0., 0.);
        for i in (0..tail.len()).step_by(8) {
            let x = window.at(pos + i as i64);
            for ch in 0..2 {
                cross += f64::from(tail[i][ch]) * f64::from(x[ch]);
                energy += f64::from(x[ch]).powi(2);
            }
        }
        cross / (ref_power * energy).sqrt().max(1e-16)
            - 0.002 * (pos - nominal).unsigned_abs() as f64 / SEARCH as f64
    };
    let mut best = nominal;
    let mut value = score(best);
    for candidate in (lo..=hi).step_by(8) {
        let test = score(candidate);
        if test > value {
            value = test;
            best = candidate;
        }
    }
    let center = best;
    for candidate in (center - 7).max(lo)..=(center + 7).min(hi) {
        let test = score(candidate);
        if test > value {
            value = test;
            best = candidate;
        }
    }
    best
}

fn bus_gain(ctl: Option<&Override>, seconds: f64) -> f64 {
    let Some(ctl) = ctl else { return 1. };
    let keys = &ctl.keyframes;
    let i = keys.partition_point(|k| k.seconds <= seconds);
    let (a, start) = i
        .checked_sub(1)
        .and_then(|i| keys.get(i))
        .map_or((ctl.gain, 0.), |k| (k.gain, k.seconds));
    keys.get(i).map_or(a, |b| {
        a + (b.gain - a) * (seconds - start) / (b.seconds - start)
    })
}

fn layer_gain(keys: Option<&[Value]>, fallback: f64, t: f64, ease: &Value) -> f64 {
    let Some(keys) = keys.filter(|k| !k.is_empty()) else {
        return fallback;
    };
    let i = keys.partition_point(|k| k["at_ms"].as_f64().unwrap_or(0.) <= t);
    let a = &keys[i.saturating_sub(1)];
    let left = a["value"].as_f64().unwrap_or(fallback);
    let Some(b) = keys.get(i).filter(|_| i > 0) else {
        return left;
    };
    let start = a["at_ms"].as_f64().unwrap_or(0.);
    let end = b["at_ms"].as_f64().unwrap_or(start);
    let progress = easing(b.get("ease").unwrap_or(ease), (t - start) / (end - start));
    (left + (b["value"].as_f64().unwrap_or(left) - left) * progress).clamp(0., 4.)
}

fn pan([l, r]: Stereo, p: f32) -> Stereo {
    if p > 0. {
        [(1. - p) * l, (p * l + r) / (1. + p)]
    } else if p < 0. {
        [(l - p * r) / (1. - p), (1. + p) * r]
    } else {
        [l, r]
    }
}

fn ms(samples: u64) -> f64 {
    samples as f64 / 48.
}

struct Playback<'a> {
    plan: &'a Plan,
    ffmpeg: &'a Path,
    cache: &'a Path,
}

impl Playback<'_> {
    fn stem(&self, stem: &Stem, ctl: Option<&Override>, batch: &mut File) -> Result<(u64, u64)> {
        let record = &self.plan.schedule["scenes"][stem.scene];
        let scene_start = record["start_sample"]
            .as_u64()
            .context("Missing scene start.")?;
        let duration = record["end_sample"]
            .as_u64()
            .context("Missing scene end.")?
            - scene_start;
        let layer = &stem.layer;
        let start = (layer["start_ms"].as_f64().unwrap_or(0.) * 48.).round() as u64;
        let end = (layer["end_ms"].as_f64().unwrap_or(ms(duration)) * 48.).round() as u64;
        ensure!(
            start < end && end <= duration,
            "Clip {} falls outside its scene.",
            stem.id
        );
        let mut cuts = BTreeSet::from([start, end]);
        let mut gain_keys = None;
        for track in layer["keyframes"].as_array().into_iter().flatten() {
            let keys = track["keys"].as_array().context("Clip track needs keys.")?;
            if track["property"] == "/audio/gain" {
                gain_keys = Some(keys.as_slice());
            }
            for key in keys {
                let at = start
                    .saturating_add((key["at_ms"].as_f64().unwrap_or(0.) * 48.).round() as u64);
                if at > start && at < end {
                    cuts.insert(at);
                }
            }
        }
        let sample = |index: u64| {
            frame_layer(
                &Value::Null,
                layer,
                Some(&self.plan.style),
                ms(index),
                ms(duration),
            )
            .with_context(|| format!("Cannot sample clip {}.", stem.id))
        };
        let mut decoded: Option<Decoded> = None;
        let mut tail = Vec::<Stereo>::new();
        let mut previous_trim = None;
        let mut at = start;
        for boundary in cuts.into_iter().skip(1) {
            let last_source = (sample(boundary - 1)?.1 * 48.).round() as i64;
            while at < boundary {
                let n = (boundary - at).min(HOP as u64) as usize;
                let (state, source_ms) = sample(at)?;
                if state["audio"]["enabled"] != true {
                    tail.clear();
                    at += n as u64;
                    continue;
                }
                let id = state["asset"].as_str().context("Missing clip source id.")?;
                let trim = (
                    state["in_ms"].as_f64().context("Missing clip in-point.")?,
                    state["out_ms"]
                        .as_f64()
                        .context("Missing clip out-point.")?,
                );
                let low = (trim.0 * 48.).round() as i64;
                let limit = (trim.1 * 48.).round() as i64;
                let nominal = (source_ms * 48.).round() as i64;
                if nominal >= limit {
                    tail.clear();
                    at += n as u64;
                    continue;
                }
                let from = (nominal - SEARCH as i64).max(low);
                let needed = nominal.saturating_add((2 * HOP + SEARCH) as i64).min(limit);
                if decoded
                    .as_ref()
                    .is_none_or(|d| d.id != id || from < d.start || needed > d.requested_end)
                {
                    if decoded.as_ref().is_none_or(|d| d.id != id) {
                        tail.clear();
                    }
                    // Each decoded range follows this stem's actual playback clock.
                    // A short excerpt near the end of a long clip never spools
                    // the unused prefix, other stems' trims, or gaps between switches.
                    let until = last_source
                        .max(nominal)
                        .saturating_add((2 * HOP + SEARCH) as i64)
                        .min(limit)
                        .min(from.saturating_add(8 * RATE as i64));
                    decoded = Some(source(self.plan, self.ffmpeg, self.cache, id, from, until)?);
                }
                if previous_trim != Some(trim) {
                    tail.clear();
                    previous_trim = Some(trim);
                }
                let raw = decoded.as_mut().unwrap();
                let high = limit.min(raw.end);
                if nominal >= high {
                    tail.clear();
                    at += n as u64;
                    continue;
                }
                let mut count = n;
                if (sample(at + n as u64 - 1)?.1 * 48.).round() as i64 >= high {
                    // The last block can straddle a trimmed source end. Find its first
                    // silent sample on the same integrated clock used by the compositor.
                    let (mut l, mut h) = (0, n);
                    while l < h {
                        let mid = (l + h) / 2;
                        if (sample(at + mid as u64)?.1 * 48.).round() as i64 >= high {
                            h = mid;
                        } else {
                            l = mid + 1;
                        }
                    }
                    count = l;
                }
                let to = (nominal + (2 * HOP + SEARCH) as i64).min(high);
                let data = read_pcm(
                    &mut raw.file,
                    (from - raw.start) as u64,
                    (to - from) as usize,
                )?;
                let window = Window { from, data };
                let unity = state["speed"].as_f64() == Some(1.)
                    && layer["keyframes"]
                        .as_array()
                        .is_none_or(|tracks| tracks.iter().all(|t| t["property"] != "/speed"));
                let pos = if unity {
                    nominal
                } else {
                    phase(&window, nominal, low, high, &tail)
                };
                let mut samples = Vec::with_capacity(count);
                for i in 0..count {
                    let mut x = window.at(pos + i as i64);
                    if !unity && let Some(prev) = tail.get(i) {
                        let alpha = (i + 1) as f32 / (count.min(tail.len()) + 1) as f32;
                        for ch in 0..2 {
                            x[ch] = prev[ch] + alpha * (x[ch] - prev[ch]);
                        }
                    }
                    let local = at - start + i as u64;
                    let gain = layer_gain(
                        gain_keys,
                        state["audio"]["gain"].as_f64().unwrap_or(1.),
                        ms(local),
                        &self.plan.style["motion"]["ease"],
                    ) * bus_gain(ctl, local as f64 / RATE as f64);
                    let channels = pan(x, ctl.map_or(0., |c| c.pan as f32));
                    samples.push(channels.map(|c| c * gain as f32));
                }
                add(batch, scene_start + at, &samples)?;
                tail.clear();
                if !unity && count == n {
                    tail.extend((0..HOP).map(|i| window.at(pos + (n + i) as i64)));
                }
                at += n as u64;
            }
        }
        Ok((scene_start + start, scene_start + end))
    }
}

pub(super) fn render(
    plan: &Plan,
    ffmpeg: &Path,
    scratch: &Path,
    mix: &Mix,
) -> Result<tempfile::NamedTempFile> {
    let _tool = crate::dirs::pin_sidecar(ffmpeg, "FFmpeg")?;
    let scratch = tempfile::tempdir_in(scratch)?;
    let playback = Playback {
        plan,
        ffmpeg,
        cache: scratch.path(),
    };
    let total = plan.schedule["duration_samples"]
        .as_u64()
        .context("Missing composition duration.")?;
    let mut output = tempfile::NamedTempFile::new_in(
        scratch.path().parent().context("Missing mix directory.")?,
    )?;
    output.as_file().set_len(offset(total)?)?;
    let solo = plan.solo(mix);
    let controls: HashMap<_, _> = mix.clips().map(|c| (c.clip_id.as_str(), c)).collect();
    for stems in plan.stems.chunks(16) {
        let mut batch = tempfile::tempfile_in(scratch.path())?;
        batch.set_len(offset(total)?)?;
        let mut intervals = Vec::<(u64, u64)>::new();
        for stem in stems {
            let ctl = controls.get(stem.id.as_str()).copied();
            if ctl.is_some_and(|c| c.mute) || solo && ctl.is_none_or(|c| !c.solo) {
                continue;
            }
            intervals.push(playback.stem(stem, ctl, &mut batch)?);
        }
        intervals.sort_unstable();
        let mut processed = 0;
        for (start, end) in intervals {
            let mut pos = start.max(processed);
            while pos < end {
                let n = (end - pos).min(8192) as usize;
                let pcm = read_pcm(&mut batch, pos, n)?;
                add(output.as_file_mut(), pos, &pcm)?;
                pos += n as u64;
            }
            processed = processed.max(end);
        }
    }
    output.flush()?;
    output.rewind()?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn deep_trims_spool_only_played_ranges_on_each_keyed_source() -> Result<()> {
        let exe = std::path::PathBuf::from(
            std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?,
        );
        let scratch = tempfile::tempdir()?;
        let cache = tempfile::tempdir_in(scratch.path())?;
        let mut paths = std::collections::BTreeMap::new();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let value = |sample: u64, sign: i16| -> i16 { ((sample % 8000) as i16 + 200) * sign };
        for (id, sign) in [(&a, 1), (&b, -1)] {
            let path = scratch.path().join(format!("{id}.wav"));
            let mut wav = hound::WavWriter::create(
                &path,
                hound::WavSpec {
                    channels: 2,
                    sample_rate: 48000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?;
            for n in 0..(RATE * 8) {
                let s = value(n, sign);
                wav.write_sample(s)?;
                wav.write_sample(s)?;
            }
            wav.finalize()?;
            paths.insert(id.to_string(), path);
        }
        let stem = Stem {
            id: "span/camera".into(),
            scene: 0,
            layer: json!({"kind":"video","id":"camera","asset":a,"in_ms":6023,"out_ms":7950,
                "audio":{"enabled":true,"gain":1},"keyframes":[
                {"property":"/asset","keys":[{"at_ms":0,"value":a},{"at_ms":50,"value":b}]},
                {"property":"/in_ms","keys":[{"at_ms":0,"value":6023},{"at_ms":50,"value":3051}]}]}),
        };
        let mut plan = Plan {
            stems: Vec::new(),
            schedule: json!({"scenes":[{"start_sample":0,"end_sample":4800}]}),
            identity: Value::Null,
            style: json!({"motion":{"ease":"linear"}}),
            input_paths: paths,
            _sources: Default::default(),
        };
        let mut batch = tempfile::tempfile_in(scratch.path())?;
        batch.set_len(4800 * 8)?;
        let play = Playback {
            plan: &plan,
            ffmpeg: &exe,
            cache: cache.path(),
        };
        play.stem(&stem, None, &mut batch)?;
        let pcm = read_pcm(&mut batch, 0, 4800)?;
        for (start, ms, sign) in [(0, 6023, 1), (2400, 3051, -1)] {
            for n in 0..2400 {
                let expected = f32::from(value(ms * 48 + n as u64, sign)) / 32768.;
                ensure!(
                    (pcm[start + n][0] - expected).abs() < 1e-6,
                    "Incorrect source sample {n} for the trim at {ms} ms."
                );
            }
        }
        let parts = std::fs::read_dir(cache.path())?.collect::<std::io::Result<Vec<_>>>()?;
        ensure!(
            parts.len() == 2
                && parts.iter().all(|p| p
                    .metadata()
                    .is_ok_and(|m| m.len() <= 8 * (2400 + 2 * HOP + SEARCH) as u64)),
            "Decoding spooled unused source prefixes."
        );
        let mut fast = stem;
        fast.layer["speed"] = json!(2);
        plan.stems.push(fast);
        let mut target = tempfile::tempfile_in(scratch.path())?;
        target.set_len(4800 * 8)?;
        Playback {
            plan: &plan,
            ffmpeg: &exe,
            cache: cache.path(),
        }
        .stem(&plan.stems[0], None, &mut target)?;
        Ok(())
    }
}
