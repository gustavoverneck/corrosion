//! Descobre o tom da música enquanto se toca, para a afinação automática.
//!
//! Duas fontes: as notas cantadas (o próprio autotune conta quais foram) e o
//! instrumento que acompanha, analisado por espectro numa thread à parte.
//!
//! O que o autotune usa não é "o tom", e sim quais das 12 notas são aceitas.
//! Enquanto mais de um tom combina com o que se ouviu, valem as notas de todos
//! eles: na dúvida, não puxa para a nota errada.

use crate::params::AtomicF32;
use realfft::RealFftPlanner;
use rtrb::Consumer;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::Duration;

pub const ALL_NOTES: u32 = 0xFFF;
/// `KeyShared::src`: nenhum instrumento acompanhando.
pub const NO_SOURCE: i32 = -1;

/// Ponte entre o autotune, o motor, a thread de análise e a interface.
pub struct KeyShared {
    /// Segundos cantados em cada nota (só cresce; quem escreve é o autotune).
    voice: [AtomicF32; 12],
    /// Notas aceitas agora, um bit por nota (bit 0 = Dó).
    mask: AtomicU32,
    /// Tom encontrado: 0–11 maior, 12–23 menor, -1 = ainda não.
    key: AtomicI32,
    /// Segundo candidato, para mostrar a dúvida. -1 = nenhum.
    rival: AtomicI32,
    /// Quanto já se ouviu, de 0 a 1.
    progress: AtomicF32,
    /// Pede para recomeçar a análise.
    restart: AtomicBool,
    /// Alguém usa a detecção agora?
    pub active: AtomicBool,
    /// Cadeia que acompanha (0 = principal, senão o `id` do extra) e quantos
    /// semitons o som dela é deslocado por um pedal de afinação.
    pub src: AtomicI32,
    pub shift: AtomicI32,
}

impl KeyShared {
    pub const fn new() -> Self {
        Self {
            voice: [const { AtomicF32::new(0.0) }; 12],
            mask: AtomicU32::new(ALL_NOTES),
            key: AtomicI32::new(-1),
            rival: AtomicI32::new(-1),
            progress: AtomicF32::new(0.0),
            restart: AtomicBool::new(false),
            active: AtomicBool::new(false),
            src: AtomicI32::new(NO_SOURCE),
            shift: AtomicI32::new(0),
        }
    }

    /// Conta `secs` de voz na altura `midi`. Desafinado entre duas notas, divide.
    #[inline]
    pub fn sang(&self, midi: f32, secs: f32) {
        let lo = midi.floor();
        let t = midi - lo;
        // Perto de uma nota conta para ela só; no meio do caminho quase não conta.
        let w = |d: f32| (1.0 - 2.2 * d).max(0.0);
        for (n, w) in [(lo as i32, w(t)), (lo as i32 + 1, w(1.0 - t))] {
            if w > 0.0 {
                let c = &self.voice[n.rem_euclid(12) as usize];
                c.set(c.get() + w * secs);
            }
        }
    }

    #[inline]
    pub fn mask(&self) -> u32 {
        self.mask.load(Ordering::Relaxed)
    }
    pub fn key(&self) -> Option<Key> {
        Key::from_index(self.key.load(Ordering::Relaxed))
    }
    pub fn rival(&self) -> Option<Key> {
        Key::from_index(self.rival.load(Ordering::Relaxed))
    }
    pub fn progress(&self) -> f32 {
        self.progress.get()
    }
    pub fn restart(&self) {
        self.publish(&Verdict::default());
        self.restart.store(true, Ordering::Relaxed);
    }

    fn publish(&self, v: &Verdict) {
        self.mask.store(v.mask, Ordering::Relaxed);
        self.key.store(v.key.map_or(-1, |k| k.index()), Ordering::Relaxed);
        self.rival.store(v.rival.map_or(-1, |k| k.index()), Ordering::Relaxed);
        self.progress.set(v.progress);
    }
}

/// O detector do app (só existe um motor por processo).
pub static KEY: KeyShared = KeyShared::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// 0 = Dó.
    pub tonic: usize,
    pub minor: bool,
}

impl Key {
    fn from_index(i: i32) -> Option<Self> {
        (0..24).contains(&i).then_some(Self { tonic: i as usize % 12, minor: i >= 12 })
    }
    fn index(self) -> i32 {
        self.tonic as i32 + if self.minor { 12 } else { 0 }
    }
    /// Notas da escala (menor natural), um bit por nota.
    pub fn notes(self) -> u32 {
        let steps: [usize; 7] = if self.minor { [0, 2, 3, 5, 7, 8, 10] } else { [0, 2, 4, 5, 7, 9, 11] };
        steps.iter().fold(0, |m, s| m | 1 << ((s + self.tonic) % 12))
    }
}

/// Perfis de Albrecht e Shanahan (2013): quanto cada grau aparece na música.
const MAJOR: [f32; 12] = [0.238, 0.006, 0.111, 0.006, 0.137, 0.094, 0.016, 0.214, 0.009, 0.080, 0.008, 0.081];
const MINOR: [f32; 12] = [0.220, 0.006, 0.104, 0.123, 0.019, 0.103, 0.012, 0.214, 0.062, 0.022, 0.061, 0.052];

#[derive(Debug, Clone)]
struct Verdict {
    mask: u32,
    key: Option<Key>,
    rival: Option<Key>,
    progress: f32,
}

impl Default for Verdict {
    fn default() -> Self {
        Self { mask: ALL_NOTES, key: None, rival: None, progress: 0.0 }
    }
}

fn correlate(c: &[f32; 12], key: Key) -> f32 {
    let p = if key.minor { &MINOR } else { &MAJOR };
    let (mc, mp) = (c.iter().sum::<f32>() / 12.0, p.iter().sum::<f32>() / 12.0);
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 1e-12);
    for i in 0..12 {
        let (a, b) = (c[(i + key.tonic) % 12] - mc, p[i] - mp);
        xy += a * b;
        xx += a * a;
        yy += b * b;
    }
    if xx <= 0.0 { 0.0 } else { xy / (xx * yy).sqrt() }
}

/// Junta as duas fontes e decide.
struct Estimator {
    /// Segundos por nota: acompanhamento e voz.
    acc: [f32; 12],
    voice: [f32; 12],
    /// Escala em vigor e há quantos segundos outra vem ganhando dela.
    held: Option<(Key, f32)>,
}

/// Meia-vida da memória, em segundos de som: acompanha uma modulação sem se
/// distrair com um acorde emprestado.
const HALF_LIFE: f32 = 25.0;
/// Tons com nota a menos disso do melhor ainda são possíveis.
const DOUBT: f32 = 0.09;

impl Estimator {
    fn new() -> Self {
        Self { acc: [0.0; 12], voice: [0.0; 12], held: None }
    }

    fn add(to: &mut [f32; 12], c: &[f32; 12]) {
        let secs: f32 = c.iter().sum();
        let keep = 0.5f32.powf(secs / HALF_LIFE);
        for (t, v) in to.iter_mut().zip(c) {
            *t = *t * keep + v;
        }
    }

    fn decide(&mut self, dt: f32) -> Verdict {
        let (ta, tv) = (self.acc.iter().sum::<f32>(), self.voice.iter().sum::<f32>());
        let progress = (ta / 5.0 + tv / 4.0).min(1.0);
        if progress < 1.0 {
            return Verdict { progress, ..Default::default() };
        }
        // O instrumento é afinado e toca acordes: pesa mais que a voz.
        let (wa, wv) = ((ta / 10.0).min(1.0), 0.6 * (tv / 15.0).min(1.0));
        let mut c = [0.0f32; 12];
        for i in 0..12 {
            c[i] = wa * self.acc[i] / ta.max(1e-6) + wv * self.voice[i] / tv.max(1e-6);
        }
        // Uma nota por cima das outras (um baixo parado, uma nota longa) não
        // pode decidir sozinha.
        let sum: f32 = c.iter().sum();
        c.iter_mut().for_each(|v| *v = (*v / sum).min(0.25));

        // Relativos (Dó maior e Lá menor) têm as mesmas notas: contam juntos.
        let mut sets: Vec<(f32, Key)> = (0..12)
            .map(|t| {
                let (a, b) = (Key { tonic: t, minor: false }, Key { tonic: (t + 9) % 12, minor: true });
                let (ra, rb) = (correlate(&c, a), correlate(&c, b));
                // O que mais separa os tons é quanto soou fora da escala; o
                // perfil de graus desempata.
                let out: f32 = (0..12).filter(|i| a.notes() >> i & 1 == 0).map(|i| c[i]).sum::<f32>() / c.iter().sum::<f32>();
                let score = |r: f32| 0.3 * r + 0.7 * (1.0 - 3.5 * out);
                if ra >= rb { (score(ra), a) } else { (score(rb), b) }
            })
            .collect();
        sets.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (best, top) = sets[0];
        if best < 0.45 {
            // Não parece com tom nenhum (fala, ruído, muito cromatismo).
            self.held = None;
            return Verdict { progress, ..Default::default() };
        }
        let near: Vec<Key> = sets.iter().filter(|s| s.0 > best - DOUBT - 0.05 * (1.0 - wa)).map(|s| s.1).collect();
        // Depois de decidido, só muda se outro ganhar com folga por uns segundos.
        if let Some((k, lost)) = &mut self.held {
            if k.notes() == top.notes() {
                *k = top;
                *lost = 0.0;
            } else {
                *lost = if near.iter().any(|n| n.notes() == k.notes()) { 0.0 } else { *lost + dt };
                if *lost > 4.0 {
                    self.held = None;
                }
            }
        }
        if self.held.is_none() && near.len() == 1 {
            self.held = Some((top, 0.0));
        }
        let (mut mask, key, rival) = match self.held {
            Some((k, _)) => (k.notes(), Some(k), None),
            None => (near.iter().fold(0, |m, k| m | k.notes()), Some(top), near.get(1).copied()),
        };
        // Notas de fora da escala que o acompanhamento toca de verdade (o Sol#
        // de um Mi maior em Lá menor) também valem para a voz.
        if ta > 5.0 {
            for i in 0..12 {
                if self.acc[i] / ta > 0.045 {
                    mask |= 1 << i;
                }
            }
        }
        Verdict { mask, key, rival, progress }
    }
}

/// Espectro do acompanhamento → quanto cada nota soa.
struct Chroma {
    sr: f32,
    decim: usize,
    lp: [crate::dsp::biquad::Biquad; 2],
    phase: usize,
    hist: Vec<f32>,
    fresh: usize,
    win: Vec<f32>,
    fft: std::sync::Arc<dyn realfft::RealToComplex<f32>>,
}

const N: usize = 8192;

impl Chroma {
    fn new(sr: f32) -> Self {
        let decim = ((sr / 11_000.0).round() as usize).max(1);
        Self {
            sr: sr / decim as f32,
            decim,
            lp: [crate::dsp::biquad::Biquad::new(crate::dsp::biquad::FilterType::LowPass); 2],
            phase: 0,
            hist: vec![0.0; N],
            fresh: 0,
            win: (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect(),
            fft: RealFftPlanner::<f32>::new().plan_fft_forward(N),
        }
    }

    /// Devolve os segundos por nota de cada quadro completado (0,25 s cada).
    fn push(&mut self, x: impl Iterator<Item = f32>, mut out: impl FnMut([f32; 12])) {
        let hop = (self.sr * 0.25) as usize;
        for v in x {
            for f in self.lp.iter_mut() {
                f.set(self.sr * self.decim as f32, 3500.0, 0.707, 0.0);
            }
            let v = self.lp[0].tick(v);
            let v = self.lp[1].tick(v);
            self.phase += 1;
            if self.phase < self.decim {
                continue;
            }
            self.phase = 0;
            self.hist.push(v);
            self.fresh += 1;
            if self.fresh >= hop {
                self.fresh = 0;
                self.hist.drain(..self.hist.len() - N);
                if let Some(mut c) = self.frame() {
                    c.iter_mut().for_each(|v| *v *= 0.25);
                    out(c);
                }
            }
        }
    }

    fn frame(&self) -> Option<[f32; 12]> {
        // Só conta enquanto soa: a cauda e o ruído de fundo não.
        let recent = &self.hist[N - (self.sr * 0.25) as usize..];
        if (recent.iter().map(|v| v * v).sum::<f32>() / recent.len() as f32).sqrt() < 0.002 {
            return None;
        }
        let mut x: Vec<f32> = self.hist.iter().zip(&self.win).map(|(a, w)| a * w).collect();
        let mut y = self.fft.make_output_vec();
        self.fft.process(&mut x, &mut y).ok()?;
        let m: Vec<f32> = y.iter().map(|c| c.norm()).collect();
        let hz = self.sr / N as f32;
        let (lo, hi) = ((38.0 / hz) as usize, ((1100.0 / hz) as usize).min(m.len() - 2));
        let top = m[lo..hi].iter().fold(0.0f32, |a, b| a.max(*b));
        let mut peaks: Vec<(f32, f32)> = Vec::new();
        for i in lo.max(1)..hi {
            if m[i] > m[i - 1] && m[i] >= m[i + 1] && m[i] > top * 0.03 {
                let (a, b, c) = (m[i - 1].max(1e-9).ln(), m[i].max(1e-9).ln(), m[i + 1].max(1e-9).ln());
                let d = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-6);
                let f = (i as f32 + d.clamp(-0.5, 0.5)) * hz;
                // Harmônico de uma nota mais grave: desconta (o 5º harmônico de
                // um Mi é Sol#, que não está no acorde de Mi menor).
                let expect: f32 = peaks
                    .iter()
                    .filter_map(|(g, amp)| {
                        let h = (f / g).round();
                        ((2.0..=8.0).contains(&h) && (f / (g * h) - 1.0).abs() < 0.012).then_some(amp * 0.9)
                    })
                    .fold(0.0, f32::max);
                let left = m[i] - expect;
                if left > top * 0.03 {
                    peaks.push((f, left));
                } else {
                    // Fica na lista só para explicar os harmônicos dela.
                    peaks.push((f, 0.0));
                }
            }
        }
        let mut c = [0.0f32; 12];
        for (f, a) in peaks.into_iter().filter(|p| p.1 > 0.0) {
            let midi = 69.0 + 12.0 * (f / 440.0).log2();
            let near = midi.round();
            let w = 1.0 - (2.0 * (midi - near).abs()).powi(2);
            c[(near as i32).rem_euclid(12) as usize] += w * a.sqrt();
        }
        let sum: f32 = c.iter().sum();
        (sum > 0.0).then(|| c.map(|v| v / sum))
    }
}

/// Lê as fontes de um `KeyShared` e publica a conclusão nele.
pub(crate) struct Listener {
    keys: &'static KeyShared,
    est: Estimator,
    last: [f32; 12],
}

impl Listener {
    pub(crate) fn new(keys: &'static KeyShared) -> Self {
        keys.publish(&Verdict::default());
        Self { keys, est: Estimator::new(), last: keys.voice.each_ref().map(|v| v.get()) }
    }

    pub(crate) fn tick(&mut self, dt: f32) {
        if self.keys.restart.swap(false, Ordering::Relaxed) {
            self.est = Estimator::new();
        }
        let voice = self.keys.voice.each_ref().map(|v| v.get());
        let delta: [f32; 12] = std::array::from_fn(|i| (voice[i] - self.last[i]).max(0.0));
        self.last = voice;
        Estimator::add(&mut self.est.voice, &delta);
        let v = self.est.decide(dt);
        self.keys.publish(&v);
    }
}

/// Inicia a análise. Termina sozinha quando o motor solta o outro lado da fila.
pub fn spawn(mut tap: Consumer<f32>, sr: u32) {
    let _ = std::thread::Builder::new().name("tom".into()).spawn(move || {
        let mut ch = Chroma::new(sr as f32);
        let mut me = Listener::new(&KEY);
        let mut src = KEY.src.load(Ordering::Relaxed);
        const TICK: f32 = 0.2;
        loop {
            std::thread::sleep(Duration::from_secs_f32(TICK));
            if tap.is_abandoned() {
                return;
            }
            // Trocou quem acompanha: esquece o anterior, mas não o que a voz disse.
            let now = KEY.src.load(Ordering::Relaxed);
            if now != src {
                src = now;
                ch = Chroma::new(sr as f32);
                me.est.acc = [0.0; 12];
            }
            let shift = KEY.shift.load(Ordering::Relaxed);
            let n = tap.slots();
            if let Ok(chunk) = tap.read_chunk(n) {
                ch.push(chunk.into_iter(), |c| {
                    let mut t = [0.0; 12];
                    for (i, v) in c.iter().enumerate() {
                        t[(i as i32 + shift).rem_euclid(12) as usize] = *v;
                    }
                    Estimator::add(&mut me.est.acc, &t);
                });
            }
            if KEY.active.load(Ordering::Relaxed) {
                me.tick(TICK);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn rnd(s: &mut u32) -> f32 {
        *s ^= *s << 13;
        *s ^= *s >> 17;
        *s ^= *s << 5;
        *s as f32 / u32::MAX as f32
    }

    /// Acordes dedilhados com harmônicos fortes, como uma guitarra limpa.
    fn guitar(chords: &[&[i32]], secs: f32, cents: f32) -> Vec<f32> {
        let mut x = Vec::new();
        for ch in chords {
            let base = x.len();
            x.resize(base + (secs * SR) as usize, 0.0f32);
            for (k, m) in ch.iter().enumerate() {
                let f = 440.0 * 2f32.powf((*m as f32 - 69.0 + cents / 100.0) / 12.0);
                for h in 1..=10 {
                    let (fh, a) = (f * h as f32, 0.09 / (h as f32).powf(0.9));
                    // Oscilador amortecido por recorrência (bem mais rápido que sin e exp).
                    let r = (-(0.9 + 0.35 * h as f32) / SR).exp();
                    let w = std::f32::consts::TAU * fh / SR;
                    let (c, mut y1, mut y2) = (2.0 * r * w.cos(), 0.0, -a * w.sin() / r);
                    for v in x[base + (k as f32 * 0.012 * SR) as usize..].iter_mut() {
                        let y = c * y1 - r * r * y2;
                        *v += y;
                        (y1, y2) = (y, y1);
                    }
                }
            }
        }
        x
    }

    fn triad(root: i32, minor: bool) -> Vec<i32> {
        let r = 40 + (root - 4).rem_euclid(12);
        vec![r, r + 7, r + 12, r + if minor { 15 } else { 16 }, r + 19]
    }

    fn hear(est: &mut Estimator, x: &[f32]) -> Verdict {
        let mut c = Chroma::new(SR);
        c.push(x.iter().copied(), |f| Estimator::add(&mut est.acc, &f));
        est.decide(0.2)
    }

    #[test]
    fn acha_o_tom_pelos_acordes() {
        // (graus em semitons, menor?) de progressões comuns.
        let major: [&[(i32, bool)]; 4] = [
            &[(0, false), (7, false), (9, true), (5, false)],
            &[(0, false), (9, true), (5, false), (7, false)],
            &[(2, true), (7, false), (0, false), (0, false)],
            &[(0, false), (5, false), (7, false), (0, false)],
        ];
        let minor: [&[(i32, bool)]; 3] = [
            &[(0, true), (8, false), (3, false), (10, false)],
            // Com o quinto grau maior: a sensível precisa ser aceita.
            &[(0, true), (5, true), (7, false), (0, true)],
            &[(0, true), (10, false), (8, false), (7, false)],
        ];
        let (mut decided, mut total) = (0, 0);
        for tonic in 0..12 {
            for (prog, is_minor) in major.iter().map(|p| (*p, false)).chain(minor.iter().map(|p| (*p, true))) {
                let ch: Vec<Vec<i32>> = prog.iter().chain(prog).map(|(d, m)| triad(tonic + d, *m)).collect();
                let refs: Vec<&[i32]> = ch.iter().map(|c| &c[..]).collect();
                let v = hear(&mut Estimator::new(), &guitar(&refs, 1.5, if tonic % 2 == 0 { 0.0 } else { 12.0 }));
                let want = Key { tonic: tonic as usize, minor: is_minor }.notes();
                let played = ch.iter().flatten().fold(0u32, |m, n| m | 1 << n.rem_euclid(12));
                println!("{tonic:2} menor={is_minor} {prog:?}: {:?} rival {:?} aceita {:012b} tocou {:012b}", v.key, v.rival, v.mask, played);
                assert_eq!(v.mask & played, played, "nota do acorde recusada em {tonic} {prog:?}");
                total += 1;
                if v.rival.is_none() && v.key.is_some() {
                    assert_eq!(v.key.unwrap().notes(), want, "tom errado em {tonic} {prog:?}");
                    decided += 1;
                }
            }
        }
        println!("decididos: {decided}/{total}");
        assert!(decided * 10 >= total * 8, "decidiu só {decided} de {total}");
    }

    /// Pouca música ouvida: a cada acorde e a cada nota, a faixa aceita tem de
    /// conter a escala da música em quase todos os momentos.
    #[test]
    fn no_comeco_prefere_a_duvida_ao_erro() {
        let progs: [&[(i32, bool)]; 6] = [
            &[(0, false), (7, false), (9, true), (5, false)],
            &[(9, true), (5, false), (0, false), (7, false)],
            &[(5, false), (7, false), (4, true), (9, true)],
            &[(2, true), (7, false), (0, false), (9, true)],
            &[(0, false), (4, true), (5, false), (7, false)],
            &[(5, false), (0, false), (7, false), (9, true)],
        ];
        let (mut bad, mut n, mut open) = (0, 0, 0);
        for tonic in 0..12 {
            let want = Key { tonic: tonic as usize, minor: false }.notes();
            for p in progs {
                let mut e = Estimator::new();
                let mut c = Chroma::new(SR);
                for (d, m) in p.iter().chain(p).chain(p) {
                    let ch = triad(tonic + d, *m);
                    c.push(guitar(&[&ch], 1.8, 0.0).into_iter(), |f| Estimator::add(&mut e.acc, &f));
                    let v = (0..9).map(|_| e.decide(0.2)).last().unwrap();
                    n += 1;
                    bad += (v.mask & want != want) as i32;
                    open += (v.mask == ALL_NOTES) as i32;
                }
            }
        }
        println!("acordes: {bad} erros e {open} abertos em {n}");
        let (mut vbad, mut vn, mut vopen) = (0, 0, 0);
        let mut seed = 99;
        for run in 0..240 {
            let tonic = run % 12;
            let want = Key { tonic: tonic as usize, minor: false }.notes();
            let mut e = Estimator::new();
            let k = KeyShared::new();
            let mut last = [0.0f32; 12];
            let deg = [0, 2, 4, 5, 7, 9, 11];
            let mut at = 0i32;
            for step in 0..60 {
                // Passeio por graus vizinhos, puxado para o acorde de tônica.
                at += [-1, 1, -2, 2, 1, -1, 0][(rnd(&mut seed) * 6.99) as usize];
                at = at.clamp(-3, 8);
                if step % 4 == 0 {
                    at = [0, 2, 4, 7][(rnd(&mut seed) * 3.99) as usize];
                }
                let n = 60 + tonic + deg[at.rem_euclid(7) as usize] + 12 * at.div_euclid(7);
                sing(&k, &[n], 0.5, 0.3, &mut seed);
                let now = k.voice.each_ref().map(|v| v.get());
                Estimator::add(&mut e.voice, &std::array::from_fn(|i| now[i] - last[i]));
                last = now;
                let v = e.decide(0.5);
                vn += 1;
                vbad += (v.mask & want != want) as i32;
                vopen += (v.mask == ALL_NOTES) as i32;
            }
        }
        println!("voz: {vbad} erros e {vopen} abertos em {vn}");
        assert!(bad * 100 <= n * 3, "acordes: {bad} erros em {n}");
        assert!(vbad * 100 <= vn * 3, "voz: {vbad} erros em {vn}");
    }

    /// Melodia cantada com vibrato e desafinação, contada como o autotune conta.
    fn sing(k: &KeyShared, notes: &[i32], secs: f32, off: f32, seed: &mut u32) {
        for n in notes {
            let err = (rnd(seed) - 0.5) * 2.0 * off;
            let hops = (secs * (0.5 + rnd(seed)) / 0.005) as usize;
            for i in 0..hops {
                let vib = 0.25 * (i as f32 * 0.005 * 34.0).sin();
                k.sang(*n as f32 + err + vib, 0.005);
            }
        }
    }

    #[test]
    fn so_com_a_voz_nunca_recusa_uma_nota_da_musica() {
        let mut seed = 7;
        let (mut narrowed, mut runs) = (0, 0);
        // Melodias em graus da escala maior.
        let tunes: [&[i32]; 3] = [
            &[0, 0, 7, 7, 9, 9, 7, 5, 5, 4, 4, 2, 2, 0],
            &[4, 4, 5, 7, 7, 5, 4, 2, 0, 0, 2, 4, 4, 2, 2, 11, 0],
            &[0, 2, 4, 7, 9, 7, 4, 2, 0, 9, 7, 4, 2, 0],
        ];
        for tonic in 0..12 {
            for tune in tunes {
                let k = KeyShared::new();
                let song: Vec<i32> = tune.iter().chain(tune).map(|d| 57 + tonic + d).collect();
                sing(&k, &song, 0.6, 0.3, &mut seed);
                let mut est = Estimator::new();
                Estimator::add(&mut est.voice, &k.voice.each_ref().map(|v| v.get()));
                let v = est.decide(0.2);
                let used = song.iter().fold(0u32, |m, n| m | 1 << n.rem_euclid(12));
                println!("{tonic:2} {:?} rival {:?} aceita {:012b} cantou {:012b}", v.key, v.rival, v.mask, used);
                assert_eq!(v.mask & used, used, "recusou nota de {tonic} {tune:?}");
                runs += 1;
                narrowed += (v.mask.count_ones() < 12) as i32;
            }
        }
        assert!(narrowed * 10 >= runs * 9, "ajudou em {narrowed} de {runs}");
    }

    #[test]
    fn sem_tom_claro_aceita_tudo_e_muda_quando_a_musica_muda() {
        let mut e = Estimator::new();
        assert_eq!(e.decide(0.2).mask, ALL_NOTES);
        Estimator::add(&mut e.voice, &[1.0; 12]);
        assert_eq!(e.decide(0.2).mask, ALL_NOTES, "cromático");
        // Dó maior por 20 s, depois Mi maior.
        let part = |k: Key| -> [f32; 12] { std::array::from_fn(|i| MAJOR[(i + 12 - k.tonic) % 12] * 0.2) };
        let mut e = Estimator::new();
        let (c, mi) = (Key { tonic: 0, minor: false }, Key { tonic: 4, minor: false });
        for _ in 0..100 {
            Estimator::add(&mut e.acc, &part(c));
            e.decide(0.2);
        }
        assert_eq!(e.decide(0.2).key, Some(c));
        let mut secs = 0.0;
        while e.decide(0.2).key != Some(mi) && secs < 90.0 {
            Estimator::add(&mut e.acc, &part(mi));
            secs += 0.2;
        }
        println!("mudou em {secs:.0} s");
        assert!((4.0..45.0).contains(&secs), "mudou em {secs} s");
    }
}
