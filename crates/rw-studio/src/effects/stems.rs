//! Stems (0.8.0): the film's sound as separate files a mixer or a dubbing house can use: the
//! dialogue, the music and the effects, each the full length of the edit so they line up.
//!
//! They come from the edit timeline (`edit/timeline.json`, docs/TIMELINE.md): each audio track
//! goes to the stem its name says (Dialogue, VO, Narration...; Music, Score...; Effects, SFX,
//! Foley, Ambience...); a track named otherwise (A1, Crowd) is its own stem under its own name.
//! Each clip is cut from its source, played at its speed with the pitch kept, given its own
//! sound settings (Finish's names, the same filters), its volume, then placed at its time.
use crate::finish::Edits;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// One audio clip on the timeline, as the stem needs it.
#[derive(Debug, Clone)]
pub struct Clip {
    /// The source, by its path in the film folder.
    pub source: String,
    pub src_in: f64,
    pub out: f64,
    pub at: f64,
    pub speed: f64,
    pub volume_db: f64,
    pub effects: Edits,
}

impl Clip {
    /// Its length on the timeline.
    pub fn seconds(&self) -> f64 {
        (self.out - self.src_in) / self.speed
    }
}

/// One stem: its name ("dialogue", "music", "effects", or a track's own name) and the tracks in it.
#[derive(Debug, Clone, Serialize)]
pub struct Stem {
    pub name: String,
    pub tracks: Vec<String>,
    #[serde(skip)]
    pub clips: Vec<Clip>,
}

/// What the film's timeline would give: the stems, the edit's length and its sample rate.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub stems: Vec<Stem>,
    pub seconds: f64,
    pub sample_rate: u32,
}

/// The stem a track's name puts it in, if its name says.
pub fn role(track: &str) -> Option<&'static str> {
    let lower = track.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let any = |list: &[&str]| words.iter().any(|w| list.contains(w));
    if any(&["dialogue", "dialog", "dia", "dx", "voice", "voices", "vo", "voiceover", "narration", "narrator", "speech", "interview"]) {
        Some("dialogue")
    } else if any(&["music", "mx", "score", "song", "songs"]) {
        Some("music")
    } else if any(&["effects", "effect", "fx", "sfx", "foley", "ambience", "ambient", "atmos", "atmosphere"]) {
        Some("effects")
    } else {
        None
    }
}

fn number(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(default)
}

/// A track's name made safe as a file name.
fn file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(40).collect();
    if s.is_empty() { "track".into() } else { s }
}

/// The stems a timeline (docs/TIMELINE.md, version 1) gives, in the order dialogue, music,
/// effects, then other tracks as they come. Muted tracks and clips are left out.
pub fn plan(timeline: &Value) -> Result<Plan> {
    let tracks = timeline.get("tracks").and_then(Value::as_array).context("The edit has no tracks.")?;
    let rate = timeline.get("sample_rate").and_then(Value::as_u64).filter(|r| (8000..=192_000).contains(r)).unwrap_or(48_000) as u32;
    let mut seconds: f64 = 0.0;
    let mut stems: Vec<Stem> = ["dialogue", "music", "effects"].iter().map(|n| Stem { name: (*n).into(), tracks: vec![], clips: vec![] }).collect();
    for t in tracks {
        let audio = t.get("kind").and_then(Value::as_str) == Some("audio");
        let name = t.get("name").and_then(Value::as_str).or_else(|| t.get("id").and_then(Value::as_str)).unwrap_or("Audio").to_owned();
        let muted = t.get("muted").and_then(Value::as_bool).unwrap_or(false);
        let mut clips = Vec::new();
        for item in t.get("items").and_then(Value::as_array).into_iter().flatten() {
            let at = number(item, "at", 0.0).max(0.0);
            let clip = item.get("kind").and_then(Value::as_str) == Some("clip");
            let speed = number(item, "speed", 1.0);
            let speed = if speed > 0.0 { speed } else { 1.0 };
            let (src_in, out) = (number(item, "in", 0.0).max(0.0), number(item, "out", 0.0));
            let length = if clip { (out - src_in) / speed } else { number(item, "duration", 0.0) };
            seconds = seconds.max(at + length.max(0.0));
            if !audio || muted || !clip || out <= src_in || item.get("muted").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let Some(source) = item.get("source").and_then(Value::as_str) else { continue };
            let effects: Edits = item.get("effects").cloned().and_then(|e| serde_json::from_value(e).ok()).unwrap_or_default();
            if effects.mute {
                continue;
            }
            clips.push(Clip { source: source.to_owned(), src_in, out, at, speed, volume_db: number(item, "volume_db", 0.0), effects });
        }
        if !audio || clips.is_empty() {
            continue;
        }
        match role(&name) {
            Some(r) => {
                let s = stems.iter_mut().find(|s| s.name == r).expect("the three stems");
                s.tracks.push(name);
                s.clips.extend(clips);
            }
            None => {
                let mut n = file_name(&name);
                while stems.iter().any(|s| s.name.eq_ignore_ascii_case(&n)) {
                    n.push('_');
                }
                stems.push(Stem { name: n, tracks: vec![name], clips });
            }
        }
    }
    stems.retain(|s| !s.clips.is_empty());
    Ok(Plan { stems, seconds, sample_rate: rate })
}

/// The ffmpeg arguments for one stem: every clip cut, retimed, set and placed, mixed without
/// lowering any of them, padded to the edit's length, as 24-bit stereo WAV.
pub fn arguments(film: &Path, stem: &Stem, seconds: f64, rate: u32, out: &Path) -> Result<Vec<String>> {
    ensure!(!stem.clips.is_empty(), "The {} stem has no sound in it.", stem.name);
    ensure!(stem.clips.len() <= 256, "The {} stem has more than 256 clips; export it in parts.", stem.name);
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error"].map(String::from).to_vec();
    let mut g = Vec::new();
    for (k, c) in stem.clips.iter().enumerate() {
        let rel = Path::new(&c.source);
        ensure!(!c.source.is_empty() && !rel.is_absolute() && rel.components().all(|p| matches!(p, Component::Normal(_))), "{} is not a file in this film.", c.source);
        a.extend(["-i".into(), film.join(rel).to_string_lossy().into_owned()]);
        let mut f = vec![format!("atrim=start={:.6}:end={:.6}", c.src_in, c.out), "asetpts=PTS-STARTPTS".into()];
        f.extend(super::audio::tempo(c.speed));
        f.extend(crate::finish::audio_filter(&c.effects, c.seconds()));
        if c.volume_db.abs() > 0.01 {
            f.push(format!("volume={:.2}dB", c.volume_db.clamp(-60.0, 24.0)));
        }
        f.push(format!("aformat=sample_fmts=fltp:sample_rates={rate}:channel_layouts=stereo"));
        f.push(format!("adelay=delays={}:all=1", (c.at * 1000.0).round() as u64));
        g.push(format!("[{k}:a:0]{}[c{k}]", f.join(",")));
    }
    let inputs: String = (0..stem.clips.len()).map(|k| format!("[c{k}]")).collect();
    // Padded to the edit's length and cut there by `-t` (an atrim after adelay drops its silence).
    g.push(format!("{inputs}amix=inputs={}:normalize=0:dropout_transition=0,apad=whole_dur={seconds:.6}[stem]", stem.clips.len()));
    a.extend(["-filter_complex".into(), g.join(";"), "-map".into(), "[stem]".into(), "-t".into(), format!("{seconds:.6}")]);
    a.extend(["-c:a", "pcm_s24le", "-ar"].map(String::from));
    a.extend([rate.to_string(), "-ac".into(), "2".into(), out.to_string_lossy().into_owned()]);
    Ok(a)
}

/// The film's timeline, read as plain JSON.
pub fn timeline(film: &Path) -> Result<Value> {
    let file = film.join("edit").join("timeline.json");
    let text = std::fs::read_to_string(&file).map_err(|_| anyhow::anyhow!("This film has no edit timeline yet. Stems come from the edit's audio tracks."))?;
    serde_json::from_str(&text).context("The edit timeline could not be read.")
}

/// The next free stems folder: out/stems, then out/stems-2, ...
fn folder(film: &Path) -> PathBuf {
    let out = film.join("out");
    std::iter::once(out.join("stems")).chain((2..).map(|n| out.join(format!("stems-{n}")))).find(|p| !p.exists()).unwrap()
}

/// Write the film's stems into a new folder under out/ and return their paths in the film.
/// Clips whose source has no sound are left out; `progress` hears each stem's name as it starts.
pub fn export(ffmpeg: &Path, film: &Path, mut progress: impl FnMut(&str)) -> Result<Vec<String>> {
    let mut plan = plan(&timeline(film)?)?;
    for s in &mut plan.stems {
        let mut kept = Vec::new();
        for mut c in s.clips.drain(..) {
            let path = film.join(&c.source);
            ensure!(path.is_file(), "{} is missing from the film.", c.source);
            if crate::finish::probe(ffmpeg, &path).map(|p| p.audio).unwrap_or(false) {
                // Noise reduction listens to each clip's own quiet first, as Finish does.
                if c.effects.audio.cleanup > 1e-3 {
                    c.effects.ready.noise_floor = super::audio::noise_floor(ffmpeg, &path, c.src_in, c.out - c.src_in).ok().flatten();
                }
                kept.push(c);
            }
        }
        s.clips = kept;
    }
    plan.stems.retain(|s| !s.clips.is_empty());
    if plan.stems.is_empty() {
        bail!("The edit has no sound on its audio tracks.");
    }
    let dir = folder(film);
    std::fs::create_dir_all(&dir)?;
    let mut written = Vec::new();
    for s in &plan.stems {
        progress(&s.name);
        let out = dir.join(format!("{}.wav", s.name));
        let args = arguments(film, s, plan.seconds, plan.sample_rate, &out)?;
        let run = crate::finish::command(ffmpeg).args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).output().context("ffmpeg could not be started")?;
        if !run.status.success() {
            let said = String::from_utf8_lossy(&run.stderr);
            bail!("The {} stem could not be written: {}", s.name, said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no detail"));
        }
        written.push(out.strip_prefix(film).unwrap_or(&out).to_string_lossy().replace('\\', "/"));
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn timeline() -> Value {
        json!({
            "version": 1, "fps": 30, "width": 1920, "height": 1080, "sample_rate": 48000,
            "tracks": [
                { "id": "V1", "kind": "video", "name": "V1", "items": [
                    { "id": "v", "kind": "clip", "source": "assets/A.mov", "in": 0, "out": 10, "at": 0, "speed": 1 } ] },
                { "id": "A1", "kind": "audio", "name": "Dialogue", "items": [
                    { "id": "a", "kind": "clip", "source": "assets/A.mov", "in": 2, "out": 6, "at": 1.5, "speed": 2, "volume_db": -3, "effects": { "audio": { "highpass": 80 }, "fade_in": 0.5 } },
                    { "id": "b", "kind": "clip", "source": "assets/B.wav", "in": 0, "out": 3, "at": 5, "muted": true } ] },
                { "id": "A2", "kind": "audio", "name": "Music bed", "items": [
                    { "id": "m", "kind": "clip", "source": "assets/song.mp3", "in": 0, "out": 12, "at": 0 } ] },
                { "id": "A3", "kind": "audio", "name": "A3", "items": [
                    { "id": "c", "kind": "clip", "source": "assets/crowd.wav", "in": 0, "out": 4, "at": 8 } ] },
                { "id": "A4", "kind": "audio", "name": "SFX", "muted": true, "items": [
                    { "id": "s", "kind": "clip", "source": "assets/hit.wav", "in": 0, "out": 1, "at": 2 } ] },
                { "id": "T", "kind": "video", "name": "Titles", "items": [
                    { "id": "t", "kind": "title", "text": "End", "at": 13, "duration": 2 } ] }
            ]
        })
    }

    #[test]
    fn tracks_go_to_the_stem_their_name_says() {
        assert_eq!(role("Dialogue"), Some("dialogue"));
        assert_eq!(role("VO 2"), Some("dialogue"));
        assert_eq!(role("Music bed"), Some("music"));
        assert_eq!(role("SFX"), Some("effects"));
        assert_eq!(role("foley_hits"), Some("effects"));
        assert_eq!(role("A3"), None);
        assert_eq!(role("Volume"), None);
        let p = plan(&timeline()).unwrap();
        let names: Vec<&str> = p.stems.iter().map(|s| s.name.as_str()).collect();
        // The muted clip and the muted SFX track are left out; A3 is its own stem.
        assert_eq!(names, ["dialogue", "music", "A3"]);
        assert_eq!(p.stems[0].clips.len(), 1);
        assert_eq!(p.stems[0].tracks, ["Dialogue"]);
        // The edit runs to the end of its last item, the title at 13 + 2.
        assert_eq!(p.seconds, 15.0);
        assert_eq!(p.sample_rate, 48000);
        assert_eq!(p.stems[0].clips[0].seconds(), 2.0);
        assert_eq!(p.stems[0].clips[0].effects.audio.highpass, 80.0);
    }

    #[test]
    fn a_stem_is_each_clip_cut_set_and_placed() {
        let p = plan(&timeline()).unwrap();
        let a = arguments(Path::new("F"), &p.stems[0], p.seconds, p.sample_rate, Path::new("d.wav")).unwrap().join(" ");
        let src = Path::new("F").join("assets/A.mov");
        assert!(a.contains(&format!("-i {}", src.display())), "{a}");
        assert!(
            a.contains("[0:a:0]atrim=start=2.000000:end=6.000000,asetpts=PTS-STARTPTS,atempo=2,highpass=f=80:p=2,afade=t=in:st=0:d=0.500,volume=-3.00dB,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,adelay=delays=1500:all=1[c0]"),
            "{a}"
        );
        assert!(a.contains("[c0]amix=inputs=1:normalize=0:dropout_transition=0,apad=whole_dur=15.000000[stem] -map [stem] -t 15.000000 -c:a pcm_s24le -ar 48000 -ac 2 d.wav"), "{a}");
        // A source outside the film is refused.
        let mut bad = p.stems[1].clone();
        bad.clips[0].source = "../x.wav".into();
        assert!(arguments(Path::new("F"), &bad, 15.0, 48000, Path::new("m.wav")).is_err());
        // No timeline, no stems.
        let film = tempfile::tempdir().unwrap();
        assert!(super::timeline(film.path()).unwrap_err().to_string().contains("no edit timeline"));
        assert_eq!(folder(film.path()), film.path().join("out").join("stems"));
        std::fs::create_dir_all(film.path().join("out/stems")).unwrap();
        assert_eq!(folder(film.path()), film.path().join("out").join("stems-2"));
    }
}
