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
#[cfg(not(target_os = "android"))]
use vst3_host::audio::AudioBuffers;
#[cfg(not(target_os = "android"))]
pub use vst3_host::realtime::RtControl;
#[cfg(not(target_os = "android"))]
use vst3_host::realtime::RealtimePluginRunner;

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

/// Instrumento de cada aba. Cada um tem a sua própria pedaleira.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Instrument {
    #[default]
    Guitarra,
    Baixo,
    Voz,
    Sax,
    Bateria,
}

impl Instrument {
    pub const ALL: [Instrument; 5] = [Instrument::Guitarra, Instrument::Baixo, Instrument::Voz, Instrument::Sax, Instrument::Bateria];
    pub fn label(self) -> &'static str {
        match self {
            Instrument::Guitarra => "Guitarra",
            Instrument::Baixo => "Baixo",
            Instrument::Voz => "Voz",
            Instrument::Sax => "Sax",
            Instrument::Bateria => "Bateria",
        }
    }
    /// Nome em minúsculas, para frases ("pedaleira da guitarra").
    pub fn slug(self) -> &'static str {
        match self {
            Instrument::Guitarra => "guitarra",
            Instrument::Baixo => "baixo",
            Instrument::Voz => "voz",
            Instrument::Sax => "sax",
            Instrument::Bateria => "bateria",
        }
    }
    /// Captado por microfone (afeta a ordem do menu de efeitos e as dicas).
    pub fn is_mic(self) -> bool {
        matches!(self, Instrument::Voz | Instrument::Sax)
    }
    pub fn default_preset(self) -> Preset {
        match self {
            Instrument::Guitarra => Preset::default(),
            Instrument::Baixo => Preset::bass(),
            Instrument::Voz => Preset::voice(),
            Instrument::Sax => Preset::sax(),
            Instrument::Bateria => Preset::drums(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub nome: String,
    #[serde(default)]
    pub instrumento: Instrument,
    /// Entrada da placa onde o instrumento está ligado (o microfone do sax
    /// costuma ficar numa entrada diferente da guitarra).
    #[serde(default)]
    pub canal_entrada: Option<usize>,
    /// Transposição do afinador em semitons (sax em Si♭ = 2, em Mi♭ = 9).
    #[serde(default)]
    pub transposicao: i32,
    #[serde(default)]
    pub ganho_entrada_db: f32,
    #[serde(default)]
    pub volume_saida_db: f32,
    #[serde(default)]
    pub blocos: Vec<SlotSpec>,
    #[serde(default)]
    pub ritmo: Option<RhythmPreset>,
    /// Kit e microfones da aba Bateria.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bateria: Option<crate::drumkit::DrumSetup>,
}

/// Ritmo, metrônomo, bateria e looper salvos no preset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RhythmPreset {
    pub bpm: f32,
    pub metronomo: bool,
    pub metronomo_db: f32,
    pub compasso: u32,
    pub bateria: bool,
    /// Nome do estilo ("Rock", "Pop"...) ou "Meu ritmo".
    pub estilo: String,
    pub kit: String,
    pub bateria_db: f32,
    pub looper_db: f32,
    pub alinhar_looper: bool,
    pub meu_ritmo: CustomPatternSpec,
}

/// Grade do ritmo personalizado, legível no JSON: uma linha por instrumento,
/// com X = acento, x = normal, o = fantasma, . = pausa.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomPatternSpec {
    pub tempos: u32,
    pub subdivisao: u32,
    pub grade: Vec<(String, String)>,
}

impl RhythmPreset {
    pub fn capture(c: &crate::rhythm::RhythmCtl) -> Self {
        use crate::rhythm::*;
        use std::sync::atomic::Ordering::Relaxed;
        let pats = builtin_patterns();
        let p = c.pattern.load(Relaxed) as usize;
        let steps = c.custom_steps();
        let grade = (0..NUM_INST)
            .map(|i| {
                let row: String = (0..steps).map(|s| ['.', 'o', 'x', 'X'][c.cell(i, s) as usize]).collect();
                (INST_NAMES[i].to_string(), row)
            })
            .filter(|(_, row)| row.chars().any(|ch| ch != '.'))
            .collect();
        Self {
            bpm: c.bpm.get(),
            metronomo: c.metro_on.load(Relaxed),
            metronomo_db: c.metro_db.get(),
            compasso: c.metro_beats.load(Relaxed),
            bateria: c.drums_on.load(Relaxed),
            estilo: pats.get(p).map(|x| x.name.to_string()).unwrap_or_else(|| "Meu ritmo".into()),
            kit: KITS[(c.kit.load(Relaxed) as usize).min(KITS.len() - 1)].to_string(),
            bateria_db: c.drums_db.get(),
            looper_db: c.loop_db.get(),
            alinhar_looper: c.loop_sync.load(Relaxed),
            meu_ritmo: CustomPatternSpec { tempos: c.custom_beats.load(Relaxed), subdivisao: c.custom_spb.load(Relaxed), grade },
        }
    }

    pub fn apply(&self, c: &crate::rhythm::RhythmCtl) {
        use crate::rhythm::*;
        use std::sync::atomic::Ordering::Relaxed;
        let pats = builtin_patterns();
        c.bpm.set(self.bpm.clamp(30.0, 320.0));
        c.metro_on.store(self.metronomo, Relaxed);
        c.metro_db.set(self.metronomo_db);
        c.metro_beats.store(self.compasso.clamp(1, 12), Relaxed);
        c.drums_on.store(self.bateria, Relaxed);
        let idx = pats.iter().position(|p| p.name == self.estilo).unwrap_or(pats.len());
        c.pattern.store(idx as u32, Relaxed);
        c.kit.store(KITS.iter().position(|k| *k == self.kit).unwrap_or(0) as u32, Relaxed);
        c.drums_db.set(self.bateria_db);
        c.loop_db.set(self.looper_db);
        c.loop_sync.store(self.alinhar_looper, Relaxed);
        c.custom_beats.store(self.meu_ritmo.tempos.clamp(1, 8), Relaxed);
        c.custom_spb.store(if self.meu_ritmo.subdivisao == 3 { 3 } else { 4 }, Relaxed);
        for i in 0..NUM_INST {
            for s in 0..MAX_STEPS {
                c.set_cell(i, s, 0);
            }
        }
        for (name, row) in &self.meu_ritmo.grade {
            if let Some(i) = INST_NAMES.iter().position(|n| n == name) {
                for (s, ch) in row.chars().enumerate().take(MAX_STEPS) {
                    c.set_cell(i, s, match ch { 'X' => 3, 'x' => 2, 'o' => 1, _ => 0 });
                }
            }
        }
    }
}

impl Default for Preset {
    fn default() -> Self {
        let b = |e| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado: false, valores: vec![] };
        Self {
            ritmo: None,
            bateria: None,
            instrumento: Instrument::Guitarra,
            canal_entrada: None,
            transposicao: 0,
            nome: crate::i18n::tr("Inicial").into(),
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
    /// Pedaleira inicial do sax, no estilo de um processador vocal de pedal.
    pub fn sax() -> Self {
        let b = |e, desligado, valores: &[f32]| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado, valores: valores.to_vec() };
        Self {
            nome: crate::i18n::tr("Sax").into(),
            instrumento: Instrument::Sax,
            canal_entrada: None,
            transposicao: 0,
            ganho_entrada_db: 0.0,
            volume_saida_db: -6.0,
            ritmo: None,
            bateria: None,
            blocos: vec![
                b(BuiltinKind::MicPre, false, &[110.0, -2.0, 3.0, 0.0]),
                b(BuiltinKind::Gate, false, &[-55.0, 150.0]),
                b(BuiltinKind::Compressor, false, &[-22.0, 3.0, 8.0, 150.0, 4.0, 100.0]),
                b(BuiltinKind::SmartHarmony, true, &[0.0, 0.0, 6.0, 0.0, 55.0, 60.0, 0.0]),
                b(BuiltinKind::Doubler, true, &[]),
                b(BuiltinKind::Chorus, true, &[0.6, 2.5, 35.0]),
                b(BuiltinKind::Delay, false, &[320.0, 25.0, 18.0, 5000.0, 0.0]),
                b(BuiltinKind::Reverb, false, &[55.0, 40.0, 22.0, 100.0, 1.0, 15.0]),
            ],
        }
    }

    /// Pedaleira inicial do baixo: dinâmica firme, octaver e envelope filter
    /// prontos (desligados) e o pré de baixo com caixa 4x10.
    pub fn bass() -> Self {
        let b = |e, desligado, valores: &[f32]| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado, valores: valores.to_vec() };
        Self {
            nome: crate::i18n::tr("Baixo").into(),
            instrumento: Instrument::Baixo,
            canal_entrada: None,
            transposicao: 0,
            ganho_entrada_db: 0.0,
            volume_saida_db: -6.0,
            ritmo: None,
            bateria: None,
            blocos: vec![
                b(BuiltinKind::Gate, false, &[-66.0, 120.0]),
                b(BuiltinKind::Compressor, false, &[-26.0, 4.0, 12.0, 160.0, 5.0, 100.0]),
                b(BuiltinKind::Octaver, true, &[]),
                b(BuiltinKind::EnvFilter, true, &[]),
                b(BuiltinKind::BassAmp, false, &[]),
                b(BuiltinKind::Chorus, true, &[0.5, 2.0, 30.0]),
            ],
        }
    }

    /// Pedaleira inicial da voz: limpeza do microfone, de-esser, compressão de
    /// voz, afinação automática (desligada) e ambiência em plate.
    pub fn voice() -> Self {
        let b = |e, desligado, valores: &[f32]| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado, valores: valores.to_vec() };
        Self {
            nome: crate::i18n::tr("Voz").into(),
            instrumento: Instrument::Voz,
            canal_entrada: None,
            transposicao: 0,
            ganho_entrada_db: 0.0,
            volume_saida_db: -6.0,
            ritmo: None,
            bateria: None,
            blocos: vec![
                b(BuiltinKind::MicPre, false, &[90.0, -1.0, 2.5, 0.0]),
                b(BuiltinKind::Gate, false, &[-54.0, 180.0]),
                b(BuiltinKind::AutoTune, true, &[0.0, 0.0, 35.0, 100.0, 100.0, 1.0]),
                b(BuiltinKind::DeEsser, false, &[]),
                b(BuiltinKind::Compressor, false, &[-22.0, 3.0, 6.0, 120.0, 6.0, 100.0]),
                b(BuiltinKind::Doubler, true, &[35.0, 70.0, 16.0, 30.0]),
                b(BuiltinKind::Delay, true, &[300.0, 22.0, 15.0, 4500.0, 1.0]),
                b(BuiltinKind::Reverb, false, &[50.0, 45.0, 18.0, 100.0, 2.0, 20.0]),
            ],
        }
    }

    /// Karaokê: voz firme e à frente da música, com o eco curto e a sala dos
    /// aparelhos de karaokê. A afinação automática fica pronta, desligada.
    pub fn karaoke() -> Self {
        let b = |e, desligado, valores: &[f32]| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado, valores: valores.to_vec() };
        Self {
            nome: crate::i18n::tr("Karaokê").into(),
            blocos: vec![
                // Corte alto e menos corpo: menos sopro, menos microfonia com caixas de som.
                b(BuiltinKind::MicPre, false, &[120.0, -2.0, 3.0, 0.0]),
                // Suave, para não comer fim de frase; cala o microfone entre as músicas.
                b(BuiltinKind::Gate, false, &[-48.0, 250.0]),
                // Correção natural (60 ms, 70%), com o tom achado sozinho.
                b(BuiltinKind::AutoTune, true, &[0.0, 0.0, 60.0, 70.0, 100.0, 1.0]),
                b(BuiltinKind::DeEsser, false, &[]),
                // Segura quem ora sussurra, ora grita no microfone.
                b(BuiltinKind::Compressor, false, &[-26.0, 4.0, 4.0, 140.0, 10.0, 100.0]),
                b(BuiltinKind::Delay, false, &[165.0, 28.0, 24.0, 3500.0, 0.0]),
                b(BuiltinKind::Reverb, false, &[60.0, 45.0, 24.0, 100.0, 1.0, 25.0]),
            ],
            ..Self::voice()
        }
    }

    /// Presets prontos de cada instrumento, além da pedaleira inicial.
    pub fn ready_made(i: Instrument) -> Vec<Self> {
        match i {
            Instrument::Voz => vec![Self::karaoke()],
            _ => Vec::new(),
        }
    }

    /// Aba Bateria: kit por MIDI e, na pedaleira, os efeitos da mixagem.
    pub fn drums() -> Self {
        let b = |e, desligado, valores: &[f32]| SlotSpec { kind: SlotKind::Nativo { efeito: e }, desligado, valores: valores.to_vec() };
        Self {
            nome: crate::i18n::tr("Bateria").into(),
            instrumento: Instrument::Bateria,
            canal_entrada: None,
            transposicao: 0,
            ganho_entrada_db: 0.0,
            volume_saida_db: -3.0,
            ritmo: None,
            bateria: Some(crate::drumkit::DrumSetup::default()),
            blocos: vec![
                b(BuiltinKind::Compressor, false, &[-18.0, 2.5, 20.0, 150.0, 2.0, 60.0]),
                b(BuiltinKind::Eq, true, &[]),
                b(BuiltinKind::Reverb, false, &[35.0, 50.0, 10.0, 100.0, 0.0, 0.0]),
            ],
        }
    }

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
        if let Some(d) = &mut p.bateria {
            for peca in &mut d.pecas {
                if let crate::drumkit::PieceSource::Arquivo { arquivo } = &mut peca.fonte {
                    if arquivo.is_relative() {
                        *arquivo = base.join(&*arquivo);
                    }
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

    #[allow(dead_code)]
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

/// No Android não existem plugins VST3: o bloco não carrega e avisa.
#[cfg(target_os = "android")]
pub struct RtControl;

#[cfg(target_os = "android")]
impl RtControl {
    pub fn service_teardown(&mut self) -> bool {
        true
    }
    pub fn set_parameter(&mut self, _id: u32, _value: f64) {}
}

#[cfg(target_os = "android")]
pub struct VstSlot;

#[cfg(target_os = "android")]
impl VstSlot {
    fn load(_path: &Path, _sr: f32, _saved: &[(u32, f64)]) -> Result<(Self, VstUi)> {
        Err(anyhow!("plugins VST3 não existem no Android"))
    }
}

#[cfg(target_os = "android")]
impl Processor for VstSlot {
    fn process(&mut self, _l: &mut [f32], _r: &mut [f32], _stereo: &mut bool) {}
    fn reset(&mut self) {}
}

#[cfg(not(target_os = "android"))]
pub struct VstSlot {
    runner: RealtimePluginRunner,
    bufs: AudioBuffers,
    n_in: usize,
    n_out: usize,
}

#[cfg(not(target_os = "android"))]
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

#[cfg(not(target_os = "android"))]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_made_presets_fill_every_knob_and_build() {
        for i in Instrument::ALL {
            for p in Preset::ready_made(i) {
                assert_eq!(p.instrumento, i);
                for b in &p.blocos {
                    let defs = b.kind.defs();
                    assert!(b.valores.is_empty() || b.valores.len() == defs.len(), "{}: {:?}", p.nome, b.kind);
                    for (v, d) in b.valores.iter().zip(defs.iter()) {
                        assert!(*v >= d.min && *v <= d.max, "{} fora da faixa em {}", d.name, p.nome);
                    }
                    assert!(build_slot(b, 48000.0).is_ok());
                }
            }
        }
    }
}
