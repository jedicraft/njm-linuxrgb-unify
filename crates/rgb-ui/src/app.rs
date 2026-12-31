use crate::tray::TrayFlags;
use eframe::egui::{self, Color32, RichText};
use rgb_core::color::Rgb;
use rgb_core::ipc::DaemonRequest;
use rgb_ui::{Client, UiModel, UiWorker};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

pub struct MasterApp {
    worker: UiWorker,
    model: UiModel,
    flags: Arc<TrayFlags>,
    show_window: bool,
    screenshot_window: Option<std::path::PathBuf>,
    screenshot_menu: Option<std::path::PathBuf>,
    frames: u32,
}

impl MasterApp {
    pub fn new(
        client: Client,
        flags: Arc<TrayFlags>,
        show_window: bool,
        screenshot_window: Option<std::path::PathBuf>,
        screenshot_menu: Option<std::path::PathBuf>,
    ) -> Self {
        let mut model = UiModel::default();
        model.refresh(&client);
        Self {
            worker: UiWorker::spawn(client),
            model,
            flags,
            show_window,
            screenshot_window,
            screenshot_menu,
            frames: 0,
        }
    }
}

impl eframe::App for MasterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames = self.frames.saturating_add(1);
        if self.flags.quit.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.flags.open_window.swap(false, Ordering::SeqCst) {
            self.show_window = true;
        }
        let snapshot = self.worker.snapshot();
        if let Some(state) = snapshot.state {
            self.model.apply_state(state);
        } else if let Some(err) = snapshot.error {
            self.model.connected = false;
            self.model.error = Some(err);
        }
        ctx.request_repaint_after(Duration::from_millis(50));

        if self.screenshot_menu.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            self.draw_menu_preview(ctx);
        } else if !self.show_window && self.screenshot_window.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            self.draw_window(ctx);
        }

        if self.frames > 8 {
            if let Some(path) = self.screenshot_window.clone() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                if let Some(image) = ctx.input(|i| i.events.iter().find_map(screenshot_image)) {
                    let _ = save_color_image(&path, &image);
                    if self.screenshot_menu.is_none() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    self.screenshot_window = None;
                }
            } else if let Some(path) = self.screenshot_menu.clone() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                if let Some(image) = ctx.input(|i| i.events.iter().find_map(screenshot_image)) {
                    let _ = save_color_image(&path, &image);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    self.screenshot_menu = None;
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flags.quit.store(true, Ordering::SeqCst);
    }
}

impl MasterApp {
    fn draw_window(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("rgb-master");
                ui.separator();
                if self.model.connected {
                    ui.label(RichText::new("daemon connected").color(Color32::LIGHT_GREEN));
                } else {
                    ui.label(RichText::new("daemon offline").color(Color32::LIGHT_RED));
                }
                if let Some(profile) = &self.model.active_profile {
                    ui.label(format!("profile: {profile}"));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Sync all");
                let mut color = rgb_to_color32(self.model.sync_color);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    self.model.note_sync_color(color32_to_rgb(color));
                    self.worker.preview(
                        "sync-all",
                        DaemonRequest::SyncAll {
                            color: self.model.sync_color.to_hex(),
                            preview: true,
                        },
                    );
                }
                ui.separator();
                let mut brightness = self.model.brightness as f32;
                if ui
                    .add(egui::Slider::new(&mut brightness, 0.0..=100.0).text("brightness"))
                    .changed()
                {
                    self.model.note_brightness(brightness as u8);
                    self.worker.preview(
                        "brightness",
                        DaemonRequest::Brightness {
                            percent: self.model.brightness,
                            preview: true,
                        },
                    );
                }
                if ui.button("All off").clicked() {
                    self.worker.send(DaemonRequest::AllOff);
                }
                if ui.button("All on").clicked() {
                    self.worker.send(DaemonRequest::AllOn);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Profiles");
                egui::ComboBox::from_id_salt("profiles")
                    .selected_text(
                        self.model
                            .active_profile
                            .clone()
                            .unwrap_or_else(|| "(none)".into()),
                    )
                    .show_ui(ui, |ui| {
                        for name in self.model.profiles.clone() {
                            if ui
                                .selectable_label(
                                    self.model.active_profile.as_deref() == Some(name.as_str()),
                                    &name,
                                )
                                .clicked()
                            {
                                self.worker.send(DaemonRequest::Apply {
                                    profile: name.clone(),
                                });
                                self.model.active_profile = Some(name);
                            }
                        }
                    });
                ui.text_edit_singleline(&mut self.model.save_name);
                if ui.button("Save profile").clicked() {
                    self.worker.send(DaemonRequest::SaveProfile {
                        name: self.model.save_name.clone(),
                        profile: None,
                    });
                }
                if ui.button("Reload").clicked() {
                    if let Some(name) = self.model.active_profile.clone() {
                        self.worker.send(DaemonRequest::Apply { profile: name });
                    }
                }
            });
            if let Some(err) = &self.model.error {
                ui.colored_label(Color32::LIGHT_RED, err);
            }
        });

        egui::SidePanel::left("devices")
            .resizable(true)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.heading("Backends");
                for backend in &self.model.backends {
                    let status = if backend.available { "up" } else { "down" };
                    ui.label(format!("{}: {status}", backend.name));
                    if let Some(reason) = &backend.reason {
                        ui.small(reason);
                    }
                }
                ui.separator();
                ui.heading("Devices");
                for (idx, device) in self.model.devices.iter().enumerate() {
                    let label = format!("{} ({})", device.device.name, device.device.backend);
                    if ui
                        .selectable_label(self.model.selected == idx, label)
                        .clicked()
                    {
                        self.model.selected = idx;
                    }
                }
                if self.model.devices.is_empty() {
                    ui.label("No devices discovered.");
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            let Some(view) = self.model.selected_device().cloned() else {
                ui.label("Select a device.");
                return;
            };
            ui.heading(&view.device.name);
            ui.label(format!(
                "{} · {} LEDs",
                view.device.backend, view.device.led_count
            ));
            ui.horizontal(|ui| {
                ui.label("Mode");
                let mut mode = view.mode.clone();
                egui::ComboBox::from_id_salt("mode")
                    .selected_text(&mode)
                    .show_ui(ui, |ui| {
                        for candidate in &view.device.modes {
                            ui.selectable_value(&mut mode, candidate.clone(), candidate);
                        }
                    });
                if mode != view.mode {
                    let color = view.color.to_hex();
                    self.worker.preview(
                        format!("effect:{}", view.device.id),
                        DaemonRequest::SetEffect {
                            device: view.device.id.to_string(),
                            zone: None,
                            mode: mode.clone(),
                            color: Some(color),
                            preview: true,
                        },
                    );
                    self.model
                        .note_mode(view.device.id.as_str(), mode);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Color");
                let mut color = rgb_to_color32(view.color);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    let rgb = color32_to_rgb(color);
                    self.worker.preview(
                        format!(
                            "color:{}:{}",
                            view.device.id,
                            view.selected_zone.as_deref().unwrap_or("All")
                        ),
                        DaemonRequest::SetColor {
                            device: view.device.id.to_string(),
                            color: rgb.to_hex(),
                            zone: view.selected_zone.clone(),
                            preview: true,
                        },
                    );
                    self.model.note_color(view.device.id.as_str(), rgb);
                }
            });
            ui.separator();
            ui.label("Zones");
            for zone in &view.device.zones {
                let selected = view.selected_zone.as_deref() == Some(zone.name.as_str());
                ui.horizontal(|ui| {
                    if ui.selectable_label(selected, &zone.name).clicked() {
                        if let Some(device) = self.model.selected_device_mut() {
                            device.selected_zone = Some(zone.name.clone());
                        }
                    }
                    ui.label(format!("{} LEDs", zone.led_count));
                    let mut color = rgb_to_color32(view.color);
                    if ui
                        .push_id(&zone.name, |ui| ui.color_edit_button_srgba(&mut color))
                        .inner
                        .changed()
                    {
                        let rgb = color32_to_rgb(color);
                        self.worker.preview(
                            format!("color:{}:{}", view.device.id, zone.name),
                            DaemonRequest::SetColor {
                                device: view.device.id.to_string(),
                                color: rgb.to_hex(),
                                zone: Some(zone.name.clone()),
                                preview: true,
                            },
                        );
                        self.model.note_color(view.device.id.as_str(), rgb);
                    }
                });
            }
            ui.separator();
            ui.small("Live preview is applied immediately. Save profile writes TOML under the daemon profile directory.");
        });
    }

    fn draw_menu_preview(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("rgb-master tray");
            ui.separator();
            ui.label("Profiles");
            if self.model.profiles.is_empty() {
                ui.label("  (no profiles)");
            }
            for name in &self.model.profiles {
                ui.label(format!("  {name}"));
            }
            ui.separator();
            ui.label(if self.model.lighting_on {
                "All off"
            } else {
                "All on"
            });
            ui.label(format!("Brightness ({}%)", self.model.brightness));
            ui.label("  25%");
            ui.label("  50%");
            ui.label("  75%");
            ui.label("  100%");
            ui.separator();
            ui.label("Open window");
            ui.label("Quit UI");
        });
    }
}

fn rgb_to_color32(color: Rgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

fn color32_to_rgb(color: Color32) -> Rgb {
    Rgb::new(color.r(), color.g(), color.b())
}

fn screenshot_image(event: &egui::Event) -> Option<egui::ColorImage> {
    match event {
        egui::Event::Screenshot { image, .. } => Some((**image).clone()),
        _ => None,
    }
}

fn save_color_image(path: &std::path::Path, image: &egui::ColorImage) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut pixels = Vec::with_capacity(image.pixels.len() * 4);
    for pixel in &image.pixels {
        pixels.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), pixel.a()]);
    }
    let buffer = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, pixels)
        .ok_or_else(|| anyhow::anyhow!("invalid screenshot buffer"))?;
    buffer.save(path)?;
    Ok(())
}
