//! CPU fast path: linear layers computed straight from the weights as they are stored (bf16),
//! with the output rows shared across the model's threads.
//!
//! Why: in the AR loop every linear layer sees 1 to 6 input rows, so a step is one pass over
//! each weight matrix and the cost is memory traffic, not arithmetic. Here the weights stay in
//! the memory-mapped file as bf16 (no copy at load, half the traffic of f32) and are widened to
//! f32 inside the dot product. bf16 -> f32 is exact, so the arithmetic is the same f32
//! arithmetic as candle's; only the order of the additions differs.
//!
//! Every row count goes through the same kernel, `FEW` input rows per pass (the prompt
//! prefill and the audio decoder have hundreds of rows). Nothing here goes through candle's
//! GEMM, on purpose: that library sizes its blocks from the cache of whichever core it first
//! runs on, so on a CPU with two kinds of core the rounding, and with it the take, changed
//! from run to run. This kernel adds in one fixed order: sixteen partial sums, fused
//! multiply-adds, folded the same way every time. The plain-Rust fallback for CPUs without
//! AVX2 and FMA uses the same order and gives the same bits.
//!
//! The mapping belongs to the model that opened it: every `RawBf16` holds its own reference to
//! the file mapping, and nothing here is global.

use anyhow::{Result, anyhow};
use candle_core::safetensors::MmapedSafetensors;
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

pub const FEW: usize = 8;

/// A (rows x cols) bf16 matrix living in a memory-mapped weight file.
pub struct RawBf16 {
    ptr: *const u8,
    pub rows: usize,
    pub cols: usize,
    _keep: Arc<MmapedSafetensors>,
}

// The pointer targets a read-only file mapping kept alive by `_keep`.
unsafe impl Send for RawBf16 {}
unsafe impl Sync for RawBf16 {}

#[inline(always)]
fn widen(bits: u16) -> f32 {
    f32::from_bits((bits as u32) << 16)
}

impl RawBf16 {
    /// `Ok(None)` when the tensor is not stored as bf16. The stored shape and byte length are
    /// checked here, once, so every later row access can rely on `rows * cols * 2` mapped bytes.
    pub fn open(store: &Arc<MmapedSafetensors>, name: &str, rows: usize, cols: usize) -> Result<Option<Self>> {
        let view = store.get(name)?;
        if format!("{:?}", view.dtype()) != "BF16" {
            return Ok(None);
        }
        if view.shape() != [rows, cols].as_slice() {
            return Err(anyhow!("{name}: stored shape {:?}, expected [{rows}, {cols}]", view.shape()));
        }
        let data = view.data();
        if rows == 0 || cols == 0 || data.len() != rows * cols * 2 {
            return Err(anyhow!("{name}: {} bytes for {rows}x{cols} bf16", data.len()));
        }
        Ok(Some(Self { ptr: data.as_ptr(), rows, cols, _keep: store.clone() }))
    }

    /// Start of row `r`. Safety: the caller guarantees `r < self.rows`.
    #[inline(always)]
    unsafe fn row_ptr(&self, r: usize) -> *const u16 {
        unsafe { self.ptr.add(r * self.cols * 2) as *const u16 }
    }

    pub fn bytes(&self) -> usize {
        self.rows * self.cols * 2
    }

    /// One row as f32, appended to `out` (embedding lookup). The row index is checked.
    pub fn push_row_f32(&self, r: usize, out: &mut Vec<f32>) -> Result<()> {
        if r >= self.rows {
            return Err(anyhow!("row {r} is outside a {}-row matrix", self.rows));
        }
        // Safety: r < rows was checked on the line above.
        let p = unsafe { self.row_ptr(r) };
        out.extend((0..self.cols).map(|k| widen(unsafe { p.add(k).read_unaligned() })));
        Ok(())
    }

    /// y (n x rows) = x (n x cols) * W^T for any number of input rows, `FEW` rows per pass.
    pub fn matmul(&self, x: &[f32], n: usize) -> Vec<f32> {
        assert!(n >= 1 && x.len() == n * self.cols, "matmul: {} values for {n} rows of {}", x.len(), self.cols);
        if n <= FEW {
            return self.matmul_few(x, n);
        }
        let mut y = Vec::with_capacity(n * self.rows);
        for group in x.chunks(FEW * self.cols) {
            y.extend(self.matmul_few(group, group.len() / self.cols));
        }
        y
    }

    /// y (n x rows) = x (n x cols) * W^T for n <= FEW input rows; `x` is row-major.
    pub fn matmul_few(&self, x: &[f32], n: usize) -> Vec<f32> {
        assert!(n >= 1 && n <= FEW && x.len() == n * self.cols, "matmul_few: {} values for {n} rows of {}", x.len(), self.cols);
        let (rows, cols) = (self.rows, self.cols);
        // (rows x n), so each task writes one contiguous slice
        let mut yt = vec![0f32; rows * n];
        let per_task = 16; // output rows per task: small enough for work stealing across mixed cores
        yt.par_chunks_mut(per_task * n).enumerate().for_each(|(ci, chunk)| {
            for (j, out) in chunk.chunks_mut(n).enumerate() {
                // Safety: `yt` has exactly `rows` chunks of `n`, so ci * per_task + j < rows;
                // `x` holds n * cols values (asserted above).
                unsafe { dot_few(self.row_ptr(ci * per_task + j), cols, x, n, out) };
            }
        });
        if n == 1 {
            return yt;
        }
        let mut y = vec![0f32; n * rows];
        for o in 0..rows {
            for r in 0..n {
                y[r * rows + o] = yt[o * n + r];
            }
        }
        y
    }
}

/// out[r] = sum_k w[k] * x[r * cols + k] for r in 0..n.
/// Safety: `w` points at `cols` readable bf16 values and `x.len() >= n * cols`.
unsafe fn dot_few(w: *const u16, cols: usize, x: &[f32], n: usize, out: &mut [f32]) {
    #[cfg(target_arch = "x86_64")]
    {
        // RW_VOICE_SCALAR=1 forces the plain-Rust path, to check that it gives the same bits.
        static AVX2: OnceLock<bool> = OnceLock::new();
        if *AVX2.get_or_init(|| std::env::var_os("RW_VOICE_SCALAR").is_none() && is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
            unsafe {
                match n {
                    1 => avx2::dot::<1>(w, cols, x, out),
                    2 => avx2::dot::<2>(w, cols, x, out),
                    3 => avx2::dot::<3>(w, cols, x, out),
                    4 => avx2::dot::<4>(w, cols, x, out),
                    5 => avx2::dot::<5>(w, cols, x, out),
                    6 => avx2::dot::<6>(w, cols, x, out),
                    7 => avx2::dot::<7>(w, cols, x, out),
                    _ => avx2::dot::<8>(w, cols, x, out),
                }
            }
            return;
        }
    }
    // The same sums in the same order as the AVX2 kernel below, one lane at a time.
    let wv = |k: usize| widen(unsafe { w.add(k).read_unaligned() });
    for r in 0..n {
        let xr = &x[r * cols..(r + 1) * cols];
        let (mut a0, mut a1) = ([0f32; 8], [0f32; 8]);
        let mut k = 0;
        while k + 16 <= cols {
            for j in 0..8 {
                a0[j] = wv(k + j).mul_add(xr[k + j], a0[j]);
                a1[j] = wv(k + 8 + j).mul_add(xr[k + 8 + j], a1[j]);
            }
            k += 16;
        }
        if k + 8 <= cols {
            for j in 0..8 {
                a0[j] = wv(k + j).mul_add(xr[k + j], a0[j]);
            }
            k += 8;
        }
        let s: [f32; 8] = std::array::from_fn(|j| a0[j] + a1[j]);
        let lo = [s[0] + s[4], s[1] + s[5], s[2] + s[6], s[3] + s[7]];
        let mut t = (lo[0] + lo[2]) + (lo[1] + lo[3]);
        for kk in k..cols {
            t += wv(kk) * xr[kk];
        }
        out[r] = t;
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn load8(w: *const u16) -> __m256 {
        // 8 bf16 values -> 8 f32: zero-extend to 32 bits and move into the high half
        unsafe { _mm256_castsi256_ps(_mm256_slli_epi32::<16>(_mm256_cvtepu16_epi32(_mm_loadu_si128(w as *const __m128i)))) }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn dot<const R: usize>(w: *const u16, cols: usize, x: &[f32], out: &mut [f32]) {
        unsafe {
            let xp = x.as_ptr();
            let mut a0 = [_mm256_setzero_ps(); R];
            let mut a1 = [_mm256_setzero_ps(); R];
            let mut k = 0;
            while k + 16 <= cols {
                let w0 = load8(w.add(k));
                let w1 = load8(w.add(k + 8));
                for r in 0..R {
                    let xr = xp.add(r * cols + k);
                    a0[r] = _mm256_fmadd_ps(w0, _mm256_loadu_ps(xr), a0[r]);
                    a1[r] = _mm256_fmadd_ps(w1, _mm256_loadu_ps(xr.add(8)), a1[r]);
                }
                k += 16;
            }
            if k + 8 <= cols {
                let w0 = load8(w.add(k));
                for r in 0..R {
                    a0[r] = _mm256_fmadd_ps(w0, _mm256_loadu_ps(xp.add(r * cols + k)), a0[r]);
                }
                k += 8;
            }
            for r in 0..R {
                let s = _mm256_add_ps(a0[r], a1[r]);
                let lo = _mm_add_ps(_mm256_castps256_ps128(s), _mm256_extractf128_ps::<1>(s));
                let h = _mm_add_ps(lo, _mm_movehl_ps(lo, lo));
                let mut t = _mm_cvtss_f32(_mm_add_ss(h, _mm_shuffle_ps::<1>(h, h)));
                for kk in k..cols {
                    t += super::widen(w.add(kk).read_unaligned()) * *xp.add(r * cols + kk);
                }
                out[r] = t;
            }
        }
    }
}
