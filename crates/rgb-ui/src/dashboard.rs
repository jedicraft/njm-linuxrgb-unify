//! Home summary: lighting, fans, temperatures, and backend health.

use crate::cooling::{is_pump, key_temp, CoolingView};
use crate::model::UiModel;
use crate::theme::{self, MUTED, TEXT};
use crate::widgets::{self, led_strip, rgb_to_color32, status_chip};
use eframe::egui::{self, RichText};
use rgb_coolercontrol::SessionPhase;
use rgb_core::color::Rgb;

pub fn draw_dashboard(ui: &mut egui::Ui, model: &UiModel, cooling: &CoolingView) {
    widgets::section_title(ui, "Dashboard");
    widgets::muted(ui, "Lighting, cooling, and backend health at a glance.");
    ui.add_space(theme::SPACE_SM);

    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "Backends");
        ui.horizontal_wrapped(|ui| {
            status_chip(ui, "rgb-masterd", model.connected);
            let openrgb = backend_up(model, "openrgb");
            let lianli = backend_up(model, "lianli");
            let g512 = backend_up(model, "g512");
            status_chip(ui, "openrgb", openrgb);
            status_chip(ui, "lianli", lianli);
            status_chip(ui, "g512", g512);
            status_chip(
                ui,
                "CoolerControl",
                matches!(cooling.phase, SessionPhase::Ready),
            );
        });
        if let Some(profile) = &model.active_profile {
            ui.label(format!("Active profile: {profile}"));
        }
        ui.label(format!(
            "Brightness {}% · lighting {}",
            model.brightness,
            if model.lighting_on { "on" } else { "off" }
        ));
    });

    ui.add_space(theme::SPACE_MD);
    ui.columns(2, |columns| {
        theme::panel_frame().show(&mut columns[0], |ui| {
            widgets::section_title(ui, "Lighting");
            if model.devices.is_empty() {
                widgets::muted(ui, "No lighting devices discovered.");
            }
            for device in &model.devices {
                ui.horizontal(|ui| {
                    let (response, painter) =
                        ui.allocate_painter(egui::vec2(18.0, 18.0), egui::Sense::hover());
                    painter.rect_filled(response.rect, 4.0, rgb_to_color32(device.color));
                    ui.label(RichText::new(&device.device.name).strong());
                    ui.label(RichText::new(&device.mode).color(MUTED));
                });
                let colors = device_colors(device);
                led_strip(ui, &colors, 14.0);
                ui.add_space(theme::SPACE_XS);
            }
        });

        theme::panel_frame().show(&mut columns[1], |ui| {
            widgets::section_title(ui, "Cooling");
            match &cooling.phase {
                SessionPhase::Ready => {
                    if let Some(snapshot) = &cooling.snapshot {
                        ui.horizontal_wrapped(|ui| {
                            key_temp_chip(ui, "CPU", key_temp(&snapshot.temps, &["cpu", "tctl"]));
                            key_temp_chip(ui, "GPU", key_temp(&snapshot.temps, &["gpu"]));
                            key_temp_chip(
                                ui,
                                "AIO liquid",
                                key_temp(&snapshot.temps, &["liquid", "coolant", "water"]),
                            );
                        });
                        ui.add_space(theme::SPACE_SM);
                        if snapshot.channels.is_empty() {
                            widgets::muted(ui, "No fan channels reported.");
                        }
                        for channel in &snapshot.channels {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&channel.label).strong().color(TEXT));
                                if is_pump(channel) {
                                    ui.label(RichText::new("PUMP").color(theme::PUMP).strong());
                                }
                                ui.label(format!(
                                    "{}  {}",
                                    channel
                                        .rpm
                                        .map(|rpm| format!("{rpm} RPM"))
                                        .unwrap_or_else(|| "— RPM".into()),
                                    channel
                                        .duty
                                        .map(|duty| format!("{duty:.0}%"))
                                        .unwrap_or_else(|| "—".into())
                                ));
                            });
                        }
                    } else {
                        widgets::muted(ui, "Waiting for CoolerControl status…");
                    }
                }
                SessionPhase::NeedsPassword { .. } => {
                    widgets::muted(ui, "CoolerControl needs the password on the Cooling tab.");
                }
                SessionPhase::Unavailable { reason } => {
                    ui.colored_label(theme::WARN, reason);
                }
            }
        });
    });
}

fn backend_up(model: &UiModel, name: &str) -> bool {
    model
        .backends
        .iter()
        .find(|backend| backend.name.eq_ignore_ascii_case(name))
        .map(|backend| backend.available)
        .unwrap_or(false)
}

fn device_colors(device: &crate::model::DeviceView) -> Vec<Rgb> {
    let mut colors: Vec<Rgb> = device
        .device
        .zones
        .iter()
        .filter_map(|zone| zone.color)
        .collect();
    if colors.is_empty() {
        colors.push(device.color);
    }
    colors
}

fn key_temp_chip(ui: &mut egui::Ui, label: &str, temp: Option<&rgb_coolercontrol::TempLive>) {
    theme::raised_frame()
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(label).strong());
            ui.label(
                temp.map(|temp| format!("{:.1} °C", temp.temp))
                    .unwrap_or_else(|| "—".into()),
            );
        });
}
