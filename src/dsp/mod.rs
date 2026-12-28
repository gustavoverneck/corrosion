//! Processamento de sinal. Tudo aqui roda na thread de áudio: nada de alocação,
//! locks ou E/S dentro de `process`.

pub mod bass;
pub mod biquad;
pub mod convolver;
pub mod denoise;
pub mod effects;
pub mod limiter;
pub mod pitch;
pub mod resample;
pub mod vocal;
pub mod studio;
pub mod voice;

/// Um bloco da cadeia de efeitos.
///
/// O sinal da guitarra é mono. Enquanto `stereo == false`, só o canal esquerdo
/// tem significado e o bloco pode ignorar o direito (economiza CPU). Um bloco que
/// gera estéreo (delay, reverb, chorus, plugin) copia L→R quando precisar e marca
/// `*stereo = true`.
pub trait Processor: Send {
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: &mut bool);
    /// Zera estados internos (caudas de delay, filtros...).
    fn reset(&mut self) {}
}

/// Garante que o sinal esteja em estéreo (duplica L em R se ainda for mono).
#[inline]
pub fn ensure_stereo(l: &[f32], r: &mut [f32], stereo: &mut bool) {
    if !*stereo {
        r.copy_from_slice(l);
        *stereo = true;
    }
}

/// Rampa linear de ganho por bloco, evita "zipper noise" ao girar um knob.
#[derive(Debug, Clone, Copy)]
pub struct Smoothed {
    current: f32,
}

impl Smoothed {
    pub fn new(v: f32) -> Self {
        Self { current: v }
    }
    /// Aplica ganho em rampa de `current` até `target` ao longo do bloco.
    #[inline]
    pub fn apply(&mut self, buf: &mut [f32], target: f32) {
        let n = buf.len();
        if n == 0 {
            return;
        }
        if (target - self.current).abs() < 1e-6 {
            for s in buf.iter_mut() {
                *s *= target;
            }
        } else {
            let step = (target - self.current) / n as f32;
            let mut g = self.current;
            for s in buf.iter_mut() {
                g += step;
                *s *= g;
            }
        }
        self.current = target;
    }
}

/// Coeficiente de um filtro de um polo para uma constante de tempo em ms.
#[inline]
pub fn time_coef(ms: f32, sr: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * sr)).exp()
    }
}

/// Ruído anti-denormal: evita que filtros com cauda muito pequena fiquem lentos.
pub const DENORMAL: f32 = 1e-20;

/// Liga "flush-to-zero" e "denormals-are-zero" na thread atual.
///
/// Números muito pequenos (denormais) aparecem nas caudas de reverb, delay,
/// filtros e redes neurais (NAM) quando o som vai sumindo, e cada conta com
/// eles custa dezenas de vezes mais. O processamento atrasa e o áudio estala.
/// Zerá-los não muda o som (estão a mais de 700 dB abaixo do sinal).
#[inline]
pub fn no_denormals() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut csr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr, options(nostack));
        // FTZ (bit 15) + DAZ (bit 6)
        if csr & 0x8040 != 0x8040 {
            csr |= 0x8040;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &csr, options(nostack));
        }
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack));
        // FZ (bit 24)
        if fpcr & (1 << 24) == 0 {
            fpcr |= 1 << 24;
            std::arch::asm!("msr fpcr, {}", in(reg) fpcr, options(nomem, nostack));
        }
    }
}
