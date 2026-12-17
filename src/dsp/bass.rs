//! Efeitos com a cara do baixo: pré-amplificador com blend (graves sempre
//! limpos), octaver analógico e envelope filter (o "auto-wah" do funk).

use super::biquad::{Biquad, FilterType};
use super::effects::Adaa;
use super::{time_coef, Processor, Smoothed};
use crate::params::{db_to_gain, ParamDef, SlotShared};
use std::f32::consts::PI;
use std::sync::Arc;

// ---------------------------------------------------------------- Amp de baixo

pub const CABS: &[&str] = &["Linha (DI)", "4x10", "8x10", "1x15"];

pub const BASS_AMP: &[ParamDef] = &[
    ParamDef::lin("Ganho", 0.0, 10.0, 3.0, ""),
    ParamDef::lin("Blend", 0.0, 100.0, 35.0, "%"),
    ParamDef::lin("Graves", -15.0, 15.0, 2.0, "dB"),
    ParamDef::lin("Médios", -15.0, 15.0, -2.0, "dB"),
    ParamDef::log("Freq. médios", 200.0, 3000.0, 600.0, "Hz"),
    ParamDef::lin("Agudos", -15.0, 15.0, 1.0, "dB"),
    ParamDef::lin("Nível", -24.0, 12.0, 0.0, "dB"),
    ParamDef::choice("Caixa", CABS, 1),
];

/// Pré de baixo no estilo dos pedais "SansAmp/Darkglass": o sinal é dividido
/// em 250 Hz; só a parte de cima passa pela saturação, e o Blend mistura com o
/// sinal limpo. Assim o grave continua firme mesmo com muito ganho.
pub struct BassAmp {
    shared: Arc<SlotShared>,
    sr: f32,
    rumble: Biquad,
    split_hp: [Biquad; 2],
    split_lp: [Biquad; 2],
    post_lp: Biquad,
    eq: [Biquad; 3],
    cab: [Biquad; 3],
    adaa: Adaa,
    level: Smoothed,
}

impl BassAmp {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self {
            shared,
            sr,
            rumble: Biquad::new(FilterType::HighPass),
            split_hp: [Biquad::new(FilterType::HighPass); 2],
            split_lp: [Biquad::new(FilterType::LowPass); 2],
            post_lp: Biquad::new(FilterType::LowPass),
            eq: [Biquad::new(FilterType::LowShelf), Biquad::new(FilterType::Peak), Biquad::new(FilterType::HighShelf)],
            cab: [Biquad::new(FilterType::HighPass), Biquad::new(FilterType::Peak), Biquad::new(FilterType::LowPass)],
            adaa: Adaa::default(),
            level: Smoothed::new(1.0),
        }
    }
}

impl Processor for BassAmp {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        if *stereo {
            for (a, b) in l.iter_mut().zip(r.iter()) {
                *a = 0.5 * (*a + *b);
            }
            *stereo = false;
        }
        let s = &self.shared;
        let drive = s.p(0);
        let blend = s.p(1) * 0.01;
        let cab = (s.p(7).round() as usize).min(CABS.len() - 1);
        let sr = self.sr;
        self.rumble.set(sr, 28.0, 0.707, 0.0);
        for f in self.split_hp.iter_mut() {
            f.set(sr, 250.0, 0.707, 0.0);
        }
        for f in self.split_lp.iter_mut() {
            f.set(sr, 250.0, 0.707, 0.0);
        }
        self.post_lp.set(sr, 4200.0, 0.707, 0.0);
        self.eq[0].set(sr, 80.0, 0.707, s.p(2));
        self.eq[1].set(sr, s.p(4), 0.9, s.p(3));
        self.eq[2].set(sr, 3000.0, 0.707, s.p(5));
        // (passa-altas, pico, ganho do pico, passa-baixas) de cada caixa
        let (hp, pk, pk_db, lp) = match cab {
            1 => (45.0, 2400.0, 2.5, 5200.0),
            2 => (40.0, 120.0, 3.0, 4200.0),
            3 => (35.0, 85.0, 4.0, 2600.0),
            _ => (20.0, 1000.0, 0.0, 18000.0),
        };
        self.cab[0].set(sr, hp, 0.707, 0.0);
        self.cab[1].set(sr, pk, 0.9, pk_db);
        self.cab[2].set(sr, lp, 0.707, 0.0);
        let gain = db_to_gain(6.0 + drive * 3.6); // 6..42 dB
        let comp = 0.3 / (1.0 + drive * 0.15); // volume do lado saturado
        for x in l.iter_mut() {
            let clean = self.rumble.tick(*x);
            let low = { let t = self.split_lp[0].tick(clean); self.split_lp[1].tick(t) };
            let high = { let t = self.split_hp[0].tick(clean); self.split_hp[1].tick(t) };
            // Saturação assimétrica suave (modo 1 do drive): soa a válvula.
            let dirty = self.post_lp.tick(self.adaa.tick(1, high * gain)) * comp;
            let mut v = clean * (1.0 - blend) + (low + dirty) * blend;
            for f in self.eq.iter_mut() {
                v = f.tick(v);
            }
            if cab != 0 {
                for f in self.cab.iter_mut() {
                    v = f.tick(v);
                }
            }
            *x = v;
        }
        self.level.apply(l, db_to_gain(s.p(6)));
    }
    fn reset(&mut self) {
        self.rumble.reset();
        self.split_hp.iter_mut().chain(self.split_lp.iter_mut()).for_each(|f| f.reset());
        self.post_lp.reset();
        self.eq.iter_mut().chain(self.cab.iter_mut()).for_each(|f| f.reset());
        self.adaa = Adaa::default();
    }
}

// ---------------------------------------------------------------- Octaver

pub const OCTAVER: &[ParamDef] = &[
    ParamDef::lin("Oitava abaixo", 0.0, 100.0, 70.0, "%"),
    ParamDef::lin("Duas oitavas", 0.0, 100.0, 0.0, "%"),
    ParamDef::lin("Sinal original", 0.0, 100.0, 100.0, "%"),
    ParamDef::log("Timbre", 80.0, 1200.0, 350.0, "Hz"),
];

/// Octaver analógico (como os pedais clássicos): isola a fundamental, conta as
/// passagens por zero e divide a frequência por 2 e por 4 com flip-flops. A
/// onda quadrada resultante segue a dinâmica de quem toca e passa por um
/// filtro, ganhando aquele grave de sintetizador. Funciona com uma nota por vez.
pub struct Octaver {
    shared: Arc<SlotShared>,
    sr: f32,
    track: [Biquad; 2],
    tone: [Biquad; 4],
    env: f32,
    att: f32,
    rel: f32,
    high: bool,
    ff1: bool,
    ff2: bool,
    gate: f32,
}

impl Octaver {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self {
            shared,
            sr,
            track: [Biquad::new(FilterType::LowPass); 2],
            tone: [Biquad::new(FilterType::LowPass); 4],
            env: 0.0,
            att: time_coef(2.0, sr),
            rel: time_coef(60.0, sr),
            high: false,
            ff1: false,
            ff2: false,
            gate: 0.0,
        }
    }
}

impl Processor for Octaver {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        if *stereo {
            for (a, b) in l.iter_mut().zip(r.iter()) {
                *a = 0.5 * (*a + *b);
            }
            *stereo = false;
        }
        let s = &self.shared;
        let (o1, o2, dry) = (s.p(0) * 0.01, s.p(1) * 0.01, s.p(2) * 0.01);
        let tone = s.p(3);
        for f in self.track.iter_mut() {
            f.set(self.sr, 260.0, 0.6, 0.0);
        }
        for (k, f) in self.tone.iter_mut().enumerate() {
            f.set(self.sr, if k < 2 { tone } else { tone * 0.7 }, 0.707, 0.0);
        }
        let gate_step = 1.0 / (0.004 * self.sr);
        for x in l.iter_mut() {
            let f = { let t = self.track[0].tick(*x); self.track[1].tick(t) };
            let a = f.abs();
            let c = if a > self.env { self.att } else { self.rel };
            self.env = a + (self.env - a) * c;
            // Comparador com histerese: ignora ruído e harmônicos que sobraram.
            let thr = 0.25 * self.env;
            if !self.high && f > thr {
                self.high = true;
                self.ff1 = !self.ff1;
                if self.ff1 {
                    self.ff2 = !self.ff2;
                }
            } else if self.high && f < -thr {
                self.high = false;
            }
            // Fecha os sub-graves no silêncio (evita ronco solto entre as notas).
            let open = if self.env > 0.004 { 1.0 } else { 0.0 };
            self.gate += (open - self.gate).clamp(-gate_step, gate_step);
            let amp = self.env * 1.6 * self.gate;
            let s1 = if self.ff1 { amp } else { -amp };
            let s2 = if self.ff2 { amp } else { -amp };
            let s1 = { let t = self.tone[0].tick(s1); self.tone[1].tick(t) };
            let s2 = { let t = self.tone[2].tick(s2); self.tone[3].tick(t) };
            *x = *x * dry + s1 * o1 + s2 * o2;
        }
    }
    fn reset(&mut self) {
        self.track.iter_mut().chain(self.tone.iter_mut()).for_each(|f| f.reset());
        self.env = 0.0;
        self.gate = 0.0;
    }
}

// ---------------------------------------------------------------- Envelope filter

pub const ENV_MODES: &[&str] = &["Passa-baixas", "Passa-banda"];
pub const ENV_DIRECTIONS: &[&str] = &["Sobe", "Desce"];

pub const ENV_FILTER: &[ParamDef] = &[
    ParamDef::lin("Sensibilidade", 0.0, 100.0, 60.0, "%"),
    ParamDef::log("Freq. mínima", 80.0, 1000.0, 220.0, "Hz"),
    ParamDef::log("Freq. máxima", 800.0, 6000.0, 2400.0, "Hz"),
    ParamDef::log("Ressonância", 0.7, 12.0, 5.0, ""),
    ParamDef::choice("Filtro", ENV_MODES, 0),
    ParamDef::choice("Direção", ENV_DIRECTIONS, 0),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
];

/// Filtro de estado variável (TPT): estável mesmo mudando a frequência a cada amostra.
#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    /// Devolve (passa-baixas, passa-banda).
    #[inline]
    fn tick(&mut self, x: f32, g: f32, k: f32) -> (f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1)
    }
}

/// O filtro abre conforme a força da palhetada/dedada: o "quack" do funk.
pub struct EnvFilter {
    shared: Arc<SlotShared>,
    sr: f32,
    svf: [Svf; 2],
    env: f32,
    att: f32,
    rel: f32,
    g: f32,
    count: u32,
}

impl EnvFilter {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self { shared, sr, svf: [Svf::default(); 2], env: 0.0, att: time_coef(3.0, sr), rel: time_coef(90.0, sr), g: 0.1, count: 0 }
    }
}

impl Processor for EnvFilter {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let s = &self.shared;
        let sens = s.p(0) * 0.01;
        let (fmin, fmax) = (s.p(1), s.p(2).max(s.p(1) * 1.1));
        let k = 1.0 / s.p(3);
        let band = s.p(4).round() as u8 == 1;
        let down = s.p(5).round() as u8 == 1;
        let mix = s.p(6) * 0.01;
        let boost = db_to_gain(sens * 36.0);
        // Passa-banda perde volume com ressonância alta: compensa.
        let comp = if band { (1.0 / k).sqrt() } else { 1.0 };
        let chans = if *stereo { 2 } else { 1 };
        let n = l.len();
        for i in 0..n {
            let a = if *stereo { l[i].abs().max(r[i].abs()) } else { l[i].abs() };
            let c = if a > self.env { self.att } else { self.rel };
            self.env = a + (self.env - a) * c;
            if self.count == 0 {
                // Recalcula a frequência a cada 8 amostras (economiza tan()).
                let amt = (self.env * boost * 0.5).min(1.0).powf(0.7);
                let amt = if down { 1.0 - amt } else { amt };
                let hz = (fmin * (fmax / fmin).powf(amt)).min(self.sr * 0.45);
                self.g = (PI * hz / self.sr).tan();
            }
            self.count = (self.count + 1) % 8;
            for c in 0..chans {
                let x = if c == 0 { l[i] } else { r[i] };
                let (lp, bp) = self.svf[c].tick(x, self.g, k);
                let y = if band { bp * comp } else { lp };
                let out = x * (1.0 - mix) + y * mix;
                if c == 0 {
                    l[i] = out;
                } else {
                    r[i] = out;
                }
            }
        }
    }
    fn reset(&mut self) {
        self.svf = [Svf::default(); 2];
        self.env = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_energy(x: &[f32], f: f32, sr: f32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, &v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * f as f64 * i as f64 / sr as f64;
            re += v as f64 * a.cos();
            im += v as f64 * a.sin();
        }
        ((re * re + im * im).sqrt() / x.len() as f64) as f32
    }

    fn run(p: &mut dyn Processor, x: &mut [f32]) {
        let mut r = vec![0.0; 128];
        for c in x.chunks_mut(128) {
            let mut st = false;
            p.process(c, &mut r[..c.len()], &mut st);
        }
    }

    #[test]
    fn octaver_adds_the_octave_below() {
        let sr = 48000.0;
        let f = 110.0; // Lá do baixo
        let shared = Arc::new(SlotShared::new(OCTAVER, &[100.0, 0.0, 0.0, 400.0], false));
        let mut o = Octaver::new(sr, shared);
        let mut x: Vec<f32> = (0..48000)
            .map(|i| {
                let ph = 2.0 * PI * f * i as f32 / sr;
                0.3 * ph.sin() + 0.15 * (2.0 * ph).sin() + 0.08 * (3.0 * ph).sin()
            })
            .collect();
        run(&mut o, &mut x);
        let tail = &x[12000..];
        let sub = tone_energy(tail, f / 2.0, sr);
        let orig = tone_energy(tail, f, sr);
        assert!(sub > 0.05, "oitava abaixo fraca: {sub}");
        assert!(sub > orig * 2.0, "sub {sub} deveria dominar o original {orig} (seco desligado)");
    }

    #[test]
    fn bass_amp_keeps_the_low_end_with_full_drive() {
        let sr = 48000.0;
        let shared = Arc::new(SlotShared::new(BASS_AMP, &[10.0, 100.0, 0.0, 0.0, 600.0, 0.0, 0.0, 0.0], false));
        let mut a = BassAmp::new(sr, shared);
        let f = 55.0;
        let input: Vec<f32> = (0..48000).map(|i| 0.3 * (2.0 * PI * f * i as f32 / sr).sin()).collect();
        let mut x = input.clone();
        run(&mut a, &mut x);
        let fund_in = tone_energy(&input[12000..], f, sr);
        let fund_out = tone_energy(&x[12000..], f, sr);
        // O grave não pode sumir (é o problema dos drives de guitarra no baixo).
        assert!(fund_out > fund_in * 0.6, "fundamental caiu de {fund_in} para {fund_out}");
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 4.0));
    }

    #[test]
    fn envelope_filter_opens_with_louder_notes() {
        let sr = 48000.0;
        let bright = |amp: f32| {
            let shared = Arc::new(SlotShared::new(ENV_FILTER, &[60.0, 200.0, 3000.0, 2.0, 0.0, 0.0, 100.0], false));
            let mut e = EnvFilter::new(sr, shared);
            // Dente de serra rico em harmônicos.
            let mut x: Vec<f32> = (0..24000).map(|i| amp * (2.0 * ((i as f32 * 110.0 / sr).fract()) - 1.0)).collect();
            run(&mut e, &mut x);
            tone_energy(&x[6000..], 1650.0, sr) / amp
        };
        let (soft, hard) = (bright(0.02), bright(0.5));
        assert!(hard > soft * 3.0, "nota forte deveria abrir o filtro: fraca {soft}, forte {hard}");
    }
}
