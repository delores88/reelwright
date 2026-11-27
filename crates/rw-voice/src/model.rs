//! Ming-3.0-tts-0.5B for the one path the films used: a speaker embedding in the speaker slot,
//! a free-form delivery instruction, cfg 2.0, temperature 0 (no audio encoder, no CAM++).
//! Mirrors modeling_bailingmm.BailingMMNativeForConditionalGeneration.sample + generate.

use crate::dit::{Aggregator, FlowDit, LATENT};
use crate::error::VoiceError;
use crate::nn::{Lin, Loader};
use crate::philox::{TorchCudaRng, to_bf16};
use crate::qwen2::{Qwen2, Qwen2Config};
use crate::text;
use crate::vae::VaeDecoder;
use anyhow::{Context, Result, anyhow};
use candle_core::safetensors::MmapedSafetensors;
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use std::path::Path;
use std::sync::Arc;
use tokenizers::Tokenizer;

/// Positions the backbone's KV cache holds: prompt tokens plus one per audio step.
pub const MAX_CACHE_LEN: usize = 512;
/// Rows of the model's token embedding table.
pub const VOCAB: usize = 151_936;
/// The stop head is ignored for the first 4 steps, so fewer than 5 cannot end a take.
pub const MIN_DECODE_STEPS: usize = 5;
/// Audio steps per second of speech.
pub const LATENTS_PER_SECOND: f64 = 12.5;

/// The tokens the prompt layout is built from, with the ids this model was trained with.
/// A `tokenizer.json` that disagrees belongs to another model.
const REQUIRED_TOKENS: [(&str, u32); 6] = [
    ("<|im_start|>", 151_644),
    ("<|im_end|>", 151_645),
    ("<|vision_start|>", 151_652),
    ("<|vision_end|>", 151_653),
    ("<|vision_pad|>", 151_654),
    ("<audio>", 151_706),
];

/// Where and how the arithmetic runs. Always f32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// CPU; big matrices stay in the mapped weight file as bf16 (2 GB, the default).
    CpuMapped,
    /// CPU; every weight a candle f32 tensor (6 GB; the reference configuration of the spike).
    CpuCandle,
    /// NVIDIA GPU through candle's CUDA backend (only in a build with the `cuda` feature).
    Cuda(usize),
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::CpuMapped => "cpu-bf16-mapped",
            Backend::CpuCandle => "cpu-candle-f32",
            Backend::Cuda(_) => "cuda-candle-f32",
        }
    }
}

pub struct MingTts {
    pub llm: Qwen2,
    pub flow: FlowDit,
    pub agg: Aggregator,
    pub vae: VaeDecoder,
    pub stop_head: Lin,
    pub spk_head: Lin,
    pub tok: Tokenizer,
    pub dev: Device,
    pub backend: Backend,
}

/// Where each step's starting noise comes from.
pub enum Noise {
    /// torch's CUDA stream for `seed_all(seed)`: per AR step one randn(64) for the starting
    /// noise (drawn in bf16 under autocast) and one randn(640) for the unused SDE noise.
    /// This is what a take seed means in the films.
    TorchCuda(TorchCudaRng),
    /// Noise recorded from PyTorch, rows of 64 (comparison runs only).
    Replay(Tensor),
}

impl Noise {
    pub fn torch_cuda(seed: u64) -> Self {
        Noise::TorchCuda(TorchCudaRng::new(seed))
    }
    fn next(&mut self, step: usize, dev: &Device) -> Result<Tensor> {
        Ok(match self {
            Noise::Replay(t) => {
                if t.rank() != 2 || t.dim(1)? != LATENT {
                    return Err(anyhow!("replayed noise must be (steps, {LATENT}), got {:?}", t.dims()));
                }
                if step >= t.dim(0)? {
                    return Err(anyhow!("replayed noise exhausted at step {step}"));
                }
                t.get(step)?.reshape((1, 1, LATENT))?.to_dtype(DType::F32)?.to_device(dev)?
            }
            Noise::TorchCuda(rng) => {
                let v: Vec<f32> = rng.randn(LATENT).into_iter().map(to_bf16).collect();
                rng.skip(1); // sde_noise = torch.randn((10, 1, 1, 64)), unused at temperature 0
                Tensor::from_vec(v, (1, 1, LATENT), dev)?
            }
        })
    }
}

/// One generation call: a prepared (normalized) text and how to say it.
pub struct Request<'a> {
    pub prompt: String,
    pub text: String,
    pub instruction: Option<String>,
    /// The 192-value speaker embedding for the speaker slot.
    pub speaker: &'a [f32],
    pub cfg: f64,
    pub max_decode_steps: usize,
}

pub struct Generation {
    pub input_ids: Vec<u32>,
    pub latents: Tensor, // (1, T, 64)
    pub stop_probs: Vec<f32>,
    /// The model ended the audio by itself (false: it ran into the step limit).
    pub stopped: bool,
    pub llm_s: f64,
    pub flow_s: f64,
    pub agg_s: f64,
}

/// Reject a tokenizer that was not made for this model, before any token id is used as a row index.
fn check_tokenizer(tok: &Tokenizer, rows: usize) -> Result<()> {
    let vocab = tok.get_vocab(true);
    let max_id = vocab.values().copied().max().ok_or_else(|| VoiceError::TokenizerMismatch("it has no tokens".into()))?;
    if max_id as usize >= rows {
        return Err(VoiceError::TokenizerMismatch(format!("its largest token id is {max_id}, but the model has {rows} embedding rows")).into());
    }
    for (token, want) in REQUIRED_TOKENS {
        match tok.token_to_id(token) {
            Some(id) if id == want => {}
            Some(id) => return Err(VoiceError::TokenizerMismatch(format!("{token} has id {id}, this model expects {want}")).into()),
            None => return Err(VoiceError::TokenizerMismatch(format!("it has no {token} token")).into()),
        }
    }
    Ok(())
}

impl MingTts {
    /// Load from a folder holding `model.safetensors` and `tokenizer.json`.
    /// Each model owns its own mapping of the weight file; nothing is shared between instances.
    pub fn load(model_dir: &Path, backend: Backend) -> Result<Self> {
        let st = model_dir.join("model.safetensors");
        let dev = match backend {
            Backend::Cuda(i) => Device::new_cuda(i).context("opening the NVIDIA GPU")?,
            _ => Device::Cpu,
        };
        let raw = match backend {
            Backend::CpuMapped => Some(Arc::new(unsafe { MmapedSafetensors::new(&st) }.with_context(|| format!("mapping {}", st.display()))?)),
            _ => None,
        };
        // Tensors are mapped and converted bf16 -> f32 one at a time as each module asks for them;
        // the audio encoder (voice cloning only) is never touched.
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[&st], DType::F32, &dev) }.with_context(|| format!("opening {}", st.display()))?;
        let ld = Loader::new(vb, raw);
        let tok_path = model_dir.join("tokenizer.json");
        let tok = Tokenizer::from_file(&tok_path).map_err(|e| anyhow!("reading {}: {e}", tok_path.display()))?;
        check_tokenizer(&tok, VOCAB)?;
        Ok(Self {
            llm: Qwen2::load(&ld.pp("model.model"), Qwen2Config::qwen25_05b(), Some(VOCAB))?,
            flow: FlowDit::load(&ld.pp("flowloss.cfm.model"))?,
            agg: Aggregator::load(&ld.pp("linear_proj_audio"))?,
            vae: VaeDecoder::load(&ld.pp("audio.decoder"))?,
            stop_head: Lin::load(&ld.pp("stop_head"), 896, 2, true)?,
            spk_head: Lin::load(&ld.pp("spk_head"), 192, 896, true)?,
            tok,
            dev,
            backend,
        })
    }

    pub fn weight_bytes(&self) -> [(&'static str, usize); 4] {
        [
            ("backbone", self.llm.weight_bytes()),
            ("flow head", self.flow.weight_bytes()),
            ("aggregator", self.agg.weight_bytes()),
            ("decoder", self.vae.weight_bytes()),
        ]
    }

    /// The prompt's token ids and the position of the speaker slot. Every id is checked against
    /// the embedding table here, so nothing past this point can index outside it.
    pub fn tokenize(&self, req: &Request) -> Result<(Vec<u32>, usize)> {
        let (ids, pos) = text::build_input_ids(&self.tok, &req.prompt, &req.text, 1, req.instruction.as_deref())?;
        let rows = self.llm.embed_rows();
        if let Some(&id) = ids.iter().find(|&&id| id as usize >= rows) {
            return Err(VoiceError::TokenOutOfRange { id, rows }.into());
        }
        Ok((ids, pos[0]))
    }

    /// prepare_input_embed: token embeddings with the speaker row spliced in.
    fn prompt_embeds(&self, ids: &[u32], slot: usize, speaker: &[f32]) -> Result<Tensor> {
        if speaker.len() != 192 {
            return Err(anyhow!("the speaker embedding has {} values, expected 192", speaker.len()));
        }
        let emb = self.llm.embed_ids(ids)?; // (1, P, 896)
        let e = Tensor::from_vec(speaker.to_vec(), (1, 192), &self.dev)?;
        let row = self.spk_head.forward(&e)?.reshape((1, 1, 896))?;
        let n = ids.len();
        Ok(Tensor::cat(&[emb.narrow(1, 0, slot)?, row, emb.narrow(1, slot + 1, n - slot - 1)?], 1)?)
    }

    pub fn stop_prob(&self, z: &Tensor) -> Result<f32> {
        let logits = self.stop_head.forward(z)?.flatten_all()?;
        let p = candle_nn::ops::softmax_last_dim(&logits)?.to_vec1::<f32>()?;
        Ok(p[1])
    }

    /// The AR loop: backbone step -> flow head (10 Euler steps, guidance) -> stop check ->
    /// aggregator -> next input. The prompt and the room left for audio are checked before
    /// anything is embedded.
    pub fn generate(&mut self, req: &Request, noise: &mut Noise) -> Result<Generation> {
        let (ids, slot) = self.tokenize(req)?;
        let budget = MAX_CACHE_LEN.saturating_sub(ids.len()).min(req.max_decode_steps);
        if budget < MIN_DECODE_STEPS {
            return Err(VoiceError::LineDoesNotFit { line: req.text.clone(), prompt_tokens: ids.len(), steps_needed: MIN_DECODE_STEPS, limit: MAX_CACHE_LEN }.into());
        }
        let mut x = self.prompt_embeds(&ids, slot, req.speaker)?;
        self.llm.clear_cache();
        let mut hist = Tensor::zeros((1, 1, LATENT), DType::F32, &self.dev)?;
        let mut offset = 0;
        let (mut lats, mut probs) = (Vec::new(), Vec::new());
        let (mut llm_s, mut flow_s, mut agg_s) = (0.0, 0.0, 0.0);
        let mut stopped = false;
        for step in 0..budget {
            let t0 = std::time::Instant::now();
            let len = x.dim(1)?;
            let (h, _) = self.llm.forward(&x, offset, true, &[])?;
            offset += len;
            let z = h.narrow(1, len - 1, 1)?.contiguous()?;
            let t1 = std::time::Instant::now();
            let n = noise.next(step, &self.dev)?;
            let lat = self.flow.sample(&z, &hist, &n, req.cfg)?;
            let p = self.stop_prob(&z)?;
            let t2 = std::time::Instant::now();
            lats.push(lat.clone());
            probs.push(p);
            llm_s += (t1 - t0).as_secs_f64();
            flow_s += (t2 - t1).as_secs_f64();
            if p > 0.5 && step > 3 {
                stopped = true;
                break;
            }
            x = self.agg.forward(&lat)?;
            agg_s += t2.elapsed().as_secs_f64();
            hist = lat; // history_patch_size == patch_size == 1
        }
        self.llm.clear_cache();
        Ok(Generation { input_ids: ids, latents: Tensor::cat(&lats, 1)?, stop_probs: probs, stopped, llm_s, flow_s, agg_s })
    }
}
