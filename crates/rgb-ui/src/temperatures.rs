//! Monitoring-only temperature tab.

use crate::cooling::CoolingView;
use crate::theme::{self, MUTED, TEXT};
use crate::widgets::{self, temp_chip};
use eframe::egui::{self, Color32, Pos2, RichText, Sense, Stroke, Vec2};
use rgb_coolercontrol::{SessionPhase, TempLive};
use std::collections::BTreeMap;

pub fn draw_temperatures(
    ui: &mut egui::Ui,
    cooling: &CoolingView,
    lianli: &crate::lianli::LianLiView,
) {
    widgets::section_title(ui, "Temperatures");
    widgets::muted(ui, "Monitoring only. Fan controls stay on the Fans tab.");
    ui.add_space(theme::SPACE_SM);

    if let Some(liquid) = lianli.snapshot.liquid_c {
        temp_chip(
            ui,
            "AIO liquid",
            &format!("{liquid:.1} °C"),
            "Galahad II Vision coolant from lianli-daemon",
        );
        ui.add_space(theme::SPACE_SM);
    }

    match &cooling.phase {
        SessionPhase::Unavailable { reason } => {
            ui.colored_label(theme::WARN, reason);
            return;
        }
        SessionPhase::NeedsPassword { .. } => {
            widgets::muted(ui, "Connect CoolerControl on the Fans tab to read sensors.");
            return;
        }
        SessionPhase::Ready => {}
    }

    let Some(snapshot) = &cooling.snapshot else {
        ui.label("Waiting for CoolerControl status…");
        return;
    };
    if snapshot.temps.is_empty() {
        widgets::muted(ui, "No temperatures reported.");
        return;
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (kind, temp) in crate::cooling::featured_temps(&snapshot.temps) {
                    let title = match kind {
                        crate::cooling::FeaturedTemp::Cpu => "CPU",
                        crate::cooling::FeaturedTemp::Gpu => "GPU",
                        crate::cooling::FeaturedTemp::Liquid => "AIO liquid",
                        crate::cooling::FeaturedTemp::Board => "Motherboard",
                    };
                    temp_chip(
                        ui,
                        title,
                        &format!("{:.1} °C", temp.temp),
                        &format!("{} · {}", temp.label, temp.device_name),
                    );
                }
            });
            ui.add_space(theme::SPACE_MD);

            let mut groups: BTreeMap<String, Vec<&TempLive>> = BTreeMap::new();
            for temp in &snapshot.temps {
                groups
                    .entry(temp.device_name.clone())
                    .or_default()
                    .push(temp);
            }
            for (device, temps) in groups {
                theme::panel_frame().show(ui, |ui| {
                    widgets::section_title(ui, &device);
                    let width = ui.available_width();
                    let cols = if width < 520.0 {
                        1
                    } else if width < 860.0 {
                        2
                    } else {
                        3
                    };
                    egui::Grid::new(format!("temps-{device}"))
                        .num_columns(cols)
                        .spacing([12.0, 8.0])
                        .min_col_width((width / cols as f32) - 16.0)
                        .show(ui, |ui| {
                            for (idx, temp) in temps.iter().enumerate() {
                                draw_sensor_cell(ui, cooling, temp);
                                if (idx + 1) % cols == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                });
                ui.add_space(theme::SPACE_SM);
            }
        });
}

fn draw_sensor_cell(ui: &mut egui::Ui, cooling: &CoolingView, temp: &TempLive) {
    theme::raised_frame()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(160.0);
            ui.vertical(|ui| {
                widgets::nowrap_label(
                    ui,
                    RichText::new(widgets::truncate_label(&temp.label, 28))
                        .strong()
                        .color(TEXT),
                )
                .on_hover_text(&temp.label);
                ui.label(format!("{:.1} °C", temp.temp));
                ui.label(RichText::new(&temp.device_name).color(MUTED).small());
                let key = format!("{}/{}", temp.device_uid, temp.name);
                if let Some(history) = cooling.temp_history.get(&key) {
                    sparkline(ui, history);
                }
            });
        });
}

fn sparkline(ui: &mut egui::Ui, values: &[f64]) {
    let (response, painter) = ui.allocate_painter(
        Vec2::new(ui.available_width().max(80.0), 22.0),
        Sense::hover(),
    );
    let rect = response.rect;
    painter.rect_filled(rect, 3.0, Color32::from_rgb(0x10, 0x0E, 0x14));
    if values.len() < 2 {
        return;
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).max(1.0);
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(idx, value)| {
            let x = rect.left() + rect.width() * (idx as f32 / (values.len() - 1) as f32);
            let y = rect.bottom() - (((*value - min) / span) as f32) * (rect.height() - 4.0) - 2.0;
            Pos2::new(x, y)
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        Stroke::new(1.5_f32, theme::ACCENT_HOVER),
    ));
}
