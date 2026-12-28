//! Filtros biquad (fórmulas do "Audio EQ Cookbook" de R. Bristow-Johnson),
//! forma direta transposta II.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterType {
    LowPass,
    HighPass,
    Peak,
    LowShelf,
    HighShelf,
    /// Corte estreito e profundo numa frequência (remove um tom).
    Notch,
}

#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
    // Últimos parâmetros, para só recalcular quando mudarem.
    last: (f32, f32, f32),
    ty: FilterType,
}

impl Biquad {
    pub fn new(ty: FilterType) -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, z1: 0.0, z2: 0.0, last: (f32::NAN, 0.0, 0.0), ty }
    }

    /// Atualiza coeficientes (barato se nada mudou).
    pub fn set(&mut self, sr: f32, freq: f32, q: f32, gain_db: f32) {
        if self.last == (freq, q, gain_db) {
            return;
        }
        self.last = (freq, q, gain_db);
        let f = freq.clamp(10.0, sr * 0.49);
        let w0 = 2.0 * PI * f / sr;
        let (sw, cw) = w0.sin_cos();
        let q = q.max(0.05);
        let alpha = sw / (2.0 * q);
        let a = 10f32.powf(gain_db / 40.0);
        let (b0, b1, b2, a0, a1, a2) = match self.ty {
            FilterType::LowPass => ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
            FilterType::HighPass => ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
            FilterType::Notch => (1.0, -2.0 * cw, 1.0, 1.0 + alpha, -2.0 * cw, 1.0 - alpha),
            FilterType::Peak => (1.0 + alpha * a, -2.0 * cw, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cw, 1.0 - alpha / a),
            FilterType::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cw + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                    a * ((a + 1.0) - (a - 1.0) * cw - s),
                    (a + 1.0) + (a - 1.0) * cw + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                    (a + 1.0) + (a - 1.0) * cw - s,
                )
            }
            FilterType::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cw + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                    a * ((a + 1.0) + (a - 1.0) * cw - s),
                    (a + 1.0) - (a - 1.0) * cw + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cw),
                    (a + 1.0) - (a - 1.0) * cw - s,
                )
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline(always)]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Filtro de um polo (passa-baixa), útil em realimentações.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnePoleLp {
    a: f32,
    z: f32,
}

impl OnePoleLp {
    pub fn set(&mut self, sr: f32, freq: f32) {
        self.a = (-2.0 * PI * freq.clamp(10.0, sr * 0.49) / sr).exp();
    }
    #[inline(always)]
    pub fn tick(&mut self, x: f32) -> f32 {
        self.z = x + self.a * (self.z - x);
        self.z
    }
    pub fn reset(&mut self) {
        self.z = 0.0;
    }
}

/// Filtro de um polo (passa-alta), leve para acoplamento entre estágios e loops.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnePoleHp {
    lp: OnePoleLp,
}

impl OnePoleHp {
    pub fn set(&mut self, sr: f32, freq: f32) {
        self.lp.set(sr, freq);
    }
    #[inline(always)]
    pub fn tick(&mut self, x: f32) -> f32 {
        x - self.lp.tick(x)
    }
    pub fn reset(&mut self) {
        self.lp.reset();
    }
}
