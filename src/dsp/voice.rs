//! Efeitos para voz: afinação automática (autotune) e de-esser.

use super::biquad::{Biquad, FilterType};
use super::effects::BuiltinKind;
use super::pitch::PitchShift;
use super::vocal::KEYS;
use super::{time_coef, Processor};
use crate::engine::MAX_BLOCK;
use crate::keyfind::KeyShared;
use crate::params::{ParamDef, SlotShared};
use std::sync::Arc;

// ---------------------------------------------------------------- Autotune

pub const TUNE_SCALES: &[&str] = &["Cromática", "Maior", "Menor", "Pentatônica maior", "Pentatônica menor", "Blues"];
const SCALE_NOTES: [&[i32]; 6] = [
    &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    &[0, 2, 4, 5, 7, 9, 11],
    &[0, 2, 3, 5, 7, 8, 10],
    &[0, 2, 4, 7, 9],
    &[0, 3, 5, 7, 10],
    &[0, 3, 5, 6, 7, 10],
];

pub const AUTOTUNE: &[ParamDef] = &[
    ParamDef::choice("Tom", KEYS, 0),
    ParamDef::choice("Escala", TUNE_SCALES, 0),
    ParamDef::log("Velocidade", 1.0, 400.0, 35.0, "ms"),
    ParamDef::lin("Força", 0.0, 100.0, 100.0, "%"),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
    // Desligado por padrão: presets antigos continuam com o tom escolhido neles.
    ParamDef::toggle("Tom automático", false),
];

/// Posição de "Tom automático" em `AUTOTUNE`.
pub const TUNE_AUTO: usize = 5;

/// Nota mais próxima de `midi` (fracionário) dentro da escala; `key` 0 = Dó.
#[cfg(test)]
fn snap_to_scale(midi: f32, key: i32, scale: usize) -> f32 {
    snap_to_notes(midi, scale_mask(key, scale))
}

/// Notas de uma escala, um bit por nota (bit 0 = Dó).
fn scale_mask(key: i32, scale: usize) -> u32 {
    SCALE_NOTES[scale.min(SCALE_NOTES.len() - 1)].iter().fold(0, |m, n| m | 1 << (n + key).rem_euclid(12))
}

/// Nota mais próxima de `midi` entre as aceitas.
fn snap_to_notes(midi: f32, mask: u32) -> f32 {
    let base = midi.floor() as i32;
    let mut best = base as f32;
    let mut dist = f32::MAX;
    for cand in (base - 6)..=(base + 6) {
        if mask >> cand.rem_euclid(12) & 1 == 1 {
            let d = (cand as f32 - midi).abs();
            if d < dist {
                dist = d;
                best = cand as f32;
            }
        }
    }
    best
}

const WINDOW: usize = 512; // amostras a ~16 kHz: 32 ms, cobre duas vezes um período de 65 Hz
const HOP_SECONDS: f32 = 0.005;

/// Afinação automática: detecta a nota cantada (YIN) e empurra para a nota
/// certa da escala com o pitch shifter. Velocidade baixa (1–10 ms) dá o efeito
/// "robótico" famoso; 30–80 ms corrige sem chamar atenção.
pub struct AutoTune {
    shared: Arc<SlotShared>,
    shifter: PitchShift,
    inner: Arc<SlotShared>,
    sr: f32,
    decim: usize,
    ring: Vec<f32>,
    ring_pos: usize,
    hop: usize,
    since: usize,
    work: Vec<f32>,
    diff: Vec<f32>,
    target: Option<f32>,
    /// Correção atual, em semitons.
    corr: f32,
    /// Correção pedida pela última análise.
    want: f32,
    silent_hops: u32,
    /// Altura na análise anterior: só notas firmes contam para achar o tom.
    prev: f32,
    keys: &'static KeyShared,
    dry: Vec<f32>,
    scratch: Vec<f32>,
}

impl AutoTune {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        // Grão curto: menos atraso, e a voz quase não sente a diferença.
        let inner = Arc::new(SlotShared::new(BuiltinKind::Pitch.defs(), &[0.0, 0.0, 100.0, 0.0], false));
        let decim = ((sr / 16000.0).round() as usize).max(1);
        let sr_d = sr / decim as f32;
        Self {
            shared,
            shifter: PitchShift::new(sr, inner.clone()),
            inner,
            sr,
            decim,
            ring: vec![0.0; WINDOW * decim],
            ring_pos: 0,
            hop: (HOP_SECONDS * sr) as usize,
            since: 0,
            work: vec![0.0; WINDOW],
            diff: Vec::with_capacity((sr_d / 60.0) as usize + 2),
            target: None,
            corr: 0.0,
            want: 0.0,
            silent_hops: 0,
            prev: 0.0,
            keys: &crate::keyfind::KEY,
            dry: vec![0.0; MAX_BLOCK],
            scratch: vec![0.0; MAX_BLOCK],
        }
    }

    fn analyze(&mut self) {
        let n = self.ring.len();
        let mut energy = 0.0f32;
        for i in 0..WINDOW {
            let mut acc = 0.0;
            for k in 0..self.decim {
                acc += self.ring[(self.ring_pos + i * self.decim + k) % n];
            }
            let v = acc / self.decim as f32;
            self.work[i] = v;
            energy += v * v;
        }
        let voiced = (energy / WINDOW as f32).sqrt() > 0.003;
        let hz = if voiced {
            let sr_d = self.sr / self.decim as f32;
            crate::tuner::yin_range(&self.work, sr_d, &mut self.diff, 65.0, 1100.0)
        } else {
            None
        };
        let Some(hz) = hz else {
            // Sem nota (respiração, consoante, silêncio): solta a correção aos poucos.
            self.silent_hops += 1;
            if self.silent_hops > 8 {
                self.target = None;
                self.want = 0.0;
            }
            self.shared.meters[0].set(0.0);
            return;
        };
        self.silent_hops = 0;
        let midi = 69.0 + 12.0 * (hz / 440.0).log2();
        let mask = if self.shared.p(TUNE_AUTO) > 0.5 {
            if (midi - self.prev).abs() < 0.35 {
                self.keys.sang(midi, HOP_SECONDS);
            }
            self.keys.mask()
        } else {
            scale_mask(self.shared.p(0).round() as i32, self.shared.p(1).round() as usize)
        };
        self.prev = midi;
        let snapped = snap_to_notes(midi, mask);
        // Histerese: só troca de nota alvo quando a voz passa claramente da metade.
        let t = match self.target {
            Some(cur) if mask >> (cur as i32).rem_euclid(12) & 1 == 1 && (midi - cur).abs() < 0.62 && (snapped - cur).abs() <= 2.0 => cur,
            _ => snapped,
        };
        self.target = Some(t);
        self.want = (t - midi) * self.shared.p(3) * 0.01;
        // Para a interface: nota cantada e nota alvo.
        self.shared.meters[0].set(midi);
        self.shared.meters[1].set(t);
    }
}

impl Processor for AutoTune {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        if *stereo {
            for (a, b) in l.iter_mut().zip(r.iter()) {
                *a = 0.5 * (*a + *b);
            }
            *stereo = false;
        }
        let n = l.len().min(MAX_BLOCK);
        let rn = self.ring.len();
        for &x in l[..n].iter() {
            self.ring[self.ring_pos] = x;
            self.ring_pos = (self.ring_pos + 1) % rn;
            self.since += 1;
            if self.since >= self.hop {
                self.since = 0;
                self.analyze();
            }
        }
        // Velocidade = constante de tempo da correção.
        let speed = self.shared.p(2);
        let block_s = n as f32 / self.sr;
        let a = 1.0 - (-(block_s * 1000.0) / speed.max(0.5)).exp();
        self.corr += (self.want - self.corr) * a;
        // Nunca exatamente zero: o shifter fica sempre no mesmo caminho (sem estalo ao voltar a corrigir).
        let cents = self.corr * 100.0;
        let cents = if cents.abs() < 0.3 { 0.3f32.copysign(if cents == 0.0 { 1.0 } else { cents }) } else { cents };
        self.inner.params[0].set(0.0);
        self.inner.params[1].set(cents);
        let mix = self.shared.p(4) * 0.01;
        if mix < 0.999 {
            self.dry[..n].copy_from_slice(&l[..n]);
        }
        let mut st = false;
        self.shifter.process(&mut l[..n], &mut self.scratch[..n], &mut st);
        if mix < 0.999 {
            for (y, d) in l[..n].iter_mut().zip(&self.dry[..n]) {
                *y = *y * mix + *d * (1.0 - mix);
            }
        }
    }
    fn reset(&mut self) {
        self.shifter.reset();
        self.target = None;
        self.corr = 0.0;
        self.want = 0.0;
    }
}

// ---------------------------------------------------------------- De-esser

pub const DEESSER: &[ParamDef] = &[
    ParamDef::log("Frequência", 3000.0, 12000.0, 6500.0, "Hz"),
    ParamDef::lin("Limiar", -60.0, 0.0, -32.0, "dB"),
    ParamDef::lin("Redução máx.", 0.0, 24.0, 10.0, "dB"),
    ParamDef::toggle("Ouvir só o chiado", false),
];

/// Abaixa só os agudos quando o "s" e o "ch" ficam fortes. Detecta pelos
/// agudos (passa-altas) e corta com um shelf dinâmico, que não mexe na fase do
/// resto da voz.
pub struct DeEsser {
    shared: Arc<SlotShared>,
    sr: f32,
    hp: [[Biquad; 2]; 2],
    shelf: [Biquad; 2],
    env: f32,
    att: f32,
    rel: f32,
    gr: f32,
    count: u32,
}

impl DeEsser {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let bank = || [Biquad::new(FilterType::HighPass), Biquad::new(FilterType::HighPass)];
        Self {
            shared,
            sr,
            hp: [bank(), bank()],
            shelf: [Biquad::new(FilterType::HighShelf); 2],
            env: 0.0,
            att: time_coef(0.5, sr),
            rel: time_coef(60.0, sr),
            gr: 0.0,
            count: 0,
        }
    }
}

impl Processor for DeEsser {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let s = &self.shared;
        let f = s.p(0);
        let thr = s.p(1);
        let max = s.p(2);
        let listen = s.p(3) > 0.5;
        for b in self.hp.iter_mut().flatten() {
            b.set(self.sr, f, 0.707, 0.0);
        }
        let mut peak_gr = 0.0f32;
        for i in 0..l.len() {
            let bl = { let t = self.hp[0][0].tick(l[i]); self.hp[0][1].tick(t) };
            let br = if *stereo { { let t = self.hp[1][0].tick(r[i]); self.hp[1][1].tick(t) } } else { bl };
            let a = bl.abs().max(br.abs());
            let c = if a > self.env { self.att } else { self.rel };
            self.env = a + (self.env - a) * c;
            if self.count == 0 {
                let lvl = 20.0 * (self.env + 1e-9).log10();
                self.gr = ((lvl - thr) * 0.8).clamp(0.0, max);
                // O shelf começa um pouco abaixo da frequência: pega o "s" inteiro.
                let fc = f * 0.7;
                self.shelf[0].set(self.sr, fc, 0.707, -self.gr);
                self.shelf[1].set(self.sr, fc, 0.707, -self.gr);
            }
            self.count = (self.count + 1) % 16;
            peak_gr = peak_gr.max(self.gr);
            if listen {
                l[i] = bl;
                if *stereo {
                    r[i] = br;
                }
            } else {
                l[i] = self.shelf[0].tick(l[i]);
                if *stereo {
                    r[i] = self.shelf[1].tick(r[i]);
                }
            }
        }
        self.shared.meters[0].set(peak_gr);
    }
    fn reset(&mut self) {
        self.hp.iter_mut().flatten().chain(self.shelf.iter_mut()).for_each(|b| b.reset());
        self.env = 0.0;
        self.gr = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn snaps_to_the_scale() {
        // Dó maior: Dó# (61) desafinado vai para Dó ou Ré, nunca para Dó#.
        assert_eq!(snap_to_scale(61.2, 0, 1), 62.0);
        assert_eq!(snap_to_scale(60.9, 0, 1), 60.0);
        // Cromática: vai para a nota mais próxima.
        assert_eq!(snap_to_scale(61.4, 0, 0), 61.0);
        // Lá menor pentatônica (tom 9): Si (71) não existe → Lá (69) ou Dó (72).
        assert_eq!(snap_to_scale(71.6, 9, 4), 72.0);
    }

    /// Mede a frequência de um trecho por cruzamentos de zero (sinal senoidal).
    fn measure_hz(x: &[f32], sr: f32) -> f32 {
        let mut crossings = Vec::new();
        for i in 1..x.len() {
            if x[i - 1] < 0.0 && x[i] >= 0.0 {
                crossings.push(i as f32 - x[i] / (x[i] - x[i - 1]));
            }
        }
        let n = crossings.len() - 1;
        sr * n as f32 / (crossings[n] - crossings[0])
    }

    #[test]
    fn autotune_pulls_an_out_of_tune_note_to_pitch() {
        let sr = 48000.0;
        // Lá 440 Hz cantado 40 cents abaixo.
        let f = 440.0 * 2f32.powf(-0.40 / 12.0);
        let shared = Arc::new(SlotShared::new(AUTOTUNE, &[0.0, 0.0, 10.0, 100.0, 100.0], false));
        let mut at = AutoTune::new(sr, shared);
        let mut x: Vec<f32> = (0..sr as usize).map(|i| 0.3 * (2.0 * PI * f * i as f32 / sr).sin()).collect();
        let mut r = vec![0.0; 128];
        for c in x.chunks_mut(128) {
            let mut st = false;
            at.process(c, &mut r[..c.len()], &mut st);
        }
        let hz = measure_hz(&x[24000..], sr);
        let cents = 1200.0 * (hz / 440.0).log2();
        assert!(cents.abs() < 6.0, "saiu {hz:.2} Hz ({cents:+.1} cents)");
    }

    /// Cantando em Lá maior, meio desafinado: o tom é achado e o Dó# baixo vai
    /// para Dó#, não para o Dó que está quase tão perto.
    #[test]
    fn tom_automatico_aprende_cantando() {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(AUTOTUNE, &[0.0, 0.0, 10.0, 100.0, 100.0, 1.0], false));
        let mut at = AutoTune::new(sr, shared.clone());
        let keys: &'static KeyShared = Box::leak(Box::new(KeyShared::new()));
        at.keys = keys;
        let mut est = crate::keyfind::Listener::new(keys);
        let mut sing = |midi: f32, secs: f32| {
            let f = 440.0 * 2f32.powf((midi - 69.0) / 12.0);
            let mut x: Vec<f32> = (0..(sr * secs) as usize).map(|i| 0.3 * (2.0 * PI * f * i as f32 / sr).sin()).collect();
            let mut r = vec![0.0; 128];
            for c in x.chunks_mut(128) {
                let mut st = false;
                at.process(c, &mut r[..c.len()], &mut st);
            }
            est.tick(0.2);
        };
        for n in [57, 59, 61, 62, 64, 66, 68, 69, 64, 61, 62, 59, 57, 57] {
            sing(n as f32 + 0.1, 0.6);
        }
        sing(60.45, 0.4);
        assert_eq!(keys.key().map(|k| (k.tonic, k.minor)), Some((9, false)));
        assert_eq!(shared.meters[1].get(), 61.0);
    }

    #[test]
    fn deesser_cuts_only_the_sibilance() {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(DEESSER, &[6000.0, -40.0, 18.0, 0.0], false));
        let mut d = DeEsser::new(sr, shared);
        let mut x: Vec<f32> = (0..24000).map(|i| {
            let t = i as f32 / sr;
            0.3 * (2.0 * PI * 200.0 * t).sin() + 0.3 * (2.0 * PI * 8000.0 * t).sin()
        }).collect();
        let mut r = vec![0.0; 128];
        for c in x.chunks_mut(128) {
            let mut st = false;
            d.process(c, &mut r[..c.len()], &mut st);
        }
        let e = |f: f32| {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, &v) in x[12000..].iter().enumerate() {
                let a = 2.0 * PI * f * i as f32 / sr;
                re += v * a.cos();
                im += v * a.sin();
            }
            (re * re + im * im).sqrt() / 12000.0
        };
        assert!(e(200.0) > 0.13, "voz caiu: {}", e(200.0));
        assert!(e(8000.0) < 0.06, "chiado ficou: {}", e(8000.0));
    }
}
