//! Escolha rápida da entrada e da saída, na faixa de controle.

use super::App;
use crate::engine;
use crate::i18n::{tr, trf};
use crate::widgets;
use eframe::egui::{self, vec2, RichText};

/// Botão pequeno com o nome do dispositivo, que abre a lista.
pub(super) fn picker(ui: &mut egui::Ui, name: &str, w: f32, tip: &str, list: impl FnOnce(&mut egui::Ui)) -> bool {
    let shown = if name.is_empty() { tr("Padrão") } else { name };
    // O reticências do egui corta no pixel certo, na largura do medidor.
    let btn = egui::Button::new(RichText::new(shown).small()).truncate().min_size(vec2(w, 20.0));
    let r = ui
        .scope(|ui| {
            ui.set_max_width(w);
            ui.spacing_mut().button_padding = vec2(6.0, 2.0);
            egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| {
                ui.set_min_width(280.0);
                list(ui);
            })
        })
        .inner
        .0;
    r.on_hover_text(format!("{shown}\n{tip}")).clicked()
}

pub(super) fn channels(ui: &mut egui::Ui, n: usize, cur: usize) -> Option<usize> {
    if n < 2 {
        return None;
    }
    ui.separator();
    widgets::caption(ui, "Canal do instrumento");
    let mut pick = None;
    ui.horizontal_wrapped(|ui| {
        for k in 0..n {
            if ui.selectable_label(k == cur, trf("Canal {}", &[&(k + 1)])).clicked() && k != cur {
                pick = Some(k);
            }
        }
    });
    pick
}

impl App {
    fn list_for_pick(&mut self) {
        match engine::list_devices(&self.cfg.host) {
            Ok(d) => self.devices = Some(d),
            Err(e) => self.fail(trf("Não consegui listar os dispositivos: {}", &[&format!("{e:#}")])),
        }
    }

    /// Aplica uma troca feita na faixa: vale na hora e fica salva.
    fn apply_pick(&mut self) {
        self.pending_cfg = self.cfg.clone();
        self.settings.audio = Some(self.cfg.clone());
        if self.running.is_some() {
            self.start();
        }
    }

    pub(crate) fn ui_input_pick(&mut self, ui: &mut egui::Ui, w: f32) {
        // A aba de um instrumento que toca junto tem a própria entrada.
        if !self.viewing_main() {
            self.ui_layer_pick(ui, w);
            return;
        }
        let inputs = self.devices.as_ref().map(|d| d.inputs.clone()).unwrap_or_default();
        let (name, ch) = (self.cfg.input.clone(), self.cfg.input_channel);
        let mut pick = None;
        let opened = picker(ui, &name, w, tr("Clique para trocar a entrada"), |ui| {
            for (n, _) in &inputs {
                if ui.selectable_label(*n == name, n).clicked() && *n != name {
                    pick = Some((n.clone(), 0));
                }
            }
            // A bateria microfonada escolhe os canais na própria aba.
            if self.main_inst != crate::chain::Instrument::Bateria {
                let n = inputs.iter().find(|(n, _)| *n == name).map_or(1, |x| x.1 as usize);
                if let Some(k) = channels(ui, n, ch) {
                    pick = Some((name.clone(), k));
                }
            }
        });
        if opened {
            self.list_for_pick();
        }
        if let Some((n, k)) = pick {
            self.cfg.input = n;
            self.cfg.input_channel = k;
            self.apply_pick();
        }
    }

    pub(crate) fn ui_output_pick(&mut self, ui: &mut egui::Ui, w: f32) {
        let outputs = self.devices.as_ref().map(|d| d.outputs.clone()).unwrap_or_default();
        let name = self.cfg.output.clone();
        // O dispositivo da transmissão no ar tocaria tudo duas vezes.
        let busy = self.settings.send_device.clone().filter(|_| self.send_out.live.is_some());
        let mut pick = None;
        let opened = picker(ui, &name, w, tr("Clique para trocar a saída"), |ui| {
            for n in &outputs {
                let r = ui.add_enabled(busy.as_ref() != Some(n), egui::Button::selectable(*n == name, n));
                if r.on_disabled_hover_text(tr("Em uso pela transmissão")).clicked() && *n != name {
                    pick = Some(n.clone());
                }
            }
        });
        if opened {
            self.list_for_pick();
        }
        if let Some(n) = pick {
            self.cfg.output = n;
            self.apply_pick();
        }
    }
}
