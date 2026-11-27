//! DiT blocks (fm/modules.py, fm/dit.py): the flow-matching head (`flowloss.cfm.model`)
//! and the latent-to-LLM projection (`linear_proj_audio`, an "Aggregator").

use crate::nn::{Lin, Loader, RmsNorm, attention};
use candle_core::{Device, Result, Tensor};

const HIDDEN: usize = 1024;
const HEADS: usize = 16;
const DEPTH: usize = 8;
const MLP: usize = 4096;
pub const LATENT: usize = 64;
const LLM: usize = 896;

struct Block {
    norm1: RmsNorm,
    q: Lin,
    k: Lin,
    v: Lin,
    o: Lin,
    norm2: RmsNorm,
    ff1: Lin,
    ff2: Lin,
}

impl Block {
    fn load(ld: &Loader) -> Result<Self> {
        let a = ld.pp("attn");
        Ok(Self {
            norm1: RmsNorm::load(&ld.pp("norm1"), HIDDEN, 1e-6)?,
            q: Lin::load(&a.pp("to_q"), HIDDEN, HIDDEN, true)?,
            k: Lin::load(&a.pp("to_k"), HIDDEN, HIDDEN, true)?,
            v: Lin::load(&a.pp("to_v"), HIDDEN, HIDDEN, true)?,
            o: Lin::load(&a.pp("to_out.0"), HIDDEN, HIDDEN, true)?,
            norm2: RmsNorm::load(&ld.pp("norm2"), HIDDEN, 1e-6)?,
            ff1: Lin::load(&ld.pp("mlp.ff.0.0"), HIDDEN, MLP, true)?,
            ff2: Lin::load(&ld.pp("mlp.ff.2"), MLP, HIDDEN, true)?,
        })
    }

    /// x: (B, S, 1024); cos/sin: (S, 32) for the interleaved (x-transformers) rotary embedding.
    fn forward(&self, x: &Tensor, cos: &Tensor, sin: &Tensor) -> Result<Tensor> {
        let (b, s, _) = x.dims3()?;
        let hd = HIDDEN / HEADS;
        let r = self.norm1.forward(x)?;
        let split = |t: Tensor| -> Result<Tensor> { t.reshape((b, s, HEADS, hd))?.transpose(1, 2)?.contiguous() };
        let q = candle_nn::rotary_emb::rope_i(&split(self.q.forward(&r)?)?, cos, sin)?;
        let k = candle_nn::rotary_emb::rope_i(&split(self.k.forward(&r)?)?, cos, sin)?;
        let v = split(self.v.forward(&r)?)?;
        let a = attention(&q, &k, &v, None)?.transpose(1, 2)?.reshape((b, s, HIDDEN))?;
        let x = (x + self.o.forward(&a)?)?;
        let m = self.ff1.forward(&self.norm2.forward(&x)?)?.gelu()?; // GELU, tanh approximation
        x + self.ff2.forward(&m)?
    }

    fn weight_bytes(&self) -> usize {
        [&self.q, &self.k, &self.v, &self.o, &self.ff1, &self.ff2].iter().map(|l| l.weight_bytes()).sum::<usize>()
            + 2 * HIDDEN * 4
    }
}

/// Interleaved rotary tables from the checkpoint's stored inv_freq (positions 0..len).
fn rope_tables(inv_freq: &[f32], len: usize, dev: &Device) -> Result<(Tensor, Tensor)> {
    let mut c = Vec::new();
    let mut s = Vec::new();
    for p in 0..len {
        for &f in inv_freq {
            let a = p as f32 * f;
            c.push(a.cos());
            s.push(a.sin());
        }
    }
    let h = inv_freq.len();
    Ok((Tensor::from_vec(c, (len, h), dev)?, Tensor::from_vec(s, (len, h), dev)?))
}

struct Final {
    norm: RmsNorm,
    lin: Lin,
}

impl Final {
    fn load(ld: &Loader, out: usize) -> Result<Self> {
        Ok(Self { norm: RmsNorm::load(&ld.pp("norm_final"), HIDDEN, 1e-6)?, lin: Lin::load(&ld.pp("linear"), HIDDEN, out, true)? })
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        self.lin.forward(&self.norm.forward(x)?)
    }
}

/// The flow-matching DiT (`flowloss.cfm.model`).
pub struct FlowDit {
    t1: Lin,
    t2: Lin,
    x_emb: Lin,
    c_emb: Lin,
    blocks: Vec<Block>,
    fin: Final,
    cos: Tensor,
    sin: Tensor,
    freqs: Tensor, // (1, 128) sinusoidal frequencies for the timestep embedding
}

impl FlowDit {
    pub fn load(ld: &Loader) -> Result<Self> {
        let inv: Vec<f32> = ld.get(32, "rotary_embed.inv_freq")?.to_vec1()?;
        let (cos, sin) = rope_tables(&inv, 3, ld.device())?;
        let half = 128;
        let e = (10000f32).ln() / (half as f32 - 1.0);
        let freqs: Vec<f32> = (0..half).map(|i| (i as f32 * -e).exp()).collect();
        Ok(Self {
            t1: Lin::load(&ld.pp("t_embedder.time_mlp.0"), 256, HIDDEN, true)?,
            t2: Lin::load(&ld.pp("t_embedder.time_mlp.2"), HIDDEN, HIDDEN, true)?,
            x_emb: Lin::load(&ld.pp("x_embedder"), LATENT, HIDDEN, true)?,
            c_emb: Lin::load(&ld.pp("c_embedder.cond_embedder"), LLM, HIDDEN, true)?,
            blocks: (0..DEPTH).map(|i| Block::load(&ld.pp(format!("blocks.{i}")))).collect::<Result<_>>()?,
            fin: Final::load(&ld.pp("final_layer"), LATENT)?,
            cos,
            sin,
            freqs: Tensor::from_vec(freqs, (1, half), ld.device())?,
        })
    }

    fn t_embed(&self, t: f32) -> Result<Tensor> {
        let arg = (&self.freqs * (1000.0 * t as f64))?;
        let emb = Tensor::cat(&[arg.sin()?, arg.cos()?], 1)?; // (1, 256)
        let h = candle_nn::ops::silu(&self.t1.forward(&emb)?)?;
        self.t2.forward(&h) // (1, 1024)
    }

    /// Guided velocity: pred + (pred - null_pred) * cfg. x, hist: (1, 1, 64); c_emb_both: (2, 1, 1024)
    /// holds the embedded condition and the embedded zero condition.
    fn velocity(&self, x: &Tensor, t: f32, c_emb_both: &Tensor, hist_emb: &Tensor, cfg: f64) -> Result<Tensor> {
        let t_emb = self.t_embed(t)?.unsqueeze(0)?; // (1,1,1024)
        let y = c_emb_both.broadcast_add(&t_emb)?; // (2,1,1024)
        let xe = self.x_emb.forward(x)?; // (1,1,1024)
        let seq = Tensor::cat(&[&y, &hist_emb.repeat((2, 1, 1))?, &xe.repeat((2, 1, 1))?], 1)?; // (2,3,1024)
        let mut h = seq;
        for b in &self.blocks {
            h = b.forward(&h, &self.cos, &self.sin)?;
        }
        let out = self.fin.forward(&h.narrow(1, 2, 1)?)?; // (2,1,64), last patch only
        let pred = out.narrow(0, 0, 1)?;
        let null = out.narrow(0, 1, 1)?;
        pred.clone() + ((pred - null)? * cfg)?
    }

    /// CFM sampler (fm/CFM.py, sample): EPSS 10-step grid with sway coefficient -1, Euler,
    /// classifier-free guidance. At temperature 0 the SDE term is exactly zero, so only the
    /// starting noise matters. z: (1,1,896) LLM state; hist: (1,1,64); noise: (1,1,64).
    pub fn sample(&self, z: &Tensor, hist: &Tensor, noise: &Tensor, cfg: f64) -> Result<Tensor> {
        let grid = time_grid();
        let c_both = Tensor::cat(&[z, &z.zeros_like()?], 0)?;
        let c_emb = self.c_emb.forward(&c_both)?;
        let hist_emb = self.x_emb.forward(hist)?;
        let mut y = noise.clone();
        for i in 0..grid.len() - 1 {
            let dt = grid[i + 1] - grid[i];
            let v = self.velocity(&y, grid[i], &c_emb, &hist_emb, cfg)?;
            y = (y + (v * dt as f64)?)?;
        }
        Ok(y)
    }

    pub fn weight_bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.weight_bytes()).sum::<usize>()
            + [&self.t1, &self.t2, &self.x_emb, &self.c_emb, &self.fin.lin].iter().map(|l| l.weight_bytes()).sum::<usize>()
    }
}

/// EPSS timesteps for 10 steps, then sway sampling t + coef*(cos(pi/2 t) - 1 + t), coef = -1, in f32.
pub fn time_grid() -> Vec<f32> {
    let k = [0f32, 2., 4., 6., 8., 12., 16., 20., 24., 28., 32.];
    let dt = 1.0f32 / 32.0;
    k.iter()
        .map(|&v| {
            let t = dt * v;
            let half_pi = std::f64::consts::FRAC_PI_2 as f32;
            t + -1.0f32 * ((half_pi * t).cos() - 1.0 + t)
        })
        .collect()
}

/// `linear_proj_audio`: one latent patch (1,1,64) -> one LLM input embedding (1,1,896).
pub struct Aggregator {
    cls: Tensor,
    x_emb: Lin,
    blocks: Vec<Block>,
    fin: Final,
    cos: Tensor,
    sin: Tensor,
}

impl Aggregator {
    pub fn load(ld: &Loader) -> Result<Self> {
        let inv: Vec<f32> = ld.get(32, "rotary_embed.inv_freq")?.to_vec1()?;
        let (cos, sin) = rope_tables(&inv, 2, ld.device())?;
        Ok(Self {
            cls: ld.get((1, HIDDEN), "word_embedder.weight")?.unsqueeze(0)?,
            x_emb: Lin::load(&ld.pp("x_embedder"), LATENT, HIDDEN, true)?,
            blocks: (0..DEPTH).map(|i| Block::load(&ld.pp(format!("blocks.{i}")))).collect::<Result<_>>()?,
            fin: Final::load(&ld.pp("final_layer"), LLM)?,
            cos,
            sin,
        })
    }
    pub fn forward(&self, lat: &Tensor) -> Result<Tensor> {
        let x = self.x_emb.forward(lat)?;
        let mut h = Tensor::cat(&[&self.cls, &x], 1)?;
        for b in &self.blocks {
            h = b.forward(&h, &self.cos, &self.sin)?;
        }
        self.fin.forward(&h.narrow(1, 0, 1)?)
    }
    pub fn weight_bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.weight_bytes()).sum::<usize>() + self.x_emb.weight_bytes() + self.fin.lin.weight_bytes() + HIDDEN * 4
    }
}
