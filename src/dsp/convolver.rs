//! Convolução de IR com **latência zero**.
//!
//! As primeiras `P` amostras da IR (a "cabeça") são convolvidas direto no tempo,
//! amostra por amostra. O resto (a "cauda") usa convolução por FFT particionada
//! uniformemente (UPOLS, overlap-save). A cauda tem atraso inerente de `P`
//! amostras, que coincide exatamente com o início dela na IR: o resultado é a
//! convolução completa, sem nenhuma latência adicional.

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::Arc;

pub const PARTITION: usize = 128;

pub struct Convolver {
    p: usize,
    // Cabeça (FIR direto)
    head: Vec<f32>,
    hist: Vec<f32>, // 2p, janela circular "duplicada" para leitura contígua
    hist_pos: usize,
    // Cauda (UPOLS)
    parts: Vec<Vec<Complex32>>,
    fdl: Vec<Vec<Complex32>>,
    fdl_pos: usize,
    in_blk: Vec<f32>,
    in_fill: usize,
    acc: Vec<Complex32>,
    time_buf: Vec<f32>,
    out_tail: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    scratch_f: Vec<Complex32>,
    scratch_i: Vec<Complex32>,
    norm: f32,
}

impl Convolver {
    /// Cria o convolvedor (aloca tudo aqui, fora da thread de áudio).
    pub fn new(ir: &[f32]) -> Self {
        let p = PARTITION;
        let n = 2 * p;
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let ifft = planner.plan_fft_inverse(n);
        let bins = p + 1;

        let mut head = vec![0.0; p];
        let hl = ir.len().min(p);
        head[..hl].copy_from_slice(&ir[..hl]);

        let tail = if ir.len() > p { &ir[p..] } else { &[][..] };
        let k = tail.len().div_ceil(p);
        let mut scratch_f = fft.make_scratch_vec();
        let mut parts = Vec::with_capacity(k);
        for chunk in tail.chunks(p) {
            let mut t = vec![0.0f32; n];
            t[..chunk.len()].copy_from_slice(chunk);
            let mut spec = vec![Complex32::new(0.0, 0.0); bins];
            fft.process_with_scratch(&mut t, &mut spec, &mut scratch_f).expect("fft");
            parts.push(spec);
        }
        Self {
            p,
            head,
            hist: vec![0.0; 2 * p],
            hist_pos: 0,
            fdl: vec![vec![Complex32::new(0.0, 0.0); bins]; k],
            parts,
            fdl_pos: 0,
            in_blk: vec![0.0; n],
            in_fill: 0,
            acc: vec![Complex32::new(0.0, 0.0); bins],
            time_buf: vec![0.0; n],
            out_tail: vec![0.0; p],
            scratch_i: ifft.make_scratch_vec(),
            scratch_f,
            fft,
            ifft,
            norm: 1.0 / n as f32,
        }
    }

    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.in_blk.fill(0.0);
        self.out_tail.fill(0.0);
        self.in_fill = 0;
        for f in &mut self.fdl {
            f.fill(Complex32::new(0.0, 0.0));
        }
    }

    /// Processa no lugar. Sem alocação.
    pub fn process(&mut self, buf: &mut [f32]) {
        let p = self.p;
        for s in buf.iter_mut() {
            let x = *s;
            // --- cabeça ---
            self.hist_pos = if self.hist_pos == 0 { p - 1 } else { self.hist_pos - 1 };
            self.hist[self.hist_pos] = x;
            self.hist[self.hist_pos + p] = x;
            let win = &self.hist[self.hist_pos..self.hist_pos + p];
            let mut y = dot(&self.head, win);

            // --- cauda ---
            if !self.parts.is_empty() {
                y += self.out_tail[self.in_fill];
                self.in_blk[p + self.in_fill] = x;
                self.in_fill += 1;
                if self.in_fill == p {
                    self.tail_block();
                }
            }
            *s = y;
        }
    }

    fn tail_block(&mut self) {
        let p = self.p;
        let k = self.parts.len();
        self.time_buf.copy_from_slice(&self.in_blk);
        let slot = &mut self.fdl[self.fdl_pos];
        self.fft.process_with_scratch(&mut self.time_buf, slot, &mut self.scratch_f).ok();

        self.acc.fill(Complex32::new(0.0, 0.0));
        for i in 0..k {
            let idx = (self.fdl_pos + k - i) % k;
            let x = &self.fdl[idx];
            let h = &self.parts[i];
            for ((a, xv), hv) in self.acc.iter_mut().zip(x.iter()).zip(h.iter()) {
                *a += xv * hv;
            }
        }
        // O bin DC e o de Nyquist precisam ter parte imaginária zero para a IFFT real.
        self.acc[0].im = 0.0;
        self.acc[p].im = 0.0;
        self.ifft.process_with_scratch(&mut self.acc, &mut self.time_buf, &mut self.scratch_i).ok();
        for i in 0..p {
            self.out_tail[i] = self.time_buf[p + i] * self.norm;
        }
        self.in_blk.copy_within(p.., 0);
        self.in_fill = 0;
        self.fdl_pos = (self.fdl_pos + 1) % k;
    }
}

#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    // 8 acumuladores independentes: o compilador vetoriza (SSE/AVX).
    let mut acc = [0.0f32; 8];
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    let mut s: f32 = acc.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        s += x * y;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(x: &[f32], h: &[f32]) -> Vec<f32> {
        (0..x.len())
            .map(|n| (0..h.len()).filter(|&k| k <= n).map(|k| h[k] * x[n - k]).sum())
            .collect()
    }

    #[test]
    fn matches_direct_convolution_with_zero_latency() {
        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let h: Vec<f32> = (0..1000).map(|i| rnd() * (-(i as f32) / 300.0).exp()).collect();
        let x: Vec<f32> = (0..3000).map(|_| rnd()).collect();
        let want = naive(&x, &h);
        let mut c = Convolver::new(&h);
        let mut got = x.clone();
        // Blocos de tamanhos irregulares, como chegam da placa de som.
        let mut pos = 0;
        for size in [1usize, 7, 64, 128, 200, 33].iter().cycle() {
            if pos >= got.len() {
                break;
            }
            let end = (pos + size).min(got.len());
            c.process(&mut got[pos..end]);
            pos = end;
        }
        let err = want.iter().zip(&got).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 1e-4, "erro máximo {err}");
    }
}
