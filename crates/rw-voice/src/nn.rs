//! Small building blocks shared by every part of the model.

use crate::fast::RawBf16;
use candle_core::safetensors::MmapedSafetensors;
use candle_core::{D, Device, Result, Shape, Tensor};
use candle_nn::VarBuilder;
use std::sync::Arc;

/// Where a module reads its weights from: candle's loader (f32 tensors on the model's device)
/// and, on the CPU fast path, this model's own mapping of the weight file for the big matrices.
#[derive(Clone)]
pub struct Loader<'a> {
    vb: VarBuilder<'a>,
    raw: Option<Arc<MmapedSafetensors>>,
}

impl<'a> Loader<'a> {
    pub fn new(vb: VarBuilder<'a>, raw: Option<Arc<MmapedSafetensors>>) -> Self {
        Self { vb, raw }
    }
    pub fn pp<S: ToString>(&self, s: S) -> Self {
        Self { vb: self.vb.pp(s), raw: self.raw.clone() }
    }
    pub fn get<S: Into<Shape>>(&self, s: S, name: &str) -> Result<Tensor> {
        self.vb.get(s, name)
    }
    pub fn device(&self) -> &Device {
        self.vb.device()
    }
    /// The named (rows x cols) matrix left in the file as bf16, when the fast path is on.
    pub fn raw_matrix(&self, name: &str, rows: usize, cols: usize) -> Result<Option<RawBf16>> {
        let Some(store) = &self.raw else { return Ok(None) };
        let full = format!("{}.{name}", self.vb.prefix());
        RawBf16::open(store, &full, rows, cols).map_err(|e| candle_core::Error::Msg(e.to_string()))
    }
}

/// A linear layer: an f32 candle tensor, or (CPU fast path) the stored bf16 matrix.
pub enum Lin {
    F32 { w: Tensor, b: Option<Tensor> },
    Bf16 { w: RawBf16, b: Option<Tensor> },
}

impl Lin {
    pub fn load(ld: &Loader, in_dim: usize, out_dim: usize, bias: bool) -> Result<Self> {
        let b = if bias { Some(ld.get(out_dim, "bias")?) } else { None };
        if let Some(w) = ld.raw_matrix("weight", out_dim, in_dim)? {
            return Ok(Lin::Bf16 { w, b });
        }
        Ok(Lin::F32 { w: ld.get((out_dim, in_dim), "weight")?, b })
    }

    pub fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let dims = x.dims().to_vec();
        let in_dim = dims[dims.len() - 1];
        let rows: usize = dims[..dims.len() - 1].iter().product();
        let (y, b, out_dim) = match self {
            Lin::F32 { w, b } => {
                // (.., in) x (in, out): flatten leading dims so the product is one GEMM.
                (x.reshape((rows, in_dim))?.matmul(&w.t()?)?, b, w.dim(0)?)
            }
            Lin::Bf16 { w, b } => {
                if in_dim != w.cols {
                    candle_core::bail!("linear layer expects {} inputs, got {in_dim}", w.cols);
                }
                let xv: Vec<f32> = x.flatten_all()?.to_vec1()?;
                (Tensor::from_vec(w.matmul(&xv, rows), (rows, w.rows), x.device())?, b, w.rows)
            }
        };
        let mut out = dims;
        *out.last_mut().unwrap() = out_dim;
        let y = y.reshape(out)?;
        match b {
            Some(b) => y.broadcast_add(b),
            None => Ok(y),
        }
    }

    /// Bytes this layer's weights take in memory.
    pub fn weight_bytes(&self) -> usize {
        match self {
            Lin::F32 { w, .. } => w.elem_count() * 4,
            Lin::Bf16 { w, .. } => w.bytes(),
        }
    }
}

/// RMSNorm in f32: x * rsqrt(mean(x^2) + eps) * w (same as torch F.rms_norm / HF Qwen2RMSNorm).
pub struct RmsNorm {
    pub w: Tensor,
    pub eps: f32,
}

impl RmsNorm {
    pub fn load(ld: &Loader, dim: usize, eps: f32) -> Result<Self> {
        Ok(Self { w: ld.get(dim, "weight")?, eps })
    }
    pub fn forward(&self, x: &Tensor) -> Result<Tensor> {
        candle_nn::ops::rms_norm(&x.contiguous()?, &self.w, self.eps)
    }
}

/// Plain softmax attention. q: (b, h, lq, d), k/v: (b, h, lk, d); mask broadcastable to (b, h, lq, lk).
pub fn attention(q: &Tensor, k: &Tensor, v: &Tensor, mask: Option<&Tensor>) -> Result<Tensor> {
    let d = q.dim(D::Minus1)? as f64;
    let mut s = (q.matmul(&k.t()?)? * (1.0 / d.sqrt()))?;
    if let Some(m) = mask {
        s = s.broadcast_add(m)?;
    }
    let p = candle_nn::ops::softmax_last_dim(&s)?;
    p.matmul(v)
}
