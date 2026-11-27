//! torch's CUDA random stream, reproduced on the CPU, so a take seed means the same
//! starting noise here as it did in the PyTorch films.
//!
//! `torch.randn(n, device="cuda")` (torch 2.7, aten/src/ATen/native/cuda/DistributionTemplates.h)
//! runs cuRAND's Philox4x32-10 with key = seed and counter = [offset / 4, 0, thread index, 0],
//! turns outputs 0 and 1 into a Box-Muller pair, and writes the first normal of thread i to
//! element i (true for every n up to 256 * the device's block limit; we only draw 64).
//! Each randn call advances the generator's offset by 4, i.e. by one counter block.
//!
//! Measured against torch 2.7.1+cu128 on the RTX 4090 (reference/philox_check.py): f32 values
//! agree to 2e-6 (CUDA's sinf/logf round differently from ours); after the bf16 rounding the
//! production path applies, 5,693 of 5,696 values are identical and 3 differ by one bf16 step.

const M0: u32 = 0xD251_1F53;
const M1: u32 = 0xCD9E_8D57;
const W0: u32 = 0x9E37_79B9;
const W1: u32 = 0xBB67_AE85;

fn philox4x32_10(mut c: [u32; 4], mut k: [u32; 2]) -> [u32; 4] {
    for round in 0..10 {
        if round > 0 {
            k[0] = k[0].wrapping_add(W0);
            k[1] = k[1].wrapping_add(W1);
        }
        let p0 = M0 as u64 * c[0] as u64;
        let p1 = M1 as u64 * c[2] as u64;
        c = [(p1 >> 32) as u32 ^ c[1] ^ k[0], p1 as u32, (p0 >> 32) as u32 ^ c[3] ^ k[1], p0 as u32];
    }
    c
}

/// Round an f32 to the nearest bfloat16 (ties to even), returned as f32.
pub fn to_bf16(x: f32) -> f32 {
    let b = x.to_bits();
    let r = b.wrapping_add(0x7FFF + ((b >> 16) & 1));
    f32::from_bits(r & 0xFFFF_0000)
}

/// The CUDA generator after `torch.manual_seed(seed)`.
pub struct TorchCudaRng {
    seed: u64,
    /// Counter block = number of randn calls made so far.
    block: u64,
}

impl TorchCudaRng {
    pub fn new(seed: u64) -> Self {
        Self { seed, block: 0 }
    }

    /// One `torch.randn(n, device="cuda", dtype=float32)` call.
    pub fn randn(&mut self, n: usize) -> Vec<f32> {
        assert!(n <= 4096, "element-to-thread mapping only verified for small draws");
        let inv = 2.328_306_4e-10_f32;
        let inv_2pi = inv * 6.283_185_5_f32;
        let key = [self.seed as u32, (self.seed >> 32) as u32];
        let ctr_lo = [self.block as u32, (self.block >> 32) as u32];
        let out = (0..n)
            .map(|i| {
                let x = philox4x32_10([ctr_lo[0], ctr_lo[1], i as u32, 0], key);
                let u = x[0] as f32 * inv + inv / 2.0;
                let v = x[1] as f32 * inv_2pi + inv_2pi / 2.0;
                let s = (-2.0 * (u as f64).ln()).sqrt();
                ((v as f64).sin() * s) as f32
            })
            .collect();
        self.block += 1;
        out
    }

    /// Skip randn calls whose values are not used (each advances the stream by one block).
    pub fn skip(&mut self, calls: u64) {
        self.block += calls;
    }
}
