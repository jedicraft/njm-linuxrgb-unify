use crate::theme::{self, ACCENT_HOVER, MUTED, PUMP, TEXT, WARN};
use crate::widgets::{self, card_frame, duty_bar, rpm_gauge};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use rgb_coolercontrol::{
    ChannelLive, ChannelMode, CoolingSession, CoolingSnapshot, SessionPhase, TempSource,
};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct CoolingView {
    pub phase: SessionPhase,
    pub snapshot: Option<CoolingSnapshot>,
    pub error: Option<String>,
    pub selected: usize,
    pub password: String,
    pub name_draft: String,
    pub duty_draft: u8,
    pub mode: ModeDraft,
    pub curve_points: Vec<(f64, u8)>,
    pub temp_source: Option<TempSource>,
    pub dragging: Option<usize>,
    pub synced_selection: Option<usize>,
    pub password_focus_requested: bool,
    pub checked: Vec<String>,
    pub pending_pump: Option<PendingPumpApply>,
    pub demo: bool,
    pub focus_curve: bool,
    pub identify: Option<IdentifyState>,
    pub identify_caution_pending: bool,
    pub identify_caution_seen: bool,
    pub rpm_history: std::collections::BTreeMap<String, Vec<u32>>,
    pub duty_history: std::collections::BTreeMap<String, Vec<f64>>,
    pub temp_history: std::collections::BTreeMap<String, Vec<f64>>,
    pub scroll_to_editor: bool,
}

#[derive(Debug, Clone)]
pub struct IdentifyState {
    pub key: String,
    pub remaining_s: u8,
}

#[derive(Debug, Clone)]
pub struct PendingPumpApply {
    pub targets: Vec<(String, String, String)>,
    pub mode: ChannelMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeDraft {
    Bios,
    Fixed,
    Curve,
}

impl Default for CoolingView {
    fn default() -> Self {
        Self {
            phase: SessionPhase::Unavailable {
                reason: "Looking for CoolerControl…".into(),
            },
            snapshot: None,
            error: None,
            selected: 0,
            password: String::new(),
            name_draft: String::new(),
            duty_draft: 50,
            mode: ModeDraft::Bios,
            curve_points: vec![(30.0, 30), (50.0, 50), (70.0, 80), (85.0, 100)],
            temp_source: None,
            dragging: None,
            synced_selection: None,
            password_focus_requested: false,
            checked: Vec::new(),
            pending_pump: None,
            demo: false,
            focus_curve: false,
            identify: None,
            identify_caution_pending: false,
            identify_caution_seen: false,
            rpm_history: std::collections::BTreeMap::new(),
            duty_history: std::collections::BTreeMap::new(),
            temp_history: std::collections::BTreeMap::new(),
            scroll_to_editor: false,
        }
    }
}

enum CoolingCommand {
    Login(String),
    Apply {
        device_uid: String,
        channel: String,
        mode: ChannelMode,
    },
    Rename {
        device_uid: String,
        channel: String,
        name: String,
    },
    MarkPump {
        device_uid: String,
        channel: String,
        pump: bool,
    },
    Identify {
        device_uid: String,
        channel: String,
    },
}

#[derive(Clone)]
pub struct CoolingWorker {
    tx: Sender<CoolingCommand>,
    snapshot: Arc<Mutex<CoolingView>>,
}

impl CoolingWorker {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(CoolingView::default()));
        let worker_snapshot = snapshot.clone();
        thread::spawn(move || {
            let mut session = CoolingSession::load();
            let mut last_poll = Instant::now() - Duration::from_secs(2);
            session.probe();
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(CoolingCommand::Login(password)) => {
                        match session.login_and_mint(&password) {
                            Ok(()) => {
                                let mut view = worker_snapshot.lock().unwrap();
                                view.password.clear();
                                view.error = None;
                                view.phase = SessionPhase::Ready;
                            }
                            Err(err) => {
                                worker_snapshot.lock().unwrap().error = Some(err.to_string());
                            }
                        }
                    }
                    Ok(CoolingCommand::Apply {
                        device_uid,
                        channel,
                        mode,
                    }) => {
                        if let Err(err) = session.apply_mode(&device_uid, &channel, mode) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    Ok(CoolingCommand::Rename {
                        device_uid,
                        channel,
                        name,
                    }) => {
                        if let Err(err) = session.save_friendly_name(&device_uid, &channel, &name) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    Ok(CoolingCommand::MarkPump {
                        device_uid,
                        channel,
                        pump,
                    }) => {
                        if let Err(err) = session.save_pump_mark(&device_uid, &channel, pump) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    Ok(CoolingCommand::Identify {
                        device_uid,
                        channel,
                    }) => {
                        let tick_snapshot = worker_snapshot.clone();
                        let key = format!("{device_uid}/{channel}");
                        if let Err(err) = rgb_coolercontrol::run_identify(
                            &mut session,
                            &device_uid,
                            &channel,
                            rgb_coolercontrol::IDENTIFY_HOLD,
                            |left| {
                                tick_snapshot.lock().unwrap().identify = Some(IdentifyState {
                                    key: key.clone(),
                                    remaining_s: left,
                                });
                            },
                        ) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                        worker_snapshot.lock().unwrap().identify = None;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if last_poll.elapsed() >= Duration::from_millis(1000) {
                    let phase = session.probe();
                    let mut view = worker_snapshot.lock().unwrap();
                    view.phase = phase.clone();
                    if phase == SessionPhase::Ready {
                        match session.snapshot() {
                            Ok(live) => {
                                sync_selection(&mut view, &live);
                                view.snapshot = Some(live);
                                view.error = None;
                            }
                            Err(err) => {
                                view.phase = session.phase().clone();
                                if !err.is_unauthorized() {
                                    view.error = Some(err.to_string());
                                }
                            }
                        }
                    } else {
                        view.snapshot = None;
                    }
                    last_poll = Instant::now();
                }
            }
        });
        Self { tx, snapshot }
    }

    pub fn view(&self) -> CoolingView {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn login(&self, password: String) {
        let _ = self.tx.send(CoolingCommand::Login(password));
    }

    pub fn apply(&self, device_uid: String, channel: String, mode: ChannelMode) {
        let _ = self.tx.send(CoolingCommand::Apply {
            device_uid,
            channel,
            mode,
        });
    }

    pub fn rename(&self, device_uid: String, channel: String, name: String) {
        let _ = self.tx.send(CoolingCommand::Rename {
            device_uid,
            channel,
            name,
        });
    }

    pub fn mark_pump(&self, device_uid: String, channel: String, pump: bool) {
        let _ = self.tx.send(CoolingCommand::MarkPump {
            device_uid,
            channel,
            pump,
        });
    }

    pub fn identify(&self, device_uid: String, channel: String) {
        let _ = self.tx.send(CoolingCommand::Identify {
            device_uid,
            channel,
        });
    }
}

pub fn channel_key(channel: &ChannelLive) -> String {
    format!("{}/{}", channel.device_uid, channel.channel)
}

pub fn is_pump(channel: &ChannelLive) -> bool {
    channel.pump
}

pub fn live_mode(channel: &ChannelLive) -> ModeDraft {
    if let Some(setting) = &channel.setting {
        if setting.speed_fixed.is_some() {
            return ModeDraft::Fixed;
        }
        if channel.owned_profile.is_some() {
            return ModeDraft::Curve;
        }
        if setting.profile_uid.as_deref() == Some("0") || setting.profile_uid.is_none() {
            return ModeDraft::Bios;
        }
        return ModeDraft::Curve;
    }
    ModeDraft::Bios
}

pub fn mode_label(mode: ModeDraft) -> &'static str {
    match mode {
        ModeDraft::Bios => "Automatic (BIOS)",
        ModeDraft::Fixed => "Set speed (%)",
        ModeDraft::Curve => "Follow temperature",
    }
}

pub fn pump_needs_warning(channel: &ChannelLive, mode: &ChannelMode) -> bool {
    if !is_pump(channel) {
        return false;
    }
    match mode {
        ChannelMode::Fixed { duty } => *duty < 60,
        ChannelMode::Curve { .. } => true,
        ChannelMode::Bios => false,
    }
}

pub fn key_temp<'a>(
    temps: &'a [rgb_coolercontrol::TempLive],
    needles: &[&str],
) -> Option<&'a rgb_coolercontrol::TempLive> {
    temps.iter().find(|temp| {
        let hay = format!("{} {} {}", temp.device_name, temp.label, temp.name).to_ascii_lowercase();
        needles.iter().any(|needle| hay.contains(needle))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeaturedTemp {
    Cpu,
    Gpu,
    Liquid,
    Board,
}

pub fn featured_kind(temp: &rgb_coolercontrol::TempLive) -> Option<FeaturedTemp> {
    let hay = format!("{} {} {}", temp.device_name, temp.label, temp.name).to_ascii_lowercase();
    if hay.contains("liquid") || hay.contains("coolant") || hay.contains("water") {
        return Some(FeaturedTemp::Liquid);
    }
    if (hay.contains("gpu") || hay.contains("edge"))
        && !hay.contains("hot")
        && !hay.contains("mem")
        && !hay.contains("junction")
    {
        return Some(FeaturedTemp::Gpu);
    }
    if hay.contains("motherboard") || hay.contains("systin") || hay.contains("board") {
        return Some(FeaturedTemp::Board);
    }
    if (hay.contains("tctl")
        || hay.contains("cpu temp")
        || hay.contains("cputin")
        || hay.contains("cpu"))
        && !hay.contains("pch")
        && !hay.contains("calibration")
    {
        return Some(FeaturedTemp::Cpu);
    }
    None
}

pub fn featured_temps(
    temps: &[rgb_coolercontrol::TempLive],
) -> Vec<(FeaturedTemp, &rgb_coolercontrol::TempLive)> {
    let mut found = Vec::new();
    for kind in [
        FeaturedTemp::Cpu,
        FeaturedTemp::Gpu,
        FeaturedTemp::Liquid,
        FeaturedTemp::Board,
    ] {
        if let Some(temp) = temps.iter().find(|temp| featured_kind(temp) == Some(kind)) {
            found.push((kind, temp));
        }
    }
    found
}

fn sync_selection(view: &mut CoolingView, live: &CoolingSnapshot) {
    if live.channels.is_empty() {
        view.selected = 0;
        return;
    }
    if view.selected >= live.channels.len() {
        view.selected = 0;
    }
    let channel = &live.channels[view.selected];
    if view.name_draft.is_empty() {
        view.name_draft = channel.label.clone();
    }
    if let Some(setting) = &channel.setting {
        if let Some(duty) = setting.speed_fixed {
            view.mode = ModeDraft::Fixed;
            view.duty_draft = duty;
        } else if setting.profile_uid.as_deref() == Some("0") || setting.profile_uid.is_none() {
            if channel.owned_profile.is_some() {
                view.mode = ModeDraft::Curve;
            } else if setting.speed_fixed.is_none() && setting.profile_uid.is_none() {
                view.mode = ModeDraft::Bios;
            }
        } else if channel.owned_profile.is_some() {
            view.mode = ModeDraft::Curve;
        }
    }
    if let Some(profile) = &channel.owned_profile {
        if let Some(points) = &profile.speed_profile {
            if view.dragging.is_none() {
                view.curve_points = points.clone();
            }
        }
        if view.temp_source.is_none() {
            view.temp_source = profile.temp_source.clone();
        }
    }
    if view.temp_source.is_none() {
        view.temp_source = live.temps.first().map(|temp| TempSource {
            device_uid: temp.device_uid.clone(),
            temp_name: temp.name.clone(),
        });
    }
}

pub fn draw_cooling(ui: &mut egui::Ui, worker: &CoolingWorker, view: &mut CoolingView) {
    if !view.demo {
        let latest = worker.view();
        view.phase = latest.phase;
        view.snapshot = latest.snapshot;
        view.identify = latest.identify;
        if latest.error.is_some() {
            view.error = latest.error;
        }
        if latest.password.is_empty() && matches!(view.phase, SessionPhase::Ready) {
            view.password.clear();
        }
    }
    if let Some(snapshot) = view.snapshot.clone() {
        record_history(view, &snapshot);
    }

    ui.horizontal(|ui| {
        widgets::section_title(ui, "Fans");
        ui.label(RichText::new("i").color(MUTED))
            .on_hover_text("CoolerControl is the only process that drives fan hardware. rgb-master never writes PWM.");
    });
    widgets::muted(
        ui,
        "The percentage is fan power. The RPM shown is the result.",
    );
    ui.add_space(theme::SPACE_SM);

    match &view.phase {
        SessionPhase::Unavailable { reason } => {
            ui.colored_label(WARN, reason);
            ui.label("Lighting continues to work while CoolerControl is unavailable.");
            return;
        }
        SessionPhase::NeedsPassword { reason } => {
            ui.label(reason);
            ui.add_space(8.0);
            ui.label(RichText::new("CoolerControl password").size(16.0).strong());
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut view.password)
                        .password(true)
                        .hint_text("Type the CoolerControl password")
                        .desired_width(280.0)
                        .id(egui::Id::new("coolercontrol-password")),
                );
                if !view.password_focus_requested {
                    response.request_focus();
                    view.password_focus_requested = true;
                }
                let connect = ui.add_enabled(
                    !view.password.is_empty(),
                    egui::Button::new("Connect").min_size(egui::vec2(96.0, 28.0)),
                );
                if connect.clicked()
                    || (response.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && !view.password.is_empty())
                {
                    worker.login(view.password.clone());
                }
            });
            if view.password.is_empty() {
                ui.small(
                    "The password is hidden as you type. Nothing is stored except an access token.",
                );
            } else {
                ui.small(format!(
                    "{} character{} entered",
                    view.password.len(),
                    if view.password.len() == 1 { "" } else { "s" }
                ));
            }
            ui.small("Use the same password as the CoolerControl web UI. rgb-master stores only an access token.");
            if let Some(err) = &view.error {
                ui.colored_label(theme::DANGER, err);
            }
            return;
        }
        SessionPhase::Ready => {}
    }

    if let Some(err) = &view.error {
        ui.colored_label(theme::DANGER, err);
    }

    let Some(snapshot) = view.snapshot.as_ref() else {
        ui.label("Waiting for CoolerControl status…");
        return;
    };
    let snapshot = snapshot.clone();

    if view.synced_selection != Some(view.selected) {
        if let Some(channel) = snapshot.channels.get(view.selected) {
            view.name_draft = channel.label.clone();
            if let Some(duty) = channel
                .setting
                .as_ref()
                .and_then(|setting| setting.speed_fixed)
            {
                view.duty_draft = duty;
                view.mode = ModeDraft::Fixed;
            } else if let Some(profile) = &channel.owned_profile {
                view.mode = ModeDraft::Curve;
                if let Some(points) = &profile.speed_profile {
                    view.curve_points = points.clone();
                }
                view.temp_source = profile.temp_source.clone();
            } else {
                view.mode = live_mode(channel);
            }
            view.synced_selection = Some(view.selected);
        }
    }

    draw_bulk_bar(ui, worker, view, &snapshot);
    ui.add_space(theme::SPACE_SM);
    if view.identify_caution_pending {
        ui.colored_label(
            WARN,
            "Identify spins this fan up for a few seconds so you can hear or see which header it is.",
        );
    }
    if let Some(channel) = snapshot.channels.get(view.selected) {
        draw_channel_editor(ui, worker, view, &snapshot, channel);
        ui.add_space(theme::SPACE_SM);
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_channel_cards(ui, worker, view, &snapshot);
        });

    draw_pump_confirm(ui, worker, view);
    draw_identify_caution(ui, worker, view);
}

fn record_history(view: &mut CoolingView, snapshot: &CoolingSnapshot) {
    for channel in &snapshot.channels {
        let key = channel_key(channel);
        if let Some(rpm) = channel.rpm {
            let slot = view.rpm_history.entry(key.clone()).or_default();
            if slot.last().copied() != Some(rpm) || slot.len() < 2 {
                slot.push(rpm);
            }
            if slot.len() > 8 {
                slot.remove(0);
            }
        }
        if let Some(duty) = channel.duty {
            let slot = view.duty_history.entry(key).or_default();
            if slot.last().copied() != Some(duty) || slot.len() < 2 {
                slot.push(duty);
            }
            if slot.len() > 8 {
                slot.remove(0);
            }
        }
    }
    for temp in &snapshot.temps {
        let key = format!("{}/{}", temp.device_uid, temp.name);
        let slot = view.temp_history.entry(key).or_default();
        slot.push(temp.temp);
        if slot.len() > 24 {
            slot.remove(0);
        }
    }
}

pub fn channel_badge(view: &CoolingView, channel: &ChannelLive) -> Option<&'static str> {
    let key = channel_key(channel);
    if let Some(samples) = view.rpm_history.get(&key) {
        if samples.len() >= 3 && samples.iter().all(|rpm| *rpm == 0) {
            return Some("Not connected");
        }
    } else if channel.rpm == Some(0) {
        return Some("Not connected");
    }
    if !channel.controllable {
        return Some("Runs at full power / not controllable");
    }
    if let Some(samples) = view.duty_history.get(&key) {
        if samples.len() >= 3
            && samples
                .windows(2)
                .all(|pair| (pair[0] - pair[1]).abs() < 0.5)
            && samples.last().copied().unwrap_or(0.0) >= 99.0
        {
            return Some("Runs at full power / not controllable");
        }
    }
    None
}

fn draw_bulk_bar(
    ui: &mut egui::Ui,
    worker: &CoolingWorker,
    view: &mut CoolingView,
    snapshot: &CoolingSnapshot,
) {
    theme::panel_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} selected", view.checked.len()));
            if ui.button("Select all").clicked() {
                view.checked = snapshot.channels.iter().map(channel_key).collect();
            }
            if ui.button("Clear").clicked() {
                view.checked.clear();
            }
            ui.separator();
            ui.label("Apply to selected");
            if ui.button("Automatic (BIOS)").clicked() {
                request_apply(worker, view, snapshot, ChannelMode::Bios);
            }
            ui.add(egui::Slider::new(&mut view.duty_draft, 0..=100).text("speed %"));
            if ui.button("Set speed (%)").clicked() {
                request_apply(
                    worker,
                    view,
                    snapshot,
                    ChannelMode::Fixed {
                        duty: view.duty_draft,
                    },
                );
            }
            if ui.button("Follow temperature").clicked() {
                if let Some(temp_source) = view.temp_source.clone() {
                    request_apply(
                        worker,
                        view,
                        snapshot,
                        ChannelMode::Curve {
                            temp_source,
                            points: view.curve_points.clone(),
                        },
                    );
                }
            }
        });
    });
}

fn draw_channel_cards(
    ui: &mut egui::Ui,
    worker: &CoolingWorker,
    view: &mut CoolingView,
    snapshot: &CoolingSnapshot,
) {
    widgets::section_title(ui, "Fans and pumps");
    widgets::muted(
        ui,
        "Every CoolerControl channel is listed, including 0 RPM and automatic headers.",
    );
    if snapshot.channels.is_empty() {
        ui.label("No fan or pump channels reported.");
        return;
    }
    let width = (ui.ctx().content_rect().width() - 48.0).min(ui.available_width());
    let cols = if width < 520.0 {
        1
    } else if width < 780.0 {
        2
    } else if width < 1040.0 {
        3
    } else {
        4
    };
    let card_w = ((width - 12.0 * (cols as f32 - 1.0)) / cols as f32).clamp(180.0, 260.0);
    egui::Grid::new("fan-cards")
        .num_columns(cols)
        .spacing([12.0, 12.0])
        .min_col_width(card_w)
        .show(ui, |ui| {
            for (idx, channel) in snapshot.channels.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    draw_fan_card(ui, worker, view, idx, channel, card_w);
                });
                if (idx + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

fn draw_fan_card(
    ui: &mut egui::Ui,
    worker: &CoolingWorker,
    view: &mut CoolingView,
    idx: usize,
    channel: &ChannelLive,
    card_w: f32,
) {
    let key = channel_key(channel);
    let selected = view.selected == idx;
    let pump = is_pump(channel);
    let response = card_frame(selected).show(ui, |ui| {
        ui.set_width((card_w - 28.0).max(160.0));
        ui.horizontal(|ui| {
            let mut checked = view.checked.iter().any(|item| item == &key);
            if ui.checkbox(&mut checked, "").changed() {
                if checked {
                    if !view.checked.iter().any(|item| item == &key) {
                        view.checked.push(key.clone());
                    }
                } else {
                    view.checked.retain(|item| item != &key);
                }
            }
            ui.vertical(|ui| {
                widgets::nowrap_label(
                    ui,
                    RichText::new(widgets::truncate_label(&channel.label, 18))
                        .size(16.0)
                        .strong(),
                )
                .on_hover_text(&channel.label);
                ui.small(format!("{} · {}", channel.device_name, channel.channel));
            });
            if pump {
                ui.label(RichText::new("PUMP").color(PUMP).strong());
            }
        });
        ui.horizontal(|ui| {
            rpm_gauge(ui, channel.rpm, 3000);
            ui.vertical(|ui| {
                ui.set_min_width(110.0);
                ui.label(format!(
                    "{} RPM",
                    channel
                        .rpm
                        .map(|rpm| rpm.to_string())
                        .unwrap_or_else(|| "—".into())
                ));
                ui.label(format!(
                    "Speed {}",
                    channel
                        .duty
                        .map(|duty| format!("{duty:.0}%"))
                        .unwrap_or_else(|| "—".into())
                ));
                ui.label(mode_label(live_mode(channel)));
                if let Some(badge) = channel_badge(view, channel) {
                    ui.small(badge);
                }
                if let Some(identify) = &view.identify {
                    if identify.key == key {
                        ui.colored_label(WARN, format!("Identify {}s", identify.remaining_s));
                    }
                }
            });
        });
        duty_bar(ui, channel.duty);
        ui.horizontal(|ui| {
            let identifying = view.identify.as_ref().is_some_and(|state| state.key == key);
            let can_identify = channel.controllable && !pump && view.identify.is_none();
            if ui
                .add_enabled(
                    can_identify,
                    egui::Button::new(if identifying {
                        "Identifying…"
                    } else {
                        "Identify"
                    }),
                )
                .clicked()
            {
                if !view.identify_caution_seen {
                    view.identify_caution_pending = true;
                    view.selected = idx;
                } else {
                    start_identify(worker, view, channel);
                }
            }
        });
    });
    if response.response.interact(Sense::click()).clicked() {
        view.selected = idx;
        view.synced_selection = None;
        view.scroll_to_editor = true;
    }
}

fn start_identify(worker: &CoolingWorker, view: &mut CoolingView, channel: &ChannelLive) {
    view.identify = Some(IdentifyState {
        key: channel_key(channel),
        remaining_s: 4,
    });
    if view.demo {
        return;
    }
    worker.identify(channel.device_uid.clone(), channel.channel.clone());
}

fn draw_identify_caution(ui: &mut egui::Ui, worker: &CoolingWorker, view: &mut CoolingView) {
    if !view.identify_caution_pending {
        return;
    }
    egui::Window::new("Identify this fan")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.label("Identify spins this fan up for a few seconds so you can hear or see which header it is.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    view.identify_caution_pending = false;
                }
                if ui.button("Identify").clicked() {
                    view.identify_caution_seen = true;
                    view.identify_caution_pending = false;
                    if let Some(channel) = view
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.channels.get(view.selected))
                        .cloned()
                    {
                        start_identify(worker, view, &channel);
                    }
                }
            });
        });
}

fn draw_channel_editor(
    ui: &mut egui::Ui,
    worker: &CoolingWorker,
    view: &mut CoolingView,
    snapshot: &CoolingSnapshot,
    channel: &ChannelLive,
) {
    theme::panel_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::nowrap_label(
            ui,
            RichText::new(widgets::truncate_label(&channel.label, 28))
                .size(18.0)
                .strong(),
        )
        .on_hover_text(&channel.label);
            if is_pump(channel) {
                ui.label(RichText::new("PUMP").color(PUMP).strong());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Friendly name");
            ui.text_edit_singleline(&mut view.name_draft);
            if ui.button("Save name").clicked() {
                if view.demo {
                    view.error = None;
                } else {
                    worker.rename(
                        channel.device_uid.clone(),
                        channel.channel.clone(),
                        view.name_draft.clone(),
                    );
                }
            }
        });
        let mut pump = channel.pump;
        if ui.checkbox(&mut pump, "This is the pump").changed() {
            if let Some(live) = view
                .snapshot
                .as_mut()
                .and_then(|snapshot| snapshot.channels.get_mut(view.selected))
            {
                live.pump = pump;
            }
            if !view.demo {
                worker.mark_pump(
                    channel.device_uid.clone(),
                    channel.channel.clone(),
                    pump,
                );
            }
        }
        if pump {
            ui.colored_label(
                WARN,
                "This channel is a pump. Keep it at 60% or higher unless you know the loop can take less.",
            );
        }
        if channel.locked_automatic {
            ui.colored_label(
                WARN,
                "This header is locked to Automatic (BIOS). Leave it unmanaged.",
            );
        }
        if !channel.controllable {
            ui.label("This channel is monitor-only.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut view.mode, ModeDraft::Bios, "Automatic (BIOS)");
            ui.selectable_value(&mut view.mode, ModeDraft::Fixed, "Set speed (%)");
            ui.selectable_value(&mut view.mode, ModeDraft::Curve, "Follow temperature");
        });
        match view.mode {
            ModeDraft::Bios => {
                ui.label("Returns the header to firmware control, or CoolerControl unmanaged if reset is unavailable.");
                if ui.button("Apply Automatic (BIOS)").clicked() {
                    request_apply_one(worker, view, channel, ChannelMode::Bios);
                }
            }
            ModeDraft::Fixed => {
                ui.add(
                    egui::Slider::new(&mut view.duty_draft, channel.min_duty..=channel.max_duty)
                        .text("speed %"),
                );
                if ui.button("Apply speed").clicked() {
                    request_apply_one(
                        worker,
                        view,
                        channel,
                        ChannelMode::Fixed {
                            duty: view.duty_draft,
                        },
                    );
                }
            }
            ModeDraft::Curve => {
                ui.horizontal(|ui| {
                    ui.label("Temp source");
                    let selected = view
                        .temp_source
                        .as_ref()
                        .map(|source| format!("{}:{}", source.device_uid, source.temp_name))
                        .unwrap_or_else(|| "(none)".into());
                    egui::ComboBox::from_id_salt("temp-source")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for temp in &snapshot.temps {
                                let source = TempSource {
                                    device_uid: temp.device_uid.clone(),
                                    temp_name: temp.name.clone(),
                                };
                                let label = format!("{} · {}", temp.device_name, temp.label);
                                ui.selectable_value(&mut view.temp_source, Some(source), label);
                            }
                        });
                });
                draw_curve_editor(ui, view, snapshot);
                ui.horizontal(|ui| {
                    if ui.button("Add point").clicked() {
                        view.curve_points.push((60.0, 60));
                        view.curve_points.sort_by(|a, b| {
                            a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
                        });
                    }
                    if ui.button("Remove last").clicked() && view.curve_points.len() > 2 {
                        view.curve_points.pop();
                    }
                    if ui.button("Apply Follow temperature").clicked() {
                        if let Some(temp_source) = view.temp_source.clone() {
                            request_apply_one(
                                worker,
                                view,
                                channel,
                                ChannelMode::Curve {
                                    temp_source,
                                    points: view.curve_points.clone(),
                                },
                            );
                        }
                    }
                });
                ui.small("Drag points to edit the Graph profile. rgb-master only writes profiles whose names start with rgb-master:.");
            }
        }
    });
}

fn request_apply_one(
    worker: &CoolingWorker,
    view: &mut CoolingView,
    channel: &ChannelLive,
    mode: ChannelMode,
) {
    if pump_needs_warning(channel, &mode) {
        view.pending_pump = Some(PendingPumpApply {
            targets: vec![(
                channel.device_uid.clone(),
                channel.channel.clone(),
                channel.label.clone(),
            )],
            mode,
        });
        return;
    }
    apply_now(worker, view, &channel.device_uid, &channel.channel, mode);
}

fn request_apply(
    worker: &CoolingWorker,
    view: &mut CoolingView,
    snapshot: &CoolingSnapshot,
    mode: ChannelMode,
) {
    let targets: Vec<ChannelLive> = snapshot
        .channels
        .iter()
        .filter(|channel| view.checked.iter().any(|key| key == &channel_key(channel)))
        .cloned()
        .collect();
    if targets.is_empty() {
        view.error = Some("Select one or more fan cards first.".into());
        return;
    }
    let risky: Vec<_> = targets
        .iter()
        .filter(|channel| pump_needs_warning(channel, &mode))
        .map(|channel| {
            (
                channel.device_uid.clone(),
                channel.channel.clone(),
                channel.label.clone(),
            )
        })
        .collect();
    if !risky.is_empty() {
        view.pending_pump = Some(PendingPumpApply {
            targets: targets
                .iter()
                .map(|channel| {
                    (
                        channel.device_uid.clone(),
                        channel.channel.clone(),
                        channel.label.clone(),
                    )
                })
                .collect(),
            mode,
        });
        return;
    }
    for channel in targets {
        apply_now(
            worker,
            view,
            &channel.device_uid,
            &channel.channel,
            mode.clone(),
        );
    }
}

fn apply_now(
    worker: &CoolingWorker,
    view: &mut CoolingView,
    device_uid: &str,
    channel: &str,
    mode: ChannelMode,
) {
    if view.demo {
        return;
    }
    worker.apply(device_uid.to_string(), channel.to_string(), mode);
}

fn draw_pump_confirm(ui: &mut egui::Ui, worker: &CoolingWorker, view: &mut CoolingView) {
    let Some(pending) = view.pending_pump.clone() else {
        return;
    };
    egui::Window::new("Pump warning")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.label("A selected channel is a pump.");
            ui.label(
                "Setting a pump below 60% speed, or to Follow temperature, can starve the loop.",
            );
            for (_, _, label) in &pending.targets {
                ui.label(format!("• {label}"));
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    view.pending_pump = None;
                }
                if ui.button("Apply anyway").clicked() {
                    for (device_uid, channel, _) in &pending.targets {
                        apply_now(worker, view, device_uid, channel, pending.mode.clone());
                    }
                    view.pending_pump = None;
                }
            });
        });
}

fn draw_curve_editor(ui: &mut egui::Ui, view: &mut CoolingView, snapshot: &CoolingSnapshot) {
    let size = Vec2::new(ui.available_width().max(520.0), 320.0);
    let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let rect = response.rect.shrink(28.0);
    painter.rect_filled(response.rect, 8.0, Color32::from_rgb(0x10, 0x0E, 0x14));
    painter.rect_stroke(
        response.rect,
        8.0,
        Stroke::new(1.0_f32, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let temp_min = 20.0;
    let temp_max = 100.0;
    for step in 0..=8 {
        let duty = step * 12;
        let y = rect.bottom() - (duty as f32 / 100.0) * rect.height();
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0_f32, Color32::from_gray(40)),
        );
        painter.text(
            Pos2::new(rect.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{duty}"),
            egui::FontId::proportional(11.0),
            MUTED,
        );
    }
    for step in 0..=8 {
        let temp = temp_min + (temp_max - temp_min) * (step as f64 / 8.0);
        let x =
            rect.left() + ((temp - temp_min) / (temp_max - temp_min) * rect.width() as f64) as f32;
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_gray(40)),
        );
        painter.text(
            Pos2::new(x, rect.bottom() + 6.0),
            egui::Align2::CENTER_TOP,
            format!("{temp:.0}°"),
            egui::FontId::proportional(11.0),
            MUTED,
        );
    }
    let to_screen = |temp: f64, duty: u8| {
        let x =
            rect.left() + ((temp - temp_min) / (temp_max - temp_min) * rect.width() as f64) as f32;
        let y = rect.bottom() - (duty as f32 / 100.0) * rect.height();
        Pos2::new(x, y)
    };
    let from_screen = |pos: Pos2| {
        let temp = temp_min
            + ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * (temp_max - temp_min);
        let duty =
            (((rect.bottom() - pos.y) / rect.height()).clamp(0.0, 1.0) * 100.0).round() as u8;
        (temp, duty)
    };
    if let Some(source) = &view.temp_source {
        if let Some(temp) = snapshot
            .temps
            .iter()
            .find(|temp| temp.device_uid == source.device_uid && temp.name == source.temp_name)
        {
            let x = to_screen(temp.temp, 0).x;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(2.0_f32, WARN),
            );
            painter.text(
                Pos2::new(x + 4.0, rect.top() + 4.0),
                egui::Align2::LEFT_TOP,
                format!("{:.1} °C", temp.temp),
                egui::FontId::proportional(12.0),
                WARN,
            );
        }
    }
    if view.curve_points.len() >= 2 {
        let points: Vec<Pos2> = view
            .curve_points
            .iter()
            .map(|(temp, duty)| to_screen(*temp, *duty))
            .collect();
        painter.add(egui::Shape::line(
            points,
            Stroke::new(2.5_f32, ACCENT_HOVER),
        ));
    }
    for (temp, duty) in &view.curve_points {
        let center = to_screen(*temp, *duty);
        painter.circle_filled(center, 7.0, Color32::from_rgb(255, 200, 80));
        painter.text(
            center + egui::vec2(0.0, -12.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{temp:.0}° / {duty}%"),
            egui::FontId::proportional(11.0),
            TEXT,
        );
    }
    if response.drag_started() {
        if let Some(pos) = response.interact_pointer_pos() {
            view.dragging = nearest_point(&view.curve_points, pos, rect, temp_min, temp_max);
        }
    }
    if response.dragged() {
        if let (Some(idx), Some(pos)) = (view.dragging, response.interact_pointer_pos()) {
            if let Some(point) = view.curve_points.get_mut(idx) {
                *point = from_screen(pos);
            }
        }
    }
    if response.drag_stopped() {
        view.curve_points
            .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        view.dragging = None;
    }
}

fn nearest_point(
    points: &[(f64, u8)],
    pos: Pos2,
    rect: Rect,
    temp_min: f64,
    temp_max: f64,
) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .map(|(idx, (temp, duty))| {
            let x = rect.left()
                + ((temp - temp_min) / (temp_max - temp_min) * rect.width() as f64) as f32;
            let y = rect.bottom() - (*duty as f32 / 100.0) * rect.height();
            let dist = (Pos2::new(x, y) - pos).length();
            (idx, dist)
        })
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .filter(|(_, dist)| *dist < 18.0)
        .map(|(idx, _)| idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgb_coolercontrol::ChannelSetting;

    fn channel(label: &str, name: &str) -> ChannelLive {
        ChannelLive {
            device_uid: "dev".into(),
            device_name: "nct6798".into(),
            channel: name.into(),
            label: label.into(),
            rpm: Some(0),
            duty: Some(0.0),
            controllable: true,
            min_duty: 0,
            max_duty: 100,
            setting: Some(ChannelSetting {
                channel_name: name.into(),
                speed_fixed: None,
                profile_uid: Some("0".into()),
            }),
            owned_profile: None,
            pump: label.to_ascii_lowercase().contains("pump")
                || name.to_ascii_lowercase().contains("pump"),
            locked_automatic: false,
        }
    }

    #[test]
    fn pump_mark_comes_from_the_saved_toggle_not_the_channel_name() {
        let mut marked = channel("CPU Fan", "fan1");
        marked.pump = true;
        assert!(is_pump(&marked));
        assert!(!is_pump(&channel("Front Intake", "fan2")));
        assert!(!is_pump(&channel("Fan 7", "fan7")));
    }

    #[test]
    fn pump_warns_below_sixty_fixed_or_on_a_curve() {
        let pump = channel("Pump", "fan7");
        assert!(pump_needs_warning(&pump, &ChannelMode::Fixed { duty: 40 }));
        assert!(!pump_needs_warning(&pump, &ChannelMode::Fixed { duty: 60 }));
        assert!(pump_needs_warning(
            &pump,
            &ChannelMode::Curve {
                temp_source: TempSource {
                    device_uid: "cpu".into(),
                    temp_name: "Tctl".into(),
                },
                points: vec![(30.0, 40), (80.0, 100)],
            }
        ));
        assert!(!pump_needs_warning(&pump, &ChannelMode::Bios));
    }

    #[test]
    fn unmanaged_and_zero_rpm_channels_stay_visible() {
        let idle = channel("Front Intake", "fan2");
        assert_eq!(idle.rpm, Some(0));
        assert_eq!(live_mode(&idle), ModeDraft::Bios);
    }

    #[test]
    fn featured_temps_pick_cpu_gpu_liquid_and_board_from_a_large_sensor_set() {
        let snapshot = crate::demo::demo_cooling_snapshot();
        assert!(snapshot.temps.len() >= 20);
        assert!(snapshot.channels.len() >= 7);
        let featured = featured_temps(&snapshot.temps);
        let kinds: Vec<_> = featured.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            vec![
                FeaturedTemp::Cpu,
                FeaturedTemp::Gpu,
                FeaturedTemp::Liquid,
                FeaturedTemp::Board
            ]
        );
        assert!(snapshot
            .temps
            .iter()
            .any(|temp| temp.label.contains("Peci Agent 0 Calibration")));
    }
}
