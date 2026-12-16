//! Pitch shifter de baixa latência (para mudar a afinação sem mexer nas tarraxas).
//!
//! Algoritmo: duas "cabeças de leitura" percorrem uma linha de atraso numa
//! velocidade diferente da escrita (razão de altura). Cada cabeça lê um grão de
//! `L` amostras com janela sen², defasadas de meio grão: a soma das janelas é
//! sempre 1, então o volume fica constante.
//!
//! O que evita o som "fasado" dos shifters simples: quando uma cabeça começa um
//! grão novo, o ponto de partida é escolhido por correlação com a cabeça que está
//! tocando (como no WSOLA), para que as ondas se encaixem em fase.

use super::Processor;
use crate::params::SlotShared;
use std::f32::consts::PI;
use std::sync::Arc;

const BUF_LEN: usize = 1 << 16; // ~1,4 s a 48 kHz
const MASK: usize = BUF_LEN - 1;
const MATCH_LEN: usize = 256; // amostras comparadas na correlação
const MAX_SEARCH_MS: f32 = 14.0;

/// (duração do grão em ms, alcance da busca de fase em ms)
pub const MODES: [(f32, f32); 3] = [(20.0, 12.5), (32.0, 12.5), (50.0, 14.0)];

#[derive(Clone, Copy)]
struct Tap {
    pos: usize,
    delay: f32,
}

pub struct PitchShift {
    shared: Arc<SlotShared>,
    sr: f32,
    buf: [Vec<f32>; 2],
    w: usize,
    taps: [Tap; 2],
    grain: usize,
    reference: Vec<f32>,
    cand: Vec<f32>,
    energy: Vec<f32>,
    scores: Vec<f32>,
}

impl PitchShift {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let max_search = (MAX_SEARCH_MS * 0.001 * sr) as usize + 1;
        let mut s = Self {
            shared,
            sr,
            buf: [vec![0.0; BUF_LEN], vec![0.0; BUF_LEN]],
            w: 0,
            taps: [Tap { pos: 0, delay: 48.0 }; 2],
            grain: 0,
            reference: vec![0.0; MATCH_LEN],
            cand: vec![0.0; max_search + MATCH_LEN],
            energy: vec![0.0; max_search + MATCH_LEN + 1],
            scores: vec![0.0; max_search + 1],
        };
        s.set_grain(MODES[1].0);
        s
    }

    fn set_grain(&mut self, ms: f32) {
        let g = ((ms * 0.001 * self.sr) as usize).max(64);
        if g != self.grain {
            self.grain = g;
            self.taps[0].pos = 0;
            self.taps[1].pos = g / 2;
        }
    }

    /// Leitura com interpolação de Hermite (4 pontos) a `d` amostras atrás.
    #[inline]
    fn read(buf: &[f32], w: usize, d: f32) -> f32 {
        let di = d.floor();
        let f = d - di;
        let i = w.wrapping_sub(di as usize);
        // pontos em ordem temporal: x0 (mais novo que o alvo) ... x3
        let xm1 = buf[(i.wrapping_add(1)) & MASK];
        let x0 = buf[i & MASK];
        let x1 = buf[(i.wrapping_sub(1)) & MASK];
        let x2 = buf[(i.wrapping_sub(2)) & MASK];
        // f = 0 → x0; f = 1 → x1 (mais antigo)
        let c0 = x0;
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * f + c2) * f + c1) * f + c0
    }

    /// Escolhe o atraso inicial de um grão novo: o que melhor continua a onda da outra cabeça.
    fn pick_delay(&mut self, base: f32, other_delay: f32, search: usize) -> f32 {
        let b = &self.buf[0];
        let w = self.w;
        let od = other_delay.floor() as usize;
        let frac = other_delay - od as f32; // alinhamento fino: mantém a fração da outra cabeça
        let mut ref_energy = 0.0f32;
        for j in 0..MATCH_LEN {
            let v = b[w.wrapping_sub(od + j) & MASK];
            self.reference[j] = v;
            ref_energy += v * v;
        }
        if ref_energy < 1e-9 {
            return base; // silêncio: tanto faz
        }
        let base_i = base.round() as usize;
        let n = search + MATCH_LEN;
        self.energy[0] = 0.0;
        for k in 0..n {
            let v = b[w.wrapping_sub(base_i + k) & MASK];
            self.cand[k] = v;
            self.energy[k + 1] = self.energy[k] + v * v;
        }
        let mut best_score = f32::MIN;
        for d in 0..=search {
            let seg = &self.cand[d..d + MATCH_LEN];
            let mut acc = [0.0f32; 8];
            for (a, c) in self.reference.chunks_exact(8).zip(seg.chunks_exact(8)) {
                for t in 0..8 {
                    acc[t] += a[t] * c[t];
                }
            }
            let dot: f32 = acc.iter().sum();
            let e = self.energy[d + MATCH_LEN] - self.energy[d];
            let score = dot / (e + 1e-6).sqrt();
            self.scores[d] = score;
            best_score = best_score.max(score);
        }
        // O primeiro encaixe quase tão bom quanto o melhor: menos atraso médio
        // (o melhor costuma estar um ciclo inteiro mais longe, sem ganho audível).
        let limit = if best_score > 0.0 { 0.95 * best_score } else { best_score };
        let mut pick = 0usize;
        for d in 0..=search {
            // Só picos de verdade: as bordas da busca contam apenas se forem o melhor de todos.
            let interior = d > 0 && d < search && self.scores[d] >= self.scores[d - 1] && self.scores[d] >= self.scores[d + 1];
            if self.scores[d] >= limit && (interior || self.scores[d] >= best_score) {
                pick = d;
                break;
            }
        }
        base_i as f32 + pick as f32 + frac
    }
}

impl Processor for PitchShift {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let semis = self.shared.p(0).round();
        let cents = self.shared.p(1);
        let mix = self.shared.p(2) * 0.01;
        let mode = (self.shared.p(3).round() as usize).min(MODES.len() - 1);
        let (grain_ms, search_ms) = MODES[mode];
        self.set_grain(grain_ms);
        let ratio = 2f32.powf((semis + cents * 0.01) / 12.0);
        let st = *stereo;

        if (ratio - 1.0).abs() < 1e-4 {
            // Sem mudança: só guarda o histórico (para não estalar ao girar o knob).
            for i in 0..l.len() {
                self.buf[0][self.w] = l[i];
                if st {
                    self.buf[1][self.w] = r[i];
                }
                self.w = (self.w + 1) & MASK;
            }
            return;
        }

        let grain = self.grain;
        let search = ((search_ms * 0.001 * self.sr) as usize).min(self.cand.len() - MATCH_LEN);
        let drift = 1.0 - ratio; // variação do atraso por amostra
        let sweep = drift * grain as f32;
        let dmin = 4.0;
        let base = if sweep >= 0.0 { dmin } else { dmin - sweep };

        for i in 0..l.len() {
            self.buf[0][self.w] = l[i];
            if st {
                self.buf[1][self.w] = r[i];
            }
            let mut out_l = 0.0;
            let mut out_r = 0.0;
            for k in 0..2 {
                if self.taps[k].pos == 0 {
                    let other = self.taps[1 - k].delay;
                    self.taps[k].delay = self.pick_delay(base, other, search);
                }
                let t = self.taps[k];
                let win = (PI * t.pos as f32 / grain as f32).sin().powi(2);
                out_l += win * Self::read(&self.buf[0], self.w, t.delay);
                if st {
                    out_r += win * Self::read(&self.buf[1], self.w, t.delay);
                }
                let tk = &mut self.taps[k];
                tk.delay = (tk.delay + drift).clamp(1.0, (BUF_LEN - 8) as f32);
                tk.pos += 1;
                if tk.pos >= grain {
                    tk.pos = 0;
                }
            }
            l[i] = l[i] * (1.0 - mix) + out_l * mix;
            if st {
                r[i] = r[i] * (1.0 - mix) + out_r * mix;
            }
            self.w = (self.w + 1) & MASK;
        }
    }

    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|b| b.fill(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::effects::BuiltinKind;

    fn run(semis: f32, freq: f32, mode: f32) -> Vec<f32> {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(BuiltinKind::Pitch.defs(), &[semis, 0.0, 100.0, mode], false));
        let mut p = PitchShift::new(sr, shared);
        let n = 48000 * 2;
        let mut x: Vec<f32> = (0..n).map(|i| 0.5 * (2.0 * PI * freq * i as f32 / sr).sin()).collect();
        let mut r = vec![0.0; n];
        for (cl, cr) in x.chunks_mut(128).zip(r.chunks_mut(128)) {
            let mut st = false;
            p.process(cl, cr, &mut st);
        }
        x
    }

    /// Frequência pela contagem de cruzamentos por zero (sinal senoidal).
    fn freq_of(y: &[f32], sr: f32) -> f32 {
        let mut crossings = Vec::new();
        for i in 1..y.len() {
            if y[i - 1] < 0.0 && y[i] >= 0.0 {
                let t = (i - 1) as f32 + y[i - 1] / (y[i - 1] - y[i]);
                crossings.push(t);
            }
        }
        let n = crossings.len() - 1;
        sr * n as f32 / (crossings[n] - crossings[0])
    }

    #[test]
    fn shifts_pitch_accurately() {
        for &(semis, f) in &[(-1.0f32, 196.0f32), (-2.0, 146.83), (-5.0, 110.0), (2.0, 220.0), (-12.0, 330.0), (7.0, 110.0)] {
            for mode in 0..3 {
                let y = run(semis, f, mode as f32);
                let got = freq_of(&y[24000..], 48000.0);
                let want = f * 2f32.powf(semis / 12.0);
                let cents = 1200.0 * (got / want).log2();
                assert!(cents.abs() < 3.0, "{semis:+} st em {f} Hz (modo {mode}): {got:.2} Hz, queria {want:.2} ({cents:+.1} cents)");
            }
        }
    }

    #[test]
    fn average_delay_is_low() {
        // Atraso médio ponderado pelas janelas, para notas da guitarra.
        for &(semis, f) in &[(-2.0f32, 82.41f32), (-2.0, 196.0), (-1.0, 329.63), (-5.0, 110.0)] {
            let sr = 48000.0;
            let shared = Arc::new(SlotShared::new(BuiltinKind::Pitch.defs(), &[semis, 0.0, 100.0, 1.0], false));
            let mut p = PitchShift::new(sr, shared);
            let (mut acc, mut wsum) = (0.0f64, 0.0f64);
            let mut t = 0usize;
            for _ in 0..(48000 / 128) {
                let mut l: Vec<f32> = (0..128).map(|i| 0.5 * (2.0 * PI * f * (t + i) as f32 / sr).sin()).collect();
                t += 128;
                let mut r = vec![0.0; 128];
                let mut st = false;
                p.process(&mut l, &mut r, &mut st);
                for tap in p.taps.iter() {
                    let w = (PI * tap.pos as f32 / p.grain as f32).sin().powi(2) as f64;
                    acc += w * tap.delay as f64;
                    wsum += w;
                }
            }
            let ms = acc / wsum / 48.0;
            eprintln!("{semis:+} st em {f} Hz: atraso médio {ms:.2} ms");
            // Limite físico: até um ciclo da nota para alinhar a fase + metade da varredura do grão.
            let ratio = 2f64.powf(semis as f64 / 12.0);
            let bound = 1000.0 / f as f64 + 0.5 * (1.0 - ratio).abs() * MODES[1].0 as f64 + 1.0;
            assert!(ms < bound, "{semis:+} st em {f} Hz: atraso médio {ms:.2} ms (limite {bound:.2})");
        }
    }

    #[test]
    fn keeps_level_steady() {
        // Volume não pode "respirar" a cada grão (sinal de fase ruim nas emendas).
        for &(semis, f) in &[(-2.0f32, 110.0f32), (-1.0, 82.41), (-5.0, 196.0), (3.0, 146.83)] {
            let y = run(semis, f, 1.0);
            let block = 960; // 20 ms
            let rms: Vec<f32> = y[24000..].chunks(block).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect();
            let (mn, mx) = rms.iter().fold((f32::MAX, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
            let swing_db = 20.0 * (mx / mn).log10();
            assert!(swing_db < 1.5, "{semis:+} st em {f} Hz: volume oscila {swing_db:.2} dB");
            let level = 20.0 * (mx / 0.3536).log10();
            assert!(level.abs() < 1.5, "nível mudou {level:.2} dB");
        }
    }
}
