//! Painel "Estúdio" da voz: acerta o nível do microfone e monta a pedaleira de
//! cada estilo.

use super::App;
use crate::chain::{Instrument, Preset, SlotKind};
use crate::dsp::effects::BuiltinKind;
use crate::i18n::{tr, trf};
use crate::studio::{self, MODES};
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, vec2, Align2, FontId, RichText, Sense, Stroke, StrokeKind};
use std::path::PathBuf;
use std::time::Instant;

const LISTEN_S: f32 = 6.0;
/// Pico que os modos esperam na entrada.
const TARGET_DB: f32 = -9.0;

#[derive(Default)]
pub(crate) struct StudioState {
    pub show: bool,
    /// Escuta em andamento: início e maior pico.
    listen: Option<(Instant, f32)>,
    /// Resultado da última escuta.
    result: Option<Result<f32, &'static str>>,
    /// Pedaleira de antes do primeiro modo escolhido.
    before: Option<(Preset, Option<PathBuf>)>,
}

/// Ganho de entrada para levar o pico medido ao alvo.
fn gain_for(peak_db: f32) -> Result<f32, &'static str> {
    if peak_db < -60.0 {
        Err("Não ouvi a voz. Confira o microfone e o canal, e tente de novo.")
    } else if peak_db > -0.5 {
        Err("O som já chega estourado. Abaixe o ganho na placa ou no microfone e tente de novo.")
    } else {
        Ok((TARGET_DB - peak_db).clamp(-24.0, 24.0))
    }
}

impl App {
    /// Escuta do microfone (a cada quadro).
    pub(crate) fn poll_studio(&mut self) {
        let Some((t0, peak)) = &mut self.studio.listen else { return };
        *peak = peak.max(self.meter_in);
        let (done, peak) = (t0.elapsed().as_secs_f32() >= LISTEN_S, *peak);
        if self.instrument != Instrument::Voz || !self.view_live() {
            self.studio.listen = None;
        } else if done {
            self.studio.listen = None;
            let r = gain_for(peak);
            if let Ok(g) = r {
                self.view_gain().set(g);
            }
            self.studio.result = Some(r);
        }
    }

    fn apply_mode(&mut self, k: usize) {
        let cur = self.current_preset();
        if !MODES.iter().any(|m| cur.nome == m.preset(100.0).nome) {
            self.studio.before = Some((cur.clone(), self.preset_path.clone()));
        }
        // Microfone e volume são de quem canta, não do estilo.
        let p = Preset {
            canal_entrada: cur.canal_entrada,
            ganho_entrada_db: cur.ganho_entrada_db,
            volume_saida_db: cur.volume_saida_db,
            ..MODES[k].preset(self.master.rhythm.bpm.get())
        };
        self.load_preset(p, None);
    }

    pub(crate) fn ui_studio(&mut self, ui: &mut egui::Ui) {
        enum Do {
            Mode(usize),
            Back,
            Echo(usize, f32),
            Listen,
        }
        let mut act = None;
        let bpm = self.master.rhythm.bpm.get();
        let current = MODES.iter().position(|m| self.preset.nome == m.preset(100.0).nome);
        egui::Frame::new().fill(PANEL()).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Estúdio")).font(display(22.0)).color(INK()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        self.studio.show = false;
                    }
                    if self.studio.before.is_some() && current.is_some() && ui.button(tr("Voltar à minha pedaleira")).clicked() {
                        act = Some(Do::Back);
                    }
                });
            });
            ui.label(RichText::new(tr("Cada modo monta a pedaleira de uma voz mixada nesse estilo. Depois de escolher, mude o que quiser nos pedais e salve como seu.")).color(INK_MUTED()));
            ui.add_space(8.0);

            // Microfone primeiro: os compressores dependem do nível.
            ui.horizontal_wrapped(|ui| {
                if let Some((t0, _)) = &self.studio.listen {
                    let f = (t0.elapsed().as_secs_f32() / LISTEN_S).min(1.0);
                    ui.add(egui::ProgressBar::new(f).desired_width(220.0).text(tr("Escutando… cante forte")));
                } else if ui.add_enabled(self.view_live(), egui::Button::new(tr("Ajustar microfone"))).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                    act = Some(Do::Listen);
                }
                let (txt, col) = match &self.studio.result {
                    Some(Ok(g)) => (trf("Pronto: ganho de entrada em {} dB.", &[&format!("{g:+.1}")]), PATINA()),
                    Some(Err(e)) => (tr(e).to_string(), BRASS()),
                    None => (tr("Cante a parte mais forte da música por 6 segundos. O ganho de entrada se acerta sozinho e os modos funcionam como deveriam.").to_string(), INK_MUTED()),
                };
                ui.label(RichText::new(txt).color(col));
            });
            ui.add_space(10.0);

            let gap = 10.0;
            let cols = ((ui.available_width() + gap) / (300.0 + gap)).floor().clamp(1.0, 3.0) as usize;
            let w = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for row in (0..MODES.len()).collect::<Vec<_>>().chunks(cols) {
                ui.horizontal(|ui| {
                    for &k in row {
                        if mode_card(ui, w, tr(MODES[k].name), tr(MODES[k].about), current == Some(k)) {
                            act = Some(Do::Mode(k));
                        }
                    }
                });
            }

            // Afinação automática sem precisar procurar o pedal.
            let tune = self.slots.iter().find(|s| matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::AutoTune }));
            if let Some(s) = tune.filter(|_| current.is_some()) {
                ui.horizontal(|ui| {
                    let mut on = !s.shared.bypassed();
                    if widgets::toggle(ui, &mut on, tr("Afinação automática"), PATINA()).changed() {
                        s.shared.bypass.store(!on, std::sync::atomic::Ordering::Relaxed);
                    }
                    super::board::key_status(ui, &s.shared, PATINA());
                });
            }

            // O eco segue o BPM; se ele mudou depois, um clique acerta.
            if let Some(b) = current.and_then(|k| MODES[k].beats) {
                let want = studio::echo_ms(b, bpm);
                let slot = self.slots.iter().position(|s| matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::Space }));
                if let Some(i) = slot {
                    let now = self.slots[i].shared.p(crate::dsp::studio::SPACE_ECHO_MS);
                    ui.horizontal(|ui| {
                        if (now - want).abs() > 1.0 {
                            if ui.button(trf("Acertar o eco com {} BPM", &[&format!("{bpm:.0}")])).clicked() {
                                act = Some(Do::Echo(i, want));
                            }
                        } else {
                            ui.label(RichText::new(trf("Eco no tempo de {} BPM. O BPM é o do Ritmo, embaixo: use o Tap para pegar o da música.", &[&format!("{bpm:.0}")])).small().color(INK_MUTED()));
                        }
                    });
                }
            }
        });
        ui.add_space(10.0);
        match act {
            Some(Do::Mode(k)) => self.apply_mode(k),
            Some(Do::Back) => {
                if let Some((p, path)) = self.studio.before.take() {
                    // O ganho do microfone pode ter sido acertado no meio.
                    let g = self.view_gain().get();
                    self.load_preset_with(Preset { ganho_entrada_db: g, ..p }, path, false);
                }
            }
            Some(Do::Echo(i, ms)) => self.slots[i].shared.params[crate::dsp::studio::SPACE_ECHO_MS].set(ms),
            Some(Do::Listen) => {
                self.studio.result = None;
                self.studio.listen = Some((Instant::now(), -120.0));
            }
            None => {}
        }
    }
}

fn mode_card(ui: &mut egui::Ui, w: f32, name: &str, about: &str, on: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(w, if w > 410.0 { 60.0 } else { 74.0 }), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
    let p = ui.painter();
    p.rect_filled(rect, 8.0, if on || r.hovered() { PLATE() } else { WELL() });
    if on || r.has_focus() {
        p.rect_stroke(rect, 8.0, Stroke::new(1.5_f32, PATINA()), StrokeKind::Inside);
    }
    p.text(rect.left_top() + vec2(14.0, 11.0), Align2::LEFT_TOP, name, display(17.0), if on { PATINA() } else { INK() });
    let g = p.layout(about.into(), FontId::proportional(13.0), INK_MUTED(), w - 28.0);
    p.galley(rect.left_top() + vec2(14.0, 33.0), g, INK_MUTED());
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ganho_leva_a_voz_ao_alvo() {
        assert_eq!(gain_for(-21.0), Ok(12.0));
        assert_eq!(gain_for(-3.0), Ok(-6.0));
        assert_eq!(gain_for(-50.0), Ok(24.0));
        assert!(gain_for(-90.0).is_err() && gain_for(0.0).is_err());
    }
}
