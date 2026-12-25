//! Dark visual language shared by every widget.
//!
//! Colours follow `docs/DESIGN.md` §9.1: deep charcoal surfaces, an amber
//! accent for primary actions and selection, red for recording, green for
//! live/ready states. All text uses the embedded Noto Sans SC font so Chinese
//! glyphs look identical on every platform.

use std::sync::Arc;

use camera_media::watermark::FONT_DATA;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x0F, 0x12, 0x15);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x1A, 0x1F);
pub const CARD: Color32 = Color32::from_rgb(0x1B, 0x22, 0x29);
pub const CARD_HOVER: Color32 = Color32::from_rgb(0x24, 0x2D, 0x37);
pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x33, 0x3D);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x3D, 0x4A, 0x58);
pub const TEXT: Color32 = Color32::from_rgb(0xE9, 0xEE, 0xF3);
pub const MUTED: Color32 = Color32::from_rgb(0x8E, 0x9B, 0xA8);
pub const FAINT: Color32 = Color32::from_rgb(0x66, 0x73, 0x80);
pub const AMBER: Color32 = Color32::from_rgb(0xF5, 0xA5, 0x24);
pub const DARK_TEXT: Color32 = Color32::from_rgb(0x1A, 0x12, 0x05);
pub const RED: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const RED_LIGHT: Color32 = Color32::from_rgb(0xFC, 0xA5, 0xA5);
pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const INFO: Color32 = Color32::from_rgb(0x7D, 0xD3, 0xFC);
pub const PREVIEW_BG: Color32 = Color32::from_rgb(0x09, 0x0B, 0x0D);

pub const GREEN_BG: Color32 = Color32::from_rgb(0x12, 0x27, 0x1F);
pub const RED_BG: Color32 = Color32::from_rgb(0x2E, 0x16, 0x18);
pub const AMBER_BG: Color32 = Color32::from_rgb(0x2A, 0x21, 0x14);

/// Blends two colours in sRGB space (`t = 0` → `a`, `t = 1` → `b`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

pub fn lighten(color: Color32, amount: f32) -> Color32 {
    mix(color, Color32::from_rgb(0xFF, 0xFF, 0xFF), amount)
}

pub fn darken(color: Color32, amount: f32) -> Color32 {
    mix(color, Color32::from_rgb(0x00, 0x00, 0x00), amount)
}

/// Installs fonts and the dark style on the egui context. Called once when the
/// window is created.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "noto_sans_sc".to_owned(),
        Arc::new(FontData::from_static(FONT_DATA)),
    );
    // Noto Sans SC is the primary face for proportional text (so Chinese
    // always resolves) and the fallback for monospace (digits stay monospaced
    // via the default Latin font).
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "noto_sans_sc".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("noto_sans_sc".to_owned());
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (
            TextStyle::Monospace,
            FontId::new(14.0, FontFamily::Monospace),
        ),
        (
            TextStyle::Button,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size = Vec2::new(36.0, 30.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = false;
    style.visuals = visuals();
    ctx.set_style(style);
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = None;
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    v.extreme_bg_color = BG;
    v.faint_bg_color = Color32::from_rgb(0x12, 0x17, 0x1C);
    v.code_bg_color = CARD;
    v.selection.bg_fill = AMBER;
    v.selection.stroke = Stroke::new(1.0_f32, DARK_TEXT);
    v.hyperlink_color = AMBER;
    v.warn_fg_color = AMBER;
    v.error_fg_color = RED;
    v.slider_trailing_fill = true;
    v.button_frame = true;

    let widget = |bg_fill: Color32,
                  weak_bg_fill: Color32,
                  bg_stroke: Stroke,
                  corner_radius: CornerRadius,
                  fg_stroke: Stroke| egui::style::WidgetVisuals {
        bg_fill,
        weak_bg_fill,
        bg_stroke,
        corner_radius,
        fg_stroke,
        expansion: 0.0,
    };
    let r8 = CornerRadius::same(8);
    v.widgets.noninteractive = widget(
        PANEL,
        PANEL,
        Stroke::new(1.0_f32, BORDER),
        CornerRadius::same(6),
        Stroke::new(1.0_f32, TEXT),
    );
    v.widgets.inactive = widget(
        Color32::from_rgb(0x2A, 0x33, 0x3D),
        CARD,
        Stroke::new(1.0_f32, BORDER),
        r8,
        Stroke::new(1.0_f32, TEXT),
    );
    v.widgets.hovered = widget(
        Color32::from_rgb(0x33, 0x3F, 0x4C),
        CARD_HOVER,
        Stroke::new(1.0_f32, BORDER_STRONG),
        r8,
        Stroke::new(1.5_f32, Color32::WHITE),
    );
    v.widgets.active = widget(
        Color32::from_rgb(0x3B, 0x48, 0x57),
        Color32::from_rgb(0x2C, 0x37, 0x43),
        Stroke::new(1.0_f32, AMBER),
        r8,
        Stroke::new(1.5_f32, Color32::WHITE),
    );
    v.widgets.open = widget(
        CARD,
        CARD,
        Stroke::new(1.0_f32, BORDER_STRONG),
        r8,
        Stroke::new(1.0_f32, TEXT),
    );
    v
}
