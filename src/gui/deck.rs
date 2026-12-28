//! Painel de baixo: ritmo, looper e gravação, lado a lado; e o editor do
//! ritmo personalizado.

use super::{clock, App};
use crate::i18n::{tr, tr_drum, trf};
use crate::recorder::{Format, WavBits};
use crate::rhythm::*;
use crate::theme::*;
use crate::widgets::{self, Icon};
use eframe::egui::{self, pos2, vec2, Align, Align2, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind};
use std::sync::atomic::Ordering;

const CARD_H: f32 = 96.0;

impl App {
    pub(crate) fn ui_deck(&mut self, ui: &mut egui::Ui) {
        if self.backing_track.is_some() {
            self.ui_backing_bar(ui);
            ui.add_space(6.0);
        }
        let gap = 12.0;
        let card_h = if self.settings.deck_min { 30.0 } else { CARD_H };
        // Em telas estreitas (celular / janela compacta), empilha os cartões verticalmente.
        if ui.available_width() < 900.0 {
            let w = (ui.available_width() - 30.0).max(260.0);
            widgets::card(ui, "", |ui| {
                ui.set_width(w);
                ui.vertical(|ui| self.ui_rhythm_card(ui));
            });
            ui.add_space(6.0);
            widgets::card(ui, "", |ui| {
                ui.set_width(w);
                ui.vertical(|ui| self.ui_looper_card(ui));
            });
            ui.add_space(6.0);
            widgets::card(ui, "", |ui| {
                ui.set_width(w);
                ui.vertical(|ui| self.ui_recorder_card(ui));
            });
            return;
        }
        // Cada cartão tem o mínimo que o conteúdo pede; o que sobra é repartido.
        const MIN: [f32; 3] = [412.0, 424.0, 290.0];
        let extra = (ui.available_width() - 2.0 * gap - 8.0 - MIN.iter().sum::<f32>()).max(0.0);
        let widths = [MIN[0] + extra * 0.38, MIN[1] + extra * 0.32, MIN[2] + extra * 0.30];
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(vec2(widths[0], card_h + 20.0), Layout::top_down(Align::Min), |ui| {
                widgets::card(ui, "", |ui| {
                    ui.set_width(widths[0] - 30.0);
                    ui.set_min_height(card_h);
                    ui.vertical(|ui| self.ui_rhythm_card(ui));
                })
            });
            ui.allocate_ui_with_layout(vec2(widths[1], card_h + 20.0), Layout::top_down(Align::Min), |ui| {
                widgets::card(ui, "", |ui| {
                    ui.set_width(widths[1] - 30.0);
                    ui.set_min_height(card_h);
                    ui.vertical(|ui| self.ui_looper_card(ui));
                })
            });
            ui.allocate_ui_with_layout(vec2(widths[2], card_h + 20.0), Layout::top_down(Align::Min), |ui| {
                widgets::card(ui, "", |ui| {
                    ui.set_width(widths[2] - 30.0);
                    ui.set_min_height(card_h);
                    ui.vertical(|ui| self.ui_recorder_card(ui));
                })
            });
        });
    }

    pub(crate) fn tap_tempo(&mut self) {
        let now = std::time::Instant::now();
        if self.taps.last().is_some_and(|t| now.duration_since(*t).as_secs_f32() > 2.0) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 5 {
            self.taps.remove(0);
        }
        if self.taps.len() >= 2 {
            let span = now.duration_since(self.taps[0]).as_secs_f32();
            let bpm = 60.0 * (self.taps.len() - 1) as f32 / span;
            self.master.rhythm.bpm.set(bpm.round().clamp(30.0, 320.0));
        }
    }

    fn ui_rhythm_card(&mut self, ui: &mut egui::Ui) {
        let rc = self.master.rhythm.clone();
        let audio = self.running.is_some();
        ui.spacing_mut().slider_width = 64.0;
        let playing = rc.running.load(Ordering::Relaxed);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Ritmo")).font(display(17.0)));
            ui.add_space(4.0);
            let (icon, txt, fill, fg) = if playing { (Icon::Stop, tr("Parar"), PLATE_HI(), INK()) } else { (Icon::Play, tr("Tocar"), PATINA(), BG()) };
            let r = ui.add_enabled_ui(audio, |ui| widgets::icon_button(ui, icon, txt, Some(fill), fg)).inner;
            if r.on_hover_text(tr("Toca o metrônomo e a bateria (P)")).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                rc.running.store(!playing, Ordering::Relaxed);
            }
            let mut bpm = rc.bpm.get();
            if ui
                .add(egui::DragValue::new(&mut bpm).range(30.0..=320.0).speed(0.4).fixed_decimals(0).suffix(" BPM"))
                .on_hover_text(tr("Arraste ou clique para digitar"))
                .changed()
            {
                rc.bpm.set(bpm);
            }
            if ui.button(tr("Tap")).on_hover_text(tr("Clique no ritmo da música (3 ou 4 vezes) para acertar o BPM")).clicked() {
                self.tap_tempo();
            }
            // LEDs dos tempos do compasso
            let beats = rc.beats_in_bar.load(Ordering::Relaxed).clamp(1, 12) as usize;
            let cur = rc.beat.load(Ordering::Relaxed) as usize;
            let (rect, _) = ui.allocate_exact_size(vec2(beats as f32 * 15.0, 20.0), Sense::hover());
            for b in 0..beats {
                let c = pos2(rect.left() + 7.0 + b as f32 * 15.0, rect.center().y);
                let lit = playing && b == cur;
                let col = if b == 0 { BRASS() } else { PATINA() };
                if lit {
                    ui.painter().circle_filled(c, 7.5, dim(col, 0.25));
                }
                ui.painter().circle_filled(c, 4.5, if lit { col } else { dim(col, 0.18) });
            }
        });
        if self.settings.deck_min {
            return;
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let mut metro = rc.metro_on.load(Ordering::Relaxed);
            if widgets::toggle(ui, &mut metro, "Metrônomo", PATINA()).changed() {
                rc.metro_on.store(metro, Ordering::Relaxed);
            }
            let mut mb = rc.metro_beats.load(Ordering::Relaxed);
            egui::ComboBox::from_id_salt("compasso").width(52.0).selected_text(format!("{mb}/4")).show_ui(ui, |ui| {
                for b in 2..=7u32 {
                    ui.selectable_value(&mut mb, b, format!("{b}/4"));
                }
            });
            rc.metro_beats.store(mb, Ordering::Relaxed);
            let mut mdb = rc.metro_db.get();
            if ui.add(egui::Slider::new(&mut mdb, -40.0..=6.0).show_value(false)).on_hover_text(tr("Volume do metrônomo")).changed() {
                rc.metro_db.set(mdb);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(tr("Editar ritmo…")).on_hover_text(tr("Monte o seu próprio ritmo numa grade")).clicked() {
                    self.show_editor = true;
                }
                if ui.button(tr("Faixa…")).on_hover_text(tr("Abrir um acompanhamento (WAV ou FLAC) para tocar junto")).clicked() {
                    let dir = Some(self.settings.folders.recordings.clone());
                    self.file_req = Some(crate::files::Request::open(
                        crate::files::Purpose::OpenBackingTrack,
                        tr("Faixa de acompanhamento (WAV/FLAC)"),
                        &["wav", "flac"],
                        dir,
                    ));
                }
            });
        });
        ui.horizontal(|ui| {
            let mut drums = rc.drums_on.load(Ordering::Relaxed);
            if widgets::toggle(ui, &mut drums, "Bateria", PATINA()).changed() {
                rc.drums_on.store(drums, Ordering::Relaxed);
            }
            let mut p = rc.pattern.load(Ordering::Relaxed) as usize;
            let name = self.patterns.get(p).map(|x| tr(x.name)).unwrap_or(tr("Meu ritmo"));
            egui::ComboBox::from_id_salt("estilo").width(104.0).selected_text(name).show_ui(ui, |ui| {
                for (i, pat) in self.patterns.iter().enumerate() {
                    ui.selectable_value(&mut p, i, tr(pat.name));
                }
                ui.separator();
                ui.selectable_value(&mut p, self.patterns.len(), tr("Meu ritmo"));
            });
            rc.pattern.store(p as u32, Ordering::Relaxed);
            let mut k = rc.kit.load(Ordering::Relaxed) as usize;
            egui::ComboBox::from_id_salt("kit").width(96.0).selected_text(tr(KITS[k.min(KITS.len() - 1)])).show_ui(ui, |ui| {
                for (i, n) in KITS.iter().enumerate() {
                    ui.selectable_value(&mut k, i, tr(n));
                }
            });
            rc.kit.store(k as u32, Ordering::Relaxed);
            let mut ddb = rc.drums_db.get();
            if ui.add(egui::Slider::new(&mut ddb, -40.0..=6.0).show_value(false)).on_hover_text(tr("Volume da bateria")).changed() {
                rc.drums_db.set(ddb);
            }
        });
    }

    fn ui_looper_card(&mut self, ui: &mut egui::Ui) {
        let rc = self.master.rhythm.clone();
        let audio = self.running.is_some();
        let st = LoopState::from_u32(rc.loop_state.load(Ordering::Relaxed));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Looper")).font(display(17.0)));
            ui.add_space(4.0);
            let (label, fill, fg, tip) = match st {
                LoopState::Empty => (tr("Gravar loop"), SIGNAL(), INK(), tr("Começa a gravar a primeira camada")),
                LoopState::Armed => (tr("Esperando o 1…"), dim(SIGNAL(), 0.5), INK(), tr("Começa a gravar no próximo tempo 1. Clique para cancelar")),
                LoopState::Recording => (tr("Fechar loop"), SIGNAL(), INK(), tr("Termina a gravação e começa a repetir")),
                LoopState::Closing => (tr("Fechando no 1…"), dim(SIGNAL(), 0.5), INK(), tr("O loop fecha no próximo tempo 1")),
                LoopState::Playing => (tr("Sobrepor"), BRASS(), BG(), tr("Grava uma nova camada por cima")),
                LoopState::Overdub | LoopState::Preparing => (tr("Parar de sobrepor"), BRASS(), BG(), tr("Mantém a camada e volta a só tocar")),
                LoopState::Stopped => (tr("Tocar loop"), PATINA(), BG(), tr("Toca o loop desde o começo")),
            };
            let b = egui::Button::new(RichText::new(label).color(fg)).fill(fill).min_size(vec2(132.0, 30.0)).corner_radius(15);
            if ui.add_enabled(audio, b).on_hover_text(format!("{tip} ({})", tr("Espaço"))).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                rc.loop_cmd.store(CMD_MAIN, Ordering::Relaxed);
            }
            let has_loop = !matches!(st, LoopState::Empty | LoopState::Armed);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ui.add_enabled(has_loop, egui::Button::new(tr("Apagar")).small()).on_hover_text(tr("Apaga o loop inteiro")).clicked() {
                    rc.loop_cmd.store(CMD_CLEAR, Ordering::Relaxed);
                }
                if ui.add_enabled(rc.can_undo.load(Ordering::Relaxed), egui::Button::new(tr("Desfazer")).small()).on_hover_text(tr("Remove a última camada sobreposta")).clicked() {
                    rc.loop_cmd.store(CMD_UNDO, Ordering::Relaxed);
                }
                if ui.add_enabled(has_loop && st != LoopState::Stopped, egui::Button::new(tr("Parar")).small()).clicked() {
                    rc.loop_cmd.store(CMD_STOP, Ordering::Relaxed);
                }
            });
        });
        if self.settings.deck_min {
            return;
        }
        ui.add_space(6.0);
        let sr = self.running.as_ref().map(|r| r.sample_rate).unwrap_or(48000) as f32;
        let len = rc.loop_len.load(Ordering::Relaxed) as f32;
        let pos = rc.loop_pos.load(Ordering::Relaxed) as f32;
        let layers = rc.loop_layers.load(Ordering::Relaxed);
        let (frac, text) = match st {
            LoopState::Empty => (0.0, tr("Vazio").to_string()),
            LoopState::Armed => (0.0, tr("Esperando o tempo 1").to_string()),
            LoopState::Recording | LoopState::Closing => (1.0, trf("Gravando: {} s", &[&format!("{:.1}", len / sr)])),
            _ => (
                if len > 0.0 { pos / len } else { 0.0 },
                trf("{} s de {} s · camadas: {}", &[&format!("{:.1}", pos / sr), &format!("{:.1}", len / sr), &layers]),
            ),
        };
        let col = match st {
            LoopState::Recording | LoopState::Closing => SIGNAL(),
            LoopState::Overdub | LoopState::Preparing => BRASS(),
            _ => PATINA(),
        };
        ui.add(egui::ProgressBar::new(frac).desired_width(ui.available_width()).fill(dim(col, 0.7)).text(text));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            widgets::caption(ui, "Volume");
            ui.spacing_mut().slider_width = (ui.available_width() - 230.0).clamp(60.0, 180.0);
            let mut ldb = rc.loop_db.get();
            if ui.add(egui::Slider::new(&mut ldb, -40.0..=6.0).show_value(false)).changed() {
                rc.loop_db.set(ldb);
            }
            let mut sync = rc.loop_sync.load(Ordering::Relaxed);
            if widgets::toggle(ui, &mut sync, "Alinhar ao compasso", PATINA())
                .on_hover_text(tr("Com o ritmo tocando, a gravação começa e termina no tempo 1, e o loop fica com compassos inteiros"))
                .changed()
            {
                rc.loop_sync.store(sync, Ordering::Relaxed);
            }
        });
    }

    fn ui_recorder_card(&mut self, ui: &mut egui::Ui) {
        let audio = self.running.is_some();
        let recording = self.is_recording();
        let converting = self.recorder().is_some_and(|r| r.status.converting.load(Ordering::Relaxed));
        let mut toggle = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Gravação")).font(display(17.0)));
            ui.add_space(4.0);
            let cd_txt = self.rec_countdown.as_ref().map(|c| trf("Contagem: {}", &[&c.beats_left]));
            let (icon, txt, fill, fg) = if let Some(t) = cd_txt.as_deref() {
                (Icon::Stop, t, BRASS(), BG())
            } else if recording {
                (Icon::Stop, tr("Parar"), SIGNAL(), INK())
            } else {
                (Icon::Record, tr("Gravar"), PLATE_HI(), SIGNAL())
            };
            let r = ui.add_enabled_ui(audio && !converting, |ui| widgets::icon_button(ui, icon, txt, Some(fill), fg)).inner;
            if r.on_hover_text(tr("Grava o que você está tocando (R)")).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                toggle = true;
            }
            if let Some(rec) = self.recorder() {
                let st = &rec.status;
                if recording {
                    let secs = st.frames.load(Ordering::Relaxed) as f32 / rec.sample_rate as f32;
                    ui.label(RichText::new(clock(secs)).font(display(20.0)).color(SIGNAL()));
                    ui.label(RichText::new(format!("{:.1} MB", st.bytes.load(Ordering::Relaxed) as f32 / 1e6)).small().color(INK_MUTED()));
                } else if converting {
                    ui.spinner();
                    ui.label(RichText::new(trf("Convertendo para {}…", &[&self.settings.recording.format.label()])).small().color(INK_MUTED()));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let folder = self.settings.folders.recordings.clone();
                if widgets::icon_button(ui, Icon::Folder, "", None, INK()).on_hover_text(trf("Abrir a pasta das gravações\n{}", &[&folder.display()])).clicked() {
                    let _ = std::fs::create_dir_all(&folder);
                    if crate::platform::can_reveal() {
                        super::reveal(&folder);
                    } else {
                        self.notify(trf("As gravações ficam em {}", &[&folder.display()]), None);
                    }
                }
            });
        });
        if toggle {
            self.toggle_recording();
        }
        if self.settings.deck_min {
            return;
        }
        ui.add_space(6.0);
        // Formato e fontes: resumo clicável com as opções mais usadas.
        let s = &self.settings.recording;
        let mut srcs = Vec::new();
        if s.sources.mix {
            srcs.push(tr("tudo"));
        }
        if s.sources.instrument {
            srcs.push(tr("instrumento"));
        }
        if s.sources.direct {
            srcs.push(tr("direto"));
        }
        let summary = format!("{} · {} · {}", s.summary(), if s.mono { tr("mono") } else { tr("estéreo") }, srcs.join(" + "));
        let btn = egui::Button::new(RichText::new(summary).small()).min_size(vec2(ui.available_width(), 24.0));
        let locked = recording || converting;
        let mut open_settings = false;
        ui.add_enabled_ui(!locked, |ui| {
            egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| {
                ui.set_min_width(280.0);
                let s = &mut self.settings.recording;
                widgets::caption(ui, "Formato");
                let mut fi = Format::available().iter().position(|f| *f == s.format).unwrap_or(0);
                let labels: Vec<&str> = Format::available().iter().map(|f| f.label()).collect();
                if widgets::segmented(ui, &labels, &mut fi, PATINA()) {
                    s.format = Format::available()[fi];
                }
                quality_picker(ui, s);
                ui.separator();
                widgets::caption(ui, "O que gravar");
                ui.checkbox(&mut s.sources.mix, tr("Tudo o que você ouve (com ritmo e looper)"));
                ui.checkbox(&mut s.sources.instrument, tr("Só o instrumento, com efeitos"));
                ui.checkbox(&mut s.sources.direct, tr("Sinal direto da placa, sem efeitos"));
                ui.separator();
                ui.checkbox(&mut s.mono, tr("Gravar em mono"));
                ui.checkbox(&mut s.start_rhythm, tr("Começar o ritmo junto"));
                ui.checkbox(&mut s.count_in, tr("Contagem (1 compasso)"));
                ui.separator();
                if ui.button(tr("Mais opções…")).clicked() {
                    open_settings = true;
                    ui.close();
                }
            });
        });
        if open_settings {
            self.page = super::Page::Recording;
            self.settings_open = true;
        }
        if let Some(rec) = self.recorder() {
            if rec.status.dropped.load(Ordering::Relaxed) > 0 && recording {
                ui.label(RichText::new(tr("O disco não está dando conta: partes da gravação se perderam.")).small().color(SIGNAL()));
            }
        }
        if !recording && !converting {
            let last = self.last_take.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let txt = match last {
                Some(n) => trf("Última: {}", &[&n]),
                None => tr("Nenhuma gravação nesta sessão.").to_string(),
            };
            ui.label(RichText::new(super::short(&txt, 60)).small().color(INK_MUTED()));
        }
    }

    fn ui_backing_bar(&mut self, ui: &mut egui::Ui) {
        let Some(tr_arc) = self.backing_track.clone() else { return };
        let ctl = self.master.backing.clone();
        let audio = self.running.is_some();
        let len = tr_arc.len().max(1) as u32;
        let sr = tr_arc.sr.max(1.0);
        let mut clear = false;
        widgets::card(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Faixa")).font(display(15.0)).color(PATINA()));
                ui.label(RichText::new(super::short(&tr_arc.name, 26)).color(INK()));
                let playing = ctl.playing.load(Ordering::Relaxed);
                let (icon, txt, fill, fg) = if playing { (Icon::Stop, tr("Pausar"), PLATE_HI(), INK()) } else { (Icon::Play, tr("Tocar"), PATINA(), BG()) };
                let r = ui.add_enabled_ui(audio, |ui| widgets::icon_button(ui, icon, txt, Some(fill), fg)).inner;
                if r.clicked() {
                    ctl.playing.store(!playing, Ordering::Relaxed);
                }
                let pos = ctl.pos.load(Ordering::Relaxed).min(len);
                let mut pos_f = pos as f32 / sr;
                let total_f = len as f32 / sr;
                ui.label(RichText::new(format!("{} / {}", clock(pos_f), clock(total_f))).small().color(INK_MUTED()));
                ui.spacing_mut().slider_width = 160.0;
                if ui.add(egui::Slider::new(&mut pos_f, 0.0..=total_f).show_value(false)).changed() {
                    ctl.seek.store((pos_f * sr) as u32, Ordering::Relaxed);
                }
                if ui.small_button("A").on_hover_text(tr("Marcar início A do loop")).clicked() {
                    ctl.loop_a.store(pos, Ordering::Relaxed);
                }
                if ui.small_button("B").on_hover_text(tr("Marcar fim B do loop")).clicked() {
                    ctl.loop_b.store(pos.max(ctl.loop_a.load(Ordering::Relaxed) + 100), Ordering::Relaxed);
                    ctl.loop_on.store(true, Ordering::Relaxed);
                }
                let mut lp = ctl.loop_on.load(Ordering::Relaxed);
                if widgets::toggle(ui, &mut lp, "Loop A–B", PATINA()).changed() {
                    ctl.loop_on.store(lp, Ordering::Relaxed);
                }
                let mut spd = ctl.speed.get() * 100.0;
                if ui.add(egui::DragValue::new(&mut spd).range(50.0..=150.0).speed(0.5).fixed_decimals(0).suffix("%")).on_hover_text(tr("Velocidade da faixa")).changed() {
                    ctl.speed.set(spd * 0.01);
                }
                ui.spacing_mut().slider_width = 64.0;
                let mut vdb = ctl.volume_db.get();
                if ui.add(egui::Slider::new(&mut vdb, -36.0..=6.0).show_value(false)).on_hover_text(tr("Volume da faixa")).changed() {
                    ctl.volume_db.set(vdb);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text(tr("Fechar faixa")).clicked() {
                        clear = true;
                    }
                });
            });
        });
        if clear {
            self.clear_backing_track();
        }
    }

    pub(crate) fn ui_editor(&mut self, ctx: &egui::Context) {
        if !self.show_editor {
            return;
        }
        let rc = self.master.rhythm.clone();
        let mut open = true;
        egui::Window::new(RichText::new(tr("Meu ritmo")).font(display(20.0))).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Compasso"));
                let mut beats = rc.custom_beats.load(Ordering::Relaxed);
                egui::ComboBox::from_id_salt("ed_beats").width(60.0).selected_text(format!("{beats}/4")).show_ui(ui, |ui| {
                    for b in 2..=7u32 {
                        ui.selectable_value(&mut beats, b, format!("{b}/4"));
                    }
                });
                rc.custom_beats.store(beats, Ordering::Relaxed);
                ui.label(tr("Cada tempo dividido em"));
                let mut spb = if rc.custom_spb.load(Ordering::Relaxed) == 3 { 1 } else { 0 };
                if widgets::segmented(ui, &["4 (semicolcheias)", "3 (tercinas)"], &mut spb, PATINA()) {
                    rc.custom_spb.store(if spb == 1 { 3 } else { 4 }, Ordering::Relaxed);
                }
                let mut bpm = rc.bpm.get();
                if ui.add(egui::DragValue::new(&mut bpm).range(30.0..=320.0).speed(0.4).fixed_decimals(0).suffix(" BPM")).changed() {
                    rc.bpm.set(bpm);
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Começar a partir de"));
                egui::ComboBox::from_id_salt("ed_copy").width(130.0).selected_text(tr(self.patterns[self.copy_from].name)).show_ui(ui, |ui| {
                    for (i, p) in self.patterns.iter().enumerate() {
                        ui.selectable_value(&mut self.copy_from, i, tr(p.name));
                    }
                });
                if ui.button(tr("Copiar")).on_hover_text(tr("Substitui a grade pelo estilo escolhido")).clicked() {
                    rc.copy_into_custom(&self.patterns[self.copy_from]);
                }
                if ui.button(tr("Limpar grade")).clicked() {
                    for i in 0..NUM_INST {
                        for s in 0..MAX_STEPS {
                            rc.set_cell(i, s, 0);
                        }
                    }
                }
                let listening = rc.running.load(Ordering::Relaxed) && rc.drums_on.load(Ordering::Relaxed) && rc.pattern.load(Ordering::Relaxed) as usize == self.patterns.len();
                let label = if listening { tr("Parar") } else { tr("Ouvir") };
                if ui.add_enabled(self.running.is_some(), egui::Button::new(RichText::new(label).color(BG())).fill(PATINA())).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                    if listening {
                        rc.running.store(false, Ordering::Relaxed);
                    } else {
                        rc.pattern.store(self.patterns.len() as u32, Ordering::Relaxed);
                        rc.drums_on.store(true, Ordering::Relaxed);
                        rc.running.store(true, Ordering::Relaxed);
                    }
                }
            });
            ui.add_space(6.0);

            let steps = rc.custom_steps().min(MAX_STEPS);
            let spb = rc.custom_spb.load(Ordering::Relaxed).max(1) as usize;
            let playing_here = rc.running.load(Ordering::Relaxed) && rc.pattern.load(Ordering::Relaxed) as usize == self.patterns.len();
            let cur = rc.step.load(Ordering::Relaxed) as usize;
            let cell = 24.0;
            let label_w = 128.0;
            let beat_gap = 6.0;
            let width = label_w + steps as f32 * (cell + 2.0) + (steps / spb) as f32 * beat_gap;
            let (hdr, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
            for s in (0..steps).step_by(spb) {
                let x = hdr.left() + label_w + s as f32 * (cell + 2.0) + (s / spb) as f32 * beat_gap + cell / 2.0;
                ui.painter().text(pos2(x, hdr.center().y), Align2::CENTER_CENTER, format!("{}", s / spb + 1), display(14.0), INK_MUTED());
            }
            for inst in 0..NUM_INST {
                let (row, _) = ui.allocate_exact_size(vec2(width, cell + 2.0), Sense::hover());
                ui.painter().text(pos2(row.left(), row.center().y), Align2::LEFT_CENTER, tr_drum(INST_NAMES[inst]), FontId::proportional(14.0), INK());
                for s in 0..steps {
                    let x = row.left() + label_w + s as f32 * (cell + 2.0) + (s / spb) as f32 * beat_gap;
                    let r = Rect::from_min_size(pos2(x, row.top() + 1.0), vec2(cell, cell));
                    let resp = ui.interact(r, egui::Id::new(("cell", inst, s)), Sense::click());
                    let mut v = rc.cell(inst, s);
                    if resp.clicked() {
                        // vazio → normal → acento → fantasma → vazio
                        v = match v {
                            0 => 2,
                            2 => 3,
                            3 => 1,
                            _ => 0,
                        };
                        rc.set_cell(inst, s, v);
                    }
                    if resp.secondary_clicked() {
                        v = 0;
                        rc.set_cell(inst, s, 0);
                    }
                    let p = ui.painter();
                    let on_beat = s % spb == 0;
                    let bg = if playing_here && s == cur { dim(PATINA(), 0.35) } else if on_beat { PLATE_HI() } else { PLATE() };
                    p.rect_filled(r, 4.0, bg);
                    if resp.hovered() {
                        p.rect_stroke(r, 4.0, Stroke::new(1.0_f32, PATINA()), StrokeKind::Inside);
                    }
                    paint_hit(p, r.center(), v);
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (v, text) in [(2u8, "normal"), (3, "acento"), (1, "fantasma (bem fraco)")] {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    paint_hit(ui.painter(), r.center(), v);
                    widgets::caption(ui, text);
                }
                widgets::caption(ui, "Clique para alternar; o botão direito apaga.");
            });
        });
        self.show_editor = open;
    }
}

fn paint_hit(p: &egui::Painter, c: egui::Pos2, v: u8) {
    match v {
        1 => {
            p.circle_stroke(c, 5.5, Stroke::new(1.5_f32, INK_MUTED()));
        }
        2 => {
            p.circle_filled(c, 6.0, INK());
        }
        3 => {
            p.circle_filled(c, 8.5, BRASS());
            p.circle_filled(c, 4.0, BG());
        }
        _ => {}
    }
}

/// Qualidade conforme o formato (usado no menu rápido e nas configurações).
pub(crate) fn quality_picker(ui: &mut egui::Ui, s: &mut crate::recorder::RecSettings) {
    ui.horizontal(|ui| {
        widgets::caption(ui, "Qualidade");
        match s.format {
            Format::Wav => {
                let mut i = WavBits::ALL.iter().position(|b| *b == s.wav_bits).unwrap_or(1);
                let labels: Vec<&str> = WavBits::ALL.iter().map(|b| b.label()).collect();
                if widgets::segmented(ui, &labels, &mut i, PATINA()) {
                    s.wav_bits = WavBits::ALL[i];
                }
            }
            Format::Flac => {
                let mut i = if s.flac_bits == 16 { 0 } else { 1 };
                if widgets::segmented(ui, &["16 bits", "24 bits"], &mut i, PATINA()) {
                    s.flac_bits = if i == 0 { 16 } else { 24 };
                }
            }
            Format::Mp3 => {
                let opts = [128u32, 192, 256, 320];
                let mut i = opts.iter().position(|k| *k == s.mp3_kbps).unwrap_or(2);
                if widgets::segmented(ui, &["128 kbps", "192 kbps", "256 kbps", "320 kbps"], &mut i, PATINA()) {
                    s.mp3_kbps = opts[i];
                }
            }
        }
    });
    ui.label(RichText::new(tr(s.format.hint())).small().color(INK_MUTED()));
}
