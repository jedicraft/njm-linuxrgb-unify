use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use rgb_coolercontrol::{
    ChannelLive, ChannelMode, CoolingSession, CoolingSnapshot, SessionPhase, TempSource,
    DEFAULT_PASSWORD_HINT,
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
    let latest = worker.view();
    view.phase = latest.phase;
    view.snapshot = latest.snapshot;
    if latest.error.is_some() {
        view.error = latest.error;
    }
    if latest.password.is_empty() && matches!(view.phase, SessionPhase::Ready) {
        view.password.clear();
    }

    ui.heading("Cooling");
    ui.small("CoolerControl remains the only process that drives fan hardware. rgb-master never writes PWM.");
    ui.separator();

    match &view.phase {
        SessionPhase::Unavailable { reason } => {
            ui.colored_label(Color32::from_rgb(230, 190, 80), reason);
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
                ui.small("The password is hidden as you type. Nothing is stored except an access token.");
            } else {
                ui.small(format!(
                    "{} character{} entered",
                    view.password.len(),
                    if view.password.len() == 1 { "" } else { "s" }
                ));
            }
            ui.small(format!(
                "The default CoolerControl password is {DEFAULT_PASSWORD_HINT}. rgb-master stores only an access token."
            ));
            if let Some(err) = &view.error {
                ui.colored_label(Color32::LIGHT_RED, err);
            }
            return;
        }
        SessionPhase::Ready => {}
    }

    if let Some(err) = &view.error {
        ui.colored_label(Color32::LIGHT_RED, err);
    }

    let Some(snapshot) = view.snapshot.clone() else {
        ui.label("Waiting for CoolerControl status…");
        return;
    };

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
                view.mode = ModeDraft::Bios;
            }
            view.synced_selection = Some(view.selected);
        }
    }

    ui.columns(2, |columns| {
        columns[0].label("Temperatures");
        for temp in &snapshot.temps {
            columns[0].label(format!(
                "{} · {}: {:.1} °C",
                temp.device_name, temp.label, temp.temp
            ));
        }
        columns[0].separator();
        columns[0].label("Channels");
        for (idx, channel) in snapshot.channels.iter().enumerate() {
            let rpm = channel
                .rpm
                .map(|value| format!("{value} rpm"))
                .unwrap_or_else(|| "— rpm".into());
            let duty = channel
                .duty
                .map(|value| format!("{value:.0}%"))
                .unwrap_or_else(|| "—".into());
            let label = format!(
                "{} · {}  {rpm}  {duty}",
                channel.device_name, channel.label
            );
            if columns[0]
                .selectable_label(view.selected == idx, label)
                .clicked()
            {
                view.selected = idx;
                view.synced_selection = None;
            }
        }
        if snapshot.channels.is_empty() {
            columns[0].label("No controllable fan channels reported.");
        }

        let Some(channel) = snapshot.channels.get(view.selected).cloned() else {
            columns[1].label("Select a channel.");
            return;
        };
        draw_channel_editor(&mut columns[1], worker, view, &snapshot, &channel);
    });
}

fn draw_channel_editor(
    ui: &mut egui::Ui,
    worker: &CoolingWorker,
    view: &mut CoolingView,
    snapshot: &CoolingSnapshot,
    channel: &ChannelLive,
) {
    ui.heading(format!("{} · {}", channel.device_name, channel.channel));
    ui.horizontal(|ui| {
        ui.label("Friendly name");
        ui.text_edit_singleline(&mut view.name_draft);
        if ui.button("Save name").clicked() {
            worker.rename(
                channel.device_uid.clone(),
                channel.channel.clone(),
                view.name_draft.clone(),
            );
        }
    });
    ui.label(format!(
        "Live: {}  {}",
        channel
            .rpm
            .map(|rpm| format!("{rpm} rpm"))
            .unwrap_or_else(|| "no rpm".into()),
        channel
            .duty
            .map(|duty| format!("{duty:.0}% duty"))
            .unwrap_or_else(|| "no duty".into())
    ));
    if !channel.controllable {
        ui.label("This channel is monitor-only.");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut view.mode, ModeDraft::Bios, "BIOS / unmanaged");
        ui.selectable_value(&mut view.mode, ModeDraft::Fixed, "Fixed duty");
        ui.selectable_value(&mut view.mode, ModeDraft::Curve, "Curve");
    });
    match view.mode {
        ModeDraft::Bios => {
            ui.label("Returns the header to firmware control, or CoolerControl unmanaged if reset is unavailable.");
            if ui.button("Apply BIOS / unmanaged").clicked() {
                worker.apply(
                    channel.device_uid.clone(),
                    channel.channel.clone(),
                    ChannelMode::Bios,
                );
            }
        }
        ModeDraft::Fixed => {
            ui.add(
                egui::Slider::new(&mut view.duty_draft, channel.min_duty..=channel.max_duty)
                    .text("duty %"),
            );
            if ui.button("Apply fixed duty").clicked() {
                worker.apply(
                    channel.device_uid.clone(),
                    channel.channel.clone(),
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
            draw_curve_editor(ui, view);
            ui.horizontal(|ui| {
                if ui.button("Add point").clicked() {
                    view.curve_points.push((60.0, 60));
                    view.curve_points
                        .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                }
                if ui.button("Remove last").clicked() && view.curve_points.len() > 2 {
                    view.curve_points.pop();
                }
                if ui.button("Apply curve").clicked() {
                    if let Some(temp_source) = view.temp_source.clone() {
                        worker.apply(
                            channel.device_uid.clone(),
                            channel.channel.clone(),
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
}

fn draw_curve_editor(ui: &mut egui::Ui, view: &mut CoolingView) {
    let size = Vec2::new(420.0, 220.0);
    let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, Color32::from_gray(24));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, Color32::from_gray(80)),
        egui::StrokeKind::Inside,
    );
    let temp_min = 20.0;
    let temp_max = 100.0;
    let to_screen = |temp: f64, duty: u8| {
        let x = rect.left()
            + ((temp - temp_min) / (temp_max - temp_min) * rect.width() as f64) as f32;
        let y = rect.bottom() - (duty as f32 / 100.0) * rect.height();
        Pos2::new(x, y)
    };
    let from_screen = |pos: Pos2| {
        let temp = temp_min
            + ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * (temp_max - temp_min);
        let duty = (((rect.bottom() - pos.y) / rect.height()).clamp(0.0, 1.0) * 100.0).round() as u8;
        (temp, duty)
    };
    if view.curve_points.len() >= 2 {
        let points: Vec<Pos2> = view
            .curve_points
            .iter()
            .map(|(temp, duty)| to_screen(*temp, *duty))
            .collect();
        painter.add(egui::Shape::line(
            points,
            Stroke::new(2.0_f32, Color32::from_rgb(80, 180, 255)),
        ));
    }
    for (idx, (temp, duty)) in view.curve_points.iter().enumerate() {
        let center = to_screen(*temp, *duty);
        painter.circle_filled(center, 6.0, Color32::from_rgb(255, 200, 80));
        let _ = idx;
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
