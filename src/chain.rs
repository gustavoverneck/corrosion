//! Descrição da cadeia (preset) e construção dos blocos a partir dela.
//!
//! Formatos lidos:
//! - `.nam`  — Neural Amp Modeler (amps, pedais, amp+caixa). WaveNet, LSTM e A2.
//! - `.wav`  — respostas ao impulso (IR) de caixas/gabinetes, mono ou estéreo.
//! - `.vst3` — plugins de efeito VST3 (o formato de plugin mais usado).

use crate::dsp::biquad::{Biquad, FilterType};
use crate::dsp::convolver::Convolver;
use crate::dsp::effects::{BuiltinKind, DelayLine};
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
    Ir {
        arquivo: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arquivo2: Option<PathBuf>,
    },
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

/// Uma cena (snapshot) dentro do mesmo preset: guarda quais pedais estão
/// ligados e os valores deles, permitindo trocar de timbre sem recarregar nada.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    pub nome: String,
    pub estados: Vec<(bool, Vec<f32>)>,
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
    /// Cenas (snapshots) do preset (ex.: Limpo, Base, Solo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cenas: Vec<Scene>,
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
            cenas: Vec::new(),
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
            cenas: Vec::new(),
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
            cenas: Vec::new(),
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
            cenas: Vec::new(),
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
            cenas: Vec::new(),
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
            match &mut b.kind {
                SlotKind::Nam { arquivo } | SlotKind::Vst3 { arquivo, .. } => {
                    if arquivo.is_relative() {
                        *arquivo = base.join(&*arquivo);
                    }
                }
                SlotKind::Ir { arquivo, arquivo2 } => {
                    if arquivo.is_relative() {
                        *arquivo = base.join(&*arquivo);
                    }
                    if let Some(a2) = arquivo2 {
                        if a2.is_relative() {
                            *a2 = base.join(&*a2);
                        }
                    }
                }
                SlotKind::Nativo { .. } => {}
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

    /// Exporta um pacote autocontido (`.corbundle.json`) com o preset + os
    /// arquivos `.nam` e `.wav` (IR) embutidos em base64, pronto para compartilhar.
    pub fn export_bundle(&self, path: &Path) -> Result<()> {
        #[derive(Serialize)]
        struct Bundle {
            preset: Preset,
            arquivos: Vec<(String, String)>,
        }
        let mut p = self.clone();
        let mut arquivos: Vec<(String, String)> = Vec::new();
        let mut embed = |fp: &mut PathBuf| -> Result<()> {
            if fp.is_file() {
                let bytes = std::fs::read(&*fp).with_context(|| format!("lendo {}", fp.display()))?;
                let fname = fp.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "arquivo.bin".into());
                let key = format!("{}_{fname}", arquivos.len());
                arquivos.push((key.clone(), b64_encode(&bytes)));
                *fp = PathBuf::from(key);
            }
            Ok(())
        };
        for b in &mut p.blocos {
            match &mut b.kind {
                SlotKind::Nam { arquivo } => embed(arquivo)?,
                SlotKind::Ir { arquivo, arquivo2 } => {
                    embed(arquivo)?;
                    if let Some(a2) = arquivo2 {
                        embed(a2)?;
                    }
                }
                _ => {}
            }
        }
        let bundle = Bundle { preset: p, arquivos };
        std::fs::write(path, serde_json::to_string(&bundle)?)?;
        Ok(())
    }

    /// Importa um pacote `.corbundle.json`, extraindo os arquivos embutidos numa
    /// subpasta em `dest_dir` e devolvendo o preset pronto para carregar.
    pub fn import_bundle(path: &Path, dest_dir: &Path) -> Result<(Self, PathBuf)> {
        #[derive(Deserialize)]
        struct Bundle {
            preset: Preset,
            #[serde(default)]
            arquivos: Vec<(String, String)>,
        }
        let txt = std::fs::read_to_string(path).with_context(|| format!("lendo {}", path.display()))?;
        let mut b: Bundle = serde_json::from_str(&txt).with_context(|| "pacote de preset inválido")?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "pacote".into());
        let folder = dest_dir.join(stem);
        std::fs::create_dir_all(&folder)?;
        for (name, data) in &b.arquivos {
            let safe = Path::new(name).file_name().ok_or_else(|| anyhow!("nome inválido no pacote"))?;
            let bytes = b64_decode(data)?;
            std::fs::write(folder.join(safe), bytes)?;
        }
        let preset_path = folder.join(format!("{}.json", b.preset.nome.replace(['/', '\\', ':'], "_")));
        b.preset.save(&preset_path)?;
        // Resolve caminhos relativos para o retorno imediato.
        for slot in &mut b.preset.blocos {
            match &mut slot.kind {
                SlotKind::Nam { arquivo } => if arquivo.is_relative() { *arquivo = folder.join(&*arquivo); },
                SlotKind::Ir { arquivo, arquivo2 } => {
                    if arquivo.is_relative() { *arquivo = folder.join(&*arquivo); }
                    if let Some(a2) = arquivo2 { if a2.is_relative() { *a2 = folder.join(&*a2); } }
                }
                _ => {}
            }
        }
        Ok((b.preset, preset_path))
    }
}

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b0 = c[0] as u32;
        let b1 = *c.get(1).unwrap_or(&0) as u32;
        let b2 = *c.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if c.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn b64_decode(s: &str) -> Result<Vec<u8>> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        bail!("base64 inválido");
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for c in bytes.chunks_exact(4) {
        let v0 = val(c[0]).ok_or_else(|| anyhow!("base64 inválido"))? as u32;
        let v1 = val(c[1]).ok_or_else(|| anyhow!("base64 inválido"))? as u32;
        let v2 = if c[2] == b'=' { 0 } else { val(c[2]).ok_or_else(|| anyhow!("base64 inválido"))? as u32 };
        let v3 = if c[3] == b'=' { 0 } else { val(c[3]).ok_or_else(|| anyhow!("base64 inválido"))? as u32 };
        let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((n >> 16) & 0xFF) as u8);
        if c[2] != b'=' {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if c[3] != b'=' {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

const NAM_DEFS: &[ParamDef] = &[
    ParamDef::lin("Entrada", -24.0, 24.0, 0.0, "dB"),
    ParamDef::lin("Saída", -24.0, 24.0, 0.0, "dB"),
    ParamDef::toggle("Normalizar volume", true),
];
const IR_DEFS: &[ParamDef] = &[
    ParamDef::lin("Nível", -24.0, 12.0, 0.0, "dB"),
    ParamDef::lin("Mix", 0.0, 100.0, 100.0, "%"),
    ParamDef::lin("Blend B", 0.0, 100.0, 50.0, "%"),
    ParamDef::lin("Fase B", -2.0, 2.0, 0.0, "ms"),
];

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
            SlotKind::Ir { arquivo, arquivo2 } => match arquivo2 {
                Some(a2) => format!("Dual IR · {} + {}", file(arquivo), file(a2)),
                None => format!("Caixa IR · {}", file(arquivo)),
            },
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
    let warning = None;
    let mut vst = None;
    let proc: Box<dyn Processor> = match &spec.kind {
        SlotKind::Nativo { efeito } => efeito.build(sr, shared.clone()),
        SlotKind::Nam { arquivo } => {
            let (amp, _expected) = NamAmp::load(arquivo, sr, shared.clone())?;
            Box::new(amp)
        }
        SlotKind::Ir { arquivo, arquivo2 } => Box::new(IrCab::load(arquivo, arquivo2.as_deref(), sr, shared.clone())?),
        SlotKind::Vst3 { arquivo, parametros } => {
            let (p, ui) = VstSlot::load(arquivo, sr, parametros)?;
            vst = Some(ui);
            Box::new(p)
        }
    };
    Ok(BuiltSlot { proc, shared, vst, warning })
}

// ====================================================================== NAM

/// Reamostrador em tempo real sem alocação para rodar modelos NAM em qualquer
/// taxa da placa (ex.: placa em 44,1 kHz ou 96 kHz com modelo de 48 kHz).
struct NamResampler {
    ratio: f64, // expected / host_sr
    in_lp: [Biquad; 2],
    out_lp: [Biquad; 2],
    in_hist: [f32; 4],
    in_phase: f64,
    out_ring: Vec<f32>,
    out_w: usize,
    out_r: usize,
    out_count: usize,
    out_hist: [f32; 4],
    out_phase: f64,
    work: Vec<f32>,
}

impl NamResampler {
    fn new(host_sr: f32, model_sr: f32) -> Self {
        let ratio = model_sr as f64 / host_sr as f64;
        let cut = 0.44 * host_sr.min(model_sr);
        let mk_lp = |sr: f32| {
            let mut b0 = Biquad::new(FilterType::LowPass);
            let mut b1 = Biquad::new(FilterType::LowPass);
            b0.set(sr, cut, 0.541, 0.0);
            b1.set(sr, cut, 1.307, 0.0);
            [b0, b1]
        };
        let work_cap = ((MAX_BLOCK as f64 * ratio.max(1.0)).ceil() as usize + 32).max(MAX_BLOCK);
        let ring_cap = work_cap * 4;
        Self {
            ratio,
            in_lp: mk_lp(host_sr),
            out_lp: mk_lp(model_sr),
            in_hist: [0.0; 4],
            in_phase: 0.0,
            out_ring: vec![0.0; ring_cap],
            out_w: 0,
            out_r: 0,
            out_count: 0,
            out_hist: [0.0; 4],
            out_phase: 0.0,
            work: Vec::with_capacity(work_cap),
        }
    }

    #[inline]
    fn hermite(h: &[f32; 4], t: f32) -> f32 {
        let [p0, p1, p2, p3] = *h;
        p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
    }

    fn process(&mut self, l: &mut [f32], model: &mut nam_rs::Model) {
        let n = l.len();
        self.work.clear();
        let step_in = 1.0 / self.ratio;
        // 1) Host SR -> Model SR
        for &s in l.iter() {
            let v = if self.ratio < 1.0 {
                let t = self.in_lp[0].tick(s);
                self.in_lp[1].tick(t)
            } else {
                s
            };
            self.in_hist.rotate_left(1);
            self.in_hist[3] = v;
            while self.in_phase < 1.0 && self.work.len() < self.work.capacity() {
                self.work.push(Self::hermite(&self.in_hist, self.in_phase as f32));
                self.in_phase += step_in;
            }
            self.in_phase -= 1.0;
        }
        // 2) Inferência NAM na taxa nativa do modelo
        if !self.work.is_empty() {
            model.process_buffer(&mut self.work);
        }
        // 3) Empilha saída filtrada e reamostra Model SR -> Host SR
        let cap = self.out_ring.len();
        for &s in self.work.iter() {
            let v = if self.ratio > 1.0 {
                let t = self.out_lp[0].tick(s);
                self.out_lp[1].tick(t)
            } else {
                s
            };
            if self.out_count < cap {
                self.out_ring[self.out_w] = v;
                self.out_w = (self.out_w + 1) % cap;
                self.out_count += 1;
            }
        }
        for out in l.iter_mut().take(n) {
            self.out_phase += self.ratio;
            while self.out_phase >= 1.0 {
                self.out_phase -= 1.0;
                let s = if self.out_count > 0 {
                    let v = self.out_ring[self.out_r];
                    self.out_r = (self.out_r + 1) % cap;
                    self.out_count -= 1;
                    v
                } else {
                    self.out_hist[3]
                };
                self.out_hist.rotate_left(1);
                self.out_hist[3] = s;
            }
            *out = Self::hermite(&self.out_hist, self.out_phase as f32);
        }
    }

    fn reset(&mut self) {
        for f in self.in_lp.iter_mut().chain(self.out_lp.iter_mut()) {
            f.reset();
        }
        self.in_hist = [0.0; 4];
        self.in_phase = 0.0;
        self.out_ring.fill(0.0);
        self.out_w = 0;
        self.out_r = 0;
        self.out_count = 0;
        self.out_hist = [0.0; 4];
        self.out_phase = 0.0;
    }
}

pub struct NamAmp {
    model: nam_rs::Model,
    shared: Arc<SlotShared>,
    norm: f32,
    in_g: Smoothed,
    out_g: Smoothed,
    resampler: Option<NamResampler>,
}

impl NamAmp {
    fn load(path: &Path, sr: f32, shared: Arc<SlotShared>) -> Result<(Self, f64)> {
        let file = nam_rs::NamModel::from_file(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
        let model = nam_rs::Model::from_nam(&file).map_err(|e| anyhow!("modelo NAM não suportado: {e}"))?;
        // Como o plugin oficial: leva a loudness do modelo para -18 dB.
        let norm = model.loudness().map(|l| db_to_gain(-18.0 - l)).unwrap_or(1.0);
        let expected = model.expected_sample_rate();
        let resampler = if (expected - sr as f64).abs() > 1.0 {
            Some(NamResampler::new(sr, expected as f32))
        } else {
            None
        };
        Ok((Self { model, shared, norm, in_g: Smoothed::new(1.0), out_g: Smoothed::new(1.0), resampler }, expected))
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
        if let Some(rs) = &mut self.resampler {
            rs.process(l, &mut self.model);
        } else {
            self.model.process_buffer(l);
        }
        let norm = if self.shared.p(2) > 0.5 { self.norm } else { 1.0 };
        self.out_g.apply(l, db_to_gain(self.shared.p(1)) * norm);
    }
    fn reset(&mut self) {
        self.model.reset();
        if let Some(rs) = &mut self.resampler {
            rs.reset();
        }
    }
}

// ====================================================================== IR

/// IRs mais longas que isso são cortadas (caixas de guitarra ficam bem abaixo).
pub const MAX_IR_SECONDS: f32 = 1.5;

pub struct IrCab {
    conv: [Convolver; 2],
    conv2: Option<[Convolver; 2]>,
    stereo_ir: bool,
    sr: f32,
    shared: Arc<SlotShared>,
    dry: [Vec<f32>; 2],
    buf_b: [Vec<f32>; 2],
    phase_a: [DelayLine; 2],
    phase_b: [DelayLine; 2],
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

fn load_ir_pair(path: &Path, sr: f32) -> Result<([Convolver; 2], bool)> {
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
    Ok(([Convolver::new(&irs[0]), Convolver::new(irs.get(1).unwrap_or(&irs[0]))], stereo_ir))
}

impl IrCab {
    fn load(path: &Path, path2: Option<&Path>, sr: f32, shared: Arc<SlotShared>) -> Result<Self> {
        let (conv, st1) = load_ir_pair(path, sr)?;
        let (conv2, st2) = match path2 {
            Some(p2) => {
                let (c2, s2) = load_ir_pair(p2, sr)?;
                (Some(c2), s2)
            }
            None => (None, false),
        };
        let dl_len = (sr * 0.004) as usize + 8;
        Ok(Self {
            conv,
            conv2,
            stereo_ir: st1 || st2,
            sr,
            shared,
            dry: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            buf_b: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            phase_a: [DelayLine::new(dl_len), DelayLine::new(dl_len)],
            phase_b: [DelayLine::new(dl_len), DelayLine::new(dl_len)],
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
        let blend_b = self.shared.p(2) * 0.01;
        let phase_ms = self.shared.p(3);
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
            if let Some(conv2) = &mut self.conv2 {
                self.buf_b[c][..n].copy_from_slice(buf);
                self.conv[c].process(buf);
                conv2[c].process(&mut self.buf_b[c][..n]);
                let da = if phase_ms < 0.0 { (-phase_ms * 0.001 * self.sr).max(1.0) } else { 1.0 };
                let db = if phase_ms > 0.0 { (phase_ms * 0.001 * self.sr).max(1.0) } else { 1.0 };
                let shift = phase_ms.abs() > 0.01;
                for i in 0..n {
                    let (va, vb) = if shift {
                        self.phase_a[c].write(buf[i]);
                        self.phase_b[c].write(self.buf_b[c][i]);
                        (self.phase_a[c].read_cubic(da), self.phase_b[c].read_cubic(db))
                    } else {
                        (buf[i], self.buf_b[c][i])
                    };
                    buf[i] = va * (1.0 - blend_b) + vb * blend_b;
                }
            } else {
                self.conv[c].process(buf);
            }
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
        if let Some(c2) = &mut self.conv2 {
            c2.iter_mut().for_each(|c| c.reset());
        }
        self.phase_a.iter_mut().for_each(|d| d.clear());
        self.phase_b.iter_mut().for_each(|d| d.clear());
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

    #[test]
    fn base64_round_trip() {
        for len in [0, 1, 2, 3, 4, 17, 255] {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 13) as u8).collect();
            let enc = b64_encode(&data);
            let dec = b64_decode(&enc).unwrap();
            assert_eq!(dec, data);
        }
    }
}
