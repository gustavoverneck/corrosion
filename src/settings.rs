//! Configurações do app (um JSON na pasta de configuração do usuário) e a
//! sessão anterior (as pedaleiras de cada instrumento e o ritmo).

use crate::chain::{Instrument, Preset};
use crate::engine::DeviceConfig;
use crate::i18n::Lang;
use crate::recorder::RecSettings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folders {
    pub presets: PathBuf,
    pub recordings: PathBuf,
    /// Pastas onde os diálogos de arquivo abrem (vazio = deixa o sistema escolher).
    pub nam: Option<PathBuf>,
    pub ir: Option<PathBuf>,
    pub vst3: Option<PathBuf>,
}

impl Default for Folders {
    fn default() -> Self {
        Self {
            presets: crate::platform::default_presets_dir(),
            recordings: crate::platform::default_recordings_dir(),
            nam: None,
            ir: None,
            vst3: default_vst3_dir(),
        }
    }
}

pub fn default_vst3_dir() -> Option<PathBuf> {
    if crate::platform::ANDROID {
        return None;
    }
    let p = if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\Common Files\VST3")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Audio/Plug-Ins/VST3")
    } else {
        dirs::home_dir()?.join(".vst3")
    };
    p.exists().then_some(p)
}

/// Um programa do computador no mixer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppCfg {
    /// Vai para a transmissão.
    pub send: bool,
    pub send_db: f32,
    /// Calado só no fone enquanto é transmitido: o volume que ele tinha.
    pub hush: Option<f32>,
}

/// Um instrumento que toca junto do principal, com a própria entrada.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerCfg {
    pub on: bool,
    pub device: Option<String>,
    pub channel: usize,
    pub level_db: f32,
    pub mute: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Lang,
    /// Tamanho da interface (1.0 = 100%).
    pub ui_scale: f32,
    /// Tema de cores (id de `theme::THEMES`).
    pub theme: String,
    /// Abre com as pedaleiras e o ritmo como estavam ao fechar.
    pub restore_session: bool,
    /// Liga o áudio assim que o app abre.
    pub auto_start: bool,
    /// Aba aberta ao iniciar (None = a última usada).
    pub start_instrument: Option<Instrument>,
    /// Lá de referência do afinador, em Hz.
    pub tuner_ref: f32,
    /// Placa de som. None = a padrão do sistema.
    pub audio: Option<DeviceConfig>,
    pub limiter: bool,
    /// Remover chiado: tons aprendidos do ruído da guitarra (Hz) e se está ligado.
    pub hiss_on: bool,
    pub hiss_tones: Vec<f32>,
    /// Transmissão (segunda saída para chamadas e lives).
    pub send_device: Option<String>,
    pub send_mic: Option<String>,
    pub send_gain_db: f32,
    pub send_mic_db: f32,
    pub send_rhythm: bool,
    /// O som do Corrosion vai para a transmissão.
    pub send_main: bool,
    /// Programas do mixer (chave = executável). Quem não está aqui não é transmitido.
    pub apps: BTreeMap<String, AppCfg>,
    /// Painel de baixo recolhido a uma linha.
    pub deck_min: bool,
    /// Tocar junto: um registro por instrumento (chave = `Instrument::slug`).
    pub layers: BTreeMap<String, LayerCfg>,
    pub folders: Folders,
    pub recording: RecSettings,
    pub recent_presets: Vec<PathBuf>,
    /// Procura versão nova ao abrir (só pergunta; nunca instala sozinho).
    pub check_updates: bool,
    /// Versão que o usuário pediu para não ser avisado.
    pub skip_version: Option<String>,
    /// Última procura automática (segundos desde 1970), para não consultar a cada abertura.
    pub last_update_check: u64,
    /// Entrada MIDI usada da última vez (bateria eletrônica, teclado...).
    pub midi_port: Option<String>,
    /// Mapeamentos MIDI (MIDI Learn) para pedais, cenas, looper e atalhos.
    pub midi_bindings: Vec<crate::midi::MidiBinding>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Lang::default(),
            ui_scale: 1.0,
            theme: crate::theme::DEFAULT_THEME.to_string(),
            restore_session: true,
            auto_start: false,
            start_instrument: None,
            tuner_ref: 440.0,
            audio: None,
            limiter: true,
            hiss_on: false,
            hiss_tones: Vec::new(),
            send_device: None,
            send_mic: None,
            send_gain_db: 0.0,
            send_mic_db: 0.0,
            send_rhythm: true,
            send_main: true,
            apps: BTreeMap::new(),
            deck_min: false,
            layers: BTreeMap::new(),
            folders: Folders::default(),
            recording: RecSettings::default(),
            recent_presets: Vec::new(),
            check_updates: true,
            skip_version: None,
            last_update_check: 0,
            midi_port: None,
            midi_bindings: Vec::new(),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    crate::platform::config_dir()
}

pub fn settings_path() -> Option<PathBuf> {
    Some(config_dir()?.join("configuracoes.json"))
}

fn session_path() -> Option<PathBuf> {
    Some(config_dir()?.join("sessao.json"))
}

impl Settings {
    pub fn load() -> Self {
        settings_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = settings_path().ok_or_else(|| anyhow::anyhow!("pasta de configuração indisponível"))?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn push_recent(&mut self, p: PathBuf) {
        self.recent_presets.retain(|x| *x != p);
        self.recent_presets.insert(0, p);
        self.recent_presets.truncate(8);
    }
}

/// O que estava aberto ao fechar: a pedaleira de cada aba (com o arquivo de
/// onde veio, se veio de um) e a aba atual. O ritmo vai junto no preset.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub instrument: Instrument,
    /// O instrumento principal, quando a aba aberta era a de um extra.
    pub principal: Option<Instrument>,
    pub boards: BTreeMap<String, (Preset, Option<PathBuf>)>,
}

impl Session {
    pub fn load() -> Option<Self> {
        let t = std::fs::read_to_string(session_path()?).ok()?;
        serde_json::from_str(&t).ok()
    }
    pub fn save(&self) -> anyhow::Result<()> {
        let p = session_path().ok_or_else(|| anyhow::anyhow!("pasta de configuração indisponível"))?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_json::to_string(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_tolerate_missing_fields() {
        let mut s = Settings::default();
        s.language = Lang::En;
        s.recording.mp3_kbps = 320;
        s.push_recent(PathBuf::from("a.json"));
        let txt = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&txt).unwrap();
        assert_eq!(back, s);
        // Arquivo de uma versão antiga, só com o idioma: o resto vem do padrão.
        let old: Settings = serde_json::from_str(r#"{"language":"En"}"#).unwrap();
        assert_eq!(old.language, Lang::En);
        assert!(old.restore_session);
    }
}
