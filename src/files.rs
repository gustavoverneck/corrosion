//! Escolher arquivos e pastas. No desktop abre a janela do sistema; no Android,
//! que não tem uma janela assim para apps nativos, um navegador dentro do app.

use crate::i18n::{tr, trf};
use crate::theme::*;
use crate::widgets::{self, Icon};
use eframe::egui::{self, vec2, Align, Layout, RichText, Sense, Stroke};
use std::path::{Path, PathBuf};

/// Para que o arquivo foi pedido (decide o que fazer com ele depois).
#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    AddNam,
    AddIr,
    AddIr2(usize),
    AddVst,
    OpenPreset,
    SavePreset,
    ExportBundle,
    ImportBundle,
    OpenBackingTrack,
    DrumSample(usize),
    Folder(FolderTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderTarget {
    Presets,
    Recordings,
    Nam,
    Ir,
    Vst3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Open,
    Save,
    Folder,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub purpose: Purpose,
    pub mode: Mode,
    /// Nome do tipo de arquivo ("Preset do Corrosion").
    pub kind: String,
    pub exts: Vec<&'static str>,
    pub dir: Option<PathBuf>,
    /// Nome sugerido (para salvar).
    pub name: String,
}

impl Request {
    pub fn open(purpose: Purpose, kind: &str, exts: &[&'static str], dir: Option<PathBuf>) -> Self {
        Self { purpose, mode: Mode::Open, kind: kind.into(), exts: exts.to_vec(), dir, name: String::new() }
    }
    pub fn save(purpose: Purpose, kind: &str, ext: &'static str, dir: Option<PathBuf>, name: String) -> Self {
        Self { purpose, mode: Mode::Save, kind: kind.into(), exts: vec![ext], dir, name }
    }
    pub fn folder(target: FolderTarget, dir: Option<PathBuf>) -> Self {
        Self { purpose: Purpose::Folder(target), mode: Mode::Folder, kind: String::new(), exts: vec![], dir, name: String::new() }
    }
}

/// Janela de arquivos do sistema (só desktop). Bloqueia até a escolha.
#[cfg(not(target_os = "android"))]
pub fn pick_native(req: &Request) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new();
    if let Some(dir) = req.dir.as_ref().filter(|d| d.exists()) {
        d = d.set_directory(dir);
    }
    if !req.exts.is_empty() {
        d = d.add_filter(&req.kind, &req.exts);
    }
    match req.mode {
        Mode::Open => {
            // Plugins VST3 podem ser pastas (pacotes) em alguns sistemas.
            if req.purpose == Purpose::AddVst && !cfg!(target_os = "macos") {
                d.clone().pick_file().or_else(|| d.pick_folder())
            } else {
                d.pick_file()
            }
        }
        Mode::Save => d.set_file_name(&req.name).save_file(),
        Mode::Folder => d.pick_folder(),
    }
}

pub enum BrowserResult {
    Pending,
    Cancel,
    Done(PathBuf),
}

/// Navegador de arquivos dentro do app (Android).
pub struct Browser {
    pub req: Request,
    dir: PathBuf,
    entries: Vec<(String, bool)>,
    name: String,
    error: Option<String>,
}

impl Browser {
    pub fn new(req: Request) -> Self {
        // A pasta pedida pode ainda não existir: começa na mais próxima que existe.
        let dir = req
            .dir
            .as_deref()
            .and_then(|d| d.ancestors().find(|a| a.is_dir() && a.parent().is_some()))
            .map(Path::to_path_buf)
            .or_else(|| Some(Path::new(crate::platform::ANDROID_STORAGE).join("Download")).filter(|d| d.is_dir()))
            .or_else(crate::platform::app_files_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = req.name.clone();
        let mut b = Self { req, dir, entries: Vec::new(), name, error: None };
        b.refresh();
        b
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let ok = is_dir
                        || (self.req.mode != Mode::Folder
                            && (self.req.exts.is_empty() || Path::new(&name).extension().is_some_and(|x| self.req.exts.iter().any(|w| x.eq_ignore_ascii_case(w)))));
                    if ok {
                        self.entries.push((name, is_dir));
                    }
                }
                self.entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
            }
            Err(_) => self.error = Some(tr("Sem permissão para ler esta pasta.").to_string()),
        }
    }

    fn go(&mut self, d: PathBuf) {
        self.dir = d;
        self.refresh();
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> BrowserResult {
        let mut result = BrowserResult::Pending;
        let title = match self.req.mode {
            Mode::Open => trf("Abrir: {}", &[&self.req.kind]),
            Mode::Save => trf("Salvar: {}", &[&self.req.kind]),
            Mode::Folder => tr("Escolher pasta").to_string(),
        };
        let modal = egui::Modal::new(egui::Id::new("browser"))
            .frame(egui::Frame::new().fill(PANEL()).stroke(Stroke::new(1.0_f32, PLATE_HI())).corner_radius(12).inner_margin(16))
            .show(ctx, |ui| {
                let w = (ctx.content_rect().width() - 80.0).clamp(320.0, 760.0);
                let h = (ctx.content_rect().height() - 120.0).clamp(280.0, 620.0);
                ui.set_width(w);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).font(display(21.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(tr("Cancelar")).min_size(vec2(0.0, 36.0))).clicked() {
                            result = BrowserResult::Cancel;
                        }
                    });
                });
                // Atalhos para as pastas mais usadas.
                let storage = Path::new(crate::platform::ANDROID_STORAGE);
                let mut places: Vec<(&str, PathBuf)> = vec![
                    ("Download", storage.join("Download")),
                    ("Música", storage.join("Music")),
                    ("Documentos", storage.join("Documents")),
                    ("Armazenamento", storage.to_path_buf()),
                ];
                if let Some(d) = crate::platform::app_files_dir() {
                    places.push(("Pasta do app", d));
                }
                let mut go_to = None;
                ui.horizontal_wrapped(|ui| {
                    for (label, p) in &places {
                        if ui.add(egui::Button::new(tr(label)).min_size(vec2(0.0, 34.0))).clicked() {
                            go_to = Some(p.clone());
                        }
                    }
                });
                if !crate::platform::has_all_files_access() {
                    egui::Frame::new().fill(dim(BRASS(), 0.15)).corner_radius(8).inner_margin(8).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(tr("Para abrir arquivos baixados de outros apps (amps NAM, IRs), libere o acesso a todos os arquivos.")).small());
                            if ui.button(tr("Liberar acesso")).clicked() {
                                crate::platform::open_all_files_settings();
                            }
                        });
                        ui.label(RichText::new(tr("Sem isso, use a Pasta do app: copie os arquivos para ela pelo cabo USB do computador.")).small().color(INK_MUTED()));
                    });
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let up = self.dir.parent().map(|p| p.to_path_buf());
                    if ui.add_enabled(up.is_some(), egui::Button::new(tr("Voltar uma pasta")).min_size(vec2(0.0, 34.0))).clicked() {
                        go_to = up;
                    }
                    ui.label(RichText::new(self.dir.display().to_string()).small().color(INK_MUTED()));
                });
                ui.separator();
                let list_h = h - 210.0;
                egui::ScrollArea::vertical().max_height(list_h.max(140.0)).auto_shrink([false, true]).show(ui, |ui| {
                    if let Some(e) = &self.error {
                        ui.label(RichText::new(e).color(BRASS()));
                    } else if self.entries.is_empty() {
                        ui.label(RichText::new(tr("Pasta vazia (ou sem arquivos deste tipo).")).color(INK_MUTED()));
                    }
                    for (name, is_dir) in &self.entries {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                        let p = ui.painter();
                        if resp.hovered() || resp.is_pointer_button_down_on() {
                            p.rect_filled(rect, 6.0, PLATE());
                        }
                        let icon = if *is_dir { Icon::Folder } else { Icon::Play };
                        widgets::paint_icon(p, icon, rect.left_center() + vec2(20.0, 0.0), 20.0, if *is_dir { BRASS() } else { PATINA() });
                        p.text(rect.left_center() + vec2(42.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(16.0), INK());
                        if resp.clicked() {
                            let path = self.dir.join(name);
                            if *is_dir {
                                go_to = Some(path);
                            } else if self.req.mode == Mode::Open {
                                result = BrowserResult::Done(path);
                            } else if self.req.mode == Mode::Save {
                                self.name = name.clone();
                            }
                        }
                    }
                });
                ui.separator();
                match self.req.mode {
                    Mode::Save => {
                        ui.horizontal(|ui| {
                            ui.label(tr("Nome"));
                            ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(w - 220.0));
                            let ok = !self.name.trim().is_empty();
                            if ui.add_enabled(ok, egui::Button::new(RichText::new(tr("Salvar aqui")).color(BG())).fill(PATINA()).min_size(vec2(0.0, 36.0))).clicked() {
                                let mut n = self.name.trim().to_string();
                                if let Some(ext) = self.req.exts.first() {
                                    if !n.to_lowercase().ends_with(&format!(".{ext}")) {
                                        n = format!("{n}.{ext}");
                                    }
                                }
                                result = BrowserResult::Done(self.dir.join(n));
                            }
                        });
                    }
                    Mode::Folder => {
                        if ui.add(egui::Button::new(RichText::new(tr("Usar esta pasta")).color(BG())).fill(PATINA()).min_size(vec2(0.0, 36.0))).clicked() {
                            result = BrowserResult::Done(self.dir.clone());
                        }
                    }
                    Mode::Open => {
                        ui.label(RichText::new(trf("Mostrando: {}", &[&self.req.exts.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")])).small().color(INK_MUTED()));
                    }
                }
                if let Some(d) = go_to {
                    self.go(d);
                }
            });
        if modal.should_close() && matches!(result, BrowserResult::Pending) {
            result = BrowserResult::Cancel;
        }
        result
    }
}
