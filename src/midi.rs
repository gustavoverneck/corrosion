//! Entrada MIDI (bateria eletrônica, pad controller, teclado). A mensagem vai
//! direto para a fila da thread de áudio, sem passar pela interface.

use crate::drumkit::{DrumShared, MidiEv};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::sync::Arc;

/// Ação controlável por uma pedaleira ou controlador MIDI (CC, Note On ou Program Change).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MidiAction {
    ToggleSlot(usize),
    Scene(usize),
    LooperMain,
    LooperStop,
    LooperUndo,
    BypassAll,
    Mute,
    Record,
    RhythmToggle,
    TapTempo,
}

/// Mapeamento de uma mensagem MIDI para uma ação do Corrosion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiBinding {
    /// Tipo da mensagem: `0xB0` (CC), `0x90` (Note On) ou `0xC0` (Program Change).
    pub kind: u8,
    /// Canal MIDI (0..15).
    pub channel: u8,
    /// Número do CC, da nota ou do programa.
    pub number: u8,
    pub action: MidiAction,
}

impl MidiBinding {
    /// Extrai um gatilho válido (CC >= 64, Note On com velocidade > 0 ou Program Change).
    pub fn from_event(ev: MidiEv, action: MidiAction) -> Option<Self> {
        let kind = ev.0[0] & 0xF0;
        let channel = ev.0[0] & 0x0F;
        let number = ev.0[1];
        let val = ev.0[2];
        match kind {
            0xB0 if val >= 64 => Some(Self { kind, channel, number, action }),
            0x90 if val > 0 => Some(Self { kind, channel, number, action }),
            0xC0 => Some(Self { kind, channel, number, action }),
            _ => None,
        }
    }

    pub fn matches(&self, ev: MidiEv) -> bool {
        let kind = ev.0[0] & 0xF0;
        let ch = ev.0[0] & 0x0F;
        if kind != self.kind || ch != self.channel || ev.0[1] != self.number {
            return false;
        }
        match kind {
            0xB0 => ev.0[2] >= 64,
            0x90 => ev.0[2] > 0,
            0xC0 => true,
            _ => false,
        }
    }

    pub fn label(&self) -> String {
        let ch = self.channel + 1;
        match self.kind {
            0xB0 => format!("CC {} (ch {ch})", self.number),
            0xC0 => format!("PC {} (ch {ch})", self.number),
            _ => format!("{} (ch {ch})", note_label(self.number)),
        }
    }
}

/// Nomes das portas MIDI de entrada disponíveis.
#[cfg(not(target_os = "android"))]
pub fn ports() -> Vec<String> {
    let Ok(m) = midir::MidiInput::new("Corrosion") else { return Vec::new() };
    m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()
}

/// Conexão aberta com uma porta. Fechar = soltar este valor.
#[cfg(not(target_os = "android"))]
pub struct MidiConn {
    pub name: String,
    pub rx: mpsc::Receiver<MidiEv>,
    _conn: midir::MidiInputConnection<()>,
}

// No Android o MIDI por USB usa a API do sistema (próxima etapa).
#[cfg(target_os = "android")]
pub struct MidiConn {
    pub name: String,
    pub rx: mpsc::Receiver<MidiEv>,
}

#[cfg(target_os = "android")]
pub fn ports() -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "android")]
pub fn connect(_name: &str, _shared: Arc<DrumShared>) -> Result<MidiConn> {
    Err(anyhow!("o MIDI por USB no Android chega numa próxima versão"))
}

#[cfg(not(target_os = "android"))]
pub fn connect(name: &str, shared: Arc<DrumShared>) -> Result<MidiConn> {
    let mut input = midir::MidiInput::new("Corrosion").map_err(|e| anyhow!("MIDI indisponível: {e}"))?;
    // Relógio e "active sensing" não interessam (e chegam várias vezes por segundo).
    input.ignore(midir::Ignore::TimeAndActiveSense);
    let port = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).map(|n| n == name).unwrap_or(false))
        .ok_or_else(|| anyhow!("a porta MIDI \"{name}\" não foi encontrada (desconectada?)"))?;
    let (tx, rx) = mpsc::channel();
    let conn = input
        .connect(
            &port,
            "corrosion-entrada",
            move |_t, msg, _| {
                if let Some(ev) = parse(msg) {
                    shared.send_midi(ev);
                    let _ = tx.send(ev);
                }
            },
            (),
        )
        .map_err(|e| anyhow!("não consegui abrir a porta MIDI: {e}"))?;
    Ok(MidiConn { name: name.to_string(), rx, _conn: conn })
}

/// Só mensagens de canal (nota, controle, aftertouch); "nota com força 0" vira nota desligada.
pub fn parse(msg: &[u8]) -> Option<MidiEv> {
    let status = *msg.first()?;
    if status < 0x80 || status >= 0xF0 {
        return None;
    }
    let d1 = *msg.get(1)? & 0x7F;
    let d2 = msg.get(2).copied().unwrap_or(0) & 0x7F;
    Some(MidiEv([status, d1, d2]))
}

/// Nome da nota MIDI, ex.: 36 → "C1 (36)" (convenção das baterias eletrônicas, Dó central = C3).
pub fn note_label(n: u8) -> String {
    const N: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{} ({n})", N[(n % 12) as usize], n as i32 / 12 - 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_channel_messages_only() {
        assert_eq!(parse(&[0x99, 36, 100]), Some(MidiEv([0x99, 36, 100])));
        assert_eq!(parse(&[0xB9, 4, 127]), Some(MidiEv([0xB9, 4, 127])));
        assert_eq!(parse(&[0xFE]), None);
        assert_eq!(parse(&[0xF8]), None);
        assert_eq!(parse(&[36, 100]), None);
        assert_eq!(note_label(36), "C1 (36)");
    }
}
