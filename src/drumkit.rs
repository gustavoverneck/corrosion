//! Aba Bateria: kit tocado por MIDI (bateria eletrônica, pad controller ou
//! teclado) e bateria acústica microfonada (vários canais da placa).
//!
//! Kit por MIDI: cada peça tem um som (de qualquer kit do Corrosion ou um .wav
//! do usuário), volume, afinação, pan e as notas MIDI que a tocam. O mapa
//! inicial segue o General MIDI, que é o padrão das baterias eletrônicas (Roland,
//! Alesis, Yamaha...). O chimbal usa o pedal (CC4) para abrir e fechar, e o
//! aftertouch abafa os pratos.
//!
//! Microfonada: cada microfone vira um canal com ganho, gate, equalizador,
//! compressor, pan, mudo e solo; a soma entra na pedaleira (efeitos de mix).

use crate::drums::{DrumMachine, Tweak, CLAP, CRASH, HAT_C, HAT_O, KICK, RIDE, RIM, SNARE, TOM_H, TOM_L};
use crate::dsp::effects::BuiltinKind;
use crate::dsp::Processor;
use crate::engine::MAX_BLOCK;
use crate::params::{db_to_gain, AtomicF32, SlotShared};
use rtrb::Consumer;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------ peças

pub const NUM_PIECES: usize = 14;
pub const HH_CLOSED: usize = 4;
pub const HH_PEDAL: usize = 5;
pub const HH_OPEN: usize = 6;

pub struct PieceDef {
    pub name: &'static str,
    /// Instrumento do kit usado por padrão.
    pub inst: usize,
    pub tune: f32,
    pub gain_db: f32,
    pub pan: f32,
    /// Notas General MIDI (com as bordas/aros que os módulos mandam).
    pub notes: &'static [u8],
}

pub const PIECES: [PieceDef; NUM_PIECES] = [
    PieceDef { name: "Bumbo", inst: KICK, tune: 0.0, gain_db: 0.0, pan: 0.0, notes: &[36, 35] },
    PieceDef { name: "Caixa", inst: SNARE, tune: 0.0, gain_db: 0.0, pan: 0.05, notes: &[38, 40] },
    PieceDef { name: "Aro", inst: RIM, tune: 0.0, gain_db: 0.0, pan: 0.05, notes: &[37] },
    PieceDef { name: "Palmas", inst: CLAP, tune: 0.0, gain_db: -3.0, pan: 0.1, notes: &[39] },
    PieceDef { name: "Chimbal fechado", inst: HAT_C, tune: 0.0, gain_db: 0.0, pan: -0.35, notes: &[42, 22] },
    PieceDef { name: "Chimbal no pedal", inst: HAT_C, tune: -1.0, gain_db: -8.0, pan: -0.35, notes: &[44] },
    PieceDef { name: "Chimbal aberto", inst: HAT_O, tune: 0.0, gain_db: 0.0, pan: -0.35, notes: &[46, 26] },
    PieceDef { name: "Tom 1", inst: TOM_H, tune: 2.0, gain_db: 0.0, pan: -0.25, notes: &[48, 50] },
    PieceDef { name: "Tom 2", inst: TOM_H, tune: -2.0, gain_db: 0.0, pan: 0.0, notes: &[45, 47] },
    PieceDef { name: "Surdo", inst: TOM_L, tune: 0.0, gain_db: 0.0, pan: 0.3, notes: &[43, 41] },
    PieceDef { name: "Condução", inst: RIDE, tune: 0.0, gain_db: 0.0, pan: 0.4, notes: &[51, 59] },
    PieceDef { name: "Cúpula", inst: RIDE, tune: 3.0, gain_db: 2.0, pan: 0.4, notes: &[53] },
    PieceDef { name: "Prato 1", inst: CRASH, tune: 0.0, gain_db: 0.0, pan: -0.45, notes: &[49, 55] },
    PieceDef { name: "Prato 2", inst: CRASH, tune: -2.0, gain_db: 0.0, pan: 0.5, notes: &[57, 52] },
];

// ------------------------------------------------------------------ preset

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DrumMode {
    /// Kit tocado por MIDI.
    #[default]
    Midi,
    /// Bateria acústica com microfones.
    Microfonada,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum PieceSource {
    /// Som de um kit do Corrosion: `kit` e `som` pelos nomes (KITS e INST_NAMES).
    Kit { kit: String, som: String },
    /// Amostra do usuário (.wav).
    Arquivo { arquivo: PathBuf },
    Nenhum,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PieceSpec {
    pub fonte: PieceSource,
    pub volume_db: f32,
    /// Semitons (fracionário).
    pub afinacao: f32,
    pub pan: f32,
    pub notas: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicSpec {
    pub nome: String,
    /// Entrada da placa (0 = primeira).
    pub canal: usize,
    pub ganho_db: f32,
    pub pan: f32,
    #[serde(default)]
    pub mudo: bool,
    #[serde(default)]
    pub solo: bool,
    /// (ligado, valores) de gate, equalizador e compressor.
    pub gate: (bool, Vec<f32>),
    pub eq: (bool, Vec<f32>),
    pub comp: (bool, Vec<f32>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrumSetup {
    pub modo: DrumMode,
    pub pecas: Vec<PieceSpec>,
    /// Curva de força: < 1 deixa toques leves mais altos, > 1 pede mais força.
    pub curva: f32,
    /// Para módulos que mandam o pedal do chimbal ao contrário (0 = fechado).
    pub pedal_invertido: bool,
    pub microfones: Vec<MicSpec>,
}

impl Default for DrumSetup {
    fn default() -> Self {
        Self { modo: DrumMode::Midi, pecas: default_pieces(0), curva: 1.0, pedal_invertido: false, microfones: default_mics() }
    }
}

pub fn default_pieces(kit: usize) -> Vec<PieceSpec> {
    let kit_name = crate::drums::KITS[kit.min(crate::drums::KITS.len() - 1)].to_string();
    PIECES
        .iter()
        .map(|p| PieceSpec {
            fonte: PieceSource::Kit { kit: kit_name.clone(), som: crate::rhythm::INST_NAMES[p.inst].to_string() },
            volume_db: p.gain_db,
            afinacao: p.tune,
            pan: p.pan,
            notas: p.notes.to_vec(),
        })
        .collect()
}

/// Microfonação típica de 8 canais. Os canais que a placa não tiver ficam sem som.
pub fn default_mics() -> Vec<MicSpec> {
    // (nome, gate [limiar, release], eq [graves, médios, freq, q, agudos, hp, lp], comp)
    let m = |nome: &str, canal, pan, gate_on, gate: [f32; 2], eq: [f32; 7], comp: [f32; 6]| MicSpec {
        nome: nome.into(),
        canal,
        ganho_db: 0.0,
        pan,
        mudo: false,
        solo: false,
        gate: (gate_on, gate.to_vec()),
        eq: (true, eq.to_vec()),
        comp: (true, comp.to_vec()),
    };
    vec![
        m("Bumbo", 0, 0.0, true, [-40.0, 120.0], [4.0, -6.0, 400.0, 1.0, 3.0, 35.0, 20000.0], [-20.0, 4.0, 10.0, 120.0, 4.0, 100.0]),
        m("Caixa", 1, 0.05, true, [-38.0, 150.0], [2.0, -2.0, 900.0, 1.2, 3.0, 80.0, 20000.0], [-18.0, 3.0, 8.0, 150.0, 3.0, 100.0]),
        m("Chimbal", 2, -0.4, false, [-60.0, 80.0], [-6.0, 0.0, 800.0, 0.8, 2.0, 250.0, 20000.0], [-24.0, 2.0, 5.0, 120.0, 2.0, 100.0]),
        m("Tom 1", 3, -0.25, true, [-38.0, 250.0], [2.0, -4.0, 500.0, 1.0, 2.0, 60.0, 20000.0], [-20.0, 3.0, 10.0, 200.0, 3.0, 100.0]),
        m("Tom 2", 4, 0.0, true, [-38.0, 300.0], [2.0, -4.0, 450.0, 1.0, 2.0, 55.0, 20000.0], [-20.0, 3.0, 10.0, 200.0, 3.0, 100.0]),
        m("Surdo", 5, 0.3, true, [-40.0, 350.0], [3.0, -4.0, 400.0, 1.0, 2.0, 45.0, 20000.0], [-20.0, 3.0, 10.0, 250.0, 3.0, 100.0]),
        m("Overhead E", 6, -0.8, false, [-70.0, 80.0], [-2.0, 0.0, 800.0, 0.8, 2.0, 120.0, 20000.0], [-20.0, 2.0, 20.0, 200.0, 2.0, 100.0]),
        m("Overhead D", 7, 0.8, false, [-70.0, 80.0], [-2.0, 0.0, 800.0, 0.8, 2.0, 120.0, 20000.0], [-20.0, 2.0, 20.0, 200.0, 2.0, 100.0]),
    ]
}

// ------------------------------------------------------------------ tempo real

/// Mensagem MIDI de até 3 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiEv(pub [u8; 3]);

/// Som de uma peça, em forma que a thread de áudio usa sem alocar.
#[derive(Debug, Clone, Copy)]
pub enum SourceRt {
    Kit { kit: u8, inst: u8 },
    Data { data: &'static [f32], sr: f32 },
    Off,
}

#[derive(Clone, Copy)]
pub enum KitCmd {
    Source(u8, SourceRt),
    /// nota → peça (255 = nenhuma).
    Map([u8; 128]),
    /// Toca a peça com a força dada (pad clicado na tela).
    Hit(u8, u8),
}

pub struct PieceShared {
    pub gain: AtomicF32,
    pub rate: AtomicF32,
    pub pan: AtomicF32,
    /// Quantas vezes tocou (a interface pisca o pad quando muda).
    pub hits: AtomicU32,
}

pub const MAX_MICS: usize = 16;

pub struct MicShared {
    pub gain_db: AtomicF32,
    pub pan: AtomicF32,
    pub mute: AtomicBool,
    pub solo: AtomicBool,
    /// Gate, equalizador e compressor (o `bypass` de cada um é o liga/desliga).
    pub fx: [Arc<SlotShared>; 3],
    pub peak: AtomicF32,
}

/// Estado da aba Bateria visto pela interface e pela thread de áudio.
pub struct DrumShared {
    /// 0 = desligada (outras abas), 1 = kit por MIDI, 2 = microfonada.
    pub mode: AtomicU32,
    pub curve: AtomicF32,
    pub pedal_inverted: AtomicBool,
    pub pieces: Vec<PieceShared>,
    /// Posição do pedal do chimbal (0 aberto … 127 fechado).
    pub pedal: AtomicU32,
    pub mics: Vec<MicShared>,
    pub mic_count: AtomicU32,
    /// Última nota recebida (para "aprender") e contador de mensagens.
    pub last_note: AtomicU32,
    /// Conta as notas recebidas (para o "aprender" perceber até a mesma nota repetida).
    pub note_seq: AtomicU32,
    pub midi_events: AtomicU32,
    /// Lado de entrada da fila MIDI da execução atual (porta MIDI e pads da tela).
    pub midi_tx: Mutex<Option<rtrb::Producer<MidiEv>>>,
}

impl Default for DrumShared {
    fn default() -> Self {
        let fx = |k: BuiltinKind| Arc::new(SlotShared::new(k.defs(), &[], false));
        Self {
            mode: AtomicU32::new(0),
            curve: AtomicF32::new(1.0),
            pedal_inverted: AtomicBool::new(false),
            pieces: (0..NUM_PIECES).map(|_| PieceShared { gain: AtomicF32::new(1.0), rate: AtomicF32::new(1.0), pan: AtomicF32::new(0.0), hits: AtomicU32::new(0) }).collect(),
            pedal: AtomicU32::new(0),
            mics: (0..MAX_MICS)
                .map(|_| MicShared {
                    gain_db: AtomicF32::new(0.0),
                    pan: AtomicF32::new(0.0),
                    mute: AtomicBool::new(false),
                    solo: AtomicBool::new(false),
                    fx: [fx(BuiltinKind::Gate), fx(BuiltinKind::Eq), fx(BuiltinKind::Compressor)],
                    peak: AtomicF32::new(0.0),
                })
                .collect(),
            mic_count: AtomicU32::new(0),
            last_note: AtomicU32::new(u32::MAX),
            note_seq: AtomicU32::new(0),
            midi_events: AtomicU32::new(0),
            midi_tx: Mutex::new(None),
        }
    }
}

impl DrumShared {
    /// Manda uma mensagem MIDI para a thread de áudio (porta MIDI ou pad clicado).
    pub fn send_midi(&self, ev: MidiEv) {
        if let Ok(mut g) = self.midi_tx.lock() {
            if let Some(tx) = g.as_mut() {
                let _ = tx.push(ev);
            }
        }
    }

    /// Copia volume, afinação e pan das peças, a curva e o pedal para os atômicos.
    pub fn apply_pieces(&self, s: &DrumSetup) {
        for (p, spec) in self.pieces.iter().zip(&s.pecas) {
            p.gain.set(db_to_gain(spec.volume_db));
            p.rate.set(2f32.powf(spec.afinacao / 12.0));
            p.pan.set(spec.pan);
        }
        self.curve.set(s.curva.clamp(0.3, 3.0));
        self.pedal_inverted.store(s.pedal_invertido, Ordering::Relaxed);
    }

    /// Tudo (peças e microfones). Os controles dos microfones são editados
    /// direto nos atômicos; chame só ao carregar um preset.
    pub fn apply_levels(&self, s: &DrumSetup) {
        self.apply_pieces(s);
        self.mic_count.store(s.microfones.len().min(MAX_MICS) as u32, Ordering::Relaxed);
        for (m, spec) in self.mics.iter().zip(&s.microfones) {
            m.gain_db.set(spec.ganho_db);
            m.pan.set(spec.pan);
            m.mute.store(spec.mudo, Ordering::Relaxed);
            m.solo.store(spec.solo, Ordering::Relaxed);
            for (sh, (on, vals)) in m.fx.iter().zip([&spec.gate, &spec.eq, &spec.comp]) {
                sh.bypass.store(!*on, Ordering::Relaxed);
                for (k, v) in vals.iter().enumerate() {
                    if let Some(a) = sh.params.get(k) {
                        a.set(*v);
                    }
                }
            }
        }
    }

    /// Lê de volta os ajustes dos microfones (mexidos na interface) para o preset.
    pub fn capture_mics(&self, s: &mut DrumSetup) {
        for (m, spec) in self.mics.iter().zip(s.microfones.iter_mut()) {
            spec.ganho_db = m.gain_db.get();
            spec.pan = m.pan.get();
            spec.mudo = m.mute.load(Ordering::Relaxed);
            spec.solo = m.solo.load(Ordering::Relaxed);
            for (sh, slot) in m.fx.iter().zip([&mut spec.gate, &mut spec.eq, &mut spec.comp]) {
                *slot = (!sh.bypassed(), sh.values());
            }
        }
    }
}

/// Tabela nota → peça a partir do preset.
pub fn note_map(s: &DrumSetup) -> [u8; 128] {
    let mut map = [255u8; 128];
    for (i, p) in s.pecas.iter().enumerate().take(NUM_PIECES) {
        for &n in &p.notas {
            if (n as usize) < 128 {
                map[n as usize] = i as u8;
            }
        }
    }
    map
}

/// Toca o kit na thread de áudio.
pub struct KitPlayer {
    dm: DrumMachine,
    sources: [SourceRt; NUM_PIECES],
    map: [u8; 128],
    pedal: u8,
    shared: Arc<DrumShared>,
    cmds: Consumer<KitCmd>,
    midi: Consumer<MidiEv>,
}

impl KitPlayer {
    pub fn new(sr: f32, shared: Arc<DrumShared>, cmds: Consumer<KitCmd>, midi: Consumer<MidiEv>) -> Self {
        let mut sources = [SourceRt::Off; NUM_PIECES];
        for (i, p) in PIECES.iter().enumerate() {
            sources[i] = SourceRt::Kit { kit: 0, inst: p.inst as u8 };
        }
        let mut map = [255u8; 128];
        for (i, p) in PIECES.iter().enumerate() {
            for &n in p.notes {
                map[n as usize] = i as u8;
            }
        }
        Self { dm: DrumMachine::new(sr), sources, map, pedal: 0, shared, cmds, midi }
    }

    fn pedal_closed(&self) -> f32 {
        let v = self.pedal as f32 / 127.0;
        if self.shared.pedal_inverted.load(Ordering::Relaxed) {
            1.0 - v
        } else {
            v
        }
    }

    fn handle(&mut self, ev: MidiEv) {
        let [status, d1, d2] = ev.0;
        self.shared.midi_events.fetch_add(1, Ordering::Relaxed);
        match status & 0xF0 {
            0x90 if d2 > 0 => {
                self.shared.last_note.store(d1 as u32, Ordering::Relaxed);
                self.shared.note_seq.fetch_add(1, Ordering::Relaxed);
                let p = self.map[(d1 & 0x7F) as usize];
                if (p as usize) < NUM_PIECES {
                    self.hit(p as usize, d2);
                }
            }
            0xB0 if d1 == 4 => {
                let was = self.pedal_closed();
                self.pedal = d2;
                self.shared.pedal.store(d2 as u32, Ordering::Relaxed);
                // Fechar o pedal abafa o chimbal aberto, como no instrumento.
                if was < 0.78 && self.pedal_closed() >= 0.78 {
                    self.dm.choke(HH_OPEN as u8);
                }
            }
            // Aftertouch (segurar o prato com a mão): abafa a peça.
            0xA0 if d2 > 64 => {
                let p = self.map[(d1 & 0x7F) as usize];
                if (p as usize) < NUM_PIECES {
                    self.dm.choke(p);
                }
            }
            _ => {}
        }
    }

    fn hit(&mut self, mut piece: usize, vel: u8) {
        let mut cut_after = None;
        if piece == HH_OPEN {
            let closed = self.pedal_closed();
            if closed >= 0.78 {
                piece = HH_CLOSED;
            } else if closed >= 0.3 {
                // Meio aberto: o som aberto, mas curto.
                cut_after = Some(0.12 + (0.78 - closed) * 0.6);
            }
        }
        if piece == HH_CLOSED || piece == HH_PEDAL {
            self.dm.choke(HH_OPEN as u8);
        }
        let sh = &self.shared.pieces[piece];
        sh.hits.fetch_add(1, Ordering::Relaxed);
        let curve = self.shared.curve.get();
        let v = (vel as f32 / 127.0).clamp(0.0, 1.0).powf(curve);
        let t = Tweak { rate: sh.rate.get(), gain: sh.gain.get(), pan: sh.pan.get(), piece: piece as u8, cut_after };
        match self.sources[piece] {
            SourceRt::Kit { kit, inst } => self.dm.trigger_with(inst as usize, v, kit as usize, t),
            SourceRt::Data { data, sr } => self.dm.trigger_data(data, sr, v, t),
            SourceRt::Off => {}
        }
    }

    /// Processa comandos e MIDI. Com `render`, escreve o kit em `l`/`r`.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], render: bool) {
        while let Ok(c) = self.cmds.pop() {
            match c {
                KitCmd::Source(p, s) => {
                    if (p as usize) < NUM_PIECES {
                        self.sources[p as usize] = s;
                    }
                }
                KitCmd::Map(m) => self.map = m,
                KitCmd::Hit(p, v) => {
                    if render && (p as usize) < NUM_PIECES {
                        self.hit(p as usize, v);
                    }
                }
            }
        }
        while let Ok(ev) = self.midi.pop() {
            if render {
                self.handle(ev);
            }
        }
        if render {
            for i in 0..l.len() {
                let (a, b) = self.dm.tick(1.0, 0.0);
                l[i] = a;
                r[i] = b;
            }
        }
    }
}

/// Soma os microfones da bateria, cada um com a sua cadeia.
pub struct MicMixer {
    shared: Arc<DrumShared>,
    procs: Vec<[Box<dyn Processor>; 3]>,
    buf: Vec<f32>,
    scratch: Vec<f32>,
    gains: Vec<(f32, f32)>,
}

impl MicMixer {
    pub fn new(sr: f32, shared: Arc<DrumShared>) -> Self {
        let procs = shared
            .mics
            .iter()
            .map(|m| [BuiltinKind::Gate.build(sr, m.fx[0].clone()), BuiltinKind::Eq.build(sr, m.fx[1].clone()), BuiltinKind::Compressor.build(sr, m.fx[2].clone())])
            .collect();
        Self { shared, procs, buf: vec![0.0; MAX_BLOCK], scratch: vec![0.0; MAX_BLOCK], gains: vec![(0.0, 0.0); MAX_MICS] }
    }

    /// `inputs[i]` = canal capturado para o microfone `i`. Escreve a soma estéreo em `l`/`r`.
    pub fn process(&mut self, inputs: &[&[f32]], l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(MAX_BLOCK);
        l[..n].fill(0.0);
        r[..n].fill(0.0);
        let count = (self.shared.mic_count.load(Ordering::Relaxed) as usize).min(inputs.len()).min(MAX_MICS);
        let any_solo = self.shared.mics[..count].iter().any(|m| m.solo.load(Ordering::Relaxed));
        for (i, input) in inputs.iter().enumerate().take(count) {
            let m = &self.shared.mics[i];
            let g = db_to_gain(m.gain_db.get());
            let buf = &mut self.buf[..n];
            buf.copy_from_slice(&input[..n]);
            for x in buf.iter_mut() {
                *x *= g;
            }
            for (k, p) in self.procs[i].iter_mut().enumerate() {
                if !m.fx[k].bypassed() {
                    let mut st = false;
                    p.process(buf, &mut self.scratch[..n], &mut st);
                }
            }
            let peak = buf.iter().fold(0.0f32, |a, v| a.max(v.abs()));
            m.peak.set(m.peak.get().max(peak));
            let audible = !m.mute.load(Ordering::Relaxed) && (!any_solo || m.solo.load(Ordering::Relaxed));
            let p = m.pan.get().clamp(-1.0, 1.0);
            // Pan de potência constante; rampas por bloco evitam estalos ao mexer.
            let target = if audible {
                let a = (p + 1.0) * std::f32::consts::FRAC_PI_4;
                (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2)
            } else {
                (0.0, 0.0)
            };
            let (gl0, gr0) = self.gains[i];
            let step = 1.0 / n.max(1) as f32;
            for (k, x) in buf.iter().enumerate() {
                let t = (k + 1) as f32 * step;
                l[k] += x * (gl0 + (target.0 - gl0) * t);
                r[k] += x * (gr0 + (target.1 - gr0) * t);
            }
            self.gains[i] = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    fn player() -> (KitPlayer, rtrb::Producer<KitCmd>, rtrb::Producer<MidiEv>, Arc<DrumShared>) {
        let shared = Arc::new(DrumShared::default());
        shared.apply_levels(&DrumSetup::default());
        let (ct, cr) = RingBuffer::new(64);
        let (mt, mr) = RingBuffer::new(256);
        (KitPlayer::new(48000.0, shared.clone(), cr, mr), ct, mt, shared)
    }

    fn render(k: &mut KitPlayer, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        for (a, b) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            k.process(a, b, true);
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn general_midi_notes_play_the_right_pieces() {
        let (mut k, _c, mut m, shared) = player();
        for (note, piece) in [(36u8, 0usize), (38, 1), (42, HH_CLOSED), (46, HH_OPEN), (49, 12), (51, 10), (45, 8)] {
            m.push(MidiEv([0x99, note, 100])).unwrap();
            let before = shared.pieces[piece].hits.load(Ordering::Relaxed);
            let (l, _) = render(&mut k, 4800);
            assert_eq!(shared.pieces[piece].hits.load(Ordering::Relaxed), before + 1, "nota {note}");
            assert!(rms(&l) > 0.003, "nota {note} sem som");
        }
    }

    #[test]
    fn velocity_and_volume_change_the_level() {
        let level = |vel: u8, gain_db: f32| {
            let (mut k, _c, mut m, shared) = player();
            shared.pieces[1].gain.set(db_to_gain(gain_db));
            m.push(MidiEv([0x90, 38, vel])).unwrap();
            rms(&render(&mut k, 9600).0)
        };
        assert!(level(127, 0.0) > level(40, 0.0) * 2.0, "força não muda o volume");
        assert!(level(100, 0.0) > level(100, -12.0) * 3.0, "volume da peça não funciona");
    }

    #[test]
    fn closed_pedal_turns_the_open_hat_into_closed() {
        let (mut k, _c, mut m, shared) = player();
        m.push(MidiEv([0xB0, 4, 127])).unwrap(); // pedal fechado
        m.push(MidiEv([0x90, 46, 100])).unwrap(); // bate no chimbal (nota de aberto)
        render(&mut k, 2400);
        assert_eq!(shared.pieces[HH_CLOSED].hits.load(Ordering::Relaxed), 1);
        assert_eq!(shared.pieces[HH_OPEN].hits.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn closing_the_pedal_chokes_the_open_hat() {
        let (mut k, _c, mut m, _s) = player();
        m.push(MidiEv([0xB0, 4, 0])).unwrap();
        m.push(MidiEv([0x90, 46, 110])).unwrap();
        let (open, _) = render(&mut k, 24000);
        let (mut k2, _c2, mut m2, _s2) = player();
        m2.push(MidiEv([0xB0, 4, 0])).unwrap();
        m2.push(MidiEv([0x90, 46, 110])).unwrap();
        render(&mut k2, 4800);
        m2.push(MidiEv([0xB0, 4, 127])).unwrap();
        let (choked, _) = render(&mut k2, 19200);
        assert!(rms(&choked[2400..]) < rms(&open[7200..]) * 0.2, "o chimbal aberto não foi abafado");
    }

    #[test]
    fn tuning_and_user_samples() {
        // Amostra do usuário: um seno de 1 kHz a 44,1 kHz, afinado uma oitava acima.
        let data: &'static [f32] = Box::leak((0..44100).map(|i| 0.5 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44100.0).sin()).collect::<Vec<_>>().into_boxed_slice());
        let (mut k, mut c, mut m, shared) = player();
        c.push(KitCmd::Source(0, SourceRt::Data { data, sr: 44100.0 })).unwrap();
        shared.pieces[0].rate.set(2.0);
        m.push(MidiEv([0x90, 36, 127])).unwrap();
        let (l, _) = render(&mut k, 9600);
        let x = &l[100..4900];
        let crossings = x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        let hz = crossings as f32 / (x.len() as f32 / 48000.0);
        assert!((hz - 2000.0).abs() < 60.0, "afinação: {hz} Hz");
    }

    #[test]
    fn mic_mixer_pans_mutes_and_solos() {
        let shared = Arc::new(DrumShared::default());
        let mut setup = DrumSetup::default();
        for m in setup.microfones.iter_mut() {
            m.gate.0 = false;
            m.eq.0 = false;
            m.comp.0 = false;
            m.pan = 0.0;
        }
        setup.microfones.truncate(2);
        setup.microfones[0].pan = -1.0;
        setup.microfones[1].pan = 1.0;
        shared.apply_levels(&setup);
        let mut mix = MicMixer::new(48000.0, shared.clone());
        let a = vec![0.5f32; 128];
        let b = vec![0.25f32; 128];
        let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
        for _ in 0..2 {
            mix.process(&[&a, &b], &mut l, &mut r);
        }
        assert!((l[100] - 0.5 * std::f32::consts::SQRT_2).abs() < 1e-3 && (r[100] - 0.25 * std::f32::consts::SQRT_2).abs() < 1e-3, "pan: {} {}", l[100], r[100]);
        shared.mics[1].solo.store(true, Ordering::Relaxed);
        for _ in 0..2 {
            mix.process(&[&a, &b], &mut l, &mut r);
        }
        assert!(l[100].abs() < 1e-4, "solo deveria calar o microfone 1");
        shared.mics[1].mute.store(true, Ordering::Relaxed);
        for _ in 0..2 {
            mix.process(&[&a, &b], &mut l, &mut r);
        }
        assert!(r[100].abs() < 1e-4, "mudo deveria calar o microfone 2");
    }
}
