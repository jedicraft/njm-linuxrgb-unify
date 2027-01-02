//! Lian Li AIO tab. The UI talks only to rgb-masterd.

use crate::theme::{self, PUMP, TEXT, WARN};
use crate::widgets::{self, rpm_gauge};
use eframe::egui::{self, Color32, RichText};
use rgb_core::ipc::DaemonRequest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, TryRecvError};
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
    /// Set only after a successful import. The UI draft adopts this path once.
    pub staged_media_path: Option<String>,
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
            staged_media_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PickerOutcome {
    Picked { picker: &'static str, path: String },
    Cancelled { picker: &'static str },
    Failed(String),
}

struct MediaPicker {
    tx: Sender<PickerOutcome>,
    rx: Mutex<mpsc::Receiver<PickerOutcome>>,
    busy: AtomicBool,
}

impl MediaPicker {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx: Mutex::new(rx),
            busy: AtomicBool::new(false),
        }
    }

    fn start(&self) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let tx = self.tx.clone();
        thread::spawn(move || {
            let outcome = pick_media_file();
            let _ = tx.send(outcome);
        });
    }

    fn poll(&self) -> Option<PickerOutcome> {
        match self.rx.lock().unwrap().try_recv() {
            Ok(outcome) => {
                self.busy.store(false, Ordering::SeqCst);
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.busy.store(false, Ordering::SeqCst);
                Some(PickerOutcome::Failed(
                    "The file picker stopped before it returned a file.".into(),
                ))
            }
        }
    }

    fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

enum Command {
    Write(AioPatch),
    Brightness(u8),
    CheckMedia { path: String, media_type: String },
    ImportMedia { path: String },
    RetryMedia,
}

pub struct LianLiWorker {
    tx: Sender<Command>,
    snapshot: Arc<Mutex<LianLiView>>,
    picker: MediaPicker,
}

impl LianLiWorker {
    pub fn spawn(client: crate::Client) -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(LianLiView::default()));
        let worker_snapshot = snapshot.clone();
        thread::spawn(move || {
            let mut last_poll = Instant::now() - Duration::from_secs(2);
            let mut pending_brightness: Option<(u8, Instant)> = None;
            let mut last_media: Option<(String, String)> = None;
            loop {
                if let Some((brightness, queued_at)) = pending_brightness {
                    if queued_at.elapsed() >= Duration::from_millis(200) {
                        pending_brightness = None;
                        let device_id = worker_snapshot.lock().unwrap().snapshot.device_id.clone();
                        if !device_id.is_empty() {
                            let _ = client.request(&DaemonRequest::LianliAioWrite {
                                patch: json!({
                                    "device_id": device_id,
                                    "brightness": brightness
                                }),
                            });
                        }
                    }
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Command::Brightness(brightness)) => {
                        pending_brightness = Some((brightness, Instant::now()));
                    }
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
                                    let already = last_media.as_ref().is_some_and(|(last_path, last_type)| {
                                        last_path == &path && last_type == &media_type
                                    }) || view.snapshot.lcd.as_ref().is_some_and(|lcd| {
                                        lcd.path.as_deref() == Some(path.as_str())
                                            && lcd.media_type == media_type
                                    });
                                    if already {
                                        tracing::info!(path = %path, "skipping identical LCD media write");
                                        continue;
                                    }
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
                                        Ok(written) => {
                                            last_media = Some((path.clone(), media_type.clone()));
                                            apply_snapshot(&worker_snapshot, written);
                                        }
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
                                    {
                                        let mut view = worker_snapshot.lock().unwrap();
                                        view.staged_media_path = Some(dest.to_string());
                                        view.media_offer_copy = false;
                                    }
                                    let media_type = media_type_from_path(dest)
                                        .unwrap_or_else(|| {
                                            worker_snapshot.lock().unwrap().media_type.clone()
                                        });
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
        Self {
            tx,
            snapshot,
            picker: MediaPicker::new(),
        }
    }

    pub fn view(&self) -> LianLiView {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn write(&self, patch: AioPatch) {
        let _ = self.tx.send(Command::Write(patch));
    }

    pub fn set_brightness(&self, brightness: u8) {
        let _ = self.tx.send(Command::Brightness(brightness));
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
        let view = snapshot.lock().unwrap();
        let already = view.snapshot.lcd.as_ref().is_some_and(|lcd| {
            lcd.path.as_deref() == Some(path) && lcd.media_type == media_type
        });
        let device_id = view.snapshot.device_id.clone();
        drop(view);
        if already {
            return Ok(());
        }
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

/// Copy live snapshot fields into the tab without replacing the media draft.
pub fn refresh_lianli_view(view: &mut LianLiView, latest: &LianLiView) {
    view.snapshot = latest.snapshot.clone();
    if latest.error.is_some() {
        view.error = latest.error.clone();
    }
    view.media_offer_copy = latest.media_offer_copy;
    if let Some(path) = latest.staged_media_path.clone() {
        if view.staged_media_path.as_ref() != Some(&path) {
            apply_media_draft(view, path.clone());
            view.staged_media_path = Some(path);
            view.media_offer_copy = false;
        }
    }
    if !view.synced && view.snapshot.available {
        sync_drafts(view, &view.snapshot.clone());
        view.synced = true;
    }
}

pub fn apply_media_draft(view: &mut LianLiView, path: String) {
    if let Some(media_type) = media_type_from_path(&path) {
        view.media_type = media_type;
    }
    view.media_path = path;
    view.media_offer_copy = false;
}

pub fn media_type_from_path(path: &str) -> Option<String> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "webm" | "avi" => Some("video".into()),
        "gif" => Some("gif".into()),
        "png" | "jpg" | "jpeg" => Some("image".into()),
        _ => None,
    }
}

pub fn draw_lianli(ui: &mut egui::Ui, worker: &LianLiWorker, view: &mut LianLiView) {
    if !view.demo {
        refresh_lianli_view(view, &worker.view());
        if let Some(outcome) = worker.picker.poll() {
            match outcome {
                PickerOutcome::Picked { picker, path } => {
                    tracing::info!(picker, path = %path, "LCD media picker result");
                    apply_media_draft(view, path.clone());
                    view.error = None;
                    worker.check_media(path, view.media_type.clone());
                }
                PickerOutcome::Cancelled { picker } => {
                    tracing::info!(picker, "LCD media picker cancelled");
                }
                PickerOutcome::Failed(err) => {
                    tracing::info!(error = %err, "LCD media picker failed");
                    view.error = Some(err);
                }
            }
        }
        if worker.picker.busy() {
            ui.ctx().request_repaint();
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
            if ui
                .add_enabled(!worker.picker.busy(), egui::Button::new("Browse"))
                .clicked()
                && !view.demo
            {
                tracing::info!("opening LCD media picker");
                worker.picker.start();
            }
            if ui.button("Apply media").clicked() && !view.demo {
                if view.media_path.trim().is_empty() {
                    view.error = Some("Choose a media file before applying.".into());
                } else {
                    tracing::info!(
                        path = %view.media_path,
                        media_type = %view.media_type,
                        "applying LCD media path"
                    );
                    worker.check_media(view.media_path.clone(), view.media_type.clone());
                }
            }
        });
        if worker.picker.busy() {
            widgets::muted(ui, "Choose a file in the dialog. The window stays open.");
        }
        widgets::muted(
            ui,
            "Copy for LCD appears only when user lianli cannot read the chosen file. Readable files, including NTFS videos, are applied directly.",
        );
        if view.media_offer_copy {
            ui.colored_label(
                WARN,
                "User lianli cannot read that file. Copy it to /var/lib/rgb-master/lcd-media and play the copy?",
            );
            if ui.button("Copy for LCD").clicked() && !view.demo {
                worker.import_media(view.media_path.clone());
            }
        }
        if ui
            .add(egui::Slider::new(&mut view.brightness, 0..=100).text("Brightness %"))
            .changed()
            && !view.demo
        {
            worker.set_brightness(view.brightness);
        }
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

fn pick_media_file() -> PickerOutcome {
    match pick_with_portal() {
        Ok(Some(path)) => {
            tracing::info!(picker = "xdg-portal", path = %path, "LCD media picker chose a file");
            PickerOutcome::Picked {
                picker: "xdg-portal",
                path,
            }
        }
        Ok(None) => {
            tracing::info!(picker = "xdg-portal", "LCD media picker cancelled");
            PickerOutcome::Cancelled {
                picker: "xdg-portal",
            }
        }
        Err(err) => {
            tracing::info!(picker = "xdg-portal", error = %err, "LCD media portal picker failed");
            pick_with_fallback(&err)
        }
    }
}

fn pick_with_portal() -> Result<Option<String>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("Could not start the portal runtime: {err}"))?;
    runtime.block_on(async {
        let filter = ashpd::desktop::file_chooser::FileFilter::new("Media")
            .glob("*.png")
            .glob("*.jpg")
            .glob("*.jpeg")
            .glob("*.gif")
            .glob("*.mp4")
            .glob("*.webm")
            .glob("*.avi");
        let request = ashpd::desktop::file_chooser::SelectedFiles::open_file()
            .title("Choose LCD media")
            .accept_label("Choose")
            .modal(true)
            .multiple(false)
            .filter(filter)
            .send()
            .await
            .map_err(|err| err.to_string())?;
        match request.response() {
            Ok(files) => {
                let Some(uri) = files.uris().first() else {
                    return Ok(None);
                };
                file_uri_to_path(uri.as_str())
                    .map(Some)
                    .ok_or_else(|| {
                        format!("The portal returned a path that is not a local file: {uri}")
                    })
            }
            Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    })
}

fn pick_with_fallback(portal_error: &str) -> PickerOutcome {
    for (bin, args) in [
        (
            "/usr/bin/zenity",
            vec![
                "--file-selection",
                "--title=Choose LCD media",
                "--file-filter=Media | *.png *.jpg *.jpeg *.gif *.mp4 *.webm *.avi",
            ],
        ),
        (
            "/usr/bin/kdialog",
            vec![
                "--getopenfilename",
                ".",
                "*.png *.jpg *.jpeg *.gif *.mp4 *.webm *.avi",
            ],
        ),
    ] {
        match std::process::Command::new(bin).args(&args).output() {
            Ok(output) if output.status.success() => {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if path.is_empty() {
                    tracing::info!(picker = bin, "LCD media picker returned an empty path");
                    continue;
                }
                tracing::info!(picker = bin, path = %path, "LCD media picker chose a file");
                return PickerOutcome::Picked { picker: bin, path };
            }
            Ok(output) if output.status.code() == Some(1) => {
                tracing::info!(picker = bin, "LCD media picker cancelled");
                return PickerOutcome::Cancelled { picker: bin };
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                tracing::info!(
                    picker = bin,
                    status = %output.status,
                    error = %stderr,
                    "LCD media picker failed"
                );
            }
            Err(err) => {
                tracing::info!(picker = bin, error = %err, "LCD media picker could not start");
            }
        }
    }
    PickerOutcome::Failed(format!(
        "Could not open a file picker. The desktop portal failed ({portal_error}), and zenity and kdialog did not return a file."
    ))
}

fn file_uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(stripped) = rest.strip_prefix("localhost") {
        stripped
    } else if rest.starts_with('/') {
        rest
    } else {
        return None;
    };
    Some(percent_decode(path))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn synced_view(path: &str) -> LianLiView {
        let mut view = LianLiView {
            snapshot: demo_aio_snapshot(),
            synced: true,
            media_path: path.into(),
            media_type: "video".into(),
            ..LianLiView::default()
        };
        view.snapshot.lcd.as_mut().unwrap().path = Some(path.into());
        view
    }

    #[test]
    fn picker_result_updates_the_draft_and_survives_snapshot_refresh() {
        let old = "/var/lib/rgb-master/lcd-media/current.mp4";
        let picked = "/tmp/next-clip.gif";
        let mut view = synced_view(old);
        let mut worker = synced_view(old);
        worker.snapshot.liquid_c = Some(33.0);

        apply_media_draft(&mut view, picked.into());
        assert_eq!(view.media_path, picked);
        assert_eq!(view.media_type, "gif");

        refresh_lianli_view(&mut view, &worker);
        assert_eq!(view.media_path, picked);
        assert_eq!(view.media_type, "gif");
        assert_eq!(view.snapshot.liquid_c, Some(33.0));
        assert_eq!(
            view.snapshot.lcd.as_ref().unwrap().path.as_deref(),
            Some(old)
        );
    }

    #[test]
    fn successful_import_is_the_only_worker_update_that_replaces_the_draft() {
        let mut view = synced_view("/tmp/old.mp4");
        apply_media_draft(&mut view, "/tmp/picked.mp4".into());
        let mut worker = synced_view("/tmp/old.mp4");
        worker.media_path = "/tmp/old.mp4".into();
        refresh_lianli_view(&mut view, &worker);
        assert_eq!(view.media_path, "/tmp/picked.mp4");

        worker.staged_media_path = Some("/var/lib/rgb-master/lcd-media/picked.mp4".into());
        refresh_lianli_view(&mut view, &worker);
        assert_eq!(
            view.media_path,
            "/var/lib/rgb-master/lcd-media/picked.mp4"
        );
        assert_eq!(view.media_type, "video");
    }

    #[test]
    fn media_type_follows_the_file_extension() {
        assert_eq!(media_type_from_path("clip.MP4").as_deref(), Some("video"));
        assert_eq!(media_type_from_path("clip.webm").as_deref(), Some("video"));
        assert_eq!(media_type_from_path("clip.avi").as_deref(), Some("video"));
        assert_eq!(media_type_from_path("loop.gif").as_deref(), Some("gif"));
        assert_eq!(media_type_from_path("still.PNG").as_deref(), Some("image"));
        assert_eq!(media_type_from_path("still.jpg").as_deref(), Some("image"));
    }

    #[test]
    fn portal_file_uris_decode_to_local_paths() {
        assert_eq!(
            file_uri_to_path("file:///tmp/media/clip%20one.mp4").as_deref(),
            Some("/tmp/media/clip one.mp4")
        );
        assert_eq!(
            file_uri_to_path("file://localhost/home/nick/loop.webm").as_deref(),
            Some("/home/nick/loop.webm")
        );
        assert!(file_uri_to_path("https://example.invalid/clip.mp4").is_none());
    }
}
