use crate::caption_track::{Scene, Track, Word};
use crate::{
    child,
    project::{self, Project},
    review::NarrationInputs,
};
use anyhow::{Context, Result, ensure};
use rw_pronounce::dict::{self, Dictionary};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{Seek, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

#[derive(Serialize)]
struct Group {
    text: String,
    lexical: Vec<String>,
}

fn groups(text: &str, dictionary: Option<&Dictionary>) -> Result<Vec<Group>> {
    let mut result: Vec<Group> = Vec::new();
    let mut prefix = String::new();
    let mut push = |display: &str, speech: &str| {
        let lexical = speech
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '\'' | '’'))
            .map(|s| s.trim_matches(['\'', '’']).replace('’', "'").to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if lexical.is_empty() {
            if let Some(last) = result.last_mut() {
                last.text.push_str(display);
            } else {
                prefix.push_str(display);
            }
        } else {
            let mut text = std::mem::take(&mut prefix);
            text.push_str(display);
            result.push(Group { text, lexical });
        }
    };
    if let Some(dictionary) = dictionary {
        let spoken = dict::apply(text, dictionary);
        let mut previous = 0;
        for span in spoken.spans {
            for word in spoken.text[previous..span.start].split_whitespace() {
                push(word, word);
            }
            push(&span.original, &span.spoken);
            previous = span.end;
        }
        for word in spoken.text[previous..].split_whitespace() {
            push(word, word);
        }
    } else {
        for word in text.split_whitespace() {
            push(word, word);
        }
    }
    ensure!(!result.is_empty(), "caption line has no spoken words");
    Ok(result)
}

#[derive(Serialize)]
struct Line {
    scene: String,
    number: usize,
    wav: PathBuf,
    groups: Vec<Group>,
    #[serde(skip)]
    start_ms: u64,
    #[serde(skip)]
    end_ms: u64,
}

#[derive(Deserialize)]
struct Alignment {
    model: String,
    lines: Vec<AlignedLine>,
}

#[derive(Deserialize)]
struct AlignedLine {
    words: Vec<Word>,
}

fn align(request: &Path) -> Result<Alignment> {
    let mut system = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    ensure!(
        len > 0 && len < system.len(),
        "cannot locate Windows System32"
    );
    let host = PathBuf::from(OsString::from_wide(&system[..len]))
        .join("WindowsPowerShell/v1.0/powershell.exe");
    let output = child::hidden(&host)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("align-captions.ps1"),
        ])
        .env("RW_CAPTIONS_REQUEST", request)
        .output()
        .context("starting the Windows desktop speech aligner")?;
    ensure!(
        output.status.success(),
        "caption alignment failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout).context("invalid caption alignment result")
}

// Ming emits 48 kHz, mono, 24-bit PCM. Feed the desktop recognizer a bounded,
// 16 kHz mono clip for precisely this sentence; it never listens to a microphone.
fn clip(reader: &mut hound::WavReader<File>, from: f64, to: f64, path: &Path) -> Result<()> {
    let spec = reader.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 48_000
            && spec.sample_format == hound::SampleFormat::Int
            && matches!(spec.bits_per_sample, 16 | 24),
        "captions require mono 48 kHz narrator PCM"
    );
    let first = (from * 48_000.0).round() as u32;
    let end = ((to * 48_000.0).round() as u32).min(reader.duration());
    ensure!(
        end > first && to * 48_000.0 <= f64::from(reader.duration()) + 6.0,
        "sentence lies outside narration WAV"
    );
    reader.seek(first)?;
    let target = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut dest = hound::WavWriter::create(path, target)?;
    let mut sum = 0i32;
    for (i, sample) in reader
        .samples::<i32>()
        .take((end - first) as usize)
        .enumerate()
    {
        sum += sample? >> (spec.bits_per_sample - 16);
        if i % 3 == 2 {
            dest.write_sample((sum / 3) as i16)?;
            sum = 0;
        }
    }
    for _ in 0..8000 {
        dest.write_sample(0i16)?;
    }
    dest.finalize()?;
    Ok(())
}

fn seconds(value: &Value) -> Result<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .context("invalid narration timestamp")
}
fn ms(value: f64) -> u64 {
    (value * 1000.0).round() as u64
}

pub fn generate(p: &mut Project, settings: &NarrationInputs, export: bool) -> Result<Value> {
    let started = std::time::Instant::now();
    if let Ok(track) = current_track(p, Some(settings)) {
        let exports_current = if export {
            ["srt", "vtt"]
                .iter()
                .all(|ext| check_export(p, &track, ext).is_ok())
        } else {
            track.exports.is_empty()
        };
        if exports_current {
            let mut report = p.state.stages["captions"].report.clone();
            report["reused"] = json!(true);
            return Ok(report);
        }
    }
    let script_file = p.dir.join("script.json");
    let timeline_file = p.dir.join("voice/timeline.json");
    let (_script_pin, script_sha256) = project::pin_hashed(&script_file)?;
    let script = project::read(&script_file)?;
    let layered = script["version"] == 2;
    crate::scenes::validate_project_script(p, &script)?;
    let has_voice = !layered
        || script["scenes"]
            .as_array()
            .context("Missing scenes.")?
            .iter()
            .any(|s| s["timing"]["kind"] == "narration");
    let source = has_voice
        .then(|| project::pin_hashed(&timeline_file))
        .transpose()?;
    let (timeline, timeline_sha256) = if layered {
        let schedule = crate::timeline::schedule(&p.dir, &script)?;
        (caption_clock(&schedule)?, project::digest(&schedule)?)
    } else {
        (
            project::read(&timeline_file)?,
            source.as_ref().unwrap().1.clone(),
        )
    };
    let scenes = script["scenes"]
        .as_array()
        .context("missing script scenes")?;
    let times = timeline["scenes"]
        .as_array()
        .context("missing voice scenes")?;
    ensure!(
        scenes.len() == times.len(),
        "run narration again; scene count changed"
    );
    let voice = has_voice
        .then(|| {
            p.state
                .stages
                .get("voice")
                .filter(|s| s.status == "done")
                .context("finish narration before aligning captions")
        })
        .transpose()?;
    ensure!(
        !has_voice
            || p.state
                .voice_settings_sha256
                .as_ref()
                .map_or_else(|| settings.is_default(), |old| old == &settings.sha256),
        "run narration again; pronunciation or takes changed"
    );
    let picks = voice
        .map(|v| {
            v.report["picks"]
                .as_array()
                .context("run narration again to record the selected text")
        })
        .transpose()?;
    if layered && let Some(voice) = voice {
        ensure!(
            voice.report["narrated_script_sha256"]
                == crate::review::narrated_script_sha256(&script)?,
            "Narration lines changed. Make the film again before aligning captions."
        );
    }
    let scratch = tempfile::tempdir()?;
    let mut lines = Vec::new();
    let mut output_scenes = Vec::new();
    let mut audio_sha256 = BTreeMap::new();
    let mut wav_pins = Vec::new();
    let mut previous_end = 0.0;
    for (scene, timing) in scenes.iter().zip(times) {
        let id = scene["id"].as_str().context("missing scene id")?;
        ensure!(
            timing["id"] == id,
            "run narration again; the scene order changed"
        );
        let start = seconds(&timing["start"])?;
        let end = seconds(&timing["end"])?;
        ensure!(
            (start - previous_end).abs() <= 0.0002 && end > start,
            "invalid voice timeline in scene {id}"
        );
        output_scenes.push(Scene {
            id: id.into(),
            start_ms: ms(start),
            sentences: Vec::new(),
        });
        previous_end = end;
        if layered && scene["timing"]["kind"] != "narration" {
            continue;
        }
        ensure!(
            end - start <= 1800.0,
            "invalid voice timeline in scene {id}"
        );
        let (mut file, hash) =
            project::pin_hashed(&p.dir.join("voice/scenes").join(format!("{id}.wav")))?;
        file.rewind()?;
        let mut wav = hound::WavReader::new(file)?;
        let sentences = scene["narration"].as_array().context("missing narration")?;
        let ranges = timing["sentences"]
            .as_array()
            .context("missing sentence timing")?;
        ensure!(
            sentences.len() == ranges.len(),
            "run narration again; sentence count changed in scene {id}"
        );
        let mut prev = start;
        for (i, (text, range)) in sentences.iter().zip(ranges).enumerate() {
            let number = i + 1;
            let pick = picks
                .and_then(|p| p.get(lines.len()))
                .context("missing selected take")?;
            ensure!(
                pick["scene"] == id && pick["sentence"] == number && &pick["text"] == text,
                "run narration again; scene {id}, sentence {number} changed"
            );
            let (from, to) = (seconds(&range["start"])?, seconds(&range["end"])?);
            ensure!(
                from >= prev && to > from && to <= end,
                "invalid sentence timing in {id}"
            );
            let path = scratch.path().join(format!("{}.wav", lines.len()));
            clip(&mut wav, from - start, to - start, &path)?;
            lines.push(Line {
                scene: id.into(),
                number,
                wav: path,
                groups: groups(
                    text.as_str().context("invalid narration")?,
                    settings.dictionary.as_ref(),
                )?,
                start_ms: ms(from - start),
                end_ms: ms(to - start),
            });
            prev = to;
        }
        wav_pins.push(wav.into_inner());
        audio_sha256.insert(id.to_owned(), hash);
    }
    if let (Some(voice), Some((_, voice_sha))) = (voice, &source) {
        ensure!(
            voice.outputs == project::digest(&json!([voice_sha, audio_sha256]))?,
            "voice audio or timing changed; run narration again"
        );
    }
    let aligned = if lines.is_empty() {
        Alignment {
            model: "no_narration".into(),
            lines: Vec::new(),
        }
    } else {
        let request = scratch.path().join("request.json");
        serde_json::to_writer(File::create_new(&request)?, &json!({"lines":lines}))?;
        align(&request)?
    };
    ensure!(
        aligned.lines.len() == lines.len(),
        "aligner omitted a sentence"
    );
    let mut aligned_lines = lines.iter().zip(aligned.lines).peekable();
    for scene in &mut output_scenes {
        while aligned_lines
            .peek()
            .is_some_and(|(line, _)| line.scene == scene.id)
        {
            let (line, mut result) = aligned_lines.next().unwrap();
            ensure!(
                line.groups.len() == result.words.len(),
                "aligner omitted a word"
            );
            let mut previous = line.start_ms;
            for (group, word) in line.groups.iter().zip(&mut result.words) {
                word.start_ms = line
                    .start_ms
                    .checked_add(word.start_ms)
                    .context("invalid word time")?;
                word.end_ms = line
                    .start_ms
                    .checked_add(word.end_ms)
                    .context("invalid word time")?;
                ensure!(
                    word.text == group.text
                        && word.start_ms >= previous
                        && word.end_ms > word.start_ms
                        && word.end_ms <= line.end_ms + 30,
                    "invalid word alignment in scene {}, sentence {}",
                    line.scene,
                    line.number
                );
                word.end_ms = word.end_ms.min(line.end_ms);
                ensure!(
                    word.end_ms > word.start_ms,
                    "word falls outside the voiced sentence"
                );
                previous = word.end_ms;
            }
            scene.sentences.push(result.words);
        }
    }
    let mut track = Track {
        format: if layered { 2 } else { 1 },
        aligner: if has_voice {
            format!("windows-desktop/{}", aligned.model)
        } else {
            "no_narration".into()
        },
        script_sha256,
        timeline_sha256,
        audio_sha256,
        exports: BTreeMap::new(),
        scenes: output_scenes,
    };
    let out = p.dir.join("out");
    if export {
        for (name, vtt) in [("captions.srt", false), ("captions.vtt", true)] {
            let body = subtitles(&track, vtt);
            let mut tmp = tempfile::NamedTempFile::new_in(&out)?;
            tmp.write_all(body.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist(out.join(name))?;
            track
                .exports
                .insert(name.into(), hex::encode(Sha256::digest(body.as_bytes())));
        }
    }
    project::write(&out.join("captions.json"), &track)?;
    let report = json!({"ok":true,"stage":"captions","aligner":track.aligner,"track":"out/captions.json","exports":track.exports,
        "scenes":track.scenes.len(),"sentences":lines.len()});
    p.complete(
        "captions",
        project::digest(&json!([
            track.script_sha256,
            track.timeline_sha256,
            track.audio_sha256,
            export
        ]))?,
        project::project_hash(&out.join("captions.json"))?,
        started.elapsed().as_secs_f64(),
        report.clone(),
    )?;
    Ok(report)
}

fn clock(ms: u64, vtt: bool) -> String {
    let frac = if vtt { '.' } else { ',' };
    format!(
        "{:02}:{:02}:{:02}{frac}{:03}",
        ms / 3600000,
        (ms / 60000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

fn subtitles(track: &Track, vtt: bool) -> String {
    use std::fmt::Write;
    let mut body = if vtt {
        "WEBVTT\n\n".into()
    } else {
        String::new()
    };
    let mut number = 0;
    for scene in &track.scenes {
        for cue in scene.cues() {
            number += 1;
            let text = cue
                .text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            writeln!(
                body,
                "{number}\n{} --> {}\n{text}\n",
                clock(scene.start_ms + cue.start_ms, vtt),
                clock(scene.start_ms + cue.end_ms, vtt)
            )
            .unwrap();
        }
    }
    body
}

// The caller holds the project's lock and output directories for this entire read.
fn current_track(p: &Project, settings: Option<&NarrationInputs>) -> Result<Track> {
    let receipt = p.dir.join("out/captions.json");
    let (mut pin, sha) = project::pin_hashed(&receipt)?;
    ensure!(
        p.state
            .stages
            .get("captions")
            .is_some_and(|stage| stage.status == "done" && stage.outputs == sha),
        "captions have not been exported for this film"
    );
    pin.rewind()?;
    let track: Track = serde_json::from_reader(pin)?;
    let script_file = p.dir.join("script.json");
    ensure!(
        track.script_sha256 == project::project_hash(&script_file)?,
        "caption export is stale"
    );
    let script = if track.format == 2 {
        project::read(&script_file)?
    } else {
        Value::Null
    };
    let voice_file = p.dir.join("voice/timeline.json");
    let source = if track.format == 2 {
        let schedule = crate::timeline::schedule(&p.dir, &script)?;
        ensure!(
            track.timeline_sha256 == project::digest(&schedule)?,
            "caption timeline changed"
        );
        if schedule["scenes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["narration"].is_null())
        {
            ensure!(track.audio_sha256.is_empty(), "unexpected caption audio");
            return Ok(track);
        }
        project::project_hash(&voice_file)?
    } else {
        ensure!(
            track.format == 1 && track.timeline_sha256 == project::project_hash(&voice_file)?,
            "caption export is stale"
        );
        track.timeline_sha256.clone()
    };
    let current;
    let settings = match settings {
        Some(settings) => settings,
        None => {
            current = NarrationInputs::for_script(p, &script)?;
            &current
        }
    };

    ensure!(
        p.state
            .voice_settings_sha256
            .as_ref()
            .map_or_else(|| settings.is_default(), |old| old == &settings.sha256),
        "narration choices changed; align captions again"
    );
    for (id, expected) in &track.audio_sha256 {
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "invalid scene id"
        );
        let hash = project::project_hash(&p.dir.join("voice/scenes").join(format!("{id}.wav")))?;
        ensure!(&hash == expected, "narration changed; align captions again");
    }
    let voice = p
        .state
        .stages
        .get("voice")
        .filter(|s| s.status == "done")
        .context("narration is unfinished")?;
    if track.format == 2 {
        ensure!(
            voice.report["narrated_script_sha256"]
                == crate::review::narrated_script_sha256(&script)?,
            "Caption narration lines changed."
        );
    }
    ensure!(
        voice.outputs == project::digest(&json!([source, track.audio_sha256]))?,
        "caption voice revision is stale"
    );
    Ok(track)
}

fn check_export(p: &Project, track: &Track, extension: &str) -> Result<Value> {
    let name = format!("captions.{extension}");
    let expected = track
        .exports
        .get(&name)
        .context("export subtitles before attaching them")?;
    let path = format!("out/{name}");
    ensure!(
        expected == &project::project_hash(&p.dir.join(&path))?,
        "caption export bytes changed"
    );
    Ok(json!({"path":path,"sha256":expected}))
}

/// Validate the selected file against the current script, selected takes, timings and WAVs.
pub fn verified_export(p: &Project, extension: &str) -> Result<Value> {
    ensure!(matches!(extension, "srt" | "vtt"), "expected srt or vtt");
    let _outputs = p.outputs()?;
    check_export(p, &current_track(p, None)?, extension)
}

/// Adapt the sample schedule to the alignment loop's absolute timestamps. Cues
/// remain local to their own scene until the subtitle writer adds its offset.
fn caption_clock(schedule: &Value) -> Result<Value> {
    let mut scenes = Vec::new();
    for span in schedule["scenes"]
        .as_array()
        .context("Missing caption schedule.")?
    {
        let start = span["start_sample"]
            .as_u64()
            .context("Missing scene start.")?;
        let end = span["end_sample"].as_u64().context("Missing scene end.")?;
        let clock = |n: u64| n as f64 / 48_000.;
        let mut lines = Vec::new();
        for line in span["narration"]["lines"].as_array().into_iter().flatten() {
            lines.push(json!({"start":clock(start + line["start_sample"].as_u64().context("Missing line start.")?),
                "end":clock(start + line["end_sample"].as_u64().context("Missing line end.")?)}));
        }
        scenes
            .push(json!({"id":span["id"],"start":clock(start),"end":clock(end),"sentences":lines}));
    }
    Ok(json!({"scenes":scenes}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_captions_export_an_empty_track_without_opening_a_voice_stage() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut p = Project::open(fixture.path())?;
        let mut dirs = p.outputs()?;
        dirs.prepare_render()?;
        let script = json!({"version":2,"title":"Quiet","scenes":[{"id":"one",
            "timing":{"kind":"silent","duration_ms":220},"layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#000000"}]}]});
        project::write(&p.dir.join("script.json"), &script)?;
        let settings = NarrationInputs::for_script(&p, &script)?;
        let report = generate(&mut p, &settings, true)?;
        assert_eq!(report["sentences"], 0);
        assert_eq!(
            std::fs::read_to_string(p.dir.join("out/captions.vtt"))?,
            "WEBVTT\n\n"
        );
        assert_eq!(verified_export(&p, "srt")?["path"], "out/captions.srt");
        assert!(generate(&mut p, &settings, true)?["reused"] == true);
        assert!(!p.dir.join("voice/timeline.json").exists());
        Ok(())
    }

    #[test]
    fn composition_caption_clock_offsets_narration_past_live_and_silent_spans() -> Result<()> {
        let schedule = json!({"scenes":[
            {"id":"live","start_sample":0,"end_sample":48000,"narration":null},
            {"id":"hold","start_sample":48000,"end_sample":72000,"narration":null},
            {"id":"talk","start_sample":72000,"end_sample":120000,"narration":{"lines":[{"id":"one","start_sample":2400,"end_sample":36000}]}}]});
        let clock = caption_clock(&schedule)?;
        assert_eq!(clock["scenes"][0]["sentences"], json!([]));
        assert_eq!(
            clock["scenes"][2]["sentences"][0],
            json!({"start":1.55,"end":2.25})
        );
        Ok(())
    }

    #[test]
    fn post_attachments_require_current_export_and_narration() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut p = Project::open(fixture.path())?;
        let mut dirs = p.outputs()?;
        dirs.prepare_render()?;
        let audio = p.dir.join("voice/scenes/intro.wav");
        let script = p.dir.join("script.json");
        let timing = p.dir.join("voice/timeline.json");
        let export = p.dir.join("out/captions.vtt");
        std::fs::write(&script, "script")?;
        std::fs::write(&timing, "timing")?;
        std::fs::write(&audio, "audio")?;
        std::fs::write(&export, "WEBVTT")?;
        let track = Track {
            format: 1,
            aligner: "fixture".into(),
            script_sha256: project::file_hash(&script)?,
            timeline_sha256: project::file_hash(&timing)?,
            audio_sha256: BTreeMap::from([("intro".into(), project::file_hash(&audio)?)]),
            exports: BTreeMap::from([("captions.vtt".into(), project::file_hash(&export)?)]),
            scenes: vec![],
        };
        let receipt = p.dir.join("out/captions.json");
        project::write(&receipt, &track)?;
        p.complete(
            "voice",
            String::new(),
            project::digest(&json!([track.timeline_sha256, track.audio_sha256]))?,
            0.0,
            json!({}),
        )?;
        p.complete(
            "captions",
            String::new(),
            project::file_hash(&receipt)?,
            0.0,
            json!({}),
        )?;
        assert_eq!(verified_export(&p, "vtt")?["path"], "out/captions.vtt");
        assert!(verified_export(&p, "srt").is_err());
        std::fs::write(&audio, "new take")?;
        assert!(verified_export(&p, "vtt").is_err());
        std::fs::write(&audio, "audio")?;
        std::fs::write(&export, "modified")?;
        assert!(verified_export(&p, "vtt").is_err());
        Ok(())
    }
}
