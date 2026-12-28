//! Corrosion: pedaleira, amplificador e estúdio em tempo real para guitarra,
//! baixo, voz, sax e bateria. A mesma biblioteca roda no desktop (executável
//! em `main.rs`) e no Android (`android.rs`, empacotada como APK).

pub mod apps;
pub mod backing;
pub mod broadcast;
pub mod chain;
pub mod drumkit;
pub mod drums;
pub mod drums_data;
pub mod dsp;
pub mod engine;
pub mod files;
pub mod gui;
pub mod i18n;
pub mod i18n_en;
pub mod layers;
mod logo_mesh;
pub mod midi;
pub mod params;
pub mod platform;
pub mod recorder;
pub mod rhythm;
pub mod settings;
mod keyfind;
mod studio;
pub mod theme;
pub mod tuner;
pub mod updater;
#[cfg(windows)]
pub mod wasapi_ll;
pub mod widgets;

#[cfg(target_os = "android")]
mod android;

/// Abre a janela do app no desktop.
#[cfg(not(target_os = "android"))]
pub fn run_desktop(cli: Option<(chain::Preset, std::path::PathBuf)>) -> anyhow::Result<()> {
    // Decodifica as amostras de bateria enquanto a janela abre.
    std::thread::spawn(drums::preload);
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1360.0, 860.0]).with_min_inner_size([1200.0, 720.0]).with_title("Corrosion")
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/corrosion-256.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native(
        "Corrosion",
        opts,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(gui::App::new(cli)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
