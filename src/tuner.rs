//! Afinador cromático (algoritmo YIN). Roda na thread da interface.

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub struct Tuner {
    sr: f32,
    decim: usize,
    hist: Vec<f32>,
    work: Vec<f32>,
    diff: Vec<f32>,
    pub reading: Option<Reading>,
    smooth_hz: f32,
    /// Lá de referência (Hz).
    pub ref_hz: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Reading {
    pub hz: f32,
    pub note: usize,
    pub octave: i32,
    pub cents: f32,
}

impl Reading {
    /// Nota escrita para um instrumento transpositor (ex.: +2 para sax tenor em Si♭).
    /// Número MIDI da nota mais próxima.
    pub fn midi(&self) -> i32 {
        (self.octave + 1) * 12 + self.note as i32
    }
    pub fn transposed(&self, semis: i32) -> String {
        let midi = (self.octave + 1) * 12 + self.note as i32 + semis;
        format!("{}{}", NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
    }
}

const WINDOW: usize = 2048;
const MIN_HZ: f32 = 28.0; // Si grave do baixo de 5 cordas: 30,9 Hz
const MAX_HZ: f32 = 1200.0;

impl Tuner {
    pub fn new(sr: f32) -> Self {
        let decim = ((sr / 24000.0).round() as usize).max(1);
        Self { sr, decim, hist: Vec::with_capacity(WINDOW * decim * 2), work: vec![0.0; WINDOW], diff: Vec::new(), reading: None, smooth_hz: 0.0, ref_hz: 440.0 }
    }

    pub fn push(&mut self, samples: impl IntoIterator<Item = f32>) {
        self.hist.extend(samples);
        let keep = WINDOW * self.decim;
        if self.hist.len() > keep {
            let cut = self.hist.len() - keep;
            self.hist.drain(..cut);
        }
    }

    pub fn analyze(&mut self) {
        let need = WINDOW * self.decim;
        if self.hist.len() < need {
            return;
        }
        // Decimação por média (passa-baixas simples) até ~24 kHz.
        for (i, w) in self.work.iter_mut().enumerate() {
            let s = &self.hist[i * self.decim..(i + 1) * self.decim];
            *w = s.iter().sum::<f32>() / self.decim as f32;
        }
        let rms = (self.work.iter().map(|x| x * x).sum::<f32>() / WINDOW as f32).sqrt();
        if rms < 0.003 {
            self.reading = None;
            return;
        }
        let srd = self.sr / self.decim as f32;
        if let Some(hz) = yin(&self.work, srd, &mut self.diff) {
            // Suaviza leituras próximas; salta direto em mudanças grandes.
            if self.smooth_hz > 0.0 && (hz / self.smooth_hz - 1.0).abs() < 0.03 {
                self.smooth_hz += (hz - self.smooth_hz) * 0.35;
            } else {
                self.smooth_hz = hz;
            }
            self.reading = Some(to_reading(self.smooth_hz, self.ref_hz));
        }
    }
}

fn to_reading(hz: f32, ref_hz: f32) -> Reading {
    let midi = 69.0 + 12.0 * (hz / ref_hz).log2();
    let nearest = midi.round();
    let cents = (midi - nearest) * 100.0;
    let n = nearest as i32;
    Reading { hz, note: n.rem_euclid(12) as usize, octave: n.div_euclid(12) - 1, cents }
}

/// YIN: diferença quadrática média normalizada + limiar absoluto + interpolação parabólica.
pub fn yin(x: &[f32], sr: f32, d: &mut Vec<f32>) -> Option<f32> {
    yin_range(x, sr, d, MIN_HZ, MAX_HZ)
}

/// YIN numa faixa de frequências escolhida. `d` deve ter capacidade para
/// `sr / min_hz + 1` valores, senão aloca (evite na thread de áudio).
pub fn yin_range(x: &[f32], sr: f32, d: &mut Vec<f32>, min_hz: f32, max_hz: f32) -> Option<f32> {
    let tau_min = (sr / max_hz) as usize;
    let tau_max = ((sr / min_hz) as usize).min(x.len() / 2);
    let len = x.len() - tau_max;
    d.clear();
    d.resize(tau_max + 1, 0.0);
    for tau in 1..=tau_max {
        let mut s = 0.0f32;
        for j in 0..len {
            let v = x[j] - x[j + tau];
            s += v * v;
        }
        d[tau] = s;
    }
    // Normalização pela média acumulada.
    d[0] = 1.0;
    let mut run = 0.0;
    for tau in 1..=tau_max {
        run += d[tau];
        d[tau] = if run > 0.0 { d[tau] * tau as f32 / run } else { 1.0 };
    }
    let mut tau = tau_min.max(2);
    let mut found = None;
    while tau < tau_max {
        if d[tau] < 0.15 {
            while tau + 1 < tau_max && d[tau + 1] < d[tau] {
                tau += 1;
            }
            found = Some(tau);
            break;
        }
        tau += 1;
    }
    let t = found?;
    let (a, b, c) = (d[t - 1], d[t], d[t + 1]);
    let den = a - 2.0 * b + c;
    let shift = if den.abs() > 1e-12 { 0.5 * (a - c) / den } else { 0.0 };
    Some(sr / (t as f32 + shift))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_guitar_strings() {
        for &f in &[82.41f32, 110.0, 146.83, 196.0, 246.94, 329.63] {
            let sr = 48000.0;
            let mut t = Tuner::new(sr);
            // Corda com harmônicos.
            t.push((0..8192).map(|i| {
                let ph = 2.0 * std::f32::consts::PI * f * i as f32 / sr;
                0.3 * ph.sin() + 0.2 * (2.0 * ph).sin() + 0.1 * (3.0 * ph).sin()
            }));
            t.analyze();
            let r = t.reading.expect("sem leitura");
            assert!(r.cents.abs() < 3.0, "{f} Hz → {:.2} Hz ({:+.1} cents)", r.hz, r.cents);
        }
    }
}
