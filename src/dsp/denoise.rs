//! Remoção de chiado tonal: apitos finos e constantes que a guitarra capta
//! (fonte do PC, placa de vídeo, monitor, carregador, rede elétrica).
//!
//! O ruído é aprendido com a guitarra ligada e parada: a análise acha os picos
//! estreitos que se destacam do resto do espectro e coloca um filtro de corte
//! bem estreito em cada um. Notas tocadas mudam o tempo todo e quase não são
//! afetadas: cada corte tem poucos hertz de largura.

use super::biquad::{Biquad, FilterType};
use realfft::RealFftPlanner;

/// Quantos tons dá para remover ao mesmo tempo.
pub const MAX_TONES: usize = 8;

/// Resultado da análise.
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    /// Frequências encontradas (Hz), da mais forte para a mais fraca.
    pub tones: Vec<f32>,
    /// Quanto cada tom passa do ruído em volta (dB).
    pub prominence: Vec<f32>,
    /// Nível médio do trecho (dBFS): alto demais = alguém estava tocando.
    pub level_db: f32,
}

/// Acha os tons estreitos e constantes no trecho `x` (mono, taxa `sr`).
pub fn find_tones(x: &[f32], sr: f32) -> Analysis {
    const N: usize = 8192;
    let mut out = Analysis { level_db: rms_db(x), ..Default::default() };
    if x.len() < N {
        return out;
    }
    // Espectro médio (Welch: janelas de Hann com 50% de sobreposição).
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
    let mut buf = fft.make_input_vec();
    let mut spec = fft.make_output_vec();
    let mut pow = vec![0.0f64; N / 2 + 1];
    let mut segs = 0;
    let mut start = 0;
    while start + N <= x.len() {
        for i in 0..N {
            buf[i] = x[start + i] * win[i];
        }
        if fft.process(&mut buf, &mut spec).is_ok() {
            for (p, c) in pow.iter_mut().zip(spec.iter()) {
                *p += c.norm_sqr() as f64;
            }
            segs += 1;
        }
        start += N / 2;
    }
    if segs == 0 {
        return out;
    }
    let db: Vec<f32> = pow.iter().map(|p| (10.0 * (p / segs as f64 + 1e-30).log10()) as f32).collect();
    let bin_hz = sr / N as f32;
    let lo = (40.0 / bin_hz).ceil() as usize;
    let hi = ((sr * 0.45).min(20_000.0) / bin_hz) as usize;
    let span = 48; // ±280 Hz a 48 kHz: o "fundo" em volta de cada ponto
    let mut found: Vec<(f32, f32)> = Vec::new();
    let mut window: Vec<f32> = Vec::with_capacity(2 * span + 1);
    for k in lo.max(3)..hi.min(db.len() - 4) {
        // Precisa ser máximo local.
        if !(db[k] >= db[k - 1] && db[k] >= db[k + 1] && db[k] >= db[k - 2] && db[k] >= db[k + 2]) {
            continue;
        }
        // Fundo = mediana da vizinhança, sem o próprio pico.
        window.clear();
        for j in k.saturating_sub(span)..(k + span + 1).min(db.len()) {
            if j + 3 < k || j > k + 3 {
                window.push(db[j]);
            }
        }
        window.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let floor = window[window.len() / 2];
        let prom = db[k] - floor;
        if prom < 12.0 {
            continue;
        }
        // Frequência refinada por interpolação parabólica.
        let (a, b, c) = (db[k - 1], db[k], db[k + 1]);
        let den = a - 2.0 * b + c;
        let off = if den.abs() > 1e-9 { 0.5 * (a - c) / den } else { 0.0 };
        found.push(((k as f32 + off.clamp(-0.5, 0.5)) * bin_hz, prom));
    }
    // Os mais salientes primeiro; descarta vizinhos do mesmo pico.
    found.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (f, p) in found {
        if out.tones.len() >= MAX_TONES {
            break;
        }
        if out.tones.iter().all(|&g| (g - f).abs() > (g * 0.01).max(3.0 * bin_hz)) {
            out.tones.push(f);
            out.prominence.push(p);
        }
    }
    out
}

fn rms_db(x: &[f32]) -> f32 {
    if x.is_empty() {
        return -120.0;
    }
    let e: f64 = x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64;
    (10.0 * (e + 1e-24).log10()) as f32
}

/// Largura do corte: estreita nos graves (para não comer notas), um pouco mais
/// larga nos agudos (o apito pode oscilar alguns hertz).
pub fn notch_q(freq: f32) -> f32 {
    let width = (freq / 80.0).clamp(4.0, 40.0);
    freq / width
}

/// Cadeia de cortes estreitos (roda na thread de áudio).
pub struct Notches {
    filters: [Biquad; MAX_TONES],
    count: usize,
}

impl Default for Notches {
    fn default() -> Self {
        Self { filters: [Biquad::new(FilterType::Notch); MAX_TONES], count: 0 }
    }
}

impl Notches {
    /// Ajusta os cortes; frequências fora da faixa são ignoradas.
    pub fn set(&mut self, sr: f32, freqs: &[f32]) {
        self.count = 0;
        for &f in freqs.iter().take(MAX_TONES) {
            if f > 20.0 && f < sr * 0.49 {
                let i = self.count;
                self.filters[i].reset();
                self.filters[i].set(sr, f, notch_q(f), 0.0);
                self.count += 1;
            }
        }
    }

    #[inline]
    pub fn process(&mut self, buf: &mut [f32]) {
        for f in self.filters[..self.count].iter_mut() {
            for s in buf.iter_mut() {
                *s = f.tick(*s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s as f32 / u32::MAX as f32 - 0.5) * 2e-3
            })
            .collect()
    }

    #[test]
    fn acha_apitos_no_meio_do_ruido() {
        let sr = 48_000.0;
        let mut x = noise(72_000, 7);
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f32 / sr;
            *v += 4e-4 * (2.0 * std::f32::consts::PI * 15_734.0 * t).sin(); // apito agudo
            *v += 2e-4 * (2.0 * std::f32::consts::PI * 180.0 * t).sin(); // zumbido da rede
        }
        let a = find_tones(&x, sr);
        assert!(a.tones.iter().any(|&f| (f - 15_734.0).abs() < 3.0), "{:?}", a.tones);
        assert!(a.tones.iter().any(|&f| (f - 180.0).abs() < 3.0), "{:?}", a.tones);
    }

    #[test]
    fn ruido_branco_nao_tem_tons() {
        let a = find_tones(&noise(72_000, 3), 48_000.0);
        assert!(a.tones.len() <= 1, "{:?}", a.tones);
    }

    #[test]
    fn corte_remove_o_apito_e_preserva_o_resto() {
        let sr = 48_000.0;
        let mut n = Notches::default();
        n.set(sr, &[15_734.0]);
        let tone = |f: f32| -> f32 {
            let mut x: Vec<f32> = (0..48_000).map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / sr).sin()).collect();
            let mut m = Notches::default();
            m.set(sr, &[15_734.0]);
            m.process(&mut x);
            let tail = &x[24_000..];
            (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32 * 2.0).sqrt()
        };
        assert!(tone(15_734.0) < 0.01, "apito ainda passa: {}", tone(15_734.0));
        assert!(tone(14_000.0) > 0.95, "atenuou longe do corte: {}", tone(14_000.0));
        assert!(tone(440.0) > 0.99);
        let _ = &mut n;
    }
}
