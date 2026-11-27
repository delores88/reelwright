use crate::{
    audio::{self, RATE},
    disk,
};
use anyhow::{Context, Result, bail, ensure};
use fs2::FileExt;
use hound::WavReader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufReader, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Label {
    #[default]
    JustAudio,
    Pronunciation {
        word: String,
    },
    Sound,
    Note {
        position_ms: u64,
    },
}
impl Label {
    fn slug(&self) -> &'static str {
        match self {
            Self::JustAudio => "audio",
            Self::Pronunciation { .. } => "pronunciation",
            Self::Sound => "sound",
            Self::Note { .. } => "note",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordTiming {
    pub word: String,
    pub start_ms: u64,
    pub end_ms: u64,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Annotation {
    pub label: Label,
    pub description: String,
    pub transcript: Option<String>,
    pub words: Vec<WordTiming>,
}
impl Annotation {
    fn validate(&self, brand: bool, duration_ms: u64) -> Result<()> {
        if brand {
            ensure!(
                matches!(&self.label, Label::Pronunciation { .. }),
                "brand-kit recordings require a pronunciation label"
            );
        }
        if let Label::Pronunciation { word } = &self.label {
            ensure!(!word.trim().is_empty(), "pronunciation needs a word");
        }
        let mut previous = 0;
        for word in &self.words {
            ensure!(
                !word.word.trim().is_empty()
                    && previous <= word.start_ms
                    && word.start_ms < word.end_ms
                    && word.end_ms <= duration_ms,
                "invalid word timing for this clip"
            );
            previous = word.end_ms;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clip {
    pub schema_version: u8,
    pub id: String,
    pub created_ms: u64,
    pub device: String,
    pub original_rate: u32,
    pub original_channels: u16,
    pub sample_rate: u32,
    pub frames: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stalled_at_limit_seconds: Option<u32>,
    pub trim_start_frame: u32,
    pub trim_end_frame: u32,
    pub waveform: Vec<f32>,
    pub annotation: Annotation,
}
#[derive(Debug, Clone, Copy)]
pub enum Destination {
    Chat,
    Note,
    Pronunciation,
    SoundClip,
    SoundReference,
    Local,
}
#[derive(Clone)]
pub struct Store {
    dir: disk::Dir,
    edits: disk::Dir,
    brand: bool,
}
fn valid_id(id: &str) -> bool {
    let mut parts = id.split('-');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(time), Some("audio" | "pronunciation" | "note" | "sound"), Some(nonce), None) => {
            !time.is_empty()
                && time.len() <= 20
                && time.bytes().all(|b| b.is_ascii_digit())
                && nonce.len() == 32
                && nonce.bytes().all(|b| b.is_ascii_hexdigit())
        }
        _ => false,
    }
}
fn recording_wav(path: &Path, expected: u32) -> Result<audio::Reader> {
    let file = disk::regular(path, false, false, false)?;
    let actual = file.metadata()?.len();
    let reader = WavReader::new(BufReader::new(file))?;
    let spec = reader.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == RATE
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
            && reader.duration() == expected
            && actual >= 44 + 2 * u64::from(expected),
        "recording bytes do not match the sidecar"
    );
    Ok(reader)
}
// Compare every selected PCM frame. A same-size WAV or matching peak bins
// alone cannot establish that this cache contains the requested audio.
fn matches_selection(
    original: &mut audio::Reader,
    cached: &File,
    start: u32,
    end: u32,
) -> Result<bool> {
    let Ok(mut edit) = WavReader::new(BufReader::new(cached)) else {
        return Ok(false);
    };
    if edit.spec() != original.spec() || edit.duration() != end - start {
        return Ok(false);
    }
    original.seek(start)?;
    let mut selected = original.samples::<i16>();
    let mut actual = edit.samples::<i16>();
    for _ in start..end {
        let expected = selected.next().context("short original recording")??;
        if !matches!(actual.next(), Some(Ok(sample)) if sample == expected) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn local_path(root: &Path) -> Result<PathBuf> {
    let root = std::path::absolute(root)?;
    ensure!(
        !root.components().any(|c| c == Component::ParentDir),
        "parent paths are not recording destinations"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let drive = match root.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
                _ => bail!("choose a local drive for recordings"),
            },
            _ => bail!("choose a local drive for recordings"),
        };
        let drive_root = [u16::from(drive), u16::from(b':'), 92, 0];
        // SAFETY: drive_root is a live nul-terminated UTF-16 root path.
        let kind =
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(drive_root.as_ptr()) };
        ensure!(
            matches!(kind, 2 | 3 | 6),
            "choose a local writable drive for recordings"
        );
    }
    Ok(root)
}
impl Store {
    pub fn open(root: &Path, brand_kit: bool) -> Result<Self> {
        let root = disk::Dir::root(&local_path(root)?, false)?;
        let parent = if brand_kit {
            root.sub(Path::new("pronunciation"), true)?
        } else {
            root
        };
        let dir = parent.sub(Path::new("recordings"), true)?.for_publish()?;
        let edits = dir.sub(Path::new(".edits"), true)?.for_publish()?;
        Ok(Self {
            dir,
            edits,
            brand: brand_kit,
        })
    }
    pub(crate) fn temporary(&self) -> Result<NamedTempFile> {
        Ok(tempfile::Builder::new()
            .prefix(".record-")
            .tempfile_in(self.dir.path())?)
    }
    fn lock(&self) -> Result<File> {
        let file = disk::regular(&self.dir.path().join(".recordings.lock"), true, false, true)?;
        file.lock_exclusive()?;
        Ok(file)
    }
    pub(crate) fn validate_annotation(&self, annotation: &Annotation) -> Result<()> {
        annotation.validate(self.brand, u64::MAX)
    }
    fn sidecar(&self, id: &str) -> PathBuf {
        self.dir.path().join(format!("{id}.json"))
    }
    fn original(&self, id: &str) -> PathBuf {
        self.dir.path().join(format!("{id}.wav"))
    }
    fn write_sidecar(&self, clip: &Clip, new: bool) -> Result<()> {
        let path = self.sidecar(&clip.id);
        let mut temp = self.temporary()?;
        // studio-library indexes these two display fields directly from the adjacent JSON.
        let mut sidecar = serde_json::to_value(clip)?;
        sidecar["label"] = match &clip.annotation.label {
            Label::JustAudio => "Just audio",
            Label::Pronunciation { .. } => "Pronunciation",
            Label::Sound => "Sound I need",
            Label::Note { .. } => "Note for the film",
        }
        .into();
        sidecar["description"] = clip.annotation.description.clone().into();
        serde_json::to_writer_pretty(temp.as_file_mut(), &sidecar)?;
        temp.as_file_mut().write_all(b"\n")?;
        temp.as_file().sync_all()?;
        if new {
            temp.persist_noclobber(path)?;
        } else {
            disk::snapshot_file(&path)?;
            temp.persist(path)?;
        }
        Ok(())
    }
    pub(crate) fn save(
        &self,
        wav: NamedTempFile,
        device: String,
        rate: u32,
        channels: u16,
        mut annotation: Annotation,
        stalled_at_limit_seconds: Option<u32>,
    ) -> Result<Clip> {
        let _lock = self.lock()?;
        wav.as_file().sync_all()?;
        let mut reader = WavReader::new(BufReader::new(wav.reopen()?))?;
        let frames = reader.duration();
        ensure!(frames > 0, "no input frames received");
        if stalled_at_limit_seconds.is_some() {
            annotation.words.retain(|w| w.end_ms <= ms(frames));
        }
        annotation.validate(self.brand, ms(frames))?;
        let waveform = audio::peaks(&mut reader, 0, frames)?;
        drop(reader);
        let created_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let id = format!(
            "{created_ms}-{}-{}",
            annotation.label.slug(),
            Uuid::new_v4().simple()
        );
        let clip = Clip {
            schema_version: 1,
            id,
            created_ms,
            device,
            original_rate: rate,
            original_channels: channels,
            sample_rate: RATE,
            frames,
            stalled_at_limit_seconds,
            trim_start_frame: 0,
            trim_end_frame: frames,
            waveform,
            annotation,
        };
        // The WAV is the visibility marker for both Recorder and Library.
        self.write_sidecar(&clip, true)?;
        if let Err(error) = wav.persist_noclobber(self.original(&clip.id)) {
            let _ = fs::remove_file(self.sidecar(&clip.id));
            return Err(error.into());
        }
        Ok(clip)
    }
    fn load(&self, id: &str) -> Result<Clip> {
        ensure!(valid_id(id), "invalid recording ID");
        let sidecar = self.sidecar(id);
        let clip: Clip = serde_json::from_reader(BufReader::new(disk::regular(
            &sidecar, false, false, false,
        )?))?;
        ensure!(
            clip.schema_version == 1
                && clip.id == id
                && clip.sample_rate == RATE
                && clip.trim_start_frame < clip.trim_end_frame
                && clip.trim_end_frame <= clip.frames,
            "invalid recording sidecar"
        );
        clip.annotation
            .validate(self.brand, ms(clip.trim_end_frame - clip.trim_start_frame))?;
        recording_wav(&self.original(id), clip.frames)?;
        Ok(clip)
    }
    pub fn get(&self, id: &str) -> Result<Clip> {
        let _lock = self.lock()?;
        self.load(id)
    }
    pub fn list(&self) -> Result<Vec<Clip>> {
        let _lock = self.lock()?;
        let mut items = Vec::new();
        for entry in fs::read_dir(self.dir.path())? {
            let p = entry?.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
                let Some(id) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if valid_id(id) && self.sidecar(id).try_exists()? {
                    items.push(self.load(id)?);
                }
            }
        }
        items.sort_by_key(|c| std::cmp::Reverse(c.created_ms));
        Ok(items)
    }
    pub fn annotate(&self, id: &str, annotation: Annotation) -> Result<Clip> {
        let _lock = self.lock()?;
        let mut clip = self.load(id)?;
        annotation.validate(self.brand, ms(clip.trim_end_frame - clip.trim_start_frame))?;
        clip.annotation = annotation;
        self.write_sidecar(&clip, false)?;
        Ok(clip)
    }
    fn effective_path(&self, clip: &Clip) -> Result<PathBuf> {
        if clip.trim_start_frame == 0 && clip.trim_end_frame == clip.frames {
            return Ok(self.original(&clip.id));
        }
        let start = clip.trim_start_frame;
        let end = clip.trim_end_frame;
        let path = self
            .edits
            .path()
            .join(format!("{}-{start}-{end}.wav", clip.id));
        let mut original = recording_wav(&self.original(&clip.id), clip.frames)?;
        let existing = match fs::symlink_metadata(&path) {
            Ok(_) => Some(disk::snapshot_file(&path)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(cached) = &existing {
            if matches_selection(&mut original, cached, start, end)? {
                return Ok(path);
            }
        }
        let temp = self.temporary()?;
        let mut writer = audio::writer(temp.reopen()?)?;
        original.seek(start)?;
        let mut samples = original.samples::<i16>();
        for _ in start..end {
            writer.write_sample(samples.next().context("short original recording")??)?;
        }
        writer.finalize()?;
        temp.as_file().sync_all()?;
        if existing.is_some() {
            // Windows replacement requires closing our validation handle. Both
            // directories stay pinned; rename replaces the cache entry itself.
            drop(existing);
            temp.persist(&path)
                .context("replace incorrect cached trim")?;
        } else {
            temp.persist_noclobber(&path)?;
        }
        Ok(path)
    }
    pub fn trim(&self, id: &str, start_frame: u32, end_frame: u32) -> Result<Clip> {
        let _lock = self.lock()?;
        let mut clip = self.load(id)?;
        ensure!(
            start_frame < end_frame && end_frame <= clip.frames,
            "invalid trim bounds"
        );
        if start_frame == clip.trim_start_frame && end_frame == clip.trim_end_frame {
            self.effective_path(&clip)?;
            return Ok(clip);
        }
        let mut reader = recording_wav(&self.original(id), clip.frames)?;
        clip.trim_start_frame = start_frame;
        clip.trim_end_frame = end_frame;
        clip.waveform = audio::peaks(&mut reader, start_frame, end_frame)?;
        clip.annotation.transcript = None;
        clip.annotation.words.clear();
        self.effective_path(&clip)?;
        self.write_sidecar(&clip, false)?;
        Ok(clip)
    }
    /// Build the native ranking request; the caller selects candidates and starts synthesis.
    pub fn pronunciation_rank_request(
        &self,
        id: &str,
        candidates: Vec<String>,
        out_dir: PathBuf,
        narrator: rw_pronounce::rank::Narrator,
    ) -> Result<rw_pronounce::rank::RankRequest> {
        let _lock = self.lock()?;
        let clip = self.load(id)?;
        let Label::Pronunciation { word } = &clip.annotation.label else {
            bail!("recording is not a pronunciation reference");
        };
        ensure!(
            !candidates.is_empty() && candidates.iter().all(|c| !c.trim().is_empty()),
            "provide candidate spellings"
        );
        let reference = self.effective_path(&clip)?;
        let (trim_start, trim_end) = word_range(&clip.annotation, word)?;
        Ok(rw_pronounce::rank::RankRequest {
            reference,
            ffmpeg: None,
            word: word.clone(),
            trim_start,
            trim_end,
            candidates,
            out_dir,
            narrator,
        })
    }
    pub fn route(&self, id: &str, to: Destination) -> Result<Value> {
        let _lock = self.lock()?;
        let clip = self.load(id)?;
        let path = self.effective_path(&clip)?;
        let annotation = &clip.annotation;
        let route = match (to, &annotation.label) {
            (Destination::Local, _) => json!({"target":"local"}),
            (Destination::Chat, _) => {
                json!({"target":"chat_attachment","attachment_paths":[path],"media_type":"audio/wav",
                       "composer_context":{"clip_path":path,"label":annotation.label,"description":annotation.description,"transcript":annotation.transcript}})
            }
            (Destination::Note, Label::Note { position_ms }) => {
                json!({"target":"film_note","position_ms":position_ms,"transcription":if annotation.transcript.is_some() {"available"} else {"pending"}})
            }
            (Destination::Pronunciation, Label::Pronunciation { word }) => {
                let (start, end) = word_range(annotation, word)?;
                json!({"target":"pronunciation_reference","word":word,"candidate_reference":path,"trim_start_seconds":start,"trim_end_seconds":end})
            }
            (Destination::SoundClip, Label::Sound) => {
                json!({"target":"sound","use":"use_clip","clip_path":path,"requested_processing":["noise_reduction","level_to_mix"]})
            }
            (Destination::SoundReference, Label::Sound) => {
                json!({"target":"sound","use":"match_reference","reference_path":path})
            }
            _ => bail!("recording label does not match destination"),
        };
        Ok(
            json!({"schema_version":1,"id":clip.id,"path":path,"original_path":self.original(id),"duration_ms":ms(clip.trim_end_frame-clip.trim_start_frame),"annotation":annotation,"route":route}),
        )
    }
}
fn word_range(annotation: &Annotation, word: &str) -> Result<(Option<f64>, Option<f64>)> {
    let mut matches = annotation
        .words
        .iter()
        .filter(|w| w.word.to_lowercase() == word.to_lowercase());
    let Some(timing) = matches.next() else {
        ensure!(
            annotation.words.is_empty(),
            "no timing matches '{word}'; select the intended audio with Trim or supply its word timing"
        );
        return Ok((None, None));
    };
    ensure!(
        matches.next().is_none(),
        "word occurs more than once; trim to the intended occurrence"
    );
    Ok((
        Some(timing.start_ms as f64 / 1000.0),
        Some(timing.end_ms as f64 / 1000.0),
    ))
}
pub(crate) fn ms(frames: u32) -> u64 {
    u64::from(frames) * 1000 / u64::from(RATE)
}
