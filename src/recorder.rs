//! Gravação. A thread de áudio só copia amostras para uma fila sem lock; uma
//! thread separada escreve os arquivos.
//!
//! Durante a gravação tudo vai para WAV (rápido e à prova de queda: se o
//! programa fechar no meio, o WAV continua lá). Ao parar, se o formato pedido
//! for FLAC ou MP3, o WAV é convertido e apagado.

use crate::params::AtomicF32;
use anyhow::{anyhow, Context, Result};
use rtrb::Consumer;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Valores por quadro na fila: direto, instrumento L/R, mix L/R.
pub const FRAME: usize = 5;
/// ~5 s de folga a 48 kHz: a thread de gravação pode atrasar sem perder áudio.
pub const RING: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Format {
    #[default]
    Wav,
    Flac,
    Mp3,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Wav, Format::Flac, Format::Mp3];
    pub fn label(self) -> &'static str {
        match self {
            Format::Wav => "WAV",
            Format::Flac => "FLAC",
            Format::Mp3 => "MP3",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Format::Wav => "Sem perdas e sem compressão. Melhor para editar e mixar.",
            Format::Flac => "Sem perdas e uns 40% menor que o WAV.",
            Format::Mp3 => "Com perdas, bem pequeno. Bom para mandar para alguém.",
        }
    }
}

/// Resolução do WAV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WavBits {
    I16,
    I24,
    F32,
}

impl WavBits {
    pub const ALL: [WavBits; 3] = [WavBits::I16, WavBits::I24, WavBits::F32];
    pub fn label(self) -> &'static str {
        match self {
            WavBits::I16 => "16 bits",
            WavBits::I24 => "24 bits",
            WavBits::F32 => "32 bits float",
        }
    }
}

/// O que gravar. Cada fonte ligada vira um arquivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sources {
    /// Tudo o que sai nos fones: instrumento, bateria e looper.
    pub mix: bool,
    /// Só o instrumento com os efeitos (sem bateria nem looper).
    pub instrument: bool,
    /// O sinal cru da placa, sem efeitos: para refazer o timbre depois (reamp).
    pub direct: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecSettings {
    pub format: Format,
    pub wav_bits: WavBits,
    /// 16 ou 24.
    pub flac_bits: u16,
    /// 128, 192, 256 ou 320.
    pub mp3_kbps: u32,
    pub sources: Sources,
    /// Grava em mono (instrumento e mix somados num canal só).
    pub mono: bool,
    /// Começa o ritmo junto com a gravação.
    pub start_rhythm: bool,
}

impl Default for RecSettings {
    fn default() -> Self {
        Self {
            format: Format::Wav,
            wav_bits: WavBits::I24,
            flac_bits: 24,
            mp3_kbps: 256,
            sources: Sources { mix: true, instrument: false, direct: false },
            mono: false,
            start_rhythm: false,
        }
    }
}

impl RecSettings {
    /// Resumo curto, ex.: "WAV 24 bits · estéreo".
    pub fn summary(&self) -> String {
        let q = match self.format {
            Format::Wav => self.wav_bits.label().to_string(),
            Format::Flac => format!("{} bits", self.flac_bits),
            Format::Mp3 => format!("{} kbps", self.mp3_kbps),
        };
        format!("{} {q}", self.format.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Src {
    Mix,
    Instrument,
    Direct,
}

impl Src {
    fn suffix(self) -> &'static str {
        match self {
            Src::Mix => "mix",
            Src::Instrument => "instrumento",
            Src::Direct => "direto",
        }
    }
}

/// O que a interface lê para mostrar o andamento.
#[derive(Default)]
pub struct RecStatus {
    pub recording: AtomicBool,
    pub converting: AtomicBool,
    /// Quadros gravados na tomada atual.
    pub frames: AtomicU64,
    /// Tamanho atual dos arquivos (estimado durante a gravação).
    pub bytes: AtomicU64,
    /// Quadros perdidos porque o disco não deu conta (deveria ficar em 0).
    pub dropped: AtomicU32,
    pub peak: AtomicF32Zero,
}

pub struct AtomicF32Zero(pub AtomicF32);
impl Default for AtomicF32Zero {
    fn default() -> Self {
        Self(AtomicF32::new(0.0))
    }
}
impl std::ops::Deref for AtomicF32Zero {
    type Target = AtomicF32;
    fn deref(&self) -> &AtomicF32 {
        &self.0
    }
}

pub enum Event {
    /// Gravação terminou; arquivos prontos.
    Saved(Vec<PathBuf>),
    Failed(String),
}

enum Msg {
    Start { settings: RecSettings, folder: PathBuf, base: String },
    Stop,
    Quit,
}

pub struct Recorder {
    tx: Sender<Msg>,
    events: Receiver<Event>,
    pub status: Arc<RecStatus>,
    pub sample_rate: u32,
}

impl Recorder {
    /// `flag` é lido pela thread de áudio: só copia amostras com ele ligado.
    pub fn spawn(cons: Consumer<f32>, sr: u32, flag: Arc<AtomicBool>, dropped: Arc<AtomicU32>) -> Self {
        let (tx, rx) = channel();
        let (etx, events) = channel();
        let status = Arc::new(RecStatus::default());
        let st = status.clone();
        std::thread::Builder::new()
            .name("gravação".into())
            .spawn(move || writer_thread(cons, rx, etx, st, sr, flag, dropped))
            .expect("thread de gravação");
        Self { tx, events, status, sample_rate: sr }
    }

    pub fn start(&self, settings: &RecSettings, folder: &Path, base: &str) -> Result<()> {
        let s = settings.sources;
        if !(s.mix || s.instrument || s.direct) {
            return Err(anyhow!("Escolha pelo menos uma fonte para gravar."));
        }
        std::fs::create_dir_all(folder).with_context(|| format!("criando a pasta {}", folder.display()))?;
        self.tx
            .send(Msg::Start { settings: settings.clone(), folder: folder.to_path_buf(), base: base.to_string() })
            .map_err(|_| anyhow!("a gravação parou de responder"))
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Msg::Stop);
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn busy(&self) -> bool {
        self.status.recording.load(Ordering::Relaxed) || self.status.converting.load(Ordering::Relaxed)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // A thread termina sozinha (inclusive a conversão em andamento).
        let _ = self.tx.send(Msg::Quit);
    }
}

struct Take {
    settings: RecSettings,
    files: Vec<(Src, PathBuf, hound::WavWriter<BufWriter<File>>)>,
    /// Arquivos finais (depois da conversão).
    finals: Vec<PathBuf>,
    channels: u16,
}

fn writer_thread(
    mut cons: Consumer<f32>,
    rx: Receiver<Msg>,
    events: Sender<Event>,
    status: Arc<RecStatus>,
    sr: u32,
    flag: Arc<AtomicBool>,
    dropped: Arc<AtomicU32>,
) {
    let mut take: Option<Take> = None;
    let mut quit = false;
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Msg::Quit),
        };
        // Descarrega a fila sempre (fora da gravação, só descarta).
        drain(&mut cons, &mut take, &status);
        status.dropped.store(dropped.load(Ordering::Relaxed), Ordering::Relaxed);
        match msg {
            Some(Msg::Start { settings, folder, base }) => {
                if take.is_some() {
                    continue;
                }
                match open_take(&settings, &folder, &base, sr) {
                    Ok(t) => {
                        status.frames.store(0, Ordering::Relaxed);
                        status.bytes.store(0, Ordering::Relaxed);
                        dropped.store(0, Ordering::Relaxed);
                        take = Some(t);
                        status.recording.store(true, Ordering::Relaxed);
                        flag.store(true, Ordering::Release);
                    }
                    Err(e) => {
                        let _ = events.send(Event::Failed(format!("{e:#}")));
                    }
                }
            }
            Some(Msg::Stop) | Some(Msg::Quit) => {
                if matches!(msg, Some(Msg::Quit)) {
                    quit = true;
                }
                if take.is_some() {
                    flag.store(false, Ordering::Release);
                    // O que a thread de áudio já colocou na fila ainda entra no arquivo.
                    std::thread::sleep(Duration::from_millis(30));
                    drain(&mut cons, &mut take, &status);
                    status.recording.store(false, Ordering::Relaxed);
                    let t = take.take().unwrap();
                    status.converting.store(true, Ordering::Relaxed);
                    let ev = match finish_take(t, sr) {
                        Ok(paths) => Event::Saved(paths),
                        Err(e) => Event::Failed(format!("{e:#}")),
                    };
                    status.converting.store(false, Ordering::Relaxed);
                    let _ = events.send(ev);
                }
                if quit {
                    return;
                }
            }
            None => {}
        }
    }
}

fn open_take(settings: &RecSettings, folder: &Path, base: &str, sr: u32) -> Result<Take> {
    let mut srcs = Vec::new();
    if settings.sources.mix {
        srcs.push(Src::Mix);
    }
    if settings.sources.instrument {
        srcs.push(Src::Instrument);
    }
    if settings.sources.direct {
        srcs.push(Src::Direct);
    }
    let channels = if settings.mono { 1 } else { 2 };
    let several = srcs.len() > 1;
    let mut files = Vec::new();
    let mut finals = Vec::new();
    for src in srcs {
        let stem = if several { format!("{base} - {}", src.suffix()) } else { base.to_string() };
        let final_path = unique(folder.join(format!("{stem}.{}", settings.format.ext())));
        let ch = if src == Src::Direct { 1 } else { channels };
        let (path, spec) = if settings.format == Format::Wav {
            let (bits, fmt) = match settings.wav_bits {
                WavBits::I16 => (16, hound::SampleFormat::Int),
                WavBits::I24 => (24, hound::SampleFormat::Int),
                WavBits::F32 => (32, hound::SampleFormat::Float),
            };
            (final_path.clone(), hound::WavSpec { channels: ch, sample_rate: sr, bits_per_sample: bits, sample_format: fmt })
        } else {
            // WAV temporário em float: nada se perde antes da conversão.
            let tmp = final_path.with_extension(format!("{}.gravando.wav", settings.format.ext()));
            (tmp, hound::WavSpec { channels: ch, sample_rate: sr, bits_per_sample: 32, sample_format: hound::SampleFormat::Float })
        };
        let w = hound::WavWriter::create(&path, spec).with_context(|| format!("criando {}", path.display()))?;
        files.push((src, path, w));
        finals.push(final_path);
    }
    Ok(Take { settings: settings.clone(), files, finals, channels })
}

/// Evita sobrescrever: "nome.wav" → "nome (2).wav".
fn unique(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for n in 2.. {
        let c = p.with_file_name(format!("{stem} ({n}).{ext}"));
        if !c.exists() {
            return c;
        }
    }
    unreachable!()
}

fn drain(cons: &mut Consumer<f32>, take: &mut Option<Take>, status: &RecStatus) {
    let avail = cons.slots() / FRAME * FRAME;
    if avail == 0 {
        return;
    }
    let Ok(chunk) = cons.read_chunk(avail) else { return };
    if let Some(t) = take.as_mut() {
        let (a, b) = chunk.as_slices();
        let mut frames = 0u64;
        let mut peak = status.peak.get();
        let mut it = a.iter().chain(b.iter()).copied();
        let mono = t.channels == 1;
        let mut failed = None;
        while let (Some(d), Some(il), Some(ir), Some(ml), Some(mr)) = (it.next(), it.next(), it.next(), it.next(), it.next()) {
            frames += 1;
            peak = peak.max(ml.abs()).max(mr.abs());
            for (src, _, w) in t.files.iter_mut() {
                let (l, r) = match src {
                    Src::Mix => (ml, mr),
                    Src::Instrument => (il, ir),
                    Src::Direct => (d, d),
                };
                let res = if *src == Src::Direct {
                    write_sample(w, &t.settings, d)
                } else if mono {
                    write_sample(w, &t.settings, 0.5 * (l + r))
                } else {
                    write_sample(w, &t.settings, l).and_then(|_| write_sample(w, &t.settings, r))
                };
                if let Err(e) = res {
                    failed = Some(e);
                }
            }
        }
        if let Some(e) = failed {
            eprintln!("erro gravando: {e}");
        }
        status.peak.set(peak);
        status.frames.fetch_add(frames, Ordering::Relaxed);
        let per_frame: u64 = t.files.iter().map(|(_, _, w)| (w.spec().channels as u64) * (w.spec().bits_per_sample as u64 / 8)).sum();
        status.bytes.store(status.frames.load(Ordering::Relaxed) * per_frame, Ordering::Relaxed);
    }
    chunk.commit_all();
}

fn write_sample(w: &mut hound::WavWriter<BufWriter<File>>, s: &RecSettings, v: f32) -> std::result::Result<(), hound::Error> {
    let v = v.clamp(-1.0, 1.0);
    let spec = w.spec();
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, _) => w.write_sample(v),
        (_, 16) => w.write_sample((v * 32767.0).round() as i16),
        _ => {
            let _ = s;
            w.write_sample((v * 8_388_607.0).round() as i32)
        }
    }
}

fn finish_take(t: Take, sr: u32) -> Result<Vec<PathBuf>> {
    let Take { settings, files, finals, .. } = t;
    let mut out = Vec::new();
    for ((_, tmp, w), final_path) in files.into_iter().zip(finals) {
        w.finalize().with_context(|| format!("fechando {}", tmp.display()))?;
        match settings.format {
            Format::Wav => {}
            Format::Flac => {
                wav_to_flac(&tmp, &final_path, settings.flac_bits as usize)?;
                let _ = std::fs::remove_file(&tmp);
            }
            Format::Mp3 => {
                wav_to_mp3(&tmp, &final_path, settings.mp3_kbps, sr)?;
                let _ = std::fs::remove_file(&tmp);
            }
        }
        out.push(final_path);
    }
    Ok(out)
}

// ------------------------------------------------------------------ conversão

/// Lê o WAV float temporário aos poucos, já convertendo para inteiros.
struct WavSource {
    rd: hound::WavReader<BufReader<File>>,
    channels: usize,
    bits: usize,
    sr: usize,
    buf: Vec<i32>,
}

impl flacenc::source::Source for WavSource {
    fn channels(&self) -> usize {
        self.channels
    }
    fn bits_per_sample(&self) -> usize {
        self.bits
    }
    fn sample_rate(&self) -> usize {
        self.sr
    }
    fn read_samples<F: flacenc::source::Fill>(&mut self, block: usize, dest: &mut F) -> std::result::Result<usize, flacenc::error::SourceError> {
        let scale = ((1i64 << (self.bits - 1)) - 1) as f32;
        self.buf.clear();
        for s in self.rd.samples::<f32>().take(block * self.channels) {
            let v = s.unwrap_or(0.0).clamp(-1.0, 1.0);
            self.buf.push((v * scale).round() as i32);
        }
        dest.fill_interleaved(&self.buf)?;
        Ok(self.buf.len() / self.channels)
    }
}

pub fn wav_to_flac(src: &Path, dst: &Path, bits: usize) -> Result<()> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let rd = hound::WavReader::open(src).with_context(|| format!("abrindo {}", src.display()))?;
    let spec = rd.spec();
    let bits = if bits == 16 { 16 } else { 24 };
    let source = WavSource { rd, channels: spec.channels as usize, bits, sr: spec.sample_rate as usize, buf: Vec::new() };
    let config = flacenc::config::Encoder::default().into_verified().map_err(|e| anyhow!("configuração FLAC: {e:?}"))?;
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).map_err(|e| anyhow!("codificando FLAC: {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|e| anyhow!("gerando FLAC: {e:?}"))?;
    std::fs::write(dst, sink.as_slice()).with_context(|| format!("gravando {}", dst.display()))?;
    Ok(())
}

pub fn wav_to_mp3(src: &Path, dst: &Path, kbps: u32, sr: u32) -> Result<()> {
    use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, MonoPcm};
    use std::io::Write;
    let mut rd = hound::WavReader::open(src).with_context(|| format!("abrindo {}", src.display()))?;
    let ch = rd.spec().channels as u8;
    let mut b = Builder::new().ok_or_else(|| anyhow!("não consegui iniciar o codificador MP3"))?;
    b.set_num_channels(ch).map_err(|e| anyhow!("MP3: {e}"))?;
    b.set_sample_rate(sr).map_err(|e| anyhow!("MP3: {e}"))?;
    // MP3 só aceita até 48 kHz: taxas maiores são convertidas pelo próprio LAME.
    if sr > 48000 {
        b.set_output_sample_rate(std::num::NonZeroU32::new(48000)).map_err(|e| anyhow!("MP3: {e}"))?;
    }
    let rate = match kbps {
        0..=160 => Bitrate::Kbps128,
        161..=224 => Bitrate::Kbps192,
        225..=288 => Bitrate::Kbps256,
        _ => Bitrate::Kbps320,
    };
    b.set_brate(rate).map_err(|e| anyhow!("MP3: {e}"))?;
    b.set_quality(mp3lame_encoder::Quality::Best).map_err(|e| anyhow!("MP3: {e}"))?;
    let mut enc = b.build().map_err(|e| anyhow!("MP3: {e}"))?;
    let mut out = BufWriter::new(File::create(dst).with_context(|| format!("criando {}", dst.display()))?);
    let mut pcm: Vec<f32> = Vec::with_capacity(8192);
    let mut mp3: Vec<u8> = Vec::new();
    let mut samples = rd.samples::<f32>();
    loop {
        pcm.clear();
        for s in samples.by_ref().take(4096 * ch as usize) {
            pcm.push(s.unwrap_or(0.0).clamp(-1.0, 1.0));
        }
        if pcm.is_empty() {
            break;
        }
        mp3.clear();
        mp3.reserve(mp3lame_encoder::max_required_buffer_size(pcm.len() / ch as usize));
        let n = if ch == 1 { enc.encode(MonoPcm(&pcm[..]), mp3.spare_capacity_mut()) } else { enc.encode(InterleavedPcm(&pcm[..]), mp3.spare_capacity_mut()) }
            .map_err(|e| anyhow!("MP3: {e}"))?;
        // SAFETY: o codificador escreveu `n` bytes na capacidade reservada.
        unsafe { mp3.set_len(n) };
        out.write_all(&mp3)?;
    }
    mp3.clear();
    mp3.reserve(7200);
    let n = enc.flush::<FlushNoGap>(mp3.spare_capacity_mut()).map_err(|e| anyhow!("MP3: {e}"))?;
    // SAFETY: idem.
    unsafe { mp3.set_len(n) };
    out.write_all(&mp3)?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    fn record(settings: RecSettings, dir: &Path) -> Vec<PathBuf> {
        let (mut prod, cons) = RingBuffer::<f32>::new(RING);
        let flag = Arc::new(AtomicBool::new(false));
        let rec = Recorder::spawn(cons, 48000, flag.clone(), Arc::new(AtomicU32::new(0)));
        rec.start(&settings, dir, "teste").unwrap();
        while !flag.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
        }
        // 1 s de um Lá 440 Hz: direto = seno, instrumento = metade, mix = instrumento.
        for i in 0..48000 {
            let d = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
            while prod.slots() < FRAME {
                std::thread::sleep(Duration::from_millis(1));
            }
            for v in [d, d * 0.5, d * 0.5, d * 0.5, d * 0.5] {
                prod.push(v).unwrap();
            }
        }
        rec.stop();
        loop {
            match rec.poll() {
                Some(Event::Saved(p)) => return p,
                Some(Event::Failed(e)) => panic!("{e}"),
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("corrosion-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn records_wav_with_every_source() {
        let dir = tmpdir("wav");
        let s = RecSettings { sources: Sources { mix: true, instrument: true, direct: true }, ..Default::default() };
        let files = record(s, &dir);
        assert_eq!(files.len(), 3);
        let (direct, sr) = crate::chain::read_wav(files.iter().find(|p| p.to_string_lossy().contains("direto")).unwrap()).unwrap();
        assert_eq!(sr, 48000);
        assert_eq!(direct.len(), 1, "direto é mono");
        assert_eq!(direct[0].len(), 48000);
        let peak = direct[0].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.01, "pico {peak}");
        let (mix, _) = crate::chain::read_wav(files.iter().find(|p| p.to_string_lossy().contains("mix")).unwrap()).unwrap();
        assert_eq!(mix.len(), 2, "mix é estéreo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn converts_to_flac_and_mp3() {
        let dir = tmpdir("conv");
        for format in [Format::Flac, Format::Mp3] {
            let s = RecSettings { format, ..Default::default() };
            let files = record(s, &dir);
            assert_eq!(files.len(), 1);
            let f = &files[0];
            assert_eq!(f.extension().unwrap(), format.ext());
            let size = std::fs::metadata(f).unwrap().len();
            assert!(size > 1000, "{f:?} vazio ({size} bytes)");
            // O WAV temporário foi apagado.
            let left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains("gravando")).collect();
            assert!(left.is_empty(), "sobrou temporário: {left:?}");
            if format == Format::Flac {
                let mut rd = claxon::FlacReader::open(f).unwrap();
                assert_eq!(rd.streaminfo().sample_rate, 48000);
                let n = rd.samples().count();
                assert_eq!(n, 96000, "1 s estéreo");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
