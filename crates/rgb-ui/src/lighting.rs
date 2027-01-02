//! Lighting grid, device details, presets, and keyboard controls.

use crate::model::{DeviceView, UiModel};
use crate::theme::{self, MUTED, TEXT};
use crate::widgets::{
    self, card_frame, color32_to_rgb, hex_color_field, led_strip, rgb_to_color32, swatch_row,
};
use crate::worker::UiWorker;
use eframe::egui::{self, Color32, RichText};
use rgb_core::color::Rgb;
use rgb_core::ipc::DaemonRequest;

#[derive(Debug, Clone, Default)]
pub struct LightingUi {
    pub detail_open: bool,
}

pub fn draw_lighting(
    ui: &mut egui::Ui,
    model: &mut UiModel,
    worker: &UiWorker,
    lighting: &mut LightingUi,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_presets(ui, model, worker);
            ui.add_space(theme::SPACE_MD);
            if lighting.detail_open {
                if let Some(view) = model.selected_device().cloned() {
                    draw_device_detail(ui, model, worker, lighting, &view);
                    return;
                }
                lighting.detail_open = false;
            }
            draw_device_grid(ui, model, lighting);
        });
}

fn draw_presets(ui: &mut egui::Ui, model: &mut UiModel, worker: &UiWorker) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "Presets");
        ui.horizontal_wrapped(|ui| {
            ui.label("Sync color");
            let mut color = rgb_to_color32(model.sync_color);
            if ui.color_edit_button_srgba(&mut color).changed() {
                apply_sync_color(model, worker, color32_to_rgb(color));
            }
            let sync = model.sync_color;
            if let Some(rgb) = hex_color_field(ui, model, "sync-all", sync) {
                apply_sync_color(model, worker, rgb);
            }
            ui.separator();
            let mut brightness = model.brightness as f32;
            if ui
                .add(egui::Slider::new(&mut brightness, 0.0..=100.0).text("brightness"))
                .changed()
            {
                model.note_brightness(brightness as u8);
                worker.preview(
                    "brightness",
                    DaemonRequest::Brightness {
                        percent: model.brightness,
                        preview: true,
                    },
                );
            }
            if ui.button("All off").clicked() {
                worker.send(DaemonRequest::AllOff);
            }
            if ui.button("All on").clicked() {
                worker.send(DaemonRequest::AllOn);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Profile");
            egui::ComboBox::from_id_salt("profiles")
                .selected_text(
                    model
                        .active_profile
                        .clone()
                        .unwrap_or_else(|| "(none)".into()),
                )
                .show_ui(ui, |ui| {
                    for name in model.profiles.clone() {
                        if ui
                            .selectable_label(
                                model.active_profile.as_deref() == Some(name.as_str()),
                                &name,
                            )
                            .clicked()
                        {
                            worker.send(DaemonRequest::Apply {
                                profile: name.clone(),
                            });
                            model.active_profile = Some(name);
                        }
                    }
                });
            ui.text_edit_singleline(&mut model.save_name);
            if ui.button("Save profile").clicked() {
                worker.send(DaemonRequest::SaveProfile {
                    name: model.save_name.clone(),
                    profile: None,
                });
            }
            if ui.button("Reload").clicked() {
                if let Some(name) = model.active_profile.clone() {
                    worker.send(DaemonRequest::Apply { profile: name });
                }
            }
        });
        if let Some(err) = &model.error {
            ui.colored_label(theme::DANGER, err);
        }
    });
}

fn draw_device_grid(ui: &mut egui::Ui, model: &mut UiModel, lighting: &mut LightingUi) {
    widgets::section_title(ui, "Devices");
    if model.devices.is_empty() {
        widgets::muted(ui, "No devices discovered.");
        return;
    }
    let card_w = 280.0_f32.min(ui.available_width().max(200.0));
    let cols = (((ui.available_width() + 12.0) / (card_w + 12.0)).floor() as usize).max(1);
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("device-cards")
            .num_columns(cols)
            .spacing([12.0, 12.0])
            .min_col_width(card_w)
            .show(ui, |ui| {
                for idx in 0..model.devices.len() {
                    let selected = model.selected == idx;
                    let device = model.devices[idx].clone();
                    ui.vertical(|ui| {
                        ui.set_width(card_w);
                        ui.set_min_height(168.0);
                        let response = card_frame(selected).show(ui, |ui| {
                            ui.set_width(card_w - 28.0);
                            ui.set_min_height(140.0);
                            widgets::nowrap_label(
                                ui,
                                RichText::new(widgets::truncate_label(&device.device.name, 26))
                                    .size(16.0)
                                    .strong(),
                            )
                            .on_hover_text(&device.device.name);
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} LEDs",
                                    device.device.backend, device.device.led_count
                                ))
                                .color(MUTED),
                            );
                            let colors = preview_colors(&device);
                            swatch_row(ui, &colors);
                            led_strip(ui, &colors, 18.0);
                            ui.label(RichText::new(format!("Mode: {}", device.mode)).color(TEXT));
                        });
                        if response.response.interact(egui::Sense::click()).clicked() {
                            model.selected = idx;
                            lighting.detail_open = true;
                        }
                    });
                    if (idx + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
    });
}

fn draw_device_detail(
    ui: &mut egui::Ui,
    model: &mut UiModel,
    worker: &UiWorker,
    lighting: &mut LightingUi,
    view: &DeviceView,
) {
    if ui.button("← Devices").clicked() {
        lighting.detail_open = false;
        return;
    }
    theme::panel_frame().show(ui, |ui| {
        ui.heading(&view.device.name);
        ui.label(format!(
            "{} · {} LEDs · {}",
            view.device.backend, view.device.led_count, view.mode
        ));
        if view.device.backend != rgb_core::BackendKind::G512 {
            ui.horizontal_wrapped(|ui| {
                ui.label("Mode");
                for candidate in &view.device.modes {
                    if ui
                        .selectable_label(view.mode.eq_ignore_ascii_case(candidate), candidate)
                        .clicked()
                        && candidate != &view.mode
                    {
                        let color = view.color.to_hex();
                        let generation = model.next_generation(view.device.id.as_str());
                        worker.preview(
                            format!("effect:{}", view.device.id),
                            DaemonRequest::SetEffect {
                                device: view.device.id.to_string(),
                                zone: None,
                                mode: candidate.clone(),
                                color: Some(color),
                                preview: true,
                                generation,
                            },
                        );
                        model.note_mode(view.device.id.as_str(), candidate.clone());
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Color");
            let mut color = rgb_to_color32(view.color);
            if ui.color_edit_button_srgba(&mut color).changed() {
                apply_device_color(model, worker, view, color32_to_rgb(color), None);
            }
            if let Some(rgb) =
                hex_color_field(ui, model, &format!("device:{}", view.device.id), view.color)
            {
                apply_device_color(model, worker, view, rgb, None);
            }
        });
    });

    ui.add_space(theme::SPACE_SM);
    egui::CollapsingHeader::new("Zones")
        .default_open(false)
        .show(ui, |ui| {
            for zone in &view.device.zones {
                let selected = view.selected_zone.as_deref() == Some(zone.name.as_str());
                ui.horizontal(|ui| {
                    if ui.selectable_label(selected, &zone.name).clicked() {
                        if let Some(device) = model.selected_device_mut() {
                            device.selected_zone = Some(zone.name.clone());
                        }
                    }
                    ui.label(format!("{} LEDs", zone.led_count));
                    let mut color = rgb_to_color32(zone.color.unwrap_or(view.color));
                    if ui
                        .push_id(&zone.name, |ui| ui.color_edit_button_srgba(&mut color))
                        .inner
                        .changed()
                    {
                        apply_device_color(
                            model,
                            worker,
                            view,
                            color32_to_rgb(color),
                            Some(zone.name.clone()),
                        );
                    }
                    if let Some(rgb) = hex_color_field(
                        ui,
                        model,
                        &format!("zone:{}:{}", view.device.id, zone.name),
                        zone.color.unwrap_or(view.color),
                    ) {
                        apply_device_color(model, worker, view, rgb, Some(zone.name.clone()));
                    }
                });
            }
        });

    if view.device.backend == rgb_core::BackendKind::G512 {
        ui.add_space(theme::SPACE_SM);
        egui::CollapsingHeader::new("Keyboard and per-key LEDs")
            .default_open(true)
            .show(ui, |ui| {
                draw_keyboard(ui, model, worker, view);
            });
    }
    ui.small("Live changes apply immediately and persist to the active profile. Save profile writes a new named TOML.");
}

fn draw_keyboard(ui: &mut egui::Ui, model: &mut UiModel, worker: &UiWorker, view: &DeviceView) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Effect");
        for (id, label) in [
            ("off", "Off"),
            ("static", "Static"),
            ("echo-press", "Echo press"),
            ("ripple", "Ripple"),
            ("breathing", "Breathing"),
            ("cycle", "Cycle"),
        ] {
            if ui
                .selectable_label(model.keyboard_effect == id, label)
                .clicked()
            {
                model.keyboard_effect = id.into();
                model.note_mode(view.device.id.as_str(), label.into());
                preview_keyboard(model, worker, view);
            }
        }
    });
    let reactive = matches!(model.keyboard_effect.as_str(), "echo-press" | "ripple");
    if reactive {
        ui.horizontal(|ui| {
            ui.label(if model.keyboard_effect == "ripple" {
                "Ripple color"
            } else {
                "Press color"
            });
            let mut press = rgb_to_color32(model.press_color);
            if ui.color_edit_button_srgba(&mut press).changed() {
                model.press_color = color32_to_rgb(press);
                preview_keyboard(model, worker, view);
            }
            let press_now = model.press_color;
            if let Some(rgb) = hex_color_field(ui, model, "press-color", press_now) {
                model.press_color = rgb;
                preview_keyboard(model, worker, view);
            }
            ui.label("Fade / duration");
            let mut fade = model.fade_ms as f32;
            if ui
                .add(egui::Slider::new(&mut fade, 150.0..=2500.0).suffix(" ms"))
                .changed()
            {
                model.fade_ms = fade as u32;
                preview_keyboard(model, worker, view);
            }
            if ui
                .checkbox(&mut model.random_color, "Random color")
                .changed()
            {
                preview_keyboard(model, worker, view);
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Groups");
        for name in [
            "wasd",
            "arrows",
            "f_row",
            "number_row",
            "modifiers",
            "numpad",
            "navigation",
            "indicators",
            "logo",
        ] {
            if ui.button(name).clicked() {
                if let Some(keys) = rgb_g512::builtin_groups().get(name) {
                    model.selected_keys = keys.clone();
                }
            }
        }
        if ui.button("Clear selection").clicked() {
            model.selected_keys.clear();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Selected keys");
        let mut color = rgb_to_color32(view.color);
        if ui.color_edit_button_srgba(&mut color).changed() {
            let rgb = color32_to_rgb(color);
            for key in model.selected_keys.clone() {
                model.key_colors.insert(key, rgb);
            }
            preview_keyboard(model, worker, view);
        }
        let key_hex = model
            .selected_keys
            .first()
            .and_then(|key| model.key_colors.get(key).copied())
            .unwrap_or(view.color);
        if let Some(rgb) = hex_color_field(ui, model, "key-group", key_hex) {
            for key in model.selected_keys.clone() {
                model.key_colors.insert(key, rgb);
            }
            preview_keyboard(model, worker, view);
        }
        ui.label(format!("{} selected", model.selected_keys.len()));
    });
    egui::ScrollArea::both().max_height(260.0).show(ui, |ui| {
        let origin = ui.cursor().min;
        let unit = 32.0;
        let height = 7.2 * unit;
        let width = 23.0 * unit;
        ui.allocate_space(egui::vec2(width, height));
        for key in rgb_g512::all_defs() {
            let selected = model.selected_keys.iter().any(|name| name == key.name);
            let fill = model
                .key_colors
                .get(key.name)
                .copied()
                .unwrap_or(view.color);
            let rect = egui::Rect::from_min_size(
                origin + egui::vec2(key.x * unit, (key.y + 1.0) * unit),
                egui::vec2((key.w * unit) - 2.0, unit - 3.0),
            );
            let response = ui.put(
                rect,
                egui::Button::new(egui::RichText::new(key.label).size(10.0))
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .fill(rgb_to_color32(fill))
                    .stroke(if selected {
                        egui::Stroke::new(2.0_f32, Color32::WHITE)
                    } else {
                        egui::Stroke::new(1.0_f32, Color32::from_gray(40))
                    }),
            );
            if response.clicked() {
                if ui.input(|i| i.modifiers.shift) {
                    if selected {
                        model.selected_keys.retain(|name| name != key.name);
                    } else {
                        model.selected_keys.push(key.name.to_string());
                    }
                } else {
                    model.selected_keys = vec![key.name.to_string()];
                }
            }
        }
    });
    ui.small("Click a key to select it. Shift-click adds keys. Group buttons select WASD, arrows, F-row, and the number row.");
}

fn preview_keyboard(model: &mut UiModel, worker: &UiWorker, view: &DeviceView) {
    let fill = view.color;
    let colors = model.key_colors.clone();
    let effect = match model.keyboard_effect.as_str() {
        "off" => rgb_core::Effect::Off,
        "breathing" => rgb_core::Effect::Breathing {
            color: fill,
            period_ms: 2000,
        },
        "cycle" => rgb_core::Effect::Cycle { period_ms: 2000 },
        "echo-press" => rgb_core::Effect::EchoPress {
            fade_ms: model.fade_ms,
            press_color: model.press_color,
            random_color: model.random_color,
            colors,
            fill: Some(fill),
        },
        "ripple" => rgb_core::Effect::Ripple {
            duration_ms: model.fade_ms,
            press_color: model.press_color,
            random_color: model.random_color,
            colors,
            fill: Some(fill),
        },
        _ if colors.is_empty() => rgb_core::Effect::Static { color: fill },
        _ => rgb_core::Effect::Direct {
            colors,
            fill: Some(fill),
        },
    };
    let generation = model.note_keyboard_edit(view.device.id.as_str());
    worker.preview(
        format!("keyboard:{}", view.device.id),
        DaemonRequest::SetKeyboard {
            device: view.device.id.to_string(),
            effect,
            preview: true,
            generation,
        },
    );
}

fn apply_sync_color(model: &mut UiModel, worker: &UiWorker, rgb: Rgb) {
    let generation = model.note_sync_color(rgb);
    worker.preview(
        "sync-all",
        DaemonRequest::SyncAll {
            color: rgb.to_hex(),
            preview: true,
            generation,
        },
    );
}

fn apply_device_color(
    model: &mut UiModel,
    worker: &UiWorker,
    view: &DeviceView,
    rgb: Rgb,
    zone: Option<String>,
) {
    let generation = model.note_color(view.device.id.as_str(), rgb);
    worker.preview(
        format!(
            "color:{}:{}",
            view.device.id,
            zone.as_deref().unwrap_or("All")
        ),
        DaemonRequest::SetColor {
            device: view.device.id.to_string(),
            color: rgb.to_hex(),
            zone,
            preview: true,
            generation,
        },
    );
}

fn preview_colors(device: &DeviceView) -> Vec<Rgb> {
    let mut colors: Vec<Rgb> = device
        .device
        .zones
        .iter()
        .filter_map(|zone| zone.color)
        .collect();
    if colors.is_empty() {
        let count = device.device.led_count.clamp(1, 16) as usize;
        colors = vec![device.color; count];
    }
    colors
}
