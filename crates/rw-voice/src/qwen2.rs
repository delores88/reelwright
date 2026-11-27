//! Qwen2 transformer fed with input embeddings. Used twice: the Qwen2.5-0.5B
//! backbone (`model.model`, KV cache, full causal attention) and the audio VAE
//! decoder (`audio.decoder.decoder`, no cache, causal + 64-frame sliding window).

use crate::fast::RawBf16;
use crate::nn::{Lin, Loader, RmsNorm, attention};
use candle_core::{Device, Result, Tensor};

#[derive(Clone, Copy, Debug)]
pub struct Qwen2Config {
    pub hidden: usize,
    pub heads: usize,
    pub kv_heads: usize,
    pub intermediate: usize,
    pub layers: usize,
    pub rope_theta: f32,
    pub eps: f32,
    /// HF/SDPA semantics: query i attends keys j with i - window < j <= i.
    pub sliding_window: Option<usize>,
}

impl Qwen2Config {
    pub fn qwen25_05b() -> Self {
        Self { hidden: 896, heads: 14, kv_heads: 2, intermediate: 4864, layers: 24, rope_theta: 1e6, eps: 1e-6, sliding_window: None }
    }
    pub fn vae_decoder() -> Self {
        Self { sliding_window: Some(64), ..Self::qwen25_05b() }
    }
    fn head_dim(&self) -> usize {
        self.hidden / self.heads
    }
}

/// cos/sin tables for the non-interleaved (rotate_half) rotary embedding, computed like
/// HF: angle = f32(pos) * f32(inv_freq) in f32, then cos/sin.
pub struct Rope {
    inv_freq: Vec<f32>,
}

impl Rope {
    pub fn new(head_dim: usize, theta: f32) -> Self {
        let inv_freq = (0..head_dim / 2)
            .map(|i| 1.0f32 / theta.powf((2 * i) as f32 / head_dim as f32))
            .collect();
        Self { inv_freq }
    }
    pub fn tables(&self, offset: usize, len: usize, dev: &Device) -> Result<(Tensor, Tensor)> {
        let half = self.inv_freq.len();
        let mut c = Vec::with_capacity(len * half);
        let mut s = Vec::with_capacity(len * half);
        for p in offset..offset + len {
            for &f in &self.inv_freq {
                let a = (p as f32) * f;
                c.push((a as f64).cos() as f32);
                s.push((a as f64).sin() as f32);
            }
        }
        Ok((Tensor::from_vec(c, (len, half), dev)?, Tensor::from_vec(s, (len, half), dev)?))
    }
}

struct Layer {
    q: Lin,
    k: Lin,
    v: Lin,
    o: Lin,
    gate: Lin,
    up: Lin,
    down: Lin,
    ln1: RmsNorm,
    ln2: RmsNorm,
    cache: Option<(Tensor, Tensor)>,
}

pub struct Qwen2 {
    pub cfg: Qwen2Config,
    embed: Option<Tensor>,
    embed_raw: Option<RawBf16>,
    embed_rows: usize,
    layers: Vec<Layer>,
    norm: RmsNorm,
    rope: Rope,
    dev: Device,
}

impl Qwen2 {
    /// `ld` points at the Qwen2Model (has `layers.*`, `norm`, optionally `embed_tokens`).
    pub fn load(ld: &Loader, cfg: Qwen2Config, with_embed: Option<usize>) -> Result<Self> {
        let hd = cfg.head_dim();
        let mut layers = Vec::with_capacity(cfg.layers);
        for i in 0..cfg.layers {
            let l = ld.pp(format!("layers.{i}"));
            let a = l.pp("self_attn");
            let m = l.pp("mlp");
            layers.push(Layer {
                q: Lin::load(&a.pp("q_proj"), cfg.hidden, cfg.heads * hd, true)?,
                k: Lin::load(&a.pp("k_proj"), cfg.hidden, cfg.kv_heads * hd, true)?,
                v: Lin::load(&a.pp("v_proj"), cfg.hidden, cfg.kv_heads * hd, true)?,
                o: Lin::load(&a.pp("o_proj"), cfg.heads * hd, cfg.hidden, false)?,
                gate: Lin::load(&m.pp("gate_proj"), cfg.hidden, cfg.intermediate, false)?,
                up: Lin::load(&m.pp("up_proj"), cfg.hidden, cfg.intermediate, false)?,
                down: Lin::load(&m.pp("down_proj"), cfg.intermediate, cfg.hidden, false)?,
                ln1: RmsNorm::load(&l.pp("input_layernorm"), cfg.hidden, cfg.eps)?,
                ln2: RmsNorm::load(&l.pp("post_attention_layernorm"), cfg.hidden, cfg.eps)?,
                cache: None,
            });
        }
        let mut embed_raw = None;
        let embed = match with_embed {
            Some(vocab) => {
                embed_raw = ld.raw_matrix("embed_tokens.weight", vocab, cfg.hidden)?;
                if embed_raw.is_some() { None } else { Some(ld.get((vocab, cfg.hidden), "embed_tokens.weight")?) }
            }
            None => None,
        };
        Ok(Self {
            norm: RmsNorm::load(&ld.pp("norm"), cfg.hidden, cfg.eps)?,
            rope: Rope::new(hd, cfg.rope_theta),
            dev: ld.device().clone(),
            cfg,
            embed,
            embed_raw,
            embed_rows: with_embed.unwrap_or(0),
            layers,
        })
    }

    pub fn weight_bytes(&self) -> usize {
        let mut n = self.norm.w.elem_count() * 4
            + self.embed.as_ref().map_or(0, |e| e.elem_count() * 4)
            + self.embed_raw.as_ref().map_or(0, |e| e.bytes());
        for l in &self.layers {
            for lin in [&l.q, &l.k, &l.v, &l.o, &l.gate, &l.up, &l.down] {
                n += lin.weight_bytes();
            }
            n += (l.ln1.w.elem_count() + l.ln2.w.elem_count()) * 4;
        }
        n
    }

    /// Rows in the embedding table (0 when none is loaded).
    pub fn embed_rows(&self) -> usize {
        self.embed_rows
    }

    pub fn clear_cache(&mut self) {
        for l in &mut self.layers {
            l.cache = None;
        }
    }

    pub fn embed_ids(&self, ids: &[u32]) -> Result<Tensor> {
        // Every id is checked against the table before any lookup: the tokenizer is a separate
        // file, and an id past the last row must be an error, never a read past the weights.
        if let Some(&bad) = ids.iter().find(|&&id| id as usize >= self.embed_rows) {
            candle_core::bail!("token id {bad} has no row in the embedding table ({} rows)", self.embed_rows);
        }
        if let Some(raw) = &self.embed_raw {
            let mut v = Vec::with_capacity(ids.len() * raw.cols);
            for &id in ids {
                raw.push_row_f32(id as usize, &mut v).map_err(|e| candle_core::Error::Msg(e.to_string()))?;
            }
            return Tensor::from_vec(v, (1, ids.len(), raw.cols), &self.dev);
        }
        let Some(e) = self.embed.as_ref() else { candle_core::bail!("this transformer was loaded without an embedding table") };
        let idx = Tensor::new(ids, &self.dev)?;
        e.index_select(&idx, 0)?.unsqueeze(0)
    }

    fn mask(&self, lq: usize, lk: usize, offset: usize) -> Result<Option<Tensor>> {
        if lq == 1 && self.cfg.sliding_window.is_none_or(|w| lk <= w) {
            return Ok(None);
        }
        let mut m = vec![0f32; lq * lk];
        for i in 0..lq {
            let qi = offset + i; // absolute position of the query
            for j in 0..lk {
                let masked = j > qi || self.cfg.sliding_window.is_some_and(|w| j + w <= qi);
                if masked {
                    m[i * lk + j] = f32::NEG_INFINITY;
                }
            }
        }
        Ok(Some(Tensor::from_vec(m, (lq, lk), &self.dev)?))
    }

    /// x: (1, L, hidden) embeddings at absolute positions offset..offset+L.
    /// Returns the final RMS-normed hidden states (HF `hidden_states[-1]`).
    /// `taps` collects pre-norm outputs of the listed layers (1-based, HF hidden_states index).
    pub fn forward(&mut self, x: &Tensor, offset: usize, use_cache: bool, taps: &[usize]) -> Result<(Tensor, Vec<Tensor>)> {
        let (b, l, _) = x.dims3()?;
        let cfg = self.cfg;
        let hd = cfg.head_dim();
        let n_rep = cfg.heads / cfg.kv_heads;
        let (cos, sin) = self.rope.tables(offset, l, &self.dev)?;
        let mut h = x.clone();
        let mut tapped = Vec::new();
        let mask_cache = if use_cache {
            let past = self.layers[0].cache.as_ref().map_or(0, |c| c.0.dim(2).unwrap());
            self.mask(l, past + l, offset)?
        } else {
            None
        };
        let windowed = cfg.sliding_window.is_some() && !use_cache && l > 2 * cfg.sliding_window.unwrap();
        let mask_full = if !use_cache && !windowed { self.mask(l, l, 0)? } else { None };
        for (li, layer) in self.layers.iter_mut().enumerate() {
            let r = layer.ln1.forward(&h)?;
            let q = layer.q.forward(&r)?.reshape((b, l, cfg.heads, hd))?.transpose(1, 2)?.contiguous()?;
            let k = layer.k.forward(&r)?.reshape((b, l, cfg.kv_heads, hd))?.transpose(1, 2)?.contiguous()?;
            let v = layer.v.forward(&r)?.reshape((b, l, cfg.kv_heads, hd))?.transpose(1, 2)?.contiguous()?;
            let q = candle_nn::rotary_emb::rope(&q, &cos, &sin)?;
            let k = candle_nn::rotary_emb::rope(&k, &cos, &sin)?;
            let (k, v) = if use_cache {
                let (k, v) = match &layer.cache {
                    Some((pk, pv)) => (Tensor::cat(&[pk, &k], 2)?, Tensor::cat(&[pv, &v], 2)?),
                    None => (k, v),
                };
                layer.cache = Some((k.clone(), v.clone()));
                (k, v)
            } else {
                (k, v)
            };
            let k = repeat_kv(&k, n_rep)?;
            let v = repeat_kv(&v, n_rep)?;
            let a = if windowed {
                windowed_attention(&q, &k, &v, cfg.sliding_window.unwrap(), &self.dev)?
            } else {
                attention(&q, &k, &v, if use_cache { mask_cache.as_ref() } else { mask_full.as_ref() })?
            };
            let a = a.transpose(1, 2)?.reshape((b, l, cfg.heads * hd))?;
            h = (h + layer.o.forward(&a)?)?;
            let r = layer.ln2.forward(&h)?;
            let g = candle_nn::ops::silu(&layer.gate.forward(&r)?)?;
            let m = (g * layer.up.forward(&r)?)?;
            h = (h + layer.down.forward(&m)?)?;
            if taps.contains(&(li + 1)) {
                tapped.push(h.clone());
            }
        }
        Ok((self.norm.forward(&h)?, tapped))
    }
}

fn repeat_kv(x: &Tensor, n_rep: usize) -> Result<Tensor> {
    if n_rep == 1 {
        return Ok(x.clone());
    }
    let (b, kv, l, d) = x.dims4()?;
    x.unsqueeze(2)?.expand((b, kv, n_rep, l, d))?.reshape((b, kv * n_rep, l, d))
}

/// Causal sliding-window attention computed block by block (query blocks of `w`,
/// keys from the previous block plus the current one), so cost is O(L * w) instead of O(L^2).
fn windowed_attention(q: &Tensor, k: &Tensor, v: &Tensor, w: usize, dev: &Device) -> Result<Tensor> {
    let l = q.dim(2)?;
    let mut outs = Vec::new();
    let mut start = 0;
    while start < l {
        let len = w.min(l - start);
        let k0 = start.saturating_sub(w - 1);
        let lk = start + len - k0;
        let mut m = vec![0f32; len * lk];
        for i in 0..len {
            let qi = start + i;
            for j in 0..lk {
                let kj = k0 + j;
                if kj > qi || kj + w <= qi {
                    m[i * lk + j] = f32::NEG_INFINITY;
                }
            }
        }
        let mask = Tensor::from_vec(m, (len, lk), dev)?;
        let qb = q.narrow(2, start, len)?;
        let kb = k.narrow(2, k0, lk)?;
        let vb = v.narrow(2, k0, lk)?;
        outs.push(attention(&qb.contiguous()?, &kb.contiguous()?, &vb.contiguous()?, Some(&mask))?);
        start += len;
    }
    Tensor::cat(&outs, 2)
}
