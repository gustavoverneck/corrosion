//! Janela de configurações (tudo do app num lugar só) e diagnóstico de áudio.

use super::{deck::quality_picker, reveal, short, App, Page};
use crate::files::{FolderTarget, Request};
use crate::chain::Instrument;
use crate::i18n::{tr, trf, Lang};
use crate::recorder::Format;
use crate::settings::Folders;
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, vec2, Align, Layout, RichText, Stroke};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

pub(crate) const PAGES: [(Page, &str, &str); 6] = [
    (Page::General, "Geral", "Idioma, tamanho, ao abrir, afinador"),
    (Page::Audio, "Áudio", "Placa de som, latência"),
    (Page::Recording, "Gravação", "Formato, qualidade, fontes"),
    (Page::Folders, "Pastas", "Presets, gravações, amps, IRs, plugins"),
    (Page::Shortcuts, "Atalhos", "Teclado"),
    (Page::About, "Sobre", "Versão, atualizações e créditos"),
];

pub(crate) const SHORTCUTS: [(&str, &str); 14] = [
    ("Espaço", "Botão principal do looper (gravar, fechar, sobrepor)"),
    ("R", "Começar ou parar a gravação"),
    ("P", "Tocar ou parar o ritmo"),
    ("T", "Mostrar ou esconder o afinador"),
    ("B", "Som direto (desliga todos os pedais)"),
    ("M", "Mudo"),
    ("Delete", "Remover o pedal selecionado"),
    ("Ctrl + setas", "Mover o pedal selecionado para a esquerda ou a direita"),
    ("Esc", "Tirar a seleção / fechar janelas"),
    ("Ctrl + 1…5", "Trocar de instrumento"),
    ("Ctrl + S", "Salvar o preset"),
    ("Ctrl + O", "Abrir um preset"),
    ("Ctrl + ,", "Configurações"),
    ("Shift + arrastar", "Ajuste fino nos knobs"),
];

pub(crate) const CREDITS: [&str; 4] = [
    "Amostras de bateria: Unruly Drums e Gogodze Phu Vol II, de Karoryfer Samples (domínio público, CC0).",
    "Fonte Barlow Semi Condensed, de Jeremy Tribby (SIL Open Font License).",
    "Modelos de amplificador no formato Neural Amp Modeler (NAM).",
    "Codificação MP3 com LAME e FLAC com flacenc.",

];

fn row(ui: &mut egui::Ui, label: &str, help: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_sized([190.0, 24.0], egui::Label::new(RichText::new(tr(label)).color(INK())).wrap());
        add(ui);
    });
    if !help.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(198.0);
            ui.label(RichText::new(tr(help)).small().color(INK_MUTED()));
        });
    }
    ui.add_space(8.0);
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(tr(title)).font(display(16.0)).color(PATINA()));
    ui.add_space(6.0);
}

impl App {
    pub(crate) fn ui_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let modal = egui::Modal::new(egui::Id::new("settings"))
            .frame(egui::Frame::new().fill(PANEL()).stroke(Stroke::new(1.0_f32, PLATE_HI())).corner_radius(12).inner_margin(0))
            .show(ctx, |ui| {
                ui.set_width(860.0);
                ui.set_height(560.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Navegação
                    egui::Frame::new().fill(BG()).corner_radius(egui::CornerRadius { nw: 12, sw: 12, ne: 0, se: 0 }).inner_margin(egui::Margin::symmetric(10, 14)).show(ui, |ui| {
                        ui.set_width(200.0);
                        ui.set_min_height(532.0);
                        ui.vertical(|ui| {
                        ui.label(RichText::new(tr("Configurações")).font(display(22.0)));
                        ui.add_space(10.0);
                        for (page, name, sub) in PAGES {
                            let sel = self.page == page;
                            let b = egui::Button::new(RichText::new(tr(name)).color(if sel { INK() } else { INK_MUTED() }))
                                .fill(if sel { PLATE_HI() } else { egui::Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .min_size(vec2(180.0, 32.0))
                                .corner_radius(6);
                            if ui.add(b).on_hover_text(tr(sub)).clicked() {
                                self.page = page;
                            }
                        }
                        });
                    });
                    // Conteúdo
                    egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 18, top: 16, bottom: 12 }).show(ui, |ui| {
                        ui.set_width(620.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let title = PAGES.iter().find(|p| p.0 == self.page).map(|p| p.1).unwrap_or("");
                                ui.label(RichText::new(tr(title)).font(display(22.0)));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button(tr("Fechar")).on_hover_text("Esc").clicked() {
                                        self.settings_open = false;
                                    }
                                });
                            });
                            ui.separator();
                            let footer = self.page == Page::Audio;
                            egui::ScrollArea::vertical().id_salt("settings_page").max_height(if footer { 420.0 } else { 470.0 }).show(ui, |ui| match self.page {
                                Page::General => self.page_general(ui),
                                Page::Audio => self.page_audio(ui),
                                Page::Recording => self.page_recording(ui),
                                Page::Folders => self.page_folders(ui),
                                Page::Shortcuts => self.page_shortcuts(ui),
                                Page::About => {
                                    page_about(ui);
                                    section(ui, "Atualizações");
                                    self.ui_update_settings(ui);
                                }
                            });
                            if footer {
                                ui.separator();
                                self.audio_footer(ui);
                            }
                        });
                    });
                });
            });
        if modal.should_close() {
            self.settings_open = false;
        }
    }

    fn page_general(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings;
        section(ui, "Interface");
        row(ui, "Idioma", "", |ui| {
            let mut i = Lang::ALL.iter().position(|l| *l == s.language).unwrap_or(0);
            let names: Vec<&str> = Lang::ALL.iter().map(|l| l.native_name()).collect();
            if widgets::segmented(ui, &names, &mut i, PATINA()) {
                s.language = Lang::ALL[i];
            }
        });
        row(ui, "Tema", "As cores do app inteiro. Óxido é o tema claro, para usar de dia.", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                for t in crate::theme::THEMES.iter() {
                    if theme_swatch(ui, t, s.theme == t.id).clicked() {
                        s.theme = t.id.to_string();
                    }
                }
            });
        });
        row(ui, "Tamanho da interface", "Aumente se os textos estiverem pequenos na sua tela.", |ui| {
            let mut pct = (s.ui_scale * 100.0).round();
            if ui.add(egui::Slider::new(&mut pct, 75.0..=150.0).step_by(5.0).suffix("%")).changed() {
                s.ui_scale = pct / 100.0;
            }
        });
        section(ui, "Ao abrir o Corrosion");
        row(ui, "Restaurar a sessão", "Abre com as pedaleiras de cada instrumento e o ritmo como estavam ao fechar.", |ui| {
            widgets::toggle(ui, &mut s.restore_session, "", PATINA());
        });
        row(ui, "Ligar o áudio sozinho", "Começa a tocar assim que o app abre.", |ui| {
            widgets::toggle(ui, &mut s.auto_start, "", PATINA());
        });
        row(ui, "Instrumento inicial", "", |ui| {
            let label = match s.start_instrument {
                None => tr("O último usado").to_string(),
                Some(i) => tr(i.label()).to_string(),
            };
            egui::ComboBox::from_id_salt("start_inst").width(200.0).selected_text(label).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.start_instrument, None, tr("O último usado"));
                for i in Instrument::ALL {
                    ui.selectable_value(&mut s.start_instrument, Some(i), tr(i.label()));
                }
            });
        });
        section(ui, "Afinador");
        row(ui, "Lá de referência", "O padrão é 440 Hz. Algumas orquestras usam 442 Hz.", |ui| {
            ui.add(egui::DragValue::new(&mut s.tuner_ref).range(425.0..=455.0).speed(0.2).fixed_decimals(0).suffix(" Hz"));
            if ui.small_button(tr("Padrão")).clicked() {
                s.tuner_ref = 440.0;
            }
        });
    }

    fn page_audio(&mut self, ui: &mut egui::Ui) {
        let host_before = self.pending_cfg.host.clone();
        section(ui, "Placa de som");
        {
            let c = &mut self.pending_cfg;
            row(ui, "Driver", "", |ui| {
                egui::ComboBox::from_id_salt("host").width(320.0).selected_text(c.host.clone()).show_ui(ui, |ui| {
                    for h in &self.hosts {
                        ui.selectable_value(&mut c.host, h.clone(), h);
                    }
                });
            });
            let help = if c.host.contains("exclusivo") {
                "No modo exclusivo, outros programas (Discord, navegador, jogos) ficam sem som nesta placa enquanto o Corrosion estiver ligado."
            } else if c.host.contains("baixa latência") {
                "Pede ao Windows blocos pequenos sem bloquear a placa: os outros programas continuam funcionando."
            } else {
                ""
            };
            if !help.is_empty() {
                ui.label(RichText::new(tr(help)).small().color(if c.host.contains("exclusivo") { BRASS() } else { INK_MUTED() }));
                ui.add_space(6.0);
            }
            if let Some(d) = &self.devices {
                row(ui, "Entrada", "", |ui| {
                    egui::ComboBox::from_id_salt("in").width(320.0).selected_text(short(&c.input, 44)).show_ui(ui, |ui| {
                        for (name, _) in &d.inputs {
                            ui.selectable_value(&mut c.input, name.clone(), name);
                        }
                    });
                });
                let chans = d.inputs.iter().find(|(n, _)| *n == c.input).map(|(_, ch)| *ch).unwrap_or(2);
                row(ui, "Canal do instrumento", "Em qual entrada da placa o instrumento ou o microfone está ligado.", |ui| {
                    egui::ComboBox::from_id_salt("ch").width(320.0).selected_text(trf("Entrada {}", &[&(c.input_channel + 1)])).show_ui(ui, |ui| {
                        for k in 0..chans as usize {
                            ui.selectable_value(&mut c.input_channel, k, trf("Entrada {}", &[&(k + 1)]));
                        }
                    });
                });
                row(ui, "Saída", "", |ui| {
                    egui::ComboBox::from_id_salt("out").width(320.0).selected_text(short(&c.output, 44)).show_ui(ui, |ui| {
                        for name in &d.outputs {
                            ui.selectable_value(&mut c.output, name.clone(), name);
                        }
                    });
                });
            }
            row(ui, "Taxa de amostragem", "A maioria dos modelos NAM foi capturada a 48000 Hz.", |ui| {
                egui::ComboBox::from_id_salt("sr").width(320.0).selected_text(format!("{} Hz", c.sample_rate)).show_ui(ui, |ui| {
                    for sr in [44100, 48000, 88200, 96000] {
                        ui.selectable_value(&mut c.sample_rate, sr, format!("{sr} Hz"));
                    }
                });
            });
            row(ui, "Buffer", "Menor = menos latência, mais trabalho para o processador.", |ui| {
                let label = |b: u32| if b == 0 { tr("Padrão do driver").to_string() } else { trf("{} amostras", &[&b]) };
                egui::ComboBox::from_id_salt("buf").width(320.0).selected_text(label(c.buffer)).show_ui(ui, |ui| {
                    for b in [0u32, 32, 48, 64, 96, 128, 256, 512] {
                        ui.selectable_value(&mut c.buffer, b, label(b));
                    }
                });
            });
            row(ui, "Margem", "Aumente só se ouvir estalos.", |ui| {
                ui.add(egui::Slider::new(&mut c.safety, 0..=512).suffix(format!(" {}", tr("amostras"))));
            });
        }
        if self.pending_cfg.host != host_before {
            self.refresh_devices();
        }
        ui.add_space(10.0);
        section(ui, "Proteção e diagnóstico");
        row(ui, "Limitador na saída", "Segura picos acima de −1 dB. Protege ouvidos e alto-falantes.", |ui| {
            widgets::toggle(ui, &mut self.settings.limiter, "", PATINA());
        });
        row(ui, "Diagnóstico", "Contadores de falhas e tempos da placa, para copiar e enviar.", |ui| {
            if ui.button(tr("Abrir diagnóstico…")).clicked() {
                self.show_diag = true;
            }
        });
    }

    /// Rodapé fixo da página de áudio: aplicar a placa escolhida.
    fn audio_footer(&mut self, ui: &mut egui::Ui) {
        let running = self.running.is_some();
        let changed = self.pending_cfg != self.cfg;
        ui.horizontal(|ui| {
            let label = if running { tr("Aplicar e reiniciar o áudio") } else { tr("Aplicar") };
            if ui.add_enabled(changed, egui::Button::new(RichText::new(label).color(BG())).fill(PATINA())).clicked() {
                self.cfg = self.pending_cfg.clone();
                self.settings.audio = Some(self.cfg.clone());
                if running {
                    self.start();
                }
            }
            if ui.add_enabled(changed, egui::Button::new(tr("Desfazer mudanças"))).clicked() {
                self.pending_cfg = self.cfg.clone();
            }
            if ui.button(tr("Atualizar lista")).clicked() {
                self.refresh_devices();
            }
        });
        ui.label(RichText::new(tr("A placa escolhida fica salva e é usada sempre que o Corrosion abrir.")).small().color(INK_MUTED()));
    }

    fn page_recording(&mut self, ui: &mut egui::Ui) {
        let locked = self.recorder().is_some_and(|r| r.busy());
        if locked {
            ui.label(RichText::new(tr("Pare a gravação para mudar estas opções.")).color(BRASS()));
        }
        let sr = self.running.as_ref().map(|r| r.sample_rate).unwrap_or(self.cfg.sample_rate);
        let folder = self.settings.folders.recordings.clone();
        ui.add_enabled_ui(!locked, |ui| {
            let s = &mut self.settings.recording;
            section(ui, "Arquivo");
            row(ui, "Formato", "", |ui| {
                let mut fi = Format::available().iter().position(|f| *f == s.format).unwrap_or(0);
                let labels: Vec<&str> = Format::available().iter().map(|f| f.label()).collect();
                if widgets::segmented(ui, &labels, &mut fi, PATINA()) {
                    s.format = Format::available()[fi];
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(198.0);
                ui.vertical(|ui| quality_picker(ui, s));
            });
            ui.add_space(8.0);
            row(ui, "Canais", "Mono deixa o arquivo com metade do tamanho; o sinal direto é sempre mono.", |ui| {
                let mut i = if s.mono { 1 } else { 0 };
                if widgets::segmented(ui, &["Estéreo", "Mono"], &mut i, PATINA()) {
                    s.mono = i == 1;
                }
            });
            row(ui, "Taxa de amostragem", "", |ui| {
                ui.label(trf("{} Hz, a mesma da placa de som", &[&sr]));
            });
            section(ui, "O que gravar");
            ui.label(RichText::new(tr("Cada opção marcada vira um arquivo separado.")).small().color(INK_MUTED()));
            ui.add_space(4.0);
            ui.checkbox(&mut s.sources.mix, tr("Tudo o que você ouve (com ritmo e looper)"));
            ui.checkbox(&mut s.sources.instrument, tr("Só o instrumento, com efeitos"));
            ui.checkbox(&mut s.sources.direct, tr("Sinal direto da placa, sem efeitos"));
            ui.label(RichText::new(tr("O sinal direto serve para refazer o timbre depois (reamp), passando o arquivo de novo pelos efeitos.")).small().color(INK_MUTED()));
            section(ui, "Ao começar");
            ui.checkbox(&mut s.start_rhythm, tr("Começar o ritmo junto"));
        });
        section(ui, "Pasta");
        folder_row(ui, &mut self.settings.folders.recordings, &Folders::default().recordings, FolderTarget::Recordings, &mut self.file_req);
        let _ = folder;
    }

    fn page_folders(&mut self, ui: &mut egui::Ui) {
        let def = Folders::default();
        let f = &mut self.settings.folders;
        let req = &mut self.file_req;
        section(ui, "Seus arquivos");
        ui.label(tr("Presets"));
        folder_row(ui, &mut f.presets, &def.presets, FolderTarget::Presets, req);
        ui.add_space(6.0);
        ui.label(tr("Gravações"));
        folder_row(ui, &mut f.recordings, &def.recordings, FolderTarget::Recordings, req);
        section(ui, "Onde procurar ao adicionar");
        ui.label(RichText::new(tr("A janela de escolher arquivo abre direto nestas pastas.")).small().color(INK_MUTED()));
        ui.add_space(4.0);
        let mut rows = vec![("Amplificadores NAM", &mut f.nam, FolderTarget::Nam), ("Respostas ao impulso (IR)", &mut f.ir, FolderTarget::Ir)];
        if !crate::platform::ANDROID {
            rows.push(("Plugins VST3", &mut f.vst3, FolderTarget::Vst3));
        }
        for (label, slot, target) in rows {
            ui.label(tr(label));
            optional_folder_row(ui, slot, target, req);
            ui.add_space(6.0);
        }
        section(ui, "Configurações");
        if let Some(p) = crate::settings::settings_path() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(short(&p.display().to_string(), 70)).small().color(INK_MUTED()));
                if crate::platform::can_reveal() && ui.small_button(tr("Abrir")).clicked() {
                    if let Some(d) = p.parent() {
                        let _ = std::fs::create_dir_all(d);
                        reveal(d);
                    }
                }
            });
        }
    }

    pub(crate) fn ui_diag_window(&mut self, ctx: &egui::Context) {
        if !self.show_diag {
            return;
        }
        let mut open = true;
        let report = self.diag_report();
        egui::Window::new(RichText::new(tr("Diagnóstico de áudio")).font(display(20.0)))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(&report).monospace().size(12.5));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new(tr("Copiar diagnóstico")).color(BG())).fill(PATINA())).clicked() {
                        ctx.copy_text(report.clone());
                        self.notify(tr("Diagnóstico copiado."), None);
                    }
                    if ui.button(tr("Zerar contadores")).clicked() {
                        let d = &self.stats.diag;
                        for c in [&d.in_short, &d.out_dry, &d.out_low, &d.cap_discont, &d.resync_drop, &d.resync_insert, &d.late, &d.max_proc_us, &d.max_gap_us] {
                            c.store(0, Ordering::Relaxed);
                        }
                        d.reset_minpad();
                    }
                });
                ui.label(RichText::new(tr("Os contadores começam depois do primeiro segundo com o áudio ligado.")).small().color(INK_MUTED()));
            });
        self.show_diag = open;
    }

    fn diag_report(&self) -> String {
        let d = &self.stats.diag;
        let g = |a: &std::sync::atomic::AtomicU32| a.load(Ordering::Relaxed);
        let min_pad = g(&d.min_pad);
        let mut r = String::new();
        r += &format!("Corrosion {} — {}\n", env!("CARGO_PKG_VERSION"), tr("diagnóstico de áudio"));
        r += &format!("{}: {}\n{}: {} ({} {})\n{}: {}\n", tr("Driver"), self.cfg.host, tr("Entrada"), self.cfg.input, tr("canal"), self.cfg.input_channel + 1, tr("Saída"), self.cfg.output);
        r += &format!("{}: {}  {}: {}\n", tr("Buffer pedido"), self.cfg.buffer, tr("Margem"), self.cfg.safety);
        if let Some(run) = &self.running {
            r += &format!("{}: {} Hz  {}: {}\n", tr("Taxa"), run.sample_rate, tr("Bloco"), self.stats.callback_frames.load(Ordering::Relaxed));
            if let Some(n) = &run.note {
                r += &format!("{}: {n}\n", tr("Modo"));
            }
        }
        r += &format!("{}: {} / {}  {}: {}\n", tr("Períodos entrada/saída"), g(&d.period_in), g(&d.period_out), tr("fila alvo"), g(&d.target));
        if g(&d.auto_margin) > 0 {
            r += &format!("{}: +{}\n", tr("margem aumentada sozinha para evitar estalos"), g(&d.auto_margin));
        }
        r += &format!("\n{}\n", tr("Falhas audíveis"));
        r += &format!("  {}: {}\n", tr("faltou som da entrada"), g(&d.in_short));
        r += &format!("  {}: {}\n", tr("saída ficou sem dados"), g(&d.out_dry));
        r += &format!("  {}: {}\n", tr("O sistema perdeu dados de áudio (xrun)"), g(&d.cap_discont));
        r += &format!("\n{}\n", tr("Eventos que não são falhas"));
        r += &format!("  {}: {}\n", tr("fila de saída zerou, mas foi reabastecida a tempo"), g(&d.out_low));
        r += &format!("  {}: {} / {}\n", tr("ajustes suaves de relógio (encolhidos / esticados)"), g(&d.resync_drop), g(&d.resync_insert));
        r += &format!("  {}: {}\n", tr("blocos processados com atraso"), g(&d.late));
        r += &format!("\n{}\n", tr("Tempos"));
        r += &format!("  {}: {:.2} ms\n", tr("maior tempo de processamento de um bloco"), g(&d.max_proc_us) as f32 / 1000.0);
        r += &format!("  {}: {:.2} ms\n", tr("maior intervalo entre acordares da thread de áudio"), g(&d.max_gap_us) as f32 / 1000.0);
        r += &format!("  {}: {}\n", tr("menor nível da fila de saída"), if min_pad == u32::MAX { "—".to_string() } else { trf("{} amostras", &[&min_pad]) });
        r
    }
}

fn folder_row(ui: &mut egui::Ui, path: &mut PathBuf, default: &PathBuf, target: FolderTarget, req: &mut Option<Request>) {
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([360.0, 24.0], egui::Label::new(RichText::new(short(&path.display().to_string(), 56)).color(INK())).truncate())
            .on_hover_text(path.display().to_string());
        if ui.button(tr("Escolher…")).clicked() {
            *req = Some(Request::folder(target, Some(path.clone())));
        }
        if crate::platform::can_reveal() && ui.button(tr("Abrir")).clicked() {
            let _ = std::fs::create_dir_all(&*path);
            reveal(path);
        }
        if *path != *default && ui.button(tr("Padrão")).on_hover_text(default.display().to_string()).clicked() {
            *path = default.clone();
        }
    });
}

fn optional_folder_row(ui: &mut egui::Ui, path: &mut Option<PathBuf>, target: FolderTarget, req: &mut Option<Request>) {
    ui.horizontal_wrapped(|ui| {
        let txt = match path {
            Some(p) => short(&p.display().to_string(), 56),
            None => tr("Deixar o sistema escolher").to_string(),
        };
        ui.add_sized([360.0, 24.0], egui::Label::new(RichText::new(txt).color(if path.is_some() { INK() } else { INK_MUTED() })).truncate());
        if ui.button(tr("Escolher…")).clicked() {
            *req = Some(Request::folder(target, path.clone()));
        }
        if path.is_some() && ui.button(tr("Limpar")).clicked() {
            *path = None;
        }
    });
}

impl App {
    fn page_shortcuts(&mut self, ui: &mut egui::Ui) {
        let rows = SHORTCUTS;
        egui::Grid::new("shortcuts").num_columns(2).spacing([24.0, 10.0]).striped(true).show(ui, |ui| {
            for (k, what) in rows {
                ui.label(RichText::new(tr(k)).font(display(15.0)).color(PATINA()));
                ui.label(tr(what));
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Os atalhos de uma letra não funcionam enquanto você digita num campo de texto.")).small().color(INK_MUTED()));
        ui.add_space(12.0);
        section(ui, "Controle MIDI");
        ui.label(RichText::new(tr("Ligue um controlador MIDI e clique em Aprender MIDI para mapear footswitches, cenas e looper.")).small().color(INK_MUTED()));
        ui.add_space(6.0);
        let items: [(crate::midi::MidiAction, String); 13] = [
            (crate::midi::MidiAction::LooperMain, tr("Looper (principal)").into()),
            (crate::midi::MidiAction::LooperStop, tr("Looper (parar)").into()),
            (crate::midi::MidiAction::LooperUndo, tr("Looper (desfazer)").into()),
            (crate::midi::MidiAction::BypassAll, tr("Som direto").into()),
            (crate::midi::MidiAction::Mute, tr("Mudo").into()),
            (crate::midi::MidiAction::Record, tr("Gravar / parar").into()),
            (crate::midi::MidiAction::RhythmToggle, tr("Ritmo (tocar/parar)").into()),
            (crate::midi::MidiAction::TapTempo, tr("Tap tempo").into()),
            (crate::midi::MidiAction::Scene(0), trf("Cena {}", &[&1])),
            (crate::midi::MidiAction::Scene(1), trf("Cena {}", &[&2])),
            (crate::midi::MidiAction::Scene(2), trf("Cena {}", &[&3])),
            (crate::midi::MidiAction::Scene(3), trf("Cena {}", &[&4])),
            (crate::midi::MidiAction::ToggleSlot(0), trf("Pedal {}", &[&1])),
        ];
        egui::Grid::new("midi_map").num_columns(3).spacing([16.0, 6.0]).striped(true).show(ui, |ui| {
            for (act, name) in items {
                ui.label(name);
                let bound = self.settings.midi_bindings.iter().find(|b| b.action == act).map(|b| b.label());
                ui.label(RichText::new(bound.as_deref().unwrap_or("—")).color(if bound.is_some() { PATINA() } else { INK_MUTED() }));
                ui.horizontal(|ui| {
                    let learning = self.midi_learn == Some(act);
                    let lbl = if learning { tr("Aguardando MIDI…") } else { tr("Aprender MIDI") };
                    if ui.small_button(RichText::new(lbl).color(if learning { BRASS() } else { INK() })).clicked() {
                        self.midi_learn = if learning { None } else { Some(act) };
                    }
                    if bound.is_some() && ui.small_button(tr("Limpar")).clicked() {
                        self.settings.midi_bindings.retain(|b| b.action != act);
                    }
                });
                ui.end_row();
            }
        });
    }
}

fn page_about(ui: &mut egui::Ui) {
    ui.label(RichText::new(format!("Corrosion {}", env!("CARGO_PKG_VERSION"))).font(display(20.0)));
    ui.label(tr("Pedaleira, amplificador e estúdio para guitarra, baixo, voz e sax, com baixa latência."));
    ui.add_space(8.0);
    ui.hyperlink_to(tr("Código e novas versões no GitHub"), "https://github.com/gustavoverneck/corrosion");
    ui.add_space(12.0);
    section(ui, "Créditos");
    for line in CREDITS {
        ui.label(RichText::new(tr(line)).small().color(INK_MUTED()));
    }
    ui.add_space(8.0);
    ui.label(RichText::new(tr("Licença MIT.")).small().color(INK_MUTED()));
}

/// Amostra clicável de um tema: o fundo, a chapa, os dois acentos e o nome.
fn theme_swatch(ui: &mut egui::Ui, t: &crate::theme::Palette, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(112.0, 64.0), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, 10.0, t.bg);
    let plate = egui::Rect::from_min_size(rect.min + egui::vec2(8.0, 8.0), egui::vec2(rect.width() - 16.0, 22.0));
    p.rect_filled(plate, 6.0, t.plate);
    p.circle_filled(plate.left_center() + egui::vec2(12.0, 0.0), 6.0, t.accent);
    p.circle_filled(plate.left_center() + egui::vec2(28.0, 0.0), 6.0, t.accent2);
    p.rect_filled(egui::Rect::from_min_size(plate.left_center() + egui::vec2(42.0, -2.0), egui::vec2(40.0, 4.0)), 2.0, t.ink_muted);
    p.text(egui::pos2(rect.left() + 10.0, rect.bottom() - 16.0), egui::Align2::LEFT_CENTER, tr(t.name), egui::FontId::proportional(15.0), t.ink);
    let stroke = if selected {
        egui::Stroke::new(2.5_f32, PATINA())
    } else if resp.hovered() {
        egui::Stroke::new(1.5_f32, INK_MUTED())
    } else {
        egui::Stroke::new(1.0_f32, PLATE_HI())
    };
    p.rect_stroke(rect, 10.0, stroke, egui::StrokeKind::Inside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
