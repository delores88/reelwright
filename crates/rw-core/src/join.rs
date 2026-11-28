use crate::child::hidden;
use crate::dirs::disk;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::{Builder, NamedTempFile};

mod helper_picture;
pub use helper_picture::verify_helper_picture;

#[derive(Deserialize)]
struct Timeline {
    duration: f64,
    scenes: Vec<Scene>,
}
#[derive(Deserialize)]
struct Scene {
    id: String,
    start: f64,
    end: f64,
}

const FRAME: f64 = 1.0 / 60.0;
// Allow short padding or verified silence on older WAVs.
const MAX_LEGACY_AUDIO_DRIFT: f64 = 0.1;
pub(crate) const MOVIE_TIMESCALE: u32 = 60_000;

pub fn mux(
    project: &Path,
    ids: &[String],
    ffmpeg: &Path,
    mix: &crate::mix::Prepared,
) -> Result<f64> {
    mux_checked(project, ids, ffmpeg, mix, || Ok(()))
}

pub fn mux_checked(
    project: &Path,
    ids: &[String],
    ffmpeg: &Path,
    mix: &crate::mix::Prepared,
    verify_picture: impl FnOnce() -> Result<()>,
) -> Result<f64> {
    let (result, duration) = encode(project, ids, ffmpeg, mix, true)?;
    verify_picture()?;
    result
        .persist(project.join("out/film.mp4"))
        .context("publishing verified film.mp4")?;
    Ok(duration)
}

/// The revision is the one the music review gate accepts. Keep its narration and
/// selected music files pinned until the verified, audio-only result is published.
pub fn mix_preview(p: &mut crate::project::Project, ffmpeg: &Path) -> Result<serde_json::Value> {
    let mut directories = p.outputs()?;
    directories.prepare_render()?;
    let mut pins = crate::review::Pins::default();
    let (revision, content) = crate::review::snapshot(p, "music", &mut pins)?;
    let rows = content
        .get("schedule")
        .map_or(&content["narration"]["scenes"], |s| &s["scenes"]);
    let ids = rows
        .as_array()
        .context("missing reviewed narration")?
        .iter()
        .map(|s| {
            s.get("id")
                .unwrap_or(&s["scene_id"])
                .as_str()
                .map(str::to_owned)
                .context("missing reviewed scene ID")
        })
        .collect::<Result<Vec<_>>>()?;
    let mix = pins.music.as_ref().context("missing reviewed soundtrack")?;
    let (result, duration) = encode(&p.dir, &ids, ffmpeg, mix, false)?;
    let sha256 = crate::project::file_hash(result.path())?;
    let relative = format!("out/music-preview-{sha256}.m4a");
    let path = p.dir.join(&relative);
    match result.persist_noclobber(&path) {
        Ok(_) => {}
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).context("publish verified soundtrack preview"),
    }
    let (_pin, actual) = crate::project::pin_hashed(&path)?;
    ensure!(actual == sha256, "stored soundtrack preview changed");
    crate::review::present_music_preview(p, &revision)?;
    Ok(
        serde_json::json!({"ok":true,"path":relative,"sha256":sha256,"duration":duration,
        "revision":revision,"credits":mix.credits}),
    )
}

fn encode(
    project: &Path,
    ids: &[String],
    ffmpeg: &Path,
    mix: &crate::mix::Prepared,
    with_picture: bool,
) -> Result<(NamedTempFile, f64)> {
    let schedule = mix.schedule();
    let timeline: Timeline = match schedule {
        Some(v) => {
            let clock = |s: &serde_json::Value| {
                s.as_u64()
                    .map(|n| n as f64 / 48_000.)
                    .context("Missing composition sample boundary.")
            };
            let scenes = v["scenes"]
                .as_array()
                .context("Missing composition scenes.")?
                .iter()
                .map(|s| {
                    Ok(Scene {
                        id: s["id"]
                            .as_str()
                            .context("Missing composition scene id.")?
                            .into(),
                        start: clock(&s["start_sample"])?,
                        end: clock(&s["end_sample"])?,
                    })
                })
                .collect::<Result<_>>()?;
            Timeline {
                scenes,
                duration: clock(&v["duration_samples"])?,
            }
        }
        None => serde_json::from_reader(disk::project_snapshot(
            &project.join("voice/timeline.json"),
        )?)?,
    };
    ensure!(
        !ids.is_empty() && timeline.scenes.len() == ids.len(),
        "scene count differs from the voice timeline"
    );
    let mut video = with_picture
        .then(|| NamedTempFile::new_in(project.join("render")))
        .transpose()?;
    let mut audio = schedule
        .is_none()
        .then(|| NamedTempFile::new_in(project.join("voice/scenes")))
        .transpose()?;
    let mut previous_end = 0.0;
    let mut source_seconds = 0.0;
    let samples = (timeline.duration * 48_000.0).round() as u64;
    let master_end = samples as f64 / 48_000.0;
    for (id, scene) in ids.iter().zip(&timeline.scenes) {
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "invalid scene id"
        );
        ensure!(
            id == &scene.id
                && (scene.start - previous_end).abs() < 0.0002
                && scene.end > scene.start,
            "voice timeline is discontinuous or out of order at {id}"
        );
        // Place each scene on the master frame clock. Rounding the duration of
        // each separate MP4 and accumulating those durations causes drift.
        let frames = (scene.end * 60.0).round() - (scene.start * 60.0).round();
        ensure!(frames >= 1.0, "scene {id} is shorter than one frame");
        if let Some(list) = &mut video {
            writeln!(list, "file {id}.mp4")?;
            writeln!(list, "duration {:.9}", frames / 60.0)?;
        }
        if let Some(audio) = &mut audio {
            // The v1 concat list has no sample schedule. Check its actual inputs
            // before clocking the master, so a missing or truncated recording
            // cannot silently turn into a long stretch of padding.
            let path = project.join("voice/scenes").join(format!("{id}.wav"));
            let mut wav = hound::WavReader::new(disk::project_snapshot(&path)?)?;
            let rate = f64::from(wav.spec().sample_rate);
            let source_start = source_seconds;
            source_seconds += f64::from(wav.duration()) / rate;
            ensure!(
                (source_seconds - scene.end).abs() <= MAX_LEGACY_AUDIO_DRIFT,
                "Narration length differs from the voice timeline at {id}."
            );
            // The master trims the concatenated recording only at its final sample.
            // Its cut can fall in an earlier WAV if the last scene is very short.
            let keep = ((master_end - source_start) * rate).round() as u32;
            if keep < wav.duration() {
                wav.seek(keep)?;
                let silent = match wav.spec().sample_format {
                    hound::SampleFormat::Int => all_silent(wav.samples::<i32>(), 0)?,
                    hound::SampleFormat::Float => all_silent(wav.samples::<f32>(), 0.)?,
                };
                ensure!(
                    silent,
                    "Joining would trim non-silent narration in scene {id}. Update the voice timeline to include the full recording."
                );
            }
            writeln!(audio, "file {id}.wav")?;
        }
        previous_end = scene.end;
    }
    ensure!(
        (timeline.duration - previous_end).abs() < 0.0002,
        "voice timeline duration differs from the final scene"
    );
    if let Some(list) = &mut video {
        list.flush()?;
    }
    if let Some(audio) = &mut audio {
        audio.flush()?;
    }
    let out = project.join("out");
    fs::create_dir_all(&out)?;
    let result = Builder::new()
        .prefix(".rw-join-")
        .suffix(".mp4")
        .tempfile_in(&out)?;
    // ffmpeg opens this name for writing. Hold a verified, non-deletable
    // handle until it exits and we have checked the resulting movie.
    let output_pin = disk::project_regular(result.path(), false, false, true)?;
    // ffmpeg's concat demuxer treats a verbatim Windows path as a URL.
    // Use slash-delimited relative list names; OS paths still select the cwd.
    let relative = |path: &Path| -> Result<String> {
        Ok(path
            .strip_prefix(project)?
            .to_str()
            .context("invalid temp filename")?
            .replace('\\', "/"))
    };
    let mut command = hidden(ffmpeg);
    command.current_dir(project).args([
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "error",
        "-y",
    ]);
    if let Some(list) = &video {
        command
            .args(["-f", "concat", "-safe", "1", "-i"])
            .arg(relative(list.path())?);
    }
    let projected;
    if let Some(v) = schedule {
        projected = project_narration(project, v, &out)?;
        if let Some(file) = &projected {
            command
                .args(["-f", "s24le", "-ar", "48000", "-ac", "1", "-i"])
                .arg(relative(file.path())?);
        } else {
            command.args(["-f", "lavfi", "-i"]).arg(format!(
                "anullsrc=r=48000:cl=mono:d={:.9}",
                timeline.duration
            ));
        }
    } else {
        command
            .args(["-f", "concat", "-safe", "1", "-i"])
            .arg(relative(
                audio.as_ref().context("Missing narration list.")?.path(),
            )?);
    }
    let clips = mix.clip_bus(ffmpeg, &out)?;
    let mut graph = NamedTempFile::new_in(&out)?;
    let mut routing = mix.add_audio(
        &mut command,
        timeline.duration,
        &mut graph,
        with_picture,
        clips.as_ref().map(|f| f.path()),
    )?;
    // Dynamic loudnorm can flush correctly sized PCM with a discontinuous last
    // timestamp (e.g. 32.500s for 32.420s of samples). Rebuild AAC input PTS
    // from consecutive samples, and fit the master to the reviewed sample clock.
    // This also gives audio-only previews exactly the same master as the film.
    routing.push_str(&format!(
        ",apad=whole_len={samples},atrim=end_sample={samples},asetpts=N/SR/TB"
    ));
    if with_picture {
        command.args(["-c:v", "copy"]);
    }
    let output = relative(result.path())?;
    command
        .args([
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
            "-movie_timescale",
            &MOVIE_TIMESCALE.to_string(),
            "-f",
            "mp4",
        ])
        .arg(&output);
    mix.encode(&mut command, &mut graph, &routing, &output)?;
    let (v, a) = durations(result.path())?;
    ensure!(
        v.is_some() == with_picture,
        "encoded output has unexpected track layout"
    );
    let v = v.unwrap_or(a);
    ensure!(
        (v - a).abs() <= FRAME + 0.000001
            && (a - timeline.duration).abs() <= FRAME + 0.000001
            && (v - timeline.duration).abs() <= FRAME + 0.000001,
        "duration mismatch: picture {v:.5}s, narration {a:.5}s, timeline {:.5}s (one frame is {FRAME:.5}s)",
        timeline.duration
    );
    drop(output_pin);
    Ok((result, v.max(a)))
}

fn all_silent<T: PartialEq>(
    samples: impl Iterator<Item = hound::Result<T>>,
    zero: T,
) -> Result<bool> {
    for sample in samples {
        if sample? != zero {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Create a seekable PCM input on the exact sample clock. Seeking over a
/// silent or live span leaves zero samples and takes no per-sample work.
fn project_narration(
    project: &Path,
    schedule: &serde_json::Value,
    out: &Path,
) -> Result<Option<NamedTempFile>> {
    let scenes = schedule["scenes"]
        .as_array()
        .context("Missing soundtrack schedule.")?;
    if scenes.iter().all(|s| s["narration"].is_null()) {
        return Ok(None);
    }
    let mut pcm = NamedTempFile::new_in(out)?;
    let byte_offset = |v: &serde_json::Value| {
        v.as_u64()
            .and_then(|n| n.checked_mul(3))
            .context("Invalid PCM schedule extent.")
    };
    {
        let mut writer = std::io::BufWriter::new(pcm.as_file_mut());
        for scene in scenes.iter().filter(|s| !s["narration"].is_null()) {
            let id = scene["id"].as_str().context("Missing narration id.")?;
            let path = project.join("voice/scenes").join(format!("{id}.wav"));
            let (mut file, sha) = crate::project::pin_hashed(&path)?;
            ensure!(
                scene["narration"]["sha256"] == sha,
                "Recording changed for {id}."
            );
            file.rewind()?;
            let mut wav = hound::WavReader::new(file)?;
            let spec = wav.spec();
            let start = byte_offset(&scene["start_sample"])?;
            let end = byte_offset(&scene["end_sample"])?;
            ensure!(
                spec.channels == 1
                    && spec.sample_rate == 48000
                    && spec.sample_format == hound::SampleFormat::Int
                    && matches!(spec.bits_per_sample, 16 | 24)
                    && start.checked_add(u64::from(wav.duration()) * 3) == Some(end),
                "Narration no longer fits its scene {id}."
            );
            writer.seek(SeekFrom::Start(start))?;
            for sample in wav.samples::<i32>() {
                let bytes = (sample? << (24 - spec.bits_per_sample)).to_le_bytes();
                writer.write_all(&bytes[..3])?;
            }
        }
        writer.flush()?;
    }
    pcm.as_file()
        .set_len(byte_offset(&schedule["duration_samples"])?)?;
    Ok(Some(pcm))
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn a_normalized_soundtrack_ends_on_the_sample_clock() -> Result<()> {
        let ffmpeg = std::path::PathBuf::from(
            std::env::var_os("RW_TEST_FFMPEG").context("Set RW_TEST_FFMPEG.")?,
        );
        let tmp = tempfile::tempdir()?;
        let project = crate::project::Project::open(tmp.path())?;
        project.outputs()?.prepare_render()?;
        // A short loud transient forces dynamic loudnorm. On FFmpeg 7.1 its final
        // packet timestamp rounds up by 80 ms, although all 164160 samples exist.
        for (source, options, path) in [
            (
                "color=s=64x32:r=60",
                &["-frames:v", "205", "-c:v", "libx264"][..],
                "render/s1.mp4",
            ),
            (
                r"aevalsrc=0.02*sin(2*PI*211*t)+0.7*sin(2*PI*713*t)*between(t\,1\,1.02):s=48000:d=3.42",
                &["-c:a", "pcm_s16le"][..],
                "voice/scenes/s1.wav",
            ),
        ] {
            let run = hidden(&ffmpeg)
                .current_dir(&project.dir)
                .args([
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    source,
                ])
                .args(options)
                .arg(path)
                .output()?;
            ensure!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
        crate::project::write(
            &project.dir.join("voice/timeline.json"),
            &json!({"duration":3.42,"scenes":[{"id":"s1","start":0.0,"end":3.42}]}),
        )?;
        let sound = crate::mix::Prepared::current(&project)?;
        mux(&project.dir, &["s1".into()], &ffmpeg, &sound)?;
        let (video, audio) = durations(&project.dir.join("out/film.mp4"))?;
        assert!((video.unwrap() - 205.0 / 60.0).abs() <= 1.0 / 60000.0);
        assert!(
            (audio - 3.42).abs() <= 1.0 / 48000.0,
            "soundtrack ended at {audio}s"
        );
        // A shorter timeline would remove the last 80 ms of the continuous tone.
        // The same length mismatch is safe to fit when the discarded samples are zero.
        for end in [3.34, 3.50, 5.0] {
            crate::project::write(
                &project.dir.join("voice/timeline.json"),
                &json!({"duration":end,"scenes":[{"id":"s1","start":0.0,"end":end}]}),
            )?;
            let result = encode(&project.dir, &["s1".into()], &ffmpeg, &sound, false);
            if end == 3.34 {
                let reason = result
                    .expect_err("must preserve physical narration")
                    .to_string();
                assert!(
                    reason.contains("s1") && reason.contains("non-silent"),
                    "{reason}"
                );
            } else if end == 5.0 {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("Narration length differs")
                );
            } else {
                let (_, audio) = result?;
                assert!(
                    (audio - end).abs() <= 1.0 / 48000.0,
                    "soundtrack ended at {audio}s instead of {end}s"
                );
            }
        }
        let spec = hound::WavSpec {
            sample_rate: 48_000,
            channels: 1,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        // The discarded region can start in the preceding scene. A silent final
        // WAV alone does not prove that everything beyond the master cut is silent.
        let mut last = hound::WavWriter::create(project.dir.join("voice/scenes/s2.wav"), spec)?;
        for _ in 0..960 {
            last.write_sample(0_i16)?;
        }
        last.finalize()?;
        crate::project::write(
            &project.dir.join("voice/timeline.json"),
            &json!({"duration":3.35,"scenes":[{"id":"s1","start":0.0,"end":3.33},
                                               {"id":"s2","start":3.33,"end":3.35}]}),
        )?;
        let reason = encode(
            &project.dir,
            &["s1".into(), "s2".into()],
            &ffmpeg,
            &sound,
            false,
        )
        .expect_err("the cut falls in the active portion of the first scene")
        .to_string();
        assert!(
            reason.contains("s1") && reason.contains("non-silent"),
            "{reason}"
        );

        let mut wav = hound::WavWriter::create(project.dir.join("voice/scenes/s1.wav"), spec)?;
        for i in 0..164_160 {
            wav.write_sample(if i < 160_320 { 1000_i16 } else { 0 })?;
        }
        wav.finalize()?;
        crate::project::write(
            &project.dir.join("voice/timeline.json"),
            &json!({"duration":3.34,"scenes":[{"id":"s1","start":0.0,"end":3.34}]}),
        )?;
        let (_, audio) = encode(&project.dir, &["s1".into()], &ffmpeg, &sound, false)?;
        assert!((audio - 3.34).abs() <= 1.0 / 48000.0);
        Ok(())
    }

    #[test]
    fn projected_pcm_places_a_real_voice_between_exact_silent_spans() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let voices = tmp.path().join("voice/scenes");
        fs::create_dir_all(&voices)?;
        let wav = voices.join("spoken.wav");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        writer.write_sample(0x1234_i16)?;
        writer.write_sample(-2_i16)?;
        writer.finalize()?;
        let mut map = json!({"duration_samples":7,"scenes":[
            {"narration":null,"start_sample":0,"end_sample":3},
            {"id":"spoken","narration":{"sha256":crate::project::file_hash(&wav)?},"start_sample":3,"end_sample":5},
            {"narration":null,"start_sample":5,"end_sample":7}]});
        let pcm = project_narration(tmp.path(), &map, tmp.path())?.unwrap();
        let bytes = fs::read(pcm.path())?;
        assert_eq!(bytes.len(), 21);
        assert_eq!(&bytes[..9], [0; 9]);
        assert_eq!(&bytes[9..15], [0, 0x34, 0x12, 0, 0xfe, 0xff]);
        assert_eq!(&bytes[15..], [0; 6]);
        map["scenes"][1]["narration"]["sha256"] = json!("changed");
        assert!(project_narration(tmp.path(), &map, tmp.path()).is_err());
        Ok(())
    }
}

// Read only the headers of the MP4 just written by ffmpeg. The presentation
// durations in tkhd use the movie timescale and include edit-list trimming
// (particularly AAC encoder priming). mdat is skipped without buffering it.
#[derive(Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    data: u64,
    end: u64,
}

fn bytes<const N: usize>(f: &mut File, offset: u64, end: u64) -> Result<[u8; N]> {
    ensure!(
        offset <= end && N as u64 <= end - offset,
        "truncated MP4 header"
    );
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = [0; N];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn children(f: &mut File, mut pos: u64, end: u64) -> Result<Vec<Atom>> {
    let mut items = Vec::new();
    while pos < end {
        let small = u32::from_be_bytes(bytes(f, pos, end)?) as u64;
        let kind = bytes(f, pos + 4, end)?;
        let (size, header) = match small {
            0 => (end - pos, 8),
            1 => (u64::from_be_bytes(bytes(f, pos + 8, end)?), 16),
            n => (n, 8),
        };
        ensure!(
            size >= header && size <= end - pos && items.len() < 65536,
            "invalid MP4 box"
        );
        items.push(Atom {
            kind,
            data: pos + header,
            end: pos + size,
        });
        pos += size;
    }
    Ok(items)
}
fn one(atoms: &[Atom], kind: &[u8; 4]) -> Result<Atom> {
    let mut matches = atoms.iter().filter(|a| &a.kind == kind);
    let found = *matches.next().context("required MP4 box missing")?;
    ensure!(matches.next().is_none(), "duplicate MP4 header");
    Ok(found)
}

/// mvhd and mdhd use the same versioned creation times, timescale and duration.
fn media_time(f: &mut File, header: Atom) -> Result<(u32, u64)> {
    let version = bytes::<1>(f, header.data, header.end)?[0];
    let offset = match version {
        0 => 12,
        1 => 20,
        _ => bail!("unknown MP4 time header version"),
    };
    let at = header.data + offset;
    let scale = u32::from_be_bytes(bytes(f, at, header.end)?);
    ensure!(scale != 0, "invalid MP4 timescale");
    let duration = if version == 0 {
        u64::from(u32::from_be_bytes(bytes(f, at + 4, header.end)?))
    } else {
        u64::from_be_bytes(bytes(f, at + 4, header.end)?)
    };
    Ok((scale, duration))
}

fn track_duration(f: &mut File, header: Atom) -> Result<u64> {
    match bytes::<1>(f, header.data, header.end)?[0] {
        0 => Ok(u64::from(u32::from_be_bytes(bytes(
            f,
            header.data + 20,
            header.end,
        )?))),
        1 => Ok(u64::from_be_bytes(bytes(f, header.data + 28, header.end)?)),
        _ => bail!("unknown track header version"),
    }
}

fn movie_header(f: &mut File) -> Result<(Vec<Atom>, u32, u64)> {
    let len = f.metadata()?.len();
    let moov = one(&children(f, 0, len)?, b"moov")?;
    let movie = children(f, moov.data, moov.end)?;
    let (scale, ticks) = media_time(f, one(&movie, b"mvhd")?)?;
    Ok((movie, scale, ticks))
}

/// Duration on the presentation clock of a finished MP4, including edit lists.
pub fn mp4_seconds(f: &mut File) -> Result<f64> {
    let (_, scale, ticks) = movie_header(f)?;
    Ok(ticks as f64 / f64::from(scale))
}

fn durations(path: &Path) -> Result<(Option<f64>, f64)> {
    let mut f = File::open(path)?;
    let (movie, scale, _) = movie_header(&mut f)?;
    let (mut video, mut audio) = (None, None);
    for track in movie.iter().filter(|a| &a.kind == b"trak") {
        let boxes = children(&mut f, track.data, track.end)?;
        let mdia = one(&boxes, b"mdia")?;
        let handler = one(&children(&mut f, mdia.data, mdia.end)?, b"hdlr")?;
        let dst = match &bytes::<4>(&mut f, handler.data + 8, handler.end)? {
            b"vide" => &mut video,
            b"soun" => &mut audio,
            _ => continue,
        };
        let hdr = one(&boxes, b"tkhd")?;
        let ticks = track_duration(&mut f, hdr)?;
        ensure!(
            ticks > 0 && dst.replace(ticks as f64 / f64::from(scale)).is_none(),
            "empty or duplicate media track"
        );
    }
    Ok((video, audio.context("narration track missing")?))
}
