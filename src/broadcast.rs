//! Transmissão: uma segunda saída com o som do Corrosion, para chamadas e lives.
//!
//! O Windows não deixa um programa comum criar um dispositivo de áudio (isso
//! exige um driver assinado). Então o som vai para um cabo virtual já instalado
//! (VB-CABLE, VoiceMeeter) ou para qualquer outra saída, e o app da chamada usa
//! a outra ponta do cabo como microfone.
//!
//! A thread de áudio principal só copia o som final para uma fila; se esta
//! saída atrasar ou sumir, o som que o músico ouve não é afetado. Cada placa
//! tem o seu relógio, então a leitura da fila é reamostrada de leve para manter
//! o nível estável, sem cortes.

use crate::params::db_to_gain;
use crate::engine::{build_input_any, dir_config, Master};
use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use crate::apps::Feed;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Fila do motor para a transmissão, em amostras (estéreo): ~340 ms a 48 kHz.
pub const RING: usize = 32_768;
/// Quanto som fica guardado na fila (s). Numa chamada 30 ms não se notam, e a
/// folga aguenta blocos grandes dos dois lados.
const TARGET_S: f32 = 0.030;

/// Programas ao mesmo tempo na transmissão.
const MAX_APPS: usize = 24;

pub type Tap = Arc<Mutex<Consumer<f32>>>;

pub struct Devices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

pub fn list_devices() -> Result<Devices> {
    let h = cpal::default_host();
    Ok(Devices {
        inputs: h.input_devices()?.map(|d| d.to_string()).collect(),
        outputs: h.output_devices()?.map(|d| d.to_string()).collect(),
    })
}

/// Parece um cabo virtual (e não uma placa ou fone)?
pub fn is_virtual(name: &str) -> bool {
    let n = name.to_lowercase();
    ["vb-audio", "cable in", "voicemeeter", "virtual", "null output", "blackhole"].iter().any(|k| n.contains(k))
}

/// O melhor cabo para começar: o VB-CABLE novo tem também uma entrada de 16
/// canais, mas a comum é a que combina com o "CABLE Output" das chamadas.
pub fn best_cable(outputs: &[String]) -> Option<String> {
    let has = |n: &str, k: &str| n.to_lowercase().contains(k);
    let mut v: Vec<&String> = outputs.iter().filter(|n| is_virtual(n)).collect();
    v.sort_by_key(|n| if has(n, "cable input") { 0 } else if has(n, "16ch") { 2 } else { 1 });
    v.first().map(|n| n.to_string())
}

/// Lê uma fila de quadros de `CH` canais numa taxa ligeiramente ajustada,
/// para o nível da fila ficar perto do alvo.
struct Reader<const CH: usize> {
    base: f64,
    target: f32,
    level: f32,
    hist: [[f32; CH]; 4],
    phase: f64,
    primed: bool,
    /// Entrada suave ao começar ou voltar de uma falta.
    fade: f32,
}

impl<const CH: usize> Reader<CH> {
    fn new(src: f32, dst: f32) -> Self {
        let target = src * TARGET_S;
        Self { base: src as f64 / dst as f64, target, level: target, hist: [[0.0; CH]; 4], phase: 0.0, primed: false, fade: 0.0 }
    }

    /// Chamado uma vez por bloco: escolhe a velocidade de leitura.
    fn begin(&mut self, c: &mut Consumer<f32>, frames: usize) -> f64 {
        let need = (frames as f64 * self.base) as f32;
        // Blocos grandes do lado de cá pedem uma fila mais funda.
        let target = self.target.max(need * 2.0);
        let mut fill = (c.slots() / CH) as f32;
        if !self.primed && fill >= target {
            self.primed = true;
            self.fade = 0.0;
            self.level = target;
        }
        // Atraso acumulado demais (o PC travou por instantes): volta ao alvo.
        if fill > target * 4.0 {
            let drop = (fill - target) as usize * CH;
            if let Ok(chunk) = c.read_chunk(drop) {
                chunk.commit_all();
            }
            fill = target;
            self.level = target;
            self.fade = 0.0;
        }
        self.level += (fill - self.level) * 0.05;
        // No máximo 0,3%: inaudível como afinação.
        let k = ((self.level - target) / target * 0.01).clamp(-0.003, 0.003);
        self.base * (1.0 + k as f64)
    }

    #[inline]
    fn next(&mut self, c: &mut Consumer<f32>, ratio: f64) -> [f32; CH] {
        if !self.primed {
            return [0.0; CH];
        }
        self.phase += ratio;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            if c.slots() < CH {
                // Faltou som (o Corrosion foi desligado, por exemplo).
                self.primed = false;
                self.hist = [[0.0; CH]; 4];
                return [0.0; CH];
            }
            self.hist.rotate_left(1);
            for v in self.hist[3].iter_mut() {
                *v = c.pop().unwrap_or(0.0);
            }
        }
        self.fade = (self.fade + 1.0 / 480.0).min(1.0);
        // Interpolação cúbica (Catmull-Rom).
        let t = self.phase as f32;
        let [a, b, d, e] = &self.hist;
        std::array::from_fn(|i| {
            let (p0, p1, p2, p3) = (a[i], b[i], d[i], e[i]);
            let v = p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)));
            v * self.fade
        })
    }
}

/// Um programa do computador na mistura.
struct AppIn {
    feed: Feed,
    rd: Reader<2>,
    ratio: f64,
    gain: f32,
}

struct Mixer {
    /// Som do Corrosion; sem ele com o áudio desligado.
    tap: Option<Tap>,
    /// Programas que entram com a transmissão aberta.
    feeds: Consumer<Feed>,
    apps: Vec<AppIn>,
    sr: f32,
    master: Arc<Master>,
    main: Reader<2>,
    mic: Option<(Consumer<f32>, Reader<1>)>,
    gain: f32,
    mic_gain: f32,
}

impl Mixer {
    fn render(&mut self, frames: usize, mut write: impl FnMut(usize, f32, f32)) {
        crate::dsp::no_denormals();
        while self.apps.len() < self.apps.capacity() {
            let Ok(feed) = self.feeds.pop() else { break };
            self.apps.push(AppIn { feed, rd: Reader::new(crate::apps::APP_SR as f32, self.sr), ratio: 1.0, gain: 0.0 });
        }
        // Programa fechado ou tirado da transmissão.
        self.apps.retain(|a| !a.feed.queue.is_abandoned());
        for a in self.apps.iter_mut() {
            a.ratio = a.rd.begin(&mut a.feed.queue, frames);
        }
        // Só esta stream usa a fila; a trava nunca é disputada na prática.
        let mut tap = self.tap.as_ref().and_then(|t| t.try_lock().ok());
        let ratio = tap.as_mut().map(|t| self.main.begin(t, frames)).unwrap_or(1.0);
        let mic_ratio = self.mic.as_mut().map(|(c, r)| r.begin(c, frames)).unwrap_or(1.0);
        let s = &self.master.send;
        let (g, mg) = (db_to_gain(s.gain_db.get()), db_to_gain(s.mic_db.get()));
        let mut peak = 0.0f32;
        for i in 0..frames {
            self.gain += (g - self.gain) * 0.002;
            self.mic_gain += (mg - self.mic_gain) * 0.002;
            let [mut l, mut r] = tap.as_mut().map(|t| self.main.next(t, ratio)).unwrap_or_default();
            l *= self.gain;
            r *= self.gain;
            if let Some((c, rd)) = self.mic.as_mut() {
                let v = rd.next(c, mic_ratio)[0] * self.mic_gain;
                l += v;
                r += v;
            }
            for a in self.apps.iter_mut() {
                let [x, y] = a.rd.next(&mut a.feed.queue, a.ratio);
                a.gain += (db_to_gain(a.feed.ctl.gain_db.get()) - a.gain) * 0.002;
                l += x * a.gain;
                r += y * a.gain;
            }
            let (l, r) = (soft_clip(l), soft_clip(r));
            peak = peak.max(l.abs()).max(r.abs());
            write(i, l, r);
        }
        s.peak.set(s.peak.get().max(peak));
    }
}

/// Transparente até 0,8; daí em diante arredonda e nunca passa de 1.
#[inline]
fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if !x.is_finite() {
        0.0
    } else if a <= 0.8 {
        x
    } else {
        x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh())
    }
}

/// Transmissão aberta. Ao soltar, a saída (e o microfone) fecham.
pub struct Broadcast {
    _mic: Option<cpal::Stream>,
    _out: cpal::Stream,
    master: Arc<Master>,
    lost: Arc<AtomicBool>,
}

impl Broadcast {
    /// `main` é o som do Corrosion e a taxa do motor (`None` com ele desligado);
    /// `mic` é o nome do microfone de fala, se houver. Devolve também por onde
    /// entregar os programas capturados.
    pub fn open(device: &str, mic: Option<&str>, main: Option<(Tap, u32)>, master: Arc<Master>) -> Result<(Self, Producer<Feed>)> {
        let (tap, src_sr) = main.map_or((None, 48_000), |(t, sr)| (Some(t), sr));
        let host = cpal::default_host();
        // Nome exato, sem cair na saída padrão: o som não pode ir parar noutro lugar.
        let dev = host
            .output_devices()?
            .find(|d| d.to_string() == device)
            .ok_or_else(|| anyhow!("a saída '{device}' não foi encontrada"))?;
        let lost = Arc::new(AtomicBool::new(false));

        let (mic_stream, mic_in) = match mic {
            None => (None, None),
            Some(name) => {
                let d = host
                    .input_devices()?
                    .find(|d| d.to_string() == name)
                    .ok_or_else(|| anyhow!("o microfone '{name}' não foi encontrado"))?;
                let sr = d.default_input_config().context("lendo o microfone")?.sample_rate();
                let c = dir_config(&d, true, sr).ok_or_else(|| anyhow!("o microfone não aceita {sr} Hz"))?;
                let conf = StreamConfig { channels: c.channels, sample_rate: sr, buffer_size: cpal::BufferSize::Default };
                let (prod, cons) = RingBuffer::<f32>::new(RING / 2);
                let st = build_input_any(&d, c.format, &conf, &[0], prod, None, on_error(lost.clone())).context("abrindo o microfone")?;
                (Some(st), Some((cons, sr)))
            }
        };

        let sr = dev.default_output_config().context("lendo a saída")?.sample_rate();
        let c = dir_config(&dev, false, sr).ok_or_else(|| anyhow!("a saída não aceita {sr} Hz"))?;
        let conf = StreamConfig { channels: c.channels, sample_rate: sr, buffer_size: cpal::BufferSize::Default };
        // Joga fora o que sobrou de uma transmissão anterior.
        if let Some(mut t) = tap.as_ref().and_then(|t| t.lock().ok()) {
            let n = t.slots();
            if let Ok(chunk) = t.read_chunk(n) {
                chunk.commit_all();
            }
        }
        let (feed_in, feeds) = RingBuffer::<Feed>::new(MAX_APPS);
        let mixer = Mixer {
            tap,
            feeds,
            apps: Vec::with_capacity(MAX_APPS),
            sr: sr as f32,
            master: master.clone(),
            main: Reader::new(src_sr as f32, sr as f32),
            mic: mic_in.map(|(cons, msr)| (cons, Reader::new(msr as f32, sr as f32))),
            gain: 0.0,
            mic_gain: 0.0,
        };
        let err = on_error(lost.clone());
        let out = match c.format {
            SampleFormat::F32 => output::<f32>(&dev, &conf, mixer, err)?,
            SampleFormat::I16 => output::<i16>(&dev, &conf, mixer, err)?,
            SampleFormat::I32 => output::<i32>(&dev, &conf, mixer, err)?,
            SampleFormat::U16 => output::<u16>(&dev, &conf, mixer, err)?,
            SampleFormat::U8 => output::<u8>(&dev, &conf, mixer, err)?,
            SampleFormat::F64 => output::<f64>(&dev, &conf, mixer, err)?,
            other => bail!("formato de saída não suportado: {other:?}"),
        };
        if let Some(m) = &mic_stream {
            m.play().context("iniciando o microfone")?;
        }
        out.play().context("iniciando a saída")?;
        master.send.on.store(true, Ordering::Release);
        Ok((Self { _mic: mic_stream, _out: out, master, lost }, feed_in))
    }

    /// O dispositivo sumiu ou deu erro?
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }
}

impl Drop for Broadcast {
    fn drop(&mut self) {
        self.master.send.on.store(false, Ordering::Release);
    }
}

fn on_error(lost: Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + Clone + 'static {
    move |e: cpal::Error| match e.kind() {
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged => {}
        _ => {
            eprintln!("erro na transmissão: {e}");
            lost.store(true, Ordering::Relaxed);
        }
    }
}

fn output<T>(dev: &cpal::Device, conf: &StreamConfig, mut mixer: Mixer, on_err: impl FnMut(cpal::Error) + Send + 'static) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = conf.channels as usize;
    dev.build_output_stream::<T, _, _>(
        *conf,
        move |data: &mut [T], _| {
            mixer.render(data.len() / ch, |i, l, r| {
                let f = &mut data[i * ch..(i + 1) * ch];
                if ch == 1 {
                    f[0] = T::from_sample(0.5 * (l + r));
                } else {
                    f[0] = T::from_sample(l);
                    f[1] = T::from_sample(r);
                    f[2..].fill(T::EQUILIBRIUM);
                }
            });
        },
        on_err,
        None,
    )
    .context("abrindo a saída")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simula os dois relógios: o motor escreve em blocos numa taxa e a
    /// transmissão lê noutra, por `secs` segundos. Devolve a saída e os níveis.
    fn run(src: f64, dst: f64, wblock: usize, rblock: usize, secs: f64) -> (Vec<f32>, usize, usize) {
        let (mut p, mut c) = RingBuffer::<f32>::new(RING);
        // O leitor acha que as taxas são as nominais; o erro de relógio fica por conta dele.
        let mut rd = Reader::<2>::new(48_000.0, if dst > 46_000.0 { 48_000.0 } else { 44_100.0 });
        let (mut wi, mut out) = (0usize, Vec::new());
        let (mut lo, mut hi) = (usize::MAX, 0);
        while (out.len() as f64) < dst * secs {
            let now = (out.len() + rblock) as f64 / dst;
            while ((wi + wblock) as f64 / src) <= now {
                for _ in 0..wblock {
                    let v = 0.5 * (2.0 * std::f64::consts::PI * 440.0 * wi as f64 / 48_000.0).sin() as f32;
                    let _ = p.push(v);
                    let _ = p.push(v);
                    wi += 1;
                }
            }
            let ratio = rd.begin(&mut c, rblock);
            for _ in 0..rblock {
                out.push(rd.next(&mut c, ratio)[0]);
            }
            if out.len() as f64 > dst * 5.0 {
                lo = lo.min(c.slots() / 2);
                hi = hi.max(c.slots() / 2);
            }
        }
        (out, lo, hi)
    }

    fn check(out: &[f32], sr: f32) {
        // Uma senoide de 440 Hz e amplitude 0,5 nunca salta mais que isto entre amostras.
        let max_step = 0.5 * 2.0 * std::f32::consts::PI * 440.0 / sr * 1.02;
        let tail = &out[sr as usize..];
        let worst = tail.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < max_step, "salto de {worst} (máximo {max_step})");
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        assert!((rms - 0.3535).abs() < 0.005, "nível {rms}");
    }

    #[test]
    fn relogios_diferentes_nao_estalam() {
        // Placas 200 ppm fora uma da outra, nos dois sentidos.
        for off in [0.9998, 1.0002] {
            let (out, lo, hi) = run(48_000.0 * off, 48_000.0, 480, 480, 60.0);
            check(&out, 48_000.0);
            assert!(lo > 0 && hi < 6_000, "fila entre {lo} e {hi}");
        }
    }

    #[test]
    fn taxas_e_blocos_diferentes() {
        let (out, lo, _) = run(48_000.0, 44_100.0, 64, 1024, 30.0);
        check(&out, 44_100.0);
        assert!(lo > 0);
        let (out, lo, _) = run(48_000.0, 48_000.0, 480, 128, 30.0);
        check(&out, 48_000.0);
        assert!(lo > 0);
    }

    #[test]
    fn fila_vazia_vira_silencio_e_volta() {
        let (mut p, mut c) = RingBuffer::<f32>::new(RING);
        let mut rd = Reader::<1>::new(48_000.0, 48_000.0);
        let r = rd.begin(&mut c, 480);
        assert!((0..480).all(|_| rd.next(&mut c, r)[0] == 0.0));
        for _ in 0..4_000 {
            let _ = p.push(0.5);
        }
        let r = rd.begin(&mut c, 480);
        let v: Vec<f32> = (0..1_000).map(|_| rd.next(&mut c, r)[0]).collect();
        assert!(v[0].abs() < 0.01 && (v[999] - 0.5).abs() < 1e-3);
    }

    /// Programas entram, têm o próprio volume e saem, com ou sem o Corrosion.
    #[test]
    fn programas_entram_na_mistura() {
        let (mut add, feeds) = RingBuffer::<Feed>::new(4);
        let mut m = Mixer {
            tap: None,
            feeds,
            apps: Vec::with_capacity(4),
            sr: 48_000.0,
            master: Arc::new(Master::new(0.0, 0.0)),
            main: Reader::new(48_000.0, 48_000.0),
            mic: None,
            gain: 0.0,
            mic_gain: 0.0,
        };
        let mut open = |db: f32| {
            let (p, queue) = RingBuffer::<f32>::new(RING);
            let ctl = Arc::new(crate::apps::FeedCtl::default());
            ctl.gain_db.set(db);
            assert!(add.push(Feed { queue, ctl }).is_ok());
            p
        };
        let (mut a, mut b) = (open(0.0), Some(open(-20.0)));
        let mut last = (0.0, 0.0);
        for block in 0..400 {
            if block == 200 {
                b = None;
            }
            for _ in 0..480 {
                let _ = (a.push(0.2), a.push(0.1));
                if let Some(b) = b.as_mut() {
                    let _ = (b.push(0.5), b.push(0.5));
                }
            }
            m.render(480, |_, l, r| last = (l, r));
            if block == 199 {
                assert!((last.0 - 0.25).abs() < 1e-3 && (last.1 - 0.15).abs() < 1e-3, "{last:?}");
            }
        }
        assert!((last.0 - 0.2).abs() < 1e-3 && (last.1 - 0.1).abs() < 1e-3, "{last:?}");
        assert_eq!(m.apps.len(), 1);
    }

    #[test]
    fn nunca_passa_de_um() {
        for x in [0.5, 0.8, 1.0, 5.0, -5.0, f32::NAN, f32::INFINITY] {
            assert!(soft_clip(x).abs() <= 1.0);
        }
        assert_eq!(soft_clip(0.5), 0.5);
    }

    #[test]
    fn prefere_o_cabo_comum() {
        let v = ["Fone (USB)", "CABLE In 16ch (VB-Audio Virtual Cable)", "CABLE Input (VB-Audio Virtual Cable)"].map(String::from);
        assert_eq!(best_cable(&v).as_deref(), Some("CABLE Input (VB-Audio Virtual Cable)"));
        assert_eq!(best_cable(&v[..2]).as_deref(), Some("CABLE In 16ch (VB-Audio Virtual Cable)"));
        assert_eq!(best_cable(&v[..1]), None);
    }

    #[test]
    fn reconhece_cabos_virtuais() {
        assert!(is_virtual("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(is_virtual("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"));
        assert!(!is_virtual("Alto-falantes (USB PnP Sound Device)"));
    }
}
