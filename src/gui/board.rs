//! Pedaleira (pedais ligados por cabos) e editor do pedal selecionado.

use super::{App, UiSlot};
use crate::params::SlotShared;
use crate::dsp::{vocal::KEYS, voice::TUNE_AUTO};
use crate::keyfind::{Key, KEY};
use crate::files::{Purpose, Request};
use crate::chain::{Instrument, SlotKind, SlotSpec};
use crate::dsp::effects::BuiltinKind;
use crate::i18n::{tr, trf};
use crate::params::ParamKind;
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy)]
enum Act {
    Select,
    Toggle,
}

const PEDAL_H: f32 = 282.0;
const BOARD_H: f32 = 314.0;

/// Efeitos sugeridos primeiro no menu de cada instrumento.
fn recommended(i: Instrument) -> &'static [BuiltinKind] {
    use BuiltinKind::*;
    match i {
        Instrument::Guitarra => &[Pitch, Gate, Compressor, Drive, Eq, CabSim, Chorus, EnvFilter, Delay, Reverb, Gain],
        Instrument::Baixo => &[Gate, Compressor, Octaver, EnvFilter, BassAmp, Eq, Chorus, Pitch, Gain],
        Instrument::Voz => &[MicPre, Gate, AutoTune, DeEsser, Compressor, Eq, Saturation, Doubler, Space, SmartHarmony, Harmony, Radio, Delay, Reverb, Gain],
        Instrument::Sax => &[MicPre, Gate, Compressor, SmartHarmony, Harmony, Doubler, Radio, Eq, Chorus, Delay, Reverb, Gain],
        Instrument::Bateria => &[Compressor, Eq, Reverb, Delay, Drive, Radio, Gain],
    }
}

impl App {
    pub(crate) fn ui_board(&mut self, ui: &mut egui::Ui) {
        // Barra compacta de Cenas (Snapshots) acima da pedaleira.
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Cenas")).small().color(INK_MUTED()));
            let mut load_scene = None;
            let mut save_scene = None;
            let shift = ui.input(|i| i.modifiers.shift);
            for idx in 0..4usize {
                let saved = self.preset.cenas.get(idx).is_some_and(|c| !c.estados.is_empty());
                let active = self.active_scene == Some(idx);
                let fill = if active { PATINA() } else if saved { PLATE_HI() } else { PANEL() };
                let fg = if active { BG() } else if saved { INK() } else { INK_MUTED() };
                let b = egui::Button::new(RichText::new(trf("Cena {}", &[&(idx + 1)])).small().color(fg)).fill(fill).corner_radius(6);
                let r = ui.add(b).on_hover_text(trf("Clique para carregar a cena (Alt+{}). Shift+clique para salvar o estado atual.", &[&(idx + 1)]));
                if r.clicked() {
                    if shift || !saved {
                        save_scene = Some(idx);
                    } else {
                        load_scene = Some(idx);
                    }
                } else if r.secondary_clicked() {
                    save_scene = Some(idx);
                }
            }
            if let Some(idx) = self.active_scene {
                if ui.small_button(tr("Salvar cena")).clicked() {
                    save_scene = Some(idx);
                }
            }
            if let Some(idx) = save_scene {
                self.save_scene(idx);
            } else if let Some(idx) = load_scene {
                self.apply_scene(idx);
            }
        });
        ui.add_space(4.0);
        let mut action: Option<(usize, Act)> = None;
        let mut add: Option<SlotSpec> = None;
        let in_db = self.meter_in;
        let out_db = self.meter_out;
        let (board_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BOARD_H), Sense::hover());
        ui.painter().rect_filled(board_rect, 12.0, WELL());
        for y in [board_rect.top() + 22.0, board_rect.bottom() - 22.0] {
            ui.painter().line_segment([pos2(board_rect.left() + 12.0, y), pos2(board_rect.right() - 12.0, y)], Stroke::new(1.0_f32, dim(INK(), 0.04)));
        }
        let mut pedal_rects: Vec<Rect> = Vec::new();
        let mut drag: Option<(usize, egui::Response)> = None;
        let mut board_ui = ui.new_child(UiBuilder::new().max_rect(board_rect.shrink2(vec2(14.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        egui::ScrollArea::horizontal().id_salt("board").auto_shrink([false, false]).show(&mut board_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 30.0; // espaço do cabo
            ui.set_min_height(BOARD_H);
            let mut jacks: Vec<(egui::Pos2, egui::Pos2)> = Vec::new();

            let r = terminal(ui, tr("Entrada"), in_db, self.master.bypass_all.load(Ordering::Relaxed));
            jacks.push((r.left_center(), r.right_center()));

            let n = self.slots.len();
            for i in 0..n {
                let selected = self.selected == Some(i);
                let dragging = self.drag_from == Some(i);
                let (r, act, resp) = pedal(ui, i, &mut self.slots[i], selected, dragging);
                pedal_rects.push(r);
                jacks.push((r.left_center(), r.right_center()));
                if let Some(a) = act {
                    action = Some((i, a));
                }
                if resp.drag_started() || resp.dragged() || resp.drag_stopped() {
                    drag = Some((i, resp));
                }
            }

            let r = self.add_button(ui, &mut add);
            jacks.push((r.left_center(), r.right_center()));
            let r = terminal(ui, tr("Saída"), out_db, false);
            jacks.push((r.left_center(), r.right_center()));

            let p = ui.painter();
            for w in jacks.windows(2) {
                let (a, b) = (w[0].1, w[1].0);
                widgets::cable(p, a + vec2(2.0, 0.0), b - vec2(2.0, 0.0));
                widgets::jack(p, a);
                widgets::jack(p, b);
            }
        });

        // Arrastar um pedal para outro lugar da corrente.
        if let Some((i, resp)) = drag {
            if resp.drag_started() {
                self.drag_from = Some(i);
            }
            if let (Some(from), Some(pos)) = (self.drag_from, ui.ctx().pointer_latest_pos()) {
                let to = drop_index(&pedal_rects, pos.x, from);
                if resp.dragged() && to != from {
                    let x = if to > from { pedal_rects[to].right() + 15.0 } else { pedal_rects[to].left() - 15.0 };
                    let p = ui.painter();
                    p.line_segment([pos2(x, board_rect.top() + 24.0), pos2(x, board_rect.bottom() - 24.0)], Stroke::new(3.0_f32, PATINA()));
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if resp.drag_stopped() {
                    self.drag_from = None;
                    self.move_slot(from, to);
                }
            }
        }

        if self.master.bypass_all.load(Ordering::Relaxed) {
            let veil = Rect::from_min_max(pos2(board_rect.left() + 110.0, board_rect.top()), board_rect.right_bottom());
            let p = ui.painter();
            p.rect_filled(veil, 12.0, dim(WELL(), 0.72));
            let banner = Rect::from_center_size(veil.center(), vec2(400.0, 64.0));
            p.rect_filled(banner, 10.0, PANEL());
            p.rect_stroke(banner, 10.0, Stroke::new(1.0_f32, BRASS()), StrokeKind::Inside);
            p.text(banner.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("Som direto"), display(20.0), BRASS());
            p.text(banner.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Todos os pedais estão desligados. Aperte B para voltar."), FontId::proportional(12.5), INK_MUTED());
        }
        if let Some(spec) = add {
            self.add_slot(spec);
        }
        match action {
            Some((i, Act::Select)) => {
                self.selected = if self.selected == Some(i) { None } else { Some(i) };
                self.reveal_inspector = self.selected.is_some();
            }
            Some((i, Act::Toggle)) => {
                let s = &self.slots[i].shared;
                s.bypass.store(!s.bypassed(), Ordering::Relaxed);
            }
            None => {}
        }
    }

    fn add_button(&mut self, ui: &mut egui::Ui, add: &mut Option<SlotSpec>) -> Rect {
        let instrument = self.instrument;
        let label = if self.slots.is_empty() { tr("+\nAdicionar\nefeito") } else { tr("+\nAdicionar") };
        let btn = egui::Button::new(RichText::new(label).font(display(18.0)).color(INK_MUTED()))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.5_f32, PLATE_HI()))
            .corner_radius(10)
            .min_size(vec2(118.0, PEDAL_H));
        let folders = self.settings.folders.clone();
        let mut req: Option<Request> = None;
        let resp = egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| {
            ui.set_min_width(240.0);
            widgets::caption(ui, &trf("Sugeridos para {}", &[&tr(instrument.label()).to_lowercase()]));
            let rec = recommended(instrument);
            for &k in rec {
                if ui.button(tr(k.label())).on_hover_text(tr(category(&SlotKind::Nativo { efeito: k }).1)).clicked() {
                    *add = Some(SlotSpec { kind: SlotKind::Nativo { efeito: k }, desligado: false, valores: vec![] });
                    ui.close();
                }
            }
            ui.menu_button(tr("Outros efeitos"), |ui| {
                for k in BuiltinKind::ALL.into_iter().filter(|k| !rec.contains(k)) {
                    if ui.button(tr(k.label())).clicked() {
                        *add = Some(SlotSpec { kind: SlotKind::Nativo { efeito: k }, desligado: false, valores: vec![] });
                        ui.close();
                    }
                }
            });
            ui.separator();
            widgets::caption(ui, "De arquivo");
            if ui.button(tr("Amplificador NAM (.nam)…")).clicked() {
                req = Some(Request::open(Purpose::AddNam, "Neural Amp Modeler", &["nam"], folders.nam.clone()));
                ui.close();
            }
            if ui.button(tr("Caixa por IR (.wav)…")).clicked() {
                req = Some(Request::open(Purpose::AddIr, tr("Resposta ao impulso"), &["wav"], folders.ir.clone()));
                ui.close();
            }
            if !crate::platform::ANDROID && ui.button(tr("Plugin VST3…")).clicked() {
                req = Some(Request::open(Purpose::AddVst, "VST3", &["vst3"], folders.vst3.clone()));
                ui.close();
            }
        });
        if req.is_some() {
            self.file_req = req;
        }
        resp.0.rect
    }

    pub(crate) fn ui_inspector(&mut self, ui: &mut egui::Ui) {
        let r = ui.scope(|ui| self.inspector_body(ui)).response.rect;
        // Pedal recém-escolhido: traz os controles dele para a vista.
        if std::mem::take(&mut self.reveal_inspector) {
            ui.scroll_to_rect(r, None);
        }
    }

    fn inspector_body(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        let Some(i) = self.selected.filter(|&i| i < self.slots.len()) else {
            let msg = if self.slots.is_empty() {
                tr("A pedaleira está vazia: o som sai limpo. Use Adicionar para colocar efeitos.")
            } else {
                tr("Clique num pedal para ver todos os controles. Arraste um pedal para mudar a ordem; o footswitch liga e desliga.")
            };
            ui.label(RichText::new(msg).color(INK_MUTED()));
            return;
        };
        let n = self.slots.len();
        let mut act: Option<&str> = None;
        let instrument = self.instrument;
        {
            let s = &mut self.slots[i];
            let (accent, kind_label) = category(&s.spec.kind);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(6.0, 32.0), Sense::hover());
                ui.painter().rect_filled(r, 3.0, accent);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(pedal_name(&s.spec.kind)).font(display(23.0)));
                    let mut sub = tr(kind_label).to_string();
                    if let Some(v) = &s.vst {
                        sub = trf("{} de {}, latência própria de {} amostras", &[&sub, &v.vendor, &v.latency]);
                    }
                    ui.label(RichText::new(sub).small().color(INK_MUTED()));
                });
                ui.add_space(12.0);
                let mut on = !s.shared.bypassed();
                let label = if on { "Ligado" } else { "Desligado" };
                if widgets::toggle(ui, &mut on, label, accent).changed() {
                    s.shared.bypass.store(!on, Ordering::Relaxed);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr("Remover")).on_hover_text(tr("Tira o pedal da pedaleira (Delete). Dá para desfazer.")).clicked() {
                        act = Some("rm");
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new(tr("Mover para a direita"))).on_hover_text(tr("Ctrl + seta para a direita")).clicked() {
                        act = Some("right");
                    }
                    if ui.add_enabled(i > 0, egui::Button::new(tr("Mover para a esquerda"))).on_hover_text(tr("Ctrl + seta para a esquerda")).clicked() {
                        act = Some("left");
                    }
                    if let SlotKind::Ir { arquivo2, .. } = &s.spec.kind {
                        if arquivo2.is_some() && ui.button(tr("Remover 2ª IR")).clicked() {
                            act = Some("rm_ir2");
                        }
                        if ui.button(tr("2ª IR…")).clicked() {
                            act = Some("add_ir2");
                        }
                    }
                    let learning = self.midi_learn == Some(crate::midi::MidiAction::ToggleSlot(i));
                    let m_lbl = if learning { tr("Aguardando MIDI…") } else { tr("Aprender MIDI") };
                    if ui.button(RichText::new(m_lbl).color(if learning { BRASS() } else { INK() })).clicked() {
                        act = Some("midi");
                    }
                });
            });
            if let Some(e) = &s.error {
                ui.label(RichText::new(e).color(SIGNAL()));
            }
            if let Some(w) = &s.warning {
                ui.label(RichText::new(w).color(BRASS()));
            }
            ui.add_space(6.0);
            let info_w = 340.0;
            ui.horizontal_top(|ui| {
                let left = (ui.available_width() - info_w - 24.0).max(300.0);
                ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left);
                    inspector_params(ui, i, s, accent);
                });
                ui.add_space(20.0);
                ui.allocate_ui_with_layout(vec2(info_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(info_w);
                    inspector_info(ui, s, accent, instrument);
                });
            });
        }
        match act {
            Some("rm") => self.remove_slot(i),
            Some("left") => self.move_slot(i, i - 1),
            Some("right") => self.move_slot(i, i + 1),
            Some("add_ir2") => {
                let dir = self.settings.folders.ir.clone();
                self.file_req = Some(crate::files::Request::open(crate::files::Purpose::AddIr2(i), tr("Resposta ao impulso (WAV)"), &["wav"], dir));
            }
            Some("rm_ir2") => {
                if let Some(slot) = self.slots.get_mut(i) {
                    slot.sync_spec();
                    let mut sp = slot.spec.clone();
                    if let SlotKind::Ir { arquivo2, .. } = &mut sp.kind {
                        *arquivo2 = None;
                    }
                    self.replace_slot(i, sp);
                }
            }
            Some("midi") => {
                let target = crate::midi::MidiAction::ToggleSlot(i);
                self.midi_learn = if self.midi_learn == Some(target) { None } else { Some(target) };
            }
            _ => {}
        }
    }
}

/// Para onde vai o pedal arrastado, pela posição x do ponteiro.
fn drop_index(rects: &[Rect], x: f32, from: usize) -> usize {
    let mut to = 0;
    for (k, r) in rects.iter().enumerate() {
        if k != from && x > r.center().x {
            to += 1;
        }
    }
    to.min(rects.len().saturating_sub(1))
}

/// Cor da faixa e nome do tipo de cada bloco.
pub(crate) fn category(kind: &SlotKind) -> (Color32, &'static str) {
    match kind {
        SlotKind::Nativo { efeito } => match efeito {
            BuiltinKind::Gate | BuiltinKind::Compressor | BuiltinKind::DeEsser => (STEEL(), "Dinâmica"),
            BuiltinKind::Drive => (BRASS(), "Pedal de ganho"),
            BuiltinKind::Saturation => (BRASS(), "Cor e calor"),
            BuiltinKind::BassAmp => (BRASS(), "Pré de baixo"),
            BuiltinKind::Eq | BuiltinKind::Gain => (STEEL(), "Tom e volume"),
            BuiltinKind::Pitch => (COPPER(), "Muda a afinação"),
            BuiltinKind::AutoTune => (COPPER(), "Afinação da voz"),
            BuiltinKind::MicPre => (STEEL(), "Microfone"),
            BuiltinKind::Doubler | BuiltinKind::Harmony | BuiltinKind::SmartHarmony => (PATINA(), "Vozes"),
            BuiltinKind::Radio => (BRASS(), "Distorção de caráter"),
            BuiltinKind::CabSim => (COPPER(), "Caixa por filtros"),
            BuiltinKind::Chorus => (PATINA(), "Modulação"),
            BuiltinKind::Octaver | BuiltinKind::EnvFilter => (COPPER(), "Filtro e sintetizador"),
            BuiltinKind::Delay | BuiltinKind::Reverb | BuiltinKind::Space => (PATINA(), "Ambiência"),
        },
        SlotKind::Nam { .. } => (BRASS(), "Amplificador NAM"),
        SlotKind::Ir { .. } => (COPPER(), "Caixa por IR"),
        SlotKind::Vst3 { .. } => (INK_MUTED(), "Plugin VST3"),
    }
}

pub(crate) fn pedal_name(kind: &SlotKind) -> String {
    let stem = |p: &std::path::Path| p.file_stem().map(|s| s.to_string_lossy().replace(['_', '-'], " ")).unwrap_or_default();
    match kind {
        SlotKind::Nativo { efeito } => tr(efeito.label()).into(),
        SlotKind::Nam { arquivo } | SlotKind::Vst3 { arquivo, .. } => stem(arquivo),
        SlotKind::Ir { arquivo, arquivo2 } => match arquivo2 {
            Some(a2) => format!("{} + {}", stem(arquivo), stem(a2)),
            None => stem(arquivo),
        },
    }
}

/// Entrada/saída da pedaleira, com LED de nível.
fn terminal(ui: &mut egui::Ui, label: &str, db: f32, direct: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(66.0, 132.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, PANEL());
    let border = if direct { Stroke::new(1.5_f32, BRASS()) } else { Stroke::new(1.0_f32, PLATE()) };
    p.rect_stroke(rect, 8.0, border, StrokeKind::Inside);
    p.text(pos2(rect.center().x, rect.top() + 18.0), Align2::CENTER_CENTER, label, FontId::proportional(13.0), INK_MUTED());
    let led = pos2(rect.center().x, rect.bottom() - 26.0);
    let col = if db > -3.0 { SIGNAL() } else if db > -12.0 { BRASS() } else { PATINA() };
    let a = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
    p.circle_filled(led, 9.0 * a.max(0.01), dim(col, 0.25 * a));
    p.circle_filled(led, 4.0, if a > 0.05 { col } else { dim(col, 0.15) });
    rect
}

/// Desenha um pedal. Devolve o retângulo, a ação do usuário e a resposta do
/// corpo do pedal (para arrastar).
fn pedal(ui: &mut egui::Ui, i: usize, s: &mut UiSlot, selected: bool, dragging: bool) -> (Rect, Option<Act>, egui::Response) {
    let (accent, kind_label) = category(&s.spec.kind);
    let defs = s.spec.kind.defs();
    let knob_ids: Vec<usize> = defs
        .iter()
        .enumerate()
        .filter(|(_, d)| matches!(d.kind, ParamKind::Linear | ParamKind::Log | ParamKind::Steps))
        .map(|(k, _)| k)
        .take(4)
        .collect();
    let big = matches!(s.spec.kind, SlotKind::Nam { .. } | SlotKind::Ir { .. });
    let w = if big { 196.0 } else { 176.0 };
    let (rect, bg) = ui.allocate_exact_size(vec2(w, PEDAL_H), Sense::click_and_drag());
    let on = !s.shared.bypassed();
    let mut act = None;
    if bg.clicked() {
        act = Some(Act::Select);
    }

    let p = ui.painter().clone();
    let lift = if dragging { vec2(0.0, -4.0) } else { vec2(0.0, 0.0) };
    let rect_d = rect.translate(lift);
    p.rect_filled(rect.translate(vec2(0.0, 4.0)), 12.0, dim(Color32::BLACK, if dragging { 0.5 } else { 0.35 }));
    p.rect_filled(rect_d, 12.0, PLATE());
    p.line_segment([rect_d.left_top() + vec2(12.0, 0.8), rect_d.right_top() + vec2(-12.0, 0.8)], Stroke::new(1.2_f32, PLATE_HI()));
    let stripe = Rect::from_min_size(rect_d.left_top() + vec2(14.0, 12.0), vec2(w - 28.0, 4.0));
    p.rect_filled(stripe, 2.0, if on { accent } else { dim(accent, 0.3) });
    for c in [rect_d.left_top() + vec2(8.0, 8.0), rect_d.right_top() + vec2(-8.0, 8.0), rect_d.left_bottom() + vec2(8.0, -8.0), rect_d.right_bottom() + vec2(-8.0, -8.0)] {
        widgets::screw(&p, c);
    }
    let outline = if selected || dragging {
        Stroke::new(2.0_f32, PATINA())
    } else if bg.hovered() {
        Stroke::new(1.0_f32, dim(PATINA(), 0.5))
    } else {
        Stroke::new(1.0_f32, dim(Color32::BLACK, 0.4))
    };
    p.rect_stroke(rect_d, 12.0, outline, StrokeKind::Outside);

    let name = pedal_name(&s.spec.kind);
    let name = if name.chars().count() > 18 { format!("{}…", name.chars().take(17).collect::<String>()) } else { name };
    p.text(pos2(rect_d.center().x, rect_d.top() + 32.0), Align2::CENTER_CENTER, name, display(17.0), if on { INK() } else { INK_MUTED() });
    p.text(pos2(rect_d.center().x, rect_d.top() + 50.0), Align2::CENTER_CENTER, tr(kind_label), FontId::proportional(11.5), INK_MUTED());

    let inner = Rect::from_min_max(rect_d.left_top() + vec2(8.0, 62.0), rect_d.right_bottom() - vec2(8.0, 8.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Center)));
    child.spacing_mut().item_spacing = vec2(2.0, 0.0);
    let warn = s.error.is_some() || s.warning.is_some();
    if knob_ids.is_empty() {
        let msg = match &s.vst {
            Some(v) => trf("{} parâmetros\nclique para editar", &[&v.params.len()]),
            None if matches!(s.spec.kind, SlotKind::Vst3 { .. }) => tr("Carrega ao ligar o áudio").to_string(),
            None => String::new(),
        };
        child.add_space(40.0);
        child.label(RichText::new(msg).small().color(INK_MUTED()));
    } else {
        for row in knob_ids.chunks(2) {
            child.horizontal(|ui| {
                let total = row.len() as f32 * 78.0 + 2.0;
                ui.add_space(((inner.width() - total) / 2.0).max(0.0));
                for &k in row {
                    let d = &defs[k];
                    let mut v = s.shared.p(k);
                    if widgets::knob(ui, egui::Id::new(("pk", i, k)), d, &mut v, 40.0, accent).changed() {
                        s.shared.params[k].set(v);
                    }
                }
            });
        }
    }
    // Escolhas (modo, tipo, tom) em texto, logo acima do footswitch.
    let auto_key = matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::AutoTune }) && s.shared.p(TUNE_AUTO) > 0.5;
    let choices: Vec<String> = if auto_key { vec![if on { key_text() } else { tr("Tom automático").into() }] } else { defs
        .iter()
        .enumerate()
        .filter_map(|(k, d)| match d.kind {
            ParamKind::Choice(opts) => {
                let i = (s.shared.p(k).round() as usize).min(opts.len() - 1);
                Some(format!("{}: {}", tr(d.name), tr(opts[i])))
            }
            _ => None,
        })
        .take(if knob_ids.len() <= 2 { 4 } else { 1 })
        .collect() };
    let two_rows = knob_ids.len() > 2;
    for (n, line) in choices.iter().enumerate() {
        let y = if two_rows { rect_d.bottom() - 64.0 } else { rect_d.bottom() - 70.0 - (choices.len() - 1 - n) as f32 * 15.0 };
        let line = if line.chars().count() > 26 { format!("{}…", line.chars().take(25).collect::<String>()) } else { line.clone() };
        p.text(pos2(rect_d.center().x, y), Align2::CENTER_CENTER, line, FontId::proportional(12.0), if on { INK_MUTED() } else { dim(INK_MUTED(), 0.5) });
    }
    child.with_layout(Layout::bottom_up(Align::Center), |ui| {
        if widgets::footswitch(ui, on, accent).clicked() {
            act = Some(Act::Toggle);
        }
    });
    if warn {
        let c = rect_d.right_top() + vec2(-22.0, 32.0);
        p.circle_filled(c, 7.0, if s.error.is_some() { SIGNAL() } else { BRASS() });
        p.text(c, Align2::CENTER_CENTER, "!", display(13.0), BG());
    }
    let bg = bg.on_hover_text(tr("Clique para editar · arraste para mudar a ordem"));
    (rect, act, bg)
}

/// Notas das cordas soltas com a afinação deslocada, ex.: −2 → "D G C F A D".
fn tuning_names(semis: i32, bass: bool) -> String {
    const SHARP: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    const FLAT: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
    let names = if semis < 0 { FLAT } else { SHARP };
    let strings: &[i32] = if bass { &[4, 9, 2, 7] } else { &[4, 9, 2, 7, 11, 4] };
    strings.iter().map(|&n| names[(n + semis).rem_euclid(12) as usize]).collect::<Vec<_>>().join(" ")
}

fn hint(ui: &mut egui::Ui, main: &str, small: &str) {
    ui.label(RichText::new(main).color(INK()));
    if !small.is_empty() {
        ui.label(RichText::new(small).small().color(INK_MUTED()));
    }
    ui.add_space(6.0);
}

fn note_name(midi: f32) -> String {
    const N: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let m = midi.round() as i32;
    format!("{}{}", N[m.rem_euclid(12) as usize], m.div_euclid(12) - 1)
}

/// Nome do conjunto de notas: um tom maior e o relativo menor são o mesmo.
fn key_name(k: Key) -> String {
    let (maj, min) = if k.minor { ((k.tonic + 3) % 12, k.tonic) } else { (k.tonic, (k.tonic + 9) % 12) };
    let (a, b) = (trf("{} maior", &[&tr(KEYS[maj])]), trf("{} menor", &[&tr(KEYS[min])]));
    if k.minor { format!("{b} / {a}") } else { format!("{a} / {b}") }
}

/// O que o detector de tom sabe agora, em uma linha.
pub(crate) fn key_text() -> String {
    match (KEY.key(), KEY.rival()) {
        (Some(k), None) => trf("Tom: {}", &[&key_name(k)]),
        (Some(k), Some(r)) => trf("Quase: {} ou {}", &[&key_name(k), &key_name(r)]),
        _ if KEY.progress() < 1.0 => trf("Descobrindo o tom… {}%", &[&format!("{:.0}", KEY.progress() * 100.0)]),
        _ => tr("Nenhum tom claro ainda").to_string(),
    }
}

/// Leitura e botões do tom automático.
pub(crate) fn key_status(ui: &mut egui::Ui, s: &SlotShared, accent: Color32) {
    if s.p(TUNE_AUTO) < 0.5 || s.bypassed() {
        return;
    }
    ui.label(RichText::new(key_text()).font(display(18.0)).color(accent))
        .on_hover_text(tr("Vem das notas que você canta e, no Tocar junto, também do instrumento que acompanha. Enquanto há dúvida, as notas dos tons possíveis são todas aceitas."));
    ui.horizontal(|ui| {
        if let (Some(k), None) = (KEY.key(), KEY.rival()) {
            if ui.button(tr("Fixar este tom")).on_hover_text(tr("Para de procurar e usa este tom até o fim")).clicked() {
                s.params[0].set(k.tonic as f32);
                s.params[1].set(if k.minor { 2.0 } else { 1.0 });
                s.params[TUNE_AUTO].set(0.0);
            }
        }
        if ui.button(tr("Ouvir de novo")).on_hover_text(tr("Esquece o que ouviu. Use ao trocar de música")).clicked() {
            KEY.restart();
        }
    });
    ui.add_space(6.0);
}

/// Coluna da direita do editor: dicas e leituras ao vivo do pedal.
fn inspector_info(ui: &mut egui::Ui, s: &UiSlot, accent: Color32, instrument: Instrument) {
    match s.spec.kind {
        SlotKind::Nativo { efeito: BuiltinKind::SmartHarmony } => hint(
            ui,
            tr("Escolha o tom e a escala da música. A harmonia detecta a nota que você toca e escolhe o intervalo dentro da escala: sobre o Mi em Dó maior, a 3ª acima é Sol; sobre o Fá, é Lá."),
            tr("Para sax, use \"Tom escrito para\" e escolha o tom como está na partitura. Funciona com uma nota por vez; notas fora da escala recebem harmonia paralela."),
        ),
        SlotKind::Nativo { efeito: BuiltinKind::Pitch } => {
            let semis = s.shared.p(0).round() as i32;
            let bass = instrument == Instrument::Baixo;
            let txt = if semis == 0 {
                trf("Afinação normal ({}). Gire Semitons para baixar ou subir.", &[&tuning_names(0, bass)])
            } else if bass {
                trf("Com o baixo em afinação padrão, ele vai soar como {}.", &[&tuning_names(semis, true)])
            } else {
                trf("Com a guitarra em afinação padrão, ela vai soar como {}.", &[&tuning_names(semis, false)])
            };
            hint(ui, &txt, tr("Deixe este pedal antes do amp: com sinal limpo o resultado é melhor. Acordes muito cheios podem soar com leve ondulação."));
        }
        SlotKind::Nativo { efeito: BuiltinKind::AutoTune } => {
            key_status(ui, &s.shared, accent);
            hint(
                ui,
                tr("Escolha o tom e a escala da música, ou ligue Tom automático. Velocidade baixa (1 a 10 ms) dá o efeito robótico; de 30 a 80 ms a correção fica natural."),
                tr("Na dúvida sobre o tom, use a escala Cromática: corrige para a nota mais próxima."),
            );
            let sung = s.shared.meters[0].get();
            let target = s.shared.meters[1].get();
            let txt = if sung > 0.0 && !s.shared.bypassed() {
                let cents = ((sung - target) * 100.0).round();
                trf("Cantando {} ({:+} cents), corrigindo para {}", &[&note_name(sung), &cents, &note_name(target)])
            } else {
                tr("Cante uma nota para ver a correção.").to_string()
            };
            ui.label(RichText::new(txt).font(display(18.0)).color(accent));
            ui.add_space(6.0);
        }
        SlotKind::Nativo { efeito: BuiltinKind::Octaver } => hint(
            ui,
            tr("Gera uma (e duas) oitavas abaixo da nota tocada, como os octavers analógicos."),
            tr("Funciona com uma nota por vez. Timbre abaixo de 300 Hz deixa o sub mais redondo."),
        ),
        SlotKind::Nativo { efeito: BuiltinKind::EnvFilter } => hint(
            ui,
            tr("O filtro abre conforme a força com que você toca: toque mais forte para o \"quack\"."),
            tr("Ajuste a sensibilidade até o filtro abrir só nas notas fortes."),
        ),
        SlotKind::Nativo { efeito: BuiltinKind::BassAmp } => hint(
            ui,
            tr("Só os médios e agudos passam pela saturação; o grave fica sempre limpo e firme. Blend mistura o sinal saturado com o limpo."),
            tr("Use Linha (DI) para mandar direto para a mesa ou para gravar."),
        ),
        SlotKind::Nativo { efeito: BuiltinKind::DeEsser } => hint(ui, tr("Abaixa só o chiado do \"s\" e do \"ch\". Ligue \"Ouvir só o chiado\" e gire Frequência até ouvir bem o s."), ""),
        SlotKind::Nativo { efeito: BuiltinKind::Saturation } => hint(ui, tr("Engrossa a voz com a distorção leve de um gravador de fita ou de um pré valvulado. O volume quase não muda."), ""),
        SlotKind::Nativo { efeito: BuiltinKind::Space } => hint(ui, tr("Eco e reverb num canal separado, com filtro próprio. \"Recuo ao cantar\" abaixa os dois enquanto há voz e os solta no fim da frase: a letra fica clara mesmo com muita ambiência."), ""),
        SlotKind::Nativo { efeito: BuiltinKind::Compressor } => hint(ui, tr("Iguala o volume: segura as partes fortes e o Ganho traz tudo de volta para cima."), ""),
        SlotKind::Nam { .. } => hint(ui, tr("Modelo de amplificador do Neural Amp Modeler. Ajuste a Entrada como o ganho do amp."), ""),
        SlotKind::Ir { ref arquivo2, .. } => {
            if let Some(a2) = arquivo2 {
                let name2 = a2.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                hint(ui, &trf("Dual IR ativa (B: {}). Use Blend B e Fase B para combinar os dois microfones.", &[&name2]), "");
            } else {
                hint(ui, tr("Resposta ao impulso de uma caixa real: coloque logo depois do amp."), tr("Você pode adicionar uma 2ª IR para misturar dois microfones."));
            }
        }
        _ => {}
    }
    // Medidor de redução de ganho para dinâmica.
    if matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::Compressor | BuiltinKind::DeEsser }) {
        let gr = s.shared.meters[0].get();
        ui.horizontal(|ui| {
            widgets::caption(ui, "Redução");
            let (r, _) = ui.allocate_exact_size(vec2(180.0, 10.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r.expand(2.0), 3.0, WELL());
            let f = (gr / 24.0).clamp(0.0, 1.0);
            p.rect_filled(Rect::from_min_size(pos2(r.right() - r.width() * f, r.top()), vec2(r.width() * f, r.height())), 2.0, BRASS());
            ui.label(RichText::new(format!("−{gr:.1} dB")).small().color(INK_MUTED()));
        });
    }
}

fn inspector_params(ui: &mut egui::Ui, i: usize, s: &mut UiSlot, accent: Color32) {
    let defs = s.spec.kind.defs();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(18.0, 12.0);
        for (k, d) in defs.iter().enumerate() {
            if matches!(d.kind, ParamKind::Linear | ParamKind::Log | ParamKind::Steps) {
                let mut v = s.shared.p(k);
                if widgets::knob(ui, egui::Id::new(("ik", i, k)), d, &mut v, 56.0, accent).changed() {
                    s.shared.params[k].set(v);
                }
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 10.0);
        for (k, d) in defs.iter().enumerate() {
            match d.kind {
                ParamKind::Toggle => {
                    ui.horizontal(|ui| {
                        let mut b = s.shared.p(k) > 0.5;
                        if widgets::toggle(ui, &mut b, d.name, accent).changed() {
                            s.shared.params[k].set(if b { 1.0 } else { 0.0 });
                        }
                    });
                }
                ParamKind::Choice(opts) => {
                    // Tom automático: a escolha manual não vale.
                    let auto = k < 2 && matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::AutoTune }) && s.shared.p(TUNE_AUTO) > 0.5;
                    ui.add_enabled_ui(!auto, |ui| ui.horizontal(|ui| {
                        ui.label(RichText::new(tr(d.name)).color(INK_MUTED()));
                        let mut idx = (s.shared.p(k).round() as usize).min(opts.len() - 1);
                        // Poucas opções: botões lado a lado. Muitas (ex.: 12 tons): lista suspensa.
                        let changed = if opts.len() <= 4 {
                            widgets::segmented(ui, opts, &mut idx, accent)
                        } else {
                            let mut c = false;
                            egui::ComboBox::from_id_salt(("insp_choice", i, k)).width(150.0).selected_text(tr(opts[idx])).show_ui(ui, |ui| {
                                for (j, o) in opts.iter().enumerate() {
                                    c |= ui.selectable_value(&mut idx, j, tr(o)).changed();
                                }
                            });
                            c
                        };
                        if changed {
                            s.shared.params[k].set(idx as f32);
                        }
                    }));
                }
                _ => {}
            }
        }
    });

    if let Some(vst) = s.vst.as_mut() {
        let SlotKind::Vst3 { parametros, .. } = &mut s.spec.kind else { return };
        ui.add_space(6.0);
        ui.label(RichText::new(trf("Parâmetros do plugin ({})", &[&vst.params.len()])).color(INK_MUTED()));
        egui::Grid::new(("vstgrid", i)).num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            for p in vst.params.iter_mut() {
                ui.label(format!("{} {}", p.name, p.unit).trim().to_string());
                let mut v = p.value as f32;
                let mut sl = egui::Slider::new(&mut v, 0.0..=1.0).show_value(true);
                if p.steps > 0 {
                    sl = sl.step_by(1.0 / p.steps as f64);
                }
                if ui.add(sl).changed() {
                    p.value = v as f64;
                    vst.control.set_parameter(p.id, p.value);
                    match parametros.iter_mut().find(|(id, _)| *id == p.id) {
                        Some(e) => e.1 = p.value,
                        None => parametros.push((p.id, p.value)),
                    }
                }
                ui.end_row();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_finds_the_new_position() {
        let rects: Vec<Rect> = (0..4).map(|k| Rect::from_min_size(pos2(k as f32 * 200.0, 0.0), vec2(170.0, 10.0))).collect();
        // Pedal 0 arrastado para depois do pedal 2 (centro em 485).
        assert_eq!(drop_index(&rects, 500.0, 0), 2);
        // Pedal 3 arrastado para o começo.
        assert_eq!(drop_index(&rects, 10.0, 3), 0);
        // Soltar no mesmo lugar não move.
        assert_eq!(drop_index(&rects, 250.0, 1), 1);
    }

    #[test]
    fn bass_tuning_names() {
        assert_eq!(tuning_names(0, true), "E A D G");
        assert_eq!(tuning_names(-2, true), "D G C F");
    }
}
