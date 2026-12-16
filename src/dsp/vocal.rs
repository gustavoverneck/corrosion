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

// ---------------------------------------------------------------- Harmonia no tom

pub const KEYS: &[&str] = &["Dó", "Dó# / Réb", "Ré", "Mib", "Mi", "Fá", "Fá# / Solb", "Sol", "Láb", "Lá", "Sib", "Si"];
pub const SCALES: &[&str] = &["Maior", "Menor"];
pub const KEY_READS: &[&str] = &["Som real (Dó)", "Sax em Sib", "Sax em Mib"];
const KEY_READ_SEMIS: [i32; 3] = [0, 2, 9];
pub const DIATONIC: &[&str] =
    &["Desligada", "Oitava abaixo", "6ª abaixo", "5ª abaixo", "4ª abaixo", "3ª abaixo", "3ª acima", "4ª acima", "5ª acima", "6ª acima", "Oitava acima"];
const DIATONIC_STEPS: [i32; 11] = [0, -7, -5, -4, -3, -2, 2, 3, 4, 5, 7];
const MAJOR: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
const MINOR: [i32; 7] = [0, 2, 3, 5, 7, 8, 10];

pub const SMART_HARMONY: &[ParamDef] = &[
    ParamDef::choice("Tom", KEYS, 0),
    ParamDef::choice("Escala", SCALES, 0),
    ParamDef::choice("Voz 1", DIATONIC, 6),
    ParamDef::choice("Voz 2", DIATONIC, 0),
    ParamDef::lin("Nível das vozes", 0.0, 100.0, 60.0, "%"),
    ParamDef::lin("Abertura", 0.0, 100.0, 60.0, "%"),
    ParamDef::choice("Tom escrito para", KEY_READS, 0),
];

/// Quantos semitons somar à nota `note` (MIDI) para cair `steps` graus acima
/// (ou abaixo) dentro da escala de `key` (0 = Dó). Notas fora da escala usam o
/// grau logo abaixo e mantêm o mesmo deslocamento cromático (harmonia paralela).
pub fn diatonic_shift(note: i32, key: i32, minor: bool, steps: i32) -> i32 {
    let scale = if minor { &MINOR } else { &MAJOR };
    let rel = (note - key).rem_euclid(12);
    let base = note - rel;
    let deg = scale.iter().rposition(|&iv| iv <= rel).unwrap_or(0) as i32;
    let chroma = rel - scale[deg as usize];
    let t = deg + steps;
    let target = base + t.div_euclid(7) * 12 + scale[t.rem_euclid(7) as usize] + chroma;
    target - note
}

/// Tom escrito → tom real: sax em Si♭ soa um tom abaixo do escrito, em Mi♭ uma 6ª maior abaixo.
pub fn concert_key(written: i32, read: usize) -> i32 {
    (written - KEY_READ_SEMIS[read.min(KEY_READ_SEMIS.len() - 1)]).rem_euclid(12)
}

const ANA_WINDOW: usize = 1024; // amostras já decimadas (~24 kHz)
const ANA_HOP_SECONDS: f32 = 0.0107;

/// Harmonia que segue o tom: detecta a nota tocada (YIN, como o afinador) e
/// escolhe o intervalo pela escala, como os pedais de harmonia vocal.
pub struct SmartHarmony {
    shared: Arc<SlotShared>,
    sr: f32,
    voices: [(PitchShift, Arc<SlotShared>); 2],
    buf: [Vec<f32>; 2],
    scratch: Vec<f32>,
    level: [f32; 2],
    decim: usize,
    ring: Vec<f32>,
    ring_pos: usize,
    hop: usize,
    since: usize,
    work: Vec<f32>,
    diff: Vec<f32>,
    note: Option<i32>,
    cand: i32,
    cand_count: u32,
}

impl SmartHarmony {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let voice = || {
            let inner = Arc::new(SlotShared::new(BuiltinKind::Pitch.defs(), &[0.0, 0.0, 100.0, 1.0], false));
            (PitchShift::new(sr, inner.clone()), inner)
        };
        let decim = ((sr / 24000.0).round() as usize).max(1);
        let sr_d = sr / decim as f32;
        Self {
            shared,
            sr,
            voices: [voice(), voice()],
            buf: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            scratch: vec![0.0; MAX_BLOCK],
            level: [0.0; 2],
            decim,
            ring: vec![0.0; ANA_WINDOW * decim],
            ring_pos: 0,
            hop: (ANA_HOP_SECONDS * sr) as usize,
            since: 0,
            work: vec![0.0; ANA_WINDOW],
            diff: Vec::with_capacity((sr_d / 50.0) as usize + 2),
            note: None,
            cand: -1,
            cand_count: 0,
        }
    }

    /// Detecta a nota atual a partir das últimas amostras (sem alocar).
    fn analyze(&mut self) {
        let n = self.ring.len();
        let mut energy = 0.0f32;
        for i in 0..ANA_WINDOW {
            let mut acc = 0.0;
            for k in 0..self.decim {
                acc += self.ring[(self.ring_pos + i * self.decim + k) % n];
            }
            let v = acc / self.decim as f32;
            self.work[i] = v;
            energy += v * v;
        }
        if (energy / ANA_WINDOW as f32).sqrt() < 0.004 {
            return; // silêncio: mantém a última nota
        }
        let sr_d = self.sr / self.decim as f32;
        let Some(hz) = crate::tuner::yin_range(&self.work, sr_d, &mut self.diff, 50.0, 1600.0) else { return };
        let midi = (69.0 + 12.0 * (hz / 440.0).log2()).round() as i32;
        if midi == self.cand {
            self.cand_count += 1;
        } else {
            self.cand = midi;
            self.cand_count = 1;
        }
        // Só troca de nota depois de duas leituras iguais (evita "piscar" no ataque).
        if self.note.is_none() || self.cand_count >= 2 {
            self.note = Some(self.cand);
        }
    }
}

impl Processor for SmartHarmony {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let n = l.len().min(MAX_BLOCK);
        let was_stereo = *stereo;
        let s = &self.shared;
        let key = concert_key(s.p(0).round() as i32, s.p(6).round() as usize);
        let minor = s.p(1).round() as usize == 1;
        let mix = s.p(4) * 0.01;
        let width = s.p(5) * 0.01;
        let (near, far) = (0.5 + 0.5 * width, 0.5 - 0.5 * width);

        // Análise da nota tocada, a cada ~10 ms.
        let rn = self.ring.len();
        for i in 0..n {
            let x = if was_stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
            self.ring[self.ring_pos] = x;
            self.ring_pos = (self.ring_pos + 1) % rn;
            self.since += 1;
            if self.since >= self.hop {
                self.since = 0;
                self.analyze();
            }
        }

        let mut active = [false; 2];
        for v in 0..2 {
            let idx = (self.shared.p(2 + v).round() as usize).min(DIATONIC.len() - 1);
            let shift = match (idx, self.note) {
                (0, _) | (_, None) => 0,
                (_, Some(note)) => diatonic_shift(note, key, minor, DIATONIC_STEPS[idx]),
            };
            let (shifter, inner) = &mut self.voices[v];
            inner.params[0].set(shift as f32);
            for i in 0..n {
                self.buf[v][i] = if was_stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
            }
            let mut st = false;
            shifter.process(&mut self.buf[v][..n], &mut self.scratch[..n], &mut st);
            active[v] = idx != 0 && self.note.is_some();
        }
        for i in 0..n {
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
        self.note = None;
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
    fn diatonic_thirds_follow_the_key() {
        // Dó maior, 3ª acima: Dó→Mi (+4), Ré→Fá (+3), Mi→Sol (+3), Fá→Lá (+4), Sol→Si (+4), Lá→Dó (+3), Si→Ré (+3)
        let c4 = 60;
        let got: Vec<i32> = [0, 2, 4, 5, 7, 9, 11].iter().map(|&d| diatonic_shift(c4 + d, 0, false, 2)).collect();
        assert_eq!(got, vec![4, 3, 3, 4, 4, 3, 3]);
        // 3ª abaixo em Dó maior: Mi→Dó (−4), Ré→Si (−3)
        assert_eq!(diatonic_shift(64, 0, false, -2), -4);
        assert_eq!(diatonic_shift(62, 0, false, -2), -3);
        // Oitava é sempre 12
        assert_eq!(diatonic_shift(67, 7, false, 7), 12);
        // Lá menor, 3ª acima: Lá→Dó (+3), Dó→Mi (+4), Mi→Sol (+3)
        assert_eq!(diatonic_shift(57, 9, true, 2), 3);
        assert_eq!(diatonic_shift(60, 9, true, 2), 4);
        assert_eq!(diatonic_shift(64, 9, true, 2), 3);
        // Nota fora da escala (Fá♯ em Dó maior) segue paralela à de baixo (Fá→Lá = +4)
        assert_eq!(diatonic_shift(66, 0, false, 2), 4);
        // Em Si♭ maior: Ré→Fá (+3), Mi♭→Sol (+4)
        assert_eq!(diatonic_shift(62, 10, false, 2), 3);
        assert_eq!(diatonic_shift(63, 10, false, 2), 4);
    }

    #[test]
    fn smart_harmony_picks_the_right_third_for_each_note() {
        let sr = 48000.0;
        // Dó maior, voz 1 = 3ª acima, centralizada
        for &(note_hz, want_hz) in &[(329.63f32, 392.0f32), (349.23, 440.0), (261.63, 329.63)] {
            let shared = Arc::new(SlotShared::new(SMART_HARMONY, &[0.0, 0.0, 6.0, 0.0, 100.0, 0.0, 0.0], false));
            let mut h = SmartHarmony::new(sr, shared);
            let n = 48000;
            let mut l: Vec<f32> = (0..n).map(|i| 0.3 * (2.0 * PI * note_hz * i as f32 / sr).sin()).collect();
            let mut r = vec![0.0; n];
            for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
                let mut st = false;
                h.process(cl, cr, &mut st);
            }
            let tail = &l[24000..];
            let want = tone_energy(tail, want_hz, sr);
            // A 3ª "errada" (maior em vez de menor ou vice-versa) não pode aparecer.
            let wrong_hz = if (want_hz / note_hz - 2f32.powf(4.0 / 12.0)).abs() < 0.01 {
                note_hz * 2f32.powf(3.0 / 12.0)
            } else {
                note_hz * 2f32.powf(4.0 / 12.0)
            };
            let wrong = tone_energy(tail, wrong_hz, sr);
            assert!(want > 0.05, "{note_hz} Hz: harmonia {want_hz} Hz ausente ({want})");
            assert!(wrong < want * 0.15, "{note_hz} Hz: 3ª errada presente ({wrong} vs {want})");
        }
    }

    #[test]
    fn harmony_switches_quickly_after_a_note_change() {
        // Mi4 → Fá4 em Dó maior: mede em quantos ms a 3ª passa de Sol para Lá.
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(SMART_HARMONY, &[0.0, 0.0, 6.0, 0.0, 100.0, 0.0, 0.0], false));
        let mut h = SmartHarmony::new(sr, shared);
        let half = 24000usize;
        let mut phase = 0.0f32;
        let mut l: Vec<f32> = (0..2 * half)
            .map(|i| {
                let f = if i < half { 329.63 } else { 349.23 };
                phase += 2.0 * PI * f / sr;
                0.3 * phase.sin()
            })
            .collect();
        let mut r = vec![0.0; 2 * half];
        for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            let mut st = false;
            h.process(cl, cr, &mut st);
        }
        // Janela deslizante de 10 ms: primeiro instante em que Lá supera Sol.
        let win = 480;
        let mut switch_ms = f32::MAX;
        let mut t = half;
        while t + win < l.len() {
            let seg = &l[t..t + win];
            if tone_energy(seg, 440.0, sr) > tone_energy(seg, 392.0, sr) {
                switch_ms = (t - half) as f32 / 48.0;
                break;
            }
            t += 48;
        }
        eprintln!("troca da harmonia: {switch_ms:.1} ms após a mudança de nota");
        assert!(switch_ms < 60.0, "harmonia demorou {switch_ms:.1} ms para acompanhar");
    }

    #[test]
    fn written_key_converts_to_concert_key() {
        assert_eq!(concert_key(9, 2), 0, "sax alto (Mi♭): Lá maior escrito = Dó maior real");
        assert_eq!(concert_key(2, 1), 0, "sax tenor (Si♭): Ré maior escrito = Dó maior real");
        assert_eq!(concert_key(7, 0), 7, "som real: não muda");
        assert_eq!(concert_key(0, 1), 10, "Dó escrito no tenor = Si♭ real");
    }

    #[test]
    fn harmony_follows_a_melody_and_the_written_key() {
        // Sax alto, tom escrito Lá maior (= Dó maior real). Melodia real: Mi4 e depois Fá4.
        // 3ª acima esperada: Sol4 sobre o Mi e Lá4 sobre o Fá.
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(SMART_HARMONY, &[9.0, 0.0, 6.0, 0.0, 100.0, 0.0, 2.0], false));
        let mut h = SmartHarmony::new(sr, shared);
        let half = 24000;
        let mut phase = 0.0f32;
        let mut l: Vec<f32> = (0..2 * half)
            .map(|i| {
                let f = if i < half { 329.63 } else { 349.23 };
                phase += 2.0 * PI * f / sr;
                0.3 * phase.sin()
            })
            .collect();
        let mut r = vec![0.0; 2 * half];
        for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            let mut st = false;
            h.process(cl, cr, &mut st);
        }
        let first = &l[12000..half];
        let second = &l[half + 4800..]; // 100 ms depois da troca de nota
        assert!(tone_energy(first, 392.0, sr) > 0.05, "Sol sobre o Mi");
        assert!(tone_energy(second, 440.0, sr) > 0.05, "Lá sobre o Fá");
        assert!(tone_energy(second, 392.0, sr) < 0.02, "a harmonia anterior (Sol) deveria ter sumido");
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
