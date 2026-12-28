//! Efeitos nativos. Cada um lê os parâmetros (atômicos) uma vez por bloco.

use super::biquad::{Biquad, FilterType, OnePoleHp, OnePoleLp};
use super::{ensure_stereo, time_coef, Processor, Smoothed, DENORMAL};
use crate::params::{db_to_gain, ParamDef, SlotShared};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuiltinKind {
    Gate,
    Compressor,
    Drive,
    Eq,
    CabSim,
    Chorus,
    Delay,
    Reverb,
    Gain,
    Pitch,
    MicPre,
    Doubler,
    Harmony,
    Radio,
    SmartHarmony,
    BassAmp,
    Octaver,
    EnvFilter,
    AutoTune,
    DeEsser,
    Saturation,
    Space,
}

impl BuiltinKind {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [BuiltinKind; 22] = [
        BuiltinKind::Saturation,
        BuiltinKind::Space,
        BuiltinKind::AutoTune,
        BuiltinKind::DeEsser,
        BuiltinKind::BassAmp,
        BuiltinKind::Octaver,
        BuiltinKind::EnvFilter,
        BuiltinKind::MicPre,
        BuiltinKind::SmartHarmony,
        BuiltinKind::Harmony,
        BuiltinKind::Doubler,
        BuiltinKind::Radio,
        BuiltinKind::Pitch,
        BuiltinKind::Gate,
        BuiltinKind::Compressor,
        BuiltinKind::Drive,
        BuiltinKind::Eq,
        BuiltinKind::CabSim,
        BuiltinKind::Chorus,
        BuiltinKind::Delay,
        BuiltinKind::Reverb,
        BuiltinKind::Gain,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BuiltinKind::Gate => "Noise Gate",
            BuiltinKind::Compressor => "Compressor",
            BuiltinKind::Drive => "Drive (pedal)",
            BuiltinKind::Eq => "Equalizador",
            BuiltinKind::CabSim => "Caixa simples",
            BuiltinKind::Chorus => "Chorus",
            BuiltinKind::Delay => "Delay",
            BuiltinKind::Reverb => "Reverb",
            BuiltinKind::Gain => "Volume",
            BuiltinKind::Pitch => "Afinação (pitch)",
            BuiltinKind::MicPre => "Pré de microfone",
            BuiltinKind::Doubler => "Dobrador",
            BuiltinKind::Harmony => "Harmonia (intervalo fixo)",
            BuiltinKind::SmartHarmony => "Harmonia no tom",
            BuiltinKind::Radio => "Rádio / Lo-fi",
            BuiltinKind::BassAmp => "Amp de baixo",
            BuiltinKind::Octaver => "Octaver",
            BuiltinKind::EnvFilter => "Envelope filter",
            BuiltinKind::AutoTune => "Afinação automática",
            BuiltinKind::DeEsser => "De-esser",
            BuiltinKind::Saturation => "Saturação",
            BuiltinKind::Space => "Ambiência de estúdio",
        }
    }

    pub fn defs(self) -> &'static [ParamDef] {
        match self {
            BuiltinKind::Gate => GATE,
            BuiltinKind::Compressor => COMP,
            BuiltinKind::Drive => DRIVE,
            BuiltinKind::Eq => EQ,
            BuiltinKind::CabSim => CAB,
            BuiltinKind::Chorus => CHORUS,
            BuiltinKind::Delay => DELAY,
            BuiltinKind::Reverb => REVERB,
            BuiltinKind::Gain => GAIN,
            BuiltinKind::Pitch => PITCH,
            BuiltinKind::MicPre => super::vocal::MICPRE,
            BuiltinKind::Doubler => super::vocal::DOUBLER,
            BuiltinKind::Harmony => super::vocal::HARMONY,
            BuiltinKind::SmartHarmony => super::vocal::SMART_HARMONY,
            BuiltinKind::Radio => super::vocal::RADIO,
            BuiltinKind::BassAmp => super::bass::BASS_AMP,
            BuiltinKind::Octaver => super::bass::OCTAVER,
            BuiltinKind::EnvFilter => super::bass::ENV_FILTER,
            BuiltinKind::AutoTune => super::voice::AUTOTUNE,
            BuiltinKind::DeEsser => super::voice::DEESSER,
            BuiltinKind::Saturation => super::studio::SATURATION,
            BuiltinKind::Space => super::studio::SPACE,
        }
    }

    pub fn build(self, sr: f32, shared: Arc<SlotShared>) -> Box<dyn Processor> {
        match self {
            BuiltinKind::Gate => Box::new(Gate::new(sr, shared)),
            BuiltinKind::Compressor => Box::new(Compressor::new(sr, shared)),
            BuiltinKind::Drive => Box::new(Drive::new(sr, shared)),
            BuiltinKind::Eq => Box::new(Eq::new(sr, shared)),
            BuiltinKind::CabSim => Box::new(CabSim::new(sr, shared)),
            BuiltinKind::Chorus => Box::new(Chorus::new(sr, shared)),
            BuiltinKind::Delay => Box::new(Delay::new(sr, shared)),
            BuiltinKind::Reverb => Box::new(Reverb::new(sr, shared)),
            BuiltinKind::Pitch => Box::new(super::pitch::PitchShift::new(sr, shared)),
            BuiltinKind::MicPre => Box::new(super::vocal::MicPre::new(sr, shared)),
            BuiltinKind::Doubler => Box::new(super::vocal::Doubler::new(sr, shared)),
            BuiltinKind::Harmony => Box::new(super::vocal::Harmony::new(sr, shared)),
            BuiltinKind::SmartHarmony => Box::new(super::vocal::SmartHarmony::new(sr, shared)),
            BuiltinKind::Radio => Box::new(super::vocal::Radio::new(sr, shared)),
            BuiltinKind::BassAmp => Box::new(super::bass::BassAmp::new(sr, shared)),
            BuiltinKind::Octaver => Box::new(super::bass::Octaver::new(sr, shared)),
            BuiltinKind::EnvFilter => Box::new(super::bass::EnvFilter::new(sr, shared)),
            BuiltinKind::AutoTune => Box::new(super::voice::AutoTune::new(sr, shared)),
            BuiltinKind::DeEsser => Box::new(super::voice::DeEsser::new(sr, shared)),
            BuiltinKind::Saturation => Box::new(super::studio::Saturation::new(sr, shared)),
            BuiltinKind::Space => Box::new(super::studio::Space::new(sr, shared)),
            BuiltinKind::Gain => Box::new(Gain { shared, g: Smoothed::new(1.0), g2: Smoothed::new(1.0) }),
        }
    }
}

const GATE: &[ParamDef] = &[
    ParamDef::lin("Limiar", -96.0, 0.0, -60.0, "dB"),
    ParamDef::log("Release", 5.0, 1000.0, 80.0, "ms"),
];
const COMP: &[ParamDef] = &[
    ParamDef::lin("Limiar", -60.0, 0.0, -24.0, "dB"),
    ParamDef::log("Razão", 1.0, 20.0, 4.0, ":1"),
    ParamDef::log("Ataque", 0.1, 100.0, 5.0, "ms"),
    ParamDef::log("Release", 10.0, 1000.0, 120.0, "ms"),
    ParamDef::lin("Ganho", 0.0, 24.0, 6.0, "dB"),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
];
const DRIVE: &[ParamDef] = &[
    ParamDef::lin("Drive", 0.0, 10.0, 5.0, ""),
    ParamDef::lin("Tone", 0.0, 10.0, 5.0, ""),
    ParamDef::lin("Nível", -24.0, 12.0, -6.0, "dB"),
    ParamDef::choice("Modo", &["Overdrive", "Distorção", "Fuzz", "Amp"], 0),
    ParamDef::log("Corte de graves", 20.0, 800.0, 120.0, "Hz"),
    ParamDef::lin("Dinâmica", 0.0, 100.0, 55.0, "%"),
];
const EQ: &[ParamDef] = &[
    ParamDef::lin("Graves", -15.0, 15.0, 0.0, "dB"),
    ParamDef::lin("Médios", -15.0, 15.0, 0.0, "dB"),
    ParamDef::log("Freq. médios", 150.0, 5000.0, 800.0, "Hz"),
    ParamDef::log("Q médios", 0.3, 4.0, 0.8, ""),
    ParamDef::lin("Agudos", -15.0, 15.0, 0.0, "dB"),
    ParamDef::log("Passa-altas", 20.0, 500.0, 20.0, "Hz"),
    ParamDef::log("Passa-baixas", 2000.0, 20000.0, 20000.0, "Hz"),
];
const CAB: &[ParamDef] = &[
    ParamDef::lin("Ressonância", 0.0, 9.0, 4.0, "dB"),
    ParamDef::log("Brilho", 2000.0, 10000.0, 5000.0, "Hz"),
    ParamDef::lin("Presença", -6.0, 6.0, 2.0, "dB"),
    ParamDef::choice("Caixa", &["4x12 Moderno", "4x12 Vintage", "2x12 Aberto", "1x12 Combo"], 0),
];
const CHORUS: &[ParamDef] = &[
    ParamDef::log("Velocidade", 0.05, 5.0, 0.8, "Hz"),
    ParamDef::lin("Profundidade", 0.0, 10.0, 3.0, "ms"),
    ParamDef::lin("Mix", 0.0, 100.0, 50.0, "%"),
];
const DELAY: &[ParamDef] = &[
    ParamDef::log("Tempo", 20.0, 2000.0, 380.0, "ms"),
    ParamDef::lin("Repetições", 0.0, 95.0, 35.0, "%"),
    ParamDef::lin("Nível do eco", 0.0, 100.0, 30.0, "%"),
    ParamDef::log("Timbre", 500.0, 12000.0, 4000.0, "Hz"),
    ParamDef::toggle("Ping-pong", false),
];
const REVERB: &[ParamDef] = &[
    ParamDef::lin("Tamanho", 0.0, 100.0, 60.0, "%"),
    ParamDef::lin("Amortecimento", 0.0, 100.0, 50.0, "%"),
    ParamDef::lin("Mix", 0.0, 100.0, 20.0, "%"),
    ParamDef::lin("Largura", 0.0, 100.0, 100.0, "%"),
    // Novos no fim: presets antigos continuam com os mesmos valores.
    ParamDef::choice("Tipo", &["Sala", "Hall", "Plate"], 0),
    ParamDef::lin("Pré-delay", 0.0, 100.0, 0.0, "ms"),
];
const PITCH: &[ParamDef] = &[
    ParamDef::steps("Semitons", -12.0, 12.0, -1.0, "st"),
    ParamDef::lin("Ajuste fino", -50.0, 50.0, 0.0, "cents"),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
    ParamDef::choice("Resposta", &["Rápida", "Equilibrada", "Suave"], 1),
];
const GAIN: &[ParamDef] = &[ParamDef::lin("Ganho", -36.0, 24.0, 0.0, "dB")];

// ---------------------------------------------------------------- Volume

struct Gain {
    shared: Arc<SlotShared>,
    g: Smoothed,
    g2: Smoothed,
}

impl Processor for Gain {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let t = db_to_gain(self.shared.p(0));
        self.g.apply(l, t);
        if *stereo {
            self.g2.apply(r, t);
        }
    }
}

// ---------------------------------------------------------------- Gate

struct Gate {
    shared: Arc<SlotShared>,
    sr: f32,
    env: f32,
    gain: f32,
    open: bool,
    hold: u32,
    det_rel: f32,
    att: f32,
}

impl Gate {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self { shared, sr, env: 0.0, gain: 0.0, open: false, hold: 0, det_rel: time_coef(15.0, sr), att: time_coef(0.5, sr) }
    }
}

impl Processor for Gate {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let open_thr = db_to_gain(self.shared.p(0));
        let close_thr = open_thr * 0.5; // histerese de 6 dB
        let rel = time_coef(self.shared.p(1), self.sr);
        let hold_len = (0.03 * self.sr) as u32;
        for i in 0..l.len() {
            let a = if *stereo { l[i].abs().max(r[i].abs()) } else { l[i].abs() };
            self.env = if a > self.env { a } else { self.env * self.det_rel };
            if self.env > open_thr {
                self.open = true;
                self.hold = hold_len;
            } else if self.env < close_thr {
                if self.hold > 0 {
                    self.hold -= 1;
                } else {
                    self.open = false;
                }
            }
            let target = if self.open { 1.0 } else { 0.0 };
            let c = if target > self.gain { self.att } else { rel };
            self.gain = target + (self.gain - target) * c;
            l[i] *= self.gain;
            if *stereo {
                r[i] *= self.gain;
            }
        }
    }
    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 0.0;
    }
}

// ---------------------------------------------------------------- Compressor

struct Compressor {
    shared: Arc<SlotShared>,
    sr: f32,
    gr_db: f32,
}

impl Compressor {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self { shared, sr, gr_db: 0.0 }
    }
}

impl Processor for Compressor {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let thr = self.shared.p(0);
        let slope = 1.0 - 1.0 / self.shared.p(1);
        let att = time_coef(self.shared.p(2), self.sr);
        let rel = time_coef(self.shared.p(3), self.sr);
        let makeup = self.shared.p(4);
        let mix = self.shared.p(5) * 0.01;
        let mut peak_gr = 0.0f32;
        for i in 0..l.len() {
            let a = if *stereo { l[i].abs().max(r[i].abs()) } else { l[i].abs() };
            let lvl = 20.0 * (a + 1e-9).log10();
            // Joelho suave de 6 dB: transição orgânica em vez de degrau duro no limiar.
            let over = lvl - thr;
            let target = if over <= -3.0 {
                0.0
            } else if over >= 3.0 {
                -over * slope
            } else {
                let x = over + 3.0;
                -slope * (x * x) / 12.0
            };
            let c = if target < self.gr_db { att } else { rel };
            self.gr_db = target + (self.gr_db - target) * c;
            peak_gr = peak_gr.max(-self.gr_db);
            let g = db_to_gain(self.gr_db + makeup);
            let w = mix * g + (1.0 - mix);
            l[i] *= w;
            if *stereo {
                r[i] *= w;
            }
        }
        // Redução de ganho, para o medidor da interface.
        self.shared.meters[0].set(peak_gr);
    }
    fn reset(&mut self) {
        self.gr_db = 0.0;
    }
}

// ---------------------------------------------------------------- Drive

/// Função de saturação com antiderivada, para antialiasing de 1ª ordem (ADAA):
/// y = (F(x) - F(x₁)) / (x - x₁). Reduz muito o "chiado digital" do clipping
/// sem precisar de oversampling.
#[inline]
fn ln_cosh(x: f32) -> f32 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f32::consts::LN_2
}

const ASYM_BIAS: f32 = 0.35;

#[inline]
fn shaper(mode: u8, x: f32) -> f32 {
    match mode {
        0 => x.tanh(),
        1 => (x + ASYM_BIAS).tanh() - ASYM_BIAS.tanh(),
        _ => x.clamp(-1.0, 1.0),
    }
}

#[inline]
fn shaper_ad(mode: u8, x: f32) -> f32 {
    match mode {
        0 => ln_cosh(x),
        1 => ln_cosh(x + ASYM_BIAS) - x * ASYM_BIAS.tanh(),
        _ => {
            if x.abs() <= 1.0 {
                0.5 * x * x
            } else {
                x.abs() - 0.5
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Adaa {
    x1: f32,
    f1: f32,
}

impl Adaa {
    #[inline]
    pub(crate) fn tick(&mut self, mode: u8, x: f32) -> f32 {
        let fx = shaper_ad(mode, x);
        let d = x - self.x1;
        let y = if d.abs() > 1e-4 { (fx - self.f1) / d } else { shaper(mode, 0.5 * (x + self.x1)) };
        self.x1 = x;
        self.f1 = fx;
        y
    }
}

/// Filtro passa-tudo de 1ª ordem para oversampling polifásico 2x (half-band IIR).
#[derive(Clone, Copy, Default)]
struct Ap1 {
    x1: f32,
    y1: f32,
}

impl Ap1 {
    #[inline(always)]
    fn tick(&mut self, x: f32, a: f32) -> f32 {
        let y = a * (x - self.y1) + self.x1 + DENORMAL;
        self.x1 = x;
        self.y1 = y;
        y
    }
    fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }
}

/// Oversampler 2x half-band IIR (4 multiplicações por amostra, >60 dB de rejeição).
#[derive(Clone, Copy, Default)]
struct Os2x {
    up_a: [Ap1; 2],
    up_b: [Ap1; 2],
    dn_a: [Ap1; 2],
    dn_b: [Ap1; 2],
}

impl Os2x {
    const A0: f32 = 0.079866426;
    const A1: f32 = 0.54535365;
    const B0: f32 = 0.28382934;
    const B1: f32 = 0.8344119;

    #[inline(always)]
    fn upsample(&mut self, x: f32) -> [f32; 2] {
        let t0 = self.up_a[0].tick(x, Self::A0);
        let y0 = self.up_a[1].tick(t0, Self::A1);
        let t1 = self.up_b[0].tick(x, Self::B0);
        let y1 = self.up_b[1].tick(t1, Self::B1);
        [y0, y1]
    }

    #[inline(always)]
    fn downsample(&mut self, s: [f32; 2]) -> f32 {
        let t0 = self.dn_a[0].tick(s[0], Self::A0);
        let y0 = self.dn_a[1].tick(t0, Self::A1);
        let t1 = self.dn_b[0].tick(s[1], Self::B0);
        let y1 = self.dn_b[1].tick(t1, Self::B1);
        0.5 * (y0 + y1)
    }

    fn reset(&mut self) {
        for a in self.up_a.iter_mut().chain(self.up_b.iter_mut()).chain(self.dn_a.iter_mut()).chain(self.dn_b.iter_mut()) {
            a.reset();
        }
    }
}

/// Saturação de válvula/diodo com bias dinâmico e ADAA1 (y = (F(x) - F(x₁)) / (x - x₁)).
#[inline]
fn tube_f(x: f32) -> f32 {
    x.tanh()
}

#[inline]
fn tube_ad(x: f32) -> f32 {
    ln_cosh(x)
}

#[derive(Clone, Copy, Default)]
struct TubeAdaa {
    x1: f32,
    f1: f32,
}

impl TubeAdaa {
    #[inline(always)]
    fn tick(&mut self, x: f32) -> f32 {
        let fx = tube_ad(x);
        let d = x - self.x1;
        let y = if d.abs() > 1e-4 { (fx - self.f1) / d } else { tube_f(0.5 * (x + self.x1)) };
        self.x1 = x;
        self.f1 = fx;
        y
    }
    fn reset(&mut self) {
        self.x1 = 0.0;
        self.f1 = 0.0;
    }
}

struct DriveCh {
    hpf: Biquad,
    pre_eq: Biquad,
    pre_shelf: Biquad,
    os: Os2x,
    stage1: TubeAdaa,
    stage2: TubeAdaa,
    stage3: TubeAdaa,
    inter_hp: OnePoleHp,
    inter_lp: OnePoleLp,
    sag_env: f32,
    tone_shelf: Biquad,
    tone_lp: Biquad,
    post_dc: Biquad,
}

impl DriveCh {
    fn new() -> Self {
        Self {
            hpf: Biquad::new(FilterType::HighPass),
            pre_eq: Biquad::new(FilterType::Peak),
            pre_shelf: Biquad::new(FilterType::HighShelf),
            os: Os2x::default(),
            stage1: TubeAdaa::default(),
            stage2: TubeAdaa::default(),
            stage3: TubeAdaa::default(),
            inter_hp: OnePoleHp::default(),
            inter_lp: OnePoleLp::default(),
            sag_env: 0.0,
            tone_shelf: Biquad::new(FilterType::HighShelf),
            tone_lp: Biquad::new(FilterType::LowPass),
            post_dc: Biquad::new(FilterType::HighPass),
        }
    }
    fn reset(&mut self) {
        self.hpf.reset();
        self.pre_eq.reset();
        self.pre_shelf.reset();
        self.os.reset();
        self.stage1.reset();
        self.stage2.reset();
        self.stage3.reset();
        self.inter_hp.reset();
        self.inter_lp.reset();
        self.sag_env = 0.0;
        self.tone_shelf.reset();
        self.tone_lp.reset();
        self.post_dc.reset();
    }
}

/// Drive multi-estágio com oversampling 2x, ADAA, bias dinâmico de catodo e sag
/// de fonte. Reage à força da palhetada como um pré-amplificador/pedal analógico.
struct Drive {
    shared: Arc<SlotShared>,
    sr: f32,
    ch: [DriveCh; 2],
    level: [Smoothed; 2],
}

impl Drive {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self { shared, sr, ch: [DriveCh::new(), DriveCh::new()], level: [Smoothed::new(0.5); 2] }
    }
}

impl Processor for Drive {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let drive = self.shared.p(0).clamp(0.0, 10.0);
        let d_norm = drive * 0.1;
        let tone = self.shared.p(1).clamp(0.0, 10.0);
        let level = db_to_gain(self.shared.p(2));
        let mode = self.shared.p(3).round() as u8;
        let tight = self.shared.p(4);
        let dyn_amt = self.shared.p(5) * 0.01;

        let sr2 = self.sr * 2.0;
        let sag_att = time_coef(4.0, sr2);
        let sag_rel = time_coef(70.0, sr2);

        // Voicing por modo: pré-EQ, ganho em 2 estágios, acoplamento entre estágios,
        // bias dinâmico de catodo, sag de fonte e compensação de volume.
        let (pre_f, pre_q, pre_db, bright_db, g1, g2, inter_hp_hz, inter_lp_hz, base_bias, dyn_bias, sag_k, clean_mix, comp) = match mode {
            // 0: Overdrive (estilo TS / Klon / Bluesbreaker — cremoso, articulado, limpa no toque leve)
            0 => (
                720.0, 0.8, 3.2, 1.5 * (1.0 - d_norm),
                db_to_gain(3.0 + d_norm * 20.0),
                db_to_gain(2.0 + d_norm * 14.0),
                110.0, 6200.0,
                0.12, 0.35, 0.45,
                (1.0 - d_norm * 0.7) * 0.22,
                0.78 / (1.0 + d_norm * 0.35),
            ),
            // 1: Distorção (British high-gain em cascata — 2 triodos + presença)
            1 => (
                1150.0, 0.9, 2.5, 2.0 * (1.0 - d_norm * 0.5),
                db_to_gain(8.0 + d_norm * 24.0),
                db_to_gain(6.0 + d_norm * 18.0),
                180.0, 5600.0,
                0.22, 0.55, 0.65,
                0.0,
                0.68 / (1.0 + d_norm * 0.25),
            ),
            // 2: Fuzz (transistor saturado assimétrico com bias dinâmico e sustain cheio)
            2 => (
                320.0, 0.7, 3.0, -1.0,
                db_to_gain(14.0 + d_norm * 26.0),
                db_to_gain(8.0 + d_norm * 18.0),
                70.0, 4400.0,
                0.30, 0.85, 0.85,
                0.0,
                0.62 / (1.0 + d_norm * 0.2),
            ),
            // 3: Amp (valvulado dinâmico — bright cap + 2 triodos + estágio de potência)
            _ => (
                880.0, 0.7, 1.8, 4.5 * (1.0 - d_norm),
                db_to_gain(4.0 + d_norm * 22.0),
                db_to_gain(4.0 + d_norm * 17.0),
                140.0, 6800.0,
                0.18, 0.60, 0.75,
                0.0,
                0.72 / (1.0 + d_norm * 0.3),
            ),
        };

        // Tone stack musical: tilt suave + filtro de agudos sem matar o som.
        let t_norm = (tone - 5.0) * 0.2; // -1 .. +1
        let tone_shelf_db = t_norm * 5.0;
        let tone_lp_hz = 2200.0 * 4.5f32.powf(tone * 0.1); // 2.2 kHz .. 9.9 kHz

        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let st = &mut self.ch[c];
            st.hpf.set(self.sr, tight, 0.707, 0.0);
            st.pre_eq.set(self.sr, pre_f, pre_q, pre_db);
            st.pre_shelf.set(self.sr, 2600.0, 0.707, bright_db);
            st.inter_hp.set(sr2, inter_hp_hz);
            st.inter_lp.set(sr2, inter_lp_hz);
            st.tone_shelf.set(self.sr, 1200.0, 0.707, tone_shelf_db);
            st.tone_lp.set(self.sr, tone_lp_hz, 0.65, 0.0);
            st.post_dc.set(self.sr, 30.0, 0.707, 0.0);

            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            for s in buf.iter_mut() {
                let pre = st.pre_shelf.tick(st.pre_eq.tick(st.hpf.tick(*s)));
                let up = st.os.upsample(pre);
                let mut out2 = [0.0f32; 2];
                for k in 0..2 {
                    let x = up[k];
                    // Envelope de sag/bias (reage à força da palhetada).
                    let a = x.abs() * g1;
                    let coef = if a > st.sag_env { sag_att } else { sag_rel };
                    st.sag_env = a + (st.sag_env - a) * coef;
                    let env = st.sag_env.min(4.0) * 0.25; // 0..1

                    let supply = 1.0 / (1.0 + sag_k * dyn_amt * env);
                    let bias1 = (base_bias + dyn_bias * dyn_amt * env) * 0.6;
                    let bias2 = base_bias + dyn_bias * dyn_amt * env;

                    // Estágio 1: 1º triodo (saturação suave + acoplamento inter-estágio)
                    let s1 = st.stage1.tick(x * g1 * supply + bias1) - bias1.tanh();
                    let coupled = st.inter_lp.tick(st.inter_hp.tick(s1));

                    // Estágio 2: saturação principal
                    let s2 = st.stage2.tick(coupled * g2 * supply - bias2) + bias2.tanh();

                    // Modo Amp ganha 3º estágio suave (válvula de potência); Overdrive soma toque limpo.
                    let y = if mode == 3 {
                        st.stage3.tick(s2 * (1.25 + 0.5 * d_norm) * supply) * 0.9
                    } else if clean_mix > 0.0 {
                        s2 * (1.0 - clean_mix) + (x * 1.4).tanh() * clean_mix
                    } else {
                        s2
                    };
                    out2[k] = y;
                }
                let down = st.os.downsample(out2);
                *s = st.tone_lp.tick(st.tone_shelf.tick(st.post_dc.tick(down))) * comp;
            }
            self.level[c].apply(buf, level);
        }
    }
    fn reset(&mut self) {
        for c in &mut self.ch {
            c.reset();
        }
    }
}

// ---------------------------------------------------------------- EQ

struct Eq {
    shared: Arc<SlotShared>,
    sr: f32,
    f: [[Biquad; 5]; 2],
}

impl Eq {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let bank = || {
            [
                Biquad::new(FilterType::HighPass),
                Biquad::new(FilterType::LowShelf),
                Biquad::new(FilterType::Peak),
                Biquad::new(FilterType::HighShelf),
                Biquad::new(FilterType::LowPass),
            ]
        };
        Self { shared, sr, f: [bank(), bank()] }
    }
}

impl Processor for Eq {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let s = &self.shared;
        let (low, mid, mf, mq, high, hp, lp) = (s.p(0), s.p(1), s.p(2), s.p(3), s.p(4), s.p(5), s.p(6));
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let b = &mut self.f[c];
            b[0].set(self.sr, hp, 0.707, 0.0);
            b[1].set(self.sr, 100.0, 0.707, low);
            b[2].set(self.sr, mf, mq, mid);
            b[3].set(self.sr, 4000.0, 0.707, high);
            b[4].set(self.sr, lp, 0.707, 0.0);
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            let skip_hp = hp <= 20.5;
            let skip_lp = lp >= 19999.0;
            for x in buf.iter_mut() {
                let mut v = *x;
                if !skip_hp {
                    v = b[0].tick(v);
                }
                v = b[1].tick(v);
                v = b[2].tick(v);
                v = b[3].tick(v);
                if !skip_lp {
                    v = b[4].tick(v);
                }
                *x = v;
            }
        }
    }
    fn reset(&mut self) {
        self.f.iter_mut().flatten().for_each(|b| b.reset());
    }
}

// ---------------------------------------------------------------- Caixa simples

/// Aproximação de gabinetes de guitarra com múltiplos filtros + leve compressão
/// de falante. Bem mais leve que uma IR, com 4 modelos clássicos.
struct CabSim {
    shared: Arc<SlotShared>,
    sr: f32,
    f: [[Biquad; 7]; 2],
}

impl CabSim {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let bank = || {
            [
                Biquad::new(FilterType::HighPass),
                Biquad::new(FilterType::Peak), // ressonância do gabinete
                Biquad::new(FilterType::Peak), // recorte de médios-graves (baffle)
                Biquad::new(FilterType::Peak), // presença / cone
                Biquad::new(FilterType::Peak), // micro-vale de cone (tira o som "de filtro")
                Biquad::new(FilterType::LowPass),
                Biquad::new(FilterType::LowPass),
            ]
        };
        Self { shared, sr, f: [bank(), bank()] }
    }
}

impl Processor for CabSim {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let (res, bright, pres) = (self.shared.p(0), self.shared.p(1), self.shared.p(2));
        let kind = self.shared.p(3).round() as u8;
        // (hpf, res_hz, res_q, dip_hz, dip_db, pres_hz, pres_q, cone_hz, cone_db, bright_mul)
        let (hp, rf, rq, df, dd, pf, pq, cf, cd, bm) = match kind {
            // 1: 4x12 Vintage (Greenback — médio mais quente, agudo mais macio)
            1 => (82.0, 105.0, 1.5, 420.0, -2.5, 2200.0, 1.1, 3900.0, -3.5, 0.88),
            // 2: 2x12 Aberto (Fender Twin — grave mais aberto, brilho cristalino)
            2 => (68.0, 95.0, 1.2, 520.0, -4.5, 3100.0, 0.9, 4600.0, -2.5, 1.15),
            // 3: 1x12 Combo (Tweed — médio focado e orgânico)
            3 => (95.0, 130.0, 1.6, 380.0, -2.0, 2000.0, 1.0, 3500.0, -4.0, 0.82),
            // 0: 4x12 Moderno (V30 — grave firme e médio-agudo agressivo)
            _ => (75.0, 112.0, 1.4, 460.0, -3.8, 2700.0, 1.05, 4200.0, -3.0, 1.0),
        };
        let lp_hz = (bright * bm).clamp(1800.0, 12000.0);
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let b = &mut self.f[c];
            b[0].set(self.sr, hp, 0.707, 0.0);
            b[1].set(self.sr, rf, rq, res);
            b[2].set(self.sr, df, 0.9, dd);
            b[3].set(self.sr, pf, pq, pres);
            b[4].set(self.sr, cf, 2.2, cd);
            b[5].set(self.sr, lp_hz, 0.54, 0.0);
            b[6].set(self.sr, lp_hz, 1.31, 0.0);
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            for x in buf.iter_mut() {
                let mut v = *x;
                for f in b.iter_mut() {
                    v = f.tick(v);
                }
                // Compressão bem suave do cone do falante em picos altos.
                *x = (v * 0.75).tanh() * (1.0 / 0.75);
            }
        }
    }
    fn reset(&mut self) {
        self.f.iter_mut().flatten().for_each(|b| b.reset());
    }
}

// ---------------------------------------------------------------- Linha de atraso

pub(crate) struct DelayLine {
    buf: Vec<f32>,
    pos: usize,
}

impl DelayLine {
    pub(crate) fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(4)], pos: 0 }
    }
    #[inline]
    pub(crate) fn write(&mut self, x: f32) {
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        self.buf[self.pos] = x;
    }
    /// Lê `d` amostras atrás (fracionário, interpolação linear). `d >= 1`.
    #[inline]
    pub(crate) fn read(&self, d: f32) -> f32 {
        let n = self.buf.len();
        let d = d.clamp(1.0, (n - 2) as f32);
        let di = d as usize;
        let frac = d - di as f32;
        let i0 = (self.pos + n - di) % n;
        let i1 = if i0 == 0 { n - 1 } else { i0 - 1 };
        self.buf[i0] + (self.buf[i1] - self.buf[i0]) * frac
    }
    /// Lê `d` amostras atrás com interpolação cúbica (Hermite 4 pontos): preserva
    /// os agudos em modulações (chorus) e deslizes de tempo (delay).
    #[inline]
    pub(crate) fn read_cubic(&self, d: f32) -> f32 {
        let n = self.buf.len();
        let d = d.clamp(2.0, (n - 3) as f32);
        let di = d as usize;
        let f = d - di as f32;
        let i0 = (self.pos + n - di) % n;
        let im1 = if i0 + 1 == n { 0 } else { i0 + 1 };
        let i1 = if i0 == 0 { n - 1 } else { i0 - 1 };
        let i2 = if i1 == 0 { n - 1 } else { i1 - 1 };
        let (xm1, x0, x1, x2) = (self.buf[im1], self.buf[i0], self.buf[i1], self.buf[i2]);
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * f + c2) * f + c1) * f + x0
    }
    pub(crate) fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

// ---------------------------------------------------------------- Chorus

struct Chorus {
    shared: Arc<SlotShared>,
    sr: f32,
    lines: [DelayLine; 2],
    hp: [OnePoleHp; 2],
    phase: f32,
}

impl Chorus {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let len = (sr * 0.05) as usize;
        Self { shared, sr, lines: [DelayLine::new(len), DelayLine::new(len)], hp: [OnePoleHp::default(); 2], phase: 0.0 }
    }
}

impl Processor for Chorus {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        ensure_stereo(l, r, stereo);
        let rate = self.shared.p(0);
        let depth = self.shared.p(1) * 0.001 * self.sr;
        let mix = self.shared.p(2) * 0.01;
        let base = 0.008 * self.sr;
        let inc = rate / self.sr;
        self.hp[0].set(self.sr, 100.0);
        self.hp[1].set(self.sr, 100.0);
        for i in 0..l.len() {
            self.phase += inc;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
            let ml = (2.0 * PI * self.phase).sin();
            let mr = (2.0 * PI * (self.phase + 0.333)).sin();
            let mc = (2.0 * PI * (self.phase + 0.667)).sin();
            self.lines[0].write(l[i]);
            self.lines[1].write(r[i]);
            // Interpolação cúbica + 3ª voz sutil para largura analógica sem abafar agudos.
            let wl = self.hp[0].tick(
                0.75 * self.lines[0].read_cubic(base + depth * 0.5 * (1.0 + ml))
                    + 0.25 * self.lines[1].read_cubic(base * 1.25 + depth * 0.45 * (1.0 + mc)),
            );
            let wr = self.hp[1].tick(
                0.75 * self.lines[1].read_cubic(base + depth * 0.5 * (1.0 + mr))
                    + 0.25 * self.lines[0].read_cubic(base * 1.25 + depth * 0.45 * (1.0 - mc)),
            );
            l[i] = l[i] * (1.0 - 0.5 * mix) + wl * mix;
            r[i] = r[i] * (1.0 - 0.5 * mix) + wr * mix;
        }
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(|d| d.clear());
        self.hp.iter_mut().for_each(|h| h.reset());
    }
}

// ---------------------------------------------------------------- Delay

struct Delay {
    shared: Arc<SlotShared>,
    sr: f32,
    lines: [DelayLine; 2],
    lp: [OnePoleLp; 2],
    hp: [OnePoleHp; 2],
    d: f32,
}

impl Delay {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let len = (sr * 2.1) as usize;
        let d = shared.p(0) * 0.001 * sr;
        Self { shared, sr, lines: [DelayLine::new(len), DelayLine::new(len)], lp: [OnePoleLp::default(); 2], hp: [OnePoleHp::default(); 2], d }
    }
}

impl Processor for Delay {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let was_stereo = *stereo;
        ensure_stereo(l, r, stereo);
        let target = self.shared.p(0) * 0.001 * self.sr;
        let fb = self.shared.p(1) * 0.01;
        let wet = self.shared.p(2) * 0.01;
        let tone = self.shared.p(3);
        let ping = self.shared.p(4) > 0.5;
        self.lp[0].set(self.sr, tone);
        self.lp[1].set(self.sr, tone);
        self.hp[0].set(self.sr, 150.0);
        self.hp[1].set(self.sr, 150.0);
        let glide = 1.0 - time_coef(60.0, self.sr); // deslize suave ao mudar o tempo
        for i in 0..l.len() {
            self.d += (target - self.d) * glide;
            // Interpolação cúbica + HPF + saturação suave de fita no retorno.
            let wl = self.hp[0].tick(self.lp[0].tick(self.lines[0].read_cubic(self.d)));
            let wr = self.hp[1].tick(self.lp[1].tick(self.lines[1].read_cubic(self.d)));
            let fl = (wl * 1.15).tanh() * (1.0 / 1.15);
            let fr = (wr * 1.15).tanh() * (1.0 / 1.15);
            if ping {
                let mono = if was_stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
                self.lines[0].write(mono + fb * fr + DENORMAL);
                self.lines[1].write(fb * fl + DENORMAL);
            } else {
                self.lines[0].write(l[i] + fb * fl + DENORMAL);
                self.lines[1].write(r[i] + fb * fr + DENORMAL);
            }
            l[i] += wet * wl;
            r[i] += wet * wr;
        }
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(|d| d.clear());
        self.lp.iter_mut().for_each(|f| f.reset());
        self.hp.iter_mut().for_each(|f| f.reset());
    }
}

// ---------------------------------------------------------------- Reverb (Freeverb modulado)

struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    /// Leitura com leve modulação de atraso (`mod_off` em amostras): elimina a
    /// ressonância metálica/robótica do Freeverb estático em notas sustentadas.
    #[inline]
    fn tick(&mut self, x: f32, fb: f32, damp: f32, mod_off: f32) -> f32 {
        let n = self.buf.len();
        let d = (n as f32 - 12.0 + mod_off).clamp(1.0, (n - 2) as f32);
        let di = d as usize;
        let frac = d - di as f32;
        let i0 = (self.pos + n - di) % n;
        let i1 = if i0 == 0 { n - 1 } else { i0 - 1 };
        let out = self.buf[i0] + (self.buf[i1] - self.buf[i0]) * frac;
        self.store = out * (1.0 - damp) + self.store * damp + DENORMAL;
        self.buf[self.pos] = x + self.store * fb;
        self.pos += 1;
        if self.pos == n {
            self.pos = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    pos: usize,
}

impl Allpass {
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        let out = b - x;
        self.buf[self.pos] = x + b * 0.5;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        out
    }
}

struct Reverb {
    shared: Arc<SlotShared>,
    combs: [Vec<Comb>; 2],
    aps: [Vec<Allpass>; 2],
    pre: DelayLine,
    in_hp: OnePoleHp,
    lfo: f32,
    sr: f32,
}

impl Reverb {
    fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        const APS: [usize; 4] = [556, 441, 341, 225];
        const SPREAD: usize = 23;
        let k = sr / 44100.0;
        let mk = |n: usize| ((n as f32 * k) as usize).max(16);
        // +12 amostras de margem para a modulação LFO.
        let combs = |sp: usize| COMBS.iter().map(|&n| Comb { buf: vec![0.0; mk(n + sp) + 12], pos: 0, store: 0.0 }).collect();
        let aps = |sp: usize| APS.iter().map(|&n| Allpass { buf: vec![0.0; mk(n + sp)], pos: 0 }).collect();
        Self {
            shared,
            combs: [combs(0), combs(SPREAD)],
            aps: [aps(0), aps(SPREAD)],
            pre: DelayLine::new((sr * 0.16) as usize),
            in_hp: OnePoleHp::default(),
            lfo: 0.0,
            sr,
        }
    }
}

impl Processor for Reverb {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        ensure_stereo(l, r, stereo);
        let size = self.shared.p(0) * 0.01;
        let damp_p = self.shared.p(1) * 0.01;
        let kind = self.shared.p(4).round() as u8;
        // Sala: natural e limpa. Hall: cauda longa com pré-delay e modulação suave.
        // Plate: denso e brilhante, como placas de estúdio.
        let (room, damp, extra_pre_ms, wet_k, mod_depth) = match kind {
            1 => (0.82 + size * 0.15, damp_p * 0.32, 22.0, 1.5, 7.0),
            2 => (0.74 + size * 0.22, damp_p * 0.14, 6.0, 1.7, 5.0),
            _ => (0.7 + size * 0.28, damp_p * 0.4, 0.0, 1.5, 4.0),
        };
        let pre = (self.shared.p(5) + extra_pre_ms) * 0.001 * self.sr;
        let wet = self.shared.p(2) * 0.01 * wet_k;
        let width = self.shared.p(3) * 0.01;
        let wet1 = wet * (width * 0.5 + 0.5);
        let wet2 = wet * ((1.0 - width) * 0.5);
        self.in_hp.set(self.sr, 120.0);
        let lfo_inc = 0.55 / self.sr;
        for i in 0..l.len() {
            self.lfo += lfo_inc;
            if self.lfo >= 1.0 {
                self.lfo -= 1.0;
            }
            let (s0, c0) = (2.0 * PI * self.lfo).sin_cos();
            let mono_in = self.in_hp.tick((l[i] + r[i]) * 0.015);
            self.pre.write(mono_in);
            let input = if pre >= 1.0 { self.pre.read(pre) } else { mono_in };
            let mut out = [0.0f32; 2];
            for c in 0..2 {
                let mut acc = 0.0;
                for (j, comb) in self.combs[c].iter_mut().enumerate() {
                    let ph = match (j + c) & 3 {
                        0 => s0,
                        1 => c0,
                        2 => -s0,
                        _ => -c0,
                    };
                    acc += comb.tick(input, room, damp, ph * mod_depth);
                }
                for ap in self.aps[c].iter_mut() {
                    acc = ap.tick(acc);
                }
                out[c] = acc;
            }
            l[i] += out[0] * wet1 + out[1] * wet2;
            r[i] += out[1] * wet1 + out[0] * wet2;
        }
    }
    fn reset(&mut self) {
        for c in self.combs.iter_mut().flatten() {
            c.buf.fill(0.0);
            c.store = 0.0;
        }
        for a in self.aps.iter_mut().flatten() {
            a.buf.fill(0.0);
        }
        self.pre.clear();
        self.in_hp.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_effects_stay_finite_and_bounded() {
        let sr = 48000.0;
        for kind in BuiltinKind::ALL {
            let defs = kind.defs();
            let shared = Arc::new(SlotShared::new(defs, &[], false));
            let mut p = kind.build(sr, shared);
            let mut l = vec![0.0f32; 480];
            let mut r = vec![0.0f32; 480];
            let mut t = 0usize;
            for _ in 0..200 {
                for s in l.iter_mut() {
                    *s = 0.5 * (2.0 * PI * 110.0 * t as f32 / sr).sin();
                    t += 1;
                }
                let mut st = false;
                p.process(&mut l, &mut r, &mut st);
                for &v in l.iter() {
                    assert!(v.is_finite() && v.abs() < 20.0, "{:?} gerou {v}", kind);
                }
            }
        }
    }

    #[test]
    fn adaa_matches_static_curve_for_slow_signals() {
        for mode in 0..3u8 {
            let mut a = Adaa::default();
            let mut x = -3.0f32;
            a.tick(mode, x);
            while x < 3.0 {
                x += 0.001;
                let y = a.tick(mode, x);
                assert!((y - shaper(mode, x - 0.0005)).abs() < 2e-3, "modo {mode} em {x}");
            }
        }
    }

    #[test]
    fn drive_all_modes_dynamic_and_bounded() {
        let sr = 48000.0;
        for mode in 0..4 {
            let shared = Arc::new(SlotShared::new(DRIVE, &[7.0, 5.5, 0.0, mode as f32, 110.0, 65.0], false));
            let mut drv = Drive::new(sr, shared);
            let mut l = vec![0.0f32; 4096];
            let mut r = vec![0.0f32; 4096];
            for (i, s) in l.iter_mut().enumerate() {
                *s = 0.25 * (2.0 * PI * 196.0 * i as f32 / sr).sin();
            }
            let mut st = false;
            drv.process(&mut l, &mut r, &mut st);
            assert!(l.iter().all(|v| v.is_finite() && v.abs() < 4.0), "modo {mode} fora da faixa");
            let rms = (l[1024..].iter().map(|v| v * v).sum::<f32>() / (l.len() - 1024) as f32).sqrt();
            assert!(rms > 0.05 && rms < 1.5, "modo {mode} rms inesperado: {rms}");
        }
    }

    #[test]
    fn cabsim_voicings_differ_and_stay_bounded() {
        let sr = 48000.0;
        let mut outs = Vec::new();
        for kind in 0..4 {
            let shared = Arc::new(SlotShared::new(CAB, &[4.0, 5000.0, 2.0, kind as f32], false));
            let mut cab = CabSim::new(sr, shared);
            let mut l: Vec<f32> = (0..2048).map(|i| 0.3 * (2.0 * PI * 3800.0 * i as f32 / sr).sin()).collect();
            let mut r = vec![0.0f32; 2048];
            let mut st = false;
            cab.process(&mut l, &mut r, &mut st);
            assert!(l.iter().all(|v| v.is_finite() && v.abs() < 4.0));
            let rms = (l[512..].iter().map(|v| v * v).sum::<f32>() / 1536.0).sqrt();
            outs.push(rms);
        }
        assert!((outs[0] - outs[2]).abs() > 0.01, "voicings deveriam diferir: {outs:?}");
    }
}
