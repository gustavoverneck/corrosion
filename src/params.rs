//! Parâmetros compartilhados entre a interface e a thread de áudio, sem locks.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// f32 atômico (armazenado como bits em um AtomicU32). Leitura/escrita sem lock.
#[derive(Debug)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub const fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    /// Controle contínuo linear.
    Linear,
    /// Controle contínuo com escala logarítmica (frequências, tempos).
    Log,
    /// Valores inteiros (ex.: semitons).
    Steps,
    /// Liga/desliga (0 ou 1).
    Toggle,
    /// Escolha entre opções (valor inteiro 0..n-1).
    Choice(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy)]
pub struct ParamDef {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    pub kind: ParamKind,
}

impl ParamDef {
    pub const fn lin(name: &'static str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self { name, min, max, default, unit, kind: ParamKind::Linear }
    }
    pub const fn log(name: &'static str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self { name, min, max, default, unit, kind: ParamKind::Log }
    }
    pub const fn steps(name: &'static str, min: f32, max: f32, default: f32, unit: &'static str) -> Self {
        Self { name, min, max, default, unit, kind: ParamKind::Steps }
    }
    pub const fn toggle(name: &'static str, default: bool) -> Self {
        Self { name, min: 0.0, max: 1.0, default: if default { 1.0 } else { 0.0 }, unit: "", kind: ParamKind::Toggle }
    }
    pub const fn choice(name: &'static str, options: &'static [&'static str], default: usize) -> Self {
        Self {
            name,
            min: 0.0,
            max: (options.len() - 1) as f32,
            default: default as f32,
            unit: "",
            kind: ParamKind::Choice(options),
        }
    }
}

/// Estado de um bloco da cadeia visto pelos dois lados (UI e áudio).
#[derive(Debug)]
pub struct SlotShared {
    pub bypass: AtomicBool,
    pub params: Vec<AtomicF32>,
    /// Leituras que o efeito publica para a interface (redução de ganho,
    /// nota detectada...). O significado depende do efeito.
    pub meters: [AtomicF32; 2],
}

impl SlotShared {
    pub fn new(defs: &[ParamDef], values: &[f32], bypass: bool) -> Self {
        let params = defs
            .iter()
            .enumerate()
            .map(|(i, d)| AtomicF32::new(values.get(i).copied().unwrap_or(d.default).clamp(d.min, d.max)))
            .collect();
        Self { bypass: AtomicBool::new(bypass), params, meters: [AtomicF32::new(0.0), AtomicF32::new(0.0)] }
    }
    #[inline]
    pub fn p(&self, i: usize) -> f32 {
        self.params[i].get()
    }
    #[inline]
    pub fn bypassed(&self) -> bool {
        self.bypass.load(Ordering::Relaxed)
    }
    pub fn values(&self) -> Vec<f32> {
        self.params.iter().map(|p| p.get()).collect()
    }
}

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db * 0.05)
}

#[inline]
pub fn gain_to_db(g: f32) -> f32 {
    20.0 * g.max(1e-9).log10()
}
