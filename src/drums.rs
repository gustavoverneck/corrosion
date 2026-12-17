//! Bateria: kits gravados (amostras reais) e um kit eletrônico sintetizado.
//!
//! - Acústica, Vassourinha e Vintage tocam amostras dos kits Unruly Drums e
//!   Gogodze Phu Vol II, da Karoryfer Samples (licença CC0). Cada instrumento
//!   tem 3 intensidades e até 2 repetições, misturando microfone próximo e
//!   overheads. A intensidade da grade escolhe a camada; as repetições se
//!   alternam e cada golpe varia levemente de volume, como um baterista real.
//! - Eletrônica segue as receitas clássicas das baterias eletrônicas dos anos
//!   80: bumbo de seno com queda de afinação e cauda longa, caixa com dois tons
//!   e ruído, chimbal e pratos com seis osciladores quadrados "metálicos",
//!   palmas em rajadas.
//! - Palmas (em todos os kits) e o clique do metrônomo são sintetizados.

use crate::drums_data::FILES;
use std::f32::consts::PI;
use std::io::Cursor;
use std::sync::OnceLock;

pub const KITS: [&str; 4] = ["Acústica", "Eletrônica", "Vintage", "Vassourinha"];
const ELECTRONIC: usize = 1;

pub const KICK: usize = 0;
pub const SNARE: usize = 1;
pub const RIM: usize = 2;
pub const CLAP: usize = 3;
pub const HAT_C: usize = 4;
pub const HAT_O: usize = 5;
pub const RIDE: usize = 6;
pub const CRASH: usize = 7;
pub const TOM_H: usize = 8;
pub const TOM_L: usize = 9;
pub const CLICK_HI: usize = 10;
pub const CLICK_LO: usize = 11;
const NUM_DRUMS: usize = 10;

/// Posição no estéreo (−1 esquerda, +1 direita), vista da plateia.
const PAN: [f32; NUM_DRUMS] = [0.0, 0.05, 0.05, 0.1, -0.35, -0.35, 0.4, -0.25, -0.2, 0.3];
const SAMPLE_RATE: f64 = 44100.0;

// ------------------------------------------------------------------ amostras

/// Amostras decodificadas: kit → instrumento → camada → repetições.
type Bank = Vec<Vec<Vec<Vec<&'static [f32]>>>>;

fn bank() -> &'static Bank {
    static BANK: OnceLock<Bank> = OnceLock::new();
    BANK.get_or_init(|| {
        let mut b: Bank = vec![vec![vec![Vec::new(); 3]; NUM_DRUMS]; KITS.len()];
        for f in FILES {
            let mut rd = match claxon::FlacReader::new(Cursor::new(f.data)) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let bits = rd.streaminfo().bits_per_sample;
            let scale = 1.0 / (1i64 << (bits - 1)) as f32;
            let data: Vec<f32> = rd.samples().filter_map(|s| s.ok()).map(|s| s as f32 * scale).collect();
            // Fica na memória durante todo o programa (decodificado uma vez só).
            let leaked: &'static [f32] = Box::leak(data.into_boxed_slice());
            b[f.kit as usize][f.inst as usize][f.layer as usize].push(leaked);
        }
        b
    })
}

/// Decodifica os kits antes de tocar (chamar fora da thread de áudio).
pub fn preload() {
    let _ = bank();
}

#[derive(Clone, Copy)]
struct SampleVoice {
    active: bool,
    inst: usize,
    data: &'static [f32],
    pos: f64,
    gain: f32,
    fade: f32,
    fading: bool,
    pan_l: f32,
    pan_r: f32,
    age: u32,
    /// Avanço por amostra de saída (taxa do arquivo / taxa da placa × afinação).
    step: f64,
    /// Peça do kit que tocou esta voz (para abafar); 255 = nenhuma.
    piece: u8,
    /// A partir de quantas amostras começa a sumir (chimbal meio aberto).
    stop_at: u32,
}

impl Default for SampleVoice {
    fn default() -> Self {
        Self { active: false, inst: 0, data: &[], pos: 0.0, gain: 0.0, fade: 1.0, fading: false, pan_l: 1.0, pan_r: 1.0, age: 0, step: 1.0, piece: NO_PIECE, stop_at: u32::MAX }
    }
}

const NO_PIECE: u8 = 255;

/// Ajustes de um golpe tocado pelo kit configurável (MIDI).
#[derive(Clone, Copy, Debug)]
pub struct Tweak {
    /// Afinação como razão de velocidade (1.0 = original).
    pub rate: f32,
    pub gain: f32,
    /// −1 esquerda … +1 direita.
    pub pan: f32,
    pub piece: u8,
    /// Começa a sumir depois deste tempo (segundos), se houver.
    pub cut_after: Option<f32>,
}

// ------------------------------------------------------------------ síntese

/// Filtro de estado variável (topologia "TPT"): estável em qualquer frequência.
#[derive(Clone, Copy, Default)]
struct Svf {
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn new(sr: f32, hz: f32, q: f32) -> Self {
        let g = (PI * hz.min(sr * 0.45) / sr).tan();
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        Self { a1, a2: g * a1, a3: g * g * a1, k, ic1: 0.0, ic2: 0.0 }
    }
    /// Devolve (passa-baixas, passa-banda, passa-altas).
    #[inline]
    fn tick(&mut self, x: f32) -> (f32, f32, f32) {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, x - self.k * v1 - v2)
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Source {
    #[default]
    White,
    /// Seis ondas quadradas em frequências inarmônicas: o "metal" das baterias eletrônicas.
    Metal,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Out {
    #[default]
    Low,
    Band,
    High,
}

#[derive(Clone, Copy, Default)]
struct SynthVoice {
    active: bool,
    inst: usize,
    t: u32,
    // dois osciladores senoidais amortecidos (corpo do tambor)
    ph1: f32,
    f1: f32,
    f1_end: f32,
    f1_coef: f32,
    a1: f32,
    c1: f32,
    ph2: f32,
    f2: f32,
    a2: f32,
    c2: f32,
    // ruído ou metal, filtrado
    src: Source,
    mph: [f32; 6],
    na: f32,
    nc: f32,
    nstart: f32,
    svf: Svf,
    out: Out,
    // palmas: rajadas antes da cauda
    bursts: u8,
    sat: f32,
    /// Nível de saída, para equilibrar o kit com os gravados.
    gain: f32,
    pan_l: f32,
    pan_r: f32,
    seed: u32,
    /// Afinação (multiplica as frequências).
    rate: f32,
    piece: u8,
}

const METAL_HZ: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

pub struct DrumMachine {
    sr: f32,
    synth: [SynthVoice; 24],
    samples: [SampleVoice; 32],
    rr: [usize; NUM_DRUMS],
    seed: u32,
}

impl DrumMachine {
    pub fn new(sr: f32) -> Self {
        preload();
        Self { sr, synth: [SynthVoice::default(); 24], samples: [SampleVoice::default(); 32], rr: [0; NUM_DRUMS], seed: 0x2545_f491 }
    }

    fn rand(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as f32 / u32::MAX as f32
    }

    fn coef(&self, ms: f32) -> f32 {
        (-1.0 / (ms.max(0.1) * 0.001 * self.sr)).exp()
    }

    /// Toca um instrumento com intensidade `vel` (0..1) no kit `kit`.
    pub fn trigger(&mut self, inst: usize, vel: f32, kit: usize) {
        if vel <= 0.0 {
            return;
        }
        if inst == HAT_C {
            // O chimbal fechado abafa o aberto, como no instrumento de verdade.
            for v in self.samples.iter_mut().filter(|v| v.active && v.inst == HAT_O) {
                v.fading = true;
            }
            for v in self.synth.iter_mut().filter(|v| v.active && v.inst == HAT_O) {
                v.na *= 0.05;
            }
        }
        let kit = kit.min(KITS.len() - 1);
        if kit != ELECTRONIC && inst < NUM_DRUMS && inst != CLAP {
            if self.trigger_sample(inst, vel, kit).is_some() {
                return;
            }
        }
        self.trigger_synth(inst, vel);
    }

    fn trigger_sample(&mut self, inst: usize, vel: f32, kit: usize) -> Option<usize> {
        let layers = &bank()[kit][inst];
        // Fantasma → camada fraca, normal → média, acento → forte.
        let mut layer = if vel < 0.5 { 0 } else if vel < 0.85 { 1 } else { 2 };
        while layer > 0 && layers[layer].is_empty() {
            layer -= 1;
        }
        let reps = &layers[layer];
        if reps.is_empty() {
            return None;
        }
        self.rr[inst] = (self.rr[inst] + 1) % reps.len();
        let data = reps[self.rr[inst]];
        // ±1 dB por golpe: tira o "som de máquina" das repetições.
        let human = 10f32.powf((self.rand() * 2.0 - 1.0) * 0.05);
        let p = PAN[inst];
        let v = SampleVoice {
            active: true,
            inst,
            data,
            pos: 0.0,
            gain: human,
            fade: 1.0,
            fading: false,
            pan_l: (1.0 - p).min(1.0),
            pan_r: (1.0 + p).min(1.0),
            age: 0,
            step: SAMPLE_RATE / self.sr as f64,
            piece: NO_PIECE,
            stop_at: u32::MAX,
        };
        let slot = self.free_sample_slot();
        self.samples[slot] = v;
        Some(slot)
    }

    fn free_sample_slot(&self) -> usize {
        match self.samples.iter().position(|x| !x.active) {
            Some(i) => i,
            None => self.samples.iter().enumerate().max_by_key(|(_, x)| x.age).map(|(i, _)| i).unwrap_or(0),
        }
    }

    /// Golpe do kit configurável: um instrumento de qualquer kit, com afinação,
    /// volume e pan próprios. A força (`vel`, 0..1) escolhe a camada e o volume.
    pub fn trigger_with(&mut self, inst: usize, vel: f32, kit: usize, t: Tweak) {
        if vel <= 0.0 || inst >= NUM_DRUMS {
            return;
        }
        let kit = kit.min(KITS.len() - 1);
        if kit != ELECTRONIC && inst != CLAP {
            if let Some(i) = self.trigger_sample(inst, vel, kit) {
                let sr = self.sr;
                Self::apply_tweak(&mut self.samples[i], sr, SAMPLE_RATE, vel, t);
                return;
            }
        }
        if let Some(i) = self.trigger_synth_rate(inst, vel, t.rate) {
            let v = &mut self.synth[i];
            v.gain *= t.gain;
            v.piece = t.piece;
            let p = t.pan.clamp(-1.0, 1.0);
            v.pan_l = (1.0 - p).min(1.0);
            v.pan_r = (1.0 + p).min(1.0);
        }
    }

    /// Golpe com uma amostra do usuário (mono, a `src_sr` Hz).
    pub fn trigger_data(&mut self, data: &'static [f32], src_sr: f32, vel: f32, t: Tweak) {
        if vel <= 0.0 || data.len() < 2 {
            return;
        }
        let slot = self.free_sample_slot();
        let mut v = SampleVoice { active: true, inst: NUM_DRUMS, data, gain: 1.0, ..Default::default() };
        Self::apply_tweak(&mut v, self.sr, src_sr as f64, vel, t);
        self.samples[slot] = v;
    }

    fn apply_tweak(v: &mut SampleVoice, sr: f32, src_sr: f64, vel: f32, t: Tweak) {
        // Dentro da mesma camada, a força ainda muda o volume (dinâmica contínua).
        v.gain *= t.gain * (0.25 + 0.75 * vel.clamp(0.0, 1.0));
        v.step = src_sr / sr as f64 * t.rate.max(0.05) as f64;
        let p = t.pan.clamp(-1.0, 1.0);
        v.pan_l = (1.0 - p).min(1.0);
        v.pan_r = (1.0 + p).min(1.0);
        v.piece = t.piece;
        v.stop_at = t.cut_after.map(|s| (s * sr) as u32).unwrap_or(u32::MAX);
    }

    /// Abafa tudo o que a peça `piece` está tocando (chimbal fechando, prato segurado).
    pub fn choke(&mut self, piece: u8) {
        for v in self.samples.iter_mut().filter(|v| v.active && v.piece == piece) {
            v.fading = true;
        }
        for v in self.synth.iter_mut().filter(|v| v.active && v.piece == piece) {
            v.a1 *= 0.05;
            v.a2 *= 0.05;
            v.na *= 0.05;
            v.bursts = 0;
        }
    }

    fn trigger_synth(&mut self, inst: usize, vel: f32) {
        self.trigger_synth_rate(inst, vel, 1.0);
    }

    fn trigger_synth_rate(&mut self, inst: usize, vel: f32, rate: f32) -> Option<usize> {
        let sr = self.sr;
        let r = self.rand();
        let mut v = SynthVoice { active: true, inst, seed: (r * u32::MAX as f32) as u32 | 1, f1_coef: 1.0, sat: 0.0, rate, piece: NO_PIECE, ..Default::default() };
        let c = |ms| self.coef(ms);
        match inst {
            KICK => {
                // Seno grave com queda rápida de afinação e cauda longa ("boom").
                v.f1 = 150.0;
                v.f1_end = 50.0;
                v.f1_coef = c(22.0);
                v.a1 = vel;
                v.c1 = c(520.0);
                v.na = 0.25 * vel;
                v.nc = c(1.5);
                v.svf = Svf::new(sr, 3000.0 * rate, 0.7);
                v.sat = 1.6;
            }
            SNARE => {
                v.f1 = 238.0;
                v.f1_end = 228.0;
                v.f1_coef = c(30.0);
                v.a1 = 0.55 * vel;
                v.c1 = c(90.0);
                v.f2 = 476.0;
                v.a2 = 0.3 * vel;
                v.c2 = c(50.0);
                v.na = 0.85 * vel;
                v.nc = c(170.0);
                v.svf = Svf::new(sr, 1800.0 * rate, 0.7);
                v.out = Out::High;
            }
            RIM => {
                v.f1 = 1667.0;
                v.f1_end = 1667.0;
                v.a1 = 0.6 * vel;
                v.c1 = c(9.0);
                v.f2 = 455.0;
                v.a2 = 0.4 * vel;
                v.c2 = c(14.0);
            }
            CLAP => {
                v.na = 0.9 * vel;
                v.nstart = v.na;
                v.nc = c(7.0);
                v.bursts = 3;
                v.svf = Svf::new(sr, 1100.0 * rate, 1.6);
                v.out = Out::Band;
            }
            HAT_C | HAT_O => {
                v.src = Source::Metal;
                v.na = 0.55 * vel;
                v.nc = c(if inst == HAT_C { 55.0 } else { 380.0 });
                v.svf = Svf::new(sr, 9500.0 * rate, 1.2);
                v.out = Out::Band;
            }
            RIDE => {
                v.src = Source::Metal;
                v.na = 0.32 * vel;
                v.nc = c(1100.0);
                v.svf = Svf::new(sr, 6500.0 * rate, 0.9);
                v.out = Out::Band;
                v.f1 = 3150.0;
                v.f1_end = 3150.0;
                v.a1 = 0.08 * vel;
                v.c1 = c(500.0);
            }
            CRASH => {
                v.src = Source::Metal;
                v.na = 0.5 * vel;
                v.nc = c(1500.0);
                v.svf = Svf::new(sr, 5000.0 * rate, 0.5);
                v.out = Out::High;
            }
            TOM_H | TOM_L => {
                let (f, fe, d) = if inst == TOM_H { (210.0, 165.0, 300.0) } else { (120.0, 92.0, 420.0) };
                v.f1 = f;
                v.f1_end = fe;
                v.f1_coef = c(60.0);
                v.a1 = 0.85 * vel;
                v.c1 = c(d);
                v.na = 0.1 * vel;
                v.nc = c(8.0);
                v.svf = Svf::new(sr, 5000.0 * rate, 0.7);
            }
            CLICK_HI | CLICK_LO => {
                v.f1 = if inst == CLICK_HI { 1600.0 } else { 1100.0 };
                v.f1_end = v.f1;
                v.a1 = if inst == CLICK_HI { 0.8 } else { 0.55 } * vel;
                v.c1 = c(18.0);
            }
            _ => return None,
        }
        v.f1 *= rate;
        v.f1_end *= rate;
        v.f2 *= rate;
        v.nstart = v.na;
        v.gain = match inst {
            KICK => 0.2,
            TOM_H | TOM_L => 0.28,
            SNARE => 0.63,
            CLAP => 1.6,
            HAT_C => 5.0,
            HAT_O | RIDE => 1.8,
            CRASH => 4.0,
            _ => 1.0,
        };
        let p = if inst < NUM_DRUMS { PAN[inst] } else { 0.0 };
        v.pan_l = (1.0 - p).min(1.0);
        v.pan_r = (1.0 + p).min(1.0);
        let slot = match self.synth.iter().position(|x| !x.active) {
            Some(i) => i,
            None => self.synth.iter().enumerate().max_by_key(|(_, x)| x.t).map(|(i, _)| i).unwrap_or(0),
        };
        self.synth[slot] = v;
        Some(slot)
    }

    /// Mistura um quadro: bateria com ganho `drum_g`, cliques com `click_g`.
    #[inline]
    pub fn tick(&mut self, drum_g: f32, click_g: f32) -> (f32, f32) {
        let (mut l, mut r) = (0.0f32, 0.0f32);
        let fade_step = 1.0 / (0.015 * self.sr);
        for v in self.samples.iter_mut().filter(|v| v.active) {
            let i = v.pos as usize;
            if i + 1 >= v.data.len() || v.fade <= 0.0 {
                v.active = false;
                continue;
            }
            let frac = (v.pos - i as f64) as f32;
            let s = v.data[i] + (v.data[i + 1] - v.data[i]) * frac;
            let g = v.gain * v.fade * drum_g;
            l += s * g * v.pan_l;
            r += s * g * v.pan_r;
            v.pos += v.step;
            v.age += 1;
            if v.age >= v.stop_at {
                v.fading = true;
            }
            if v.fading {
                v.fade -= fade_step;
            }
        }
        let sr = self.sr;
        for v in self.synth.iter_mut().filter(|v| v.active) {
            let mut s = 0.0;
            if v.a1 > 1e-4 {
                s += (2.0 * PI * v.ph1).sin() * v.a1;
                v.ph1 = (v.ph1 + v.f1 / sr).fract();
                v.f1 = v.f1_end + (v.f1 - v.f1_end) * v.f1_coef;
                v.a1 *= v.c1;
            }
            if v.a2 > 1e-4 {
                s += (2.0 * PI * v.ph2).sin() * v.a2;
                v.ph2 = (v.ph2 + v.f2 / sr).fract();
                v.a2 *= v.c2;
            }
            if v.na > 1e-4 {
                let x = match v.src {
                    Source::White => {
                        v.seed ^= v.seed << 13;
                        v.seed ^= v.seed >> 17;
                        v.seed ^= v.seed << 5;
                        (v.seed as f32 / u32::MAX as f32) * 2.0 - 1.0
                    }
                    Source::Metal => {
                        let mut m = 0.0;
                        for (k, ph) in v.mph.iter_mut().enumerate() {
                            *ph = (*ph + METAL_HZ[k] * v.rate / sr).fract();
                            m += if *ph < 0.5 { 1.0 } else { -1.0 };
                        }
                        m / 6.0
                    }
                };
                let (lp, bp, hp) = v.svf.tick(x);
                let y = match v.out {
                    Out::Low => lp,
                    Out::Band => bp,
                    Out::High => hp,
                };
                s += y * v.na;
                v.na *= v.nc;
                // Palmas: cada rajada reacende o ruído; a última vira uma cauda longa.
                if v.bursts > 0 && v.t > 0 && v.t % (0.009 * sr) as u32 == 0 {
                    v.bursts -= 1;
                    v.na = v.nstart;
                    if v.bursts == 0 {
                        v.nc = (-1.0 / (0.17 * sr)).exp();
                        v.na = v.nstart * 0.7;
                    }
                }
            }
            if v.sat > 0.0 {
                s = (s * v.sat).tanh() / v.sat.tanh();
            }
            let g = v.gain * if v.inst >= CLICK_HI { click_g } else { drum_g };
            l += s * g * v.pan_l;
            r += s * g * v.pan_r;
            v.t += 1;
            if v.a1 <= 1e-4 && v.a2 <= 1e-4 && v.na <= 1e-4 && v.bursts == 0 {
                v.active = false;
            }
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sampled_kit_has_all_drums_except_clap() {
        let b = bank();
        for (k, name) in KITS.iter().enumerate() {
            if k == ELECTRONIC {
                continue;
            }
            for inst in 0..NUM_DRUMS {
                if inst == CLAP {
                    continue;
                }
                let layers = b[k][inst].iter().filter(|l| !l.is_empty()).count();
                assert_eq!(layers, 3, "{name}: instrumento {inst} com {layers} camadas");
            }
        }
    }

    #[test]
    fn velocity_picks_louder_layers() {
        // Acento precisa soar mais forte que nota fantasma, em todos os kits gravados.
        for kit in [0usize, 2, 3] {
            for inst in [KICK, SNARE, HAT_C] {
                let mut peak = [0.0f32; 2];
                for (n, vel) in [0.38f32, 1.0].iter().enumerate() {
                    let mut d = DrumMachine::new(48000.0);
                    d.trigger(inst, *vel, kit);
                    for _ in 0..4800 {
                        let (l, r) = d.tick(1.0, 1.0);
                        peak[n] = peak[n].max(l.abs()).max(r.abs());
                    }
                }
                assert!(peak[1] > peak[0] * 1.3, "kit {kit} inst {inst}: fantasma {:.3} vs acento {:.3}", peak[0], peak[1]);
            }
        }
    }

    #[test]
    fn kits_sound_different_from_each_other() {
        // Compara o "espectro" curto do bumbo e da caixa entre os kits.
        fn render(kit: usize, inst: usize) -> Vec<f32> {
            let mut d = DrumMachine::new(48000.0);
            d.trigger(inst, 0.72, kit);
            (0..9600).map(|_| d.tick(1.0, 1.0).0).collect()
        }
        fn bands(x: &[f32]) -> Vec<f32> {
            // energia em 8 faixas, normalizada
            let edges = [40.0, 100.0, 200.0, 400.0, 800.0, 1600.0, 3200.0, 6400.0, 12800.0];
            let mut e = vec![0.0f32; 8];
            for b in 0..8 {
                for f in (edges[b] as usize..edges[b + 1] as usize).step_by(20) {
                    let (mut re, mut im) = (0.0f32, 0.0f32);
                    for (i, &v) in x.iter().enumerate().step_by(2) {
                        let a = 2.0 * PI * f as f32 * i as f32 / 48000.0;
                        re += v * a.cos();
                        im += v * a.sin();
                    }
                    e[b] += re * re + im * im;
                }
            }
            let t: f32 = e.iter().sum::<f32>().max(1e-12);
            e.iter().map(|v| v / t).collect()
        }
        for inst in [KICK, SNARE] {
            let profiles: Vec<Vec<f32>> = (0..KITS.len()).map(|k| bands(&render(k, inst))).collect();
            for a in 0..KITS.len() {
                for b in (a + 1)..KITS.len() {
                    let dist: f32 = profiles[a].iter().zip(&profiles[b]).map(|(x, y)| (x - y).abs()).sum();
                    assert!(dist > 0.15, "{} e {} soam parecidos demais (inst {inst}, distância {dist:.3})", KITS[a], KITS[b]);
                }
            }
        }
    }
}

#[cfg(test)]
mod levels {
    use super::*;
    #[test]
    #[ignore]
    fn print_levels() {
        let t = std::time::Instant::now();
        preload();
        println!("decodificação: {:?}", t.elapsed());
        for k in 0..KITS.len() {
            let mut line = format!("{:12}", KITS[k]);
            for inst in 0..NUM_DRUMS {
                let mut d = DrumMachine::new(48000.0);
                d.trigger(inst, 0.72, k);
                let x: Vec<f32> = (0..12000).map(|_| { let (l, r) = d.tick(1.0, 1.0); 0.5 * (l + r) }).collect();
                let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
                let pk = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                line += &format!(" {inst}:{:5.1}/{:4.2}", 20.0 * rms.log10(), pk);
            }
            println!("{line}");
        }
    }
}
