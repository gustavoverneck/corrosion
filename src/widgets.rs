//! Widgets desenhados à mão: knob giratório, footswitch com LED, medidor de LEDs.

use crate::i18n::{tr, trf};
use crate::params::{ParamDef, ParamKind};
use crate::theme::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};
use std::f32::consts::PI;

const SWEEP_START: f32 = 0.75 * PI; // 7h30
const SWEEP: f32 = 1.5 * PI; // 270°

fn to_norm(d: &ParamDef, v: f32) -> f32 {
    match d.kind {
        ParamKind::Log if d.min > 0.0 => ((v / d.min).ln() / (d.max / d.min).ln()).clamp(0.0, 1.0),
        _ => ((v - d.min) / (d.max - d.min)).clamp(0.0, 1.0),
    }
}

fn from_norm(d: &ParamDef, n: f32) -> f32 {
    let n = n.clamp(0.0, 1.0);
    match d.kind {
        ParamKind::Log if d.min > 0.0 => d.min * (d.max / d.min).powf(n),
        ParamKind::Steps => (d.min + n * (d.max - d.min)).round(),
        _ => d.min + n * (d.max - d.min),
    }
}

pub fn format_value(d: &ParamDef, v: f32) -> String {
    if d.kind == ParamKind::Steps {
        let n = v.round() as i32;
        return if d.unit == "st" {
            match n {
                0 => tr("afinação normal").into(),
                1 | -1 => trf("{} semitom", &[&format!("{n:+}")]),
                _ => trf("{} semitons", &[&format!("{n:+}")]),
            }
        } else {
            format!("{n} {}", d.unit)
        };
    }
    if d.unit == "cents" {
        return format!("{v:+.0} cents");
    }
    let (v, unit) = if d.unit == "Hz" && v >= 1000.0 { (v / 1000.0, "kHz") } else { (v, d.unit) };
    let span = if unit == "kHz" { v } else { (d.max - d.min).abs() };
    let num = if span >= 100.0 || unit == "ms" && v >= 100.0 {
        format!("{v:.0}")
    } else if span >= 10.0 || unit == "kHz" {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    };
    let sep = if unit.is_empty() || unit.starts_with(':') || unit == "%" { "" } else { " " };
    format!("{num}{sep}{unit}")
}

fn arc_points(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = (((a1 - a0).abs() / (PI / 48.0)).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

/// Knob giratório. Arrastar para cima/baixo muda o valor (Shift = ajuste fino),
/// a roda do mouse também, e duplo clique volta ao padrão.
pub fn knob(ui: &mut Ui, id: egui::Id, d: &ParamDef, value: &mut f32, size: f32, accent: Color32) -> Response {
    let label_h = 34.0;
    let width = if size < 34.0 { 70.0 } else if size < 50.0 { 78.0 } else { size.max(84.0) };
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, size + label_h), Sense::click_and_drag());
    let resp_id = resp.id;
    let _ = id;
    let c = pos2(rect.center().x, rect.top() + size * 0.5);
    let r = size * 0.5 - 4.0;
    let mut n = to_norm(d, *value);
    let old = *value;

    // Posição contínua guardada entre quadros: knobs de passos inteiros precisam
    // acumular o arrasto, senão movimentos pequenos nunca chegam ao próximo passo.
    let mem_id = resp.id.with("norm");
    if resp.drag_started() {
        ui.data_mut(|m| m.insert_temp(mem_id, n));
    }
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let k = if fine { 0.0015 } else { 0.006 };
        let mut acc = ui.data(|m| m.get_temp::<f32>(mem_id)).unwrap_or(n);
        acc = (acc - resp.drag_delta().y * k + resp.drag_delta().x * k * 0.5).clamp(0.0, 1.0);
        ui.data_mut(|m| m.insert_temp(mem_id, acc));
        *value = from_norm(d, acc);
        n = to_norm(d, *value);
    }
    if resp.hovered() {
        let scroll = take_wheel(ui, id);
        if scroll != 0.0 {
            if d.kind == ParamKind::Steps {
                // Roda do mouse: um passo por "clique" da roda.
                let acc = ui.data(|m| m.get_temp::<f32>(mem_id.with("wheel"))).unwrap_or(0.0) + scroll;
                let steps = (acc / 40.0).trunc();
                ui.data_mut(|m| m.insert_temp(mem_id.with("wheel"), acc - steps * 40.0));
                if steps != 0.0 {
                    *value = (*value + steps).clamp(d.min, d.max);
                }
            } else {
                n = (n + scroll * 0.0015).clamp(0.0, 1.0);
                *value = from_norm(d, n);
            }
            n = to_norm(d, *value);
        }
    }
    if resp.double_clicked() {
        *value = d.default;
        n = to_norm(d, *value);
    }
    if *value != old {
        resp.mark_changed();
    }
    let resp2 = resp.clone().on_hover_cursor(CursorIcon::ResizeVertical);
    let _ = resp_id;

    let p = ui.painter();
    let active = resp2.hovered() || resp2.dragged();
    // trilho do arco
    p.add(Shape::line(arc_points(c, r, SWEEP_START, SWEEP_START + SWEEP), Stroke::new(3.0_f32, WELL())));
    // arco do valor (bipolar começa no centro)
    let bipolar = d.min < 0.0 && d.max > 0.0 && matches!(d.kind, ParamKind::Linear | ParamKind::Steps);
    let a_val = SWEEP_START + SWEEP * n;
    let a_ref = if bipolar { SWEEP_START + SWEEP * to_norm(d, 0.0) } else { SWEEP_START };
    if (a_val - a_ref).abs() > 0.01 {
        p.add(Shape::line(arc_points(c, r, a_ref.min(a_val), a_ref.max(a_val)), Stroke::new(3.0_f32, accent)));
    }
    // corpo do knob: saia escura + tampa
    let cap = r - 6.0;
    p.circle_filled(c, cap + 1.5, WELL());
    p.circle_filled(c, cap, if active { PLATE_HI() } else { Color32::from_rgb(0x34, 0x3D, 0x44) });
    p.circle_stroke(c + vec2(0.0, -0.8), cap - 1.0, Stroke::new(1.0_f32, dim(INK(), 0.08)));
    // ponteiro de latão
    let dir = vec2(a_val.cos(), a_val.sin());
    p.line_segment([c + dir * cap * 0.25, c + dir * (cap - 2.0)], Stroke::new(2.5_f32, BRASS()));

    let text_top = rect.top() + size + 1.0;
    let val = format_value(d, *value);
    p.text(
        pos2(c.x, text_top),
        Align2::CENTER_TOP,
        val,
        FontId::new(13.5, egui::FontFamily::Name("semibold".into())),
        if active { accent } else { INK() },
    );
    p.text(pos2(c.x, text_top + 16.0), Align2::CENTER_TOP, tr(d.name), FontId::proportional(12.5), INK_MUTED());
    resp2.on_hover_text(tr("Arraste ou use a roda do mouse. Shift: ajuste fino. Duplo clique: valor padrão."))
}

/// Knob pequeno para mesas (70 px de largura).
pub fn knob_compact(ui: &mut Ui, d: &ParamDef, value: &mut f32, size: f32, accent: Color32) -> Response {
    knob(ui, egui::Id::NULL, d, value, size.min(33.0), accent)
}

/// Footswitch metálico com LED acima. Devolve a resposta (clicked = alternar).
pub fn footswitch(ui: &mut Ui, on: bool, accent: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 50.0), Sense::click());
    let p = ui.painter();
    let led = pos2(rect.center().x, rect.top() + 6.0);
    if on {
        p.circle_filled(led, 9.0, dim(accent, 0.18));
        p.circle_filled(led, 5.5, dim(accent, 0.35));
        p.circle_filled(led, 3.6, accent);
    } else {
        p.circle_filled(led, 3.6, Color32::from_rgb(0x3A, 0x2C, 0x2A));
    }
    let c = pos2(rect.center().x, rect.bottom() - 17.0);
    let pressed = resp.is_pointer_button_down_on();
    p.circle_filled(c, 15.0, WELL());
    p.circle_filled(c, 13.0, if resp.hovered() { Color32::from_rgb(0x9A, 0xA4, 0xA8) } else { Color32::from_rgb(0x7E, 0x88, 0x8D) });
    p.circle_filled(c, if pressed { 7.5 } else { 9.0 }, Color32::from_rgb(0xB8, 0xC0, 0xC2));
    p.circle_stroke(c, 13.0, Stroke::new(1.0_f32, dim(Color32::BLACK, 0.5)));
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if on { tr("Ligado: clique para desligar") } else { tr("Desligado: clique para ligar") })
}

/// Medidor horizontal de LEDs, de -48 a 0 dBFS.
pub fn led_meter(ui: &mut Ui, db: f32, width: f32) -> Response {
    let segs = 24;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect.expand(2.0), 3.0, WELL());
    let gap = 2.0;
    let w = (rect.width() - gap * (segs - 1) as f32) / segs as f32;
    for i in 0..segs {
        let seg_db = -48.0 + 48.0 * (i as f32 + 1.0) / segs as f32;
        let col = if seg_db > -3.0 {
            SIGNAL()
        } else if seg_db > -12.0 {
            BRASS()
        } else {
            PATINA()
        };
        let lit = db >= seg_db - 48.0 / segs as f32;
        let x = rect.left() + i as f32 * (w + gap);
        let r = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        p.rect_filled(r, 1.5, if lit { col } else { dim(col, 0.12) });
    }
    resp
}

/// Cabo de instrumento entre dois plugues.
pub fn cable(p: &egui::Painter, a: Pos2, b: Pos2) {
    let sag = ((b.x - a.x).abs() * 0.18).clamp(6.0, 22.0);
    let pts = [a, pos2(a.x + (b.x - a.x) * 0.35, a.y + sag), pos2(a.x + (b.x - a.x) * 0.65, b.y + sag), b];
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, Stroke::new(6.0_f32, Color32::from_rgb(0x0A, 0x0C, 0x0E))));
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, Stroke::new(4.0_f32, Color32::from_rgb(0x3E, 0x47, 0x4D))));
    let hi: Vec<Pos2> = pts.iter().map(|q| *q + vec2(0.0, -1.0)).collect();
    p.add(egui::epaint::CubicBezierShape::from_points_stroke([hi[0], hi[1], hi[2], hi[3]], false, Color32::TRANSPARENT, Stroke::new(1.0_f32, dim(INK(), 0.18))));
}

/// Plugue (jack) na lateral de um pedal.
pub fn jack(p: &egui::Painter, at: Pos2) {
    p.circle_filled(at, 5.5, Color32::from_rgb(0x9A, 0xA0, 0xA2));
    p.circle_filled(at, 2.8, WELL());
}

/// Pequeno parafuso decorativo nos cantos das chapas.
pub fn screw(p: &egui::Painter, at: Pos2) {
    p.circle_filled(at, 2.6, dim(Color32::BLACK, 0.35));
    p.circle_filled(at, 2.0, Color32::from_rgb(0x55, 0x5F, 0x66));
    p.line_segment([at + vec2(-1.3, 1.3), at + vec2(1.3, -1.3)], Stroke::new(0.8_f32, dim(Color32::BLACK, 0.6)));
}

/// Chave segmentada para parâmetros de escolha.
pub fn segmented(ui: &mut Ui, options: &[&str], idx: &mut usize, accent: Color32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, o) in options.iter().enumerate() {
            let sel = *idx == i;
            let text = egui::RichText::new(tr(o)).color(if sel { BG() } else { INK() });
            let b = egui::Button::new(text).fill(if sel { accent } else { PLATE() }).stroke(Stroke::new(1.0_f32, PLATE_HI())).corner_radius(0);
            if ui.add(b).clicked() && !sel {
                *idx = i;
                changed = true;
            }
        }
    });
    changed
}

/// Interruptor tipo alavanca para parâmetros liga/desliga.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str, accent: Color32) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let p = ui.painter();
    p.rect_filled(rect, 10.0, if *on { dim(accent, 0.55) } else { WELL() });
    p.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, PLATE_HI()), StrokeKind::Inside);
    let x = if *on { rect.right() - 10.0 } else { rect.left() + 10.0 };
    p.circle_filled(pos2(x, rect.center().y), 7.0, if *on { INK() } else { INK_MUTED() });
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if !label.is_empty() {
        // O rótulo também liga e desliga (alvo de clique maior).
        let l = ui.add(egui::Label::new(tr(label)).sense(Sense::click()));
        if l.clicked() {
            *on = !*on;
            let mut r = resp.clone();
            r.mark_changed();
            return r;
        }
    }
    resp
}

/// Ícones desenhados (as fontes não têm todos os símbolos).
#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Gear,
    Record,
    Stop,
    Play,
    Folder,
    Power,
    Close,
}

pub fn paint_icon(p: &egui::Painter, icon: Icon, c: Pos2, s: f32, col: Color32) {
    let st = Stroke::new((s * 0.12).max(1.4), col);
    match icon {
        Icon::Gear => {
            let r = s * 0.30;
            for k in 0..8 {
                let a = k as f32 * PI / 4.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([c + d * r, c + d * (s * 0.46)], Stroke::new(s * 0.16, col));
            }
            p.circle_filled(c, r + s * 0.04, col);
            p.circle_filled(c, s * 0.14, PANEL());
        }
        Icon::Record => {
            p.circle_filled(c, s * 0.36, col);
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, vec2(s * 0.56, s * 0.56)), s * 0.08, col);
        }
        Icon::Play => {
            let h = s * 0.34;
            p.add(Shape::convex_polygon(vec![c + vec2(-h * 0.8, -h), c + vec2(h * 1.0, 0.0), c + vec2(-h * 0.8, h)], col, Stroke::NONE));
        }
        Icon::Folder => {
            let r = Rect::from_center_size(c + vec2(0.0, s * 0.05), vec2(s * 0.8, s * 0.56));
            p.rect_filled(Rect::from_min_size(r.left_top() - vec2(0.0, s * 0.1), vec2(s * 0.34, s * 0.16)), 1.5, col);
            p.rect_stroke(r, 2.0, st, StrokeKind::Inside);
        }
        Icon::Power => {
            let r = s * 0.34;
            p.add(Shape::line(arc_points(c, r, -PI * 0.5 + 0.7, -PI * 0.5 + 2.0 * PI - 0.7), st));
            p.line_segment([c - vec2(0.0, r * 1.15), c - vec2(0.0, r * 0.25)], st);
        }
        Icon::Close => {
            let w = s * 0.25;
            p.line_segment([c + vec2(-w, -w), c + vec2(w, w)], st);
            p.line_segment([c + vec2(-w, w), c + vec2(w, -w)], st);
        }
    }
}

/// Botão com ícone e texto opcional. `fill` = cor de fundo (None = neutro).
pub fn icon_button(ui: &mut Ui, icon: Icon, text: &str, fill: Option<Color32>, fg: Color32) -> Response {
    let font = FontId::proportional(15.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let icon_w = 18.0;
    let pad = vec2(10.0, 6.0);
    let gap = if text.is_empty() { 0.0 } else { 6.0 };
    let size = vec2(pad.x * 2.0 + icon_w + gap + galley.size().x, (pad.y * 2.0 + 18.0).max(30.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let p = ui.painter();
    let base = fill.unwrap_or(PLATE());
    let bg = if !enabled { dim(base, 0.4) } else if resp.is_pointer_button_down_on() { dim(base, 0.75) } else if resp.hovered() { lighten(base) } else { base };
    p.rect_filled(rect, 6.0, bg);
    if fill.is_none() {
        p.rect_stroke(rect, 6.0, Stroke::new(1.0_f32, if resp.hovered() { dim(PATINA(), 0.6) } else { PLATE_HI() }), StrokeKind::Inside);
    }
    let fg = if enabled { fg } else { dim(fg, 0.45) };
    let ic = pos2(rect.left() + pad.x + icon_w * 0.5, rect.center().y);
    paint_icon(p, icon, ic, 18.0, fg);
    if !text.is_empty() {
        p.galley(pos2(ic.x + icon_w * 0.5 + gap, rect.center().y - galley.size().y * 0.5), galley, fg);
    }
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), 7.0, Stroke::new(1.5_f32, PATINA()), StrokeKind::Outside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn lighten(c: Color32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * 0.12) as u8;
    Color32::from_rgba_unmultiplied(f(c.r()), f(c.g()), f(c.b()), c.a())
}

/// Moldura de cartão com título (usada no painel de baixo e nas configurações).
pub fn card<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL())
        .stroke(Stroke::new(1.0_f32, PLATE()))
        .corner_radius(10)
        .inner_margin(egui::Margin { left: 14, right: 14, top: 8, bottom: 10 })
        .show(ui, |ui| {
            if !title.is_empty() {
                ui.label(egui::RichText::new(tr(title)).font(display(17.0)).color(INK()));
            }
            add(ui)
        })
        .inner
}

/// Rótulo pequeno de grupo ("Entrada", "Saída"...).
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    ui.label(egui::RichText::new(tr(text)).small().color(INK_MUTED()))
}

/// O símbolo do Corrosion (C de palheta), ocupando o quadrado `rect`.
pub fn paint_logo(p: &egui::Painter, rect: egui::Rect, color: Color32) {
    use crate::logo_mesh::{INDICES, VERTS};
    let k = rect.width().min(rect.height()) / 512.0;
    let o = rect.center() - vec2(256.0, 256.0) * k;
    let mut mesh = egui::Mesh::default();
    for v in VERTS {
        mesh.colored_vertex(o + vec2(v[0], v[1]) * k, color);
    }
    mesh.indices.extend_from_slice(&INDICES);
    p.add(egui::Shape::mesh(mesh));
}

/// Quem está usando a roda do mouse, e desde quando.
fn wheel_owner() -> egui::Id {
    egui::Id::new("dono_da_roda")
}
/// Uma rolagem termina quando a roda para por este tempo.
const WHEEL_REST: f64 = 0.35;

/// Giro da roda para o controle sob o ponteiro. Se a rolagem começou na página,
/// passar por cima de um knob não mexe nele.
fn take_wheel(ui: &egui::Ui, id: egui::Id) -> f32 {
    let (dy, now) = ui.input(|i| (i.smooth_scroll_delta.y, i.time));
    if dy == 0.0 {
        return 0.0;
    }
    let owner = ui.data(|m| m.get_temp::<(egui::Id, f64)>(wheel_owner()));
    if owner.is_some_and(|(o, t)| o != id && now - t < WHEEL_REST) {
        return 0.0;
    }
    ui.data_mut(|m| m.insert_temp(wheel_owner(), (id, now)));
    // Gasto aqui: a página não rola junto.
    ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
    dy
}

/// Chamar depois do conteúdo de uma área que rola: o giro que sobrou é dela.
pub fn page_wheel(ui: &egui::Ui) {
    let (dy, now) = ui.input(|i| (i.smooth_scroll_delta.y, i.time));
    if dy != 0.0 {
        ui.data_mut(|m| m.insert_temp(wheel_owner(), (egui::Id::new("pagina"), now)));
    }
}
