use eframe::egui::{self, Color32, RichText};
use rgb_core::color::Rgb;
use rgb_core::ipc::DaemonRequest;
use rgb_ui::{
    draw_cooling, keep_ime_disabled_on_wayland, prepare_wayland_text_input, Client, CoolingView,
    CoolingWorker, RaiseRequest, UiModel, UiWorker,
};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTab {
    Lighting,
    Cooling,
}

pub struct MasterApp {
    worker: UiWorker,
    model: UiModel,
    cooling: CoolingWorker,
    cooling_view: CoolingView,
    tab: AppTab,
    screenshot_window: Option<std::path::PathBuf>,
    screenshot_menu: Option<std::path::PathBuf>,
    raise: RaiseRequest,
    frames: u32,
    visible_frames: u32,
}

impl MasterApp {
    pub fn new(
        client: Client,
        screenshot_window: Option<std::path::PathBuf>,
        screenshot_menu: Option<std::path::PathBuf>,
        tab: AppTab,
        raise: RaiseRequest,
    ) -> Self {
        let mut model = UiModel::default();
        model.refresh(&client);
        Self {
            worker: UiWorker::spawn(client),
            model,
            cooling: CoolingWorker::spawn(),
            cooling_view: CoolingView::default(),
            tab,
            screenshot_window,
            screenshot_menu,
            raise,
            frames: 0,
            visible_frames: 0,
        }
    }

    fn raise_window(&mut self, ctx: &egui::Context) {
        let Some(request) = self.raise.take() else {
            return;
        };
        if let Some(token) = request.token {
            std::env::set_var("XDG_ACTIVATION_TOKEN", token);
        }
        if request.cooling {
            self.tab = AppTab::Cooling;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        ctx.request_repaint();
    }
}

impl eframe::App for MasterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames = self.frames.saturating_add(1);
        if ctx.input(|i| i.viewport().close_requested()) {
            tracing::info!("control window close");
        }
        let snapshot = self.worker.snapshot();
        if let Some(state) = snapshot.state {
            self.model.apply_state(state);
        } else if let Some(err) = snapshot.error {
            self.model.connected = false;
            self.model.error = Some(err);
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        prepare_wayland_text_input(ctx);
        self.raise_window(ctx);

        if self.screenshot_menu.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            self.draw_menu_preview(ctx);
        } else {
            self.draw_window(ctx);
            self.visible_frames = self.visible_frames.saturating_add(1);
            // wgpu can present a black first frame until the compositor maps
            // the newly created window.
            if self.visible_frames <= 8 {
                ctx.request_repaint();
            }
        }

        if self.frames > 24 {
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
        keep_ime_disabled_on_wayland(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {}
}

impl MasterApp {
    fn draw_window(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("rgb-master");
                ui.separator();
                tab_button(ui, &mut self.tab, AppTab::Lighting, "Lighting");
                tab_button(ui, &mut self.tab, AppTab::Cooling, "Cooling");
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
            if self.tab == AppTab::Cooling {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Sync all");
                let mut color = rgb_to_color32(self.model.sync_color);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    self.apply_sync_color(color32_to_rgb(color));
                }
                let sync = self.model.sync_color;
                if let Some(rgb) = hex_color_field(ui, &mut self.model, "sync-all", sync) {
                    self.apply_sync_color(rgb);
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

        if self.tab == AppTab::Cooling {
            egui::CentralPanel::default().show(ctx, |ui| {
                draw_cooling(ui, &self.cooling, &mut self.cooling_view);
            });
            return;
        }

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
            if view.device.backend != rgb_core::BackendKind::G512 {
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
                        let generation = self.model.next_generation(view.device.id.as_str());
                        self.worker.preview(
                            format!("effect:{}", view.device.id),
                            DaemonRequest::SetEffect {
                                device: view.device.id.to_string(),
                                zone: None,
                                mode: mode.clone(),
                                color: Some(color),
                                preview: true,
                                generation,
                            },
                        );
                        self.model.note_mode(view.device.id.as_str(), mode);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Color");
                let mut color = rgb_to_color32(view.color);
                if ui.color_edit_button_srgba(&mut color).changed() {
                    self.apply_device_color(&view, color32_to_rgb(color), view.selected_zone.clone());
                }
                if let Some(rgb) = hex_color_field(
                    ui,
                    &mut self.model,
                    &format!("device:{}", view.device.id),
                    view.color,
                ) {
                    self.apply_device_color(&view, rgb, view.selected_zone.clone());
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
                        self.apply_device_color(&view, color32_to_rgb(color), Some(zone.name.clone()));
                    }
                    if let Some(rgb) = hex_color_field(
                        ui,
                        &mut self.model,
                        &format!("zone:{}:{}", view.device.id, zone.name),
                        view.color,
                    ) {
                        self.apply_device_color(&view, rgb, Some(zone.name.clone()));
                    }
                });
            }
            if view.device.backend == rgb_core::BackendKind::G512 {
                ui.separator();
                self.draw_keyboard(ui, &view);
            }
            ui.separator();
            ui.small("Live changes apply immediately and persist to the active profile. Save profile writes a new named TOML.");
        });
    }

    fn draw_keyboard(&mut self, ui: &mut egui::Ui, view: &rgb_ui::DeviceView) {
        ui.heading("Keyboard");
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
                    .selectable_label(self.model.keyboard_effect == id, label)
                    .clicked()
                {
                    self.model.keyboard_effect = id.into();
                    self.model.note_mode(view.device.id.as_str(), label.into());
                    self.preview_keyboard(view);
                }
            }
        });
        let reactive = matches!(self.model.keyboard_effect.as_str(), "echo-press" | "ripple");
        if reactive {
            ui.horizontal(|ui| {
                ui.label(if self.model.keyboard_effect == "ripple" {
                    "Ripple color"
                } else {
                    "Press color"
                });
                let mut press = rgb_to_color32(self.model.press_color);
                if ui.color_edit_button_srgba(&mut press).changed() {
                    self.model.press_color = color32_to_rgb(press);
                    self.preview_keyboard(view);
                }
                let press_now = self.model.press_color;
                if let Some(rgb) = hex_color_field(ui, &mut self.model, "press-color", press_now) {
                    self.model.press_color = rgb;
                    self.preview_keyboard(view);
                }
                ui.label("Fade / duration");
                let mut fade = self.model.fade_ms as f32;
                if ui
                    .add(egui::Slider::new(&mut fade, 150.0..=2500.0).suffix(" ms"))
                    .changed()
                {
                    self.model.fade_ms = fade as u32;
                    self.preview_keyboard(view);
                }
                if ui
                    .checkbox(&mut self.model.random_color, "Random color")
                    .changed()
                {
                    self.preview_keyboard(view);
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
                        self.model.selected_keys = keys.clone();
                    }
                }
            }
            if ui.button("Clear selection").clicked() {
                self.model.selected_keys.clear();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Selected keys");
            let mut color = rgb_to_color32(view.color);
            if ui.color_edit_button_srgba(&mut color).changed() {
                let rgb = color32_to_rgb(color);
                for key in self.model.selected_keys.clone() {
                    self.model.key_colors.insert(key, rgb);
                }
                self.preview_keyboard(view);
            }
            let key_hex = self
                .model
                .selected_keys
                .first()
                .and_then(|key| self.model.key_colors.get(key).copied())
                .unwrap_or(view.color);
            if let Some(rgb) = hex_color_field(ui, &mut self.model, "key-group", key_hex) {
                for key in self.model.selected_keys.clone() {
                    self.model.key_colors.insert(key, rgb);
                }
                self.preview_keyboard(view);
            }
            ui.label(format!("{} selected", self.model.selected_keys.len()));
        });
        egui::ScrollArea::both().max_height(260.0).show(ui, |ui| {
            let origin = ui.cursor().min;
            let unit = 32.0;
            let height = 7.2 * unit;
            let width = 23.0 * unit;
            ui.allocate_space(egui::vec2(width, height));
            for key in rgb_g512::all_defs() {
                let selected = self.model.selected_keys.iter().any(|name| name == key.name);
                let fill = self
                    .model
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
                            self.model.selected_keys.retain(|name| name != key.name);
                        } else {
                            self.model.selected_keys.push(key.name.to_string());
                        }
                    } else {
                        self.model.selected_keys = vec![key.name.to_string()];
                    }
                }
            }
        });
        ui.small("Click a key to select it. Shift-click adds keys. Group buttons select WASD, arrows, F-row, and the number row.");
    }

    fn preview_keyboard(&mut self, view: &rgb_ui::DeviceView) {
        let fill = view.color;
        let colors = self.model.key_colors.clone();
        let effect = match self.model.keyboard_effect.as_str() {
            "off" => rgb_core::Effect::Off,
            "breathing" => rgb_core::Effect::Breathing {
                color: fill,
                period_ms: 2000,
            },
            "cycle" => rgb_core::Effect::Cycle { period_ms: 2000 },
            "echo-press" => rgb_core::Effect::EchoPress {
                fade_ms: self.model.fade_ms,
                press_color: self.model.press_color,
                random_color: self.model.random_color,
                colors,
                fill: Some(fill),
            },
            "ripple" => rgb_core::Effect::Ripple {
                duration_ms: self.model.fade_ms,
                press_color: self.model.press_color,
                random_color: self.model.random_color,
                colors,
                fill: Some(fill),
            },
            _ if colors.is_empty() => rgb_core::Effect::Static { color: fill },
            _ => rgb_core::Effect::Direct {
                colors,
                fill: Some(fill),
            },
        };
        let generation = self.model.note_keyboard_edit(view.device.id.as_str());
        self.worker.preview(
            format!("keyboard:{}", view.device.id),
            DaemonRequest::SetKeyboard {
                device: view.device.id.to_string(),
                effect,
                preview: true,
                generation,
            },
        );
    }

    fn apply_sync_color(&mut self, rgb: Rgb) {
        let generation = self.model.note_sync_color(rgb);
        self.worker.preview(
            "sync-all",
            DaemonRequest::SyncAll {
                color: rgb.to_hex(),
                preview: true,
                generation,
            },
        );
    }

    fn apply_device_color(&mut self, view: &rgb_ui::DeviceView, rgb: Rgb, zone: Option<String>) {
        let generation = self.model.note_color(view.device.id.as_str(), rgb);
        self.worker.preview(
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

fn tab_button(ui: &mut egui::Ui, current: &mut AppTab, tab: AppTab, label: &str) {
    let selected = *current == tab;
    let fill = if selected {
        Color32::from_rgb(40, 90, 150)
    } else {
        Color32::from_rgb(48, 48, 54)
    };
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(16.0).color(Color32::WHITE))
            .fill(fill)
            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(180, 180, 190)))
            .min_size(egui::vec2(96.0, 28.0)),
    );
    if response.clicked() {
        *current = tab;
    }
}

fn hex_color_field(ui: &mut egui::Ui, model: &mut UiModel, key: &str, current: Rgb) -> Option<Rgb> {
    let draft = model
        .hex_drafts
        .entry(key.to_string())
        .or_insert_with(|| current.to_hex());
    if !ui.memory(|mem| mem.has_focus(ui.id().with(key))) && draft != &current.to_hex() {
        // Keep the field aligned with the picker unless the user is editing it.
        if model.hex_invalid.get(key) != Some(&true) {
            *draft = current.to_hex();
        }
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
        ui.colored_label(Color32::LIGHT_RED, "invalid hex");
    }
    applied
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
