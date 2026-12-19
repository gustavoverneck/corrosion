//! Faixa do afinador, com as cordas soltas de cada instrumento.

use super::App;
use crate::chain::Instrument;
use crate::i18n::{tr, trf};
use crate::theme::*;
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, RichText, Sense, Stroke};

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Cordas soltas (MIDI), da mais grave à mais aguda.
fn open_strings(i: Instrument) -> &'static [i32] {
    match i {
        Instrument::Guitarra => &[40, 45, 50, 55, 59, 64],
        Instrument::Baixo => &[23, 28, 33, 38, 43],
        _ => &[],
    }
}

impl App {
    pub(crate) fn ui_tuner(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 10.0, PANEL());
        let reading = self.tuner.reading;
        let transpose = if self.instrument == Instrument::Sax { self.transpose } else { 0 };
        let (note, col) = match reading {
            Some(r) => {
                let c = if r.cents.abs() < 3.0 { PATINA() } else if r.cents.abs() < 15.0 { BRASS() } else { SIGNAL() };
                (r.transposed(transpose), c)
            }
            None => ("–".into(), INK_MUTED()),
        };
        p.text(pos2(rect.left() + 70.0, rect.center().y), Align2::CENTER_CENTER, note, display(52.0), col);
        let scale = Rect::from_min_max(pos2(rect.left() + 150.0, rect.top() + 22.0), pos2(rect.right() - 300.0, rect.bottom() - 26.0));
        for c in (-50..=50).step_by(5) {
            let x = scale.left() + scale.width() * (c as f32 + 50.0) / 100.0;
            let h = if c == 0 { scale.height() } else if c % 25 == 0 { scale.height() * 0.6 } else { scale.height() * 0.3 };
            let tick = if c == 0 { PATINA() } else { PLATE_HI() };
            p.line_segment([pos2(x, scale.center().y - h / 2.0), pos2(x, scale.center().y + h / 2.0)], Stroke::new(if c == 0 { 2.0_f32 } else { 1.0 }, tick));
        }
        for c in [-50, -25, 25, 50] {
            let x = scale.left() + scale.width() * (c as f32 + 50.0) / 100.0;
            p.text(pos2(x, scale.bottom() + 4.0), Align2::CENTER_TOP, format!("{c:+}"), FontId::proportional(11.5), INK_MUTED());
        }
        let info = pos2(rect.right() - 230.0, rect.center().y);
        if let Some(r) = reading {
            let x = scale.left() + scale.width() * (r.cents.clamp(-50.0, 50.0) + 50.0) / 100.0;
            p.line_segment([pos2(x, scale.top() - 6.0), pos2(x, scale.bottom() + 2.0)], Stroke::new(3.0_f32, col));
            p.circle_filled(pos2(x, scale.top() - 6.0), 4.0, col);
            p.text(info - vec2(0.0, 12.0), Align2::CENTER_CENTER, format!("{:+.1} cents", r.cents), display(20.0), col);
            p.text(info + vec2(0.0, 12.0), Align2::CENTER_CENTER, format!("{:.2} Hz", r.hz), FontId::proportional(13.0), INK_MUTED());
        } else {
            let msg = if self.running.is_none() {
                tr("Ligue o áudio para afinar")
            } else if self.instrument.is_mic() {
                tr("Toque ou cante uma nota longa")
            } else {
                tr("Toque uma corda solta")
            };
            p.text(info, Align2::CENTER_CENTER, msg, FontId::proportional(13.0), INK_MUTED());
        }
        // Cordas soltas: a mais próxima da nota tocada acende.
        let strings = open_strings(self.instrument);
        if !strings.is_empty() {
            let nearest = reading.map(|r| {
                let m = r.midi();
                *strings.iter().min_by_key(|s| (*s - m).abs()).unwrap()
            });
            let x0 = rect.right() - 150.0;
            let step = 130.0 / strings.len() as f32;
            for (k, &s) in strings.iter().enumerate() {
                let c = pos2(x0 + step * (k as f32 + 0.5), rect.center().y);
                let lit = nearest == Some(s) && reading.is_some_and(|r| (r.midi() - s).abs() <= 2);
                p.circle_filled(c, 12.0, if lit { dim(col, 0.35) } else { PLATE() });
                p.text(c, Align2::CENTER_CENTER, NAMES[s.rem_euclid(12) as usize], FontId::proportional(13.0), if lit { INK() } else { INK_MUTED() });
            }
            p.text(pos2(x0 + 65.0, rect.bottom() - 12.0), Align2::CENTER_CENTER, tr("cordas soltas"), FontId::proportional(11.0), INK_MUTED());
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(trf("Lá = {} Hz", &[&format!("{:.0}", self.settings.tuner_ref)])).small().color(INK_MUTED()))
                .on_hover_text(tr("Mude a referência em Configurações > Geral"));
            if self.instrument == Instrument::Sax {
                ui.separator();
                ui.label(RichText::new(tr("Mostrar a nota")).small().color(INK_MUTED()));
                let opts: [(i32, &str); 3] = [(0, "de concerto (Dó)"), (2, "escrita para sax em Sib (soprano, tenor)"), (9, "escrita para sax em Mib (alto, barítono)")];
                let cur = opts.iter().find(|o| o.0 == self.transpose).map(|o| o.1).unwrap_or(opts[0].1);
                egui::ComboBox::from_id_salt("transpose").width(300.0).selected_text(tr(cur)).show_ui(ui, |ui| {
                    for (v, label) in opts {
                        ui.selectable_value(&mut self.transpose, v, tr(label));
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
}
