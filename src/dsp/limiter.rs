//! Limitador de picos com antecipação.
//!
//! O som sai 0,5 ms atrasado, tempo para o ganho descer em curva até o pico. Um
//! limitador sem antecipação corta o topo da onda de uma vez: cada corte tem
//! uma quina, e cada quina é um estalinho em todas as frequências. Com o som
//! alto são dezenas por segundo, e soam como um ruído por cima da guitarra.

/// Antecipação (ms). Medido com guitarra real: com menos que isto as quinas
/// voltam a aparecer; com mais, nada melhora.
pub const LOOK_MS: f32 = 0.5;
/// Teto da saída: -1 dBFS.
pub const CEIL: f32 = 0.891;

pub struct Limiter {
    ceil: f32,
    delay: Vec<[f32; 2]>,
    /// Duas médias móveis em sequência: a descida não tem degrau nem quina.
    avg: [Vec<f32>; 2],
    sum: [f64; 2],
    i: usize,
    k: usize,
    /// Ganho pedido pelos picos, antes de suavizar.
    g: f32,
    /// Segura o ganho entre um ciclo e outro das notas graves.
    hold: usize,
    hold_len: usize,
    rel: f32,
}

impl Limiter {
    pub fn new(sr: f32, ceil: f32) -> Self {
        let half = ((sr * LOOK_MS * 0.0005).round() as usize).max(4);
        Self {
            ceil,
            delay: vec![[0.0; 2]; 2 * half],
            avg: [vec![1.0; half], vec![1.0; half]],
            sum: [half as f64; 2],
            i: 0,
            k: 0,
            g: 1.0,
            hold: 0,
            hold_len: 2 * half + (0.010 * sr) as usize,
            rel: crate::dsp::time_coef(150.0, sr),
        }
    }

    /// Atraso do limitador em amostras (para alinhar gravação direta e processada).
    pub fn latency(&self) -> usize {
        self.delay.len()
    }

    /// Zera o buffer e o estado de ganho (ao começar uma nova gravação).
    pub fn reset(&mut self) {
        self.delay.fill([0.0; 2]);
        for (buf, sum) in self.avg.iter_mut().zip(self.sum.iter_mut()) {
            buf.fill(1.0);
            *sum = buf.len() as f64;
        }
        self.i = 0;
        self.k = 0;
        self.g = 1.0;
        self.hold = 0;
    }

    /// Devolve o par de amostras limitado e o ganho aplicado.
    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32, f32) {
        // Um plugin com defeito (NaN, infinito) vira silêncio.
        let x = if l.is_finite() && r.is_finite() { [l, r] } else { [0.0; 2] };
        let pk = x[0].abs().max(x[1].abs());
        let need = if pk > self.ceil { self.ceil / pk } else { 1.0 };
        if need <= self.g {
            self.g = need;
            self.hold = self.hold_len;
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.g = need + (self.g - need) * self.rel;
        }
        let mut v = self.g;
        for (buf, sum) in self.avg.iter_mut().zip(self.sum.iter_mut()) {
            *sum += v as f64 - buf[self.k] as f64;
            buf[self.k] = v;
            v = (*sum / buf.len() as f64) as f32;
        }
        self.k = (self.k + 1) % self.avg[0].len();
        let y = std::mem::replace(&mut self.delay[self.i], x);
        self.i = (self.i + 1) % self.delay.len();
        let c = self.ceil;
        ((y[0] * v).clamp(-c, c), (y[1] * v).clamp(-c, c), v)
    }

    /// Limita um bloco no lugar e devolve o menor ganho usado.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) -> f32 {
        let mut low = 1.0f32;
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let (x, y, g) = self.tick(*a, *b);
            (*a, *b) = (x, y);
            low = low.min(g);
        }
        low
    }
}

/// Avisa quando o limitador trabalha demais por tempo demais: aí o certo é
/// baixar o volume, porque segurar tanto achata o som.
#[derive(Default)]
pub struct Overload {
    secs: f32,
    db: f32,
}

impl Overload {
    /// `db` = quanto está segurando. Devolve quanto baixar, uma vez por episódio.
    pub fn feed(&mut self, db: f32, dt: f32) -> Option<f32> {
        if db > 2.5 {
            self.secs += dt;
            self.db = self.db.max(db);
        } else {
            self.secs = (self.secs - dt * 0.3).max(0.0);
        }
        if self.secs < 3.0 {
            return None;
        }
        self.secs = 0.0;
        Some(std::mem::take(&mut self.db).ceil().min(18.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::biquad::{Biquad, FilterType};

    /// Um acorde grave com volume `db` acima do teto.
    fn chord(db: f32) -> Vec<f32> {
        let a = CEIL * 10f32.powf(db / 20.0) / 3.0;
        (0..96_000)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                [110.0, 164.8, 277.2].iter().map(|f| a * (std::f32::consts::TAU * f * t).sin()).sum()
            })
            .collect()
    }

    /// Pico acima de 7 kHz (dB): o acorde não tem nada lá, só os estalos têm.
    fn clicks(x: &[f32]) -> f32 {
        let mut f = [Biquad::new(FilterType::HighPass); 3];
        f.iter_mut().for_each(|b| b.set(48_000.0, 7_000.0, 0.707, 0.0));
        let y: Vec<f32> = x.iter().map(|v| f.iter_mut().fold(*v, |v, b| b.tick(v))).collect();
        20.0 * (y[4_800..].iter().fold(0.0f32, |a, b| a.max(b.abs())) + 1e-9).log10()
    }

    #[test]
    fn segura_o_pico_sem_estalar() {
        for db in [2.0, 4.0, 8.0, 14.0] {
            let x = chord(db);
            let mut lim = Limiter::new(48_000.0, CEIL);
            let (mut l, mut r) = (x.clone(), x.clone());
            lim.process(&mut l, &mut r);
            assert!(l.iter().all(|v| v.abs() <= CEIL));
            // O limitador antigo: ganho imediato, release de 80 ms.
            let (mut g, rel) = (1.0f32, crate::dsp::time_coef(80.0, 48_000.0));
            let old: Vec<f32> = x
                .iter()
                .map(|v| {
                    let need = (CEIL / v.abs().max(1e-9)).min(1.0);
                    g = if need < g { need } else { need + (g - need) * rel };
                    v * g
                })
                .collect();
            let (a, b) = (clicks(&old), clicks(&l));
            println!("{db} dB acima: antes {a:.0} dB, agora {b:.0} dB");
            assert!(b < -70.0 && b < a - 20.0, "{db} dB: {a} → {b}");
        }
    }

    #[test]
    fn abaixo_do_teto_so_atrasa() {
        let x = chord(-3.0);
        let mut lim = Limiter::new(48_000.0, CEIL);
        let (mut l, mut r) = (x.clone(), x.clone());
        assert!((lim.process(&mut l, &mut r) - 1.0).abs() < 1e-6);
        for i in 24..x.len() {
            assert!((l[i] - x[i - 24]).abs() < 1e-5);
        }
    }

    #[test]
    fn nan_nao_fica_preso() {
        let mut lim = Limiter::new(48_000.0, CEIL);
        lim.tick(f32::NAN, 0.0);
        lim.tick(f32::INFINITY, 0.1);
        let out: Vec<_> = (0..5_000).map(|_| lim.tick(0.5, 0.5)).collect();
        assert!(out.iter().all(|o| o.0.is_finite()) && (out[4_999].0 - 0.5).abs() < 1e-4);
    }

    #[test]
    fn so_avisa_quando_e_demais() {
        let mut o = Overload::default();
        assert!((0..300).all(|_| o.feed(1.0, 0.033).is_none()));
        let hit: Vec<f32> = (0..100).filter_map(|_| o.feed(4.2, 0.033)).collect();
        assert_eq!(hit, [5.0]);
    }
}
