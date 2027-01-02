//! Home summary: lighting, fans, temperatures, and backend health.

use crate::cooling::{featured_temps, is_pump, CoolingView, FeaturedTemp};
use crate::model::UiModel;
use crate::theme::{self, MUTED, TEXT};
use crate::widgets::{self, led_strip, rgb_to_color32, status_chip};
use eframe::egui::{self, RichText};
use rgb_coolercontrol::SessionPhase;
use rgb_core::color::Rgb;

pub fn draw_dashboard(
    ui: &mut egui::Ui,
    model: &UiModel,
    cooling: &CoolingView,
    lianli: &crate::lianli::LianLiView,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::section_title(ui, "Dashboard");
            widgets::muted(ui, "Lighting, cooling, and backend health at a glance.");
            ui.add_space(theme::SPACE_SM);

            theme::panel_frame().show(ui, |ui| {
                widgets::section_title(ui, "Backends");
                ui.horizontal_wrapped(|ui| {
                    status_chip(ui, "rgb-masterd", model.connected);
                    status_chip(ui, "openrgb", backend_up(model, "openrgb"));
                    status_chip(ui, "lianli", backend_up(model, "lianli"));
                    status_chip(ui, "g512", backend_up(model, "g512"));
                    status_chip(
                        ui,
                        "CoolerControl",
                        matches!(cooling.phase, SessionPhase::Ready),
                    );
                });
                if let Some(reason) = model.backends.iter().find_map(|backend| {
                    if backend.name.eq_ignore_ascii_case("openrgb") && !backend.available {
                        backend.reason.as_deref()
                    } else {
                        None
                    }
                }) {
                    ui.label(RichText::new(reason).color(MUTED));
                }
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
            let stacked = ui.available_width() < 1100.0;
            if stacked {
                draw_lighting_summary(ui, model);
                ui.add_space(theme::SPACE_MD);
                draw_cooling_summary(ui, cooling, lianli);
            } else {
                ui.columns(2, |columns| {
                    draw_lighting_summary(&mut columns[0], model);
                    draw_cooling_summary(&mut columns[1], cooling, lianli);
                });
            }
            ui.add_space(theme::SPACE_MD);
            draw_aio_summary(ui, lianli);
        });
}

fn draw_lighting_summary(ui: &mut egui::Ui, model: &UiModel) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "Lighting");
        if model.devices.is_empty() {
            widgets::muted(ui, "No lighting devices discovered.");
        }
        for device in &model.devices {
            ui.horizontal(|ui| {
                let (response, painter) =
                    ui.allocate_painter(egui::vec2(18.0, 18.0), egui::Sense::hover());
                painter.rect_filled(response.rect, 4.0, rgb_to_color32(device.color));
                widgets::nowrap_label(
                    ui,
                    RichText::new(widgets::truncate_label(&device.device.name, 28)).strong(),
                )
                .on_hover_text(&device.device.name);
                widgets::nowrap_label(ui, RichText::new(&device.mode).color(MUTED));
            });
            let colors = device_colors(device);
            led_strip(ui, &colors, 14.0);
            ui.add_space(theme::SPACE_XS);
        }
    });
}

fn draw_cooling_summary(
    ui: &mut egui::Ui,
    cooling: &CoolingView,
    lianli: &crate::lianli::LianLiView,
) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "Fans");
        match &cooling.phase {
            SessionPhase::Ready => {
                if let Some(snapshot) = &cooling.snapshot {
                    ui.horizontal_wrapped(|ui| {
                        for (kind, temp) in featured_temps(&snapshot.temps) {
                            let title = match kind {
                                FeaturedTemp::Cpu => "CPU",
                                FeaturedTemp::Gpu => "GPU",
                                FeaturedTemp::Liquid => "AIO liquid",
                                FeaturedTemp::Board => "Motherboard",
                            };
                            widgets::temp_chip(
                                ui,
                                title,
                                &format!("{:.1} °C", temp.temp),
                                &format!("{} · {:.1} °C", temp.label, temp.temp),
                            );
                        }
                        if featured_temps(&snapshot.temps)
                            .iter()
                            .all(|(kind, _)| *kind != FeaturedTemp::Liquid)
                        {
                            if let Some(liquid) = lianli.snapshot.liquid_c {
                                widgets::temp_chip(
                                    ui,
                                    "AIO liquid",
                                    &format!("{liquid:.1} °C"),
                                    "Galahad II Vision coolant",
                                );
                            }
                        }
                    });
                    ui.add_space(theme::SPACE_SM);
                    if snapshot.channels.is_empty() {
                        widgets::muted(ui, "No fan channels reported.");
                    }
                    draw_aio_compare(ui, snapshot, lianli);
                    for channel in &snapshot.channels {
                        ui.horizontal(|ui| {
                            widgets::nowrap_label(
                                ui,
                                RichText::new(widgets::truncate_label(&channel.label, 22))
                                    .strong()
                                    .color(TEXT),
                            )
                            .on_hover_text(&channel.label);
                            if is_pump(channel) {
                                widgets::nowrap_label(
                                    ui,
                                    RichText::new("PUMP").color(theme::PUMP).strong(),
                                );
                            }
                            widgets::nowrap_label(
                                ui,
                                format!(
                                    "{}  {}",
                                    channel
                                        .rpm
                                        .map(|rpm| format!("{rpm} RPM"))
                                        .unwrap_or_else(|| "— RPM".into()),
                                    channel
                                        .duty
                                        .map(|duty| format!("{duty:.0}%"))
                                        .unwrap_or_else(|| "—".into())
                                ),
                            );
                            if let Some(aio_rpm) =
                                crate::lianli::compare_rpm(channel, &lianli.snapshot)
                            {
                                widgets::nowrap_label(
                                    ui,
                                    RichText::new(format!("AIO telemetry {aio_rpm} RPM"))
                                        .color(theme::ACCENT_SELECT)
                                        .strong(),
                                );
                            }
                        });
                    }
                } else {
                    widgets::muted(ui, "Waiting for CoolerControl status…");
                }
            }
            SessionPhase::NeedsPassword { .. } => {
                widgets::muted(ui, "CoolerControl needs the password on the Fans tab.");
            }
            SessionPhase::Unavailable { reason } => {
                ui.colored_label(theme::WARN, reason);
            }
        }
    });
}

fn draw_aio_compare(
    ui: &mut egui::Ui,
    snapshot: &rgb_coolercontrol::CoolingSnapshot,
    lianli: &crate::lianli::LianLiView,
) {
    if !lianli.snapshot.available {
        return;
    }
    let pump = lianli.snapshot.pump.as_ref().and_then(|pump| pump.rpm);
    let fan = lianli.snapshot.fans.first().and_then(|fan| fan.rpm);
    if pump.is_none() && fan.is_none() {
        return;
    }
    ui.add_space(theme::SPACE_SM);
    widgets::section_title(ui, "Header vs AIO tach");
    widgets::muted(
        ui,
        "Compare the motherboard header RPM with the Galahad telemetry. The names stay as they are until that comparison is confirmed.",
    );
    for channel in &snapshot.channels {
        let Some(aio_rpm) = crate::lianli::compare_rpm(channel, &lianli.snapshot) else {
            continue;
        };
        ui.label(format!(
            "{} ({}): header {} RPM · AIO {} RPM",
            channel.label,
            channel.channel,
            channel
                .rpm
                .map(|rpm| rpm.to_string())
                .unwrap_or_else(|| "—".into()),
            aio_rpm
        ));
    }
    if let (Some(pump), Some(fan)) = (pump, fan) {
        ui.label(format!("AIO reports pump {pump} RPM and fan {fan} RPM."));
    }
}

fn draw_aio_summary(ui: &mut egui::Ui, lianli: &crate::lianli::LianLiView) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "Lian Li AIO");
        if !lianli.snapshot.available {
            ui.colored_label(
                theme::WARN,
                lianli
                    .snapshot
                    .reason
                    .clone()
                    .unwrap_or_else(|| "lian-li-linux is not available.".into()),
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(liquid) = lianli.snapshot.liquid_c {
                widgets::temp_chip(ui, "Liquid", &format!("{liquid:.1} °C"), "AIO coolant");
            }
            if let Some(pump) = &lianli.snapshot.pump {
                widgets::nowrap_label(
                    ui,
                    format!(
                        "Pump {}",
                        pump.rpm
                            .map(|rpm| format!("{rpm} RPM"))
                            .unwrap_or_else(|| "— RPM".into())
                    ),
                );
            }
            for fan in &lianli.snapshot.fans {
                widgets::nowrap_label(
                    ui,
                    format!(
                        "{} {}",
                        fan.label,
                        fan.rpm
                            .map(|rpm| format!("{rpm} RPM"))
                            .unwrap_or_else(|| "— RPM".into())
                    ),
                );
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
