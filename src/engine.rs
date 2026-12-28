//! Motor de áudio em tempo real.
//!
//! - A entrada da placa é lida num callback e vai para uma fila sem lock (rtrb).
//! - O callback de saída puxa exatamente o que precisa dessa fila, processa a
//!   cadeia em blocos de até `MAX_BLOCK` amostras e escreve na placa.
//! - A interface conversa com a thread de áudio só por filas sem lock e
//!   atômicos: a thread de áudio nunca espera por nada.
//! - Blocos removidos voltam para a interface por outra fila, para serem
//!   liberados fora da thread de áudio.

use crate::dsp::limiter::{Limiter, CEIL};
use crate::keyfind::{KEY, NO_SOURCE};
use crate::dsp::{Processor, Smoothed};
use crate::params::{db_to_gain, AtomicF32, SlotShared};
use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Maior bloco processado de uma vez (callbacks maiores são fatiados).
pub const MAX_BLOCK: usize = 512;
const INPUT_RING: usize = 1 << 15;
const TUNER_RING: usize = 1 << 14;

pub struct Slot {
    pub proc: Box<dyn Processor>,
    pub shared: Arc<SlotShared>,
}

/// Nos comandos de pedal, o primeiro número é o instrumento: 0 = principal,
/// senão o `id` de um extra (ver `layers`).
pub enum Cmd {
    Insert(u8, usize, Slot),
    Remove(u8, usize),
    Move(u8, usize, usize),
    ResetAll,
    AddLayer(Box<crate::layers::Layer>),
    RemoveLayer(u8),
    SetBacking(Option<Arc<crate::backing::BackingTrack>>),
}

/// O que a thread de áudio devolve para ser solto na thread da interface.
#[allow(dead_code)]
pub enum Garbage {
    Slot(Slot),
    Layer(Box<crate::layers::Layer>),
    Backing(Arc<crate::backing::BackingTrack>),
}

/// Controles globais (lidos pela thread de áudio).
pub struct Master {
    pub rhythm: Arc<crate::rhythm::RhythmCtl>,
    pub backing: Arc<crate::backing::BackingCtl>,
    pub in_gain_db: AtomicF32,
    pub out_gain_db: AtomicF32,
    pub mute: AtomicBool,
    pub tuner: AtomicBool,
    /// De quem é o som do afinador: 0 = principal, senão o `id` de um extra.
    pub tuner_src: std::sync::atomic::AtomicU8,
    pub limiter: AtomicBool,
    /// Som direto: desliga a cadeia inteira (ritmo e looper continuam).
    pub bypass_all: AtomicBool,
    /// Ligado pela thread de gravação: a thread de áudio copia as amostras.
    pub recording: Arc<AtomicBool>,
    /// Quadros que não couberam na fila de gravação.
    pub rec_dropped: Arc<AtomicU32>,
    /// Aba Bateria: kit por MIDI e microfones.
    pub drums: Arc<crate::drumkit::DrumShared>,
    /// Remoção de chiado (cortes estreitos aprendidos do ruído da guitarra).
    pub hiss: HissShared,
    /// Segunda saída, para chamadas e lives.
    pub send: SendShared,
}

/// Controles da transmissão (ver `broadcast`).
#[derive(Default)]
pub struct SendShared {
    /// Há uma transmissão aberta: o motor copia o som para a fila.
    pub on: AtomicBool,
    /// Inclui ritmo e looper (senão, só o instrumento).
    pub rhythm: AtomicBool,
    pub gain_db: AtomicF32Default,
    pub mic_db: AtomicF32Default,
    pub peak: AtomicF32Default,
}

/// Parâmetros do removedor de chiado, trocados sem trava com a thread de áudio.
#[derive(Default)]
pub struct HissShared {
    pub on: AtomicBool,
    freqs: [AtomicF32Default; crate::dsp::denoise::MAX_TONES],
    count: AtomicU32,
    version: AtomicU32,
}

impl HissShared {
    pub fn set(&self, on: bool, freqs: &[f32]) {
        let n = freqs.len().min(crate::dsp::denoise::MAX_TONES);
        for (slot, &f) in self.freqs.iter().zip(freqs.iter()) {
            slot.set(f);
        }
        self.count.store(n as u32, Ordering::Release);
        self.on.store(on, Ordering::Release);
        self.version.fetch_add(1, Ordering::AcqRel);
    }
    fn read(&self, out: &mut [f32; crate::dsp::denoise::MAX_TONES]) -> usize {
        let n = (self.count.load(Ordering::Acquire) as usize).min(out.len());
        for i in 0..n {
            out[i] = self.freqs[i].get();
        }
        n
    }
}

impl Master {
    pub fn new(in_db: f32, out_db: f32) -> Self {
        Self {
            rhythm: Arc::new(crate::rhythm::RhythmCtl::default()),
            backing: Arc::new(crate::backing::BackingCtl::default()),
            in_gain_db: AtomicF32::new(in_db),
            out_gain_db: AtomicF32::new(out_db),
            mute: AtomicBool::new(false),
            tuner: AtomicBool::new(false),
            tuner_src: Default::default(),
            limiter: AtomicBool::new(true),
            bypass_all: AtomicBool::new(false),
            recording: Arc::new(AtomicBool::new(false)),
            rec_dropped: Arc::new(AtomicU32::new(0)),
            drums: Arc::new(crate::drumkit::DrumShared::default()),
            hiss: HissShared::default(),
            send: SendShared::default(),
        }
    }
}

/// Medições para a interface.
#[derive(Default)]
pub struct Stats {
    pub in_peak: AtomicF32Default,
    pub out_peak: AtomicF32Default,
    pub cpu: AtomicF32Default,
    pub limit_gain: AtomicF32Default,
    pub stream_error: AtomicBool,
    /// O sistema recusou o modo de áudio de baixa latência (o som continua).
    pub realtime_denied: AtomicBool,
    pub callback_frames: AtomicU32,
    pub diag: Diag,
}

/// Diagnóstico das falhas, separado por causa. Tudo é contado só depois do
/// primeiro segundo (aquecimento), quando entrada e saída já se alinharam.
#[derive(Default)]
pub struct Diag {
    /// Faltou som da entrada na hora de processar (o processamento preencheu com silêncio).
    pub in_short: AtomicU32,
    /// A saída ficou de fato sem dados por mais tempo do que havia na fila (som cortado).
    pub out_dry: AtomicU32,
    /// A fila de saída chegou a zero mas foi reabastecida a tempo (não é falha audível).
    pub out_low: AtomicU32,
    /// O sistema avisou que perdeu dados (descontinuidade na captura do Windows, xrun do AAudio/ALSA).
    pub cap_discont: AtomicU32,
    /// Correções de diferença de relógio entre placas (descarte ou complemento).
    pub resync_drop: AtomicU32,
    pub resync_insert: AtomicU32,
    /// O processamento de um bloco levou mais que a duração do bloco.
    pub late: AtomicU32,
    pub max_proc_us: AtomicU32,
    /// Maior intervalo entre dois acordares da thread de áudio.
    pub max_gap_us: AtomicU32,
    /// Menor nível visto na fila de saída (amostras), u32::MAX = nunca medido.
    pub min_pad: AtomicU32,
    pub period_in: AtomicU32,
    pub period_out: AtomicU32,
    pub target: AtomicU32,
    /// Margem que o modo sincronizado acrescentou sozinho depois de falhas (amostras).
    pub auto_margin: AtomicU32,
    pub warm: AtomicBool,
}

impl Diag {
    pub fn reset_minpad(&self) {
        self.auto_margin.store(0, Ordering::Relaxed);
        self.min_pad.store(u32::MAX, Ordering::Relaxed);
    }
    #[inline]
    pub fn bump(&self, c: &AtomicU32) {
        if self.warm.load(Ordering::Relaxed) {
            c.fetch_add(1, Ordering::Relaxed);
        }
    }
    #[inline]
    pub fn max(&self, c: &AtomicU32, v: u32) {
        if self.warm.load(Ordering::Relaxed) {
            c.fetch_max(v, Ordering::Relaxed);
        }
    }
}

impl Stats {
    /// Falhas audíveis: entrada faltando, saída sem dados ou perda na captura.
    pub fn failures(&self) -> u32 {
        let d = &self.diag;
        d.in_short.load(Ordering::Relaxed) + d.out_dry.load(Ordering::Relaxed) + d.cap_discont.load(Ordering::Relaxed)
    }
}

/// `AtomicF32` com `Default` (0.0) para facilitar `Stats::default()`.
pub struct AtomicF32Default(pub AtomicF32);
impl Default for AtomicF32Default {
    fn default() -> Self {
        Self(AtomicF32::new(0.0))
    }
}
impl std::ops::Deref for AtomicF32Default {
    type Target = AtomicF32;
    fn deref(&self) -> &AtomicF32 {
        &self.0
    }
}

struct Engine {
    chain: crate::layers::Chain,
    /// Instrumentos tocando junto do principal.
    layers: Vec<Box<crate::layers::Layer>>,
    /// Quadros que faltam do bloco da placa, contando o pedaço atual.
    pending: usize,
    cmds: Consumer<Cmd>,
    garbage: Producer<Garbage>,
    tuner: Producer<f32>,
    /// Som do instrumento que acompanha a voz, para achar o tom.
    key_tap: Producer<f32>,
    master: Arc<Master>,
    stats: Arc<Stats>,
    l: Vec<f32>,
    r: Vec<f32>,
    in_g: Smoothed,
    out_g: [Smoothed; 2],
    mute_g: [Smoothed; 2],
    lim: Limiter,
    /// O mesmo para o arquivo "só o instrumento", que não passa pelo de cima.
    rec_lim: Limiter,
    rhythm: crate::rhythm::Rhythm,
    backing: crate::backing::BackingPlayer,
    /// Fila da transmissão e o instrumento antes do ritmo e do looper.
    tap: Producer<f32>,
    tap_solo: [Vec<f32>; 2],
    tap_g: [Smoothed; 2],
    rec: Producer<f32>,
    /// Cópias para a gravação: sinal cru da placa e instrumento com efeitos.
    rec_raw: Vec<f32>,
    rec_wet: [Vec<f32>; 2],
    /// Atraso de 0,5 ms no sinal direto (DI) para alinhar em fase com `rec_lim`.
    rec_raw_dl: Vec<f32>,
    rec_raw_pos: usize,
    was_recording: bool,
    /// Canais extras da entrada (bateria microfonada); o primeiro canal fica em `l`.
    multi: Vec<Vec<f32>>,
    kit: crate::drumkit::KitPlayer,
    mics: crate::drumkit::MicMixer,
    notches: crate::dsp::denoise::Notches,
    hiss_seen: u32,
    sr: f32,
}

impl Engine {
    fn chain_of(&mut self, t: u8) -> Option<&mut crate::layers::Chain> {
        if t == 0 {
            return Some(&mut self.chain);
        }
        self.layers.iter_mut().find(|y| y.id == t && !y.closing).map(|y| &mut y.chain)
    }

    fn apply_cmds(&mut self) {
        // No máximo 16 comandos por callback, para não pesar.
        for _ in 0..16 {
            let Ok(cmd) = self.cmds.pop() else { break };
            match cmd {
                Cmd::Insert(t, i, s) => match self.chain_of(t) {
                    // A capacidade foi reservada antes: não realoca.
                    Some(c) => c.insert(i.min(c.slots.len()), s),
                    None => drop(self.garbage.push(Garbage::Slot(s))),
                },
                Cmd::Remove(t, i) => {
                    let s = self.chain_of(t).filter(|c| i < c.slots.len()).map(|c| c.remove(i));
                    if let Some(s) = s {
                        let _ = self.garbage.push(Garbage::Slot(s));
                    }
                }
                Cmd::Move(t, from, to) => {
                    if let Some(c) = self.chain_of(t) {
                        if from < c.slots.len() && to < c.slots.len() {
                            c.move_slot(from, to);
                        }
                    }
                }
                Cmd::ResetAll => {
                    self.chain.slots.iter_mut().for_each(|s| s.proc.reset());
                    for y in self.layers.iter_mut() {
                        y.chain.slots.iter_mut().for_each(|s| s.proc.reset());
                    }
                }
                Cmd::AddLayer(y) => {
                    if self.layers.len() < self.layers.capacity() {
                        self.layers.push(y);
                    } else {
                        let _ = self.garbage.push(Garbage::Layer(y));
                    }
                }
                Cmd::RemoveLayer(id) => self.layers.iter_mut().filter(|y| y.id == id).for_each(|y| y.closing = true),
                Cmd::SetBacking(tr) => {
                    if let Some(old) = self.backing.set_track(tr) {
                        let _ = self.garbage.push(Garbage::Backing(old));
                    }
                }
            }
        }
    }

    /// Processa `n` amostras já colocadas em `self.l`.
    fn process_chunk(&mut self, n: usize) {
        let (l, r) = (&mut self.l[..n], &mut self.r[..n]);
        let recording = self.master.recording.load(Ordering::Acquire);
        if recording && !self.was_recording {
            // Nova gravação: zera o limitador de gravação e a linha de alinhamento do DI.
            self.rec_lim.reset();
            self.rec_raw_dl.fill(0.0);
            self.rec_raw_pos = 0;
        }
        self.was_recording = recording;
        if recording {
            let dl_len = self.rec_raw_dl.len();
            if dl_len > 0 {
                for i in 0..n {
                    let out = self.rec_raw_dl[self.rec_raw_pos];
                    self.rec_raw_dl[self.rec_raw_pos] = l[i];
                    self.rec_raw_pos = (self.rec_raw_pos + 1) % dl_len;
                    self.rec_raw[i] = out;
                }
            } else {
                self.rec_raw[..n].copy_from_slice(l);
            }
        }
        let mut peak_in = 0.0f32;
        for &x in l.iter() {
            peak_in = peak_in.max(x.abs());
        }
        if self.master.tuner.load(Ordering::Relaxed) && self.master.tuner_src.load(Ordering::Relaxed) == 0 {
            for &x in l.iter() {
                let _ = self.tuner.push(x);
            }
        }
        let key_src = if KEY.active.load(Ordering::Relaxed) { KEY.src.load(Ordering::Relaxed) } else { NO_SOURCE };
        if key_src == 0 {
            for &x in l.iter() {
                let _ = self.key_tap.push(x);
            }
        }
        // Aba Bateria: o kit (MIDI) ou a soma dos microfones substitui a entrada.
        let drum_mode = self.master.drums.mode.load(Ordering::Relaxed);
        self.kit.process(l, r, drum_mode == 1);
        let mut stereo = false;
        match drum_mode {
            1 => stereo = true,
            2 => {
                self.rec_raw[..n].copy_from_slice(l);
                let mut inputs: [&[f32]; crate::drumkit::MAX_MICS] = [&[]; crate::drumkit::MAX_MICS];
                inputs[0] = &self.rec_raw[..n];
                let k = (self.multi.len() + 1).min(crate::drumkit::MAX_MICS);
                for c in 1..k {
                    inputs[c] = &self.multi[c - 1][..n];
                }
                self.mics.process(&inputs[..k], l, r);
                stereo = true;
            }
            _ => {
                // Remoção de chiado: antes do ganho e dos efeitos, que o aumentariam.
                let v = self.master.hiss.version.load(Ordering::Acquire);
                if v != self.hiss_seen {
                    self.hiss_seen = v;
                    let mut f = [0.0; crate::dsp::denoise::MAX_TONES];
                    let n = self.master.hiss.read(&mut f);
                    self.notches.set(self.sr, &f[..n]);
                }
                if self.master.hiss.on.load(Ordering::Relaxed) {
                    self.notches.process(l);
                }
                self.in_g.apply(l, db_to_gain(self.master.in_gain_db.get()))
            }
        }

        let direct = self.master.bypass_all.load(Ordering::Relaxed);
        self.chain.process(l, r, stereo, direct);

        // Os outros instrumentos entram aqui: gravação, transmissão e looper pegam a soma.
        let tuner_src = self.master.tuner_src.load(Ordering::Relaxed);
        let tuning = self.master.tuner.load(Ordering::Relaxed);
        let mut i = 0;
        while i < self.layers.len() {
            let y = &mut self.layers[i];
            let t = if tuning && tuner_src == y.id { Some(&mut self.tuner) } else { None };
            let k = if key_src == y.id as i32 { Some(&mut self.key_tap) } else { None };
            y.mix_into(l, r, self.pending, direct, [t, k]);
            if y.closing {
                let y = self.layers.swap_remove(i);
                let _ = self.garbage.push(Garbage::Layer(y));
            } else {
                i += 1;
            }
        }
        if recording {
            self.rec_wet[0][..n].copy_from_slice(l);
            self.rec_wet[1][..n].copy_from_slice(r);
            let [a, b] = &mut self.rec_wet;
            self.rec_lim.process(&mut a[..n], &mut b[..n]);
        }
        // Looper (grava a guitarra já com efeitos), bateria e metrônomo.
        let sending = self.master.send.on.load(Ordering::Acquire);
        let send_all = self.master.send.rhythm.load(Ordering::Relaxed);
        if sending && !send_all {
            self.tap_solo[0][..n].copy_from_slice(l);
            self.tap_solo[1][..n].copy_from_slice(r);
        }
        self.rhythm.process(l, r);
        let bt_key = if KEY.active.load(Ordering::Relaxed) && key_src == NO_SOURCE { Some(&mut self.key_tap) } else { None };
        self.backing.process(l, r, bt_key);

        let out = db_to_gain(self.master.out_gain_db.get());
        self.out_g[0].apply(l, out);
        self.out_g[1].apply(r, out);

        // Limitador de proteção (-1 dBFS) + corte final em ±1: protege ouvidos e alto-falantes.
        let mut peak_out = 0.0f32;
        let mut min_g = 1.0f32;
        if self.master.limiter.load(Ordering::Relaxed) {
            min_g = self.lim.process(l, r);
        }
        for v in l.iter_mut().chain(r.iter_mut()) {
            *v = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
        }
        if sending {
            let (a, b) = if send_all {
                (&l[..], &r[..])
            } else {
                let [a, b] = &mut self.tap_solo;
                self.tap_g[0].apply(&mut a[..n], out);
                self.tap_g[1].apply(&mut b[..n], out);
                (&a[..n], &b[..n])
            };
            // Quadros inteiros, para os lados não se trocarem; se a fila encher, descarta.
            let m = n.min(self.tap.slots() / 2);
            for i in 0..m {
                let _ = self.tap.push(a[i]);
                let _ = self.tap.push(b[i]);
            }
        }
        // Mudo de monitoração: cala só o seu fone, sem cortar a transmissão.
        let mon = if self.master.mute.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        self.mute_g[0].apply(l, mon);
        self.mute_g[1].apply(r, mon);
        for v in l.iter().chain(r.iter()) {
            peak_out = peak_out.max(v.abs());
        }
        if recording {
            let need = n * (crate::recorder::FRAME + self.multi.len());
            if let Ok(mut chunk) = self.rec.write_chunk_uninit(need) {
                let (a, b) = chunk.as_mut_slices();
                let mut it = a.iter_mut().chain(b.iter_mut());
                for i in 0..n {
                    for v in [self.rec_raw[i], self.rec_wet[0][i], self.rec_wet[1][i], l[i], r[i]] {
                        if let Some(slot) = it.next() {
                            slot.write(v);
                        }
                    }
                    for m in self.multi.iter() {
                        if let Some(slot) = it.next() {
                            slot.write(m[i]);
                        }
                    }
                }
                // SAFETY: as `need` posições foram escritas acima.
                unsafe { chunk.commit_all() };
            } else {
                self.master.rec_dropped.fetch_add(n as u32, Ordering::Relaxed);
            }
        }
        let s = &self.stats;
        s.in_peak.set(s.in_peak.get().max(peak_in));
        s.out_peak.set(s.out_peak.get().max(peak_out));
        s.limit_gain.set(s.limit_gain.get().min(min_g));
    }
}

// ---------------------------------------------------------------- dispositivos

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DeviceConfig {
    pub host: String,
    pub input: String,
    pub output: String,
    /// Canal da entrada onde a guitarra está ligada (0 = primeiro).
    pub input_channel: usize,
    /// Canais capturados além do principal (bateria microfonada). Não é salvo:
    /// vem da aba Bateria.
    #[serde(skip)]
    pub extra_channels: Vec<usize>,
    pub sample_rate: u32,
    /// Tamanho do buffer em amostras (0 = padrão do driver).
    pub buffer: u32,
    /// Amostras extras na fila entre entrada e saída (sobe se ouvir estalos).
    pub safety: usize,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        #[cfg(windows)]
        let (host_name, input, output) = {
            let (i, o) = crate::wasapi_ll::default_device_names();
            (crate::wasapi_ll::HOST_LOW.to_string(), i, o)
        };
        #[cfg(not(windows))]
        let (host_name, input, output) = {
            let host = cpal::default_host();
            (
                host.id().name().to_string(),
                host.default_input_device().map(|d| d.to_string()).unwrap_or_default(),
                host.default_output_device().map(|d| d.to_string()).unwrap_or_default(),
            )
        };
        Self {
            host: host_name,
            input,
            output,
            input_channel: 0,
            extra_channels: Vec::new(),
            sample_rate: 48000,
            // Android: o AAudio escolhe o bloco ideal do aparelho (o "burst").
            buffer: if cfg!(target_os = "android") { 0 } else { 128 },
            safety: if cfg!(target_os = "android") { 64 } else { 32 },
        }
    }
}

pub fn host_names() -> Vec<String> {
    #[allow(unused_mut)]
    let mut v: Vec<String> = Vec::new();
    #[cfg(windows)]
    v.extend(crate::wasapi_ll::hosts());
    v.extend(cpal::available_hosts().into_iter().map(|h| h.name().to_string()));
    v
}

#[cfg(windows)]
fn is_ll(host: &str) -> bool {
    crate::wasapi_ll::is_ll_host(host)
}

fn host_by_name(name: &str) -> Result<cpal::Host> {
    let id = cpal::available_hosts()
        .into_iter()
        .find(|h| h.name() == name)
        .ok_or_else(|| anyhow!("driver de áudio '{name}' indisponível"))?;
    Ok(cpal::host_from_id(id)?)
}

pub struct DeviceList {
    pub inputs: Vec<(String, u16)>,
    pub outputs: Vec<String>,
}

pub fn list_devices(host: &str) -> Result<DeviceList> {
    #[cfg(windows)]
    if is_ll(host) {
        return crate::wasapi_ll::list_devices();
    }
    let host = host_by_name(host)?;
    let inputs = host
        .input_devices()?
        .map(|d| {
            let ch = d.default_input_config().map(|c| c.channels()).unwrap_or(1);
            (d.to_string(), ch)
        })
        .collect();
    let mut inputs: Vec<(String, u16)> = inputs;
    let mut outputs: Vec<String> = host.output_devices()?.map(|d| d.to_string()).collect();
    // O padrão do sistema nem sempre aparece na lista (no Android, nunca): põe
    // em primeiro lugar, para dar para voltar a "deixar o sistema escolher".
    if let Some(d) = host.default_input_device() {
        let n = d.to_string();
        if !inputs.iter().any(|(x, _)| *x == n) {
            let ch = d.default_input_config().map(|c| c.channels()).unwrap_or(1);
            inputs.insert(0, (n, ch));
        }
    }
    if let Some(d) = host.default_output_device() {
        let n = d.to_string();
        if !outputs.contains(&n) {
            outputs.insert(0, n);
        }
    }
    Ok(DeviceList { inputs, outputs })
}

fn find_device(host: &cpal::Host, name: &str, input: bool) -> Result<cpal::Device> {
    let mut list = if input { host.input_devices()?.collect::<Vec<_>>() } else { host.output_devices()?.collect() };
    if let Some(i) = list.iter().position(|d| d.to_string() == name) {
        return Ok(list.swap_remove(i));
    }
    let def = if input { host.default_input_device() } else { host.default_output_device() };
    def.ok_or_else(|| anyhow!("nenhum dispositivo de {} encontrado", if input { "entrada" } else { "saída" }))
}

/// Configuração escolhida para uma direção (entrada ou saída).
pub(crate) struct DirConfig {
    pub channels: u16,
    pub format: SampleFormat,
    buffer: SupportedBufferSize,
}

pub(crate) fn dir_config(dev: &cpal::Device, input: bool, sr: u32) -> Option<DirConfig> {
    let ranges: Vec<_> = if input { dev.supported_input_configs().ok()?.collect() } else { dev.supported_output_configs().ok()?.collect() };
    let def = if input { dev.default_input_config().ok() } else { dev.default_output_config().ok() };
    let fits = |r: &&cpal::SupportedStreamConfigRange| r.min_sample_rate() <= sr && sr <= r.max_sample_rate();
    // Preferência: mesmo nº de canais do padrão; formato f32; depois qualquer um.
    let def_ch = def.as_ref().map(|d| d.channels()).unwrap_or(2);
    let pick = ranges
        .iter()
        .filter(fits)
        .min_by_key(|r| (r.channels() != def_ch, r.sample_format() != SampleFormat::F32, r.channels()))?;
    Some(DirConfig { channels: pick.channels(), format: pick.sample_format(), buffer: *pick.buffer_size() })
}

/// Resultado de `start`: mantém as streams vivas e os canais de controle.
enum Backend {
    Cpal(#[allow(dead_code)] cpal::Stream, #[allow(dead_code)] cpal::Stream),
    #[cfg(windows)]
    Wasapi(#[allow(dead_code)] crate::wasapi_ll::Streams),
}

pub struct Running {
    _backend: Backend,
    /// Detalhes do modo de áudio (mostrados na barra de status).
    pub note: Option<String>,
    pub cmds: Producer<Cmd>,
    /// Sons e mapa de notas do kit da aba Bateria.
    pub kit_cmds: Producer<crate::drumkit::KitCmd>,
    pub garbage: Consumer<Garbage>,
    pub tuner: Consumer<f32>,
    pub sample_rate: u32,
    pub buffer: Option<u32>,
    #[allow(dead_code)]
    pub in_channels: u16,
    #[allow(dead_code)]
    pub out_channels: u16,
    /// Por último: ao desligar, as streams param antes e a gravação fecha os arquivos.
    pub recorder: Option<crate::recorder::Recorder>,
    /// Som final, para a transmissão.
    pub tap: crate::broadcast::Tap,
}

impl Running {
    /// Latência estimada ida e volta (sem contar o conversor da placa), em ms.
    pub fn latency_ms(&self, safety: usize, callback_frames: u32) -> f32 {
        // Usa o tamanho real dos blocos: o WASAPI compartilhado ignora o buffer
        // pedido e trabalha em períodos de ~10 ms.
        let buf = if callback_frames > 0 { callback_frames } else { self.buffer.unwrap_or(256) }.max(1) as f32;
        (2.0 * buf + safety as f32) * 1000.0 / self.sample_rate as f32
    }
}

/// Escolhe a taxa de amostragem que entrada e saída aceitam (tenta a pedida, depois 48k e 44.1k).
pub fn resolve_sample_rate(cfg: &DeviceConfig) -> Result<u32> {
    #[cfg(windows)]
    if is_ll(&cfg.host) {
        return crate::wasapi_ll::resolve_sample_rate(cfg);
    }
    let host = host_by_name(&cfg.host)?;
    let ind = find_device(&host, &cfg.input, true)?;
    let outd = find_device(&host, &cfg.output, false)?;
    for sr in [cfg.sample_rate, 48000, 44100, 96000] {
        if dir_config(&ind, true, sr).is_some() && dir_config(&outd, false, sr).is_some() {
            return Ok(sr);
        }
    }
    bail!("entrada e saída não têm taxa de amostragem em comum")
}

/// Abre a placa e começa a tocar a cadeia `slots` (já construída na taxa `sr`).
pub fn start(cfg: &DeviceConfig, sr: u32, slots: Vec<Slot>, master: Arc<Master>, stats: Arc<Stats>) -> Result<Running> {
    stats.diag.reset_minpad();
    let (cmd_prod, cmd_cons) = RingBuffer::<Cmd>::new(64);
    let (gb_prod, gb_cons) = RingBuffer::<Garbage>::new(64);
    let (tu_prod, tu_cons) = RingBuffer::<f32>::new(TUNER_RING);
    let (key_tap, key_cons) = RingBuffer::<f32>::new(sr as usize);
    crate::keyfind::spawn(key_cons, sr);
    let extra = cfg.extra_channels.len();
    let (rec_prod, rec_cons) = RingBuffer::<f32>::new(crate::recorder::RING / crate::recorder::FRAME * (crate::recorder::FRAME + extra));
    let (kit_prod, kit_cons) = RingBuffer::<crate::drumkit::KitCmd>::new(64);
    let (midi_prod, midi_cons) = RingBuffer::<crate::drumkit::MidiEv>::new(1024);
    if let Ok(mut g) = master.drums.midi_tx.lock() {
        *g = Some(midi_prod);
    }
    let k = 1 + cfg.extra_channels.len();
    master.recording.store(false, Ordering::Release);
    let recorder = crate::recorder::Recorder::spawn(rec_cons, sr, master.recording.clone(), master.rec_dropped.clone(), extra);

    let (tap_prod, tap_cons) = RingBuffer::<f32>::new(crate::broadcast::RING);
    let tap_cons = Arc::new(std::sync::Mutex::new(tap_cons));
    let engine = Engine {
        chain: crate::layers::Chain::new(slots, sr as f32),
        layers: Vec::with_capacity(2 * crate::layers::MAX_LAYERS),
        pending: 0,
        cmds: cmd_cons,
        garbage: gb_prod,
        tuner: tu_prod,
        key_tap,
        master: master.clone(),
        stats: stats.clone(),
        l: vec![0.0; MAX_BLOCK],
        r: vec![0.0; MAX_BLOCK],
        in_g: Smoothed::new(db_to_gain(master.in_gain_db.get())),
        out_g: [Smoothed::new(0.0); 2],
        mute_g: [Smoothed::new(1.0); 2],
        lim: Limiter::new(sr as f32, CEIL),
        rec_lim: Limiter::new(sr as f32, 0.99),
        rhythm: crate::rhythm::Rhythm::new(sr as f32, master.rhythm.clone()),
        backing: crate::backing::BackingPlayer::new(master.backing.clone()),
        tap: tap_prod,
        tap_solo: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
        tap_g: [Smoothed::new(0.0); 2],
        rec: rec_prod,
        rec_raw: vec![0.0; MAX_BLOCK],
        rec_wet: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
        rec_raw_dl: vec![0.0; Limiter::new(sr as f32, 0.99).latency()],
        rec_raw_pos: 0,
        was_recording: false,
        multi: (1..k).map(|_| vec![0.0; MAX_BLOCK]).collect(),
        kit: crate::drumkit::KitPlayer::new(sr as f32, master.drums.clone(), kit_cons, midi_cons),
        mics: crate::drumkit::MicMixer::new(sr as f32, master.drums.clone()),
        notches: Default::default(),
        hiss_seen: u32::MAX,
        sr: sr as f32,
    };

    #[cfg(windows)]
    if is_ll(&cfg.host) {
        let (in_prod, in_cons) = RingBuffer::<f32>::new(INPUT_RING * k);
        let state = Box::new(OutState { engine, input: in_cons, primed: false, safety: cfg.safety, sr: sr as f32, rendered: 0, last_wake: None, k });
        let st = crate::wasapi_ll::start(cfg, sr, in_prod, state, stats.clone())?;
        return Ok(Running {
            buffer: Some(st.period),
            in_channels: st.in_channels,
            out_channels: st.out_channels,
            note: Some(st.note.clone()),
            _backend: Backend::Wasapi(st),
            cmds: cmd_prod,
            kit_cmds: kit_prod,
            garbage: gb_cons,
            tuner: tu_cons,
            sample_rate: sr,
            recorder: Some(recorder),
            tap: tap_cons,
        });
    }

    let host = host_by_name(&cfg.host)?;
    let ind = find_device(&host, &cfg.input, true)?;
    let outd = find_device(&host, &cfg.output, false)?;
    let ic = dir_config(&ind, true, sr).ok_or_else(|| anyhow!("entrada não aceita {sr} Hz"))?;
    let oc = dir_config(&outd, false, sr).ok_or_else(|| anyhow!("saída não aceita {sr} Hz"))?;

    let buffer_for = |b: &SupportedBufferSize| -> cpal::BufferSize {
        if cfg.buffer == 0 {
            return cpal::BufferSize::Default;
        }
        match *b {
            SupportedBufferSize::Range { min, max } => cpal::BufferSize::Fixed(cfg.buffer.clamp(min, max)),
            SupportedBufferSize::Unknown => cpal::BufferSize::Fixed(cfg.buffer),
        }
    };
    let in_conf = StreamConfig { channels: ic.channels, sample_rate: sr, buffer_size: buffer_for(&ic.buffer) };
    let out_conf = StreamConfig { channels: oc.channels, sample_rate: sr, buffer_size: buffer_for(&oc.buffer) };
    let sels: Vec<usize> = std::iter::once(cfg.input_channel).chain(cfg.extra_channels.iter().copied()).map(|c| c.min(ic.channels as usize - 1)).collect();

    let err_stats = stats.clone();
    let on_err = move |e: cpal::Error| match e.kind() {
        // Avisos: o som continua.
        cpal::ErrorKind::Xrun => err_stats.diag.bump(&err_stats.diag.cap_discont),
        cpal::ErrorKind::RealtimeDenied => err_stats.realtime_denied.store(true, Ordering::Relaxed),
        cpal::ErrorKind::DeviceChanged => {}
        _ => {
            eprintln!("erro na stream de áudio: {e}");
            err_stats.stream_error.store(true, Ordering::Relaxed);
        }
    };

    // Alguns drivers recusam buffer fixo: nesse caso tenta de novo com o padrão.
    let (mut in_conf, mut out_conf) = (in_conf, out_conf);
    let (input, in_cons) = match open_input(&ind, ic.format, &in_conf, &sels, on_err.clone()) {
        Ok(v) => v,
        Err(e) if matches!(in_conf.buffer_size, cpal::BufferSize::Fixed(_)) => {
            eprintln!("buffer fixo recusado na entrada ({e}); usando o padrão do driver");
            in_conf.buffer_size = cpal::BufferSize::Default;
            open_input(&ind, ic.format, &in_conf, &sels, on_err.clone()).context("abrindo a entrada")?
        }
        Err(e) => return Err(e).context("abrindo a entrada"),
    };

    // O estado da saída é entregue ao callback por uma fila depois que a stream
    // abre; assim uma tentativa que falha não perde a cadeia.
    let mut state = Some(Box::new(OutState { engine, input: in_cons, primed: false, safety: cfg.safety, sr: sr as f32, rendered: 0, last_wake: None, k }));
    let (output, mut handoff) = match open_output(&outd, oc.format, &out_conf, on_err.clone()) {
        Ok(v) => v,
        Err(e) if matches!(out_conf.buffer_size, cpal::BufferSize::Fixed(_)) => {
            eprintln!("buffer fixo recusado na saída ({e}); usando o padrão do driver");
            out_conf.buffer_size = cpal::BufferSize::Default;
            open_output(&outd, oc.format, &out_conf, on_err).context("abrindo a saída")?
        }
        Err(e) => return Err(e).context("abrindo a saída"),
    };
    let _ = handoff.push(state.take().expect("estado"));

    input.play().context("iniciando a entrada")?;
    output.play().context("iniciando a saída")?;

    Ok(Running {
        _backend: Backend::Cpal(input, output),
        note: None,
        cmds: cmd_prod,
        kit_cmds: kit_prod,
        garbage: gb_cons,
        tuner: tu_cons,
        sample_rate: sr,
        buffer: match out_conf.buffer_size {
            cpal::BufferSize::Fixed(n) => Some(n),
            cpal::BufferSize::Default => None,
        },
        in_channels: ic.channels,
        out_channels: oc.channels,
        recorder: Some(recorder),
        tap: tap_cons,
    })
}

fn open_input(
    dev: &cpal::Device,
    fmt: SampleFormat,
    conf: &StreamConfig,
    sels: &[usize],
    on_err: impl FnMut(cpal::Error) + Send + Clone + 'static,
) -> Result<(cpal::Stream, Consumer<f32>)> {
    let (prod, cons) = RingBuffer::<f32>::new(INPUT_RING * sels.len());
    Ok((build_input_any(dev, fmt, conf, sels, prod, None, on_err)?, cons))
}

type Handoff = Producer<Box<OutState>>;

fn open_output(
    dev: &cpal::Device,
    fmt: SampleFormat,
    conf: &StreamConfig,
    on_err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<(cpal::Stream, Handoff)> {
    let (prod, cons) = RingBuffer::<Box<OutState>>::new(1);
    Ok((build_output_any(dev, fmt, conf, cons, on_err)?, prod))
}

pub(crate) fn build_input_any(
    dev: &cpal::Device,
    fmt: SampleFormat,
    conf: &StreamConfig,
    sels: &[usize],
    prod: Producer<f32>,
    stamp: Option<Arc<crate::layers::Stamp>>,
    on_err: impl FnMut(cpal::Error) + Send + Clone + 'static,
) -> Result<cpal::Stream> {
    Ok(match fmt {
        SampleFormat::F32 => build_input::<f32>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::I16 => build_input::<i16>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::I32 => build_input::<i32>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::U16 => build_input::<u16>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::F64 => build_input::<f64>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::I8 => build_input::<i8>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        SampleFormat::U8 => build_input::<u8>(dev, conf, sels.to_vec(), prod, stamp, on_err)?,
        other => bail!("formato de entrada não suportado: {other:?}"),
    })
}

fn build_input<T>(
    dev: &cpal::Device,
    conf: &StreamConfig,
    sels: Vec<usize>,
    mut prod: Producer<f32>,
    stamp: Option<Arc<crate::layers::Stamp>>,
    on_err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = conf.channels as usize;
    let k = sels.len().max(1);
    Ok(dev.build_input_stream::<T, _, _>(
        *conf,
        move |data: &[T], _| {
            let frames = data.len() / ch;
            // Quadros inteiros: os canais escolhidos ficam intercalados na fila.
            let n = frames.min(prod.slots() / k) * k;
            if let Ok(mut chunk) = prod.write_chunk_uninit(n) {
                let (a, b) = chunk.as_mut_slices();
                let mut it = data.chunks_exact(ch).flat_map(|f| sels.iter().map(move |&c| f32::from_sample(f[c])));
                for slot in a.iter_mut().chain(b.iter_mut()) {
                    slot.write(it.next().unwrap_or(0.0));
                }
                // SAFETY: todas as `n` posições foram escritas acima.
                unsafe { chunk.commit_all() };
            }
            if let Some(s) = &stamp {
                s.mark(frames);
            }
        },
        on_err,
        None,
    )?)
}

pub(crate) struct OutState {
    engine: Engine,
    input: Consumer<f32>,
    primed: bool,
    safety: usize,
    sr: f32,
    rendered: u64,
    last_wake: Option<Instant>,
    /// Canais intercalados na fila de entrada.
    k: usize,
}

impl OutState {
    /// Preenche `frames` quadros; `write(i, l, r)` grava o quadro `i`.
    /// Amostras extras exigidas na fila antes de começar (o duplex usa 0).
    #[allow(dead_code)]
    pub(crate) fn set_safety(&mut self, s: usize) {
        self.safety = s;
        self.primed = false;
    }

    pub(crate) fn render(&mut self, frames: usize, mut write: impl FnMut(usize, f32, f32)) {
        crate::dsp::no_denormals();
        let t0 = Instant::now();
        let stats = self.engine.stats.clone();
        stats.callback_frames.store(frames as u32, Ordering::Relaxed);
        // Aquecimento: só começa a contar falhas depois de 1 s de áudio.
        self.rendered += frames as u64;
        if self.rendered > self.sr as u64 {
            stats.diag.warm.store(true, Ordering::Relaxed);
        }
        if let Some(prev) = self.last_wake {
            stats.diag.max(&stats.diag.max_gap_us, t0.duration_since(prev).as_micros() as u32);
        }
        self.last_wake = Some(t0);
        self.engine.apply_cmds();

        let k = self.k.max(1);
        let avail = self.input.slots() / k;
        if !self.primed {
            if avail >= frames + self.safety {
                self.primed = true;
            } else {
                for i in 0..frames {
                    write(i, 0.0, 0.0);
                }
                return;
            }
        }
        // Se a fila acumulou demais (relógios das placas diferentes), descarta o excesso
        // para a latência não crescer.
        let limit = frames + self.safety + frames.max(256);
        if avail > limit {
            if let Ok(c) = self.input.read_chunk((avail - frames - self.safety) * k) {
                c.commit_all();
            }
        }

        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(MAX_BLOCK);
            self.engine.pending = frames - done;
            let got = (self.input.slots() / k).min(n);
            if let Ok(c) = self.input.read_chunk(got * k) {
                let (a, b) = c.as_slices();
                if k == 1 {
                    self.engine.l[..a.len()].copy_from_slice(a);
                    self.engine.l[a.len()..a.len() + b.len()].copy_from_slice(b);
                } else {
                    // Separa os canais: o primeiro em `l`, os outros em `multi`.
                    for (j, v) in a.iter().chain(b.iter()).enumerate() {
                        let (f, c) = (j / k, j % k);
                        if c == 0 {
                            self.engine.l[f] = *v;
                        } else {
                            self.engine.multi[c - 1][f] = *v;
                        }
                    }
                }
                c.commit_all();
            }
            if got < n {
                self.engine.l[got..n].fill(0.0);
                for m in self.engine.multi.iter_mut() {
                    m[got..n].fill(0.0);
                }
                stats.diag.bump(&stats.diag.in_short);
                self.primed = false;
            }
            self.engine.process_chunk(n);
            for i in 0..n {
                write(done + i, self.engine.l[i], self.engine.r[i]);
            }
            done += n;
        }
        let budget = frames as f32 / self.sr;
        let spent = t0.elapsed().as_secs_f32();
        let load = spent / budget;
        stats.cpu.set(stats.cpu.get().max(load));
        stats.diag.max(&stats.diag.max_proc_us, (spent * 1e6) as u32);
        if load > 1.0 {
            stats.diag.bump(&stats.diag.late);
        }
    }
}

fn build_output_any(
    dev: &cpal::Device,
    fmt: SampleFormat,
    conf: &StreamConfig,
    handoff: Consumer<Box<OutState>>,
    on_err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream> {
    Ok(match fmt {
        SampleFormat::F32 => build_output::<f32>(dev, conf, handoff, on_err)?,
        SampleFormat::I16 => build_output::<i16>(dev, conf, handoff, on_err)?,
        SampleFormat::I32 => build_output::<i32>(dev, conf, handoff, on_err)?,
        SampleFormat::U16 => build_output::<u16>(dev, conf, handoff, on_err)?,
        SampleFormat::F64 => build_output::<f64>(dev, conf, handoff, on_err)?,
        SampleFormat::I8 => build_output::<i8>(dev, conf, handoff, on_err)?,
        SampleFormat::U8 => build_output::<u8>(dev, conf, handoff, on_err)?,
        other => bail!("formato de saída não suportado: {other:?}"),
    })
}

fn build_output<T>(
    dev: &cpal::Device,
    conf: &StreamConfig,
    mut handoff: Consumer<Box<OutState>>,
    on_err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = conf.channels as usize;
    let mut state: Option<Box<OutState>> = None;
    Ok(dev.build_output_stream::<T, _, _>(
        *conf,
        move |data: &mut [T], _| {
            let frames = data.len() / ch;
            if state.is_none() {
                state = handoff.pop().ok();
            }
            let Some(state) = state.as_mut() else {
                data.fill(T::EQUILIBRIUM);
                return;
            };
            state.render(frames, |i, l, r| {
                let f = &mut data[i * ch..(i + 1) * ch];
                if ch == 1 {
                    f[0] = T::from_sample(0.5 * (l + r));
                } else {
                    f[0] = T::from_sample(l);
                    f[1] = T::from_sample(r);
                    for s in f[2..].iter_mut() {
                        *s = T::from_sample(0.0f32);
                    }
                }
            });
        },
        on_err,
        None,
    )?)
}

/// Motor sem placa de som.
fn offline_engine(slots: Vec<Slot>, master: Arc<Master>) -> Engine {
    let (_cp, cmd_cons) = RingBuffer::<Cmd>::new(4);
    let (gb_prod, _gc) = RingBuffer::<Garbage>::new(4);
    let (tu_prod, _tc) = RingBuffer::<f32>::new(4);
    let (key_tap, _kc) = RingBuffer::<f32>::new(4);
    let (rec_prod, _rc) = RingBuffer::<f32>::new(4);
    let (_kp, kit_cons) = RingBuffer::<crate::drumkit::KitCmd>::new(4);
    let (_mp, midi_cons) = RingBuffer::<crate::drumkit::MidiEv>::new(4);
    let stats = Arc::new(Stats::default());
    let (tap_prod, _tap_cons) = RingBuffer::<f32>::new(2);
    Engine {
        chain: crate::layers::Chain::new(slots, 48000.0),
        layers: Vec::new(),
        pending: 0,
        cmds: cmd_cons,
        garbage: gb_prod,
        tuner: tu_prod,
        key_tap,
        master: master.clone(),
        stats,
        l: vec![0.0; MAX_BLOCK],
        r: vec![0.0; MAX_BLOCK],
        in_g: Smoothed::new(db_to_gain(master.in_gain_db.get())),
        out_g: [Smoothed::new(db_to_gain(master.out_gain_db.get())); 2],
        mute_g: [Smoothed::new(1.0); 2],
        lim: Limiter::new(48000.0, CEIL),
        rec_lim: Limiter::new(48000.0, 0.99),
        rhythm: crate::rhythm::Rhythm::new(48000.0, master.rhythm.clone()),
        backing: crate::backing::BackingPlayer::new(master.backing.clone()),
        tap: tap_prod,
        tap_solo: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
        tap_g: [Smoothed::new(0.0); 2],
        rec: rec_prod,
        rec_raw: vec![0.0; MAX_BLOCK],
        rec_wet: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
        rec_raw_dl: vec![0.0; Limiter::new(48000.0, 0.99).latency()],
        rec_raw_pos: 0,
        was_recording: false,
        multi: Vec::new(),
        kit: crate::drumkit::KitPlayer::new(48000.0, master.drums.clone(), kit_cons, midi_cons),
        mics: crate::drumkit::MicMixer::new(48000.0, master.drums.clone()),
        notches: Default::default(),
        hiss_seen: u32::MAX,
        sr: 48000.0,
    }
}

/// Processa um arquivo .wav pela cadeia, sem placa de som (teste/benchmark).
pub fn render_offline(slots: Vec<Slot>, input: &[f32], master: Arc<Master>) -> (Vec<f32>, Vec<f32>, f32) {
    let mut e = offline_engine(slots, master);
    let (mut ol, mut or) = (Vec::with_capacity(input.len()), Vec::with_capacity(input.len()));
    let t0 = Instant::now();
    for chunk in input.chunks(128) {
        let n = chunk.len();
        e.l[..n].copy_from_slice(chunk);
        e.process_chunk(n);
        ol.extend_from_slice(&e.l[..n]);
        or.extend_from_slice(&e.r[..n]);
    }
    (ol, or, t0.elapsed().as_secs_f32())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{build_slot, SlotKind, SlotSpec};
    use crate::dsp::effects::BuiltinKind;

    fn chain_plus_12db() -> Vec<Slot> {
        let spec = SlotSpec { kind: SlotKind::Nativo { efeito: BuiltinKind::Gain }, desligado: false, valores: vec![12.0] };
        let b = build_slot(&spec, 48000.0).unwrap();
        vec![Slot { proc: b.proc, shared: b.shared }]
    }

    #[test]
    fn direct_sound_bypasses_the_whole_chain() {
        let input: Vec<f32> = (0..9600).map(|i| 0.1 * (i as f32 * 0.05).sin()).collect();
        let master = Arc::new(Master::new(0.0, 0.0));
        // Sem ele, para as amostras ficarem alinhadas.
        master.limiter.store(false, Ordering::Relaxed);
        let (wet, _, _) = render_offline(chain_plus_12db(), &input, master.clone());
        master.bypass_all.store(true, Ordering::Relaxed);
        let (dry, dry_r, _) = render_offline(chain_plus_12db(), &input, master);
        let g = db_to_gain(12.0);
        for i in 2000..input.len() {
            assert!((wet[i] - input[i] * g).abs() < 1e-4, "com efeitos, amostra {i}");
            assert!((dry[i] - input[i]).abs() < 1e-5 && (dry_r[i] - input[i]).abs() < 1e-5, "som direto, amostra {i}");
        }
        // A troca é em rampa (sem degrau): nos primeiros 12 ms o som vai do efeito ao direto.
        let mid = 300;
        assert!(dry[mid].abs() > input[mid].abs() * 1.01 || input[mid].abs() < 1e-3, "deveria estar no meio da rampa");
    }

    /// Um extra soma no principal, com ganho e volume próprios, e sai em rampa.
    #[test]
    fn extra_instrument_is_mixed_with_its_own_level() {
        use crate::layers::{Input, Layer, LayerCtl};
        let master = Arc::new(Master::new(0.0, 0.0));
        master.limiter.store(false, Ordering::Relaxed);
        let mut e = offline_engine(Vec::new(), master);
        let ctl = Arc::new(LayerCtl::default());
        ctl.level_db.set(-6.0);
        let (mut feed, input) = Input::fake(48_000);
        e.layers.reserve(1);
        e.layers.push(Box::new(Layer::new(3, ctl.clone(), input, 48_000, chain_plus_12db())));
        let mut last = 0.0;
        let mut run = |e: &mut Engine, blocks: usize| {
            for _ in 0..blocks {
                feed(0.1, 480);
                e.pending = 480;
                e.l[..480].fill(0.2);
                e.process_chunk(480);
                last = e.l[479];
            }
            last
        };
        // Espera a medição inicial; o relógio do teste corre mais rápido que o real.
        let v = run(&mut e, 200);
        let want = 0.2 + 0.1 * db_to_gain(12.0) * db_to_gain(-6.0);
        assert!((v - want).abs() < 1e-3, "{v} em vez de {want}");
        ctl.mute.store(true, Ordering::Relaxed);
        assert!((run(&mut e, 2) - 0.2).abs() < 1e-4);
        ctl.mute.store(false, Ordering::Relaxed);
        run(&mut e, 2);
        assert!(e.chain_of(3).is_some_and(|c| c.len() == 1) && e.chain_of(0).is_some_and(|c| c.is_empty()));
        e.layers[0].closing = true;
        assert!((run(&mut e, 1) - 0.2).abs() < 1e-3 && e.layers.is_empty());
    }
}
