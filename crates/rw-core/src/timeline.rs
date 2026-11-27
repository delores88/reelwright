//! Map recorded line times and authored silent/live spans onto one integer sample clock.
use crate::{assets::valid_component, dirs::disk, project};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{ErrorKind, Seek},
    path::Path,
};

const RATE: u64 = 48_000;

fn stamp(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .context("Narration timestamp must be a nonnegative number of seconds.")
}

struct Recordings {
    dir: disk::ProjectDir,
    times: HashMap<String, Value>,
    _timeline: File,
}

impl Recordings {
    fn open(root: &disk::ProjectDir, count: usize) -> Result<Self> {
        let voice = root.sub(Path::new("voice"), false)?;
        let timeline =
            disk::project_regular(&voice.path().join("timeline.json"), false, false, false)?;
        let mut doc: Value =
            serde_json::from_reader(&timeline).context("Read the recorded narration timeline.")?;
        let scenes = doc["scenes"]
            .as_array_mut()
            .context("Narration timeline needs a scene list.")?;
        ensure!(
            scenes.len() == count,
            "The recorded scene count changed. Run narration again."
        );
        let mut times = HashMap::new();
        let mut previous = 0.;
        for scene in scenes.drain(..) {
            let id = scene["id"]
                .as_str()
                .context("Missing narration scene id.")?;
            let start = stamp(&scene["start"])?;
            let end = stamp(&scene["end"])?;
            ensure!(
                start == previous && end > start,
                "Narration timestamps are out of order in scene {id}."
            );
            previous = end;
            let key = id.to_owned();
            ensure!(
                times.insert(key.clone(), scene).is_none(),
                "Duplicate narration scene {key}."
            );
        }
        Ok(Self {
            dir: voice.sub(Path::new("scenes"), false)?,
            _timeline: timeline,
            times,
        })
    }

    fn span(&self, scene: &Value, id: &str) -> Result<(u64, Value)> {
        let time = self
            .times
            .get(id)
            .with_context(|| format!("Missing recording for scene {id}."))?;
        let start = stamp(&time["start"])?;
        let end = stamp(&time["end"])?;
        let name = format!("{id}.wav");
        let (mut file, hash) = project::pin_hashed(&self.dir.path().join(&name))?;
        file.rewind()?;
        let reader = hound::WavReader::new(&mut file).context("Read narration WAV.")?;
        let spec = reader.spec();
        ensure!(
            spec.channels == 1
                && u64::from(spec.sample_rate) == RATE
                && spec.sample_format == hound::SampleFormat::Int
                && matches!(spec.bits_per_sample, 16 | 24),
            "Scene {id} needs mono 48 kHz narrator PCM."
        );
        let samples = u64::from(reader.duration());
        let data_offset = reader.into_inner().stream_position()?;
        ensure!(
            file.metadata()?.len() >= data_offset + samples * u64::from(spec.bits_per_sample / 8),
            "The narration WAV for scene {id} is truncated."
        );
        // The narrator rounds each absolute endpoint independently to 0.0001 seconds.
        // Subtracting two such endpoints can introduce at most 4.8 samples of error.
        ensure!(
            samples > 0 && (((end - start) * RATE as f64).round() - samples as f64).abs() <= 5.,
            "The recorded timeline duration for scene {id} disagrees with its WAV."
        );
        let ids = scene["sentence_ids"]
            .as_array()
            .context("Missing sentence ids.")?;
        let intervals = time["sentences"]
            .as_array()
            .context("Missing recorded line times.")?;
        ensure!(
            !ids.is_empty()
                && ids.len() == intervals.len()
                && scene["narration"]
                    .as_array()
                    .is_some_and(|n| n.len() == ids.len()),
            "Recorded lines do not match scene {id}."
        );
        let mut lines = Vec::new();
        let mut used = HashSet::new();
        let mut previous = start;
        for (id, interval) in ids.iter().zip(intervals) {
            let id = id.as_str().context("Missing line id.")?;
            ensure!(
                used.insert(id.to_ascii_lowercase()),
                "Duplicate line id {id}."
            );
            let from = stamp(&interval["start"])?;
            let to = stamp(&interval["end"])?;
            ensure!(
                from >= previous && to > from && to <= end,
                "Line {id} has overlapping or out-of-scene times."
            );
            previous = to;
            let relative_sample =
                |s: f64| (((s - start) * RATE as f64).round() as u64).min(samples);
            let a = relative_sample(from);
            let b = relative_sample(to);
            ensure!(b > a, "Line {id} is shorter than one sample.");
            lines.push(json!({"id":id,"start_sample":a,"end_sample":b}));
        }
        Ok((
            samples,
            json!({"wav":format!("voice/scenes/{name}"),"sha256":hash,"lines":lines}),
        ))
    }
}

fn missing(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

/// The caller supplies an admitted script and owns publication under the film lock.
pub fn schedule(project: &Path, script: &Value) -> Result<Value> {
    ensure!(
        script["version"] == 2,
        "A layered film is required for a composition schedule."
    );
    let scenes = script["scenes"]
        .as_array()
        .filter(|a| !a.is_empty())
        .context("A film needs scenes.")?;
    let root = disk::ProjectDir::root(project, false)?;
    let read_style = || -> Result<Value> {
        let dir = root.sub(Path::new("design"), false)?;
        project::read(&dir.path().join("style.json"))
    };
    let style = match read_style() {
        Ok(v) => Some(v),
        Err(e) if missing(&e) => None,
        Err(e) => return Err(e),
    };
    let count = scenes
        .iter()
        .filter(|s| s["timing"]["kind"] == "narration")
        .count();
    let recordings = (count > 0)
        .then(|| Recordings::open(&root, count))
        .transpose()?;
    let mut clock = 0u64;
    let mut ordered = Vec::new();
    let mut used = HashSet::new();
    for scene in scenes {
        let id = scene["id"].as_str().context("Missing scene id.")?;
        ensure!(
            valid_component(id)
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && used.insert(id.to_ascii_lowercase()),
            "Choose a safe, unique scene id for {id:?}."
        );
        let timing = &scene["timing"];
        let kind = timing["kind"]
            .as_str()
            .context("Missing scene timing kind.")?;
        let (duration, narration) = match kind {
            "narration" => recordings
                .as_ref()
                .context("Narration timing is unavailable.")?
                .span(scene, id)?,
            "silent" | "live_audio" => {
                let duration = &timing["duration_ms"];
                let ms = duration
                    .as_u64()
                    .or_else(|| {
                        let n = duration.as_f64()?;
                        (n > 0. && n < u64::MAX as f64 && n.fract() == 0.).then_some(n as u64)
                    })
                    .context("Use a whole number of milliseconds for the scene duration.")?;
                ensure!(ms > 0, "Scene {id} needs a positive duration.");
                (
                    ms.checked_mul(RATE / 1000)
                        .context("Scene duration is too large.")?,
                    Value::Null,
                )
            }
            _ => anyhow::bail!("Unknown timing for scene {id}."),
        };
        rw_agents::scene_v2::check_recorded_bounds(
            scene,
            duration,
            style.as_ref(),
            ordered.is_empty(),
        )
        .map_err(|error| anyhow::anyhow!("Scene {id}: {error}"))?;
        let end = clock
            .checked_add(duration)
            .context("Film duration is too large.")?;
        ordered.push(json!({"id":id,"kind":kind,"start_sample":clock,"end_sample":end,"narration":narration}));
        clock = end;
    }
    Ok(json!({"version":2,"sample_rate":RATE,"duration_samples":clock,"scenes":ordered}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scenes() -> Value {
        json!({"version":2,"title":"Sample clock","scenes":[
            {"id":"before","timing":{"kind":"live_audio","duration_ms":11}},
            {"id":"talk","timing":{"kind":"narration"},"sentence_ids":["line"],"narration":["Hello."]},
            {"id":"after","timing":{"kind":"silent","duration_ms":103}}]})
    }

    #[test]
    fn non_narrated_film_never_opens_the_voice_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(tmp.path().join("voice"), b"inaccessible as directory")?;
        let mut script = scenes();
        script["scenes"].as_array_mut().unwrap().remove(1);
        let map = schedule(tmp.path(), &script)?;
        assert_eq!(map["duration_samples"], 5472);
        assert_eq!(map["scenes"][1]["start_sample"], 528);
        assert!(map["scenes"][1]["narration"].is_null());
        Ok(())
    }

    #[test]
    fn mixed_film_preserves_wav_samples_and_rejects_invalid_line_or_layer_bounds() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("voice/scenes");
        fs::create_dir_all(&dir)?;
        let wav = dir.join("talk.wav");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for _ in 0..4801 {
            writer.write_sample(10_i16)?;
        }
        writer.finalize()?;
        let hash = project::project_hash(&wav)?;
        let voice = tmp.path().join("voice/timeline.json");
        let mut timeline = json!({"scenes":[{"id":"talk","start":0,"end":0.1,"sentences":[{"start":0.01,"end":0.09}]}]});
        project::write(&voice, &timeline)?;
        let mut script = scenes();
        let result = schedule(tmp.path(), &script)?;
        assert_eq!(result["scenes"][1]["end_sample"], 528 + 4801);
        assert_eq!(result["scenes"][1]["narration"]["sha256"], hash);
        assert_eq!(
            result["scenes"][1]["narration"]["lines"][0],
            json!({"id":"line","start_sample":480,"end_sample":4320})
        );
        script["scenes"][1]["layers"] = json!([{"id":"late","start_ms":101}]);
        assert!(schedule(tmp.path(), &script).is_err());
        timeline["scenes"][0]["sentences"][0]["end"] = json!(0.12);
        project::write(&voice, &timeline)?;
        assert!(schedule(tmp.path(), &scenes()).is_err());
        Ok(())
    }
}
