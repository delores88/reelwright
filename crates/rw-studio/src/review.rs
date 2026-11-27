//! The storyboard and audio review areas (BRIEF item 4), read from a film's
//! folder: `script.json` for the scenes and lines, `render/<scene>.mp4` for
//! each scene's picture, `voice/scenes/<scene>.wav` for its narration,
//! `voice/takes/` (rw-voice's stored takes, each with a sidecar naming its
//! text and seed) for every line's takes, `voice/timeline.json` for times, and
//! rw-core's `state.json` for which take was picked.
//!
//! This reader preserves the written script. The host can send the displayed
//! sentence revision and selected seed to the native film edit endpoint.

use crate::{
    Result, StudioError, library,
    media::{self, MediaRef},
    script::{self, Gate},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/* ------------------------------------------------------------ storyboard */

#[derive(Debug, Clone, Serialize)]
pub struct BoardScene {
    pub id: String,
    pub name: String,
    pub template: String,
    pub narration: Vec<String>,
    pub on_screen: Vec<String>,
    pub seconds: f64,
    pub estimated: bool,
    /// Where the scene starts in the narrated film, once voiced.
    pub start: Option<f64>,
    /// The scene's render, its poster frame, and its narration.
    pub render: Option<MediaRef>,
    pub poster: Option<MediaRef>,
    pub voice: Option<MediaRef>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Board {
    pub path: String,
    pub title: Option<String>,
    pub gate: Gate,
    pub seconds: f64,
    pub estimated: bool,
    pub rendered: u32,
    pub voiced: u32,
    pub scenes: Vec<BoardScene>,
}

/// The storyboard: one card a scene, with a poster frame made from each
/// scene's render when FFmpeg is at hand (cached in `.reelwright\posters`).
pub fn board(dir: &Path, ffmpeg: Option<&Path>) -> Result<Board> {
    let s = script::review_dir(dir)?;
    let timeline = script::read_json(&dir.join("voice").join("timeline.json"));
    let start_of = |id: &str| {
        timeline
            .as_ref()
            .and_then(|t| t.get("scenes"))
            .and_then(Value::as_array)
            .and_then(|l| l.iter().find(|x| x.get("id").and_then(Value::as_str) == Some(id)))
            .and_then(|x| x.get("start").and_then(Value::as_f64))
    };
    let scenes: Vec<BoardScene> = s
        .scenes
        .iter()
        .map(|sc| {
            let render = script::scene_file(dir, &["render"], &sc.id, "mp4").and_then(|p| media::reference(&p));
            let poster = match (&render, ffmpeg) {
                (Some(_), Some(ff)) => media::scene_poster(dir, &sc.id, ff).ok().flatten(),
                _ => None,
            };
            BoardScene {
                id: sc.id.clone(),
                name: sc.name.clone(),
                template: sc.template.clone(),
                narration: sc.lines.iter().map(|l| l.text.clone()).collect(),
                on_screen: sc.on_screen.clone(),
                seconds: sc.seconds,
                estimated: sc.estimated,
                start: start_of(&sc.id),
                voice: script::scene_file(dir, &["voice", "scenes"], &sc.id, "wav").and_then(|p| media::reference(&p)),
                render,
                poster,
            }
        })
        .collect();
    Ok(Board {
        path: s.path,
        title: s.title,
        gate: s.gate,
        seconds: s.seconds,
        estimated: s.estimated,
        rendered: scenes.iter().filter(|x| x.render.is_some()).count() as u32,
        voiced: scenes.iter().filter(|x| x.voice.is_some()).count() as u32,
        scenes,
    })
}

/* ------------------------------------------------------------ audio */

#[derive(Debug, Clone, Serialize)]
pub struct Take {
    /// rw-voice's seed for this take (7, 107, 207, ...).
    pub seed: u64,
    pub path: String,
    pub bytes: u64,
    pub modified_ms: u64,
    /// The take's length and its speech alone (no edge silence).
    pub seconds: Option<f64>,
    pub speech_seconds: Option<f64>,
    /// The take the film uses.
    pub picked: bool,
    /// 48 peaks, 0 to 100, for the waveform.
    pub peaks: Vec<u8>,
    /// Loudness of the take as RMS in dBFS.
    pub level_db: Option<f64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct AudioLine {
    /// rw-core's sentence id, once the film has been made.
    pub id: Option<String>,
    pub scene: String,
    /// 1-based, across the film.
    pub n: u32,
    pub text: String,
    /// Written revision to pass with an explicit take choice.
    pub written_sha256: String,
    pub words: u32,
    /// Words a minute of the picked take's speech.
    pub wpm: Option<f64>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub takes: Vec<Take>,
}
#[derive(Debug, Clone, Serialize)]
pub struct DictEntry {
    pub written: String,
    pub spoken: String,
}
/// A brand kit dictionary the film could use.
#[derive(Debug, Clone, Serialize)]
pub struct DictOption {
    /// "This project's brand kit" or "The shared brand kit".
    pub label: String,
    pub path: String,
    /// False until a pronunciation has been saved there; only an existing file can be chosen.
    pub exists: bool,
    pub entries: usize,
    pub in_use: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct AudioReview {
    pub path: String,
    pub title: Option<String>,
    pub voiced: bool,
    pub lines: Vec<AudioLine>,
    /// Words a minute over the whole film's speech, and the locked narrator's pace (docs/VOICE.md).
    pub wpm: Option<f64>,
    pub target_wpm: f64,
    /// The brand kit's pronunciation dictionary for this film, and where it is.
    pub dictionary: Vec<DictEntry>,
    pub dictionary_path: String,
    /// The dictionary the film itself uses (the engine's `pronunciation_dictionary` setting), or none.
    /// Saving a pronunciation writes the brand kit's file; the film uses a word only when this names it.
    pub dictionary_in_use: Option<String>,
    /// Dictionaries the owner can choose for this film: its project's brand kit and the shared one.
    pub dictionary_options: Vec<DictOption>,
    /// The film's narration as one file per scene, for "Play the whole film".
    pub film: Option<MediaRef>,
}

/// The locked narrator's pace, words a minute (docs/VOICE.md: 156 wpm).
pub const TARGET_WPM: f64 = 156.0;
/// At most this many take sidecars are read.
const TAKE_LIMIT: usize = 4000;

struct StoredTake {
    seed: u64,
    wav: PathBuf,
    result: Value,
    settings: Value,
}

/// Every stored take, by the text the narrator actually spoke.
fn takes_by_text(dir: &Path) -> BTreeMap<String, Vec<StoredTake>> {
    let mut out: BTreeMap<String, Vec<StoredTake>> = BTreeMap::new();
    let takes = dir.join("voice").join("takes");
    let Ok(rd) = fs::read_dir(&takes) else { return out };
    for e in rd.flatten().take(TAKE_LIMIT) {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let wav = p.with_extension("wav");
        let Some(side) = script::read_json(&p) else { continue };
        let (Some(text), Some(seed)) = (side.pointer("/identity/text").and_then(Value::as_str), side.pointer("/identity/seed").and_then(Value::as_u64)) else { continue };
        if wav.is_file() {
            let mut settings = side["identity"].clone();
            settings.as_object_mut().unwrap().remove("seed");
            out.entry(text.to_owned()).or_default().push(StoredTake {
                seed, wav, result: side["result"].clone(), settings,
            });
        }
    }
    for list in out.values_mut() {
        list.sort_by_key(|t| t.seed);
    }
    out
}

/// Peaks and RMS level of a PCM WAV (16, 24 or 32-bit integer, or 32-bit float; first channel).
pub fn wav_shape(path: &Path, bins: usize) -> Option<(Vec<u8>, f64)> {
    let mut f = fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > 64 * 1024 * 1024 {
        return None;
    }
    let mut b = Vec::new();
    f.read_to_end(&mut b).ok()?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = i + 8;
        let end = body.checked_add(len)?.min(b.len());
        if id == b"fmt " && len >= 16 {
            fmt = Some((u16::from_le_bytes([b[body], b[body + 1]]), u16::from_le_bytes([b[body + 2], b[body + 3]]), u16::from_le_bytes([b[body + 14], b[body + 15]])));
        } else if id == b"data" {
            data = Some(&b[body..end]);
        }
        i = body + len + (len & 1);
    }
    let (format, channels, bits) = fmt?;
    let data = data?;
    let width = (bits / 8) as usize;
    let frame = width * channels.max(1) as usize;
    if width == 0 || frame == 0 {
        return None;
    }
    let format = if format == 0xFFFE { if bits == 32 && width == 4 { 3 } else { 1 } } else { format };
    let sample = |s: &[u8]| -> f64 {
        match (format, width) {
            (1, 2) => i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0,
            (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f64 / 8_388_608.0,
            (1, 4) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2_147_483_648.0,
            (3, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
            _ => 0.0,
        }
    };
    let n = data.len() / frame;
    if n == 0 {
        return Some((vec![0; bins], -120.0));
    }
    let mut peaks = vec![0f64; bins];
    let mut sum = 0f64;
    for k in 0..n {
        let v = sample(&data[k * frame..k * frame + width]);
        sum += v * v;
        let bin = k * bins / n;
        peaks[bin] = peaks[bin].max(v.abs());
    }
    let top = peaks.iter().cloned().fold(0.0, f64::max).max(1e-6);
    let rms = (sum / n as f64).sqrt();
    Some((peaks.iter().map(|p| ((p / top) * 100.0).round() as u8).collect(), if rms > 0.0 { (20.0 * rms.log10() * 10.0).round() / 10.0 } else { -120.0 }))
}

/// The brand kit's pronunciation dictionary for a film: its project's
/// (`<Project>\.brand-kit\pronunciation.json`), or the shared one at the
/// Library's top (`.brand-kit\pronunciation.json`) for a film in no project.
/// Dot folders are not films or projects to the Library.
pub fn dictionary_path(root: &Path, film: &Path) -> PathBuf {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let film = fs::canonicalize(film).unwrap_or_else(|_| film.to_path_buf());
    let base = match film.parent() {
        Some(parent) if parent != root && parent.starts_with(&root) => parent.to_path_buf(),
        _ => root,
    };
    PathBuf::from(library::display(&base)).join(".brand-kit").join("pronunciation.json")
}

/// The dictionaries a film may be given, by label: its project's brand kit
/// (when it is in a project) and the shared one at the Library's top.
pub fn dictionary_choices(root: &Path, film: &Path) -> Vec<(&'static str, PathBuf)> {
    let own = dictionary_path(root, film);
    let shared = dictionary_path(root, &root.join("loose film"));
    if own == shared {
        vec![("The shared brand kit", shared)]
    } else {
        vec![("This project's brand kit", own), ("The shared brand kit", shared)]
    }
}

/// The path the film's state names as its pronunciation dictionary.
pub fn dictionary_in_use(dir: &Path) -> Option<String> {
    let state = script::read_json(&dir.join("state.json"))?;
    state.pointer("/settings/pronunciation_dictionary/value")?.as_str().map(|p| library::display(Path::new(p)))
}

pub fn same_file(a: &str, b: &str) -> bool {
    a.replace('/', "\\").eq_ignore_ascii_case(&b.replace('/', "\\"))
}

pub fn dictionary(path: &Path) -> Vec<DictEntry> {
    script::read_json(path)
        .and_then(|d| d.get("entries").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|e| Some(DictEntry { written: e.get("written")?.as_str()?.to_owned(), spoken: e.get("spoken")?.as_str()?.to_owned() }))
        .collect()
}

/// Every narration line with its takes, pace and level.
pub fn audio(root: &Path, dir: &Path) -> Result<AudioReview> {
    let s = script::review_dir(dir)?;
    let state = script::read_json(&dir.join("state.json")).unwrap_or(Value::Null);
    let timeline = script::read_json(&dir.join("voice").join("timeline.json"));
    // rw-core's record of the voice stage names the take each sentence uses.
    let mut picks = BTreeMap::new();
    for p in state.pointer("/stages/voice/report/picks").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(scene), Some(n)) = (p.get("scene").and_then(Value::as_str), p.get("sentence").and_then(Value::as_u64)) {
            picks.insert((scene, n), p);
        }
    }
    let stored = takes_by_text(dir);
    let mut lines = Vec::new();
    let (mut words_all, mut speech_all) = (0u32, 0f64);
    for sc in &s.scenes {
        let tl = timeline
            .as_ref()
            .and_then(|t| t.get("scenes"))
            .and_then(Value::as_array)
            .and_then(|l| l.iter().find(|x| x.get("id").and_then(Value::as_str) == Some(&sc.id)));
        for (k, l) in sc.lines.iter().enumerate() {
            let row = picks.get(&(sc.id.as_str(), k as u64 + 1)).copied()
                .filter(|p| p["text"].as_str().is_none_or(|written| written == l.text));
            // Old receipts only named the seed. Trust a spoken spelling only
            // when its recorded written sentence still identifies this line.
            let spoken = row.filter(|r| r["text"] == l.text)
                .and_then(|r| r["spoken_text"].as_str()).unwrap_or(&l.text);
            let stored = stored.get(spoken).map(Vec::as_slice).unwrap_or(&[]);
            // Only sibling takes of the same voice/model/settings are selectable.
            // A relocated film uses the recorded leaf in its own takes folder.
            let take_name = row.and_then(|r| r["take"].as_str()).and_then(|s| Path::new(s).file_name());
            let family = take_name.and_then(|name| stored.iter().find(|t| t.wav.file_name() == Some(name)));
            let mut list: Vec<_> = stored.iter().filter(|t| {
                take_name.is_none() || family.is_some_and(|base| base.settings == t.settings)
            }).collect();
            let written_sha256 = rw_core::project::digest(&Value::String(l.text.clone()))
                .expect("a JSON string has a canonical encoding");
            let choice = l.id.as_ref().map(|id| &state["settings"]["voice_takes"]["value"][&sc.id][id]);
            let pick = choice.filter(|c| c["written_sha256"] == written_sha256)
                .and_then(|c| c["seed"].as_u64())
                .or_else(|| row.and_then(|r| r["take_seed"].as_u64()));
            let chosen = pick.filter(|p| list.iter().any(|t| t.seed == *p))
                .or_else(|| list.first().map(|t| t.seed));
            if let Some(i) = list.iter().position(|t| Some(t.seed) == chosen).filter(|i| *i >= 6) {
                list.swap(5, i);
            }
            let takes: Vec<Take> = list.into_iter().take(6)
                .map(|t| {
                    let (seed, wav, result) = (t.seed, &t.wav, &t.result);
                    let shape = wav_shape(wav, 48);
                    let meta = media::reference(wav);
                    Take {
                        seed,
                        path: library::display(wav),
                        bytes: meta.as_ref().map_or(0, |m| m.bytes),
                        modified_ms: meta.as_ref().map_or(0, |m| m.modified_ms),
                        seconds: result.get("wav_seconds").and_then(Value::as_f64),
                        speech_seconds: result.get("speech_seconds").and_then(Value::as_f64),
                        picked: Some(seed) == chosen,
                        level_db: shape.as_ref().map(|s| s.1),
                        peaks: shape.map(|s| s.0).unwrap_or_default(),
                    }
                })
                .collect();
            let speech = takes.iter().find(|t| t.picked).and_then(|t| t.speech_seconds);
            if let Some(sp) = speech.filter(|s| *s > 0.0) {
                words_all += l.words;
                speech_all += sp;
            }
            let span = tl.and_then(|t| t.get("sentences")?.as_array()?.get(k).cloned());
            lines.push(AudioLine {
                id: l.id.clone(),
                scene: sc.id.clone(),
                n: lines.len() as u32 + 1,
                text: l.text.clone(),
                written_sha256,
                words: l.words,
                wpm: speech.filter(|s| *s > 0.0).map(|sp| (l.words as f64 / sp * 60.0).round()),
                start: span.as_ref().and_then(|x| x.get("start").and_then(Value::as_f64)),
                end: span.as_ref().and_then(|x| x.get("end").and_then(Value::as_f64)),
                takes,
            });
        }
    }
    let dict = dictionary_path(root, dir);
    let in_use = dictionary_in_use(dir);
    let options = dictionary_choices(root, dir)
        .into_iter()
        .map(|(label, path)| {
            let shown = library::display(&path);
            DictOption { label: label.to_owned(), exists: path.is_file(), entries: dictionary(&path).len(), in_use: in_use.as_deref().is_some_and(|u| same_file(u, &shown)), path: shown }
        })
        .collect();
    Ok(AudioReview {
        dictionary_in_use: in_use,
        dictionary_options: options,
        path: s.path,
        title: s.title,
        voiced: lines.iter().any(|l| !l.takes.is_empty()),
        wpm: (speech_all > 0.0).then(|| (words_all as f64 / speech_all * 60.0).round()),
        target_wpm: TARGET_WPM,
        dictionary: dictionary(&dict),
        dictionary_path: library::display(&dict),
        film: media::reference(&dir.join("out").join("film.mp4")),
        lines,
    })
}

/// Refuse a scene id that is not a plain id.
pub fn check_scene(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
        return Err(StudioError::refused("That is not one of the film's scenes."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav24(samples: &[f64]) -> Vec<u8> {
        let mut data = Vec::new();
        for s in samples {
            let v = (s * 8_388_607.0) as i32;
            data.extend_from_slice(&v.to_le_bytes()[..3]);
        }
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&48000u32.to_le_bytes());
        b.extend_from_slice(&(48000u32 * 3).to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    #[test]
    fn spoken_take_lookup_requires_its_written_line_and_displays_the_user_choice() {
        let root = tempfile::tempdir().unwrap();
        let film = root.path().join("Lamp");
        let takes = film.join("voice/takes");
        fs::create_dir_all(&takes).unwrap();
        fs::write(film.join("brief.md"), "Lamp.").unwrap();
        let line = "The LED is lit.";
        let spoken = "The ell ee dee is lit.";
        let mut script = serde_json::json!({"title":"Lamp","scenes":[{"id":"s01","template":"title",
            "params":{"title":"Lamp"},"narration":[line],"sentence_ids":["old.line"]}]});
        fs::write(film.join("script.json"), script.to_string()).unwrap();
        for seed in [7,107,207] {
            let base = takes.join(format!("take-{seed}"));
            fs::write(base.with_extension("json"), serde_json::json!({"identity":{"seed":seed,"text":spoken,"voice":if seed == 207 {"B"} else {"A"}}}).to_string()).unwrap();
            fs::write(base.with_extension("wav"), wav24(&[0.25, -0.25])).unwrap();
        }
        let revision = rw_core::project::digest(&Value::String(line.into())).unwrap();
        let state = serde_json::json!({"stages":{"voice":{"report":{"picks":[
            {"scene":"s01","sentence":1,"take_seed":7,"take":"take-7.wav","text":line,"spoken_text":spoken}]}}},
            "settings":{"voice_takes":{"value":{"s01":{"old.line":{"seed":107,"written_sha256":revision}}}}}});
        fs::write(film.join("state.json"), state.to_string()).unwrap();
        let a = audio(root.path(), &film).unwrap();
        assert_eq!(a.lines[0].text, line);
        assert_eq!(a.lines[0].written_sha256, revision);
        assert_eq!(a.lines[0].takes.len(), 2);
        assert!(a.lines[0].takes[1].picked && !a.lines[0].takes[0].picked);
        script["scenes"][0]["narration"][0] = Value::String("The light is off.".into());
        fs::write(film.join("script.json"), script.to_string()).unwrap();
        assert!(audio(root.path(), &film).unwrap().lines[0].takes.is_empty());
    }

    #[test]
    fn takes_lines_and_the_dictionary_place() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rw-review-{}-{nanos}", std::process::id()));
        let film = root.join("Retail").join("Film");
        fs::create_dir_all(film.join("voice").join("takes")).unwrap();
        fs::write(root.join("Retail").join("project.json"), "{}").unwrap();
        fs::write(film.join("brief.md"), "b").unwrap();
        fs::write(film.join("script.json"), r#"{"title":"T","scenes":[{"id":"s01","template":"title","params":{"title":"Hi"},"narration":["Every SKU counts."],"sentence_ids":["s01-n001"]}]}"#).unwrap();
        // Two takes of the line (seeds 7 and 107); rw-core picked 107.
        let half: Vec<f64> = (0..4800).map(|i| if i < 2400 { 0.5 } else { 0.0 }).collect();
        for (seed, stem) in [(7, "take-a"), (107, "take-b")] {
            fs::write(film.join("voice/takes").join(format!("{stem}.wav")), wav24(&half)).unwrap();
            fs::write(film.join("voice/takes").join(format!("{stem}.json")), format!(r#"{{"identity":{{"text":"Every SKU counts.","seed":{seed}}},"result":{{"wav_seconds":0.1,"speech_seconds":1.2}}}}"#)).unwrap();
        }
        fs::write(film.join("state.json"), r#"{"stages":{"voice":{"report":{"picks":[{"scene":"s01","sentence":1,"take_seed":107}]}}}}"#).unwrap();
        let dict = dictionary_path(&root, &film);
        assert!(dict.ends_with("Retail\\.brand-kit\\pronunciation.json") || dict.ends_with("Retail/.brand-kit/pronunciation.json"), "{}", dict.display());
        fs::create_dir_all(dict.parent().unwrap()).unwrap();
        fs::write(&dict, r#"{"entries":[{"written":"SKU","spoken":"skew"}]}"#).unwrap();
        let a = audio(&root, &film).unwrap();
        assert_eq!(a.lines.len(), 1);
        let l = &a.lines[0];
        assert_eq!(l.takes.len(), 2);
        assert!(l.takes[1].picked && !l.takes[0].picked && l.takes[1].seed == 107);
        assert_eq!(l.wpm, Some(150.0));
        assert_eq!(l.takes[0].peaks.len(), 48);
        assert_eq!(l.takes[0].peaks[0], 100);
        assert_eq!(*l.takes[0].peaks.last().unwrap(), 0);
        let db = l.takes[0].level_db.unwrap();
        assert!((db - (-9.0)).abs() < 0.2, "{db}");
        assert_eq!(a.dictionary.len(), 1);
        // Which dictionary applies: none until the film's own setting names one.
        assert_eq!(a.dictionary_in_use, None);
        assert_eq!(a.dictionary_options.len(), 2);
        assert!(a.dictionary_options[0].label.starts_with("This project") && a.dictionary_options[0].exists && a.dictionary_options[0].entries == 1 && !a.dictionary_options[0].in_use);
        assert!(!a.dictionary_options[1].exists, "the shared dictionary has not been made");
        fs::write(film.join("state.json"), format!(r#"{{"settings":{{"pronunciation_dictionary":{{"value":{},"source":"user","pinned":true}}}}}}"#, serde_json::to_string(&a.dictionary_path).unwrap())).unwrap();
        let b2 = audio(&root, &film).unwrap();
        assert!(b2.dictionary_in_use.is_some() && b2.dictionary_options[0].in_use && !b2.dictionary_options[1].in_use);
        let b = board(&film, None).unwrap();
        assert_eq!(b.scenes.len(), 1);
        assert!(b.scenes[0].render.is_none() && b.scenes[0].poster.is_none());
        let shared = dictionary_path(&root, &root.join("Loose film"));
        assert!(shared.parent().unwrap().ends_with(".brand-kit"));
        assert!(check_scene("s01").is_ok() && check_scene("..\\x").is_err());
        let _ = fs::remove_dir_all(root);
    }
}
