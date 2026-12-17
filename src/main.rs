//! Corrosion — tocar guitarra, baixo, voz e sax pelo PC com baixa latência.
//!
//! Uso:
//!   corrosion [preset.json]                       abre a interface
//!   corrosion --listar                            lista drivers e dispositivos
//!   corrosion --render entrada.wav saida.wav preset.json
//!                                                 processa um arquivo sem placa de som
//!                                                 (útil para testar timbre e medir CPU)
//!   corrosion --testar-placa [segundos]           abre a placa padrão (sem interface) e
//!                                                 mostra latência, CPU e falhas

// No Windows, a versão final abre só a janela do app, sem o terminal junto.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod chain;
mod drumkit;
mod drums;
mod drums_data;
mod dsp;
mod engine;
mod gui;
mod i18n;
mod i18n_en;
mod midi;
mod params;
mod recorder;
mod rhythm;
mod settings;
mod theme;
mod tuner;
mod updater;
#[cfg(windows)]
mod wasapi_ll;
mod widgets;

use anyhow::{bail, Result};
use chain::{build_slot, read_wav, Preset};
use engine::{Master, Slot};
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Sem terminal próprio: comandos como --listar escrevem no console de onde foram chamados.
    #[cfg(windows)]
    if args.first().is_some_and(|a| a.starts_with('-')) {
        use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    match args.first().map(String::as_str) {
        Some("--listar") | Some("--list") => list(),
        Some("--render") => {
            if args.len() < 4 {
                bail!("uso: corrosion --render entrada.wav saida.wav preset.json");
            }
            render(&args[1], &args[2], &args[3])
        }
        Some("--testar-placa") => test_device(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5)),
        Some("--ajuda") | Some("--help") | Some("-h") => {
            println!("corrosion [preset.json] | --listar | --render entrada.wav saida.wav preset.json");
            Ok(())
        }
        other => {
            let cli = match other {
                Some(p) => {
                    let path = PathBuf::from(p);
                    Some((Preset::load(&path)?, path))
                }
                None => None,
            };
            run_gui(cli)
        }
    }
}

fn run_gui(cli: Option<(Preset, PathBuf)>) -> Result<()> {
    // Decodifica as amostras de bateria enquanto a janela abre.
    std::thread::spawn(drums::preload);
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1360.0, 860.0]).with_min_inner_size([1200.0, 720.0]).with_title("Corrosion"),
        ..Default::default()
    };
    eframe::run_native("Corrosion", opts, Box::new(move |cc| {
        theme::install(&cc.egui_ctx);
        Ok(Box::new(gui::App::new(cli)))
    }))
        .map_err(|e| anyhow::anyhow!("{e}"))
}

fn list() -> Result<()> {
    for h in engine::host_names() {
        println!("Driver: {h}");
        match engine::list_devices(&h) {
            Ok(d) => {
                for (n, ch) in d.inputs {
                    println!("  entrada: {n} ({ch} canais)");
                }
                for n in d.outputs {
                    println!("  saída:   {n}");
                }
            }
            Err(e) => println!("  (erro: {e:#})"),
        }
    }
    Ok(())
}

fn render(inp: &str, out: &str, preset: &str) -> Result<()> {
    let preset = Preset::load(preset.as_ref())?;
    let (chans, sr) = read_wav(inp.as_ref())?;
    let input = &chans[0];
    let mut slots = Vec::new();
    for spec in &preset.blocos {
        let b = build_slot(spec, sr as f32)?;
        if let Some(w) = &b.warning {
            eprintln!("aviso: {w}");
        }
        slots.push(Slot { proc: b.proc, shared: b.shared });
    }
    let master = Arc::new(Master::new(preset.ganho_entrada_db, preset.volume_saida_db));
    let (l, r, secs) = engine::render_offline(slots, input, master);
    let dur = input.len() as f32 / sr as f32;
    println!(
        "{:.2} s de áudio processados em {:.3} s → {:.1}% de um núcleo ({:.0}x tempo real)",
        dur,
        secs,
        100.0 * secs / dur,
        dur / secs
    );
    let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(out, spec)?;
    for (a, b) in l.iter().zip(&r) {
        w.write_sample(*a)?;
        w.write_sample(*b)?;
    }
    w.finalize()?;
    println!("gravado: {out}");
    Ok(())
}

fn test_device(secs: u64) -> Result<()> {
    use std::sync::atomic::Ordering;
    let cfg = engine::DeviceConfig::default();
    println!("driver {} · entrada '{}' · saída '{}'", cfg.host, cfg.input, cfg.output);
    let sr = engine::resolve_sample_rate(&cfg)?;
    let preset = Preset::default();
    let mut slots = Vec::new();
    for spec in &preset.blocos {
        let b = build_slot(spec, sr as f32)?;
        slots.push(Slot { proc: b.proc, shared: b.shared });
    }
    let master = Arc::new(Master::new(0.0, -60.0)); // quase mudo: é só um teste
    let stats = Arc::new(engine::Stats::default());
    let run = engine::start(&cfg, sr, slots, master, stats.clone())?;
    for _ in 0..secs {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let cb = stats.callback_frames.load(Ordering::Relaxed);
        println!(
            "{} Hz · callback {} amostras · latência ≈ {:.1} ms · DSP pico {:.0}% · falhas {} · entrada pico {:.0} dBFS",
            run.sample_rate,
            cb,
            run.latency_ms(cfg.safety, cb),
            stats.cpu.get() * 100.0,
            stats.failures(),
            params::gain_to_db(stats.in_peak.get()),
        );
        stats.cpu.set(0.0);
        stats.in_peak.set(0.0);
    }
    Ok(())
}
