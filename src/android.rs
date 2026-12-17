//! Entrada do app no Android (NativeActivity). O APK carrega esta biblioteca e
//! chama `android_main`.

use android_activity::{AndroidApp, WindowManagerFlags};
use std::sync::OnceLock;

static APP: OnceLock<AndroidApp> = OnceLock::new();

/// Faixas da janela cobertas pelo sistema (barra de tarefas, entalhe), em
/// pixels: esquerda, cima, direita, baixo.
pub(crate) fn insets() -> [f32; 4] {
    let Some(app) = APP.get() else { return [0.0; 4] };
    let Some(win) = app.native_window() else { return [0.0; 4] };
    let r = app.content_rect();
    let (w, h) = (win.width(), win.height());
    if r.right <= r.left || r.bottom <= r.top || w <= 0 || h <= 0 {
        return [0.0; 4];
    }
    [r.left.max(0) as f32, r.top.max(0) as f32, (w - r.right).max(0) as f32, (h - r.bottom).max(0) as f32]
}

/// Mostra ou esconde o teclado da tela (pedido explícito: no NativeActivity o
/// pedido implícito do egui às vezes é ignorado).
pub(crate) fn soft_keyboard(show: bool) {
    if let Some(app) = APP.get() {
        if show {
            app.show_soft_input(false);
        } else {
            app.hide_soft_input(false);
        }
    }
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    // Mensagens de erro e pânico vão para o logcat (adb logcat -s Corrosion).
    std::panic::set_hook(Box::new(|info| {
        log_line(&format!("pânico: {info}"));
    }));
    // Avisos do eframe/winit/glutin também vão para o logcat.
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Warn).with_tag("Corrosion"));
    crate::platform::log(&format!("Corrosion {} iniciando (Android SDK {})", env!("CARGO_PKG_VERSION"), AndroidApp::sdk_version()));
    crate::platform::set_app_dirs(app.internal_data_path(), app.external_data_path());
    let _ = APP.set(app.clone());
    // Tela acesa enquanto o app está aberto: ninguém quer o celular apagando no meio da música.
    app.set_window_flags(WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());
    crate::platform::log("pastas e tela prontas");
    std::thread::spawn(crate::drums::preload);
    // Microfone (e arquivos no Android antigo): o sistema mostra o pedido.
    let mic = crate::platform::has_mic_permission();
    crate::platform::log(&format!("microfone liberado: {mic}"));
    if !mic {
        crate::platform::request_permissions();
    }
    crate::platform::log("abrindo a janela");
    let opts = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let r = eframe::run_native(
        "Corrosion",
        opts,
        Box::new(|cc| {
            crate::platform::log("janela pronta, montando a interface");
            crate::theme::install(&cc.egui_ctx);
            Ok(Box::new(crate::gui::App::new(None)))
        }),
    );
    if let Err(e) = r {
        log_line(&format!("erro ao abrir a interface: {e}"));
    }
}

/// Escreve no logcat (sem dependências: usa a função C do Android).
fn log_line(msg: &str) {
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
    }
    let tag = c"Corrosion";
    if let Ok(text) = std::ffi::CString::new(msg.replace('\0', " ")) {
        // 6 = ERROR
        unsafe { __android_log_write(6, tag.as_ptr(), text.as_ptr()) };
    }
}
