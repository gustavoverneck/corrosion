//! Painel "Remover chiado": aprende os apitos do ruído da guitarra e os corta.

use super::App;
use crate::dsp::denoise::{self, Analysis};
use crate::i18n::{tr, trf};
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, vec2, RichText};

/// Duração da escuta (s).
const LEARN_SECONDS: f32 = 2.0;

pub(crate) struct HissState {
    pub show: bool,
    /// Amostras sendo coletadas (aprendendo).
    pub learning: Option<Vec<f32>>,
    pub last: Option<Analysis>,
}

impl Default for HissState {
    fn default() -> Self {
        Self { show: false, learning: None, last: None }
    }
}

impl App {
    /// Passa as configurações do removedor para o motor.
    pub(crate) fn apply_hiss(&self) {
        self.master.hiss.set(self.settings.hiss_on && !self.settings.hiss_tones.is_empty(), &self.settings.hiss_tones);
    }

    /// Recebe amostras cruas da entrada enquanto aprende.
    pub(crate) fn feed_hiss(&mut self, buf: &[f32]) {
        let Some(sr) = self.running.as_ref().map(|r| r.sample_rate as f32) else {
            self.hiss.learning = None;
            return;
        };
        let Some(acc) = self.hiss.learning.as_mut() else { return };
        acc.extend_from_slice(buf);
        if acc.len() as f32 >= LEARN_SECONDS * sr {
            let a = denoise::find_tones(acc, sr);
            self.hiss.learning = None;
            let playing = a.level_db > -38.0;
            if !playing {
                self.settings.hiss_tones = a.tones.clone();
                self.settings.hiss_on = !a.tones.is_empty();
                let _ = self.settings.save();
                self.apply_hiss();
            }
            self.hiss.last = Some(a);
        }
    }

    pub(crate) fn hiss_listening(&self) -> bool {
        self.hiss.learning.is_some() && self.running.is_some()
    }

    pub(crate) fn ui_hiss(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(PANEL()).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Remover chiado")).font(display(22.0)).color(INK()));
                ui.add_space(12.0);
                let can = !self.settings.hiss_tones.is_empty();
                let mut on = self.settings.hiss_on && can;
                ui.add_enabled_ui(can, |ui| {
                    if widgets::toggle(ui, &mut on, tr("Ligado"), PATINA()).changed() {
                        self.settings.hiss_on = on;
                        let _ = self.settings.save();
                        self.apply_hiss();
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        self.hiss.show = false;
                    }
                });
            });
            ui.label(
                RichText::new(tr("Apitos finos e constantes que a guitarra capta do computador, do monitor ou da fonte. O Corrosion escuta o ruído com a guitarra parada e corta só esses tons, com filtros de poucos hertz de largura: as notas que você toca passam inteiras."))
                    .color(INK_MUTED()),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let running = self.running.is_some();
                if let Some(acc) = &self.hiss.learning {
                    let sr = self.running.as_ref().map(|r| r.sample_rate as f32).unwrap_or(48_000.0);
                    let frac = (acc.len() as f32 / (LEARN_SECONDS * sr)).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(220.0).text(tr("Escutando… não toque")));
                } else if ui
                    .add_enabled(running, egui::Button::new(RichText::new(tr("Aprender o ruído")).color(BG())).fill(PATINA()).min_size(vec2(0.0, 32.0)))
                    .on_disabled_hover_text(tr("Ligue o áudio primeiro"))
                    .clicked()
                {
                    self.hiss.learning = Some(Vec::with_capacity(200_000));
                    self.hiss.last = None;
                }
                ui.label(RichText::new(tr("Deixe a guitarra ligada, com o volume dela no máximo, e abafe as cordas com a mão. Leva 2 segundos.")).small().color(INK_MUTED()));
            });
            if let Some(a) = &self.hiss.last {
                ui.add_space(4.0);
                if a.level_db > -38.0 {
                    ui.colored_label(BRASS(), tr("Tinha som tocando durante a escuta, então não mudei nada. Abafe as cordas e tente de novo."));
                } else if a.level_db < -110.0 {
                    ui.colored_label(BRASS(), tr("Não chegou sinal nenhum da entrada. Confira se a guitarra está ligada e se a entrada certa está escolhida em Configurações › Áudio."));
                } else if a.tones.is_empty() {
                    ui.colored_label(BRASS(), tr("Nenhum apito encontrado: o ruído é largo (chiado de fundo, não um tom). Para esse tipo, use o Noise Gate no começo da pedaleira."));
                }
            }
            if !self.settings.hiss_tones.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr("Cortando:")).color(INK()));
                    for f in self.settings.hiss_tones.clone() {
                        let txt = if f >= 1000.0 { format!("{:.2} kHz", f / 1000.0) } else { format!("{f:.0} Hz") };
                        ui.label(RichText::new(txt).color(if self.settings.hiss_on { PATINA() } else { INK_MUTED() }));
                    }
                    if ui.small_button(tr("Limpar")).clicked() {
                        self.settings.hiss_tones.clear();
                        self.settings.hiss_on = false;
                        let _ = self.settings.save();
                        self.apply_hiss();
                        self.hiss.last = None;
                    }
                });
                ui.label(RichText::new(trf("{} tons. Se trocar de guitarra, cabo ou tomada, aprenda de novo.", &[&self.settings.hiss_tones.len()])).small().color(INK_MUTED()));
            }
        });
        ui.add_space(10.0);
    }
}
