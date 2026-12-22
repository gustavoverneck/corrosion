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
fn open_shared(dev: &Device, dir: Direction, sr: u32, want_frames: u32, timing: TimingMode) -> Result<Opened> {
    let label = if dir == Direction::Render { "saída" } else { "entrada" };
    let mut client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
    let mix = client.get_mixformat().map_err(|e| explain(e, label))?;
    let mix_sr = mix.get_samplespersec();

    if mix_sr == sr {
        // Só vale a pena se o driver oferece blocos menores que o padrão. Se não
        // oferece, o modo normal (abaixo) dá a mesma latência com fila mais funda,
        // que aguenta atrasos do Windows sem perder som.
        if let Some(p) = client.get_shared_mode_engine_period(&mix).ok().filter(|p| p.min < p.default) {
            let fund = p.fundamental.max(1);
            let want = if want_frames == 0 { p.min } else { want_frames };
            let frames = (want.div_ceil(fund) * fund).clamp(p.min, p.max.max(p.min));
            if client.initialize_shared_audio_stream(&mix, timing, frames).is_ok() {
                let ms = frames as f32 * 1000.0 / sr as f32;
                let note = format!("{label}: blocos de {frames} amostras ({ms:.1} ms)");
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
        .initialize_client(
            &fmt,
            dir,
            match timing {
                // Fila de 40 ms: o Windows avisa a cada bloco (10 ms) e o Corrosion lê
                // tudo na hora, então a latência não muda; a folga só evita perder
                // som quando a thread de áudio acorda atrasada.
                TimingMode::Events => StreamMode::EventsShared { autoconvert, buffer_duration_hns: 400_000 },
                TimingMode::Polling => StreamMode::PollingShared { autoconvert, buffer_duration_hns: 400_000 },
            },
            None,
        )
        .map_err(|e| explain(e, label))?;
    let period = match client.get_device_period() {
        Ok((def, _)) if def > 0 => ((def as f64 * fmt.get_samplespersec() as f64 / 1e7).round() as u32).max(1),
        _ => client.get_buffer_size().map_err(|e| explain(e, label))? / 2,
    };
    let note = if autoconvert {
        format!("{label}: modo normal (~10 ms), porque o Windows está a {mix_sr} Hz e o resto a {sr} Hz; deixe as duas placas na mesma taxa nas configurações de som")
    } else {
        format!("{label}: este driver não oferece blocos menores (~10 ms)")
    };
    Ok(Opened { sample: Sample::from_format(&fmt)?, client, format: fmt, period: period.max(1), note })
}

/// Modo exclusivo, com o tamanho de bloco pedido.
fn open_exclusive(dev: &Device, dir: Direction, sr: u32, want_frames: u32, timing: TimingMode) -> Result<Opened> {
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
    // Em polling (saída do modo duplex) o buffer tem folga de 4 blocos; quem
    // controla a latência é o nível de preenchimento, mantido baixo pelo laço.
    let mode_for = |p: i64| match timing {
        TimingMode::Events => StreamMode::EventsExclusive { period_hns: p },
        TimingMode::Polling => StreamMode::PollingExclusive { buffer_duration_hns: 4 * p, period_hns: p },
    };
    let mut client = client;
    let mut period_used = period;
    match client.initialize_client(&fmt, dir, mode_for(period), None) {
        Ok(()) => {}
        Err(e) if win_code(&e) == Some(AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED) => {
            // O driver pede outro alinhamento: usa o tamanho que ele sugeriu.
            let frames = client.get_buffer_size().map_err(|e| explain(e, label))?;
            let aligned = calculate_period_100ns(frames as i64, sr as i64);
            client = dev.get_iaudioclient().map_err(|e| explain(e, label))?;
            client.initialize_client(&fmt, dir, mode_for(aligned), None).map_err(|e| explain(e, label))?;
            period_used = aligned;
        }
        Err(e) => return Err(explain(e, label)),
    }
    let frames = ((period_used as f64 * sr as f64 / 1e7).round() as u32).max(1);
    let ms = frames as f32 * 1000.0 / sr as f32;
    Ok(Opened { client, format: fmt, sample, period: frames, note: format!("{label}: exclusivo, blocos de {frames} amostras ({ms:.1} ms)") })
}

fn open(cfg_host: &str, dev: &Device, dir: Direction, sr: u32, want: u32, timing: TimingMode) -> Result<Opened> {
    if cfg_host == HOST_EXCLUSIVE {
        open_exclusive(dev, dir, sr, want, timing)
    } else {
        open_shared(dev, dir, sr, want, timing)
    }
}

/// Prioridade de áudio profissional do Windows para a thread atual.
fn boost_thread() {
    use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
    use windows::Win32::System::Threading::{AvSetMmThreadPriority, AVRT_PRIORITY_HIGH};
    let mut idx = 0u32;
    if let Ok(h) = unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut idx) } {
        let _ = unsafe { AvSetMmThreadPriority(h, AVRT_PRIORITY_HIGH) };
    }
    crate::dsp::no_denormals();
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

/// Codifica um quadro estéreo no formato da placa (mono soma os canais).
#[inline]
fn encode_frame(sample: Sample, ch: usize, bps: usize, fr: &mut [u8], l: f32, r: f32) {
    if ch == 1 {
        sample.encode(0.5 * (l + r), &mut fr[..bps]);
    } else {
        sample.encode(l, &mut fr[..bps]);
        sample.encode(r, &mut fr[bps..2 * bps]);
        for c in 2..ch {
            sample.encode(0.0, &mut fr[c * bps..(c + 1) * bps]);
        }
    }
}

type Returned = (String, Producer<f32>, Box<OutState>);

enum DuplexError {
    /// Não deu certo, mas os dados voltaram: dá para tentar o modo separado.
    Fallback(Returned),
    /// Não dá para continuar (a placa travou ao abrir).
    Fatal(anyhow::Error),
}

/// Tenta o modo duplex sincronizado; se não der, usa duas threads (entrada e saída separadas).
pub fn start(cfg: &crate::engine::DeviceConfig, sr: u32, input: Producer<f32>, out: Box<OutState>, stats: Arc<Stats>) -> Result<Streams> {
    match start_duplex(cfg, sr, input, out, stats.clone()) {
        Ok(s) => Ok(s),
        Err(DuplexError::Fatal(e)) => Err(e),
        Err(DuplexError::Fallback((why, input, mut out))) => {
            out.set_safety(cfg.safety);
            let mut s = start_separate(cfg, sr, input, out, stats)?;
            s.note = format!("{}; modo sincronizado indisponível ({why})", s.note);
            Ok(s)
        }
    }
}

/// Duplex sincronizado: uma thread acorda quando chega a entrada, processa na
/// hora e escreve na saída, mantendo o buffer de saída no mínimo. Elimina a
/// espera entre as threads de entrada e saída (cerca de meio bloco + margem).
fn start_duplex(
    cfg: &crate::engine::DeviceConfig,
    sr: u32,
    input: Producer<f32>,
    out: Box<OutState>,
    stats: Arc<Stats>,
) -> std::result::Result<Streams, DuplexError> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<std::result::Result<(Info, u16), Returned>>();
    let sel: Vec<usize> = std::iter::once(cfg.input_channel).chain(cfg.extra_channels.iter().copied()).collect();
    let (host, in_name, out_name, want, margin) = (cfg.host.clone(), cfg.input.clone(), cfg.output.clone(), cfg.buffer, cfg.safety);
    let stop2 = stop.clone();
    let spawned = std::thread::Builder::new().name("corrosion-duplex".into()).spawn(move || {
        duplex_thread(host, in_name, out_name, want, sel, margin, sr, input, out, stop2, stats, tx)
    });
    let handle = match spawned {
        Ok(h) => h,
        Err(e) => return Err(DuplexError::Fatal(anyhow!("não consegui criar a thread de áudio: {e}"))),
    };
    match rx.recv_timeout(Duration::from_secs(6)) {
        Ok(Ok((info, in_ch))) => Ok(Streams {
            stop,
            threads: vec![handle],
            period: info.period,
            in_channels: in_ch,
            out_channels: info.channels,
            note: format!("sincronizado; {}", info.note),
        }),
        Ok(Err(ret)) => {
            let _ = handle.join();
            Err(DuplexError::Fallback(ret))
        }
        Err(_) => {
            // A thread ficou presa abrindo a placa; ela sai sozinha quando destravar.
            stop.store(true, Ordering::Relaxed);
            Err(DuplexError::Fatal(anyhow!("a placa de som não respondeu. Feche outros programas de áudio e tente de novo")))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn duplex_thread(
    host: String,
    in_name: String,
    out_name: String,
    want: u32,
    sel: Vec<usize>,
    margin: usize,
    sr: u32,
    mut input: Producer<f32>,
    mut out: Box<OutState>,
    stop: Arc<AtomicBool>,
    stats: Arc<Stats>,
    tx: mpsc::Sender<std::result::Result<(Info, u16), Returned>>,
) {
    let _ = initialize_mta();
    boost_thread();
    let setup = (|| -> Result<_> {
        let cdev = find_device(&in_name, Direction::Capture)?;
        let rdev = find_device(&out_name, Direction::Render)?;
        let ci = open(&host, &cdev, Direction::Capture, sr, want, TimingMode::Events)?;
        let ro = open(&host, &rdev, Direction::Render, sr, want, TimingMode::Polling)?;
        let h = ci.client.set_get_eventhandle().map_err(|e| anyhow!("{e}"))?;
        let cap = ci.client.get_audiocaptureclient().map_err(|e| anyhow!("{e}"))?;
        let rc = ro.client.get_audiorenderclient().map_err(|e| anyhow!("{e}"))?;
        let cframes = ci.client.get_buffer_size().map_err(|e| anyhow!("{e}"))? as usize;
        let rframes = ro.client.get_buffer_size().map_err(|e| anyhow!("{e}"))? as usize;
        Ok((ci, ro, h, cap, rc, cframes, rframes))
    })();
    let (ci, ro, h, cap, rc, cframes, rframes) = match setup {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(Err((format!("{e:#}"), input, out)));
            return;
        }
    };
    let exclusive = host == HOST_EXCLUSIVE;
    let (cch, cbps, cba) = (ci.format.get_nchannels() as usize, ci.sample.bytes(), ci.format.get_blockalign() as usize);
    let (rch, rbps, rba) = (ro.format.get_nchannels() as usize, ro.sample.bytes(), ro.format.get_blockalign() as usize);
    // Canais capturados (o do instrumento e, na bateria microfonada, os outros).
    let sel: Vec<usize> = sel.iter().map(|&c| c.min(cch - 1)).collect();
    let rsample = ro.sample;
    // Nível mantido no buffer de saída logo após cada escrita: um bloco da maior
    // das duas direções + a margem. É isso que define a latência da saída.
    let target = (ci.period.max(ro.period) as usize + margin).min(rframes.saturating_sub(1)).max(1);
    let tolerance = (ci.period as usize / 2).max(32);
    let mut ibuf = vec![0u8; cframes * cba * 2];
    let mut obytes = vec![0u8; (rframes + 2 * cframes + target) * rba];
    // Bloco processado em ponto flutuante, antes do ajuste de deriva.
    let mut lf = vec![0.0f32; cframes * 2];
    let mut rf = vec![0.0f32; cframes * 2];
    // Margem automática: cresce quando a saída realmente esvazia (estalo).
    let base_target = target;
    let max_target = (base_target + 2 * ci.period.max(ro.period) as usize + 128).min(rframes.saturating_sub(1)).max(base_target);
    let mut target = target;
    let step_up = (ci.period as usize / 4).max(16);

    out.set_safety(0);
    let silence = vec![0u8; target * rba];
    if rc.write_to_device(&silence, None).is_err() || ro.client.start_stream().is_err() || ci.client.start_stream().is_err() {
        let _ = ro.client.stop_stream();
        let _ = ci.client.stop_stream();
        let _ = tx.send(Err(("não consegui iniciar as duas direções juntas".into(), input, out)));
        return;
    }
    let note = format!("{}; {}; saída com {} amostras na fila", ci.note, ro.note, target);
    let d = &stats.diag;
    d.period_in.store(ci.period, Ordering::Relaxed);
    d.period_out.store(ro.period, Ordering::Relaxed);
    d.target.store(target as u32, Ordering::Relaxed);
    let mut frames_done: u64 = 0;
    let mut last_write = std::time::Instant::now();
    let mut left_after_write = target;
    let mut last_wake: Option<std::time::Instant> = None;
    let _ = tx.send(Ok((Info { channels: rch as u16, period: ci.period.max(ro.period), note }, cch as u16)));

    'run: while !stop.load(Ordering::Relaxed) {
        if h.wait_for_event(200).is_err() {
            continue;
        }
        let now = std::time::Instant::now();
        if let Some(prev) = last_wake {
            d.max(&d.max_gap_us, now.duration_since(prev).as_micros() as u32);
        }
        last_wake = Some(now);
        loop {
            if !exclusive {
                match cap.get_next_packet_size() {
                    Ok(Some(0)) => break,
                    Ok(_) => {}
                    Err(_) => {
                        stats.stream_error.store(true, Ordering::Relaxed);
                        break 'run;
                    }
                }
            }
            let n = match cap.read_from_device(&mut ibuf) {
                Ok((n, info)) => {
                    if info.flags.data_discontinuity {
                        d.bump(&d.cap_discont);
                    }
                    n as usize
                }
                Err(_) => {
                    stats.stream_error.store(true, Ordering::Relaxed);
                    break 'run;
                }
            };
            if n == 0 {
                break;
            }
            for f in 0..n {
                // Só quadros inteiros, para os canais não se desalinharem.
                if input.slots() < sel.len() {
                    break;
                }
                for &c in &sel {
                    let off = f * cba + c * cbps;
                    let _ = input.push(ci.sample.decode(&ibuf[off..off + cbps]));
                }
            }
            let pad = match ro.client.get_current_padding() {
                Ok(p) => p as usize,
                Err(_) => {
                    stats.stream_error.store(true, Ordering::Relaxed);
                    break 'run;
                }
            };
            frames_done += n as u64;
            if frames_done > sr as u64 {
                d.warm.store(true, Ordering::Relaxed);
            }
            if d.warm.load(Ordering::Relaxed) {
                d.min_pad.fetch_min(pad as u32, Ordering::Relaxed);
            }
            if pad == 0 {
                // A fila zerou. Só é falha audível se o Windows precisou de mais
                // do que havia: compara o tempo desde a última escrita com o que
                // tinha ficado na fila (com folga de meio bloco).
                let needed = last_write.elapsed().as_secs_f64() * sr as f64;
                if needed > (left_after_write + ro.period as usize / 2) as f64 {
                    d.bump(&d.out_dry);
                    // Faltou áudio de verdade: aumenta um pouco a margem para não repetir.
                    if d.warm.load(Ordering::Relaxed) && target < max_target {
                        target = (target + step_up).min(max_target);
                        d.target.store(target as u32, Ordering::Relaxed);
                        d.auto_margin.store((target - base_target) as u32, Ordering::Relaxed);
                    }
                } else {
                    d.bump(&d.out_low);
                    // A fila zerou: mesmo que tenha dado tempo, está no limite. Placas
                    // que puxam o áudio em blocos grandes (saída HDMI/DisplayPort da
                    // placa de vídeo, por exemplo) esvaziam a fila de uma vez e
                    // estalam assim. Aumenta a margem aos poucos até parar de zerar.
                    if d.warm.load(Ordering::Relaxed) && target < max_target {
                        target = (target + (step_up / 2).max(16)).min(max_target);
                        d.target.store(target as u32, Ordering::Relaxed);
                        d.auto_margin.store((target - base_target) as u32, Ordering::Relaxed);
                    }
                }
            }
            // Correção de deriva: relógios de placas diferentes andam em ritmos
            // levemente diferentes. Mantém o nível perto do alvo encolhendo ou
            // esticando o bloco aos poucos (interpolação), nunca cortando ou
            // inserindo silêncio: um degrau na onda é um estalo; uma variação de
            // afinação de 1 ms, não se ouve.
            let n = n.min(lf.len());
            out.render(n, |i, l, r| {
                lf[i] = l;
                rf[i] = r;
            });
            let after = pad + n;
            let gentle = (n / 48).max(1);
            let m = if after > target + tolerance {
                d.bump(&d.resync_drop);
                n - (after - target).min(gentle).min(n.saturating_sub(2))
            } else if after + tolerance < target {
                d.bump(&d.resync_insert);
                // Fila baixa demais: corrige mais rápido (risco de esvaziar).
                let urgent = after < ro.period as usize;
                n + (target - after).min(if urgent { (n / 8).max(1) } else { gentle })
            } else {
                n
            };
            let m = m.min(obytes.len() / rba);
            for j in 0..m {
                // Mesma primeira e última amostra: o bloco continua emendado no vizinho.
                let (l, r) = if m == n || n < 2 || m < 2 {
                    (lf[j.min(n - 1)], rf[j.min(n - 1)])
                } else {
                    let t = j as f32 * (n - 1) as f32 / (m - 1) as f32;
                    let i = t as usize;
                    let fr = t - i as f32;
                    let i1 = (i + 1).min(n - 1);
                    (lf[i] + (lf[i1] - lf[i]) * fr, rf[i] + (rf[i1] - rf[i]) * fr)
                };
                encode_frame(rsample, rch, rbps, &mut obytes[j * rba..(j + 1) * rba], l, r);
            }
            let space = rframes - pad.min(rframes);
            let count = m.min(space);
            if count > 0 && rc.write_to_device(&obytes[..count * rba], None).is_err() {
                stats.stream_error.store(true, Ordering::Relaxed);
                break 'run;
            }
            last_write = std::time::Instant::now();
            left_after_write = pad + count;
            if exclusive {
                break;
            }
        }
    }
    let _ = ci.client.stop_stream();
    let _ = ro.client.stop_stream();
}

fn start_separate(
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
        let sel: Vec<usize> = std::iter::once(cfg.input_channel).chain(cfg.extra_channels.iter().copied()).collect();
        let (host, name, want) = (cfg.host.clone(), cfg.input.clone(), cfg.buffer);
        let (stop, stats) = (stop.clone(), stats.clone());
        streams.threads.push(std::thread::Builder::new().name("corrosion-entrada".into()).spawn(move || {
            let _ = initialize_mta();
            boost_thread();
            let setup = (|| -> Result<_> {
                let dev = find_device(&name, Direction::Capture)?;
                let o = open(&host, &dev, Direction::Capture, sr, want, TimingMode::Events)?;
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
            let sel: Vec<usize> = sel.iter().map(|&c| c.min(ch - 1)).collect();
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
                        Ok((n, info)) => {
                            if info.flags.data_discontinuity {
                                stats.diag.bump(&stats.diag.cap_discont);
                            }
                            n as usize
                        }
                        Err(_) => {
                            stats.stream_error.store(true, Ordering::Relaxed);
                            break;
                        }
                    };
                    for f in 0..n {
                        if input.slots() < sel.len() {
                            break;
                        }
                        for &c in &sel {
                            let off = f * ba + c * bps;
                            let _ = input.push(o.sample.decode(&buf[off..off + bps]));
                        }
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
                let o = open(&host, &dev, Direction::Render, sr, want, TimingMode::Events)?;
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
                out.render(n, |i, l, r| encode_frame(sample, ch, bps, &mut data[i * ba..(i + 1) * ba], l, r));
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
