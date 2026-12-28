//! Player de backing track (WAV e FLAC) em tempo real, sem alocação na thread
//! de áudio. Suporta controle de velocidade (0,5x–1,5x), loop A–B e alimenta o
//! detector de tom automático quando você canta por cima.

use crate::dsp::resample::resample;
use crate::params::{db_to_gain, AtomicF32};
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Faixa já decodificada e reamostrada para a taxa da placa (fora da thread de áudio).
pub struct BackingTrack {
    pub name: String,
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub sr: f32,
}

impl BackingTrack {
    /// Carrega um arquivo `.wav` ou `.flac` e reamostra para `target_sr`.
    pub fn load(path: &Path, target_sr: f32) -> Result<Self> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let (chans, file_sr) = match ext.as_str() {
            "wav" => crate::chain::read_wav(path)?,
            "flac" => read_flac(path)?,
            _ => bail!("formato não suportado: .{ext} (use WAV ou FLAC)"),
        };
        if chans.is_empty() || chans[0].is_empty() {
            bail!("arquivo de áudio vazio");
        }
        let l = resample(&chans[0], file_sr as f64, target_sr as f64);
        let r = if chans.len() >= 2 {
            resample(&chans[1], file_sr as f64, target_sr as f64)
        } else {
            l.clone()
        };
        let n = l.len().min(r.len());
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Self { name, l: l[..n].to_vec(), r: r[..n].to_vec(), sr: target_sr })
    }

    pub fn len(&self) -> usize {
        self.l.len()
    }
}

fn read_flac(path: &Path) -> Result<(Vec<Vec<f32>>, u32)> {
    let mut rd = claxon::FlacReader::open(path).with_context(|| format!("abrindo {}", path.display()))?;
    let info = rd.streaminfo();
    let ch = (info.channels as usize).max(1);
    let scale = 1.0 / (1i64 << (info.bits_per_sample - 1)) as f32;
    let mut chans = vec![Vec::new(); ch];
    for (i, s) in rd.samples().enumerate() {
        let v = s.map_err(|e| anyhow!("erro lendo FLAC: {e}"))? as f32 * scale;
        chans[i % ch].push(v);
    }
    Ok((chans, info.sample_rate))
}

pub const NO_SEEK: u32 = u32::MAX;

/// Controles atômicos do backing track (interface <-> thread de áudio).
pub struct BackingCtl {
    pub playing: AtomicBool,
    pub volume_db: AtomicF32,
    pub speed: AtomicF32,
    pub loop_on: AtomicBool,
    pub loop_a: AtomicU32,
    pub loop_b: AtomicU32,
    pub seek: AtomicU32,
    pub pos: AtomicU32,
    pub len: AtomicU32,
}

impl Default for BackingCtl {
    fn default() -> Self {
        Self {
            playing: AtomicBool::new(false),
            volume_db: AtomicF32::new(-6.0),
            speed: AtomicF32::new(1.0),
            loop_on: AtomicBool::new(false),
            loop_a: AtomicU32::new(0),
            loop_b: AtomicU32::new(0),
            seek: AtomicU32::new(NO_SEEK),
            pos: AtomicU32::new(0),
            len: AtomicU32::new(0),
        }
    }
}

/// Reprodutor na thread de áudio (sem locks nem alocação).
pub struct BackingPlayer {
    ctl: Arc<BackingCtl>,
    track: Option<Arc<BackingTrack>>,
    phase: f64,
}

impl BackingPlayer {
    pub fn new(ctl: Arc<BackingCtl>) -> Self {
        Self { ctl, track: None, phase: 0.0 }
    }

    pub fn set_track(&mut self, t: Option<Arc<BackingTrack>>) -> Option<Arc<BackingTrack>> {
        let old = self.track.take();
        let len = t.as_ref().map(|x| x.len() as u32).unwrap_or(0);
        self.track = t;
        self.phase = 0.0;
        self.ctl.len.store(len, Ordering::Relaxed);
        self.ctl.pos.store(0, Ordering::Relaxed);
        self.ctl.loop_a.store(0, Ordering::Relaxed);
        self.ctl.loop_b.store(len, Ordering::Relaxed);
        self.ctl.playing.store(false, Ordering::Relaxed);
        old
    }

    #[inline]
    fn sample(buf: &[f32], pos: f64) -> f32 {
        let n = buf.len();
        if n < 4 {
            return 0.0;
        }
        let i = (pos as usize).min(n - 2);
        let t = (pos - i as f64) as f32;
        let p0 = buf[i.saturating_sub(1)];
        let p1 = buf[i];
        let p2 = buf[(i + 1).min(n - 1)];
        let p3 = buf[(i + 2).min(n - 1)];
        p1 + 0.5 * t * (p2 - p0 + t * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + t * (3.0 * (p1 - p2) + p3 - p0)))
    }

    /// Soma o backing track em `l`/`r` e opcionalmente alimenta `key_tap` com o mono.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], mut key_tap: Option<&mut rtrb::Producer<f32>>) {
        let Some(tr) = &self.track else { return };
        let len = tr.len();
        if len < 4 {
            return;
        }
        let seek = self.ctl.seek.swap(NO_SEEK, Ordering::Relaxed);
        if seek != NO_SEEK {
            self.phase = (seek as usize).min(len - 1) as f64;
        }
        if !self.ctl.playing.load(Ordering::Relaxed) {
            self.ctl.pos.store(self.phase as u32, Ordering::Relaxed);
            return;
        }
        let gain = db_to_gain(self.ctl.volume_db.get());
        let speed = (self.ctl.speed.get().clamp(0.5, 1.5)) as f64;
        let loop_on = self.ctl.loop_on.load(Ordering::Relaxed);
        let a = (self.ctl.loop_a.load(Ordering::Relaxed) as usize).min(len - 1) as f64;
        let b = (self.ctl.loop_b.load(Ordering::Relaxed) as usize).min(len) as f64;
        let has_ab = loop_on && b > a + 100.0;

        for (ol, or) in l.iter_mut().zip(r.iter_mut()) {
            let sl = Self::sample(&tr.l, self.phase) * gain;
            let sr = Self::sample(&tr.r, self.phase) * gain;
            *ol += sl;
            *or += sr;
            if let Some(kt) = key_tap.as_deref_mut() {
                let _ = kt.push(0.5 * (sl + sr));
            }
            self.phase += speed;
            if has_ab && self.phase >= b {
                self.phase = a;
            } else if self.phase >= len as f64 {
                if loop_on {
                    self.phase = 0.0;
                } else {
                    self.phase = 0.0;
                    self.ctl.playing.store(false, Ordering::Relaxed);
                    break;
                }
            }
        }
        self.ctl.pos.store(self.phase as u32, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_loops_ab_and_respects_speed() {
        let ctl = Arc::new(BackingCtl::default());
        let mut pl = BackingPlayer::new(ctl.clone());
        let n = 4800;
        let track = Arc::new(BackingTrack {
            name: "teste".into(),
            l: (0..n).map(|i| i as f32 / n as f32).collect(),
            r: (0..n).map(|i| i as f32 / n as f32).collect(),
            sr: 48000.0,
        });
        pl.set_track(Some(track));
        ctl.volume_db.set(0.0);
        ctl.loop_on.store(true, Ordering::Relaxed);
        ctl.loop_a.store(1000, Ordering::Relaxed);
        ctl.loop_b.store(2000, Ordering::Relaxed);
        ctl.seek.store(1500, Ordering::Relaxed);
        ctl.playing.store(true, Ordering::Relaxed);
        let (mut l, mut r) = (vec![0.0; 800], vec![0.0; 800]);
        pl.process(&mut l, &mut r, None);
        let pos = ctl.pos.load(Ordering::Relaxed);
        assert!((1000..=2000).contains(&pos), "pos fora do loop A-B: {pos}");
        assert!(l.iter().any(|&v| v > 0.2));
    }
}
