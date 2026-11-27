//! The narrator as the app uses it: one locked voice, takes by seed, a take cache that cannot
//! hand back audio made from other text or settings, and scene joining with the film's gaps.
//!
//! Nothing here knows a developer path. The weights folder, the voice embedding and the output
//! folder all come from the caller, and every file this module writes is named by this module
//! from safe characters, directly inside the output folder it was given.

use crate::audio::{self, OUT_SR};
use crate::model::{Backend, MingTts};
use crate::take::{self, NoiseSource, PlannedChunk, Take};
use anyhow::{Context, Result, anyhow};
use candle_core::Tensor;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Raise this whenever a code change alters the numbers the engine produces (a kernel, an
/// order of additions, a text rule that changes what the model is given). It is part of every
/// take's identity, so takes stored by an older revision are voiced again instead of reused.
/// 2: every linear layer through the fixed-order kernel (run-to-run identical audio).
pub const ARITHMETIC_REVISION: u32 = 2;

/// The locked delivery instruction (docs/VOICE.md, section 1).
pub const DELIVERY: &str = "Confident, curious science-explainer narration. Natural conversational pace, warm, crisp diction, engaged but not theatrical.";

/// The narrator's identity: the 192-value CAM++ embedding of the anchor recording.
#[derive(Clone)]
pub struct Voice {
    embedding: Vec<f32>,
}

impl Voice {
    pub fn from_values(embedding: Vec<f32>) -> Result<Self> {
        if embedding.len() != 192 || embedding.iter().any(|v| !v.is_finite()) {
            return Err(anyhow!("a voice embedding is 192 finite numbers; got {}", embedding.len()));
        }
        Ok(Self { embedding })
    }

    /// Read the anchor file tts_ming.py wrote (`{"spk_emb": [192 numbers], ...}`).
    pub fn from_anchor_file(path: &Path) -> Result<Self> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).with_context(|| format!("reading the voice file {}", path.display()))?)
            .with_context(|| format!("parsing the voice file {}", path.display()))?;
        let arr = v["spk_emb"].as_array().ok_or_else(|| anyhow!("{} has no spk_emb list", path.display()))?;
        let vals: Option<Vec<f32>> = arr.iter().map(|x| x.as_f64().map(|f| f as f32)).collect();
        Self::from_values(vals.ok_or_else(|| anyhow!("{}: spk_emb must hold numbers only", path.display()))?)
    }

    pub fn values(&self) -> &[f32] {
        &self.embedding
    }
}

pub struct Options {
    /// Folder with `model.safetensors`, `tokenizer.json` and `config.json`.
    pub weights_dir: PathBuf,
    pub voice: Voice,
    pub backend: Backend,
    /// CPU threads for the model. 6 measured best on a 16-core laptop; more was slower.
    pub threads: usize,
    /// The model revision the caller installed (for example the component catalog's id). It is
    /// recorded in every take's identity next to this crate's own fingerprint of the files.
    pub revision: Option<String>,
}

pub struct Narrator {
    model: MingTts,
    pool: rayon::ThreadPool,
    voice: Voice,
    identity: Value,
    pub load_seconds: f64,
}

/// A take on disk, new or reused.
pub struct StoredTake {
    pub wav: PathBuf,
    pub sidecar: PathBuf,
    /// True when an earlier take with exactly this identity was found and nothing was generated.
    pub reused: bool,
    /// 48 kHz mono as the WAV file holds it.
    pub wave48: Vec<f32>,
    /// The sidecar's `result` object: chunks with steps and seconds, speech seconds, timings.
    pub result: Value,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> Result<String> {
    Ok(sha256_bytes(&std::fs::read(path).with_context(|| format!("reading {}", path.display()))?))
}

/// A fast fingerprint of the weight file: SHA-256 over its length, its whole safetensors
/// header (every tensor's name, type, shape and offset) and 64 KiB of data at every 64 MiB.
/// It tells model versions apart in milliseconds; it is not a full-content checksum (the
/// component installer owns that).
fn weights_fingerprint(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let len = f.metadata()?.len();
    let mut h = Sha256::new();
    h.update(len.to_le_bytes());
    let mut n8 = [0u8; 8];
    f.read_exact(&mut n8)?;
    let header_len = u64::from_le_bytes(n8);
    if header_len > 64 * 1024 * 1024 || 8 + header_len > len {
        return Err(anyhow!("{} is not a safetensors file", path.display()));
    }
    let mut header = vec![0u8; header_len as usize];
    f.read_exact(&mut header)?;
    h.update(&header);
    let mut block = vec![0u8; 64 * 1024];
    let mut at = 8 + header_len;
    while at < len {
        let n = block.len().min((len - at) as usize);
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut block[..n])?;
        h.update(&block[..n]);
        at += 64 * 1024 * 1024;
    }
    Ok((hex(&h.finalize()), len))
}

/// Letters, digits, `_` and `-` only, at most 48 characters; anything else becomes `_`.
/// The result can never name a folder, a drive or a parent path.
pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(48).collect();
    if t.is_empty() { "x".to_string() } else { t }
}

impl Narrator {
    pub fn open(opts: Options) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let threads = opts.threads.max(1);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("rw-voice-{i}")).build()?;
        let model = pool.install(|| MingTts::load(&opts.weights_dir, opts.backend))?;
        let (fingerprint, bytes) = weights_fingerprint(&opts.weights_dir.join("model.safetensors"))?;
        let voice_bytes: Vec<u8> = opts.voice.values().iter().flat_map(|v| v.to_le_bytes()).collect();
        let config = opts.weights_dir.join("config.json");
        let identity = json!({
            "engine": "rw-voice",
            "engine_version": env!("CARGO_PKG_VERSION"),
            "arithmetic": "f32",
            "arithmetic_revision": ARITHMETIC_REVISION,
            "backend": opts.backend.name(),
            "threads": threads,
            "model": {
                "revision": opts.revision,
                "weights_fingerprint": fingerprint,
                "weights_bytes": bytes,
                "vocab_file_sha256": sha256_file(&opts.weights_dir.join("tokenizer.json"))?,
                "config_sha256": if config.is_file() { Value::String(sha256_file(&config)?) } else { Value::Null },
            },
            "voice_sha256": sha256_bytes(&voice_bytes),
            "settings": {
                "delivery": DELIVERY,
                "cfg": take::CFG,
                "sigma": 0.25,
                "temperature": 0.0,
                "speed": 1.0,
                "max_words": take::MAX_WORDS,
                "min_words": take::MIN_WORDS,
                "sentence_max_words": take::SENTENCE_MAX_WORDS,
                "retries": take::RETRIES,
                "max_decode_steps": take::MAX_DECODE_STEPS,
                "noise": "torch CUDA Philox stream of the take seed, rounded to bf16",
                "output": "48 kHz mono 24-bit",
            },
        });
        Ok(Self { model, pool, voice: opts.voice, identity, load_seconds: t0.elapsed().as_secs_f64() })
    }

    /// Everything that decides what a take sounds like, apart from the text and the seed.
    pub fn identity(&self) -> &Value {
        &self.identity
    }

    pub fn backend(&self) -> Backend {
        self.model.backend
    }

    pub fn weight_bytes(&self) -> [(&'static str, usize); 4] {
        self.model.weight_bytes()
    }

    /// The model calls a sentence would take, without running the model.
    pub fn plan(&self, sentence: &str) -> Result<Vec<PlannedChunk>> {
        take::plan_chunks(&self.model.tok, DELIVERY, sentence)
    }

    /// Voice one sentence at a take seed (takes of a sentence use 7 + 100 * k).
    pub fn take(&mut self, sentence: &str, seed: u64) -> Result<Take> {
        let Self { model, pool, voice, .. } = self;
        pool.install(|| take::render_take(model, voice.values(), DELIVERY, sentence, &NoiseSource::Seed(seed)))
    }

    /// Voice one sentence from noise recorded elsewhere (comparison with PyTorch only).
    pub fn take_replaying(&mut self, sentence: &str, noise: Tensor) -> Result<Take> {
        let Self { model, pool, voice, .. } = self;
        pool.install(|| take::render_take(model, voice.values(), DELIVERY, sentence, &NoiseSource::Replay(noise)))
    }

    /// Voice a sentence into `out_dir`, or reuse the take already there.
    ///
    /// A stored take is reused only when its sidecar records exactly this engine, model files,
    /// voice, settings, text, prepared text and seed, and the WAV still has the checksum the
    /// sidecar recorded. The file name is built here from `label` (reduced to safe characters)
    /// and a hash of that identity, so an edited line can never pick up old audio and nothing
    /// is written outside `out_dir`.
    pub fn take_stored(&mut self, out_dir: &Path, label: &str, sentence: &str, seed: u64) -> Result<StoredTake> {
        let plan = self.plan(sentence)?;
        let identity = json!({
            "narrator": self.identity,
            "text": sentence,
            "prepared": plan.iter().map(|c| c.normalized.as_str()).collect::<Vec<_>>(),
            "seed": seed,
        });
        let key = sha256_bytes(&serde_json::to_vec(&identity)?);
        let stem = format!("{}-{}", safe_name(label), &key[..16]);
        std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
        let wav = out_dir.join(format!("{stem}.wav"));
        let sidecar = out_dir.join(format!("{stem}.json"));

        if wav.is_file() && sidecar.is_file() {
            let stored: Option<Value> = std::fs::read_to_string(&sidecar).ok().and_then(|t| serde_json::from_str(&t).ok());
            if let Some(stored) = stored {
                let same_identity = stored["identity"] == identity;
                let same_audio = stored["wav_sha256"].as_str().is_some_and(|h| sha256_file(&wav).is_ok_and(|now| now == h));
                if same_identity && same_audio {
                    let (wave48, sr) = audio::read_wav(&wav)?;
                    if sr == OUT_SR {
                        return Ok(StoredTake { wav, sidecar, reused: true, wave48, result: stored["result"].clone() });
                    }
                }
            }
        }

        let t = self.take(sentence, seed)?;
        let chunks: Vec<Value> = t
            .chunks
            .iter()
            .map(|c| json!({"text": c.text, "prepared": c.normalized, "boundary_after": c.boundary.name(), "steps": c.steps, "stopped": c.stopped,
                "speech_seconds": c.seconds, "length_vs_156_wpm": c.ratio, "seed": c.seed, "attempts": c.attempt + 1, "gen_seconds": c.gen_s}))
            .collect();
        let raw_seconds: f64 = t.chunks.iter().map(|c| c.raw.len() as f64 / audio::MODEL_SR as f64).sum();
        let result = json!({"chunks": chunks, "speech_seconds": t.speech_seconds, "model_audio_seconds": raw_seconds,
            "wav_seconds": t.wave48.len() as f64 / OUT_SR as f64, "limiter_gain": t.limiter_gain, "gen_seconds": t.gen_s});
        // Both files are written under temporary names and renamed when complete. The sidecar
        // goes last: a WAV without a matching sidecar is never reused.
        let _ = std::fs::remove_file(&sidecar);
        let bytes = audio::wav_pcm24_bytes(&t.wave48, OUT_SR)?;
        publish(&wav, &bytes)?;
        let record = json!({"identity": identity, "result": result, "wav_sha256": sha256_bytes(&bytes)});
        publish(&sidecar, serde_json::to_string_pretty(&record)?.as_bytes())?;
        Ok(StoredTake { wav, sidecar, reused: false, wave48: audio::quantize_pcm24(&t.wave48), result })
    }
}

/// Write a file under a temporary name and rename it into place, so a killed run never leaves
/// a half-written file that looks finished. A file that already holds exactly these bytes is
/// left untouched. Returns whether the file changed.
pub fn publish(path: &Path, bytes: &[u8]) -> Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("missing output directory")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).with_context(|| format!("publishing {}", path.display()))?;
    Ok(true)
}

/// One scene's joined narration on disk.
pub struct SceneAudio {
    /// Length of the file, tail included.
    pub seconds: f64,
    /// Where each sentence starts and ends inside the file, in seconds.
    pub sentences: Vec<(f64, f64)>,
    /// False when the file already held exactly this audio and was left untouched.
    pub changed: bool,
}

/// Join one scene's takes with the film's rules (trim, -23 dB RMS, gaps, 0.97 peak cap), add
/// `tail_seconds` of silence, and write the result to `path` (48 kHz 24-bit).
pub fn write_scene(path: &Path, takes: &[(&str, &[f32])], tail_seconds: f64) -> Result<SceneAudio> {
    if takes.is_empty() {
        return Err(anyhow!("a scene needs at least one take to join"));
    }
    let (mut joined, marks) = audio::assemble_scene_marked(takes, OUT_SR)?;
    joined.resize(joined.len() + (tail_seconds.max(0.0) * OUT_SR as f64).round() as usize, 0.0);
    let changed = publish(path, &audio::wav_pcm24_bytes(&joined, OUT_SR)?)?;
    let s = |n: usize| n as f64 / OUT_SR as f64;
    Ok(SceneAudio { seconds: s(joined.len()), sentences: marks.iter().map(|&(a, b)| (s(a), s(b))).collect(), changed })
}

/// `write_scene` with no tail, into `out_dir` under a name built here from the scene id
/// (`scene-<safe id>-<hash>.wav`). Returns the path and the seconds.
pub fn join_scene(out_dir: &Path, scene_id: &str, takes: &[(&str, &[f32])]) -> Result<(PathBuf, f64)> {
    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let path = out_dir.join(format!("scene-{}-{}.wav", safe_name(scene_id), &sha256_bytes(scene_id.as_bytes())[..8]));
    let scene = write_scene(&path, takes, 0.0)?;
    Ok((path, scene.seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_voice_bytes_without_reusing_a_stale_temp_file() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let wav = scratch.path().join("test.wav");
        let stale = scratch.path().join(format!(".test.wav.{}.tmp", std::process::id()));
        std::fs::write(&stale, b"stale")?;
        assert!(publish(&wav, b"take one")?);
        assert!(!publish(&wav, b"take one")?);
        assert!(publish(&wav, b"take two")?);
        assert_eq!(std::fs::read(&wav)?, b"take two");
        assert_eq!(std::fs::read(&stale)?, b"stale");
        Ok(())
    }
}
