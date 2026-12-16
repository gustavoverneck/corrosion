//! Efeitos pensados para instrumentos captados por microfone (sax, voz),
//! no espírito dos processadores vocais de pedal: pré de microfone, dobrador,
//! harmonia e distorções de caráter (rádio, telefone, megafone, lo-fi).

use super::biquad::{Biquad, FilterType};
use super::effects::{BuiltinKind, DelayLine};
use super::pitch::PitchShift;
use super::{Processor, Smoothed};
use crate::engine::MAX_BLOCK;
use crate::params::{db_to_gain, ParamDef, SlotShared};
use std::f32::consts::PI;
use std::sync::Arc;

// ---------------------------------------------------------------- Pré de microfone

pub const MICPRE: &[ParamDef] = &[
    ParamDef::log("Corte de graves", 40.0, 400.0, 110.0, "Hz"),
    ParamDef::lin("Corpo", -12.0, 12.0, -2.0, "dB"),
    ParamDef::lin("Presença", -12.0, 12.0, 3.0, "dB"),
    ParamDef::lin("Ganho", -12.0, 24.0, 0.0, "dB"),
];

/// Limpa o som do microfone: corte de graves (12 dB/oitava, tira ronco e
/// barulho de chaves), corpo (região de 250 Hz) e presença (brilho de 4,5 kHz).
pub struct MicPre {
    shared: Arc<SlotShared>,
    sr: f32,
    f: [[Biquad; 3]; 2],
    g: [Smoothed; 2],
}

impl MicPre {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let bank = || [Biquad::new(FilterType::HighPass), Biquad::new(FilterType::Peak), Biquad::new(FilterType::HighShelf)];
        Self { shared, sr, f: [bank(), bank()], g: [Smoothed::new(1.0); 2] }
    }
}

impl Processor for MicPre {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let s = &self.shared;
        let (cut, body, pres, gain) = (s.p(0), s.p(1), s.p(2), db_to_gain(s.p(3)));
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let b = &mut self.f[c];
            b[0].set(self.sr, cut, 0.707, 0.0);
            b[1].set(self.sr, 250.0, 0.9, body);
            b[2].set(self.sr, 4500.0, 0.707, pres);
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            for x in buf.iter_mut() {
                let v = b[0].tick(*x);
                let v = b[1].tick(v);
                *x = b[2].tick(v);
            }
            self.g[c].apply(buf, gain);
        }
    }
    fn reset(&mut self) {
        self.f.iter_mut().flatten().for_each(|b| b.reset());
    }
}

// ---------------------------------------------------------------- Dobrador

pub const DOUBLER: &[ParamDef] = &[
    ParamDef::lin("Mix", 0.0, 100.0, 45.0, "%"),
    ParamDef::lin("Abertura", 0.0, 100.0, 80.0, "%"),
    ParamDef::lin("Tempo", 8.0, 40.0, 18.0, "ms"),
    ParamDef::lin("Desafinação", 0.0, 100.0, 35.0, "%"),
];

/// Duas cópias com atraso curto e afinação oscilando devagar, uma de cada lado:
/// soa como dois instrumentos tocando a mesma linha.
pub struct Doubler {
    shared: Arc<SlotShared>,
    sr: f32,
    line: DelayLine,
    ph: [f32; 2],
}

impl Doubler {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self { shared, sr, line: DelayLine::new((sr * 0.08) as usize), ph: [0.0, 0.37] }
    }
}

impl Processor for Doubler {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let was_stereo = *stereo;
        let mix = self.shared.p(0) * 0.01;
        let width = self.shared.p(1) * 0.01;
        let base = self.shared.p(2) * 0.001 * self.sr;
        let depth = self.shared.p(3) * 0.01 * 0.0012 * self.sr;
        let rates = [0.23 / self.sr, 0.31 / self.sr];
        let (near, far) = (0.5 + 0.5 * width, 0.5 - 0.5 * width);
        let dry_g = 1.0 - 0.3 * mix;
        for i in 0..l.len() {
            let x = if was_stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
            self.line.write(x);
            let mut v = [0.0f32; 2];
            for k in 0..2 {
                self.ph[k] += rates[k];
                if self.ph[k] >= 1.0 {
                    self.ph[k] -= 1.0;
                }
                let d = base * if k == 0 { 0.8 } else { 1.25 } + depth * (1.0 + (2.0 * PI * self.ph[k]).sin());
                v[k] = self.line.read(d);
            }
            let (dl, dr) = if was_stereo { (l[i], r[i]) } else { (x, x) };
            l[i] = dl * dry_g + mix * (v[0] * near + v[1] * far);
            r[i] = dr * dry_g + mix * (v[1] * near + v[0] * far);
        }
        *stereo = true;
    }
    fn reset(&mut self) {
        self.line.clear();
    }
}

// ---------------------------------------------------------------- Harmonia

pub const INTERVALS: &[&str] = &[
    "Desligada",
    "Oitava abaixo",
    "5ª abaixo",
    "4ª abaixo",
    "3ª maior abaixo",
    "3ª menor abaixo",
    "3ª menor acima",
    "3ª maior acima",
    "4ª acima",
    "5ª acima",
    "6ª maior acima",
    "Oitava acima",
];
const INTERVAL_SEMIS: [f32; 12] = [0.0, -12.0, -7.0, -5.0, -4.0, -3.0, 3.0, 4.0, 5.0, 7.0, 9.0, 12.0];

pub const HARMONY: &[ParamDef] = &[
    ParamDef::choice("Voz 1", INTERVALS, 7),
    ParamDef::choice("Voz 2", INTERVALS, 0),
    ParamDef::lin("Nível das vozes", 0.0, 100.0, 60.0, "%"),
    ParamDef::lin("Abertura", 0.0, 100.0, 60.0, "%"),
];

/// Até duas vozes extras em intervalos fixos, uma de cada lado do estéreo.
/// Usa o pitch shifter (ótimo para instrumentos que tocam uma nota por vez).
pub struct Harmony {
    shared: Arc<SlotShared>,
    voices: [(PitchShift, Arc<SlotShared>); 2],
    buf: [Vec<f32>; 2],
    scratch: Vec<f32>,
    level: [f32; 2],
}

impl Harmony {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let voice = || {
            let inner = Arc::new(SlotShared::new(BuiltinKind::Pitch.defs(), &[0.0, 0.0, 100.0, 1.0], false));
            (PitchShift::new(sr, inner.clone()), inner)
        };
        Self { shared, voices: [voice(), voice()], buf: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]], scratch: vec![0.0; MAX_BLOCK], level: [0.0; 2] }
    }
}

impl Processor for Harmony {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let n = l.len().min(MAX_BLOCK);
        let was_stereo = *stereo;
        let mix = self.shared.p(2) * 0.01;
        let width = self.shared.p(3) * 0.01;
        let (near, far) = (0.5 + 0.5 * width, 0.5 - 0.5 * width);
        let mut active = [false; 2];
        for v in 0..2 {
            let idx = (self.shared.p(v).round() as usize).min(INTERVALS.len() - 1);
            let (shift, inner) = &mut self.voices[v];
            inner.params[0].set(INTERVAL_SEMIS[idx]);
            for i in 0..n {
                self.buf[v][i] = if was_stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
            }
            // Mesmo desligada a voz recebe o sinal: o histórico fica pronto
            // para quando for ligada (o shifter só guarda, sem processar).
            let mut st = false;
            shift.process(&mut self.buf[v][..n], &mut self.scratch[..n], &mut st);
            active[v] = idx != 0;
        }
        for i in 0..n {
            // Volume de cada voz em rampa: ligar/desligar sem estalo.
            for v in 0..2 {
                let t = if active[v] { mix } else { 0.0 };
                self.level[v] += (t - self.level[v]) * 0.002;
            }
            let h1 = self.buf[0][i] * self.level[0];
            let h2 = self.buf[1][i] * self.level[1];
            let (dl, dr) = if was_stereo { (l[i], r[i]) } else { (l[i], l[i]) };
            l[i] = dl + h1 * near + h2 * far;
            r[i] = dr + h2 * near + h1 * far;
        }
        *stereo = true;
    }
    fn reset(&mut self) {
        for (s, _) in self.voices.iter_mut() {
            s.reset();
        }
    }
}

// ---------------------------------------------------------------- Rádio / Lo-fi

pub const RADIO_MODES: &[&str] = &["Rádio", "Telefone", "Megafone", "Lo-fi"];

pub const RADIO: &[ParamDef] = &[
    ParamDef::choice("Modo", RADIO_MODES, 0),
    ParamDef::lin("Intensidade", 0.0, 100.0, 50.0, "%"),
    ParamDef::lin("Nível", -24.0, 12.0, 0.0, "dB"),
];

/// Distorções de caráter: banda estreita + saturação (rádio, telefone,
/// megafone) ou redução de bits e de taxa (lo-fi).
pub struct Radio {
    shared: Arc<SlotShared>,
    sr: f32,
    f: [[Biquad; 5]; 2],
    hold: [f32; 2],
    count: [u32; 2],
    g: [Smoothed; 2],
}

impl Radio {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let bank = || {
            [
                Biquad::new(FilterType::HighPass),
                Biquad::new(FilterType::HighPass),
                Biquad::new(FilterType::LowPass),
                Biquad::new(FilterType::LowPass),
                Biquad::new(FilterType::Peak),
            ]
        };
        Self { shared, sr, f: [bank(), bank()], hold: [0.0; 2], count: [0; 2], g: [Smoothed::new(1.0); 2] }
    }
}

impl Processor for Radio {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let mode = (self.shared.p(0).round() as usize).min(RADIO_MODES.len() - 1);
        let amt = self.shared.p(1) * 0.01;
        let level = db_to_gain(self.shared.p(2));
        // (corte grave, corte agudo, pico em 1,5 kHz, ganho de saturação)
        let (hp, lp, peak, drive) = match mode {
            0 => (450.0, 3800.0, 3.0, 1.0 + amt * 8.0),
            1 => (320.0, 3300.0, 5.0, 1.0 + amt * 18.0),
            2 => (650.0, 4200.0, 9.0, 3.0 + amt * 30.0),
            _ => (40.0, 7000.0, 0.0, 1.0),
        };
        let norm = 1.0 / drive.tanh();
        let bits = 16.0 - amt * 12.0;
        let q = 2f32.powf(bits - 1.0);
        let hold_len = 1 + (amt * 11.0) as u32;
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let b = &mut self.f[c];
            b[0].set(self.sr, hp, 0.707, 0.0);
            b[1].set(self.sr, hp, 0.707, 0.0);
            b[2].set(self.sr, lp, 0.707, 0.0);
            b[3].set(self.sr, lp, 0.707, 0.0);
            b[4].set(self.sr, 1500.0, 1.0, peak);
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            for x in buf.iter_mut() {
                let v0 = b[0].tick(*x);
                let mut v = b[1].tick(v0);
                if mode == 3 {
                    // Lo-fi: segura amostras (menos taxa) e arredonda (menos bits).
                    if self.count[c] == 0 {
                        self.hold[c] = (v * q).round() / q;
                    }
                    self.count[c] = (self.count[c] + 1) % hold_len;
                    v = self.hold[c];
                } else {
                    v = b[4].tick(v);
                    v = (v * drive).tanh() * norm * 0.7;
                }
                let v2 = b[2].tick(v);
                *x = b[3].tick(v2);
            }
            self.g[c].apply(buf, level);
        }
    }
    fn reset(&mut self) {
        self.f.iter_mut().flatten().for_each(|b| b.reset());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Energia de uma frequência (DFT de um ponto).
    fn tone_energy(x: &[f32], f: f32, sr: f32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, &v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * f as f64 * i as f64 / sr as f64;
            re += v as f64 * a.cos();
            im += v as f64 * a.sin();
        }
        ((re * re + im * im).sqrt() / x.len() as f64) as f32
    }

    #[test]
    fn harmony_adds_a_fifth_above() {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(HARMONY, &[9.0, 0.0, 100.0, 0.0], false)); // 5ª acima, centro
        let mut h = Harmony::new(sr, shared);
        let n = 48000;
        let mut l: Vec<f32> = (0..n).map(|i| 0.3 * (2.0 * PI * 220.0 * i as f32 / sr).sin()).collect();
        let mut r = vec![0.0; n];
        for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            let mut st = false;
            h.process(cl, cr, &mut st);
        }
        let tail = &l[24000..];
        let f0 = tone_energy(tail, 220.0, sr);
        let fifth = tone_energy(tail, 220.0 * 2f32.powf(7.0 / 12.0), sr);
        let off = tone_energy(tail, 300.0, sr);
        assert!(f0 > 0.1, "nota original sumiu: {f0}");
        assert!(fifth > 0.05, "5ª ausente: {fifth}");
        assert!(off < fifth * 0.2, "ruído fora das notas: {off} vs {fifth}");
    }

    #[test]
    fn every_reverb_type_and_radio_mode_stays_bounded() {
        let sr = 48000.0;
        let mut cases: Vec<(BuiltinKind, Vec<f32>)> = Vec::new();
        for t in 0..3 {
            cases.push((BuiltinKind::Reverb, vec![100.0, 0.0, 100.0, 100.0, t as f32, 100.0]));
        }
        for m in 0..4 {
            cases.push((BuiltinKind::Radio, vec![m as f32, 100.0, 12.0]));
        }
        cases.push((BuiltinKind::Harmony, vec![1.0, 11.0, 100.0, 100.0]));
        cases.push((BuiltinKind::Doubler, vec![100.0, 100.0, 40.0, 100.0]));
        for (kind, vals) in cases {
            let shared = Arc::new(SlotShared::new(kind.defs(), &vals, false));
            let mut p = kind.build(sr, shared);
            let mut peak = 0.0f32;
            let mut t = 0usize;
            for _ in 0..(48000 * 4 / 128) {
                let mut l: Vec<f32> = (0..128).map(|i| 0.5 * (2.0 * PI * 233.0 * (t + i) as f32 / sr).sin()).collect();
                t += 128;
                let mut r = vec![0.0; 128];
                let mut st = false;
                p.process(&mut l, &mut r, &mut st);
                for v in l.iter().chain(r.iter()) {
                    assert!(v.is_finite(), "{kind:?} {vals:?}: NaN");
                    peak = peak.max(v.abs());
                }
            }
            assert!(peak < 8.0, "{kind:?} {vals:?}: pico {peak}");
        }
    }

    #[test]
    fn micpre_cuts_low_rumble() {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(MICPRE, &[150.0, 0.0, 0.0, 0.0], false));
        let mut m = MicPre::new(sr, shared);
        let n = 48000;
        let mut l: Vec<f32> = (0..n).map(|i| 0.3 * (2.0 * PI * 40.0 * i as f32 / sr).sin() + 0.3 * (2.0 * PI * 1000.0 * i as f32 / sr).sin()).collect();
        let mut r = vec![0.0; n];
        let mut st = false;
        for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            m.process(cl, cr, &mut st);
        }
        let tail = &l[24000..];
        let low = tone_energy(tail, 40.0, sr);
        let mid = tone_energy(tail, 1000.0, sr);
        assert!(low < mid * 0.1, "graves não foram cortados: {low} vs {mid}");
    }
}
