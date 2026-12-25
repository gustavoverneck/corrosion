//! Peças de mixagem de voz: a saturação leve de fita e válvula, e a ambiência
//! como nos estúdios, num canal paralelo com filtro próprio que recua
//! enquanto a pessoa canta.

use super::biquad::{Biquad, FilterType};
use super::effects::BuiltinKind;
use super::{Processor, Smoothed};
use crate::engine::MAX_BLOCK;
use crate::params::{ParamDef, SlotShared};
use std::sync::Arc;

pub const SATURATION: &[ParamDef] = &[
    ParamDef::choice("Tipo", &["Fita", "Válvula"], 0),
    ParamDef::lin("Calor", 0.0, 100.0, 30.0, "%"),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
    ParamDef::lin("Nível", -12.0, 12.0, 0.0, "dB"),
];

/// Saturação suave. O volume quase não muda ao girar "Calor".
pub struct Saturation {
    shared: Arc<SlotShared>,
    sr: f32,
    /// Tira o deslocamento que a curva assimétrica da válvula cria.
    dc: [Biquad; 2],
    amt: [Smoothed; 2],
    mix: [Smoothed; 2],
    level: [Smoothed; 2],
}

impl Saturation {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        Self {
            shared,
            sr,
            dc: [Biquad::new(FilterType::HighPass); 2],
            amt: [Smoothed::new(1.0); 2],
            mix: [Smoothed::new(1.0); 2],
            level: [Smoothed::new(1.0); 2],
        }
    }
}

impl Processor for Saturation {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let s = &self.shared;
        let tube = s.p(0) > 0.5;
        // De quase linear até uns 14 dB dentro da curva.
        let drive = 1.0 + (s.p(1) * 0.01).powi(2) * 9.0 + s.p(1) * 0.01;
        let (mix, level) = (s.p(2) * 0.01, crate::params::db_to_gain(s.p(3)));
        let bias = if tube { 0.25 } else { 0.0 };
        let (b0, slope) = (f32::tanh(bias), 1.0 - f32::tanh(bias).powi(2));
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            self.dc[c].set(self.sr, 12.0, 0.707, 0.0);
            let n = buf.len().min(MAX_BLOCK);
            let (mut wet, mut dry) = ([0.0f32; MAX_BLOCK], [0.0f32; MAX_BLOCK]);
            wet[..n].copy_from_slice(&buf[..n]);
            dry[..n].copy_from_slice(&buf[..n]);
            self.amt[c].apply(&mut wet[..n], drive);
            for v in wet[..n].iter_mut() {
                *v = ((*v + bias).tanh() - b0) / slope;
                *v = self.dc[c].tick(*v);
            }
            // Compensa o ganho para sinais no nível de trabalho (~0,2 de pico).
            let comp = 0.2 / (0.2 * drive).tanh();
            self.mix[c].apply(&mut wet[..n], mix * comp);
            for i in 0..n {
                buf[i] = dry[i] * (1.0 - mix) + wet[i];
            }
            self.level[c].apply(&mut buf[..n], level);
        }
    }
    fn reset(&mut self) {
        self.dc.iter_mut().for_each(|b| b.reset());
    }
}

pub const SPACE: &[ParamDef] = &[
    ParamDef::lin("Reverb", 0.0, 100.0, 25.0, "%"),
    ParamDef::lin("Eco", 0.0, 100.0, 12.0, "%"),
    ParamDef::log("Tempo do eco", 40.0, 1500.0, 300.0, "ms"),
    ParamDef::lin("Recuo ao cantar", 0.0, 100.0, 40.0, "%"),
    ParamDef::choice("Tipo", &["Sala", "Hall", "Plate"], 2),
    ParamDef::lin("Tamanho", 0.0, 100.0, 50.0, "%"),
    ParamDef::lin("Pré-delay", 0.0, 100.0, 25.0, "ms"),
    ParamDef::lin("Repetições", 0.0, 80.0, 25.0, "%"),
    ParamDef::log("Corte de graves", 80.0, 800.0, 250.0, "Hz"),
    ParamDef::log("Corte de agudos", 1500.0, 16000.0, 7000.0, "Hz"),
    ParamDef::toggle("Ping-pong", false),
];

/// Posição do tempo do eco em `SPACE`, para acertar pelo ritmo.
pub const SPACE_ECHO_MS: usize = 2;

/// Eco e reverb em paralelo, como nos canais de envio de um estúdio: o retorno
/// tem filtro próprio e abaixa enquanto há voz, voltando no fim das frases.
pub struct Space {
    shared: Arc<SlotShared>,
    sr: f32,
    rev: (Box<dyn Processor>, Arc<SlotShared>),
    echo: (Box<dyn Processor>, Arc<SlotShared>),
    f: [[Biquad; 2]; 2],
    env: f32,
    duck: f32,
}

impl Space {
    pub fn new(sr: f32, shared: Arc<SlotShared>) -> Self {
        let mk = |k: BuiltinKind| {
            let s = Arc::new(SlotShared::new(k.defs(), &[], false));
            (k.build(sr, s.clone()), s)
        };
        let bank = || [Biquad::new(FilterType::HighPass), Biquad::new(FilterType::LowPass)];
        Self { shared, sr, rev: mk(BuiltinKind::Reverb), echo: mk(BuiltinKind::Delay), f: [bank(), bank()], env: 0.0, duck: 1.0 }
    }
}

impl Processor for Space {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let n = l.len().min(MAX_BLOCK);
        if !*stereo {
            r[..n].copy_from_slice(&l[..n]);
        }
        let s = &self.shared;
        // Reverb: tamanho, amortecimento, mix, largura, tipo, pré-delay.
        for (i, v) in [s.p(5), 35.0, s.p(0), 100.0, s.p(4), s.p(6)].into_iter().enumerate() {
            self.rev.1.params[i].set(v);
        }
        // Delay: tempo, repetições, nível, timbre, ping-pong.
        for (i, v) in [s.p(2), s.p(7), s.p(1), 6000.0, s.p(10)].into_iter().enumerate() {
            self.echo.1.params[i].set(v);
        }
        let mut wet = [[0.0f32; MAX_BLOCK]; 2];
        for p in [&mut self.rev.0, &mut self.echo.0] {
            let (mut a, mut b) = ([0.0f32; MAX_BLOCK], [0.0f32; MAX_BLOCK]);
            a[..n].copy_from_slice(&l[..n]);
            b[..n].copy_from_slice(&r[..n]);
            let mut st = *stereo;
            p.process(&mut a[..n], &mut b[..n], &mut st);
            // Os dois somam o efeito ao som original: tirando ele sobra só o efeito.
            for i in 0..n {
                wet[0][i] += a[i] - l[i];
                wet[1][i] += b[i] - r[i];
            }
        }
        for (c, bank) in self.f.iter_mut().enumerate() {
            bank[0].set(self.sr, s.p(8), 0.707, 0.0);
            bank[1].set(self.sr, s.p(9), 0.707, 0.0);
            for v in wet[c][..n].iter_mut() {
                let x = bank[0].tick(*v);
                *v = bank[1].tick(x);
            }
        }
        // Até 12 dB de recuo com voz no nível de trabalho.
        let depth = s.p(3) * 0.01 * 0.75;
        let coef = |ms: f32| (-1.0 / (ms * 0.001 * self.sr)).exp();
        let (att, rel, down, up) = (coef(3.0), coef(60.0), coef(25.0), coef(120.0));
        for i in 0..n {
            let a = l[i].abs().max(r[i].abs());
            self.env = a + (self.env - a) * if a > self.env { att } else { rel };
            let want = 1.0 - depth * (self.env / 0.08).min(1.0);
            self.duck = want + (self.duck - want) * if want < self.duck { down } else { up };
            l[i] += wet[0][i] * self.duck;
            r[i] += wet[1][i] * self.duck;
        }
        *stereo = true;
    }
    fn reset(&mut self) {
        self.rev.0.reset();
        self.echo.0.reset();
        self.f.iter_mut().flatten().for_each(|b| b.reset());
        self.env = 0.0;
        self.duck = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p: &mut dyn Processor, x: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        for c in x.chunks(256) {
            let (mut l, mut r) = (c.to_vec(), c.to_vec());
            let mut st = false;
            p.process(&mut l, &mut r, &mut st);
            out.extend(l);
        }
        out
    }
    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }
    fn sine(n: usize, a: f32) -> Vec<f32> {
        (0..n).map(|i| a * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 48000.0).sin()).collect()
    }

    #[test]
    fn saturacao_esquenta_sem_mudar_o_volume() {
        let x = sine(48000, 0.2);
        for ty in [0.0, 1.0] {
            for warm in [0.0, 50.0, 100.0] {
                let s = Arc::new(SlotShared::new(SATURATION, &[ty, warm, 100.0, 0.0], false));
                let y = run(&mut Saturation::new(48000.0, s), &x);
                let db = 20.0 * (rms(&y[24000..]) / rms(&x[24000..])).log10();
                assert!(db.abs() < 2.5, "tipo {ty}, calor {warm}: {db} dB");
                let mean = y[24000..].iter().sum::<f32>() / 24000.0;
                assert!(mean.abs() < 1e-3, "deslocamento {mean}");
            }
        }
    }

    #[test]
    fn ambiencia_recua_com_a_voz_e_volta_no_fim_da_frase() {
        let mut x = sine(48000, 0.2);
        x.extend(vec![0.0; 48000]);
        // Só o que o pedal acrescenta, no meio da frase e logo depois dela.
        let wet = |duck: f32| {
            let s = Arc::new(SlotShared::new(SPACE, &[40.0, 0.0, 300.0, duck], false));
            let y = run(&mut Space::new(48000.0, s), &x);
            let d: Vec<f32> = y.iter().zip(&x).map(|(a, b)| a - b).collect();
            (rms(&d[24000..48000]), rms(&d[57600..67200]))
        };
        let (a, b) = (wet(0.0), wet(100.0));
        assert!(b.0 < a.0 * 0.35, "recuo fraco: {} de {}", b.0, a.0);
        assert!(b.1 > a.1 * 0.6, "a cauda não voltou: {} de {}", b.1, a.1);
    }
}
