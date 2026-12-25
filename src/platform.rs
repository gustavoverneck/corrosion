//! O que muda entre desktop e Android: pastas, abrir o gerenciador de
//! arquivos e permissões do sistema.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const ANDROID: bool = cfg!(target_os = "android");

/// Pastas do app no Android (preenchidas ao iniciar).
static APP_DIRS: OnceLock<(Option<PathBuf>, Option<PathBuf>)> = OnceLock::new();

/// Android: pasta interna (configurações) e pasta do app no armazenamento
/// compartilhado (Android/data/<pacote>/files).
pub fn set_app_dirs(internal: Option<PathBuf>, external: Option<PathBuf>) {
    let _ = APP_DIRS.set((internal, external));
}

/// Onde ficam configurações e sessão.
pub fn config_dir() -> Option<PathBuf> {
    if ANDROID {
        APP_DIRS.get().and_then(|d| d.0.clone())
    } else {
        Some(dirs::config_dir()?.join("Corrosion"))
    }
}

/// Android: a pasta do app que o computador enxerga pelo cabo USB
/// (Android/data/<pacote>/files). Sempre dá para ler e escrever nela.
pub fn app_files_dir() -> Option<PathBuf> {
    APP_DIRS.get().and_then(|d| d.1.clone())
}

/// Armazenamento compartilhado do Android (onde ficam Download, Música...).
pub const ANDROID_STORAGE: &str = "/storage/emulated/0";

pub fn default_presets_dir() -> PathBuf {
    if ANDROID {
        return Path::new(ANDROID_STORAGE).join("Documents").join("Corrosion").join("Presets");
    }
    let docs = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
    docs.join("Corrosion").join("Presets")
}

pub fn default_recordings_dir() -> PathBuf {
    if ANDROID {
        return Path::new(ANDROID_STORAGE).join("Music").join("Corrosion");
    }
    let docs = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
    dirs::audio_dir().unwrap_or(docs).join("Corrosion")
}

/// Dá para abrir o gerenciador de arquivos do sistema mostrando um arquivo?
pub fn can_reveal() -> bool {
    !ANDROID
}

/// Argumentos do Explorer para mostrar um arquivo na pasta dele ou abrir uma
/// pasta. Só entende barras invertidas.
#[cfg(any(windows, test))]
fn explorer_args(p: &Path, file: bool) -> String {
    let path = p.to_string_lossy().replace('/', "\\");
    if file { format!("/select,\"{path}\"") } else { format!("\"{path}\"") }
}

/// Abre o gerenciador de arquivos mostrando o arquivo (ou a pasta).
pub fn reveal(p: &Path) {
    if ANDROID {
        return;
    }
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        // O Explorer lê a linha de comando do jeito dele: as aspas têm de ficar
        // só em volta do caminho. Com `arg`, um nome com espaços vira
        // "/select,C:\\…" entre aspas, e ele abre Documentos.
        std::process::Command::new("explorer").raw_arg(explorer_args(p, p.is_file())).spawn()
    };
    #[cfg(not(windows))]
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(if p.is_file() { "-R" } else { "" }).arg(p).spawn()
    } else {
        let dir = if p.is_file() { p.parent().unwrap_or(p) } else { p };
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };
    if let Err(e) = r {
        eprintln!("não consegui abrir {}: {e}", p.display());
    }
}

/// Margens a deixar livres porque o sistema desenha por cima (Android), em
/// pixels físicos: esquerda, cima, direita, baixo.
pub fn insets_px() -> [f32; 4] {
    #[cfg(target_os = "android")]
    {
        crate::android::insets()
    }
    #[cfg(not(target_os = "android"))]
    {
        [0.0; 4]
    }
}

/// Teclado da tela: chamado a cada quadro com "algum campo de texto quer
/// digitação?"; só age quando muda.
pub fn soft_keyboard(wanted: bool) {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static SHOWN: AtomicBool = AtomicBool::new(false);
        if SHOWN.swap(wanted, Ordering::Relaxed) != wanted {
            crate::android::soft_keyboard(wanted);
        }
    }
    let _ = wanted;
}

/// Linha no log do sistema (Android: logcat, etiqueta "Corrosion"; desktop: stderr).
pub fn log(msg: &str) {
    #[cfg(target_os = "android")]
    {
        extern "C" {
            fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
        }
        if let Ok(text) = std::ffi::CString::new(msg.replace('\0', " ")) {
            // 4 = INFO
            unsafe { __android_log_write(4, c"Corrosion".as_ptr(), text.as_ptr()) };
        }
    }
    #[cfg(not(target_os = "android"))]
    eprintln!("{msg}");
}

// ------------------------------------------------------------------ permissões

pub const PERM_MIC: &str = "android.permission.RECORD_AUDIO";

/// Microfone liberado? (No desktop, sempre.)
pub fn has_mic_permission() -> bool {
    #[cfg(target_os = "android")]
    {
        android::has_permission(PERM_MIC)
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Pede o microfone (e, no Android antigo, os arquivos). A resposta chega
/// depois: consulte `has_mic_permission` de novo.
pub fn request_permissions() {
    #[cfg(target_os = "android")]
    android::request_permissions();
}

/// Acesso a todos os arquivos (Android 11+): necessário para abrir amps NAM e
/// IRs baixados pelo navegador. No desktop, sempre.
pub fn has_all_files_access() -> bool {
    #[cfg(target_os = "android")]
    {
        android::all_files_access()
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Abre a tela do sistema onde o usuário libera o acesso a todos os arquivos.
pub fn open_all_files_settings() {
    #[cfg(target_os = "android")]
    android::open_all_files_settings();
}

#[cfg(target_os = "android")]
mod android {
    use jni::objects::JObject;
    use jni::{Env, JavaVM};

    /// Roda `f` com a JVM e o objeto da Activity. Exceções Java viram `None`.
    fn with_activity<R>(f: impl for<'j> FnOnce(&mut Env<'j>, &JObject<'j>) -> jni::errors::Result<R>) -> Option<R> {
        let ctx = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
        let raw = ctx.context() as jni::sys::jobject;
        vm.attach_current_thread(|env: &mut Env<'_>| {
            let activity = unsafe { JObject::from_raw(env, raw) };
            let r = f(env, &activity);
            if r.is_err() && env.exception_check() {
                env.exception_clear();
            }
            r
        })
        .ok()
    }

    fn sdk() -> i32 {
        android_activity::AndroidApp::sdk_version()
    }

    pub fn has_permission(name: &str) -> bool {
        with_activity(|env, act| {
            let s = env.new_string(name)?;
            let r = env
                .call_method(act, jni::jni_str!("checkSelfPermission"), jni::jni_sig!("(Ljava/lang/String;)I"), &[(&s).into()])?
                .i()?;
            Ok(r == 0)
        })
        .unwrap_or(false)
    }

    pub fn request_permissions() {
        let mut perms = vec![super::PERM_MIC];
        if sdk() <= 29 {
            perms.push("android.permission.READ_EXTERNAL_STORAGE");
            perms.push("android.permission.WRITE_EXTERNAL_STORAGE");
        }
        let _ = with_activity(|env, act| {
            let arr = env.new_object_array(perms.len() as i32, jni::jni_str!("java/lang/String"), JObject::null())?;
            for (i, p) in perms.iter().enumerate() {
                let s = env.new_string(p)?;
                arr.set_element(env, i, &s)?;
            }
            env.call_method(act, jni::jni_str!("requestPermissions"), jni::jni_sig!("([Ljava/lang/String;I)V"), &[(&arr).into(), 1i32.into()])?;
            Ok(())
        });
    }

    pub fn all_files_access() -> bool {
        if sdk() < 30 {
            return has_permission("android.permission.READ_EXTERNAL_STORAGE");
        }
        with_activity(|env, _| {
            env.call_static_method(jni::jni_str!("android/os/Environment"), jni::jni_str!("isExternalStorageManager"), jni::jni_sig!("()Z"), &[])?.z()
        })
        .unwrap_or(false)
    }

    pub fn open_all_files_settings() {
        if sdk() < 30 {
            request_permissions();
            return;
        }
        let _ = with_activity(|env, act| {
            let pkg = env.call_method(act, jni::jni_str!("getPackageName"), jni::jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            let pkg = unsafe { jni::objects::JString::from_raw(env, pkg.into_raw()) };
            let pkg = pkg.try_to_string(env)?;
            let action = env.new_string("android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION")?;
            let intent = env.new_object(jni::jni_str!("android/content/Intent"), jni::jni_sig!("(Ljava/lang/String;)V"), &[(&action).into()])?;
            let uri_s = env.new_string(format!("package:{pkg}"))?;
            let uri = env
                .call_static_method(jni::jni_str!("android/net/Uri"), jni::jni_str!("parse"), jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"), &[(&uri_s).into()])?
                .l()?;
            env.call_method(&intent, jni::jni_str!("setData"), jni::jni_sig!("(Landroid/net/Uri;)Landroid/content/Intent;"), &[(&uri).into()])?;
            env.call_method(act, jni::jni_str!("startActivity"), jni::jni_sig!("(Landroid/content/Intent;)V"), &[(&intent).into()])?;
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_recebe_o_caminho_entre_aspas() {
        let f = Path::new("C:/Users/Ana/Music/Corrosion/Guitarra + Voz 2026-12-25 00-10.wav");
        assert_eq!(explorer_args(f, true), "/select,\"C:\\Users\\Ana\\Music\\Corrosion\\Guitarra + Voz 2026-12-25 00-10.wav\"");
        assert_eq!(explorer_args(Path::new("D:\\Minhas gravações"), false), "\"D:\\Minhas gravações\"");
    }
}
