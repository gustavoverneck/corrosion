//! Entrada MIDI (bateria eletrônica, pad controller, teclado). A mensagem vai
//! direto para a fila da thread de áudio, sem passar pela interface.

use crate::drumkit::{DrumShared, MidiEv};
use anyhow::{anyhow, Result};
use std::sync::Arc;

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
    _conn: midir::MidiInputConnection<()>,
}

// No Android o MIDI por USB usa a API do sistema (próxima etapa).
#[cfg(target_os = "android")]
pub struct MidiConn {
    pub name: String,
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
    let conn = input
        .connect(
            &port,
            "corrosion-entrada",
            move |_t, msg, _| {
                if let Some(ev) = parse(msg) {
                    shared.send_midi(ev);
                }
            },
            (),
        )
        .map_err(|e| anyhow!("não consegui abrir a porta MIDI: {e}"))?;
    Ok(MidiConn { name: name.to_string(), _conn: conn })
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
