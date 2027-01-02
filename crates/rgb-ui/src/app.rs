use eframe::egui::{self, RichText};
use rgb_ui::{
    demo_aio_snapshot, demo_cooling_snapshot, demo_ui_state, draw_cooling, draw_dashboard,
    draw_lianli, draw_lighting, draw_temperatures, keep_ime_disabled_on_wayland,
    prepare_wayland_text_input, theme, widgets, Client, CoolingView, CoolingWorker, LianLiView,
    LianLiWorker, LightingUi, RaiseRequest, UiModel, UiWorker,
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTab {
    Dashboard,
    Lighting,
    Cooling,
    LianLi,
    Temperatures,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotView {
    Dashboard,
    Lighting,
    Device,
    Cooling,
    Curve,
    Temperatures,
    Identify,
    LianLi,
}

impl ScreenshotView {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dashboard" => Some(Self::Dashboard),
            "lighting" => Some(Self::Lighting),
            "device" => Some(Self::Device),
            "cooling" | "fans" => Some(Self::Cooling),
            "curve" => Some(Self::Curve),
            "temperatures" | "temps" => Some(Self::Temperatures),
            "identify" => Some(Self::Identify),
            "lianli" | "lian-li" | "aio" => Some(Self::LianLi),
            _ => None,
        }
    }
}

pub struct MasterApp {
    worker: UiWorker,
    model: UiModel,
    cooling: CoolingWorker,
    cooling_view: CoolingView,
    lighting: LightingUi,
    lianli: LianLiWorker,
    lianli_view: LianLiView,
    tab: AppTab,
    screenshot_window: Option<std::path::PathBuf>,
    screenshot_menu: Option<std::path::PathBuf>,
    screenshot_view: Option<ScreenshotView>,
    raise: RaiseRequest,
    frames: u32,
    visible_frames: u32,
    demo_lighting: bool,
    last_frame: Instant,
    last_size: Option<egui::Vec2>,
    smoke_frames: Option<u32>,
}

impl MasterApp {
    pub fn new(
        client: Client,
        screenshot_window: Option<std::path::PathBuf>,
        screenshot_menu: Option<std::path::PathBuf>,
        tab: AppTab,
        raise: RaiseRequest,
        screenshot_view: Option<ScreenshotView>,
        smoke_frames: Option<u32>,
    ) -> Self {
        let mut model = UiModel::default();
        model.refresh(&client);
        let demo_lighting =
            screenshot_view.is_some() || (screenshot_window.is_some() && model.devices.is_empty());
        if demo_lighting {
            model.apply_state(demo_ui_state());
        }
        let mut lighting = LightingUi::default();
        let mut cooling_view = CoolingView::default();
        let mut lianli_view = LianLiView::default();
        let mut tab = tab;
        if let Some(view) = screenshot_view {
            match view {
                ScreenshotView::Dashboard => {
                    tab = AppTab::Dashboard;
                    cooling_view.demo = true;
                    cooling_view.phase = rgb_coolercontrol::SessionPhase::Ready;
                    cooling_view.snapshot = Some(demo_cooling_snapshot());
                    lianli_view.demo = true;
                    lianli_view.snapshot = demo_aio_snapshot();
                    lianli_view.synced = true;
                }
                ScreenshotView::Lighting => tab = AppTab::Lighting,
                ScreenshotView::Device => {
                    tab = AppTab::Lighting;
                    lighting.detail_open = true;
                    if let Some(idx) = model
                        .devices
                        .iter()
                        .position(|device| device.device.backend == rgb_core::BackendKind::G512)
                    {
                        model.selected = idx;
                    }
                }
                ScreenshotView::Temperatures => {
                    tab = AppTab::Temperatures;
                    cooling_view.demo = true;
                    cooling_view.phase = rgb_coolercontrol::SessionPhase::Ready;
                    cooling_view.snapshot = Some(demo_cooling_snapshot());
                    lianli_view.demo = true;
                    lianli_view.snapshot = demo_aio_snapshot();
                    lianli_view.synced = true;
                    if let Some(snapshot) = &cooling_view.snapshot {
                        for temp in &snapshot.temps {
                            cooling_view.temp_history.insert(
                                format!("{}/{}", temp.device_uid, temp.name),
                                vec![temp.temp - 1.2, temp.temp - 0.4, temp.temp, temp.temp + 0.3],
                            );
                        }
                    }
                }
                ScreenshotView::Identify => {
                    tab = AppTab::Cooling;
                    cooling_view.demo = true;
                    cooling_view.phase = rgb_coolercontrol::SessionPhase::Ready;
                    cooling_view.snapshot = Some(demo_cooling_snapshot());
                    cooling_view.identify = Some(rgb_ui::cooling::IdentifyState {
                        key: "nct6798/fan1".into(),
                        remaining_s: 3,
                    });
                    cooling_view.identify_caution_seen = true;
                }
                ScreenshotView::LianLi => {
                    tab = AppTab::LianLi;
                    lianli_view.demo = true;
                    lianli_view.snapshot = demo_aio_snapshot();
                    lianli_view.synced = true;
                    lianli_view.brightness = 46;
                    lianli_view.media_path = "loop.mp4".into();
                    lianli_view.media_type = "video".into();
                }
                ScreenshotView::Cooling | ScreenshotView::Curve => {
                    tab = AppTab::Cooling;
                    cooling_view.demo = true;
                    cooling_view.phase = rgb_coolercontrol::SessionPhase::Ready;
                    cooling_view.snapshot = Some(demo_cooling_snapshot());
                    if view == ScreenshotView::Curve {
                        cooling_view.selected = 1;
                        cooling_view.mode = rgb_ui::ModeDraft::Curve;
                        cooling_view.synced_selection = Some(1);
                        cooling_view.name_draft = "CPU Fan".into();
                        cooling_view.focus_curve = true;
                        cooling_view.temp_source = Some(rgb_coolercontrol::TempSource {
                            device_uid: "cpu".into(),
                            temp_name: "Tctl".into(),
                        });
                    }
                }
            }
        }
        Self {
            worker: UiWorker::spawn(client.clone()),
            model,
            cooling: CoolingWorker::spawn(),
            cooling_view,
            lighting,
            lianli: LianLiWorker::spawn(client),
            lianli_view,
            tab,
            screenshot_window,
            screenshot_menu,
            screenshot_view,
            raise,
            frames: 0,
            visible_frames: 0,
            demo_lighting,
            last_frame: Instant::now(),
            last_size: None,
            smoke_frames,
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
        let frame_started = Instant::now();
        let frame_gap = frame_started.saturating_duration_since(self.last_frame);
        self.last_frame = frame_started;
        self.frames = self.frames.saturating_add(1);
        if ctx.input(|i| i.viewport().close_requested()) {
            tracing::info!("control window close");
        }
        if !self.demo_lighting {
            let snapshot = self.worker.snapshot();
            if let Some(state) = snapshot.state {
                self.model.apply_state(state);
            } else if let Some(err) = snapshot.error {
                self.model.connected = false;
                self.model.error = Some(err);
            }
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
        if self
            .smoke_frames
            .is_some_and(|limit| self.frames >= limit.max(1))
        {
            tracing::info!(frames = self.frames, "smoke frames rendered; closing");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        keep_ime_disabled_on_wayland(ctx);
        let size = ctx.content_rect().size();
        let resized = self
            .last_size
            .map(|prev| (prev - size).length() > 0.5)
            .unwrap_or(false);
        self.last_size = Some(size);
        tracing::debug!(
            frame_ms = frame_started.elapsed().as_secs_f32() * 1000.0,
            gap_ms = frame_gap.as_secs_f32() * 1000.0,
            width = size.x,
            height = size.y,
            resized,
            tab = ?self.tab,
            "ui frame"
        );
    }

    fn on_exit(&mut self) {}
}

impl MasterApp {
    fn draw_window(&mut self, ctx: &egui::Context) {
        if self.screenshot_view.is_some() && !self.cooling_view.demo {
            let latest = self.cooling.view();
            if !matches!(latest.phase, rgb_coolercontrol::SessionPhase::Ready)
                || latest
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.channels.len() < 3)
                    .unwrap_or(true)
            {
                self.cooling_view.demo = true;
                self.cooling_view.phase = rgb_coolercontrol::SessionPhase::Ready;
                self.cooling_view.snapshot = Some(demo_cooling_snapshot());
            }
        }

        egui::TopBottomPanel::top("toolbar")
            .frame(theme::panel_frame().inner_margin(theme::SPACE_MD))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("rgb-master").size(22.0).strong());
                    ui.add_space(theme::SPACE_MD);
                    if widgets::nav_button(ui, self.tab == AppTab::Dashboard, "Dashboard") {
                        self.tab = AppTab::Dashboard;
                    }
                    if widgets::nav_button(ui, self.tab == AppTab::Lighting, "Lighting") {
                        self.tab = AppTab::Lighting;
                    }
                    if widgets::nav_button(ui, self.tab == AppTab::Cooling, "Fans") {
                        self.tab = AppTab::Cooling;
                    }
                    if widgets::nav_button(ui, self.tab == AppTab::LianLi, "Lian Li") {
                        self.tab = AppTab::LianLi;
                    }
                    if widgets::nav_button(ui, self.tab == AppTab::Temperatures, "Temperatures") {
                        self.tab = AppTab::Temperatures;
                    }
                    widgets::status_chip(ui, "daemon", self.model.connected);
                    if let Some(profile) = &self.model.active_profile {
                        widgets::nowrap_label(ui, format!("profile: {profile}"));
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(theme::SPACE_LG),
            )
            .show(ctx, |ui| match self.tab {
                AppTab::Dashboard => {
                    if !self.cooling_view.demo {
                        let latest = self.cooling.view();
                        self.cooling_view.phase = latest.phase;
                        self.cooling_view.snapshot = latest.snapshot;
                    }
                    if !self.lianli_view.demo {
                        rgb_ui::refresh_lianli_view(&mut self.lianli_view, &self.lianli.view());
                    }
                    draw_dashboard(ui, &self.model, &self.cooling_view, &self.lianli_view);
                }
                AppTab::Lighting => {
                    draw_lighting(ui, &mut self.model, &self.worker, &mut self.lighting);
                }
                AppTab::Cooling => {
                    draw_cooling(ui, &self.cooling, &mut self.cooling_view);
                }
                AppTab::LianLi => {
                    draw_lianli(ui, &self.lianli, &mut self.lianli_view);
                }
                AppTab::Temperatures => {
                    if !self.cooling_view.demo {
                        let latest = self.cooling.view();
                        self.cooling_view.phase = latest.phase;
                        self.cooling_view.snapshot = latest.snapshot;
                    }
                    if !self.lianli_view.demo {
                        rgb_ui::refresh_lianli_view(&mut self.lianli_view, &self.lianli.view());
                    }
                    if let Some(snapshot) = self.cooling_view.snapshot.clone() {
                        for temp in &snapshot.temps {
                            let key = format!("{}/{}", temp.device_uid, temp.name);
                            let slot = self.cooling_view.temp_history.entry(key).or_default();
                            slot.push(temp.temp);
                            if slot.len() > 24 {
                                slot.remove(0);
                            }
                        }
                    }
                    draw_temperatures(ui, &self.cooling_view, &self.lianli_view);
                }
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
