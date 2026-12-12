//! Reamostragem offline (sinc com janela). Usada só para adaptar IRs à taxa da
//! placa de som — roda na carga do arquivo, fora da thread de áudio.

use std::f64::consts::PI;

pub fn resample(input: &[f32], from_sr: f64, to_sr: f64) -> Vec<f32> {
    if (from_sr - to_sr).abs() < 0.5 || input.is_empty() {
        return input.to_vec();
    }
    const HALF: i64 = 32; // meia largura do kernel, em amostras de entrada
    let ratio = to_sr / from_sr;
    let cutoff = ratio.min(1.0) * 0.97; // fração de Nyquist, com folga anti-aliasing
    let out_len = ((input.len() as f64) * ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    let half = (HALF as f64 / cutoff.min(1.0)).ceil() as i64;
    for n in 0..out_len {
        let t = n as f64 / ratio;
        let center = t.floor() as i64;
        let mut acc = 0.0f64;
        for k in (center - half + 1)..=(center + half) {
            if k < 0 || k as usize >= input.len() {
                continue;
            }
            let x = t - k as f64;
            let arg = x * cutoff;
            let sinc = if arg.abs() < 1e-9 { 1.0 } else { (PI * arg).sin() / (PI * arg) };
            // Janela de Blackman sobre [-half, half]
            let w = 0.42 + 0.5 * (PI * x / half as f64).cos() + 0.08 * (2.0 * PI * x / half as f64).cos();
            if x.abs() <= half as f64 {
                acc += input[k as usize] as f64 * sinc * w * cutoff;
            }
        }
        out.push(acc as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_dc_level() {
        let x = vec![1.0f32; 4000];
        let y = resample(&x, 44100.0, 48000.0);
        let mid = y[y.len() / 2];
        assert!((mid - 1.0).abs() < 0.01, "dc = {mid}");
        assert!((y.len() as i64 - 4354).abs() <= 1);
    }
}
