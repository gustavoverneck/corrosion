//! Tocar junto: instrumentos extras, cada um com a sua entrada (outra placa,
//! outro microfone), a sua pedaleira e o seu volume, somados ao principal.
//!
//! O instrumento principal continua no caminho de menor atraso. Cada extra tem
//! um relógio próprio, então a leitura da fila dele é reamostrada de leve,
//! mantendo guardado só o mínimo de som necessário para não faltar.

use crate::dsp::Smoothed;
use crate::engine::{build_input_any, dir_config, Slot, MAX_BLOCK};
use crate::params::{db_to_gain, AtomicF32};
use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Quantos extras cabem no motor (a capacidade é reservada antes).
pub const MAX_LAYERS: usize = 4;
const RING: usize = 32_768;

/// Controles e medições de um instrumento extra.
pub struct LayerCtl {
    pub gain_db: AtomicF32,
    pub level_db: AtomicF32,
    pub mute: AtomicBool,
    pub peak: AtomicF32,
    /// O dispositivo sumiu ou deu erro.
    pub lost: AtomicBool,
    /// Vezes em que faltou som na fila.
    pub underruns: AtomicU32,
}

impl Default for LayerCtl {
    fn default() -> Self {
        Self {
            gain_db: AtomicF32::new(0.0),
            level_db: AtomicF32::new(0.0),
            mute: AtomicBool::new(false),
            peak: AtomicF32::new(0.0),
            lost: AtomicBool::new(false),
            underruns: AtomicU32::new(0),
        }
    }
}

/// Quando chegou o último bloco da entrada e de que tamanho ele era.
#[derive(Default)]
pub struct Stamp {
    us: AtomicU64,
    block: AtomicU32,
}

fn now_us() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_micros() as u64
}

impl Stamp {
    /// Chamado pela entrada logo depois de pôr `frames` quadros na fila.
    pub(crate) fn mark(&self, frames: usize) {
        self.block.fetch_max(frames as u32, Ordering::Relaxed);
        self.us.store(now_us(), Ordering::Release);
    }
}

/// O que a leitura sabe da fila neste instante.
#[derive(Clone, Copy)]
struct Arrival {
    /// Segundos desde a chegada do último bloco.
    age: f32,
    /// Maior bloco já recebido, em amostras.
    block: f32,
    /// Um bloco chegou durante a medição: ela não vale.
    racy: bool,
}

/// Cadeia de pedais com o crossfade do som direto e por pedal (evita estalo no footswitch).
pub(crate) struct Chain {
    pub slots: Vec<Slot>,
    slot_mix: Vec<f32>,
    dry: [Vec<f32>; 2],
    slot_dry: [Vec<f32>; 2],
    /// 0 = com efeitos, 1 = som direto (anda em rampa de ~12 ms).
    mix: f32,
    step: f32,
    slot_step: f32,
}

impl Chain {
    pub fn new(slots: Vec<Slot>, sr: f32) -> Self {
        // Folga para inserir pedais sem alocar na thread de áudio.
        let cap = 128.max(slots.len());
        let mut v = Vec::with_capacity(cap);
        let mut sm = Vec::with_capacity(cap);
        for s in slots {
            sm.push(if s.shared.bypassed() { 0.0 } else { 1.0 });
            v.push(s);
        }
        Self {
            slots: v,
            slot_mix: sm,
            dry: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            slot_dry: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            mix: 0.0,
            step: 1.0 / (0.012 * sr),
            slot_step: 1.0 / (0.005 * sr),
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn insert(&mut self, i: usize, s: Slot) {
        let m = if s.shared.bypassed() { 0.0 } else { 1.0 };
        self.slots.insert(i, s);
        self.slot_mix.insert(i, m);
    }

    pub fn remove(&mut self, i: usize) -> Slot {
        self.slot_mix.remove(i);
        self.slots.remove(i)
    }

    pub fn move_slot(&mut self, from: usize, to: usize) {
        let s = self.slots.remove(from);
        let m = self.slot_mix.remove(from);
        self.slots.insert(to, s);
        self.slot_mix.insert(to, m);
    }

    /// Ao final `l` e `r` estão sempre em estéreo.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], mut stereo: bool, direct: bool) {
        let n = l.len();
        let want: f32 = if direct { 1.0 } else { 0.0 };
        if direct && self.mix >= 1.0 {
            // Som direto: a cadeia nem roda.
            if !stereo {
                r.copy_from_slice(l);
            }
            return;
        }
        let fading = self.mix > 0.0 || direct;
        if fading {
            self.dry[0][..n].copy_from_slice(l);
            self.dry[1][..n].copy_from_slice(if stereo { &*r } else { &*l });
        }
        for (slot, smix) in self.slots.iter_mut().zip(self.slot_mix.iter_mut()) {
            let active = !slot.shared.bypassed();
            if !active && *smix <= 0.0 {
                continue;
            }
            if active && *smix >= 1.0 {
                slot.proc.process(l, r, &mut stereo);
                continue;
            }
            // Transição suave (~5 ms) ao ligar/desligar um pedal individual.
            self.slot_dry[0][..n].copy_from_slice(l);
            let was_stereo = stereo;
            if was_stereo {
                self.slot_dry[1][..n].copy_from_slice(r);
            }
            slot.proc.process(l, r, &mut stereo);
            if stereo && !was_stereo {
                let [a, b] = &mut self.slot_dry;
                b[..n].copy_from_slice(&a[..n]);
            }
            let target = if active { 1.0 } else { 0.0 };
            for i in 0..n {
                *smix = if target > *smix { (*smix + self.slot_step).min(target) } else { (*smix - self.slot_step).max(target) };
                let m = *smix;
                l[i] = self.slot_dry[0][i] * (1.0 - m) + l[i] * m;
                if stereo {
                    r[i] = self.slot_dry[1][i] * (1.0 - m) + r[i] * m;
                }
            }
        }
        if !stereo {
            r.copy_from_slice(l);
        }
        if fading {
            // Crossfade entre o som com efeitos e o direto: troca sem estalo.
            for i in 0..n {
                self.mix = if want > self.mix { (self.mix + self.step).min(want) } else { (self.mix - self.step).max(want) };
                let m = self.mix;
                l[i] = l[i] * (1.0 - m) + self.dry[0][i] * m;
                r[i] = r[i] * (1.0 - m) + self.dry[1][i] * m;
            }
        }
    }
}

/// Lê a fila de um extra com o menor atraso que não falha.
///
/// Os blocos das duas placas escorregam um em relação ao outro, e a sobra na
/// fila pula um bloco inteiro quando se cruzam. Já a soma "sobra + idade do
/// último bloco" é contínua: a velocidade é acertada para mantê-la em um bloco
/// mais a margem, que é o mínimo para nunca faltar.
struct LowReader {
    base: f64,
    src: f32,
    margin: f32,
    hist: [f32; 4],
    phase: f64,
    state: State,
    speed: f64,
    /// Velocidade desejada (a atual chega nela aos poucos) e a diferença de
    /// relógio já aprendida.
    want: f64,
    drift: f64,
    /// Menor nível (sobra + idade) visto na janela atual e quanto falta para ela fechar.
    low: f32,
    window: f32,
    fade: f32,
    /// Último valor tocado: numa falta ele cai suave até zero, sem degrau.
    hold: f32,
}

#[derive(PartialEq, Clone, Copy)]
enum State {
    /// Esperando a fila encher. `true` = primeira vez, ainda vai medir em silêncio.
    Filling(bool),
    /// Consumindo em silêncio para medir o ritmo dos blocos.
    Measuring,
    Playing,
}

const WINDOW_S: f32 = 0.5;

impl LowReader {
    fn new(src: f32, dst: f32) -> Self {
        Self {
            base: src as f64 / dst as f64,
            src,
            margin: src * 0.0025,
            hist: [0.0; 4],
            phase: 0.0,
            state: State::Filling(true),
            speed: 1.0,
            want: 1.0,
            drift: 0.0,
            low: f32::MAX,
            window: WINDOW_S,
            fade: 0.0,
            hold: 0.0,
        }
    }

    fn skip(c: &mut Consumer<f32>, n: f32) {
        if n >= 1.0 {
            if let Ok(chunk) = c.read_chunk((n as usize).min(c.slots())) {
                chunk.commit_all();
            }
        }
    }

    /// Enche `out`; `pending` é quanto falta do bloco da placa, contando este
    /// pedaço. Devolve `true` se faltou som.
    fn read(&mut self, c: &mut Consumer<f32>, out: &mut [f32], pending: usize, at: Arrival) -> bool {
        let need = (pending.max(out.len()) as f64 * self.base) as f32 + 2.0;
        let mut level = c.slots() as f32 - need + at.age.min(0.1) * self.src;
        let target = at.block + self.margin;
        if let State::Filling(first) = self.state {
            if at.block > 0.0 && !at.racy && level >= target {
                self.state = if first { State::Measuring } else { State::Playing };
                self.want = 1.0 + self.drift;
                self.speed = self.want;
                self.low = f32::MAX;
                self.window = WINDOW_S;
                self.fade = 0.0;
            }
        }
        // O PC travou por instantes e acumulou atraso: joga fora o excesso.
        if !at.racy && level > target + self.src * 0.12 {
            Self::skip(c, level - target);
            level = target;
            self.fade = 0.0;
            self.low = f32::MAX;
            self.window = WINDOW_S;
        }
        if !matches!(self.state, State::Filling(_)) {
            if !at.racy {
                self.low = self.low.min(level);
            }
            self.window -= (out.len() as f64 * self.base) as f32 / self.src;
            if self.window <= 0.0 && self.low < f32::MAX {
                let extra = self.low - target;
                if self.state == State::Measuring {
                    // Ainda em silêncio: corrige de uma vez.
                    Self::skip(c, extra);
                    self.state = State::Playing;
                } else {
                    // Correções lentas e de no máximo 0,1% (menos de 2 cents): não se ouvem.
                    let k = (extra / (self.src * 8.0)) as f64;
                    self.drift = (self.drift + k * 0.06).clamp(-0.0006, 0.0006);
                    self.want = 1.0 + (self.drift + k).clamp(-0.001, 0.001);
                }
                self.low = f32::MAX;
                self.window = 1.0;
            }
        }
        self.speed += (self.want - self.speed) * 0.02;
        let ratio = self.base * self.speed;
        let playing = self.state == State::Playing;
        let mut short = false;
        for o in out.iter_mut() {
            self.hold *= 0.985;
            if matches!(self.state, State::Filling(_)) {
                *o = self.hold;
                continue;
            }
            self.phase += ratio;
            while self.phase >= 1.0 {
                self.phase -= 1.0;
                match c.pop() {
                    Ok(v) => {
                        self.hist.rotate_left(1);
                        self.hist[3] = v;
                    }
                    Err(_) => {
                        short = playing;
                        self.state = State::Filling(!playing);
                    }
                }
            }
            if matches!(self.state, State::Filling(_)) {
                if playing {
                    // Faltou: da próxima vez guarda um pouco mais.
                    self.margin = (self.margin + self.src * 0.0025).min(self.src * 0.04);
                }
                *o = self.hold;
                continue;
            }
            if !playing {
                *o = 0.0;
                continue;
            }
            self.fade = (self.fade + 1.0 / 480.0).min(1.0);
            // Interpolação cúbica (Catmull-Rom).
            let t = self.phase as f32;
            let [p0, p1, p2, p3] = self.hist;
            let v = p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)));
            // O resto da cauda de uma falta some enquanto o som volta.
            let v = v * self.fade + if self.fade < 1.0 { self.hold * (1.0 - self.fade) } else { 0.0 };
            self.hold = v;
            *o = v;
        }
        short
    }
}

/// Um instrumento extra dentro da thread de áudio.
pub struct Layer {
    pub id: u8,
    ctl: Arc<LayerCtl>,
    input: Input,
    rd: LowReader,
    pub(crate) chain: Chain,
    in_g: Smoothed,
    vol: [Smoothed; 2],
    l: Vec<f32>,
    r: Vec<f32>,
    /// Some no próximo bloco, em rampa.
    pub(crate) closing: bool,
}

impl Layer {
    pub fn new(id: u8, ctl: Arc<LayerCtl>, input: Input, sr: u32, slots: Vec<Slot>) -> Self {
        Self {
            id,
            in_g: Smoothed::new(db_to_gain(ctl.gain_db.get())),
            ctl,
            rd: LowReader::new(input.sr as f32, sr as f32),
            input,
            chain: Chain::new(slots, sr as f32),
            vol: [Smoothed::new(0.0); 2],
            l: vec![0.0; MAX_BLOCK],
            r: vec![0.0; MAX_BLOCK],
            closing: false,
        }
    }

    /// Processa um pedaço e soma em `l`/`r`.
    pub(crate) fn mix_into(&mut self, l: &mut [f32], r: &mut [f32], pending: usize, direct: bool, taps: [Option<&mut Producer<f32>>; 2]) {
        let n = l.len();
        let (a, b) = (&mut self.l[..n], &mut self.r[..n]);
        let st = &self.input.stamp;
        let t = st.us.load(Ordering::Acquire);
        let have = self.input.queue.slots();
        let racy = st.us.load(Ordering::Acquire) != t || self.input.queue.slots() != have;
        let at = Arrival { age: now_us().saturating_sub(t) as f32 * 1e-6, block: st.block.load(Ordering::Relaxed) as f32, racy };
        if self.rd.read(&mut self.input.queue, a, pending, at) {
            self.ctl.underruns.fetch_add(1, Ordering::Relaxed);
        }
        let peak = a.iter().fold(0.0f32, |p, x| p.max(x.abs()));
        self.ctl.peak.set(self.ctl.peak.get().max(peak));
        // Afinador e detector de tom ouvem o som limpo.
        for t in taps.into_iter().flatten() {
            for &x in a.iter() {
                let _ = t.push(x);
            }
        }
        self.in_g.apply(a, db_to_gain(self.ctl.gain_db.get()));
        self.chain.process(a, b, false, direct);
        let silent = self.closing || self.ctl.mute.load(Ordering::Relaxed);
        let g = if silent { 0.0 } else { db_to_gain(self.ctl.level_db.get()) };
        self.vol[0].apply(a, g);
        self.vol[1].apply(b, g);
        // Um plugin com defeito aqui não pode calar os outros instrumentos.
        if a.iter().chain(b.iter()).all(|x| x.is_finite()) {
            for i in 0..n {
                l[i] += a[i];
                r[i] += b[i];
            }
        }
    }
}

/// A fila de uma entrada aberta.
pub struct Input {
    queue: Consumer<f32>,
    stamp: Arc<Stamp>,
    pub sr: u32,
}

#[cfg(test)]
impl Input {
    /// Entrada de mentira: a função devolvida põe `n` amostras iguais na fila.
    pub(crate) fn fake(sr: u32) -> (impl FnMut(f32, usize), Self) {
        let (mut p, queue) = RingBuffer::<f32>::new(RING);
        let stamp = Arc::new(Stamp::default());
        let s = stamp.clone();
        let feed = move |v: f32, n: usize| {
            for _ in 0..n {
                let _ = p.push(v);
            }
            s.mark(n);
        };
        (feed, Self { queue, stamp, sr })
    }
}

/// Abre a entrada de um extra. Nome exato: não cai noutro microfone.
pub fn open_input(device: &str, channel: usize, ctl: &Arc<LayerCtl>) -> Result<(cpal::Stream, Input)> {
    let dev = cpal::default_host()
        .input_devices()?
        .find(|d| d.to_string() == device)
        .ok_or_else(|| anyhow!("a entrada '{device}' não foi encontrada"))?;
    let sr = dev.default_input_config().context("lendo a entrada")?.sample_rate();
    let c = dir_config(&dev, true, sr).ok_or_else(|| anyhow!("a entrada não aceita {sr} Hz"))?;
    let conf = cpal::StreamConfig { channels: c.channels, sample_rate: sr, buffer_size: cpal::BufferSize::Default };
    let ch = channel.min(c.channels.max(1) as usize - 1);
    let (prod, cons) = RingBuffer::<f32>::new(RING);
    let stamp = Arc::new(Stamp::default());
    ctl.lost.store(false, Ordering::Relaxed);
    let c2 = ctl.clone();
    let on_err = move |e: cpal::Error| match e.kind() {
        // Avisos: o som continua.
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged => {}
        _ => {
            eprintln!("erro na entrada de um instrumento extra: {e}");
            c2.lost.store(true, Ordering::Relaxed);
        }
    };
    let st = build_input_any(&dev, c.format, &conf, &[ch], prod, Some(stamp.clone()), on_err).context("abrindo a entrada")?;
    st.play().context("iniciando a entrada")?;
    Ok((st, Input { queue: cons, stamp, sr }))
}

/// Entradas disponíveis para os extras: nome e número de canais.
pub fn list_inputs() -> Vec<(String, u16)> {
    let Ok(devs) = cpal::default_host().input_devices() else { return Vec::new() };
    devs.map(|d| (d.to_string(), d.default_input_config().map(|c| c.channels()).unwrap_or(1))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A placa do extra entrega blocos de `wb` num relógio, o motor lê blocos
    /// de `rb` noutro. Devolve a saída, as faltas e o atraso médio na fila (s).
    fn run(src: f64, nominal: f32, wb: usize, rb: usize, secs: f64) -> (Vec<f32>, usize, f64) {
        let (mut p, mut c) = RingBuffer::<f32>::new(RING);
        let mut rd = LowReader::new(nominal, 48_000.0);
        let (mut wi, mut out, mut miss) = (0usize, Vec::new(), 0);
        let (mut sum, mut cnt) = (0.0, 0.0);
        let mut last = 0.0;
        while (out.len() as f64) < 48_000.0 * secs {
            let now = out.len() as f64 / 48_000.0;
            while ((wi + wb) as f64 / src) <= now {
                for _ in 0..wb {
                    let _ = p.push(0.5 * (2.0 * std::f64::consts::PI * 440.0 * wi as f64 / nominal as f64).sin() as f32);
                    wi += 1;
                }
                last = wi as f64 / src;
            }
            let at = Arrival { age: (now - last) as f32, block: if wi > 0 { wb as f32 } else { 0.0 }, racy: false };
            if now > secs / 2.0 {
                sum += c.slots() as f64 / src;
                cnt += 1.0;
            }
            let mut buf = vec![0.0; rb];
            let mut done = 0;
            while done < rb {
                let n = (rb - done).min(MAX_BLOCK);
                miss += rd.read(&mut c, &mut buf[done..done + n], rb - done, at) as usize;
                done += n;
            }
            out.extend(buf);
        }
        (out, miss, sum / cnt)
    }

    fn check(out: &[f32]) {
        let max = 0.5 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0 * 1.02;
        let tail = &out[48_000 * 2..];
        let worst = tail.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < max, "salto de {worst} (máximo {max})");
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        assert!((rms - 0.3535).abs() < 0.005, "nível {rms}");
    }

    #[test]
    fn dois_relogios_sem_estalo_e_com_pouco_atraso() {
        for off in [0.9998, 1.0, 1.0002] {
            let (out, miss, lat) = run(48_000.0 * off, 48_000.0, 480, 480, 60.0);
            check(&out);
            assert_eq!(miss, 0, "faltas com relógio {off}");
            // Um bloco de 10 ms da placa + um do motor + a margem.
            assert!(lat < 0.024, "atraso {lat}");
        }
    }

    #[test]
    fn taxas_e_blocos_diferentes() {
        for (src, nom, wb, rb) in [(44_100.0, 44_100.0, 441, 128), (48_000.0, 48_000.0, 480, 1024), (16_000.0, 16_000.0, 160, 480), (48_000.0, 48_000.0, 960, 64)] {
            let (out, miss, _) = run(src, nom, wb, rb, 40.0);
            assert!(miss <= 1, "{miss} faltas com blocos {wb}/{rb}");
            check(&out[48_000 * 10..]);
        }
    }

    #[test]
    fn falta_de_som_nao_tem_degrau_e_aumenta_a_margem() {
        let (mut p, mut c) = RingBuffer::<f32>::new(RING);
        let mut rd = LowReader::new(48_000.0, 48_000.0);
        let mut out = Vec::new();
        let before = rd.margin;
        let mut last = 0;
        for b in 0..400 {
            // 50 ms sem nada no meio.
            if !(200..205).contains(&b) {
                for _ in 0..480 {
                    let _ = p.push(0.5);
                }
                last = b;
            }
            let mut buf = [0.0; 480];
            let at = Arrival { age: (b - last) as f32 * 0.01, block: 480.0, racy: false };
            rd.read(&mut c, &mut buf, 480, at);
            out.extend(buf);
        }
        assert!(rd.margin > before);
        let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.02, "degrau de {worst}");
        assert!((out[out.len() - 1] - 0.5).abs() < 1e-3, "o som deveria ter voltado");
    }
}
