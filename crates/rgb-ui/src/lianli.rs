//! Lian Li AIO tab. The UI talks only to rgb-masterd.

use crate::theme::{self, PUMP, TEXT, WARN};
use crate::widgets::{self, rpm_gauge};
use eframe::egui::{self, Color32, RichText};
use rgb_core::ipc::DaemonRequest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum SpeedWrite {
    Automatic,
    Fixed { percent: u8 },
    Curve {
        points: Vec<(f32, f32)>,
        #[serde(default)]
        temp_source: Option<Value>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AioPatch {
    pub device_id: String,
    #[serde(default)]
    pub pump: Option<SpeedWrite>,
    #[serde(default)]
    pub fans: Option<SpeedWrite>,
    #[serde(default)]
    pub brightness: Option<u8>,
    #[serde(default)]
    pub rotation: Option<u8>,
    #[serde(default)]
    pub theme_index: Option<u8>,
    #[serde(default)]
    pub str_color: Option<[u8; 4]>,
    #[serde(default)]
    pub val_color: Option<[u8; 4]>,
    #[serde(default)]
    pub lcd_type: Option<String>,
    #[serde(default)]
    pub lcd_path: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelLive {
    pub label: String,
    pub rpm: Option<u16>,
    pub mode: String,
    pub percent: Option<u8>,
    pub curve_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LcdLive {
    pub media_type: String,
    pub path: Option<String>,
    pub brightness: u8,
    pub rotation: u8,
    pub theme_index: u8,
    pub template_id: Option<String>,
    pub str_color: [u8; 4],
    pub val_color: [u8; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedItem {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorChoice {
    pub label: String,
    pub source: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AioSnapshot {
    pub available: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub pump_floor: u8,
    #[serde(default)]
    pub pump: Option<ChannelLive>,
    #[serde(default)]
    pub fans: Vec<ChannelLive>,
    #[serde(default)]
    pub liquid_c: Option<f32>,
    #[serde(default)]
    pub lcd: Option<LcdLive>,
    #[serde(default)]
    pub templates: Vec<NamedItem>,
    #[serde(default)]
    pub sensors: Vec<SensorChoice>,
    #[serde(default)]
    pub curves: Vec<(f32, f32)>,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub media_error: Option<String>,
}

impl AioSnapshot {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
            device_id: String::new(),
            name: String::new(),
            pump_floor: 50,
            pump: None,
            fans: Vec::new(),
            liquid_c: None,
            lcd: None,
            templates: Vec::new(),
            sensors: Vec::new(),
            curves: Vec::new(),
            generation: 0,
            media_error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeDraft {
    Automatic,
    Fixed,
    Curve,
}

impl ModeDraft {
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Fixed => "Set speed (%)",
            Self::Curve => "Follow temperature",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LianLiView {
    pub snapshot: AioSnapshot,
    pub error: Option<String>,
    pub demo: bool,
    pub fan_mode: ModeDraft,
    pub pump_mode: ModeDraft,
    pub fan_percent: u8,
    pub pump_percent: u8,
    pub curve_points: Vec<(f32, f32)>,
    pub brightness: u8,
    pub rotation: u8,
    pub theme_index: u8,
    pub str_color: [u8; 4],
    pub val_color: [u8; 4],
    pub media_path: String,
    pub media_type: String,
    pub pending_pump: Option<SpeedWrite>,
    pub media_offer_copy: bool,
    pub synced: bool,
}

impl Default for LianLiView {
    fn default() -> Self {
        Self {
            snapshot: AioSnapshot::unavailable("Looking for lian-li-linux…"),
            error: None,
            demo: false,
            fan_mode: ModeDraft::Automatic,
            pump_mode: ModeDraft::Automatic,
            fan_percent: 40,
            pump_percent: 70,
            curve_points: vec![(30.0, 30.0), (50.0, 50.0), (70.0, 80.0), (85.0, 100.0)],
            brightness: 46,
            rotation: 0,
            theme_index: 0,
            str_color: [90, 35, 120, 255],
            val_color: [90, 35, 120, 255],
            media_path: String::new(),
            media_type: "video".into(),
            pending_pump: None,
            media_offer_copy: false,
            synced: false,
        }
    }
}

enum Command {
    Write(AioPatch),
    CheckMedia { path: String, media_type: String },
    ImportMedia { path: String },
    RetryMedia,
}

#[derive(Clone)]
pub struct LianLiWorker {
    tx: Sender<Command>,
    snapshot: Arc<Mutex<LianLiView>>,
}

impl LianLiWorker {
    pub fn spawn(client: crate::Client) -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(LianLiView::default()));
        let worker_snapshot = snapshot.clone();
        thread::spawn(move || {
            let mut last_poll = Instant::now() - Duration::from_secs(2);
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Command::Write(patch)) => {
                        match client.request(&DaemonRequest::LianliAioWrite {
                            patch: serde_json::to_value(&patch).unwrap_or(json!({})),
                        }) {
                            Ok(data) => apply_snapshot(&worker_snapshot, data),
                            Err(err) => {
                                tracing::warn!(error = %err, "lianli-aio-write failed");
                                worker_snapshot.lock().unwrap().error = Some(err.to_string());
                            }
                        }
                    }
                    Ok(Command::CheckMedia { path, media_type }) => {
                        tracing::info!(path = %path, media_type = %media_type, "checking LCD media access");
                        match client.request(&DaemonRequest::LianliCheckMedia {
                            path: path.clone(),
                            media_type: media_type.clone(),
                        }) {
                            Ok(data) => {
                                let readable = data
                                    .get("readable")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                tracing::info!(path = %path, readable, "CheckMediaAccess result");
                                let mut view = worker_snapshot.lock().unwrap();
                                if readable {
                                    let device_id = view.snapshot.device_id.clone();
                                    drop(view);
                                    tracing::info!(path = %path, media_type = %media_type, "applying LCD media");
                                    match client.request(&DaemonRequest::LianliAioWrite {
                                        patch: json!({
                                            "device_id": device_id,
                                            "lcd_type": media_type,
                                            "lcd_path": path
                                        }),
                                    }) {
                                        Ok(written) => apply_snapshot(&worker_snapshot, written),
                                        Err(err) => {
                                            tracing::warn!(error = %err, "LCD media write failed");
                                            worker_snapshot.lock().unwrap().error =
                                                Some(err.to_string());
                                        }
                                    }
                                } else {
                                    view.media_offer_copy = true;
                                    view.error = data
                                        .get("message")
                                        .and_then(|v| v.as_str())
                                        .map(str::to_string)
                                        .or_else(|| {
                                            Some(
                                                "lianli-daemon cannot read that file. Copy it to the LCD media folder?"
                                                    .into(),
                                            )
                                        });
                                }
                            }
                            Err(err) => worker_snapshot.lock().unwrap().error = Some(err.to_string()),
                        }
                    }
                    Ok(Command::ImportMedia { path }) => {
                        match client.request(&DaemonRequest::LianliImportMedia { path }) {
                            Ok(data) => {
                                if let Some(dest) = data.get("path").and_then(|v| v.as_str()) {
                                    worker_snapshot.lock().unwrap().media_path = dest.to_string();
                                    worker_snapshot.lock().unwrap().media_offer_copy = false;
                                    let media_type =
                                        worker_snapshot.lock().unwrap().media_type.clone();
                                    let _ = tx_check(&client, dest, &media_type, &worker_snapshot);
                                }
                            }
                            Err(err) => worker_snapshot.lock().unwrap().error = Some(err.to_string()),
                        }
                    }
                    Ok(Command::RetryMedia) => {
                        if let Err(err) = client.request(&DaemonRequest::LianliRetryMedia) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if last_poll.elapsed() >= Duration::from_millis(1000) {
                    match client.request(&DaemonRequest::LianliAio) {
                        Ok(data) => apply_snapshot(&worker_snapshot, data),
                        Err(err) => {
                            let mut view = worker_snapshot.lock().unwrap();
                            view.snapshot = AioSnapshot::unavailable(err.to_string());
                        }
                    }
                    last_poll = Instant::now();
                }
            }
        });
        Self { tx, snapshot }
    }

    pub fn view(&self) -> LianLiView {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn write(&self, patch: AioPatch) {
        let _ = self.tx.send(Command::Write(patch));
    }

    pub fn check_media(&self, path: String, media_type: String) {
        let _ = self.tx.send(Command::CheckMedia { path, media_type });
    }

    pub fn import_media(&self, path: String) {
        let _ = self.tx.send(Command::ImportMedia { path });
    }

    pub fn retry_media(&self) {
        let _ = self.tx.send(Command::RetryMedia);
    }
}

fn tx_check(
    client: &crate::Client,
    path: &str,
    media_type: &str,
    snapshot: &Arc<Mutex<LianLiView>>,
) -> anyhow::Result<()> {
    let data = client.request(&DaemonRequest::LianliCheckMedia {
        path: path.to_string(),
        media_type: media_type.to_string(),
    })?;
    if data.get("readable").and_then(|v| v.as_bool()) == Some(true) {
        let device_id = snapshot.lock().unwrap().snapshot.device_id.clone();
        let written = client.request(&DaemonRequest::LianliAioWrite {
            patch: json!({
                "device_id": device_id,
                "lcd_type": media_type,
                "lcd_path": path
            }),
        })?;
        apply_snapshot(snapshot, written);
    }
    Ok(())
}

fn apply_snapshot(slot: &Arc<Mutex<LianLiView>>, data: Value) {
    if let Ok(snapshot) = serde_json::from_value::<AioSnapshot>(data) {
        let mut view = slot.lock().unwrap();
        if !view.synced {
            sync_drafts(&mut view, &snapshot);
            view.synced = true;
        }
        view.snapshot = snapshot;
    }
}

fn sync_drafts(view: &mut LianLiView, snapshot: &AioSnapshot) {
    if let Some(fan) = snapshot.fans.first() {
        view.fan_mode = mode_from(&fan.mode);
        if let Some(percent) = fan.percent {
            view.fan_percent = percent;
        }
    }
    if let Some(pump) = &snapshot.pump {
        view.pump_mode = mode_from(&pump.mode);
        view.pump_percent = pump.percent.unwrap_or(snapshot.pump_floor.max(70));
        if view.pump_percent < snapshot.pump_floor {
            view.pump_percent = snapshot.pump_floor;
        }
    }
    if !snapshot.curves.is_empty() {
        view.curve_points = snapshot.curves.clone();
    }
    if let Some(lcd) = &snapshot.lcd {
        view.brightness = lcd.brightness;
        view.rotation = lcd.rotation;
        view.theme_index = lcd.theme_index;
        view.str_color = lcd.str_color;
        view.val_color = lcd.val_color;
        view.media_type = lcd.media_type.clone();
        view.media_path = lcd.path.clone().unwrap_or_default();
    }
}

fn mode_from(mode: &str) -> ModeDraft {
    match mode {
        "fixed" => ModeDraft::Fixed,
        "curve" => ModeDraft::Curve,
        _ => ModeDraft::Automatic,
    }
}

pub fn demo_aio_snapshot() -> AioSnapshot {
    AioSnapshot {
        available: true,
        reason: None,
        device_id: "hid:0416:7395:1-10.1".into(),
        name: "Galahad II Vision AIO".into(),
        pump_floor: 20,
        pump: Some(ChannelLive {
            label: "AIO pump".into(),
            rpm: Some(2460),
            mode: "automatic".into(),
            percent: None,
            curve_name: None,
        }),
        fans: vec![ChannelLive {
            label: "AIO fan 1".into(),
            rpm: Some(1180),
            mode: "automatic".into(),
            percent: None,
            curve_name: None,
        }],
        liquid_c: Some(32.4),
        lcd: Some(LcdLive {
            media_type: "video".into(),
            path: Some("loop.mp4".into()),
            brightness: 46,
            rotation: 0,
            theme_index: 0,
            template_id: None,
            str_color: [90, 35, 120, 255],
            val_color: [90, 35, 120, 255],
        }),
        templates: vec![NamedItem {
            id: "clock".into(),
            name: "Clock".into(),
        }],
        sensors: Vec::new(),
        curves: vec![(30.0, 30.0), (50.0, 50.0), (70.0, 80.0), (85.0, 100.0)],
        generation: 1,
        media_error: None,
    }
}

pub fn draw_lianli(ui: &mut egui::Ui, worker: &LianLiWorker, view: &mut LianLiView) {
    if !view.demo {
        let latest = worker.view();
        view.snapshot = latest.snapshot;
        view.error = latest.error;
        view.media_offer_copy = latest.media_offer_copy;
        if !view.synced && view.snapshot.available {
            sync_drafts(view, &view.snapshot.clone());
            view.synced = true;
        }
        if !latest.media_path.is_empty() && latest.media_path != view.media_path {
            view.media_path = latest.media_path;
        }
        if view.media_path.is_empty() {
            if let Some(path) = view.snapshot.lcd.as_ref().and_then(|lcd| lcd.path.clone()) {
                view.media_path = path;
            }
        }
    }

    widgets::section_title(ui, "Lian Li");
    widgets::muted(
        ui,
        "Galahad II Vision fans, pump, and LCD. lianli-daemon stays the only writer.",
    );
    ui.add_space(theme::SPACE_SM);

    if !view.snapshot.available {
        ui.colored_label(
            WARN,
            view.snapshot
                .reason
                .clone()
                .unwrap_or_else(|| "lian-li-linux is not installed or the service is stopped.".into()),
        );
        ui.label("Lighting, CoolerControl fans, and temperatures keep working.");
        return;
    }

    if let Some(err) = &view.error {
        ui.colored_label(theme::DANGER, err);
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_live(ui, view);
            ui.add_space(theme::SPACE_MD);
            draw_speeds(ui, worker, view);
            ui.add_space(theme::SPACE_MD);
            draw_lcd(ui, worker, view);
        });
    draw_pump_confirm(ui, worker, view);
}

fn draw_live(ui: &mut egui::Ui, view: &LianLiView) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, &view.snapshot.name);
        ui.horizontal_wrapped(|ui| {
            if let Some(liquid) = view.snapshot.liquid_c {
                widgets::temp_chip(ui, "Liquid", &format!("{liquid:.1} °C"), "AIO coolant");
            }
            if let Some(pump) = &view.snapshot.pump {
                ui.horizontal(|ui| {
                    rpm_gauge(ui, pump.rpm.map(u32::from), 3600);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Pump").color(PUMP).strong());
                        ui.label(format!(
                            "{} RPM",
                            pump.rpm.map(|rpm| rpm.to_string()).unwrap_or_else(|| "—".into())
                        ));
                    });
                });
            }
            for fan in &view.snapshot.fans {
                ui.horizontal(|ui| {
                    rpm_gauge(ui, fan.rpm.map(u32::from), 2500);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&fan.label).strong());
                        ui.label(format!(
                            "{} RPM",
                            fan.rpm.map(|rpm| rpm.to_string()).unwrap_or_else(|| "—".into())
                        ));
                    });
                });
            }
        });
    });
}

fn draw_speeds(ui: &mut egui::Ui, worker: &LianLiWorker, view: &mut LianLiView) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "AIO fans and pump");
        widgets::muted(ui, "The percentage is fan power. The RPM shown is the result.");
        ui.add_space(theme::SPACE_SM);
        draw_channel_editor(
            ui,
            worker,
            view,
            false,
            "Radiator fans",
            view.fan_mode,
            view.fan_percent,
        );
        ui.add_space(theme::SPACE_SM);
        ui.colored_label(
            WARN,
            format!(
                "The pump cannot stop. Speeds below {}% are blocked.",
                view.snapshot.pump_floor
            ),
        );
        draw_channel_editor(
            ui,
            worker,
            view,
            true,
            "Pump",
            view.pump_mode,
            view.pump_percent,
        );
    });
}

fn draw_channel_editor(
    ui: &mut egui::Ui,
    worker: &LianLiWorker,
    view: &mut LianLiView,
    pump: bool,
    title: &str,
    _mode: ModeDraft,
    _percent: u8,
) {
    ui.label(RichText::new(title).strong().color(if pump { PUMP } else { TEXT }));
    let mode = if pump {
        &mut view.pump_mode
    } else {
        &mut view.fan_mode
    };
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(mode, ModeDraft::Automatic, ModeDraft::Automatic.label());
        ui.selectable_value(mode, ModeDraft::Fixed, ModeDraft::Fixed.label());
        ui.selectable_value(mode, ModeDraft::Curve, ModeDraft::Curve.label());
    });
    let selected = if pump { view.pump_mode } else { view.fan_mode };
    match selected {
        ModeDraft::Automatic => {
            widgets::muted(ui, "Leaves this channel to the cooler firmware.");
            if ui.button(format!("Apply Automatic for {title}")).clicked() {
                submit_speed(worker, view, pump, SpeedWrite::Automatic);
            }
        }
        ModeDraft::Fixed => {
            let floor = if pump { view.snapshot.pump_floor } else { 0 };
            let percent = if pump {
                &mut view.pump_percent
            } else {
                &mut view.fan_percent
            };
            ui.add(egui::Slider::new(percent, floor..=100).text("speed %"));
            if ui.button(format!("Apply speed for {title}")).clicked() {
                let value = if pump {
                    view.pump_percent.max(view.snapshot.pump_floor)
                } else {
                    view.fan_percent
                };
                submit_speed(worker, view, pump, SpeedWrite::Fixed { percent: value });
            }
        }
        ModeDraft::Curve => {
            for point in &mut view.curve_points {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut point.0).suffix(" °C").speed(0.5));
                    ui.add(egui::DragValue::new(&mut point.1).suffix(" %").speed(1.0));
                });
            }
            if ui.button(format!("Apply Follow temperature for {title}")).clicked() {
                submit_speed(
                    worker,
                    view,
                    pump,
                    SpeedWrite::Curve {
                        points: view.curve_points.clone(),
                        temp_source: view.snapshot.sensors.first().map(|sensor| sensor.source.clone()),
                    },
                );
            }
        }
    }
}

fn submit_speed(worker: &LianLiWorker, view: &mut LianLiView, pump: bool, speed: SpeedWrite) {
    if pump {
        if let SpeedWrite::Fixed { percent } = speed {
            let current = view
                .snapshot
                .pump
                .as_ref()
                .and_then(|pump| pump.percent)
                .unwrap_or(100);
            if percent < current || percent < 60 {
                view.pending_pump = Some(SpeedWrite::Fixed { percent });
                return;
            }
        } else if matches!(speed, SpeedWrite::Curve { .. }) {
            view.pending_pump = Some(speed);
            return;
        }
    }
    apply_speed(worker, view, pump, speed);
}

fn apply_speed(worker: &LianLiWorker, view: &LianLiView, pump: bool, speed: SpeedWrite) {
    if view.demo {
        return;
    }
    let mut patch = AioPatch {
        device_id: view.snapshot.device_id.clone(),
        ..AioPatch::default()
    };
    if pump {
        patch.pump = Some(speed);
    } else {
        patch.fans = Some(speed);
    }
    worker.write(patch);
}

fn draw_pump_confirm(ui: &mut egui::Ui, worker: &LianLiWorker, view: &mut LianLiView) {
    let Some(pending) = view.pending_pump.clone() else {
        return;
    };
    egui::Window::new("Lower pump speed?")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.label("Lowering the pump can reduce coolant flow. Confirm before applying.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    view.pending_pump = None;
                }
                if ui.button("Apply").clicked() {
                    apply_speed(worker, view, true, pending);
                    view.pending_pump = None;
                }
            });
        });
}

fn draw_lcd(ui: &mut egui::Ui, worker: &LianLiWorker, view: &mut LianLiView) {
    theme::panel_frame().show(ui, |ui| {
        widgets::section_title(ui, "LCD");
        if let Some(lcd) = &view.snapshot.lcd {
            ui.label(format!(
                "Now playing: {} {}",
                lcd.media_type,
                lcd.path.clone().unwrap_or_else(|| "(none)".into())
            ));
        }
        if let Some(err) = &view.snapshot.media_error {
            ui.colored_label(WARN, err);
            if ui.button("Retry media").clicked() && !view.demo {
                worker.retry_media();
            }
        }
        ui.horizontal(|ui| {
            ui.label("Media path");
            ui.text_edit_singleline(&mut view.media_path);
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut view.media_type, "image".into(), "Image");
            ui.selectable_value(&mut view.media_type, "video".into(), "Video");
            ui.selectable_value(&mut view.media_type, "gif".into(), "GIF");
            if ui.button("Browse").clicked() {
                if let Some(path) = pick_media_file() {
                    view.media_path = path;
                }
            }
            if ui.button("Apply media").clicked() && !view.demo {
                if view.media_path.trim().is_empty() {
                    view.error = Some("Choose a media file before applying.".into());
                } else {
                    worker.check_media(view.media_path.clone(), view.media_type.clone());
                }
            }
        });
        if view.media_offer_copy {
            ui.colored_label(
                WARN,
                "User lianli cannot read that file. Copy it to /var/lib/rgb-master/lcd-media and play the copy?",
            );
            if ui.button("Copy for LCD").clicked() && !view.demo {
                worker.import_media(view.media_path.clone());
            }
        }
        ui.add(egui::Slider::new(&mut view.brightness, 0..=100).text("Brightness %"));
        ui.horizontal(|ui| {
            ui.label("Rotation");
            for (value, label) in [(0, "0°"), (1, "90°"), (2, "180°"), (3, "270°")] {
                ui.selectable_value(&mut view.rotation, value, label);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Theme");
            egui::ComboBox::from_id_salt("aio-theme")
                .selected_text(format!("Theme {}", view.theme_index))
                .show_ui(ui, |ui| {
                    for index in 0..=12 {
                        ui.selectable_value(&mut view.theme_index, index, format!("Theme {index}"));
                    }
                });
            if !view.snapshot.templates.is_empty() {
                ui.label("Template");
                let selected = view
                    .snapshot
                    .lcd
                    .as_ref()
                    .and_then(|lcd| lcd.template_id.clone())
                    .unwrap_or_else(|| "(none)".into());
                egui::ComboBox::from_id_salt("aio-template")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for template in &view.snapshot.templates {
                            if ui.button(&template.name).clicked() && !view.demo {
                                worker.write(AioPatch {
                                    device_id: view.snapshot.device_id.clone(),
                                    template_id: Some(template.id.clone()),
                                    lcd_type: Some("custom".into()),
                                    ..AioPatch::default()
                                });
                            }
                        }
                    });
            }
        });
        color_row(ui, "Text color", &mut view.str_color);
        color_row(ui, "Value color", &mut view.val_color);
        if ui.button("Apply LCD settings").clicked() && !view.demo {
            worker.write(AioPatch {
                device_id: view.snapshot.device_id.clone(),
                brightness: Some(view.brightness),
                rotation: Some(view.rotation),
                theme_index: Some(view.theme_index),
                str_color: Some(view.str_color),
                val_color: Some(view.val_color),
                ..AioPatch::default()
            });
        }
    });
}

fn color_row(ui: &mut egui::Ui, label: &str, color: &mut [u8; 4]) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut rgb = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
        if ui.color_edit_button_srgba(&mut rgb).changed() {
            *color = [rgb.r(), rgb.g(), rgb.b(), rgb.a()];
        }
    });
}

fn pick_media_file() -> Option<String> {
    for (bin, args) in [
        (
            "zenity",
            vec![
                "--file-selection",
                "--title=Choose LCD media",
                "--file-filter=Media | *.png *.jpg *.jpeg *.gif *.mp4 *.webm *.avi",
            ],
        ),
        (
            "kdialog",
            vec!["--getopenfilename", ".", "*.png *.jpg *.gif *.mp4"],
        ),
    ] {
        if let Ok(output) = std::process::Command::new(bin).args(args).output() {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }
    }
    None
}

pub fn compare_rpm(channel: &rgb_coolercontrol::ChannelLive, aio: &AioSnapshot) -> Option<u16> {
    if !aio.available {
        return None;
    }
    let device = format!("{} {}", channel.device_uid, channel.device_name).to_ascii_lowercase();
    let header = channel.channel.to_ascii_lowercase();
    let label = channel.label.to_ascii_lowercase();
    let superio = device.contains("nct6798");
    if channel.pump || label.contains("aio pump") || (superio && header == "fan7") {
        return aio.pump.as_ref().and_then(|pump| pump.rpm);
    }
    if label.contains("cpu fan") || (superio && header == "fan2") {
        return aio.fans.first().and_then(|fan| fan.rpm);
    }
    None
}
