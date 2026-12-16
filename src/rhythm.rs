//! Ritmo: relógio de batidas, metrônomo, bateria sintetizada e looper.
//!
//! Roda na thread de áudio, depois da cadeia de efeitos e antes do volume
//! mestre. A interface conversa só por atômicos (`RhythmCtl`), inclusive a grade
//! do ritmo personalizado, que pode ser editada com o ritmo tocando.

use crate::params::{db_to_gain, AtomicF32};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

// ------------------------------------------------------------------ instrumentos

pub const NUM_INST: usize = 10;
pub const INST_NAMES: [&str; NUM_INST] =
    ["Bumbo", "Caixa", "Aro", "Palmas", "Chimbal fechado", "Chimbal aberto", "Condução", "Prato", "Tom", "Surdo"];
const KICK: usize = 0;
const SNARE: usize = 1;
const RIM: usize = 2;
const CLAP: usize = 3;
const HAT_C: usize = 4;
const HAT_O: usize = 5;
const RIDE: usize = 6;
const CRASH: usize = 7;
const TOM_H: usize = 8;
const TOM_L: usize = 9;
const CLICK_HI: usize = 10;
const CLICK_LO: usize = 11;

/// Intensidade de cada nível da grade: 0 = vazio, 1 = fantasma, 2 = normal, 3 = acento.
pub const LEVEL_VEL: [f32; 4] = [0.0, 0.38, 0.72, 1.0];

pub const KITS: [&str; 3] = ["Acústica", "Eletrônica", "Vintage"];

struct Kit {
    kick_hi: f32,
    kick_lo: f32,
    kick_drop_ms: f32,
    kick_decay_ms: f32,
    kick_click: f32,
    snare_tone: f32,
    snare_decay_ms: f32,
    snare_noise: f32,
    hat_hp: f32,
    hat_c_ms: f32,
    out_lp: f32,
}

const KIT_PARAMS: [Kit; 3] = [
    Kit { kick_hi: 130.0, kick_lo: 52.0, kick_drop_ms: 25.0, kick_decay_ms: 320.0, kick_click: 0.35, snare_tone: 190.0, snare_decay_ms: 170.0, snare_noise: 0.8, hat_hp: 7000.0, hat_c_ms: 45.0, out_lp: 15000.0 },
    Kit { kick_hi: 160.0, kick_lo: 46.0, kick_drop_ms: 45.0, kick_decay_ms: 650.0, kick_click: 0.12, snare_tone: 210.0, snare_decay_ms: 140.0, snare_noise: 0.9, hat_hp: 8500.0, hat_c_ms: 30.0, out_lp: 18000.0 },
    Kit { kick_hi: 110.0, kick_lo: 58.0, kick_drop_ms: 20.0, kick_decay_ms: 230.0, kick_click: 0.1, snare_tone: 175.0, snare_decay_ms: 130.0, snare_noise: 0.6, hat_hp: 5500.0, hat_c_ms: 55.0, out_lp: 6500.0 },
];

// ------------------------------------------------------------------ padrões

pub const MAX_STEPS: usize = 32;

#[derive(Clone)]
pub struct Pattern {
    pub name: &'static str,
    pub beats: u8,
    /// Passos por tempo: 4 = semicolcheias, 3 = tercinas.
    pub spb: u8,
    pub grid: [[u8; MAX_STEPS]; NUM_INST],
}

impl Pattern {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn steps(&self) -> usize {
        self.beats as usize * self.spb as usize
    }
}

const fn parse_level(c: u8) -> u8 {
    match c {
        b'X' => 3,
        b'x' => 2,
        b'o' => 1,
        _ => 0,
    }
}

fn build(name: &'static str, beats: u8, spb: u8, tracks: &[(usize, &str)]) -> Pattern {
    let mut grid = [[0u8; MAX_STEPS]; NUM_INST];
    for (inst, s) in tracks {
        for (i, c) in s.bytes().enumerate().take(MAX_STEPS) {
            grid[*inst][i] = parse_level(c);
        }
    }
    Pattern { name, beats, spb, grid }
}

/// Ritmos prontos. Notação: X acento, x normal, o fantasma, . pausa.
pub fn builtin_patterns() -> Vec<Pattern> {
    vec![
        build("Pop", 4, 4, &[(KICK, "x.......x.x....."), (SNARE, "....X.......X..."), (HAT_C, "x.x.x.x.x.x.x.x.")]),
        build("Rock", 4, 4, &[(KICK, "X.....x.x.....x."), (SNARE, "....X.......X..."), (HAT_C, "X.x.X.x.X.x.X.x.")]),
        build("Balada", 4, 4, &[(KICK, "x.........x....."), (SNARE, "........X......."), (HAT_C, "x.x.x.x.x.x.x.x.")]),
        build("Metal", 4, 4, &[(KICK, "xxxxxxxxxxxxxxxx"), (SNARE, "....X.......X..."), (RIDE, "X...x...X...x...")]),
        build("Punk", 4, 4, &[(KICK, "x...x...x...x..."), (SNARE, "..X...X...X...X."), (RIDE, "x.x.x.x.x.x.x.x.")]),
        build("Funk", 4, 4, &[(KICK, "x.x.......x..x.."), (SNARE, "....X..o.o..X..o"), (HAT_C, "xoxoxoxoxoxoxoxo")]),
        build("Disco", 4, 4, &[(KICK, "x...x...x...x..."), (SNARE, "....X.......X..."), (HAT_C, "x...x...x...x..."), (HAT_O, "..x...x...x...x.")]),
        build("Hip-hop", 4, 4, &[(KICK, "X......x..x....."), (SNARE, "....X.......X..."), (HAT_C, "x.x.x.x.x.x.x.x.")]),
        build("Reggae", 4, 4, &[(KICK, "........X......."), (RIM, "........X......."), (HAT_C, "..x...x...x...x.")]),
        build("Bossa nova", 4, 4, &[(KICK, "x..xx..xx..xx..x"), (RIM, "x..x..x...x.x..."), (HAT_C, "oooooooooooooooo")]),
        build("Samba", 4, 4, &[(KICK, "x..Xx..Xx..Xx..X"), (RIM, "..x..x....x..x.."), (HAT_C, "XooxXooxXooxXoox")]),
        build("Blues shuffle", 4, 3, &[(KICK, "x.....x....."), (SNARE, "...X.....X.."), (HAT_C, "x.xx.xx.xx.x")]),
        build("Valsa (3/4)", 3, 4, &[(KICK, "x..........."), (SNARE, "....x...x..."), (HAT_C, "x.x.x.x.x.x.")]),
    ]
}

// ------------------------------------------------------------------ controle

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum LoopState {
    Empty = 0,
    /// Esperando o próximo compasso para começar a gravar.
    Armed = 1,
    Recording = 2,
    /// Esperando o próximo compasso para fechar a gravação.
    Closing = 3,
    Playing = 4,
    Overdub = 5,
    Stopped = 6,
    /// Preparando a camada de overdub (fundindo a anterior), dura frações de segundo.
    Preparing = 7,
}

impl LoopState {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Armed,
            2 => Self::Recording,
            3 => Self::Closing,
            4 => Self::Playing,
            5 => Self::Overdub,
            6 => Self::Stopped,
            7 => Self::Preparing,
            _ => Self::Empty,
        }
    }
}

pub const CMD_NONE: u32 = 0;
pub const CMD_MAIN: u32 = 1;
pub const CMD_STOP: u32 = 2;
pub const CMD_UNDO: u32 = 3;
pub const CMD_CLEAR: u32 = 4;

pub const LOOP_SECONDS: f32 = 60.0;

/// Tudo o que a interface controla e lê. Compartilhado sem locks.
pub struct RhythmCtl {
    pub bpm: AtomicF32,
    pub running: AtomicBool,
    pub metro_on: AtomicBool,
    pub metro_db: AtomicF32,
    pub metro_beats: AtomicU32,
    pub drums_on: AtomicBool,
    /// Índice do ritmo pronto; `builtin_patterns().len()` = ritmo personalizado.
    pub pattern: AtomicU32,
    pub kit: AtomicU32,
    pub drums_db: AtomicF32,
    pub custom_beats: AtomicU32,
    pub custom_spb: AtomicU32,
    pub custom_grid: Vec<AtomicU8>,
    pub loop_db: AtomicF32,
    pub loop_sync: AtomicBool,
    pub loop_cmd: AtomicU32,
    // --- estado, escrito pela thread de áudio
    pub beat: AtomicU32,
    pub beats_in_bar: AtomicU32,
    pub step: AtomicU32,
    pub loop_state: AtomicU32,
    pub loop_len: AtomicU32,
    pub loop_pos: AtomicU32,
    pub loop_layers: AtomicU32,
    pub can_undo: AtomicBool,
}

impl Default for RhythmCtl {
    fn default() -> Self {
        Self {
            bpm: AtomicF32::new(100.0),
            running: AtomicBool::new(false),
            metro_on: AtomicBool::new(true),
            metro_db: AtomicF32::new(-10.0),
            metro_beats: AtomicU32::new(4),
            drums_on: AtomicBool::new(false),
            pattern: AtomicU32::new(1),
            kit: AtomicU32::new(0),
            drums_db: AtomicF32::new(-8.0),
            custom_beats: AtomicU32::new(4),
            custom_spb: AtomicU32::new(4),
            custom_grid: (0..NUM_INST * MAX_STEPS).map(|_| AtomicU8::new(0)).collect(),
            loop_db: AtomicF32::new(0.0),
            loop_sync: AtomicBool::new(true),
            loop_cmd: AtomicU32::new(CMD_NONE),
            beat: AtomicU32::new(0),
            beats_in_bar: AtomicU32::new(4),
            step: AtomicU32::new(0),
            loop_state: AtomicU32::new(0),
            loop_len: AtomicU32::new(0),
            loop_pos: AtomicU32::new(0),
            loop_layers: AtomicU32::new(0),
            can_undo: AtomicBool::new(false),
        }
    }
}

impl RhythmCtl {
    pub fn cell(&self, inst: usize, step: usize) -> u8 {
        self.custom_grid[inst * MAX_STEPS + step].load(Ordering::Relaxed)
    }
    pub fn set_cell(&self, inst: usize, step: usize, v: u8) {
        self.custom_grid[inst * MAX_STEPS + step].store(v.min(3), Ordering::Relaxed)
    }
    pub fn custom_steps(&self) -> usize {
        (self.custom_beats.load(Ordering::Relaxed) * self.custom_spb.load(Ordering::Relaxed)) as usize
    }
    /// Copia um ritmo pronto para a grade personalizada.
    pub fn copy_into_custom(&self, p: &Pattern) {
        self.custom_beats.store(p.beats as u32, Ordering::Relaxed);
        self.custom_spb.store(p.spb as u32, Ordering::Relaxed);
        for i in 0..NUM_INST {
            for s in 0..MAX_STEPS {
                self.set_cell(i, s, p.grid[i][s]);
            }
        }
    }
}

// ------------------------------------------------------------------ vozes

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    inst: usize,
    t: u32,
    phase: f32,
    freq: f32,
    freq_end: f32,
    fcoef: f32,
    tamp: f32,
    tcoef: f32,
    namp: f32,
    ncoef: f32,
    nstart: f32,
    hp_a: f32,
    hp1: f32,
    hp2: f32,
    lp_a: f32,
    lp: f32,
    out_a: f32,
    out_lp: f32,
    pan_l: f32,
    pan_r: f32,
    seed: u32,
}

struct Synth {
    sr: f32,
    voices: [Voice; 32],
    seed: u32,
}

impl Synth {
    fn coef(&self, ms: f32) -> f32 {
        (-1.0 / (ms.max(0.1) * 0.001 * self.sr)).exp()
    }
    fn pole(&self, hz: f32) -> f32 {
        1.0 - (-2.0 * PI * hz.min(self.sr * 0.45) / self.sr).exp()
    }

    fn trigger(&mut self, inst: usize, vel: f32, kit: &Kit) {
        if vel <= 0.0 {
            return;
        }
        if inst == HAT_C {
            // Chimbal fechado abafa o aberto, como no instrumento de verdade.
            for v in self.voices.iter_mut().filter(|v| v.active && v.inst == HAT_O) {
                v.namp *= 0.05;
            }
        }
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut v = Voice { active: true, inst, seed: self.seed | 1, pan_l: 1.0, pan_r: 1.0, ..Default::default() };
        let pan = |p: f32| ((1.0 - p).min(1.0), (1.0 + p).min(1.0));
        let (mut tone, mut noise) = ((0.0, 0.0, 1.0, 0.0, 1.0), (0.0, 1.0, 1000.0, 12000.0));
        // tone = (amp, freq, freq_end/freq, drop_ms, decay coef) | noise = (amp, decay coef, hp, lp)
        let mut p = 0.0;
        match inst {
            KICK => {
                v.freq = kit.kick_hi;
                v.freq_end = kit.kick_lo;
                v.fcoef = self.coef(kit.kick_drop_ms);
                tone = (vel, 0.0, 0.0, 0.0, self.coef(kit.kick_decay_ms));
                noise = (vel * kit.kick_click, self.coef(2.0), 1500.0, 8000.0);
            }
            SNARE => {
                v.freq = kit.snare_tone;
                v.freq_end = kit.snare_tone * 0.92;
                v.fcoef = self.coef(30.0);
                tone = (0.5 * vel, 0.0, 0.0, 0.0, self.coef(60.0));
                noise = (vel * kit.snare_noise, self.coef(kit.snare_decay_ms), 1200.0, 9000.0);
            }
            RIM => {
                v.freq = 1700.0;
                v.freq_end = 1650.0;
                tone = (0.55 * vel, 0.0, 0.0, 0.0, self.coef(10.0));
                noise = (0.45 * vel, self.coef(6.0), 2000.0, 9000.0);
                p = -0.15;
            }
            CLAP => {
                noise = (0.9 * vel, self.coef(110.0), 900.0, 2600.0);
                p = 0.1;
            }
            HAT_C => {
                noise = (0.5 * vel, self.coef(kit.hat_c_ms), kit.hat_hp, 16000.0);
                p = 0.3;
            }
            HAT_O => {
                noise = (0.42 * vel, self.coef(330.0), kit.hat_hp, 16000.0);
                p = 0.3;
            }
            RIDE => {
                v.freq = 3150.0;
                v.freq_end = 3150.0;
                tone = (0.12 * vel, 0.0, 0.0, 0.0, self.coef(450.0));
                noise = (0.28 * vel, self.coef(900.0), 5000.0, 12000.0);
                p = -0.3;
            }
            CRASH => {
                noise = (0.5 * vel, self.coef(1400.0), 4000.0, 15000.0);
                p = -0.2;
            }
            TOM_H => {
                v.freq = 185.0;
                v.freq_end = 140.0;
                v.fcoef = self.coef(60.0);
                tone = (0.8 * vel, 0.0, 0.0, 0.0, self.coef(260.0));
                noise = (0.12 * vel, self.coef(8.0), 1000.0, 6000.0);
                p = -0.25;
            }
            TOM_L => {
                v.freq = 115.0;
                v.freq_end = 86.0;
                v.fcoef = self.coef(70.0);
                tone = (0.85 * vel, 0.0, 0.0, 0.0, self.coef(340.0));
                noise = (0.12 * vel, self.coef(8.0), 800.0, 5000.0);
                p = 0.25;
            }
            CLICK_HI | CLICK_LO => {
                v.freq = if inst == CLICK_HI { 1600.0 } else { 1100.0 };
                v.freq_end = v.freq;
                tone = (if inst == CLICK_HI { 0.8 } else { 0.55 } * vel, 0.0, 0.0, 0.0, self.coef(18.0));
            }
            _ => return,
        }
        v.tamp = tone.0;
        v.tcoef = tone.4;
        if v.fcoef == 0.0 {
            v.fcoef = 1.0;
        }
        v.namp = noise.0;
        v.nstart = noise.0;
        v.ncoef = noise.1;
        v.hp_a = self.pole(noise.2);
        v.lp_a = self.pole(noise.3);
        let is_click = inst >= CLICK_HI;
        v.out_a = if is_click { 1.0 } else { self.pole(kit.out_lp) };
        let (l, r) = pan(p);
        v.pan_l = l;
        v.pan_r = r;
        // Reaproveita uma voz livre; se não houver, a mais antiga.
        let slot = match self.voices.iter().position(|x| !x.active) {
            Some(i) => i,
            None => self.voices.iter().enumerate().max_by_key(|(_, x)| x.t).map(|(i, _)| i).unwrap_or(0),
        };
        self.voices[slot] = v;
    }

    /// Soma as vozes ativas no quadro (l, r) com os ganhos dados.
    #[inline]
    fn tick(&mut self, drum_g: f32, click_g: f32) -> (f32, f32) {
        let (mut l, mut r) = (0.0f32, 0.0f32);
        let sr = self.sr;
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let mut s = 0.0;
            if v.tamp > 1e-4 {
                s += (2.0 * PI * v.phase).sin() * v.tamp;
                v.phase += v.freq / sr;
                if v.phase >= 1.0 {
                    v.phase -= 1.0;
                }
                v.freq = v.freq_end + (v.freq - v.freq_end) * v.fcoef;
                v.tamp *= v.tcoef;
            }
            if v.namp > 1e-4 {
                v.seed ^= v.seed << 13;
                v.seed ^= v.seed >> 17;
                v.seed ^= v.seed << 5;
                let x = (v.seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
                v.hp1 += v.hp_a * (x - v.hp1);
                let y1 = x - v.hp1;
                v.hp2 += v.hp_a * (y1 - v.hp2);
                let y2 = y1 - v.hp2;
                v.lp += v.lp_a * (y2 - v.lp);
                s += v.lp * v.namp;
                v.namp *= v.ncoef;
                // Palmas: três "batidas" rápidas antes da cauda.
                if v.inst == CLAP && (v.t == (0.011 * sr) as u32 || v.t == (0.022 * sr) as u32) {
                    v.namp = v.nstart;
                }
            }
            v.out_lp += v.out_a * (s - v.out_lp);
            let g = if v.inst >= CLICK_HI { click_g } else { drum_g };
            l += v.out_lp * v.pan_l * g;
            r += v.out_lp * v.pan_r * g;
            v.t += 1;
            if v.tamp <= 1e-4 && v.namp <= 1e-4 && v.out_lp.abs() < 1e-5 {
                v.active = false;
            }
        }
        (l, r)
    }
}

// ------------------------------------------------------------------ motor

pub struct Rhythm {
    ctl: Arc<RhythmCtl>,
    sr: f32,
    patterns: Vec<Pattern>,
    synth: Synth,
    beat_pos: f64,
    was_running: bool,
    last_step: i64,
    last_beat: i64,
    first_bar: bool,
    // looper (estéreo intercalado)
    base: Vec<f32>,
    layer: Vec<f32>,
    cap: usize,
    len: usize,
    pos: usize,
    state: LoopState,
    layer_active: bool,
    prep_pos: usize,
    prep_then: LoopState,
    layers: u32,
    loop_g: f32,
}

impl Rhythm {
    pub fn new(sr: f32, ctl: Arc<RhythmCtl>) -> Self {
        let cap = (LOOP_SECONDS * sr) as usize;
        ctl.loop_state.store(LoopState::Empty as u32, Ordering::Relaxed);
        ctl.loop_len.store(0, Ordering::Relaxed);
        ctl.loop_layers.store(0, Ordering::Relaxed);
        ctl.can_undo.store(false, Ordering::Relaxed);
        Self {
            ctl,
            sr,
            patterns: builtin_patterns(),
            synth: Synth { sr, voices: [Voice::default(); 32], seed: 0x1234_5678 },
            beat_pos: 0.0,
            was_running: false,
            last_step: -1,
            last_beat: -1,
            first_bar: true,
            base: vec![0.0; cap * 2],
            layer: vec![0.0; cap * 2],
            cap,
            len: 0,
            pos: 0,
            state: LoopState::Empty,
            layer_active: false,
            prep_pos: 0,
            prep_then: LoopState::Overdub,
            layers: 0,
            loop_g: 1.0,
        }
    }

    fn sync_active(&self) -> bool {
        self.ctl.loop_sync.load(Ordering::Relaxed) && self.ctl.running.load(Ordering::Relaxed)
    }

    fn finish_recording(&mut self, then: LoopState) {
        self.len = self.pos;
        self.pos = 0;
        if self.len < (0.1 * self.sr) as usize {
            self.state = LoopState::Empty;
            self.len = 0;
            self.layers = 0;
        } else {
            self.state = then;
            self.layers = 1;
        }
    }

    fn start_prepare(&mut self, then: LoopState) {
        self.prep_pos = 0;
        self.prep_then = then;
        self.state = LoopState::Preparing;
    }

    fn handle_cmd(&mut self) {
        let cmd = self.ctl.loop_cmd.swap(CMD_NONE, Ordering::Relaxed);
        use LoopState::*;
        match (cmd, self.state) {
            (CMD_MAIN, Empty) => {
                self.pos = 0;
                self.layer_active = false;
                self.state = if self.sync_active() { Armed } else { Recording };
            }
            (CMD_MAIN, Armed) => self.state = Empty,
            (CMD_MAIN, Recording) => {
                if self.sync_active() {
                    self.state = Closing;
                } else {
                    self.finish_recording(Playing);
                }
            }
            (CMD_MAIN, Playing) => self.start_prepare(Overdub),
            (CMD_MAIN, Overdub) => self.state = Playing,
            (CMD_MAIN, Stopped) => {
                self.pos = 0;
                self.state = Playing;
            }
            (CMD_MAIN, Preparing) => self.prep_then = Playing,
            (CMD_STOP, Armed) => self.state = Empty,
            (CMD_STOP, Recording | Closing) => self.finish_recording(Stopped),
            (CMD_STOP, Playing | Overdub) => self.state = Stopped,
            (CMD_STOP, Preparing) => self.prep_then = Stopped,
            (CMD_UNDO, Playing | Overdub | Stopped) => {
                if self.layer_active {
                    self.layer_active = false;
                    self.layers = self.layers.saturating_sub(1);
                    if self.state == Overdub {
                        self.state = Playing;
                    }
                }
            }
            (CMD_CLEAR, _) => {
                self.state = Empty;
                self.len = 0;
                self.pos = 0;
                self.layer_active = false;
                self.layers = 0;
            }
            _ => {}
        }
    }

    /// Fusão/limpeza da camada em pedaços, para não pesar num callback só.
    fn prepare_step(&mut self) {
        let n2 = self.len * 2;
        let end = (self.prep_pos + (1 << 17)).min(n2);
        if self.layer_active {
            for i in self.prep_pos..end {
                self.base[i] += self.layer[i];
                self.layer[i] = 0.0;
            }
        } else {
            self.layer[self.prep_pos..end].fill(0.0);
        }
        self.prep_pos = end;
        if end >= n2 {
            self.layer_active = self.prep_then == LoopState::Overdub;
            if self.layer_active {
                self.layers += 1;
            }
            self.state = self.prep_then;
        }
    }

    /// Processa o bloco: grava/toca o looper e soma bateria e metrônomo.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let ctl = self.ctl.clone();
        self.handle_cmd();
        if self.state == LoopState::Preparing {
            self.prepare_step();
        }
        let running = ctl.running.load(Ordering::Relaxed);
        if running && !self.was_running {
            self.beat_pos = 0.0;
            self.last_step = -1;
            self.last_beat = -1;
            self.first_bar = true;
        }
        self.was_running = running;

        let bpm = ctl.bpm.get().clamp(30.0, 320.0) as f64;
        let inc = bpm / 60.0 / self.sr as f64;
        let drums_on = ctl.drums_on.load(Ordering::Relaxed);
        let metro_on = ctl.metro_on.load(Ordering::Relaxed);
        let pidx = ctl.pattern.load(Ordering::Relaxed) as usize;
        let custom = pidx >= self.patterns.len();
        let (pbeats, pspb) = if custom {
            (ctl.custom_beats.load(Ordering::Relaxed).clamp(1, 8) as usize, ctl.custom_spb.load(Ordering::Relaxed).clamp(1, 4) as usize)
        } else {
            (self.patterns[pidx].beats as usize, self.patterns[pidx].spb as usize)
        };
        let beats = if drums_on { pbeats } else { ctl.metro_beats.load(Ordering::Relaxed).clamp(1, 12) as usize };
        let kit = &KIT_PARAMS[(ctl.kit.load(Ordering::Relaxed) as usize).min(KIT_PARAMS.len() - 1)];
        let drum_g = if drums_on { db_to_gain(ctl.drums_db.get()) } else { 0.0 };
        let click_g = db_to_gain(ctl.metro_db.get());
        let loop_target = db_to_gain(ctl.loop_db.get());
        let steps = (pbeats * pspb).min(MAX_STEPS);

        for i in 0..l.len() {
            let mut downbeat = false;
            if running {
                let step = (self.beat_pos * pspb as f64).floor() as i64;
                if step != self.last_step {
                    self.last_step = step;
                    let idx = (step as usize) % steps.max(1);
                    ctl.step.store(idx as u32, Ordering::Relaxed);
                    if drums_on {
                        if self.first_bar && idx == 0 {
                            self.synth.trigger(CRASH, 0.8, kit);
                        }
                        for inst in 0..NUM_INST {
                            let lvl = if custom { ctl.cell(inst, idx) } else { self.patterns[pidx].grid[inst][idx] } as usize;
                            if lvl > 0 {
                                self.synth.trigger(inst, LEVEL_VEL[lvl.min(3)], kit);
                            }
                        }
                    }
                }
                let beat = self.beat_pos.floor() as i64;
                if beat != self.last_beat {
                    self.last_beat = beat;
                    let in_bar = (beat as usize) % beats;
                    if in_bar == 0 {
                        downbeat = true;
                        if beat > 0 {
                            self.first_bar = false;
                        }
                    }
                    ctl.beat.store(in_bar as u32, Ordering::Relaxed);
                    if metro_on {
                        self.synth.trigger(if in_bar == 0 { CLICK_HI } else { CLICK_LO }, 1.0, kit);
                    }
                }
                self.beat_pos += inc;
            }

            // --- looper
            if downbeat {
                match self.state {
                    LoopState::Armed => {
                        self.pos = 0;
                        self.state = LoopState::Recording;
                    }
                    LoopState::Closing => self.finish_recording(LoopState::Playing),
                    _ => {}
                }
            }
            self.loop_g += (loop_target - self.loop_g) * 0.001;
            let (gl, gr) = (l[i], r[i]);
            match self.state {
                LoopState::Recording | LoopState::Closing => {
                    let p = self.pos * 2;
                    self.base[p] = gl;
                    self.base[p + 1] = gr;
                    self.pos += 1;
                    if self.pos >= self.cap {
                        self.finish_recording(LoopState::Playing);
                    }
                }
                LoopState::Playing | LoopState::Overdub | LoopState::Preparing if self.len > 0 => {
                    let p = self.pos * 2;
                    let mut a = self.base[p];
                    let mut b = self.base[p + 1];
                    if self.layer_active || self.state == LoopState::Preparing {
                        a += self.layer[p];
                        b += self.layer[p + 1];
                    }
                    if self.state == LoopState::Overdub {
                        self.layer[p] += gl;
                        self.layer[p + 1] += gr;
                    }
                    l[i] += a * self.loop_g;
                    r[i] += b * self.loop_g;
                    self.pos += 1;
                    if self.pos >= self.len {
                        self.pos = 0;
                    }
                }
                _ => {}
            }

            let (dl, dr) = self.synth.tick(drum_g, click_g);
            l[i] += dl;
            r[i] += dr;
        }

        ctl.beats_in_bar.store(beats as u32, Ordering::Relaxed);
        ctl.loop_state.store(self.state as u32, Ordering::Relaxed);
        let shown_len = if matches!(self.state, LoopState::Recording | LoopState::Closing) { self.pos } else { self.len };
        ctl.loop_len.store(shown_len as u32, Ordering::Relaxed);
        ctl.loop_pos.store(self.pos as u32, Ordering::Relaxed);
        ctl.loop_layers.store(self.layers, Ordering::Relaxed);
        ctl.can_undo.store(self.layer_active, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(rh: &mut Rhythm, input: f32, blocks: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut ol, mut or) = (Vec::new(), Vec::new());
        for _ in 0..blocks {
            let mut l = vec![input; 128];
            let mut r = vec![input; 128];
            rh.process(&mut l, &mut r);
            ol.extend_from_slice(&l);
            or.extend_from_slice(&r);
        }
        (ol, or)
    }

    #[test]
    fn patterns_are_well_formed() {
        for p in builtin_patterns() {
            assert!(p.steps() <= MAX_STEPS, "{}", p.name);
            let hits: usize = p.grid.iter().map(|row| row[..p.steps()].iter().filter(|&&v| v > 0).count()).sum();
            assert!(hits > 0, "{} está vazio", p.name);
            // nada fora do compasso
            for row in p.grid.iter() {
                assert!(row[p.steps()..].iter().all(|&v| v == 0), "{} tem notas fora do compasso", p.name);
            }
        }
    }

    #[test]
    fn metronome_clicks_on_each_beat() {
        let ctl = Arc::new(RhythmCtl::default());
        ctl.bpm.set(120.0);
        ctl.running.store(true, Ordering::Relaxed);
        let mut rh = Rhythm::new(48000.0, ctl);
        let (l, _) = run(&mut rh, 0.0, 48000 * 2 / 128);
        // 120 bpm = um clique a cada 0,5 s: procura os ataques.
        let mut onsets = Vec::new();
        let mut quiet = true;
        for (i, &v) in l.iter().enumerate() {
            if quiet && v.abs() > 0.05 {
                onsets.push(i);
                quiet = false;
            } else if !quiet && l[i.saturating_sub(2000)..=i].iter().all(|x| x.abs() < 0.01) {
                quiet = true;
            }
        }
        assert!(onsets.len() >= 4, "cliques: {onsets:?}");
        for w in onsets.windows(2) {
            let d = w[1] as i64 - w[0] as i64;
            assert!((d - 24000).abs() < 50, "intervalo {d} amostras");
        }
    }

    #[test]
    fn drums_stay_bounded_in_every_style_and_kit() {
        for p in 0..=builtin_patterns().len() {
            for k in 0..KITS.len() {
                let ctl = Arc::new(RhythmCtl::default());
                ctl.copy_into_custom(&builtin_patterns()[3]);
                ctl.running.store(true, Ordering::Relaxed);
                ctl.drums_on.store(true, Ordering::Relaxed);
                ctl.metro_on.store(false, Ordering::Relaxed);
                ctl.drums_db.set(0.0);
                ctl.pattern.store(p as u32, Ordering::Relaxed);
                ctl.kit.store(k as u32, Ordering::Relaxed);
                ctl.bpm.set(180.0);
                let mut rh = Rhythm::new(48000.0, ctl);
                let (l, r) = run(&mut rh, 0.0, 48000 * 3 / 128);
                let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(peak.is_finite() && peak > 0.05 && peak < 4.0, "estilo {p} kit {k}: pico {peak}");
            }
        }
    }

    #[test]
    fn looper_records_plays_overdubs_and_undoes() {
        let ctl = Arc::new(RhythmCtl::default());
        ctl.metro_on.store(false, Ordering::Relaxed);
        let mut rh = Rhythm::new(48000.0, ctl.clone());
        // Grava 0,5 s de sinal 0,1
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
        run(&mut rh, 0.1, 48000 / 2 / 128);
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed); // fecha e toca
        let (l, _) = run(&mut rh, 0.0, 10);
        assert_eq!(LoopState::from_u32(ctl.loop_state.load(Ordering::Relaxed)), LoopState::Playing);
        assert!((l[1000] - 0.1).abs() < 0.01, "loop tocando {}", l[1000]);
        // Overdub com 0,2
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
        run(&mut rh, 0.2, 48000 / 128 + 5);
        assert_eq!(LoopState::from_u32(ctl.loop_state.load(Ordering::Relaxed)), LoopState::Overdub);
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
        let (l, _) = run(&mut rh, 0.0, 10);
        assert!(l[1000] > 0.25, "com overdub {}", l[1000]);
        // Desfaz
        ctl.loop_cmd.store(CMD_UNDO, Ordering::Relaxed);
        let (l, _) = run(&mut rh, 0.0, 10);
        assert!((l[1000] - 0.1).abs() < 0.01, "depois de desfazer {}", l[1000]);
        // Limpa
        ctl.loop_cmd.store(CMD_CLEAR, Ordering::Relaxed);
        let (l, _) = run(&mut rh, 0.0, 10);
        assert!(l[1000].abs() < 1e-6);
    }

    #[test]
    fn looper_snaps_to_bars_when_rhythm_runs() {
        let ctl = Arc::new(RhythmCtl::default());
        ctl.bpm.set(120.0); // compasso 4/4 = 2 s
        ctl.metro_on.store(false, Ordering::Relaxed);
        ctl.running.store(true, Ordering::Relaxed);
        let mut rh = Rhythm::new(48000.0, ctl.clone());
        run(&mut rh, 0.0, 100); // anda um pouco dentro do 1º compasso
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
        run(&mut rh, 0.1, 10);
        assert_eq!(LoopState::from_u32(ctl.loop_state.load(Ordering::Relaxed)), LoopState::Armed);
        // A gravação começa no 2º compasso (t = 2 s); pedimos para fechar em t ≈ 3,3 s,
        // e ela fecha no próximo tempo 1 (t = 4 s): exatamente um compasso.
        run(&mut rh, 0.1, 48000 * 3 / 128);
        ctl.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
        run(&mut rh, 0.1, 48000 * 2 / 128);
        let len = ctl.loop_len.load(Ordering::Relaxed) as i64;
        assert_eq!(LoopState::from_u32(ctl.loop_state.load(Ordering::Relaxed)), LoopState::Playing);
        assert!((len - 96000).abs() < 2, "comprimento {len} (esperado 1 compasso = 96000)");
    }
}
