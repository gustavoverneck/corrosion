//! Backend WASAPI próprio para Windows, com latência baixa sem precisar de ASIO.
//!
//! Dois modos:
//! - **Baixa latência (compartilhado)**: usa `IAudioClient3::InitializeSharedAudioStream`
//!   (Windows 10+) para pedir ao Windows blocos menores que os 10 ms padrão. Outros
//!   programas (Discord, navegador) continuam tocando. Se o driver não oferecer
//!   blocos menores, cai para o modo compartilhado normal e avisa.
//! - **Exclusivo**: o Corrosion fala direto com o driver, com blocos do tamanho
//!   escolhido. É a menor latência, mas a placa fica reservada só para ele.
//!
//! Cada direção roda numa thread própria, orientada a eventos e registrada no
//! MMCSS ("Pro Audio") para ter prioridade de áudio do Windows.

use crate::engine::{DeviceList, OutState, Stats};
use anyhow::{anyhow, bail, Result};
use rtrb::Producer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use wasapi::*;

pub const HOST_LOW: &str = "WASAPI baixa latência";
pub const HOST_EXCLUSIVE: &str = "WASAPI exclusivo";

pub fn hosts() -> Vec<String> {
    vec![HOST_LOW.to_string(), HOST_EXCLUSIVE.to_string()]
}

pub fn is_ll_host(host: &str) -> bool {
    host == HOST_LOW || host == HOST_EXCLUSIVE
}

pub fn default_device_names() -> (String, String) {
    let _ = initialize_mta();
    let name = |dir| {
        DeviceEnumerator::new()
            .and_then(|e| e.get_default_device(dir))
            .and_then(|d| d.get_friendlyname())
            .unwrap_or_default()
    };
    (name(Direction::Capture), name(Direction::Render))
}

pub fn list_devices() -> Result<DeviceList> {
    let _ = initialize_mta();
    let en = DeviceEnumerator::new().map_err(|e| anyhow!("{e}"))?;
    let mut inputs = Vec::new();
    for dev in &en.get_device_collection(Direction::Capture).map_err(|e| anyhow!("{e}"))? {
        let Ok(dev) = dev else { continue };
        let name = dev.get_friendlyname().unwrap_or_default();
        let ch = dev.get_iaudioclient().and_then(|c| c.get_mixformat()).map(|f| f.get_nchannels()).unwrap_or(2);
        inputs.push((name, ch));
    }
    let mut outputs = Vec::new();
    for dev in &en.get_device_collection(Direction::Render).map_err(|e| anyhow!("{e}"))? {
        let Ok(dev) = dev else { continue };
        outputs.push(dev.get_friendlyname().unwrap_or_default());
    }
    Ok(DeviceList { inputs, outputs })
}

fn find_device(name: &str, dir: Direction) -> Result<Device> {
    let en = DeviceEnumerator::new().map_err(|e| anyhow!("{e}"))?;
    for dev in &en.get_device_collection(dir).map_err(|e| anyhow!("{e}"))? {
        let Ok(dev) = dev else { continue };
        if dev.get_friendlyname().map(|n| n == name).unwrap_or(false) {
            return Ok(dev);
        }
    }
    en.get_default_device(dir).map_err(|e| anyhow!("dispositivo não encontrado: {e}"))
}

/// No modo compartilhado a taxa é a que está configurada no Windows para a saída.
pub fn resolve_sample_rate(cfg: &crate::engine::DeviceConfig) -> Result<u32> {
    if cfg.host == HOST_EXCLUSIVE {
        return Ok(cfg.sample_rate);
    }
    let _ = initialize_mta();
    let dev = find_device(&cfg.output, Direction::Render)?;
    let fmt = dev.get_iaudioclient().and_then(|c| c.get_mixformat()).map_err(|e| anyhow!("{e}"))?;
    Ok(fmt.get_samplespersec())
}

// ------------------------------------------------------------------ formatos

#[derive(Clone, Copy, Debug)]
enum Sample {
    F32,
    I16,
    I24, // 3 bytes
    I32, // 4 bytes (24 ou 32 bits válidos)
}

impl Sample {
    fn from_format(f: &WaveFormat) -> Result<Self> {
        let st = f.get_subformat().map_err(|e| anyhow!("{e}"))?;
        Ok(match (st, f.get_bitspersample()) {
            (SampleType::Float, 32) => Sample::F32,
            (SampleType::Int, 16) => Sample::I16,
            (SampleType::Int, 24) => Sample::I24,
            (SampleType::Int, 32) => Sample::I32,
            (t, b) => bail!("formato de amostra não suportado: {t} {b} bits"),
        })
    }
    fn bytes(self) -> usize {
        match self {
            Sample::I16 => 2,
            Sample::I24 => 3,
            Sample::F32 | Sample::I32 => 4,
        }
    }
    #[inline]
    fn decode(self, b: &[u8]) -> f32 {
        match self {
            Sample::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Sample::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            Sample::I24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            Sample::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        }
    }
    #[inline]
    fn encode(self, x: f32, out: &mut [u8]) {
        let x = x.clamp(-1.0, 1.0);
        match self {
            Sample::F32 => out[..4].copy_from_slice(&x.to_le_bytes()),
            Sample::I16 => out[..2].copy_from_slice(&((x * 32767.0) as i16).to_le_bytes()),
            Sample::I24 => {
                let v = ((x * 8_388_607.0) as i32).to_le_bytes();
                out[..3].copy_from_slice(&v[..3]);
            }
            Sample::I32 => out[..4].copy_from_slice(&((x as f64 * 2_147_483_647.0) as i32).to_le_bytes()),
        }
    }
}

/// Um cliente WASAPI aberto e pronto para começar.
struct Opened {
    client: AudioClient,
    format: WaveFormat,
    sample: Sample,
    period: u32,
    note: String,
}

fn win_code(e: &WasapiError) -> Option<windows::core::HRESULT> {
    match e {
        WasapiError::Windows(w) => Some(w.code()),
        _ => None,
    }
}

fn explain(e: WasapiError, what: &str) -> anyhow::Error {
    use windows::Win32::Media::Audio::{AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_UNSUPPORTED_FORMAT};
    match win_code(&e) {
        Some(c) if c == AUDCLNT_E_DEVICE_IN_USE => anyhow!(
            "{what}: a placa está em uso exclusivo por outro programa. Feche-o ou use o driver \"{HOST_LOW}\"."
        ),
        Some(c) if c == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => anyhow!(
            "{what}: o Windows não permite modo exclusivo nesta placa. Em Configurações de som > Propriedades do dispositivo > Avançado, marque \"Permitir que aplicativos assumam controle exclusivo\", ou use \"{HOST_LOW}\"."
        ),
        Some(c) if c == AUDCLNT_E_UNSUPPORTED_FORMAT => anyhow!("{what}: a placa não aceita esse formato ou taxa de amostragem."),
        _ => anyhow!("{what}: {e}"),
    }
}

/// Modo compartilhado de baixa latência (IAudioClient3), com recuo para o normal.
fn open_shared(dev: &Device, dir: Direction, sr: u32, want_frames: u32) -> Result<Opened> {
    let label = if dir == Direction::Render { "saída" } else { "entrada" };
    let mut client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
    let mix = client.get_mixformat().map_err(|e| explain(e, label))?;
    let mix_sr = mix.get_samplespersec();

    if mix_sr == sr {
        if let Ok(p) = client.get_shared_mode_engine_period(&mix) {
            let fund = p.fundamental.max(1);
            let want = if want_frames == 0 { p.min } else { want_frames };
            let frames = (want.div_ceil(fund) * fund).clamp(p.min, p.max.max(p.min));
            if client.initialize_shared_audio_stream(&mix, TimingMode::Events, frames).is_ok() {
                let ms = frames as f32 * 1000.0 / sr as f32;
                let note = if p.min < p.default {
                    format!("{label}: blocos de {frames} amostras ({ms:.1} ms)")
                } else {
                    format!("{label}: o driver só oferece blocos de {frames} amostras ({ms:.1} ms)")
                };
                return Ok(Opened { sample: Sample::from_format(&mix)?, client, format: mix, period: frames, note });
            }
            // A tentativa pode deixar o cliente em estado inválido: pega outro.
            client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
        }
    }

    // Recuo: modo compartilhado normal (~10 ms), convertendo a taxa se preciso.
    let (fmt, autoconvert) = if mix_sr == sr {
        (mix, false)
    } else {
        (WaveFormat::new(32, 32, SampleType::Float, sr as usize, mix.get_nchannels() as usize, None), true)
    };
    client
        .initialize_client(&fmt, dir, StreamMode::EventsShared { autoconvert, buffer_duration_hns: 0 }, None)
        .map_err(|e| explain(e, label))?;
    let period = client.get_buffer_size().map_err(|e| explain(e, label))? / 2;
    let note = if autoconvert {
        format!("{label}: modo normal (~10 ms), porque o Windows está a {mix_sr} Hz e o resto a {sr} Hz; deixe as duas placas na mesma taxa nas configurações de som")
    } else {
        format!("{label}: este driver não oferece blocos menores (~10 ms)")
    };
    Ok(Opened { sample: Sample::from_format(&fmt)?, client, format: fmt, period: period.max(1), note })
}

/// Modo exclusivo, com o tamanho de bloco pedido.
fn open_exclusive(dev: &Device, dir: Direction, sr: u32, want_frames: u32) -> Result<Opened> {
    use windows::Win32::Media::Audio::AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED;
    let label = if dir == Direction::Render { "saída" } else { "entrada" };
    let client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
    let mix_ch = client.get_mixformat().map(|f| f.get_nchannels() as usize).unwrap_or(2);
    let candidates = [
        (32, 32, SampleType::Float),
        (32, 32, SampleType::Int),
        (32, 24, SampleType::Int),
        (24, 24, SampleType::Int),
        (16, 16, SampleType::Int),
    ];
    let mut chosen = None;
    'outer: for ch in [mix_ch, 2, 1] {
        for (store, valid, st) in candidates.iter() {
            let wf = WaveFormat::new(*store, *valid, *st, sr as usize, ch, None);
            if let Ok(ok) = client.is_supported_exclusive_with_quirks(&wf) {
                chosen = Some(ok);
                break 'outer;
            }
        }
    }
    let fmt = chosen.ok_or_else(|| anyhow!("{label}: a placa não aceita {sr} Hz no modo exclusivo. Tente outra taxa."))?;
    let sample = Sample::from_format(&fmt)?;
    let want = if want_frames == 0 { 128 } else { want_frames };
    let period = client
        .calculate_aligned_period_near(calculate_period_100ns(want as i64, sr as i64), Some(128), &fmt)
        .map_err(|e| explain(e, label))?;
    let mut client = client;
    match client.initialize_client(&fmt, dir, StreamMode::EventsExclusive { period_hns: period }, None) {
        Ok(()) => {}
        Err(e) if win_code(&e) == Some(AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED) => {
            // O driver pede outro alinhamento: usa o tamanho que ele sugeriu.
            let frames = client.get_buffer_size().map_err(|e| explain(e, label))?;
            let aligned = calculate_period_100ns(frames as i64, sr as i64);
            client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
            client
                .initialize_client(&fmt, dir, StreamMode::EventsExclusive { period_hns: aligned }, None)
                .map_err(|e| explain(e, label))?;
        }
        Err(e) => return Err(explain(e, label)),
    }
    let frames = client.get_buffer_size().map_err(|e| explain(e, label))?;
    let ms = frames as f32 * 1000.0 / sr as f32;
    Ok(Opened { client, format: fmt, sample, period: frames, note: format!("{label}: exclusivo, blocos de {frames} amostras ({ms:.1} ms)") })
}

fn open(cfg_host: &str, dev: &Device, dir: Direction, sr: u32, want: u32) -> Result<Opened> {
    if cfg_host == HOST_EXCLUSIVE {
        open_exclusive(dev, dir, sr, want)
    } else {
        open_shared(dev, dir, sr, want)
    }
}

/// Prioridade de áudio profissional do Windows para a thread atual.
fn boost_thread() {
    use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
    let mut idx = 0u32;
    let _ = unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut idx) };
}

// ------------------------------------------------------------------ streams

pub struct Streams {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    pub period: u32,
    pub in_channels: u16,
    pub out_channels: u16,
    pub note: String,
}

impl Drop for Streams {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

struct Info {
    channels: u16,
    period: u32,
    note: String,
}

pub fn start(
    cfg: &crate::engine::DeviceConfig,
    sr: u32,
    mut input: Producer<f32>,
    mut out: Box<OutState>,
    stats: Arc<Stats>,
) -> Result<Streams> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut streams = Streams { stop: stop.clone(), threads: Vec::new(), period: 0, in_channels: 0, out_channels: 0, note: String::new() };

    // ---- entrada
    let (tx, rx) = mpsc::channel::<Result<Info, String>>();
    {
        let (host, name, want, sel) = (cfg.host.clone(), cfg.input.clone(), cfg.buffer, cfg.input_channel);
        let (stop, stats) = (stop.clone(), stats.clone());
        streams.threads.push(std::thread::Builder::new().name("corrosion-entrada".into()).spawn(move || {
            let _ = initialize_mta();
            boost_thread();
            let setup = (|| -> Result<_> {
                let dev = find_device(&name, Direction::Capture)?;
                let o = open(&host, &dev, Direction::Capture, sr, want)?;
                let h = o.client.set_get_eventhandle().map_err(|e| anyhow!("{e}"))?;
                let cap = o.client.get_audiocaptureclient().map_err(|e| anyhow!("{e}"))?;
                let frames = o.client.get_buffer_size().map_err(|e| anyhow!("{e}"))? as usize;
                Ok((o, h, cap, frames))
            })();
            let (o, h, cap, frames) = match setup {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Err(format!("{e:#}")));
                    return;
                }
            };
            let ch = o.format.get_nchannels() as usize;
            let bps = o.sample.bytes();
            let ba = o.format.get_blockalign() as usize;
            let sel = sel.min(ch - 1);
            let mut buf = vec![0u8; frames * ba * 2];
            if let Err(e) = o.client.start_stream() {
                let _ = tx.send(Err(format!("{e}")));
                return;
            }
            let _ = tx.send(Ok(Info { channels: ch as u16, period: o.period, note: o.note.clone() }));
            let exclusive = host == HOST_EXCLUSIVE;
            while !stop.load(Ordering::Relaxed) {
                if h.wait_for_event(200).is_err() {
                    continue;
                }
                loop {
                    if !exclusive {
                        match cap.get_next_packet_size() {
                            Ok(Some(0)) => break,
                            Ok(_) => {}
                            Err(_) => {
                                stats.stream_error.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    let n = match cap.read_from_device(&mut buf) {
                        Ok((n, _)) => n as usize,
                        Err(_) => {
                            stats.stream_error.store(true, Ordering::Relaxed);
                            break;
                        }
                    };
                    for f in 0..n {
                        let off = f * ba + sel * bps;
                        let _ = input.push(o.sample.decode(&buf[off..off + bps]));
                    }
                    if exclusive || n == 0 {
                        break;
                    }
                }
            }
            let _ = o.client.stop_stream();
        })?);
    }
    let info_in = match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(i)) => i,
        Ok(Err(e)) => bail!(e),
        Err(_) => bail!("a entrada não respondeu"),
    };

    // ---- saída
    let (tx, rx) = mpsc::channel::<Result<Info, String>>();
    {
        let (host, name, want) = (cfg.host.clone(), cfg.output.clone(), cfg.buffer);
        let (stop, stats) = (stop.clone(), stats.clone());
        streams.threads.push(std::thread::Builder::new().name("corrosion-saida".into()).spawn(move || {
            let _ = initialize_mta();
            boost_thread();
            let setup = (|| -> Result<_> {
                let dev = find_device(&name, Direction::Render)?;
                let o = open(&host, &dev, Direction::Render, sr, want)?;
                let h = o.client.set_get_eventhandle().map_err(|e| anyhow!("{e}"))?;
                let rc = o.client.get_audiorenderclient().map_err(|e| anyhow!("{e}"))?;
                let frames = o.client.get_buffer_size().map_err(|e| anyhow!("{e}"))? as usize;
                Ok((o, h, rc, frames))
            })();
            let (o, h, rc, frames) = match setup {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Err(format!("{e:#}")));
                    return;
                }
            };
            let exclusive = host == HOST_EXCLUSIVE;
            let ch = o.format.get_nchannels() as usize;
            let bps = o.sample.bytes();
            let ba = o.format.get_blockalign() as usize;
            let sample = o.sample;
            let mut bytes = vec![0u8; frames * ba];
            // No compartilhado o buffer pode ter vários blocos: mantém só 2 cheios
            // para a latência não crescer.
            let target = if exclusive { frames } else { (o.period as usize * 2).min(frames) };
            let prefill = if exclusive { frames } else { o.period as usize };
            if rc.write_to_device(&bytes[..prefill * ba], None).is_err() || o.client.start_stream().is_err() {
                let _ = tx.send(Err("não consegui iniciar a saída".into()));
                return;
            }
            let _ = tx.send(Ok(Info { channels: ch as u16, period: o.period, note: o.note.clone() }));
            while !stop.load(Ordering::Relaxed) {
                if h.wait_for_event(200).is_err() {
                    continue;
                }
                let n = if exclusive {
                    frames
                } else {
                    match o.client.get_current_padding() {
                        Ok(pad) => target.saturating_sub(pad as usize),
                        Err(_) => {
                            stats.stream_error.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                };
                if n == 0 {
                    continue;
                }
                let data = &mut bytes[..n * ba];
                out.render(n, |i, l, r| {
                    let fr = &mut data[i * ba..(i + 1) * ba];
                    if ch == 1 {
                        sample.encode(0.5 * (l + r), &mut fr[..bps]);
                    } else {
                        sample.encode(l, &mut fr[..bps]);
                        sample.encode(r, &mut fr[bps..2 * bps]);
                        for c in 2..ch {
                            sample.encode(0.0, &mut fr[c * bps..(c + 1) * bps]);
                        }
                    }
                });
                if rc.write_to_device(data, None).is_err() {
                    stats.stream_error.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let _ = o.client.stop_stream();
        })?);
    }
    let info_out = match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(i)) => i,
        Ok(Err(e)) => bail!(e),
        Err(_) => bail!("a saída não respondeu"),
    };

    streams.period = info_out.period.max(info_in.period);
    streams.in_channels = info_in.channels;
    streams.out_channels = info_out.channels;
    streams.note = format!("{}; {}", info_in.note, info_out.note);
    Ok(streams)
}
