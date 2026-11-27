//! Soundtrack settings and the FFmpeg graph used by the final film join.
mod clips;
use crate::{
    dirs::disk::ProjectDir,
    project::{self, Project},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Seek, Write},
    path::Path,
    process::Command,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Auto,
    Manual,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Mix {
    mode: Mode,
    narration: Narration,
    tracks: Vec<Channel>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Channel {
    Manual(Track),
    Clip(clips::Override),
}
impl Mix {
    fn stored(p: &Project) -> Result<Self> {
        match p.state.settings.get("music_mix") {
            Some(value) => serde_json::from_value(value.clone()).context("invalid music mix"),
            None => Ok(Self::default()),
        }
    }
    fn manual(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter_map(|t| match t {
            Channel::Manual(t) => Some(t),
            _ => None,
        })
    }
    fn clips(&self) -> impl Iterator<Item = &clips::Override> {
        self.tracks.iter().filter_map(|t| match t {
            Channel::Clip(t) => Some(t),
            _ => None,
        })
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct Narration {
    gain: f64,
    mute: bool,
    solo: bool,
    pan: f64,
    keyframes: Vec<Keyframe>,
}
impl Default for Narration {
    fn default() -> Self {
        Self {
            gain: 1.0,
            mute: false,
            solo: false,
            pan: 0.0,
            keyframes: Vec::new(),
        }
    }
}
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum TrackKind {
    #[default]
    Music,
    Effects,
    Ambience,
    Recording,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Track {
    asset_id: String,
    #[serde(default)]
    kind: TrackKind,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    solo: bool,
    #[serde(default)]
    pan: f64,
    #[serde(default)]
    start_seconds: f64,
    #[serde(default)]
    trim_seconds: f64,
    duration_seconds: Option<f64>,
    #[serde(default = "bed_level")]
    gain: f64,
    #[serde(default)]
    keyframes: Vec<Keyframe>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Keyframe {
    seconds: f64,
    gain: f64,
}
fn bed_level() -> f64 {
    0.25
}

pub struct Prepared {
    mix: Mix,
    paths: Vec<String>,
    pub credits: Vec<String>,
    pub identity: Value,
    _directory: Option<ProjectDir>,
    _files: Vec<File>,
    composition: Option<clips::Plan>,
}

impl Prepared {
    pub fn current(p: &Project) -> Result<Self> {
        Self::prepare(p, Mix::stored(p)?, true)
    }
    fn prepare(p: &Project, mix: Mix, production: bool) -> Result<Self> {
        ensure!(
            mix.manual().count() <= 16,
            "at most 16 sound tracks can be mixed alongside narration"
        );
        validate_controls(
            mix.narration.gain,
            mix.narration.pan,
            &mix.narration.keyframes,
        )?;
        let directory = if mix.manual().next().is_none() {
            None
        } else {
            Some(p.root.sub(Path::new("music"), false)?.for_publish()?)
        };
        let mut paths = Vec::new();
        let mut files = Vec::new();
        let mut assets = Vec::new();
        let mut credits = Vec::new();
        for track in mix.manual() {
            track.validate()?;
            let asset = p
                .state
                .music_assets
                .get(&track.asset_id)
                .context("unknown music asset")?;
            ensure!(asset.id == track.asset_id, "inconsistent music asset ID");
            let sha = asset.sha256.as_str();
            let path = asset.path.as_str();
            let credit = asset.credit.trim();
            ensure!(!credit.is_empty(), "missing music credit");
            asset.filename()?;
            let (pin, actual) = project::pin_hashed(&p.dir.join(path))?;
            ensure!(actual == sha, "selected music file changed");
            files.push(pin);
            paths.push(path.to_owned());
            assets.push(json!({"id":track.asset_id, "sha256":sha, "credit":credit}));
            if !credits.iter().any(|c| c == credit) {
                credits.push(credit.to_owned());
            }
        }
        let composition = clips::Plan::prepare(p, &mix, production)?;
        let mut identity = json!({"settings":mix, "assets":assets});
        if let Some(comp) = &composition {
            identity["composition"] = comp.identity.clone();
        }
        Ok(Self {
            mix,
            paths,
            credits,
            identity,
            _directory: directory,
            _files: files,
            composition,
        })
    }
    pub fn schedule(&self) -> Option<&Value> {
        self.composition.as_ref().map(|c| &c.schedule)
    }

    pub(crate) fn clip_bus(
        &self,
        ffmpeg: &Path,
        scratch: &Path,
    ) -> Result<Option<tempfile::NamedTempFile>> {
        match &self.composition {
            Some(plan) => plan.render(ffmpeg, scratch, &self.mix),
            None => Ok(None),
        }
    }
    pub fn has_tracks(&self) -> bool {
        !self.paths.is_empty() || self.composition.as_ref().is_some_and(|c| c.has_stems())
    }

    pub fn has_custom_mix(&self) -> bool {
        self.composition.is_some()
            || self.has_tracks()
            || self.mix.mode != Mode::Auto
            || self.mix.narration != Narration::default()
    }

    pub(crate) fn add_audio(
        &self,
        command: &mut Command,
        duration: f64,
        graph_file: &mut tempfile::NamedTempFile,
        with_picture: bool,
        clip_bus: Option<&Path>,
    ) -> Result<String> {
        let narration = usize::from(with_picture);
        let settings = &self.mix;
        let voice = &settings.narration;
        let has_solo = self.composition.as_ref().map_or_else(
            || voice.solo || settings.manual().any(|t| t.solo),
            |c| c.solo(settings),
        );
        let voice_controls = controls(
            voice.gain,
            &voice.keyframes,
            voice.pan,
            voice.mute || (has_solo && !voice.solo),
        );
        let beds_count = self.paths.len() + usize::from(clip_bus.is_some());
        let duck = settings.mode == Mode::Auto && beds_count > 0;
        // Feed equal-sized blocks into the compressor and amix. Their inputs
        // can otherwise arrive in different decoder block sizes on each run,
        // changing the measured mix and even the AAC packet hashes.
        let mut graph = vec![format!(
            "[{narration}:a:0]pan=stereo|c0=c0|c1=c0,aresample=48000,{voice_controls},asetnsamples=n=1024:p=0{}",
            if duck {
                ",asplit=2[narr][side]"
            } else {
                "[narr]"
            }
        )];
        let mut beds = String::new();
        for (i, (track, path)) in settings.manual().zip(&self.paths).enumerate() {
            command.args([
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "mp3,wav,flac,ogg,mov",
                "-i",
                path,
            ]);
            let length = track.duration_seconds.unwrap_or(duration).min(duration);
            let delay = (track.start_seconds * 48000.0).round() as u64;
            let channel = controls(
                track.gain,
                &track.keyframes,
                track.pan,
                track.mute || (has_solo && !track.solo),
            );
            graph.push(format!(
                "[{}:a:0]atrim=start={}:duration={length},asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,{channel},adelay={delay}S:all=1,apad,atrim=duration={duration},asetnsamples=n=1024:p=0[bed{i}]",
                i + narration + 1, track.trim_seconds
            ));
            beds.push_str(&format!("[bed{i}]"));
        }
        if let Some(path) = clip_bus {
            // The lossless premix is already on the master clock with clip envelopes and solo applied.
            let relative = command
                .get_current_dir()
                .and_then(|base| path.strip_prefix(base).ok())
                .unwrap_or(path)
                .to_path_buf();
            command
                .args([
                    "-protocol_whitelist",
                    "file",
                    "-f",
                    "f32le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-i",
                ])
                .arg(relative);
            let input = narration + 1 + self.paths.len();
            graph.push(format!("[{input}:a:0]asetnsamples=n=1024:p=0[clip_bus]"));
            beds.push_str("[clip_bus]");
        }
        let master_input = if beds_count == 0 {
            "narr"
        } else {
            graph.push(format!(
                "{beds}amix=inputs={}:normalize=0[beds]",
                beds_count
            ));
            let bed = if duck {
                graph.push("[beds][side]sidechaincompress=threshold=0.025:ratio=8:attack=15:release=350[ducked]".into());
                "ducked"
            } else {
                "beds"
            };
            graph.push(format!(
                "[narr][{bed}]amix=inputs=2:duration=first:normalize=0[combined]"
            ));
            "combined"
        };
        let routing = format!("{};[{master_input}]", graph.join(";"));
        let master = if settings.mode == Mode::Auto {
            measured_master(command, graph_file, &routing)?
        } else {
            "alimiter=limit=0.95:level=0:latency=1".to_owned()
        };
        command.arg("-/filter_complex").arg(graph_file.path());
        if with_picture {
            command.args(["-map", "0:v:0"]);
        }
        command.args(["-map", "[mix]"]);
        Ok(format!("{routing}{master},aresample=48000"))
    }

    pub(crate) fn encode(
        &self,
        command: &mut Command,
        graph_file: &mut tempfile::NamedTempFile,
        routing: &str,
        output: &str,
    ) -> Result<()> {
        // Lossy AAC can overshoot the PCM true-peak ceiling. Check its decoded
        // samples and, only if needed, attenuate the same master and re-encode.
        // Picture packets are always stream-copied. Never publish a hot result.
        let mut gain_db = 0.0;
        for attempt in 1..=3 {
            let trim = if attempt == 1 {
                String::new()
            } else {
                format!(",volume={gain_db}dB")
            };
            write_graph(graph_file, &format!("{routing}{trim}[mix]"))?;
            let run = command
                .output()
                .context("starting FFmpeg to encode the soundtrack")?;
            ensure!(
                run.status.success(),
                "FFmpeg join failed ({}): {}",
                run.status,
                String::from_utf8_lossy(&run.stderr)
                    .chars()
                    .take(800)
                    .collect::<String>()
            );
            if self.mix.mode == Mode::Manual {
                return Ok(());
            }
            let mut probe = ffmpeg_like(command);
            probe.args([
                "-hide_banner",
                "-nostdin",
                "-nostats",
                "-loglevel",
                "info",
                "-i",
                output,
                "-map",
                "0:a:0",
                "-af",
                "loudnorm=print_format=json",
                "-f",
                "null",
                "-",
            ]);
            let report = loudness_report(&mut probe)?;
            let peak = measurement(&report, "input_tp")?;
            // FFmpeg prints hundredths; leave room for rounding at the limit.
            if peak <= -1.01 {
                return Ok(());
            }
            ensure!(
                peak.is_finite() && attempt < 3,
                "decoded AAC true peak ({peak} dBTP) exceeded the -1 dBTP limit"
            );
            gain_db -= peak + 1.3;
        }
        unreachable!()
    }
}

fn write_graph(file: &mut tempfile::NamedTempFile, graph: &str) -> Result<()> {
    file.rewind()?;
    file.as_file().set_len(0)?;
    file.write_all(graph.as_bytes())?;
    file.flush()?;
    Ok(())
}

fn ffmpeg_like(command: &Command) -> Command {
    let mut child = crate::child::hidden(Path::new(command.get_program()));
    if let Some(dir) = command.get_current_dir() {
        child.current_dir(dir);
    }
    child
}

fn loudness_report(command: &mut Command) -> Result<Value> {
    let output = command
        .output()
        .context("starting FFmpeg to measure soundtrack loudness")?;
    let log = String::from_utf8_lossy(&output.stderr);
    ensure!(
        output.status.success(),
        "measuring soundtrack loudness failed: {}",
        log.lines().rev().take(3).collect::<Vec<_>>().join(" ")
    );
    let (_, report) = log
        .rsplit_once('{')
        .context("FFmpeg returned no loudness measurements")?;
    let (report, _) = report
        .split_once('}')
        .context("incomplete FFmpeg loudness measurements")?;
    Ok(serde_json::from_str(&format!("{{{report}}}"))?)
}

fn measurement(report: &Value, name: &str) -> Result<f64> {
    report[name]
        .as_str()
        .with_context(|| format!("missing {name} loudness measurement"))?
        .parse()
        .with_context(|| format!("invalid {name} loudness measurement"))
}

// Measure the complete routed soundtrack, including ducking, so both the
// audition and the film normalize the same samples to the integrated target.
fn measured_master(
    command: &Command,
    file: &mut tempfile::NamedTempFile,
    routing: &str,
) -> Result<String> {
    const TARGET: &str = "loudnorm=I=-14:TP=-1:LRA=11";
    write_graph(
        file,
        &format!("{routing}{TARGET}:print_format=json[measure]"),
    )?;
    let mut analysis = ffmpeg_like(command);
    analysis
        .args(command.get_args())
        .args(["-loglevel", "info", "-/filter_complex"])
        .arg(file.path())
        .args(["-map", "[measure]", "-f", "null", "-"]);
    let report = loudness_report(&mut analysis)?;
    let integrated = measurement(&report, "input_i")?;
    let peak = measurement(&report, "input_tp")?;
    if integrated == f64::NEG_INFINITY {
        // Silence and sub-gate clips (including very short films) have no
        // integrated loudness. Preserve their signal and enforce only the peak.
        let gain = if peak.is_finite() {
            (-1.0 - peak).min(0.0)
        } else {
            0.0
        };
        return Ok(format!("volume={gain}dB"));
    }
    let range = measurement(&report, "input_lra")?;
    let threshold = measurement(&report, "input_thresh")?;
    let offset = measurement(&report, "target_offset")?;
    // FFmpeg's measured_I accepts at most 0 LUFS. Hot floating-point sums
    // or out-of-range offsets still get its bounded dynamic normalization.
    if !(-99.0..=0.0).contains(&integrated)
        || !(-99.0..=99.0).contains(&peak)
        || !(0.0..=99.0).contains(&range)
        || !(-99.0..=0.0).contains(&threshold)
        || !(-99.0..=99.0).contains(&offset)
    {
        return Ok(TARGET.to_owned());
    }
    Ok(format!(
        "{TARGET}:measured_I={integrated}:measured_TP={peak}:measured_LRA={range}:measured_thresh={threshold}:offset={offset}:linear=true"
    ))
}

impl Track {
    fn validate(&self) -> Result<()> {
        let time = |n: f64| (0.0..=86_400.0).contains(&n);
        ensure!(
            time(self.start_seconds)
                && time(self.trim_seconds)
                && self.duration_seconds.is_none_or(|n| n > 0.0 && time(n)),
            "invalid track timing or gain"
        );
        validate_controls(self.gain, self.pan, &self.keyframes)
    }
}

fn validate_controls(gain: f64, pan: f64, keyframes: &[Keyframe]) -> Result<()> {
    ensure!(
        (0.0..=4.0).contains(&gain) && (-1.0..=1.0).contains(&pan),
        "invalid track timing or gain, or pan outside -1 to 1"
    );
    ensure!(keyframes.len() <= 32, "too many gain keyframes");
    let mut previous = None;
    for frame in keyframes {
        ensure!(
            (0.0..=86_400.0).contains(&frame.seconds)
                && (0.0..=4.0).contains(&frame.gain)
                && previous.is_none_or(|p| frame.seconds > p),
            "invalid or unordered gain keyframes"
        );
        previous = Some(frame.seconds);
    }
    Ok(())
}

// Preserve the original stereo image at center. At either extreme fold
// both channels into the selected speaker, keeping a centered mono source
// at its original per-channel gain.
fn controls(gain: f64, keyframes: &[Keyframe], pan: f64, silent: bool) -> String {
    if silent {
        return "volume=0".to_owned();
    }
    let level = envelope(gain, keyframes);
    let mut filter = format!("volume='{level}':eval=frame");
    if pan > 0.0 {
        filter.push_str(&format!(
            ",pan=stereo|c0={}*c0|c1={}*c0+{}*c1",
            1.0 - pan,
            pan / (1.0 + pan),
            1.0 / (1.0 + pan)
        ));
    } else if pan < 0.0 {
        let left = -pan;
        filter.push_str(&format!(
            ",pan=stereo|c0={}*c0+{}*c1|c1={}*c1",
            1.0 / (1.0 + left),
            left / (1.0 + left),
            1.0 - left
        ));
    }
    filter
}

// Gains are linear amplitudes. Interpolate in track-local time after trimming.
fn envelope(gain: f64, keyframes: &[Keyframe]) -> String {
    let mut points = vec![(0.0, gain)];
    for frame in keyframes {
        if frame.seconds == 0.0 {
            points[0].1 = frame.gain;
        } else {
            points.push((frame.seconds, frame.gain));
        }
    }
    let mut expr = points.last().unwrap().1.to_string();
    for pair in points.windows(2).rev() {
        let ((start, a), (end, b)) = (pair[0], pair[1]);
        expr = format!("if(lt(t,{end}),{a}+(t-{start})*({b}-{a})/({end}-{start}),{expr})");
    }
    expr
}

pub fn configure(p: &mut Project, settings: Option<&str>) -> Result<Value> {
    let (_pins, result) = prepare_configuration(p, settings)?;
    if settings.is_some() {
        // The explicit CLI setter also materializes defaults on older films.
        p.state.settings.insert("music_mix".into(), result["settings"].clone());
        p.save()?;
    }
    Ok(result)
}

/// Apply a validated setting in memory; keep its input pins through the caller's state commit.
pub(crate) fn prepare_configuration(
    p: &mut Project,
    settings: Option<&str>,
) -> Result<(Prepared, Value)> {
    let mut changed = false;
    let mix = match settings {
        None => Prepared::prepare(p, Mix::stored(p)?, false)?,
        Some(raw) => {
            let mix = Prepared::prepare(
                p,
                serde_json::from_str(raw).context("invalid mix settings")?,
                false,
            )?;
            let settings = serde_json::to_value(&mix.mix)?;
            // Omitted fields in older films and the implicit default have the
            // same meaning as their expanded form. A valid edit can repair an
            // unreadable previous mixer setting.
            let previous = Mix::stored(p).ok().map(serde_json::to_value).transpose()?;
            changed = previous.as_ref() != Some(&settings);
            if changed {
                p.state.settings.insert("music_mix".into(), settings);
            }
            mix
        }
    };
    let mut result = json!({"ok":true, "settings":mix.mix, "credits":mix.credits});
    if settings.is_some() {
        result["changed"] = json!(changed);
    }
    if let Some(comp) = &mix.composition {
        result["clip_ids"] = json!(comp.ids().collect::<Vec<_>>());
    }
    Ok((mix, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_beds_and_narration_defaults_and_all_four_asset_kinds() -> Result<()> {
        let legacy: Mix =
            serde_json::from_value(json!({"mode":"manual","tracks":[{"asset_id":"old"}]}))?;
        let canonical = serde_json::to_value(legacy)?;
        assert_eq!(
            canonical["narration"],
            json!({"gain":1.0,"mute":false,"solo":false,"pan":0.0,"keyframes":[]})
        );
        let row = &canonical["tracks"][0];
        assert_eq!(row["kind"], "music");
        assert_eq!(row["gain"], 0.25);
        assert_eq!(row["solo"], false);
        for kind in ["music", "effects", "ambience", "recording"] {
            let track: Track =
                serde_json::from_value(json!({"asset_id":"a","kind":kind,"pan":-1.0}))?;
            track.validate()?;
            assert_eq!(serde_json::to_value(track)?["kind"], kind);
        }
        assert!(
            serde_json::from_value::<Track>(json!({"asset_id":"a","kind":"narration"})).is_err()
        );
        let bad: Track = serde_json::from_value(json!({"asset_id":"a","pan":1.01}))?;
        assert!(bad.validate().is_err());
        let dir = tempfile::tempdir()?;
        let mut project = Project::open(dir.path())?;
        assert!(!Prepared::current(&project)?.has_custom_mix());
        configure(&mut project, Some(r#"{"narration":{"pan":0.5}}"#))?;
        assert!(Prepared::current(&project)?.has_custom_mix());
        assert!(configure(&mut project, Some(r#"{"narration":{"gain":5}}"#)).is_err());
        Ok(())
    }

    // A real join exercises option ordering, timestamps, routing and the sidechain.
    #[test]
    #[ignore = "requires RW_TEST_FFMPEG pointing to FFmpeg"]
    fn ducked_and_automated_music_in_the_exported_film() -> Result<()> {
        let ffmpeg = std::path::PathBuf::from(
            std::env::var_os("RW_TEST_FFMPEG").context("set RW_TEST_FFMPEG")?,
        );
        let temp = tempfile::tempdir()?;
        let mut project = Project::open(temp.path())?;
        project.outputs()?.prepare_render()?;
        let dir = &project.dir;
        let make = |source: &str, extra: &[&str], path: &str| -> Result<()> {
            let run = Command::new(&ffmpeg)
                .current_dir(dir)
                .args(["-loglevel", "error", "-f", "lavfi", "-i", source])
                .args(extra)
                .arg(path)
                .output()?;
            ensure!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            Ok(())
        };
        make(
            "color=s=64x64:r=60:d=3",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p"],
            "render/s1.mp4",
        )?;
        make(
            "aevalsrc=0.55*sin(2*PI*200*t)*between(t\\,1\\,2):s=48000:d=3",
            &[],
            "voice/scenes/s1.wav",
        )?;
        std::fs::create_dir(dir.join("music"))?;
        make(
            "sine=frequency=800:sample_rate=48000:duration=3",
            &[],
            "music/input.wav",
        )?;
        let sha = project::project_hash(&dir.join("music/input.wav"))?;
        let path = format!("music/{sha}.wav");
        std::fs::rename(dir.join("music/input.wav"), dir.join(&path))?;
        project::write(
            &dir.join("voice/timeline.json"),
            &json!({"duration":3,"scenes":[{"id":"s1","start":0,"end":3}]}),
        )?;
        project.state.music_assets.insert(
            "bed".into(),
            crate::music::Asset {
                id: "bed".into(),
                sha256: sha,
                path,
                provider: "own".into(),
                title: "Tone".into(),
                artist: "Fixture".into(),
                source_url: None,
                license: "Original".into(),
                license_url: None,
                credit: "Fixture".into(),
                content_id_note: None,
            },
        );
        let channel_probe = |seconds: f64, filters: &str| -> Result<f64> {
            let run = Command::new(&ffmpeg)
                .current_dir(dir)
                .args([
                    "-loglevel",
                    "error",
                    "-ss",
                    &seconds.to_string(),
                    "-i",
                    "out/film.mp4",
                    "-t",
                    "0.1",
                    "-vn",
                    "-af",
                    filters,
                    "-ac",
                    "1",
                    "-ar",
                    "48000",
                    "-f",
                    "f32le",
                    "-",
                ])
                .output()?;
            ensure!(
                run.status.success() && run.stdout.len() >= 16000,
                "decoding sample failed"
            );
            let sq: f64 = run
                .stdout
                .chunks_exact(4)
                .map(|v| f32::from_le_bytes(v.try_into().unwrap()) as f64)
                .map(|v| v * v)
                .sum();
            Ok((sq / (run.stdout.len() / 4) as f64).sqrt())
        };
        let probe = |seconds| channel_probe(seconds, "highpass=f=600:p=2,highpass=f=600:p=2");
        let export = |settings| -> Result<()> {
            let mix = Prepared::prepare(&project, serde_json::from_value(settings)?, true)?;
            crate::join::mux(dir, &["s1".into()], &ffmpeg, &mix)?;
            Ok(())
        };
        let tracks = json!([{"asset_id":"bed","gain":0.5},{"asset_id":"bed","start_seconds":2.0,"gain":0.25}]);
        export(json!({"mode":"manual","tracks":tracks}))?;
        let manual = probe(1.5)?;
        ensure!(
            manual > 0.01 && probe(2.7)? > manual * 1.2,
            "second track absent"
        );
        export(json!({"mode":"auto","tracks":tracks}))?;
        let mut meter = Command::new(&ffmpeg);
        meter.current_dir(dir).args([
            "-hide_banner",
            "-nostats",
            "-i",
            "out/film.mp4",
            "-map",
            "0:a:0",
            "-af",
            "loudnorm=print_format=json",
            "-f",
            "null",
            "-",
        ]);
        let decoded = loudness_report(&mut meter)?;
        ensure!(
            (measurement(&decoded, "input_i")? + 14.0).abs() < 0.6
                && measurement(&decoded, "input_tp")? <= -1.0,
            "decoded AAC loudness {decoded}"
        );
        ensure!(
            probe(1.5)? < probe(0.5)? * 0.6,
            "ducking did not follow speech"
        );
        export(
            json!({"mode":"manual","tracks":[{"asset_id":"bed","gain":0.0,"keyframes":[{"seconds":1.0,"gain":0.0},{"seconds":2.4,"gain":1.0}]}]}),
        )?;
        ensure!(
            probe(0.5)? < 0.0001 && probe(2.7)? > manual,
            "manual keyframe ramp absent"
        );
        // Only the soloed recording should reach the left speaker. A muted
        // solo and an unsoloed ambience row share the asset but stay silent.
        export(json!({"mode":"manual","tracks":[
            {"asset_id":"bed","kind":"recording","solo":true,"pan":-1},
            {"asset_id":"bed","kind":"effects","mute":true,"solo":true,"pan":1},
            {"asset_id":"bed","kind":"ambience","pan":1}
        ]}))?;
        let left = channel_probe(1.5, "pan=mono|c0=c0")?;
        let right = channel_probe(1.5, "pan=mono|c0=c1")?;
        ensure!(
            left > 0.01 && right < left * 0.02,
            "solo, mute or left pan leaked another channel"
        );
        export(
            json!({"mode":"manual","narration":{"pan":1,"solo":true,"gain":0.5},"tracks":[{"asset_id":"bed"}]}),
        )?;
        ensure!(
            channel_probe(1.5, "pan=mono|c0=c0")? < 0.001
                && channel_probe(1.5, "pan=mono|c0=c1")? > 0.1,
            "narration bus controls were not applied"
        );
        // The audition must be available with a completed voice stage and no cut.
        let script = json!({"title":"Test","scenes":[{"id":"s1","template":"statement",
            "params":{"text":"Listen.","highlight":"Listen."},"narration":["Listen now."]}]});
        std::fs::write(dir.join("brief.md"), "Test")?;
        project::write(&dir.join("script.json"), &script)?;
        let brief = project::project_hash(&dir.join("brief.md"))?;
        let clock = project::project_hash(&dir.join("voice/timeline.json"))?;
        let narration = project::project_hash(&dir.join("voice/scenes/s1.wav"))?;
        project.complete("script", brief, project::digest(&script)?, 0.0, Value::Null)?;
        project.complete(
            "voice",
            "test".into(),
            project::digest(&json!([clock,{"s1":narration}]))?,
            0.0,
            Value::Null,
        )?;
        for (policy, settings) in [
            ("stop", json!({"mode":"auto","tracks":tracks})),
            ("notify", json!({"tracks":[]})),
        ] {
            project
                .state
                .settings
                .insert("music_review".into(), json!({"value":policy}));
            configure(&mut project, Some(&settings.to_string()))?;
            let preview = crate::join::mix_preview(&mut project, &ffmpeg)?;
            assert_eq!(
                preview["revision"].as_str(),
                Some(project.state.reviews["music"].presented.as_str())
            );
            let relative = preview["path"].as_str().unwrap();
            let approval = crate::review::apply(
                &mut project,
                "approve_stage",
                &json!({"stage":"music", "reviewed_revision":preview["revision"]}),
                None,
                &mut crate::review::Pins::default(),
            )?;
            assert_eq!(
                approval.context("preview must be approvable")?["gate_revision"],
                preview["revision"]
            );
            assert_eq!(
                preview["sha256"],
                project::project_hash(&project.dir.join(relative))?
            );
            let mix = Prepared::current(&project)?;
            crate::join::mux(&project.dir, &["s1".into()], &ffmpeg, &mix)?;
            let audio_hash = |file: &str| -> Result<Vec<u8>> {
                let out = Command::new(&ffmpeg)
                    .current_dir(&project.dir)
                    .args([
                        "-v", "error", "-i", file, "-map", "0:a:0", "-c", "copy", "-f", "hash", "-",
                    ])
                    .output()?;
                ensure!(out.status.success(), "cannot compare encoded soundtrack");
                Ok(out.stdout)
            };
            assert_eq!(audio_hash(relative)?, audio_hash("out/film.mp4")?);
        }
        Ok(())
    }
}
