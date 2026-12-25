//! Modos de estúdio da voz: a cadeia de mixagem de cada estilo, pronta.
//!
//! A ordem é a de um estúdio: limpeza → afinação → compressor rápido (picos)
//! → compressor lento (nivela a frase) → equalização → de-esser → saturação
//! → dobra → ambiência em paralelo. Os limiares supõem picos perto de -9 dBFS
//! na entrada, que é o que o ajuste de microfone do painel busca.

use crate::chain::{Instrument, Preset, SlotKind, SlotSpec};
use crate::dsp::effects::BuiltinKind::{self, *};

pub struct Mode {
    pub name: &'static str,
    pub about: &'static str,
    /// Eco em fração de semínima; `None` = tempo fixo, curto.
    pub beats: Option<f32>,
    /// (efeito, ligado, valores)
    chain: &'static [(BuiltinKind, bool, &'static [f32])],
}

// MicPre: corte, corpo, presença, ganho | AutoTune: tom, escala, ms, força, mix, tom automático
// Compressor: limiar, razão, ataque, release, ganho, mix
// Eq: graves, médios, freq, Q, agudos, passa-altas, passa-baixas
// DeEsser: freq, limiar, redução | Saturation: tipo, calor, mix, nível
// Doubler: mix, abertura, tempo, desafinação
// Space: reverb, eco, ms, recuo, tipo, tamanho, pré, repetições, graves, agudos, ping-pong
pub const MODES: &[Mode] = &[
    Mode {
        name: "Pop",
        about: "Brilhante, firme e dobrada, com eco no tempo",
        beats: Some(0.5),
        chain: &[
            (MicPre, true, &[105.0, -2.5, 2.0, 0.0]),
            (Gate, true, &[-54.0, 200.0]),
            (AutoTune, false, &[0.0, 0.0, 40.0, 80.0, 100.0, 1.0]),
            (Compressor, true, &[-18.0, 4.0, 2.0, 60.0, 3.0, 100.0]),
            (Compressor, true, &[-26.0, 2.5, 15.0, 250.0, 10.0, 100.0]),
            (Eq, true, &[0.0, 1.0, 3000.0, 0.8, 3.5, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -34.0, 12.0, 0.0]),
            (Saturation, true, &[0.0, 25.0, 60.0, 0.0]),
            (Doubler, true, &[22.0, 85.0, 16.0, 25.0]),
            (Space, true, &[24.0, 14.0, 300.0, 50.0, 2.0, 45.0, 30.0, 20.0, 280.0, 9000.0, 0.0]),
        ],
    },
    Mode {
        name: "Rock",
        about: "Agressiva e à frente das guitarras, com eco curto e pouca sala",
        beats: None,
        chain: &[
            (MicPre, true, &[115.0, -1.5, 1.5, 0.0]),
            (Gate, true, &[-50.0, 160.0]),
            // Ataque lento e release rápido: as consoantes passam e a voz morde.
            (Compressor, true, &[-22.0, 4.0, 15.0, 70.0, 5.0, 100.0]),
            (Compressor, true, &[-20.0, 6.0, 3.0, 120.0, 6.5, 100.0]),
            (Eq, true, &[-1.0, 3.5, 2300.0, 0.7, 0.5, 20.0, 14000.0]),
            (DeEsser, true, &[6000.0, -32.0, 10.0, 0.0]),
            (Saturation, true, &[1.0, 55.0, 70.0, 0.0]),
            (Doubler, false, &[25.0, 80.0, 20.0, 30.0]),
            (Space, true, &[14.0, 16.0, 115.0, 30.0, 0.0, 35.0, 8.0, 8.0, 300.0, 5000.0, 0.0]),
        ],
    },
    Mode {
        name: "Rap",
        about: "Seca, cheia e colada no ouvido: cada palavra aparece",
        beats: Some(0.5),
        chain: &[
            (MicPre, true, &[80.0, 0.5, 2.5, 0.0]),
            (Gate, true, &[-50.0, 140.0]),
            (Compressor, true, &[-20.0, 6.0, 5.0, 50.0, 5.0, 100.0]),
            (Compressor, true, &[-24.0, 3.0, 12.0, 160.0, 6.5, 100.0]),
            (Eq, true, &[2.0, 2.0, 3500.0, 0.8, 1.5, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -33.0, 12.0, 0.0]),
            (Saturation, true, &[1.0, 40.0, 50.0, 0.0]),
            (Doubler, true, &[14.0, 100.0, 14.0, 15.0]),
            (Space, true, &[7.0, 5.0, 300.0, 70.0, 0.0, 20.0, 5.0, 10.0, 350.0, 6000.0, 0.0]),
        ],
    },
    Mode {
        name: "Trap",
        about: "Afinação robótica, brilho e eco que aparece entre as frases",
        beats: Some(1.0),
        chain: &[
            (MicPre, true, &[100.0, -2.0, 3.0, 0.0]),
            (Gate, true, &[-50.0, 160.0]),
            (AutoTune, true, &[0.0, 0.0, 3.0, 100.0, 100.0, 1.0]),
            (Compressor, true, &[-20.0, 6.0, 1.0, 60.0, 5.0, 100.0]),
            (Compressor, true, &[-26.0, 3.0, 12.0, 200.0, 9.5, 100.0]),
            (Eq, true, &[1.0, 0.0, 1000.0, 0.8, 4.0, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -35.0, 14.0, 0.0]),
            (Saturation, true, &[0.0, 35.0, 60.0, 0.0]),
            (Doubler, true, &[20.0, 100.0, 18.0, 20.0]),
            (Space, true, &[22.0, 22.0, 600.0, 75.0, 1.0, 45.0, 20.0, 35.0, 300.0, 6000.0, 1.0]),
        ],
    },
    Mode {
        name: "Sertanejo",
        about: "Quente e clara, com reverb generoso para as notas longas",
        beats: Some(1.0),
        chain: &[
            (MicPre, true, &[95.0, -1.0, 2.5, 0.0]),
            (Gate, true, &[-54.0, 220.0]),
            (AutoTune, false, &[0.0, 0.0, 60.0, 70.0, 100.0, 1.0]),
            (Compressor, true, &[-19.0, 4.0, 6.0, 80.0, 3.0, 100.0]),
            (Compressor, true, &[-25.0, 2.5, 20.0, 260.0, 6.5, 100.0]),
            (Eq, true, &[0.5, 1.5, 2800.0, 0.8, 2.0, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -33.0, 10.0, 0.0]),
            (Saturation, true, &[1.0, 25.0, 50.0, 0.0]),
            (Space, true, &[28.0, 13.0, 600.0, 40.0, 1.0, 50.0, 35.0, 22.0, 250.0, 6500.0, 0.0]),
        ],
    },
    Mode {
        name: "MPB e acústico",
        about: "Natural e próxima, com pouca compressão, para voz e violão",
        beats: None,
        chain: &[
            (MicPre, true, &[80.0, -1.0, 1.5, 0.0]),
            // Expansor bem baixo: respiração e finais de frase ficam.
            (Gate, true, &[-60.0, 300.0]),
            (Compressor, true, &[-22.0, 2.0, 20.0, 200.0, 5.0, 100.0]),
            (Eq, true, &[0.5, 0.0, 1000.0, 0.8, 1.0, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -30.0, 7.0, 0.0]),
            (Saturation, true, &[0.0, 15.0, 50.0, 0.0]),
            (Space, true, &[20.0, 0.0, 120.0, 20.0, 0.0, 50.0, 12.0, 0.0, 180.0, 7500.0, 0.0]),
        ],
    },
    Mode {
        name: "Gospel e balada",
        about: "Emotiva, com sala grande e eco longo que abre no fim da frase",
        beats: Some(1.0),
        chain: &[
            (MicPre, true, &[90.0, -1.5, 2.0, 0.0]),
            (Gate, true, &[-56.0, 280.0]),
            (AutoTune, false, &[0.0, 0.0, 60.0, 70.0, 100.0, 1.0]),
            (Compressor, true, &[-18.0, 4.0, 5.0, 90.0, 3.0, 100.0]),
            (Compressor, true, &[-24.0, 2.5, 20.0, 300.0, 7.0, 100.0]),
            (Eq, true, &[1.0, 0.5, 2500.0, 0.8, 2.5, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -34.0, 11.0, 0.0]),
            (Saturation, true, &[1.0, 20.0, 50.0, 0.0]),
            (Space, true, &[38.0, 16.0, 600.0, 55.0, 1.0, 72.0, 45.0, 30.0, 260.0, 6500.0, 0.0]),
        ],
    },
    Mode {
        name: "R&B e soul",
        about: "Aveludada, com ar em cima, dobra discreta e plate macio",
        beats: Some(0.75),
        chain: &[
            (MicPre, true, &[85.0, -1.0, 1.0, 0.0]),
            (Gate, true, &[-56.0, 240.0]),
            (AutoTune, false, &[0.0, 0.0, 40.0, 80.0, 100.0, 1.0]),
            (Compressor, true, &[-18.0, 4.0, 3.0, 70.0, 2.0, 100.0]),
            (Compressor, true, &[-28.0, 3.0, 25.0, 280.0, 9.5, 100.0]),
            (Eq, true, &[1.5, -1.0, 1200.0, 0.7, 3.0, 20.0, 20000.0]),
            (DeEsser, true, &[7000.0, -35.0, 11.0, 0.0]),
            (Saturation, true, &[1.0, 35.0, 60.0, 0.0]),
            (Doubler, true, &[16.0, 90.0, 20.0, 20.0]),
            (Space, true, &[26.0, 12.0, 450.0, 50.0, 2.0, 58.0, 28.0, 25.0, 250.0, 7000.0, 0.0]),
        ],
    },
    Mode {
        name: "Eletrônica",
        about: "Muito nivelada e larga, com eco pontuado de um lado para o outro",
        beats: Some(0.75),
        chain: &[
            (MicPre, true, &[130.0, -3.0, 2.5, 0.0]),
            (Gate, true, &[-50.0, 150.0]),
            (AutoTune, true, &[0.0, 0.0, 15.0, 90.0, 100.0, 1.0]),
            (Compressor, true, &[-20.0, 8.0, 1.0, 50.0, 5.0, 100.0]),
            (Compressor, true, &[-28.0, 4.0, 8.0, 150.0, 11.5, 100.0]),
            (Eq, true, &[-1.0, 0.0, 1000.0, 0.8, 4.0, 20.0, 20000.0]),
            (DeEsser, true, &[6500.0, -36.0, 14.0, 0.0]),
            (Saturation, true, &[0.0, 30.0, 60.0, 0.0]),
            (Doubler, true, &[32.0, 100.0, 18.0, 35.0]),
            (Space, true, &[26.0, 24.0, 450.0, 70.0, 1.0, 55.0, 20.0, 38.0, 350.0, 8000.0, 1.0]),
        ],
    },
];

/// Duração do eco em ms, dentro do que o pedal aceita.
pub fn echo_ms(beats: f32, bpm: f32) -> f32 {
    (60_000.0 / bpm.max(20.0) * beats).clamp(40.0, 1500.0)
}

impl Mode {
    pub fn preset(&self, bpm: f32) -> Preset {
        let blocos = self
            .chain
            .iter()
            .map(|(e, on, v)| {
                let mut valores = v.to_vec();
                if let (Space, Some(b)) = (e, self.beats) {
                    valores[crate::dsp::studio::SPACE_ECHO_MS] = echo_ms(b, bpm);
                }
                SlotSpec { kind: SlotKind::Nativo { efeito: *e }, desligado: !on, valores }
            })
            .collect();
        Preset { nome: crate::i18n::trf("Estúdio: {}", &[&crate::i18n::tr(self.name)]), instrumento: Instrument::Voz, blocos, ..Preset::voice() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{render_offline, Master, Slot};
    use std::sync::Arc;

    /// Voz sintética: vogal com vibrato, uma frase forte e uma fraca, com o
    /// pico da forte em -9 dBFS.
    fn voice() -> Vec<f32> {
        let sr = 48000.0f32;
        let (mut ph, mut st) = (0.0f32, [[0.0f32; 2]; 3]);
        let mut x: Vec<f32> = (0..(sr * 6.0) as usize)
            .map(|i| {
                let t = i as f32 / sr;
                ph = (ph + 180.0 * (1.0 + 0.015 * (31.4 * t).sin()) / sr).fract();
                let mut v = 2.0 * ph - 1.0;
                for (s, (f, bw)) in st.iter_mut().zip([(650.0f32, 90.0f32), (1100.0, 110.0), (2600.0, 160.0)]) {
                    let r = (-std::f32::consts::PI * bw / sr).exp();
                    let y = (1.0 - r) * v + 2.0 * r * (2.0 * std::f32::consts::PI * f / sr).cos() * s[0] - r * r * s[1];
                    *s = [y, s[0]];
                    v = y;
                }
                let gate = ((t % 2.0).min(1.5 - t % 2.0) / 0.03).clamp(0.0, 1.0);
                v * gate * if (2.0..4.0).contains(&t) { 0.35 } else { 1.0 }
            })
            .collect();
        let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        x.iter_mut().for_each(|v| *v *= 0.355 / peak);
        x
    }

    /// Trocar de modo muda o caráter, não o volume; nada estoura; e a frase
    /// fraca fica mais perto da forte do que na entrada.
    #[test]
    fn modos_tem_volume_parecido_e_nivelam() {
        let x = voice();
        let db = |v: &[f32]| 10.0 * (v.iter().map(|a| a * a).sum::<f32>() / v.len() as f32 + 1e-12).log10();
        let part = |v: &[f32], a: f32, b: f32| db(&v[(a * 48000.0) as usize..(b * 48000.0) as usize]);
        let dry = part(&x, 0.3, 1.4) - part(&x, 2.3, 3.4);
        let mut bad = Vec::new();
        for m in MODES {
            let p = m.preset(120.0);
            let slots: Vec<Slot> = p
                .blocos
                .iter()
                .map(|b| {
                    let defs = b.kind.defs();
                    assert!(b.valores.len() == defs.len(), "{}: {:?} tem {} valores", m.name, b.kind, b.valores.len());
                    for (v, d) in b.valores.iter().zip(defs) {
                        assert!(*v >= d.min && *v <= d.max, "{}: {} fora da faixa", m.name, d.name);
                    }
                    let b = crate::chain::build_slot(b, 48000.0).unwrap();
                    Slot { proc: b.proc, shared: b.shared }
                })
                .collect();
            let (l, r, secs) = render_offline(slots, &x, Arc::new(Master::new(0.0, 0.0)));
            let mix: Vec<f32> = l.iter().zip(&r).map(|(a, b)| 0.5 * (a + b)).collect();
            let (loud, soft, peak) = (part(&l, 0.3, 1.4), part(&l, 2.3, 3.4), l.iter().chain(&r).fold(0.0f32, |a, b| a.max(b.abs())));
            println!("{:16} forte {loud:6.1} fraca {soft:6.1} dif {:4.1} (seco {dry:.1}) cauda {:6.1} mono {:6.1} pico {peak:.2} cpu {:.1}%", m.name, loud - soft, part(&l, 1.65, 1.95), part(&mix, 0.3, 1.4), secs / 6.0 * 100.0);
            if (loud + 17.0).abs() > 1.0 || peak > 0.89 || loud - soft > dry - 2.0 || part(&mix, 0.3, 1.4) < loud - 3.0 {
                bad.push(m.name);
            }
        }
        assert!(bad.is_empty(), "fora do padrão: {bad:?}");
    }

    #[test]
    fn eco_segue_o_ritmo() {
        assert_eq!(echo_ms(1.0, 120.0), 500.0);
        assert_eq!(echo_ms(0.75, 100.0), 450.0);
        assert_eq!(echo_ms(1.0, 20.0), 1500.0);
    }
}
