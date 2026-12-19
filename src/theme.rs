//! Identidade visual do Corrosion: fontes e temas de cor (Ferrugem, Cobalto,
//! Grafite, Óxido e o Azinhavre original).

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Uma paleta completa. Os nomes dos papéis vêm da primeira identidade do
/// Corrosion (aço, pátina, latão); cada tema escolhe as suas cores para eles.
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    /// Rebaixos: fundo de medidor, trilho.
    pub well: Color32,
    /// Chapa do pedal.
    pub plate: Color32,
    /// Borda iluminada da chapa.
    pub plate_hi: Color32,
    pub ink: Color32,
    pub ink_muted: Color32,
    /// Acento principal.
    pub accent: Color32,
    /// Acento de apoio: ponteiros, detalhes, avisos.
    pub accent2: Color32,
    pub copper: Color32,
    pub steel: Color32,
    /// Clip, erro, gravação.
    pub signal: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const THEMES: [Palette; 5] = [
    Palette {
        id: "ferrugem", name: "Ferrugem", dark: true,
        bg: rgb(0x17181A), panel: rgb(0x202226), well: rgb(0x111214), plate: rgb(0x2A2D32), plate_hi: rgb(0x3A3E45),
        ink: rgb(0xF1ECE4), ink_muted: rgb(0xA3A6AD), accent: rgb(0xE8692E), accent2: rgb(0xF2B33D),
        copper: rgb(0xC98B62), steel: rgb(0x9AA3AE), signal: rgb(0xFF5252),
    },
    Palette {
        id: "cobalto", name: "Cobalto", dark: true,
        bg: rgb(0x0F1626), panel: rgb(0x162036), well: rgb(0x0A1020), plate: rgb(0x1E2A44), plate_hi: rgb(0x2C3A5A),
        ink: rgb(0xE8ECF4), ink_muted: rgb(0x9AA6BF), accent: rgb(0x5B8CFF), accent2: rgb(0xFFB547),
        copper: rgb(0xC9906B), steel: rgb(0x8FA3C4), signal: rgb(0xFF5A5F),
    },
    Palette {
        id: "grafite", name: "Grafite", dark: true,
        bg: rgb(0x1B1C1E), panel: rgb(0x242528), well: rgb(0x141516), plate: rgb(0x2E3033), plate_hi: rgb(0x404247),
        ink: rgb(0xEDEDEB), ink_muted: rgb(0xA2A4A8), accent: rgb(0xEDEDEB), accent2: rgb(0xFF5A36),
        copper: rgb(0xB0A79C), steel: rgb(0x9EA4AA), signal: rgb(0xFF4D3D),
    },
    Palette {
        id: "oxido", name: "Óxido", dark: false,
        bg: rgb(0xEFE9DF), panel: rgb(0xE5DDD0), well: rgb(0xD9D0C1), plate: rgb(0xF7F3EC), plate_hi: rgb(0xCFC5B5),
        ink: rgb(0x1F1A16), ink_muted: rgb(0x5F574F), accent: rgb(0xB23A1E), accent2: rgb(0x2F5D50),
        copper: rgb(0x9A6A44), steel: rgb(0x5E6B73), signal: rgb(0xC62828),
    },
    Palette {
        id: "azinhavre", name: "Azinhavre", dark: true,
        bg: rgb(0x1B2024), panel: rgb(0x22282D), well: rgb(0x15191C), plate: rgb(0x2C343A), plate_hi: rgb(0x3B454C),
        ink: rgb(0xE4DED2), ink_muted: rgb(0x8E989E), accent: rgb(0x5DB7A4), accent2: rgb(0xC9A24A),
        copper: rgb(0xA7795A), steel: rgb(0x8FA3AE), signal: rgb(0xE2553F),
    },
];

pub const DEFAULT_THEME: &str = "ferrugem";

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Tema ativo.
pub fn current() -> &'static Palette {
    &THEMES[CURRENT.load(Ordering::Relaxed).min(THEMES.len() - 1)]
}

/// Troca o tema (pelo id; um id desconhecido volta para o padrão) e
/// reaplica as cores do egui.
pub fn set(ctx: &egui::Context, id: &str) {
    let i = THEMES.iter().position(|t| t.id == id).unwrap_or(0);
    CURRENT.store(i, Ordering::Relaxed);
    apply_visuals(ctx);
}

// Os papéis continuam com os nomes de sempre, agora lidos do tema ativo.
#[allow(non_snake_case)]
mod roles {
    use super::*;
    pub fn BG() -> Color32 { current().bg }
    pub fn PANEL() -> Color32 { current().panel }
    pub fn WELL() -> Color32 { current().well }
    pub fn PLATE() -> Color32 { current().plate }
    pub fn PLATE_HI() -> Color32 { current().plate_hi }
    pub fn INK() -> Color32 { current().ink }
    pub fn INK_MUTED() -> Color32 { current().ink_muted }
    /// Acento principal (o nome vem do azinhavre do primeiro tema).
    pub fn PATINA() -> Color32 { current().accent }
    /// Acento de apoio (o nome vem do latão do primeiro tema).
    pub fn BRASS() -> Color32 { current().accent2 }
    pub fn COPPER() -> Color32 { current().copper }
    pub fn STEEL() -> Color32 { current().steel }
    pub fn SIGNAL() -> Color32 { current().signal }
}
pub use roles::*;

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
    apply_visuals(ctx);
}

/// Aplica as cores do tema ativo ao egui.
pub fn apply_visuals(ctx: &egui::Context) {
    let t = current();
    ctx.set_theme(if t.dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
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
        *v = if t.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = BG();
        v.window_fill = PANEL();
        v.extreme_bg_color = WELL();
        v.faint_bg_color = PANEL();
        v.window_stroke = Stroke::new(1.0_f32, PLATE_HI());
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.override_text_color = Some(INK());
        v.selection.bg_fill = dim(PATINA(), 0.35);
        v.selection.stroke = Stroke::new(1.0_f32, PATINA());
        v.hyperlink_color = PATINA();
        v.warn_fg_color = BRASS();
        v.error_fg_color = SIGNAL();
        let r = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL();
        w.noninteractive.weak_bg_fill = PANEL();
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, PLATE());
        w.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK_MUTED());
        w.noninteractive.corner_radius = r;
        w.inactive.bg_fill = PLATE();
        w.inactive.weak_bg_fill = PLATE();
        w.inactive.bg_stroke = Stroke::new(1.0_f32, PLATE_HI());
        w.inactive.fg_stroke = Stroke::new(1.0_f32, INK());
        w.inactive.corner_radius = r;
        w.hovered.bg_fill = PLATE_HI();
        w.hovered.weak_bg_fill = PLATE_HI();
        w.hovered.bg_stroke = Stroke::new(1.0_f32, dim(PATINA(), 0.6));
        w.hovered.fg_stroke = Stroke::new(1.5_f32, INK());
        w.hovered.corner_radius = r;
        w.active.bg_fill = dim(PATINA(), 0.45);
        w.active.weak_bg_fill = dim(PATINA(), 0.45);
        w.active.bg_stroke = Stroke::new(1.0_f32, PATINA());
        w.active.fg_stroke = Stroke::new(1.5_f32, INK());
        w.active.corner_radius = r;
        w.open.bg_fill = PLATE_HI();
        w.open.weak_bg_fill = PLATE_HI();
        w.open.corner_radius = r;
    });
}
