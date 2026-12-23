//! Painel "Transmitir": segunda saída para chamadas e lives.

use super::App;
use crate::broadcast::{self, Broadcast, Devices};
use crate::i18n::{tr, trf};
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, RichText};
use std::sync::atomic::Ordering;

const CABLE_URL: &str = "https://vb-audio.com/Cable/";

#[derive(Default)]
pub(crate) struct SendState {
    pub show: bool,
    /// Ligada nesta sessão. Não é salva: ninguém quer abrir o app e já estar no ar.
    pub want: bool,
    pub live: Option<Broadcast>,
    /// Configuração da transmissão aberta (saída, microfone).
    open_key: Option<(String, Option<String>)>,
    devices: Option<Devices>,
    level: f32,
}

impl App {
    fn refresh_send_devices(&mut self) {
        self.send_out.devices = broadcast::list_devices().ok();
        // Primeira vez: já aponta para o cabo virtual, se houver um.
        if self.settings.send_device.is_none() {
            if let Some(d) = &self.send_out.devices {
                self.settings.send_device = d.outputs.iter().find(|n| broadcast::is_virtual(n)).cloned();
            }
        }
    }

    pub(crate) fn toggle_send_panel(&mut self) {
        self.send_out.show = !self.send_out.show;
        if self.send_out.show {
            self.refresh_send_devices();
        }
    }

    pub(crate) fn close_send(&mut self) {
        self.send_out.live = None;
        self.send_out.open_key = None;
        self.send_out.level = 0.0;
    }

    /// Mantém a transmissão de acordo com o painel (chamado a cada quadro).
    pub(crate) fn sync_send(&mut self) {
        let s = &self.master.send;
        s.gain_db.set(self.settings.send_gain_db);
        s.mic_db.set(self.settings.send_mic_db);
        s.rhythm.store(self.settings.send_rhythm, Ordering::Relaxed);
        if self.send_out.live.as_ref().is_some_and(|b| b.lost()) {
            self.close_send();
            self.send_out.want = false;
            self.fail(tr("A transmissão parou: o dispositivo foi desconectado ou deu erro. Escolha a saída e ligue de novo."));
            return;
        }
        let key = match (&self.settings.send_device, self.send_out.want, self.running.is_some()) {
            (Some(d), true, true) => Some((d.clone(), self.settings.send_mic.clone())),
            _ => None,
        };
        if key == self.send_out.open_key {
            return;
        }
        self.close_send();
        let (Some((dev, mic)), Some(run)) = (key, self.running.as_ref()) else { return };
        match Broadcast::open(&dev, mic.as_deref(), run.sample_rate, run.tap.clone(), self.master.clone()) {
            Ok(b) => {
                self.send_out.live = Some(b);
                self.send_out.open_key = Some((dev, mic));
            }
            Err(e) => {
                self.send_out.want = false;
                self.fail(trf("Não consegui iniciar a transmissão: {}", &[&format!("{e:#}")]));
            }
        }
    }

    pub(crate) fn ui_send(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(PANEL()).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Transmitir")).font(display(22.0)).color(INK()));
                ui.add_space(12.0);
                let ready = self.settings.send_device.is_some();
                ui.add_enabled_ui(ready, |ui| {
                    widgets::toggle(ui, &mut self.send_out.want, tr("No ar"), SIGNAL());
                });
                if self.send_out.live.is_some() {
                    let p = self.master.send.peak.get();
                    self.master.send.peak.set(0.0);
                    self.send_out.level = p.max(self.send_out.level * 0.9);
                    let db = 20.0 * self.send_out.level.max(1e-5).log10();
                    ui.add(egui::ProgressBar::new(((db + 60.0) / 60.0).clamp(0.0, 1.0)).desired_width(140.0).desired_height(8.0).fill(PATINA()));
                } else if self.send_out.want && self.running.is_none() {
                    ui.label(RichText::new(tr("Começa quando você ligar o áudio.")).color(BRASS()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        self.send_out.show = false;
                    }
                });
            });
            ui.label(
                RichText::new(tr("Manda o som do Corrosion também para uma segunda saída, sem mudar o que você ouve. Com um cabo virtual, o Discord, o Meet, o Zoom ou o OBS recebem o instrumento como se fosse um microfone."))
                    .color(INK_MUTED()),
            );
            ui.add_space(8.0);
            let Some(d) = self.send_out.devices.take() else {
                if ui.button(tr("Atualizar lista")).clicked() {
                    self.refresh_send_devices();
                }
                return;
            };
            let has_cable = d.outputs.iter().any(|n| broadcast::is_virtual(n));
            let mut refresh = false;
            if !has_cable {
                egui::Frame::new().fill(dim(BRASS(), 0.15)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                    ui.label(tr("Nenhum cabo virtual encontrado neste computador. O VB-CABLE é gratuito (aceita doações): instale, reinicie o PC e atualize a lista."));
                    ui.horizontal(|ui| {
                        if ui.button(tr("Abrir a página do VB-CABLE")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(CABLE_URL));
                        }
                        refresh |= ui.button(tr("Atualizar lista")).clicked();
                    });
                });
                ui.add_space(6.0);
            }
            let main_out = self.cfg.output.clone();
            let s = &mut self.settings;
            egui::Grid::new("send").num_columns(4).spacing([14.0, 10.0]).show(ui, |ui| {
                ui.label(tr("Enviar para"));
                ui.horizontal(|ui| {
                    let cur = s.send_device.clone().unwrap_or_else(|| tr("Escolha a saída").to_string());
                    egui::ComboBox::from_id_salt("send_out").width(300.0).selected_text(super::short(&cur, 42)).show_ui(ui, |ui| {
                        for n in &d.outputs {
                            // A saída principal repetida só dobraria o som com atraso.
                            ui.add_enabled_ui(*n != main_out, |ui| {
                                ui.selectable_value(&mut s.send_device, Some(n.clone()), n);
                            });
                        }
                    });
                });
                ui.label(tr("Volume"));
                ui.add(egui::Slider::new(&mut s.send_gain_db, -40.0..=12.0).suffix(" dB").fixed_decimals(0));
                ui.end_row();

                ui.label(tr("Microfone da fala"));
                ui.horizontal(|ui| {
                    let cur = s.send_mic.clone().unwrap_or_else(|| tr("Nenhum").to_string());
                    egui::ComboBox::from_id_salt("send_mic").width(300.0).selected_text(super::short(&cur, 42)).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.send_mic, None, tr("Nenhum"));
                        for n in d.inputs.iter().filter(|n| !broadcast::is_virtual(n) && !n.to_lowercase().contains("cable output")) {
                            ui.selectable_value(&mut s.send_mic, Some(n.clone()), n);
                        }
                    });
                });
                ui.label(tr("Volume da fala"));
                ui.add_enabled(s.send_mic.is_some(), egui::Slider::new(&mut s.send_mic_db, -40.0..=24.0).suffix(" dB").fixed_decimals(0));
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                widgets::toggle(ui, &mut s.send_rhythm, tr("Incluir ritmo e looper"), PATINA());
                if has_cable {
                    ui.add_space(14.0);
                    refresh |= ui.button(tr("Atualizar lista")).clicked();
                }
            });
            ui.label(
                RichText::new(tr("O microfone da fala vai só para a transmissão: você não se ouve falando. O botão Mudo silencia o instrumento nas duas saídas, mas não a sua fala."))
                    .small()
                    .color(INK_MUTED()),
            );
            if s.send_device.as_deref().is_some_and(|n| n.to_lowercase().contains("cable input")) {
                ui.add_space(4.0);
                ui.colored_label(BRASS(), tr("No app da chamada, escolha “CABLE Output” como microfone e desligue a supressão de ruído e o cancelamento de eco: eles cortam a música."));
            }
            self.send_out.devices = Some(d);
            if refresh {
                self.refresh_send_devices();
            }
        });
        ui.add_space(10.0);
    }
}
