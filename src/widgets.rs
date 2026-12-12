//! Widgets desenhados à mão: knob giratório, footswitch com LED, medidor de LEDs.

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
                0 => "afinação normal".into(),
                1 | -1 => format!("{n:+} semitom"),
                _ => format!("{n:+} semitons"),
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
    let width = if size < 50.0 { 78.0 } else { size.max(84.0) };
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
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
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
    p.add(Shape::line(arc_points(c, r, SWEEP_START, SWEEP_START + SWEEP), Stroke::new(3.0_f32, WELL)));
    // arco do valor (bipolar começa no centro)
    let bipolar = d.min < 0.0 && d.max > 0.0 && matches!(d.kind, ParamKind::Linear | ParamKind::Steps);
    let a_val = SWEEP_START + SWEEP * n;
    let a_ref = if bipolar { SWEEP_START + SWEEP * to_norm(d, 0.0) } else { SWEEP_START };
    if (a_val - a_ref).abs() > 0.01 {
        p.add(Shape::line(arc_points(c, r, a_ref.min(a_val), a_ref.max(a_val)), Stroke::new(3.0_f32, accent)));
    }
    // corpo do knob: saia escura + tampa
    let cap = r - 6.0;
    p.circle_filled(c, cap + 1.5, WELL);
    p.circle_filled(c, cap, if active { PLATE_HI } else { Color32::from_rgb(0x34, 0x3D, 0x44) });
    p.circle_stroke(c + vec2(0.0, -0.8), cap - 1.0, Stroke::new(1.0_f32, dim(INK, 0.08)));
    // ponteiro de latão
    let dir = vec2(a_val.cos(), a_val.sin());
    p.line_segment([c + dir * cap * 0.25, c + dir * (cap - 2.0)], Stroke::new(2.5_f32, BRASS));

    let text_top = rect.top() + size + 1.0;
    let val = format_value(d, *value);
    p.text(
        pos2(c.x, text_top),
        Align2::CENTER_TOP,
        val,
        FontId::new(13.5, egui::FontFamily::Name("semibold".into())),
        if active { accent } else { INK },
    );
    p.text(pos2(c.x, text_top + 16.0), Align2::CENTER_TOP, d.name, FontId::proportional(12.5), INK_MUTED);
    resp2.on_hover_text("Arraste ou use a roda · Shift: ajuste fino · duplo clique: valor padrão")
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
    p.circle_filled(c, 15.0, WELL);
    p.circle_filled(c, 13.0, if resp.hovered() { Color32::from_rgb(0x9A, 0xA4, 0xA8) } else { Color32::from_rgb(0x7E, 0x88, 0x8D) });
    p.circle_filled(c, if pressed { 7.5 } else { 9.0 }, Color32::from_rgb(0xB8, 0xC0, 0xC2));
    p.circle_stroke(c, 13.0, Stroke::new(1.0_f32, dim(Color32::BLACK, 0.5)));
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if on { "Ligado: clique para desligar" } else { "Desligado: clique para ligar" })
}

/// Medidor horizontal de LEDs, de -48 a 0 dBFS.
pub fn led_meter(ui: &mut Ui, db: f32, width: f32) -> Response {
    let segs = 24;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect.expand(2.0), 3.0, WELL);
    let gap = 2.0;
    let w = (rect.width() - gap * (segs - 1) as f32) / segs as f32;
    for i in 0..segs {
        let seg_db = -48.0 + 48.0 * (i as f32 + 1.0) / segs as f32;
        let col = if seg_db > -3.0 {
            SIGNAL
        } else if seg_db > -12.0 {
            BRASS
        } else {
            PATINA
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
    p.add(egui::epaint::CubicBezierShape::from_points_stroke([hi[0], hi[1], hi[2], hi[3]], false, Color32::TRANSPARENT, Stroke::new(1.0_f32, dim(INK, 0.18))));
}

/// Plugue (jack) na lateral de um pedal.
pub fn jack(p: &egui::Painter, at: Pos2) {
    p.circle_filled(at, 5.5, Color32::from_rgb(0x9A, 0xA0, 0xA2));
    p.circle_filled(at, 2.8, WELL);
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
            let text = egui::RichText::new(*o).color(if sel { BG } else { INK });
            let b = egui::Button::new(text).fill(if sel { accent } else { PLATE }).stroke(Stroke::new(1.0_f32, PLATE_HI)).corner_radius(0);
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
    p.rect_filled(rect, 10.0, if *on { dim(accent, 0.55) } else { WELL });
    p.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, PLATE_HI), StrokeKind::Inside);
    let x = if *on { rect.right() - 10.0 } else { rect.left() + 10.0 };
    p.circle_filled(pos2(x, rect.center().y), 7.0, if *on { INK } else { INK_MUTED });
    ui.label(label);
    resp
}
