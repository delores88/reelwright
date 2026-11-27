//! Captions use integer milliseconds from the start of each scene. Grouping is
//! shared by subtitles and the renderer so both display the same approved text.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
pub struct Track {
    pub format: u32,
    pub aligner: String,
    pub script_sha256: String,
    pub timeline_sha256: String,
    pub audio_sha256: BTreeMap<String, String>,
    pub exports: BTreeMap<String, String>,
    pub scenes: Vec<Scene>,
}

#[derive(Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub start_ms: u64,
    pub sentences: Vec<Vec<Word>>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Word {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Cue {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl Scene {
    pub fn cues(&self) -> Vec<Cue> {
        let mut cues = Vec::new();
        for sentence in &self.sentences {
            let mut cue: Option<Cue> = None;
            for word in sentence {
                if let Some(previous) = &mut cue {
                    if previous.text.chars().count() + 1 + word.text.chars().count() <= 38
                        && word.start_ms.saturating_sub(previous.end_ms) < 450
                        && word.end_ms.saturating_sub(previous.start_ms) <= 3200
                    {
                        previous.text.push(' ');
                        previous.text.push_str(&word.text);
                        previous.end_ms = word.end_ms;
                        continue;
                    }
                    cues.extend(cue.take());
                }
                cue = Some(Cue {
                    text: word.text.clone(),
                    start_ms: word.start_ms,
                    end_ms: word.end_ms,
                });
            }
            cues.extend(cue);
        }
        cues
    }
}
