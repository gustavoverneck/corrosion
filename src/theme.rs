//! Identidade visual do Corrosion: aço fosco, pátina (azinhavre) e latão.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x1B, 0x20, 0x24); // aço escuro
pub const PANEL: Color32 = Color32::from_rgb(0x22, 0x28, 0x2D);
pub const WELL: Color32 = Color32::from_rgb(0x15, 0x19, 0x1C); // rebaixos (fundo de medidor, trilho)
pub const PLATE: Color32 = Color32::from_rgb(0x2C, 0x34, 0x3A); // chapa do pedal
pub const PLATE_HI: Color32 = Color32::from_rgb(0x3B, 0x45, 0x4C); // borda iluminada da chapa
pub const INK: Color32 = Color32::from_rgb(0xE4, 0xDE, 0xD2); // texto "osso"
pub const INK_MUTED: Color32 = Color32::from_rgb(0x8E, 0x98, 0x9E);
pub const PATINA: Color32 = Color32::from_rgb(0x5D, 0xB7, 0xA4); // acento: azinhavre
pub const BRASS: Color32 = Color32::from_rgb(0xC9, 0xA2, 0x4A); // ponteiros e detalhes
pub const COPPER: Color32 = Color32::from_rgb(0xA7, 0x79, 0x5A); // cobre oxidado
pub const STEEL: Color32 = Color32::from_rgb(0x8F, 0xA3, 0xAE);
pub const SIGNAL: Color32 = Color32::from_rgb(0xE2, 0x55, 0x3F); // clip, erro

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn dim(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "barlow".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/BarlowSemiCondensed-Medium.ttf"))),
    );
    fonts.font_data.insert(
        "barlow-semibold".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/BarlowSemiCondensed-SemiBold.ttf"))),
    );
    fonts.font_data.insert(
        "barlow-bold".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/BarlowSemiCondensed-Bold.ttf"))),
    );
    // As fontes padrão continuam como reserva (símbolos e emoji).
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut prop = vec!["barlow".to_string()];
    prop.extend(fallback.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, prop);
    let mut disp = vec!["barlow-bold".to_string()];
    disp.extend(fallback.iter().cloned());
    fonts.families.insert(FontFamily::Name("display".into()), disp);
    let mut semi = vec!["barlow-semibold".to_string()];
    semi.extend(fallback);
    fonts.families.insert(FontFamily::Name("semibold".into()), semi);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.5)),
            (TextStyle::Body, FontId::proportional(15.0)),
            (TextStyle::Button, FontId::proportional(15.0)),
            (TextStyle::Heading, display(22.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.slider_width = 180.0;

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.extreme_bg_color = WELL;
        v.faint_bg_color = PANEL;
        v.window_stroke = Stroke::new(1.0_f32, PLATE_HI);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.override_text_color = Some(INK);
        v.selection.bg_fill = dim(PATINA, 0.35);
        v.selection.stroke = Stroke::new(1.0_f32, PATINA);
        v.hyperlink_color = PATINA;
        v.warn_fg_color = BRASS;
        v.error_fg_color = SIGNAL;
        let r = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL;
        w.noninteractive.weak_bg_fill = PANEL;
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, PLATE);
        w.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK_MUTED);
        w.noninteractive.corner_radius = r;
        w.inactive.bg_fill = PLATE;
        w.inactive.weak_bg_fill = PLATE;
        w.inactive.bg_stroke = Stroke::new(1.0_f32, PLATE_HI);
        w.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
        w.inactive.corner_radius = r;
        w.hovered.bg_fill = PLATE_HI;
        w.hovered.weak_bg_fill = PLATE_HI;
        w.hovered.bg_stroke = Stroke::new(1.0_f32, dim(PATINA, 0.6));
        w.hovered.fg_stroke = Stroke::new(1.5_f32, INK);
        w.hovered.corner_radius = r;
        w.active.bg_fill = dim(PATINA, 0.45);
        w.active.weak_bg_fill = dim(PATINA, 0.45);
        w.active.bg_stroke = Stroke::new(1.0_f32, PATINA);
        w.active.fg_stroke = Stroke::new(1.5_f32, INK);
        w.active.corner_radius = r;
        w.open.bg_fill = PLATE_HI;
        w.open.weak_bg_fill = PLATE_HI;
        w.open.corner_radius = r;
    });
}
