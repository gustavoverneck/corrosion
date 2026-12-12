//! Descrição da cadeia (preset) e construção dos blocos a partir dela.
//!
//! Formatos lidos:
//! - `.nam`  — Neural Amp Modeler (amps, pedais, amp+caixa). WaveNet, LSTM e A2.
//! - `.wav`  — respostas ao impulso (IR) de caixas/gabinetes, mono ou estéreo.
//! - `.vst3` — plugins de efeito VST3 (o formato de plugin mais usado).

use crate::dsp::convolver::Convolver;
use crate::dsp::effects::BuiltinKind;
use crate::dsp::resample::resample;
use crate::dsp::{Processor, Smoothed};
use crate::engine::MAX_BLOCK;
use crate::params::{db_to_gain, ParamDef, SlotShared};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vst3_host::audio::AudioBuffers;
use vst3_host::realtime::{RealtimePluginRunner, RtControl};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum SlotKind {
    Nativo { efeito: BuiltinKind },
    Nam { arquivo: PathBuf },
    Ir { arquivo: PathBuf },
    Vst3 {
        arquivo: PathBuf,
        /// Valores normalizados (0..1) dos parâmetros alterados pelo usuário.
        #[serde(default)]
        parametros: Vec<(u32, f64)>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SlotSpec {
    #[serde(flatten)]
    pub kind: SlotKind,
    #[serde(default)]
    pub desligado: bool,
    #[serde(default)]
    pub valores: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub nome: String,
    #[serde(default)]
    pub ganho_entrada_db: f32,
    #[serde(default)]
    pub volume_saida_db: f32,
    #[serde(default)]
    pub blocos: Vec<SlotSpec>,
}

impl Default for Preset {
    fn default() -> Self {
        let b = |e| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado: false, valores: vec![] };
        Self {
            nome: "Inicial".into(),
            ganho_entrada_db: 0.0,
            volume_saida_db: -6.0,
            blocos: vec![
                b(BuiltinKind::Gate),
                b(BuiltinKind::Drive),
                b(BuiltinKind::CabSim),
                b(BuiltinKind::Delay),
                b(BuiltinKind::Reverb),
            ],
        }
    }
}

impl Preset {
    pub fn load(path: &Path) -> Result<Self> {
        let txt = std::fs::read_to_string(path).with_context(|| format!("lendo {}", path.display()))?;
        let mut p: Preset = serde_json::from_str(&txt).with_context(|| format!("preset inválido: {}", path.display()))?;
        // Caminhos relativos valem a partir da pasta do preset.
        let base = path.parent().unwrap_or(Path::new("."));
        for b in &mut p.blocos {
            if let SlotKind::Nam { arquivo } | SlotKind::Ir { arquivo } | SlotKind::Vst3 { arquivo, .. } = &mut b.kind {
                if arquivo.is_relative() {
                    *arquivo = base.join(&*arquivo);
                }
            }
        }
        Ok(p)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

const NAM_DEFS: &[ParamDef] = &[
    ParamDef::lin("Entrada", -24.0, 24.0, 0.0, "dB"),
    ParamDef::lin("Saída", -24.0, 24.0, 0.0, "dB"),
    ParamDef::toggle("Normalizar volume", true),
];
const IR_DEFS: &[ParamDef] = &[ParamDef::lin("Nível", -24.0, 12.0, 0.0, "dB"), ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%")];

impl SlotKind {
    pub fn defs(&self) -> &'static [ParamDef] {
        match self {
            SlotKind::Nativo { efeito } => efeito.defs(),
            SlotKind::Nam { .. } => NAM_DEFS,
            SlotKind::Ir { .. } => IR_DEFS,
            SlotKind::Vst3 { .. } => &[],
        }
    }

    pub fn title(&self) -> String {
        let file = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        match self {
            SlotKind::Nativo { efeito } => efeito.label().into(),
            SlotKind::Nam { arquivo } => format!("Amp NAM · {}", file(arquivo)),
            SlotKind::Ir { arquivo } => format!("Caixa IR · {}", file(arquivo)),
            SlotKind::Vst3 { arquivo, .. } => format!("VST3 · {}", file(arquivo)),
        }
    }
}

/// Parâmetro de um plugin VST3, como a interface mostra.
#[derive(Debug, Clone)]
pub struct VstParam {
    pub id: u32,
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub steps: i32,
}

/// Lado "interface" de um plugin VST3 carregado.
pub struct VstUi {
    pub control: RtControl,
    pub params: Vec<VstParam>,
    pub latency: u32,
    pub vendor: String,
}

/// Bloco pronto para entrar na cadeia: o processador (vai para a thread de
/// áudio) e o que fica com a interface.
pub struct BuiltSlot {
    pub proc: Box<dyn Processor>,
    pub shared: Arc<SlotShared>,
    pub vst: Option<VstUi>,
    pub warning: Option<String>,
}

/// Constrói um bloco (carrega arquivos, aloca memória). Chamar fora da thread de áudio.
pub fn build_slot(spec: &SlotSpec, sr: f32) -> Result<BuiltSlot> {
    let shared = Arc::new(SlotShared::new(spec.kind.defs(), &spec.valores, spec.desligado));
    let mut warning = None;
    let mut vst = None;
    let proc: Box<dyn Processor> = match &spec.kind {
        SlotKind::Nativo { efeito } => efeito.build(sr, shared.clone()),
        SlotKind::Nam { arquivo } => {
            let (amp, expected) = NamAmp::load(arquivo, shared.clone())?;
            if (expected - sr as f64).abs() > 1.0 {
                warning = Some(format!(
                    "Este modelo foi capturado a {expected:.0} Hz e a placa está a {sr:.0} Hz. O timbre fica errado: troque a taxa para {expected:.0} Hz."
                ));
            }
            Box::new(amp)
        }
        SlotKind::Ir { arquivo } => Box::new(IrCab::load(arquivo, sr, shared.clone())?),
        SlotKind::Vst3 { arquivo, parametros } => {
            let (p, ui) = VstSlot::load(arquivo, sr, parametros)?;
            vst = Some(ui);
            Box::new(p)
        }
    };
    Ok(BuiltSlot { proc, shared, vst, warning })
}

// ====================================================================== NAM

pub struct NamAmp {
    model: nam_rs::Model,
    shared: Arc<SlotShared>,
    norm: f32,
    in_g: Smoothed,
    out_g: Smoothed,
}

impl NamAmp {
    fn load(path: &Path, shared: Arc<SlotShared>) -> Result<(Self, f64)> {
        let file = nam_rs::NamModel::from_file(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
        let model = nam_rs::Model::from_nam(&file).map_err(|e| anyhow!("modelo NAM não suportado: {e}"))?;
        // Como o plugin oficial: leva a loudness do modelo para -18 dB.
        let norm = model.loudness().map(|l| db_to_gain(-18.0 - l)).unwrap_or(1.0);
        let expected = model.expected_sample_rate();
        Ok((Self { model, shared, norm, in_g: Smoothed::new(1.0), out_g: Smoothed::new(1.0) }, expected))
    }
}

impl Processor for NamAmp {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        if *stereo {
            // Amplificador é mono: soma os canais.
            for (a, b) in l.iter_mut().zip(r.iter()) {
                *a = 0.5 * (*a + *b);
            }
            *stereo = false;
        }
        self.in_g.apply(l, db_to_gain(self.shared.p(0)));
        self.model.process_buffer(l);
        let norm = if self.shared.p(2) > 0.5 { self.norm } else { 1.0 };
        self.out_g.apply(l, db_to_gain(self.shared.p(1)) * norm);
    }
    fn reset(&mut self) {
        self.model.reset();
    }
}

// ====================================================================== IR

/// IRs mais longas que isso são cortadas (caixas de guitarra ficam bem abaixo).
pub const MAX_IR_SECONDS: f32 = 1.5;

pub struct IrCab {
    conv: [Convolver; 2],
    stereo_ir: bool,
    shared: Arc<SlotShared>,
    dry: [Vec<f32>; 2],
    level: [Smoothed; 2],
}

/// Lê um .wav (PCM 8/16/24/32 bits ou float) e devolve os canais separados.
pub fn read_wav(path: &Path) -> Result<(Vec<Vec<f32>>, u32)> {
    let mut rd = hound::WavReader::open(path).with_context(|| format!("abrindo {}", path.display()))?;
    let spec = rd.spec();
    let ch = spec.channels.max(1) as usize;
    let inter: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => rd.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            rd.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let mut chans = vec![Vec::with_capacity(inter.len() / ch); ch];
    for (i, s) in inter.into_iter().enumerate() {
        chans[i % ch].push(s);
    }
    Ok((chans, spec.sample_rate))
}

impl IrCab {
    fn load(path: &Path, sr: f32, shared: Arc<SlotShared>) -> Result<Self> {
        let (chans, file_sr) = read_wav(path)?;
        if chans.is_empty() || chans[0].is_empty() {
            bail!("IR vazia: {}", path.display());
        }
        let max_len = (MAX_IR_SECONDS * sr) as usize;
        let mut irs: Vec<Vec<f32>> = chans
            .iter()
            .take(2)
            .map(|c| {
                let mut v = resample(c, file_sr as f64, sr as f64);
                v.truncate(max_len);
                v
            })
            .collect();
        // Normaliza a energia para que IRs diferentes tenham volume parecido.
        let energy: f32 = irs.iter().map(|c| c.iter().map(|x| x * x).sum::<f32>()).sum::<f32>() / irs.len() as f32;
        if energy > 0.0 {
            let g = 1.0 / energy.sqrt();
            irs.iter_mut().flatten().for_each(|x| *x *= g);
        }
        let stereo_ir = irs.len() == 2;
        let conv = [Convolver::new(&irs[0]), Convolver::new(irs.get(1).unwrap_or(&irs[0]))];
        Ok(Self {
            conv,
            stereo_ir,
            shared,
            dry: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            level: [Smoothed::new(1.0); 2],
        })
    }
}

impl Processor for IrCab {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let n = l.len().min(MAX_BLOCK);
        let (l, r) = (&mut l[..n], &mut r[..n]);
        let level = db_to_gain(self.shared.p(0));
        let mix = self.shared.p(1) * 0.01;
        if self.stereo_ir && !*stereo {
            r.copy_from_slice(l);
            *stereo = true;
        }
        let chans = if *stereo { 2 } else { 1 };
        for c in 0..chans {
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            if mix < 0.999 {
                self.dry[c][..n].copy_from_slice(buf);
            }
            self.conv[c].process(buf);
            if mix < 0.999 {
                for (w, d) in buf.iter_mut().zip(&self.dry[c][..n]) {
                    *w = *w * mix + *d * (1.0 - mix);
                }
            }
            self.level[c].apply(buf, level);
        }
    }
    fn reset(&mut self) {
        self.conv.iter_mut().for_each(|c| c.reset());
    }
}

// ====================================================================== VST3

pub struct VstSlot {
    runner: RealtimePluginRunner,
    bufs: AudioBuffers,
    n_in: usize,
    n_out: usize,
}

impl VstSlot {
    fn load(path: &Path, sr: f32, saved: &[(u32, f64)]) -> Result<(Self, VstUi)> {
        let mut host = vst3_host::Vst3Host::builder()
            .sample_rate(sr as f64)
            .block_size(MAX_BLOCK)
            .input_channels(2)
            .output_channels(2)
            .build()
            .map_err(|e| anyhow!("{e}"))?;
        let mut plugin = host.load_plugin(path).map_err(|e| anyhow!("não consegui carregar {}: {e}", path.display()))?;
        for &(id, v) in saved {
            let _ = plugin.set_parameter(id, v.clamp(0.0, 1.0));
        }
        let info = plugin.info().clone();
        let params = plugin
            .get_parameters()
            .unwrap_or_default()
            .into_iter()
            .map(|p| VstParam { id: p.id, name: p.name, value: p.value, unit: p.unit, steps: p.step_count })
            .collect();
        let latency = plugin.latency_samples();
        let n_in = (info.audio_inputs as usize).clamp(1, 2);
        let n_out = (info.audio_outputs as usize).clamp(1, 2);
        let (mut runner, control) = RealtimePluginRunner::new(plugin, 1024);
        runner.start().map_err(|e| anyhow!("{e}"))?;
        let mut bufs = AudioBuffers::new(n_in, n_out, MAX_BLOCK, sr as f64);
        for v in bufs.inputs.iter_mut().chain(bufs.outputs.iter_mut()) {
            v.reserve_exact(MAX_BLOCK.saturating_sub(v.capacity()));
        }
        Ok((Self { runner, bufs, n_in, n_out }, VstUi { control, params, latency, vendor: info.vendor }))
    }
}

impl Processor for VstSlot {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool) {
        let n = l.len().min(MAX_BLOCK);
        // `resize` dentro da capacidade já reservada não aloca.
        for v in self.bufs.inputs.iter_mut().chain(self.bufs.outputs.iter_mut()) {
            v.resize(n, 0.0);
        }
        self.bufs.block_size = n;
        if self.n_in == 1 {
            let inp = &mut self.bufs.inputs[0];
            if *stereo {
                for i in 0..n {
                    inp[i] = 0.5 * (l[i] + r[i]);
                }
            } else {
                inp.copy_from_slice(&l[..n]);
            }
        } else {
            self.bufs.inputs[0].copy_from_slice(&l[..n]);
            self.bufs.inputs[1].copy_from_slice(if *stereo { &r[..n] } else { &l[..n] });
        }
        if self.runner.process(&mut self.bufs).is_err() {
            return; // plugin falhou neste bloco: deixa o sinal passar
        }
        l[..n].copy_from_slice(&self.bufs.outputs[0]);
        if self.n_out == 2 {
            r[..n].copy_from_slice(&self.bufs.outputs[1]);
            *stereo = true;
        } else {
            *stereo = false;
        }
    }
}
