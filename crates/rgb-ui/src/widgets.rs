//! Shared controls: nav, cards, gauges, swatches, and hex fields.

use crate::model::UiModel;
use crate::theme::{
    self, ACCENT, ACCENT_HOVER, ACCENT_SELECT, BORDER, MUTED, PANEL, PANEL_RAISED, TEXT,
};
use eframe::egui::{self, Color32, Pos2, RichText, Sense, Stroke, Vec2};
use rgb_core::color::Rgb;

pub fn rgb_to_color32(color: Rgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

pub fn color32_to_rgb(color: Color32) -> Rgb {
    Rgb::new(color.r(), color.g(), color.b())
}

pub fn nav_button(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let fill = if selected {
        ACCENT_SELECT
    } else {
        PANEL_RAISED
    };
    let stroke = if selected {
        Stroke::new(1.5_f32, ACCENT_SELECT)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    let width = if ui.available_width() < 820.0 {
        112.0
    } else {
        148.0
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(18.0).strong().color(TEXT))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(theme::RADIUS_SM)
            .min_size(egui::vec2(width, 40.0)),
    )
    .clicked()
}

pub fn status_chip(ui: &mut egui::Ui, label: &str, up: bool) {
    let color = if up { theme::OK } else { theme::DANGER };
    let text = if up {
        format!("{label} up")
    } else {
        format!("{label} down")
    };
    theme::raised_frame()
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).strong());
        });
}

pub fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(18.0).strong().color(TEXT));
}

pub fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(MUTED));
}

pub fn truncate_label(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn nowrap_label(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(
        egui::Label::new(text)
            .wrap_mode(egui::TextWrapMode::Extend)
            .selectable(false),
    )
}

pub fn temp_chip(ui: &mut egui::Ui, title: &str, value: &str, tooltip: &str) {
    theme::raised_frame()
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                nowrap_label(ui, RichText::new(truncate_label(title, 22)).strong())
                    .on_hover_text(tooltip);
                nowrap_label(ui, value);
            });
        });
}

pub fn led_strip(ui: &mut egui::Ui, colors: &[Rgb], height: f32) {
    let width = ui.available_width().max(48.0);
    let (response, painter) = ui.allocate_painter(Vec2::new(width, height), Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, theme::RADIUS_SM, Color32::from_rgb(0x0C, 0x0A, 0x10));
    if colors.is_empty() {
        return;
    }
    let count = colors.len().min(32);
    let gap = 2.0;
    let led_w = ((rect.width() - gap * (count as f32 + 1.0)) / count as f32).max(3.0);
    for (idx, color) in colors.iter().take(count).enumerate() {
        let x = rect.left() + gap + idx as f32 * (led_w + gap);
        let led = egui::Rect::from_min_size(
            Pos2::new(x, rect.top() + 3.0),
            Vec2::new(led_w, rect.height() - 6.0),
        );
        painter.rect_filled(led, 3.0, rgb_to_color32(*color));
    }
}

pub fn swatch_row(ui: &mut egui::Ui, colors: &[Rgb]) {
    ui.horizontal(|ui| {
        for color in colors.iter().take(8) {
            let (response, painter) = ui.allocate_painter(Vec2::splat(16.0), Sense::hover());
            painter.rect_filled(response.rect, 4.0, rgb_to_color32(*color));
            painter.rect_stroke(
                response.rect,
                4.0,
                Stroke::new(1.0_f32, BORDER),
                egui::StrokeKind::Inside,
            );
        }
    });
}

pub fn rpm_gauge(ui: &mut egui::Ui, rpm: Option<u32>, max_rpm: u32) {
    let size = Vec2::splat(78.0);
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let rect = response.rect;
    let center = rect.center();
    let radius = 30.0;
    let start = std::f32::consts::PI * 0.75;
    let sweep = std::f32::consts::PI * 1.5;
    paint_arc(
        &painter,
        center,
        radius,
        start,
        start + sweep,
        Stroke::new(6.0_f32, PANEL_RAISED),
    );
    let value = rpm.unwrap_or(0) as f32;
    let frac = (value / max_rpm.max(1) as f32).clamp(0.0, 1.0);
    if frac > 0.0 {
        paint_arc(
            &painter,
            center,
            radius,
            start,
            start + sweep * frac,
            Stroke::new(6.0_f32, ACCENT_HOVER),
        );
    }
    let label = rpm
        .map(|value| value.to_string())
        .unwrap_or_else(|| "—".into());
    painter.text(
        center + egui::vec2(0.0, -2.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(14.0),
        TEXT,
    );
    painter.text(
        center + egui::vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        "RPM",
        egui::FontId::proportional(10.0),
        MUTED,
    );
}

fn paint_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start: f32,
    end: f32,
    stroke: Stroke,
) {
    let steps = 28;
    let mut points = Vec::with_capacity(steps + 1);
    for idx in 0..=steps {
        let t = start + (end - start) * (idx as f32 / steps as f32);
        points.push(Pos2::new(
            center.x + radius * t.cos(),
            center.y + radius * t.sin(),
        ));
    }
    painter.add(egui::Shape::line(points, stroke));
}

pub fn duty_bar(ui: &mut egui::Ui, duty: Option<f64>) {
    let width = ui.available_width().max(80.0);
    let (response, painter) = ui.allocate_painter(Vec2::new(width, 10.0), Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, PANEL);
    if let Some(duty) = duty {
        let fill = egui::Rect::from_min_size(
            rect.min,
            Vec2::new(
                rect.width() * (duty as f32 / 100.0).clamp(0.0, 1.0),
                rect.height(),
            ),
        );
        painter.rect_filled(fill, 4.0, ACCENT);
    }
}

pub fn hex_color_field(
    ui: &mut egui::Ui,
    model: &mut UiModel,
    key: &str,
    current: Rgb,
) -> Option<Rgb> {
    let draft = model
        .hex_drafts
        .entry(key.to_string())
        .or_insert_with(|| current.to_hex());
    if !ui.memory(|mem| mem.has_focus(ui.id().with(key)))
        && draft != &current.to_hex()
        && model.hex_invalid.get(key) != Some(&true)
    {
        *draft = current.to_hex();
    }
    let mut text = draft.clone();
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .desired_width(78.0)
            .hint_text("#RRGGBB")
            .id(ui.id().with(key)),
    );
    let mut applied = None;
    if response.changed() {
        model.hex_drafts.insert(key.to_string(), text.clone());
        match Rgb::from_hex(&text) {
            Ok(_) => {
                model.hex_invalid.insert(key.to_string(), false);
            }
            Err(_) => {
                model.hex_invalid.insert(key.to_string(), true);
            }
        }
    }
    if response.lost_focus()
        || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
    {
        match Rgb::from_hex(&text) {
            Ok(rgb) => {
                model.hex_invalid.insert(key.to_string(), false);
                model.hex_drafts.insert(key.to_string(), rgb.to_hex());
                if rgb != current {
                    applied = Some(rgb);
                }
            }
            Err(_) => {
                model.hex_invalid.insert(key.to_string(), true);
            }
        }
    }
    if model.hex_invalid.get(key) == Some(&true) {
        ui.colored_label(theme::DANGER, "invalid hex");
    }
    applied
}

pub fn card_frame(selected: bool) -> egui::Frame {
    let stroke = if selected {
        Stroke::new(2.0_f32, ACCENT_SELECT)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    egui::Frame::new()
        .fill(if selected { PANEL_RAISED } else { PANEL })
        .stroke(stroke)
        .corner_radius(theme::RADIUS)
        .inner_margin(theme::SPACE_MD)
}
