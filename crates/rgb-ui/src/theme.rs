//! Custom dark theme for the rgb-master control window.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Stroke, Style, TextStyle, Visuals,
};

/// Brand accent `#5A2378`.
pub const ACCENT: Color32 = Color32::from_rgb(0x5A, 0x23, 0x78);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x7A, 0x3C, 0x9C);
pub const ACCENT_SELECT: Color32 = Color32::from_rgb(0x9A, 0x58, 0xC0);
pub const BG: Color32 = Color32::from_rgb(0x12, 0x10, 0x16);
pub const PANEL: Color32 = Color32::from_rgb(0x1C, 0x18, 0x24);
pub const PANEL_RAISED: Color32 = Color32::from_rgb(0x26, 0x20, 0x30);
pub const BORDER: Color32 = Color32::from_rgb(0x3A, 0x32, 0x48);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xEE, 0xF6);
pub const MUTED: Color32 = Color32::from_rgb(0xB4, 0xAA, 0xC0);
pub const OK: Color32 = Color32::from_rgb(0x7D, 0xD3, 0x8A);
pub const WARN: Color32 = Color32::from_rgb(0xE6, 0xBE, 0x50);
pub const DANGER: Color32 = Color32::from_rgb(0xF0, 0x7A, 0x7A);
pub const PUMP: Color32 = Color32::from_rgb(0xF0, 0xA0, 0x4A);

pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 16.0;
pub const SPACE_XL: f32 = 24.0;

pub const RADIUS: f32 = 10.0;
pub const RADIUS_SM: f32 = 8.0;

pub fn apply(ctx: &egui::Context) {
    ctx.set_style(style());
}

pub fn style() -> Style {
    let mut style = Style {
        visuals: visuals(),
        ..Style::default()
    };
    style.spacing.item_spacing = egui::vec2(SPACE_SM, SPACE_SM);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = egui::Margin::same(SPACE_MD as i8);
    style.spacing.indent = 18.0;
    style.spacing.slider_width = 180.0;
    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(15.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Heading,
            FontId::new(22.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style
}

fn visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT);
    visuals.window_fill = BG;
    visuals.panel_fill = BG;
    visuals.extreme_bg_color = Color32::from_rgb(0x0C, 0x0A, 0x10);
    visuals.faint_bg_color = PANEL;
    visuals.code_bg_color = PANEL_RAISED;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(RADIUS as u8);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS_SM as u8);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(RADIUS_SM as u8);
    visuals.widgets.inactive.bg_fill = PANEL_RAISED;
    visuals.widgets.inactive.weak_bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(RADIUS_SM as u8);
    visuals.widgets.hovered.bg_fill = ACCENT_HOVER;
    visuals.widgets.hovered.weak_bg_fill = ACCENT;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_SELECT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(RADIUS_SM as u8);
    visuals.widgets.active.bg_fill = ACCENT_SELECT;
    visuals.widgets.active.weak_bg_fill = ACCENT_HOVER;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, ACCENT_SELECT);
    visuals.widgets.active.corner_radius = CornerRadius::same(RADIUS_SM as u8);
    visuals.widgets.open.bg_fill = ACCENT;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_SELECT);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);
    visuals.hyperlink_color = ACCENT_SELECT;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = DANGER;
    visuals
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(RADIUS)
        .inner_margin(SPACE_MD)
}

pub fn raised_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL_RAISED)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(RADIUS)
        .inner_margin(SPACE_MD)
}
