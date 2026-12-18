//! Verificação de nova versão e atualização no lugar.
//!
//! - Procura a última release no GitHub (uma consulta pequena, em segundo plano).
//! - Se houver versão nova, a interface **pergunta** se o usuário quer atualizar.
//!   Nada é baixado sem a resposta.
//! - Ao aceitar: baixa o .exe da mesma variante (WASAPI ou ASIO), confere o
//!   tamanho e o SHA-256 publicados pelo GitHub e troca o executável atual pelo
//!   novo (no Windows, o arquivo em uso é renomeado e o novo toma o lugar).
//! - A versão nova só passa a valer quando o app reinicia, o que também é perguntado.

use anyhow::{anyhow, Result};
#[cfg(not(target_os = "android"))]
use anyhow::{bail, Context};
use serde::Deserialize;
#[cfg(not(target_os = "android"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_os = "android"))]
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
#[cfg(not(target_os = "android"))]
use std::time::Duration;

#[cfg_attr(target_os = "android", allow(dead_code))]
const API: &str = "https://api.github.com/repos/gustavoverneck/corrosion/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/gustavoverneck/corrosion/releases/latest";

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// Sem o "v": "0.9.0".
    pub version: String,
    pub notes: String,
    pub page: String,
    /// Arquivo desta variante do app (None = não há .exe para este sistema).
    pub asset: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// SHA-256 em hexadecimal, quando o GitHub informa.
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Idle,
    Checking { manual: bool },
    UpToDate { manual: bool },
    Available(Release),
    Downloading { release: Release, done: u64, total: u64 },
    /// Instalada: vale a partir do próximo início.
    Ready(Release),
    Failed { msg: String, manual: bool },
}

#[derive(Deserialize)]
#[cfg_attr(target_os = "android", allow(dead_code))]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
#[cfg_attr(target_os = "android", allow(dead_code))]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Nome do .exe desta compilação na página de releases.
pub fn asset_name() -> Option<&'static str> {
    if !cfg!(windows) {
        return None;
    }
    Some(if cfg!(feature = "asio") { "corrosion-windows-asio.exe" } else { "corrosion-windows-wasapi.exe" })
}

/// "v1.10.2" → (1, 10, 2). Partes que faltam valem 0; sufixos ("-beta") são ignorados.
pub fn parse_version(s: &str) -> (u32, u32, u32) {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

// No Android a atualização automática vem numa próxima etapa (baixar o APK e
// abrir o instalador do sistema); por enquanto, só a página de releases.
#[cfg(target_os = "android")]
pub fn check() -> Result<Option<Release>> {
    Err(anyhow!("no Android, baixe as versões novas pela página de releases"))
}

#[cfg(target_os = "android")]
pub fn install(_asset: &Asset, _progress: impl FnMut(u64, u64)) -> Result<()> {
    Err(anyhow!("no Android, baixe as versões novas pela página de releases"))
}

#[cfg(not(target_os = "android"))]
fn agent(timeout: u64) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout)))
        // Certificados do sistema: funciona atrás de antivírus e proxies de empresa.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .user_agent(concat!("Corrosion/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// Consulta a última release. Devolve None se já estamos na mais nova.
#[cfg(not(target_os = "android"))]
pub fn check() -> Result<Option<Release>> {
    let mut resp = agent(15).get(API).header("Accept", "application/vnd.github+json").call().context("consultando o GitHub")?;
    let gh: GhRelease = resp.body_mut().with_config().limit(2_000_000).read_json().context("lendo a resposta do GitHub")?;
    if gh.draft || gh.prerelease || !is_newer(&gh.tag_name, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let asset = asset_name().and_then(|want| gh.assets.into_iter().find(|a| a.name == want)).map(|a| Asset {
        sha256: a.digest.and_then(|d| d.strip_prefix("sha256:").map(|h| h.to_ascii_lowercase())),
        name: a.name,
        url: a.browser_download_url,
        size: a.size,
    });
    Ok(Some(Release { version: gh.tag_name.trim_start_matches('v').to_string(), notes: gh.body, page: gh.html_url, asset }))
}

/// Baixa, confere e instala. `progress(feito, total)` é chamado durante o download.
#[cfg(not(target_os = "android"))]
pub fn install(asset: &Asset, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    if !asset.url.starts_with("https://github.com/") {
        bail!("endereço de download inesperado: {}", asset.url);
    }
    let tmp = std::env::temp_dir().join(format!("corrosion-atualizacao-{}.exe", std::process::id()));
    let result = (|| -> Result<()> {
        let mut resp = agent(600).get(&asset.url).call().context("baixando a atualização")?;
        let mut reader = resp.body_mut().with_config().limit(asset.size + 1024).reader();
        let mut file = std::fs::File::create(&tmp).with_context(|| format!("criando {}", tmp.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).context("baixando a atualização")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            done += n as u64;
            progress(done, asset.size);
        }
        file.flush()?;
        drop(file);
        if done != asset.size {
            bail!("o download veio incompleto ({done} de {} bytes)", asset.size);
        }
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if let Some(want) = &asset.sha256 {
            if *want != got {
                bail!("o arquivo baixado não confere com o publicado (SHA-256 diferente); a atualização foi cancelada");
            }
        }
        self_replace::self_replace(&tmp).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.display().to_string())).unwrap_or_default();
                anyhow!("sem permissão para trocar o programa na pasta {dir}. Baixe a versão nova pela página de releases ou mova o Corrosion para uma pasta sua")
            } else {
                anyhow!("não consegui trocar o executável: {e}")
            }
        })?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Se o Corrosion veio pelo instalador, atualiza a versão mostrada em
/// "Aplicativos instalados" do Windows depois de uma atualização pelo app.
fn mark_installed_version(version: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        // Mesmo AppId do installer/corrosion.iss.
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7C2E5A1D-3B8F-4E6A-9D41-C0A5B7E2F913}_is1";
        let run = |args: &[&str]| std::process::Command::new("reg").args(args).creation_flags(NO_WINDOW).status().map(|s| s.success()).unwrap_or(false);
        if run(&["query", key, "/v", "DisplayVersion"]) {
            run(&["add", key, "/v", "DisplayVersion", "/d", version, "/f"]);
            run(&["add", key, "/v", "DisplayName", "/d", "Corrosion", "/f"]);
        }
    }
    let _ = version;
}

/// Estado compartilhado entre a interface e as threads de rede.
#[derive(Clone)]
pub struct Updater {
    state: Arc<Mutex<State>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { state: Arc::new(Mutex::new(State::Idle)) }
    }
}

impl Updater {
    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or(State::Idle)
    }

    pub fn set(&self, s: State) {
        if let Ok(mut g) = self.state.lock() {
            *g = s;
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.state(), State::Checking { .. } | State::Downloading { .. })
    }

    /// Procura em segundo plano. `manual` = o usuário pediu (mostra "já está atualizado" e erros).
    pub fn check(&self, manual: bool) {
        if self.busy() || matches!(self.state(), State::Ready(_)) {
            return;
        }
        self.set(State::Checking { manual });
        let me = self.clone();
        std::thread::spawn(move || {
            me.set(match check() {
                Ok(Some(r)) => State::Available(r),
                Ok(None) => State::UpToDate { manual },
                Err(e) => State::Failed { msg: format!("{e:#}"), manual },
            })
        });
    }

    /// Só depois que o usuário aceitou.
    pub fn install(&self, release: Release) {
        let Some(asset) = release.asset.clone() else { return };
        if self.busy() {
            return;
        }
        self.set(State::Downloading { release: release.clone(), done: 0, total: asset.size });
        let me = self.clone();
        std::thread::spawn(move || {
            let r = install(&asset, |done, total| me.set(State::Downloading { release: release.clone(), done, total }));
            if r.is_ok() {
                mark_installed_version(&release.version);
            }
            me.set(match r {
                Ok(()) => State::Ready(release),
                Err(e) => State::Failed { msg: format!("{e:#}"), manual: true },
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.9.0", "0.8.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("v0.8.0", "0.8.0"));
        assert!(!is_newer("v0.7.5", "0.8.0"));
        assert_eq!(parse_version("v1.2"), (1, 2, 0));
        assert_eq!(parse_version("2.0.1-beta"), (2, 0, 1));
        assert_eq!(parse_version("lixo"), (0, 0, 0));
    }

    /// Consulta de verdade ao GitHub (precisa de internet): `cargo test -- --ignored github`.
    #[test]
    #[ignore]
    fn github_answers() {
        match check() {
            Ok(r) => println!("resposta ok: {r:?}"),
            Err(e) => panic!("{e:#}"),
        }
    }
}
