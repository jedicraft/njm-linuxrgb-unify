//! Galahad II AIO cooling and LCD control through lianli-daemon IPC.
//!
//! Writes are guarded and always a read-modify-write of the full config so
//! unrelated fields, including a duplicate empty LCD entry, stay intact.

use crate::client::LianLiClient;
use crate::error::{LianLiError, Result};
use crate::protocol::{DeviceInfo, DEFAULT_SYSTEM_SOCKET};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX_LCD_MEDIA_BYTES: u64 = 512 * 1024 * 1024;

/// Conservative pump PWM floor when the attached PID is unknown.
pub const CONSERVATIVE_PUMP_FLOOR: u8 = 50;
/// Galahad II Vision (`0416:7395`) firmware floor from lian-li-linux 1.1.6.
pub const VISION_PUMP_FLOOR: u8 = 20;

const VISION_VID: u16 = 0x0416;
const VISION_PID: u16 = 0x7395;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
            pump_floor: CONSERVATIVE_PUMP_FLOOR,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaAccess {
    pub readable: bool,
    pub path: String,
    #[serde(default)]
    pub message: Option<String>,
}

/// Prefer the configured socket, then the system path, then a user runtime socket.
pub fn resolve_lianli_socket(configured: &Path) -> PathBuf {
    if configured.exists() {
        return configured.to_path_buf();
    }
    let system = PathBuf::from(DEFAULT_SYSTEM_SOCKET);
    if system.exists() {
        return system;
    }
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let user = PathBuf::from(runtime).join("lianli-daemon.sock");
        if user.exists() {
            return user;
        }
    }
    configured.to_path_buf()
}

pub fn pump_floor_percent(pid: u16) -> u8 {
    match pid {
        VISION_PID => VISION_PUMP_FLOOR,
        0x7391 | 0x7398 => 50,
        0x7399 | 0x739A => 1,
        0x7371 | 0x7373 => 30,
        _ => CONSERVATIVE_PUMP_FLOOR,
    }
}

pub fn percent_to_duty(percent: u8) -> u8 {
    ((u16::from(percent.min(100)) * 255 + 50) / 100) as u8
}

pub fn duty_to_percent(duty: u8) -> u8 {
    ((u16::from(duty) * 100 + 127) / 255) as u8
}

pub fn read_aio_snapshot(socket: &Path) -> AioSnapshot {
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    match read_snapshot_inner(&mut client) {
        Ok(snapshot) => snapshot,
        Err(err) => AioSnapshot::unavailable(format!(
            "lian-li-linux is not reachable at {}: {err}",
            socket.display()
        )),
    }
}

fn read_snapshot_inner(client: &mut LianLiClient) -> Result<AioSnapshot> {
    let info = client.daemon_info()?;
    let devices = client.list_devices()?;
    let device = pick_aio(&devices).ok_or_else(|| {
        LianLiError::msg("No Lian Li AIO was reported by lianli-daemon")
    })?;
    let config = client.get_config()?;
    let telemetry = client.get_telemetry().unwrap_or(Value::Null);
    let templates = client.get_lcd_templates().unwrap_or(json!([]));
    let sensors = client.list_sensors().unwrap_or(json!([]));
    Ok(snapshot_from(
        &device,
        &config,
        &telemetry,
        &templates,
        &sensors,
        &info.config_path,
    ))
}

fn pick_aio(devices: &[DeviceInfo]) -> Option<DeviceInfo> {
    devices
        .iter()
        .find(|device| device.pid == VISION_PID || (device.vid == VISION_VID && device.has_lcd))
        .cloned()
        .or_else(|| {
            devices
                .iter()
                .find(|device| device.has_pump || device.has_pump_control || device.has_lcd)
                .cloned()
        })
}

fn snapshot_from(
    device: &DeviceInfo,
    config: &Value,
    telemetry: &Value,
    templates: &Value,
    sensors: &Value,
    _config_path: &str,
) -> AioSnapshot {
    let aio = aio_entry(config, &device.device_id);
    let lcd = find_lcd(config, &device.device_id);
    let rpms = telemetry
        .get("fan_rpms")
        .and_then(|map| map.get(&device.device_id))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let fan_count = device.fan_count.unwrap_or(1).max(1) as usize;
    let mut fans = Vec::new();
    for slot in 0..fan_count {
        let speed = aio
            .as_ref()
            .and_then(|entry| entry.get("fan_speeds"))
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.get(slot));
        fans.push(channel_live(
            &format!("AIO fan {}", slot + 1),
            rpms.get(slot).and_then(|v| v.as_u64()).map(|v| v as u16),
            speed,
        ));
    }
    let pump_speed = aio.as_ref().and_then(|entry| entry.get("pump_target_rpm"));
    let pump_rpm = rpms
        .get(fan_count)
        .or_else(|| rpms.last())
        .and_then(|v| v.as_u64())
        .map(|v| v as u16);
    let liquid_c = telemetry
        .get("coolant_temps")
        .and_then(|map| map.get(&device.device_id))
        .and_then(|v| v.as_f64())
        .map(|v| v as f32);
    let media_error = telemetry
        .get("media_preparation")
        .and_then(|v| v.as_object())
        .and_then(|map| {
            map.values().find_map(|status| {
                let failed = status.get("state").and_then(|v| v.as_str()) == Some("failed")
                    || status
                        .get("runtime")
                        .and_then(|runtime| runtime.get("stage"))
                        .and_then(|v| v.as_str())
                        == Some("failed");
                failed.then(|| {
                    status
                        .get("error")
                        .or_else(|| status.get("last_playback_error"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("LCD media failed")
                        .to_string()
                })
            })
        });
    let curve_name = fans
        .first()
        .and_then(|fan| fan.curve_name.clone())
        .or_else(|| {
            pump_speed.and_then(|speed| match speed {
                Value::String(name) if name != "off" && !name.starts_with("__mb_sync__") => {
                    Some(name.clone())
                }
                _ => None,
            })
        });
    let curves = curve_name
        .as_deref()
        .and_then(|name| find_curve(config, name))
        .unwrap_or_else(|| vec![(30.0, 30.0), (50.0, 50.0), (70.0, 80.0), (85.0, 100.0)]);
    AioSnapshot {
        available: true,
        reason: None,
        device_id: device.device_id.clone(),
        name: if device.name.is_empty() {
            "Lian Li Galahad II Vision AIO".into()
        } else {
            device.name.clone()
        },
        pump_floor: pump_floor_percent(device.pid),
        pump: Some(channel_live("AIO pump", pump_rpm, pump_speed)),
        fans,
        liquid_c,
        lcd: Some(LcdLive {
            media_type: lcd
                .as_ref()
                .and_then(|entry| entry.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("video")
                .to_string(),
            path: lcd
                .as_ref()
                .and_then(|entry| entry.get("path"))
                .and_then(|v| v.as_str())
                .map(str::to_string),
            brightness: aio
                .as_ref()
                .and_then(|entry| entry.get("brightness"))
                .and_then(|v| v.as_u64())
                .unwrap_or(80) as u8,
            rotation: aio
                .as_ref()
                .and_then(|entry| entry.get("rotation"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u8,
            theme_index: aio
                .as_ref()
                .and_then(|entry| entry.get("theme_index"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u8,
            template_id: lcd
                .as_ref()
                .and_then(|entry| entry.get("template_id"))
                .and_then(|v| v.as_str())
                .map(str::to_string),
            str_color: rgba_field(aio.as_ref(), "str_color"),
            val_color: rgba_field(aio.as_ref(), "val_color"),
        }),
        templates: named_templates(templates),
        sensors: sensor_choices(sensors),
        curves,
        generation: fingerprint(aio.as_ref(), lcd.as_ref()),
        media_error,
    }
}

fn channel_live(label: &str, rpm: Option<u16>, speed: Option<&Value>) -> ChannelLive {
    let (mode, percent, curve_name) = match speed {
        Some(Value::Number(n)) => {
            let duty = n.as_u64().unwrap_or(0) as u8;
            ("fixed".into(), Some(duty_to_percent(duty)), None)
        }
        Some(Value::String(name)) if name == "off" => ("automatic".into(), None, None),
        Some(Value::String(name)) if name.starts_with("__mb_sync__") => {
            ("automatic".into(), None, None)
        }
        Some(Value::String(name)) => ("curve".into(), None, Some(name.clone())),
        _ => ("automatic".into(), None, None),
    };
    ChannelLive {
        label: label.into(),
        rpm,
        mode,
        percent,
        curve_name,
    }
}

pub fn apply_aio_patch(socket: &Path, patch: &AioPatch) -> Result<AioSnapshot> {
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    let devices = client.list_devices()?;
    let device = devices
        .iter()
        .find(|device| device.device_id == patch.device_id)
        .cloned()
        .or_else(|| pick_aio(&devices))
        .ok_or_else(|| LianLiError::msg("No Lian Li AIO is available"))?;
    if let Some(SpeedWrite::Fixed { percent }) = &patch.pump {
        let floor = pump_floor_percent(device.pid);
        if *percent < floor {
            return Err(LianLiError::msg(format!(
                "Pump speed cannot go below {floor}%"
            )));
        }
    }
    if patch.lcd_path.as_deref().is_some_and(|path| path.trim().is_empty()) {
        return Err(LianLiError::msg("LCD media path is empty"));
    }
    if brightness_only(patch) {
        let brightness = patch.brightness.unwrap_or(100).min(100);
        tracing::info!(
            device = %device.device_id,
            brightness,
            "lianli LCD brightness write"
        );
        client.set_lcd_brightness(&device.device_id, brightness)?;
        return read_snapshot_inner(&mut client);
    }
    let info = client.daemon_info()?;
    let live = client.get_config()?;
    let mut config = load_config_for_write(&mut client, &info.config_path)?;
    let before = config.clone();
    overlay_aio(&mut config, &device, patch)?;
    let media_change =
        patch.lcd_type.is_some() || patch.lcd_path.is_some() || patch.template_id.is_some();
    if media_change {
        overlay_lcd(&mut config, &device.device_id, patch)?;
    }
    let aio_changed = aio_fields_changed(&before, &config);
    let lcd_changed = lcd_fields_changed(&before, &config);
    tracing::info!(
        device = %device.device_id,
        pump = ?patch.pump,
        fans = ?patch.fans,
        brightness = ?patch.brightness,
        rotation = ?patch.rotation,
        theme_index = ?patch.theme_index,
        lcd_type = ?patch.lcd_type,
        lcd_path = ?patch.lcd_path,
        aio_changed,
        lcd_changed,
        lcds = config.get("lcds").and_then(|v| v.as_array()).map(|v| v.len()).unwrap_or(0),
        "lianli AIO/LCD write"
    );
    if !aio_changed && !lcd_changed && patch.brightness.is_none() {
        tracing::info!("skipping identical lianli write");
        return read_snapshot_inner(&mut client);
    }
    if lcd_changed || aio_changed {
        wait_for_media_idle(&mut client)?;
    }
    if lcd_changed && !aio_changed {
        let live_lcds = live
            .get("lcds")
            .and_then(|v| v.as_array())
            .map(|v| v.len())
            .unwrap_or(0);
        let write_lcds = config
            .get("lcds")
            .and_then(|v| v.as_array())
            .map(|v| v.len())
            .unwrap_or(0);
        // SetLcdMedia persists the daemon's in-memory config. If GetConfig
        // already collapsed an extra LCD entry that is still on disk, a
        // SetLcdMedia write would drop it, so keep the disk-preserving SetConfig.
        if write_lcds > live_lcds {
            tracing::info!("LCD media write uses SetConfig to keep extra LCD entries");
            client.set_config(config)?;
        } else if let Some(entry) = find_lcd(&config, &device.device_id) {
            let ipc_id = crate::backend::lcd_ipc_device_id(&entry);
            tracing::info!(ipc_id = %ipc_id, "LCD media write uses SetLcdMedia");
            client.set_lcd_media(&ipc_id, entry)?;
        } else {
            return Err(LianLiError::msg("No LCD entry matches this AIO"));
        }
    } else if aio_changed || lcd_changed {
        // AIO pump/fan, rotation, theme, and colours have no narrower IPC
        // method in lian-li-linux 1.1.6. The upstream GUI saves them with SetConfig.
        client.set_config(config)?;
    }
    if let Some(brightness) = patch.brightness {
        let current = before
            .get("aio")
            .and_then(|aio| aio.get(&device.device_id))
            .and_then(|entry| entry.get("brightness"))
            .and_then(|v| v.as_u64())
            .map(|v| v as u8);
        if current != Some(brightness.min(100)) || aio_changed {
            let _ = client.set_lcd_brightness(&device.device_id, brightness.min(100));
        }
    }
    read_snapshot_inner(&mut client)
}

fn brightness_only(patch: &AioPatch) -> bool {
    patch.brightness.is_some()
        && patch.pump.is_none()
        && patch.fans.is_none()
        && patch.rotation.is_none()
        && patch.theme_index.is_none()
        && patch.str_color.is_none()
        && patch.val_color.is_none()
        && patch.lcd_type.is_none()
        && patch.lcd_path.is_none()
        && patch.template_id.is_none()
}

fn aio_fields_changed(before: &Value, after: &Value) -> bool {
    before.get("aio") != after.get("aio") || before.get("fan_curves") != after.get("fan_curves")
}

fn lcd_fields_changed(before: &Value, after: &Value) -> bool {
    before.get("lcds") != after.get("lcds")
}

fn wait_for_media_idle(client: &mut LianLiClient) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let telemetry = client.get_telemetry().unwrap_or(Value::Null);
        if media_is_idle(&telemetry) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(LianLiError::msg(
                "LCD media is still preparing; wait for the panel to finish before the next write",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn media_is_idle(telemetry: &Value) -> bool {
    let Some(map) = telemetry.get("media_preparation").and_then(|v| v.as_object()) else {
        return true;
    };
    map.values().all(|status| {
        let state = status.get("state").and_then(|v| v.as_str()).unwrap_or("ready");
        let stage = status
            .get("runtime")
            .and_then(|runtime| runtime.get("stage"))
            .and_then(|v| v.as_str());
        matches!(state, "ready" | "failed")
            && !matches!(stage, Some("starting_source"))
    })
}

fn overlay_aio(config: &mut Value, device: &DeviceInfo, patch: &AioPatch) -> Result<()> {
    if !config.is_object() {
        return Err(LianLiError::msg("lianli config is not an object"));
    }
    if let Some(SpeedWrite::Curve { points, temp_source }) = &patch.pump {
        upsert_curve(
            config,
            &curve_name(&device.device_id, "pump"),
            points,
            temp_source.clone(),
        )?;
    }
    if let Some(SpeedWrite::Curve { points, temp_source }) = &patch.fans {
        upsert_curve(
            config,
            &curve_name(&device.device_id, "fan"),
            points,
            temp_source.clone(),
        )?;
    }
    let root = config
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("lianli config is not an object"))?;
    let aio = root.entry("aio").or_insert_with(|| json!({}));
    let aio = aio
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("lianli aio config is not an object"))?;
    let entry = aio
        .entry(device.device_id.clone())
        .or_insert_with(default_aio_json);
    let obj = entry
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("AIO entry is not an object"))?;
    if let Some(pump) = &patch.pump {
        let value = match pump {
            SpeedWrite::Curve { .. } => json!(curve_name(&device.device_id, "pump")),
            other => encode_speed(other, true, pump_floor_percent(device.pid))?,
        };
        obj.insert("pump_target_rpm".into(), value);
    }
    if let Some(fans) = &patch.fans {
        let fan_count = device.fan_count.unwrap_or(1).max(1) as usize;
        let encoded = match fans {
            SpeedWrite::Curve { .. } => json!(curve_name(&device.device_id, "fan")),
            other => encode_speed(other, false, 0)?,
        };
        let speeds = obj
            .entry("fan_speeds")
            .or_insert_with(|| json!(["off", "off", "off", "off"]));
        let list = speeds
            .as_array_mut()
            .ok_or_else(|| LianLiError::msg("fan_speeds is not an array"))?;
        while list.len() < 4 {
            list.push(json!("off"));
        }
        for slot in list.iter_mut().take(fan_count.min(4)) {
            *slot = encoded.clone();
        }
    }
    if let Some(brightness) = patch.brightness {
        obj.insert("brightness".into(), json!(brightness.min(100)));
    }
    if let Some(rotation) = patch.rotation {
        obj.insert("rotation".into(), json!(rotation.min(3)));
    }
    if let Some(theme) = patch.theme_index {
        obj.insert("theme_index".into(), json!(theme.min(12)));
    }
    if let Some(color) = patch.str_color {
        obj.insert("str_color".into(), json!(color));
    }
    if let Some(color) = patch.val_color {
        obj.insert("val_color".into(), json!(color));
    }
    Ok(())
}

/// Prefer the on-disk config when it is readable so extra LCD entries that
/// GetConfig collapsed in memory are written back unchanged.
fn load_config_for_write(client: &mut LianLiClient, config_path: &str) -> Result<Value> {
    let live = client.get_config()?;
    let Ok(raw) = fs::read_to_string(config_path) else {
        return Ok(live);
    };
    let Ok(file) = serde_json::from_str::<Value>(&raw) else {
        return Ok(live);
    };
    Ok(preserve_disk_lcds(live, &file))
}

fn preserve_disk_lcds(mut live: Value, file: &Value) -> Value {
    let Some(file_lcds) = file.get("lcds").and_then(|v| v.as_array()) else {
        return live;
    };
    let live_len = live
        .get("lcds")
        .and_then(|v| v.as_array())
        .map(|v| v.len())
        .unwrap_or(0);
    if file_lcds.len() > live_len {
        if let Some(obj) = live.as_object_mut() {
            obj.insert("lcds".into(), Value::Array(file_lcds.clone()));
        }
    }
    live
}

fn overlay_lcd(config: &mut Value, device_id: &str, patch: &AioPatch) -> Result<()> {
    let lcds = config
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("lianli config is not an object"))?
        .entry("lcds")
        .or_insert_with(|| json!([]));
    let list = lcds
        .as_array_mut()
        .ok_or_else(|| LianLiError::msg("lcds is not an array"))?;
    let index = find_lcd_index(list, device_id).ok_or_else(|| {
        LianLiError::msg("No LCD entry matches this AIO; refusing to append a new one")
    })?;
    let entry = list[index]
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("LCD entry is not an object"))?;
    if let Some(media_type) = &patch.lcd_type {
        entry.insert("type".into(), json!(media_type.to_ascii_lowercase()));
    }
    if let Some(path) = &patch.lcd_path {
        entry.insert("path".into(), json!(path));
    }
    if let Some(template_id) = &patch.template_id {
        entry.insert("template_id".into(), json!(template_id));
        if patch.lcd_type.is_none() {
            entry.insert("type".into(), json!("custom"));
        }
    }
    Ok(())
}

fn encode_speed(speed: &SpeedWrite, pump: bool, floor: u8) -> Result<Value> {
    match speed {
        SpeedWrite::Automatic => Ok(json!("off")),
        SpeedWrite::Fixed { percent } => {
            let percent = if pump { (*percent).max(floor) } else { *percent };
            if pump && percent < floor {
                return Err(LianLiError::msg(format!(
                    "Pump speed cannot go below {floor}%"
                )));
            }
            Ok(json!(percent_to_duty(percent.min(100))))
        }
        SpeedWrite::Curve { .. } => Ok(json!("off")),
    }
}

fn upsert_curve(
    config: &mut Value,
    name: &str,
    points: &[(f32, f32)],
    temp_source: Option<Value>,
) -> Result<()> {
    let root = config
        .as_object_mut()
        .ok_or_else(|| LianLiError::msg("lianli config is not an object"))?;
    let curves = root.entry("fan_curves").or_insert_with(|| json!([]));
    let list = curves
        .as_array_mut()
        .ok_or_else(|| LianLiError::msg("fan_curves is not an array"))?;
    let mut curve = json!({
        "name": name,
        "curve": points,
    });
    if let Some(source) = temp_source {
        curve
            .as_object_mut()
            .unwrap()
            .insert("temp_source".into(), source);
    }
    if let Some(existing) = list
        .iter_mut()
        .find(|entry| entry.get("name").and_then(|v| v.as_str()) == Some(name))
    {
        *existing = curve;
    } else {
        list.push(curve);
    }
    Ok(())
}

pub fn check_lcd_media(socket: &Path, path: &str, media_type: &str) -> Result<MediaAccess> {
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    let devices = client.list_devices()?;
    let device = pick_aio(&devices).ok_or_else(|| LianLiError::msg("No Lian Li AIO is available"))?;
    let config = client.get_config()?;
    let mut lcd = find_lcd(&config, &device.device_id).unwrap_or_else(|| {
        json!({
            "serial": device.device_id,
            "type": media_type,
            "path": path,
        })
    });
    if let Some(obj) = lcd.as_object_mut() {
        obj.insert("type".into(), json!(media_type));
        obj.insert("path".into(), json!(path));
    }
    let report = client.check_media_access(vec![lcd], vec![])?;
    let failed = report.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);
    let message = report
        .get("issues")
        .and_then(|v| v.as_array())
        .and_then(|issues| issues.first())
        .and_then(|issue| issue.get("error"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Ok(MediaAccess {
        readable: failed == 0,
        path: path.to_string(),
        message,
    })
}

/// Copy media into the persistent directory created by `install.sh --hooks`.
/// Never writes `/var/lib/lianli/media/imports` or `/var/tmp`.
pub fn import_lcd_media(socket: &Path, source: &Path) -> Result<PathBuf> {
    if let Err(err) = migrate_staged_media(socket) {
        tracing::debug!(error = %err, "LCD media migration skipped during import");
    }
    if !source.is_file() {
        return Err(LianLiError::msg(format!(
            "Media file is not readable: {}",
            source.display()
        )));
    }
    let staging = writable_media_dir()?;
    copy_media_file(source, &staging)
}

/// Move files left in the old `/var/tmp` staging directory and re-point LCD paths.
pub fn migrate_staged_media(socket: &Path) -> Result<()> {
    let dest_dir = existing_media_dir()?;
    let legacy = legacy_media_dir();
    let mut copied = std::collections::HashMap::new();
    if legacy.is_dir() {
        for entry in fs::read_dir(&legacy).map_err(|err| {
            LianLiError::msg(format!("Could not read {}: {err}", legacy.display()))
        })? {
            let entry = entry.map_err(|err| LianLiError::msg(err.to_string()))?;
            let path = entry.path();
            if path.is_file() {
                let dest = copy_media_file(&path, &dest_dir)?;
                if let Some(name) = path.file_name() {
                    copied.insert(name.to_string_lossy().into_owned(), dest);
                }
            }
        }
    }
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    let info = client.daemon_info()?;
    let mut config = load_config_for_write(&mut client, &info.config_path)?;
    if !rewrite_legacy_media_paths(&mut config, &legacy, &dest_dir, &copied) {
        return Ok(());
    }
    tracing::info!(
        from = %legacy.display(),
        to = %dest_dir.display(),
        "re-pointed LCD media paths out of temporary staging"
    );
    client.set_config(config)
}

fn media_dir_path() -> PathBuf {
    if let Some(explicit) = std::env::var_os("RGB_MASTER_LIANLI_MEDIA_DIR") {
        return PathBuf::from(explicit);
    }
    PathBuf::from("/var/lib/rgb-master/lcd-media")
}

fn existing_media_dir() -> Result<PathBuf> {
    let dir = media_dir_path();
    if !dir.is_dir() {
        return Err(LianLiError::msg(format!(
            "LCD media directory {} is missing. Run: sudo ./deploy/install.sh --hooks",
            dir.display()
        )));
    }
    Ok(dir)
}

fn writable_media_dir() -> Result<PathBuf> {
    let dir = existing_media_dir()?;
    let probe = dir.join(".write-probe");
    fs::write(&probe, b"").map_err(|err| {
        LianLiError::msg(format!(
            "LCD media directory {} is not writable ({err}). Run: sudo ./deploy/install.sh --hooks",
            dir.display()
        ))
    })?;
    let _ = fs::remove_file(probe);
    Ok(dir)
}

fn legacy_media_dir() -> PathBuf {
    if let Some(explicit) = std::env::var_os("RGB_MASTER_LIANLI_MEDIA_LEGACY_DIR") {
        return PathBuf::from(explicit);
    }
    PathBuf::from("/var/tmp/rgb-master-lianli-media")
}

fn safe_media_name(source: &Path) -> String {
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media.bin".into());
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "media.bin".into()
    } else {
        cleaned
    }
}

fn copy_media_file(source: &Path, staging: &Path) -> Result<PathBuf> {
    let source_meta = fs::metadata(source).map_err(|err| {
        LianLiError::msg(format!(
            "Media file is not readable: {} ({err})",
            source.display()
        ))
    })?;
    if !source_meta.is_file() {
        return Err(LianLiError::msg(format!(
            "Media file is not readable: {}",
            source.display()
        )));
    }
    if source_meta.len() > MAX_LCD_MEDIA_BYTES {
        return Err(LianLiError::msg(format!(
            "Media file {} is larger than {} bytes",
            source.display(),
            MAX_LCD_MEDIA_BYTES
        )));
    }
    let safe = safe_media_name(source);
    let mut dest = staging.join(&safe);
    let mut n = 1;
    loop {
        match fs::symlink_metadata(&dest) {
            Ok(meta) if meta.file_type().is_symlink() => {
                dest = staging.join(format!("{n}-{safe}"));
                n += 1;
            }
            Ok(meta) if meta.is_file() && files_equal(source, &dest) => return Ok(dest),
            Ok(_) => {
                dest = staging.join(format!("{n}-{safe}"));
                n += 1;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(LianLiError::msg(format!(
                    "Could not inspect {}: {err}",
                    dest.display()
                )));
            }
        }
        if n > 10_000 {
            return Err(LianLiError::msg("too many LCD media name collisions"));
        }
    }
    copy_regular_file(source, &dest)?;
    fs::set_permissions(&dest, fs::Permissions::from_mode(0o640)).map_err(|err| {
        LianLiError::msg(format!(
            "Could not set media permissions on {}: {err}",
            dest.display()
        ))
    })?;
    tracing::info!(
        source = %source.display(),
        dest = %dest.display(),
        "copied LCD media for lianli-daemon"
    );
    Ok(dest)
}

fn copy_regular_file(source: &Path, dest: &Path) -> Result<()> {
    let mut input = fs::File::open(source).map_err(|err| {
        LianLiError::msg(format!(
            "Could not read media {}: {err}",
            source.display()
        ))
    })?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o640)
        .custom_flags(libc_o_nofollow())
        .open(dest)
        .map_err(|err| {
            LianLiError::msg(format!(
                "Could not copy media to {}: {err}",
                dest.display()
            ))
        })?;
    let mut buf = [0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        if copied > MAX_LCD_MEDIA_BYTES {
            let _ = fs::remove_file(dest);
            return Err(LianLiError::msg("media copy exceeded size limit"));
        }
        output.write_all(&buf[..n])?;
    }
    output.sync_all()?;
    Ok(())
}

fn libc_o_nofollow() -> i32 {
    libc::O_NOFOLLOW
}

fn files_equal(source: &Path, dest: &Path) -> bool {
    // Follow a source symlink so a repeated import of the same media reuses
    // the staged copy. Never follow a destination symlink.
    match (fs::metadata(source), fs::symlink_metadata(dest)) {
        (Ok(a), Ok(b)) if a.is_file() && b.is_file() => a.len() == b.len(),
        _ => false,
    }
}

fn rewrite_legacy_media_paths(
    config: &mut Value,
    legacy: &Path,
    dest_dir: &Path,
    copied: &std::collections::HashMap<String, PathBuf>,
) -> bool {
    let Some(lcds) = config.get_mut("lcds").and_then(|v| v.as_array_mut()) else {
        return false;
    };
    let mut changed = false;
    for entry in lcds {
        let Some(path) = entry.get("path").and_then(|v| v.as_str()) else {
            continue;
        };
        if !Path::new(path).starts_with(legacy) {
            continue;
        }
        let Some(name) = Path::new(path).file_name() else {
            continue;
        };
        let name = name.to_string_lossy();
        let next = copied
            .get(name.as_ref())
            .cloned()
            .unwrap_or_else(|| dest_dir.join(safe_media_name(Path::new(path))));
        if next.is_file() {
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("path".into(), json!(next.display().to_string()));
                changed = true;
            }
        }
    }
    changed
}

pub fn preview_lcd_template(socket: &Path, template_id: &str) -> Result<String> {
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    let templates = client.get_lcd_templates()?;
    let template = templates
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|entry| entry.get("id").and_then(|v| v.as_str()) == Some(template_id))
        })
        .cloned()
        .ok_or_else(|| LianLiError::msg("Template was not found"))?;
    let preview = client.render_template_preview(template, 480, 480)?;
    preview
        .get("jpeg_base64")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| LianLiError::msg("Preview did not return a JPEG"))
}

pub fn retry_lcd_media(socket: &Path) -> Result<()> {
    let socket = resolve_lianli_socket(socket);
    let mut client = LianLiClient::new(&socket);
    client.retry_media()
}

fn aio_entry(config: &Value, device_id: &str) -> Option<Value> {
    config.get("aio")?.get(device_id).cloned()
}

fn find_lcd(config: &Value, device_id: &str) -> Option<Value> {
    let list = config.get("lcds")?.as_array()?;
    find_lcd_index(list, device_id).map(|index| list[index].clone())
}

fn find_lcd_index(list: &[Value], device_id: &str) -> Option<usize> {
    let wanted = strip_hid(device_id);
    let matches = |entry: &Value| {
        let serial = entry.get("serial").and_then(|v| v.as_str()).unwrap_or("");
        serial == device_id || strip_hid(serial) == wanted
    };
    list.iter()
        .position(|entry| {
            matches(entry)
                && entry
                    .get("path")
                    .and_then(|v| v.as_str())
                    .is_some_and(|path| !path.is_empty())
        })
        .or_else(|| list.iter().position(matches))
}

fn strip_hid(value: &str) -> &str {
    value.strip_prefix("hid:").unwrap_or(value)
}

fn rgba_field(entry: Option<&Value>, key: &str) -> [u8; 4] {
    entry
        .and_then(|entry| entry.get(key))
        .and_then(|v| v.as_array())
        .map(|arr| {
            [
                arr.first().and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                arr.get(1).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                arr.get(2).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                arr.get(3).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
            ]
        })
        .unwrap_or([255, 255, 255, 255])
}

fn named_templates(value: &Value) -> Vec<NamedItem> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(NamedItem {
                id: entry.get("id")?.as_str()?.to_string(),
                name: entry
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Template")
                    .to_string(),
            })
        })
        .collect()
}

fn sensor_choices(value: &Value) -> Vec<SensorChoice> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| {
            entry
                .get("unit")
                .and_then(|v| v.as_str())
                .map(|unit| unit == "C" || unit == "°C")
                .unwrap_or(true)
        })
        .filter_map(|entry| {
            Some(SensorChoice {
                label: entry
                    .get("display_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Sensor")
                    .to_string(),
                source: entry.get("source")?.clone(),
            })
        })
        .take(24)
        .collect()
}

fn find_curve(config: &Value, name: &str) -> Option<Vec<(f32, f32)>> {
    config
        .get("fan_curves")?
        .as_array()?
        .iter()
        .find(|entry| entry.get("name").and_then(|v| v.as_str()) == Some(name))?
        .get("curve")?
        .as_array()
        .map(|points| {
            points
                .iter()
                .filter_map(|point| {
                    let pair = point.as_array()?;
                    Some((pair.first()?.as_f64()? as f32, pair.get(1)?.as_f64()? as f32))
                })
                .collect()
        })
}

fn fingerprint(aio: Option<&Value>, lcd: Option<&Value>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    aio.map(|v| v.to_string()).hash(&mut hasher);
    lcd.map(|v| v.to_string()).hash(&mut hasher);
    hasher.finish()
}

fn curve_name(device_id: &str, kind: &str) -> String {
    format!("rgb-master:{device_id}:{kind}")
}

fn default_aio_json() -> Value {
    json!({
        "pump_target_rpm": "off",
        "fan_speeds": ["off", "off", "off", "off"],
        "theme_index": 0,
        "brightness": 80,
        "rotation": 0,
        "loop_interval": 3,
        "str_color": [255, 255, 255, 255],
        "val_color": [255, 255, 255, 255],
        "unit_color": [255, 255, 255, 255]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vision_pump_floor_is_twenty_percent() {
        assert_eq!(pump_floor_percent(0x7395), 20);
        assert_eq!(duty_to_percent(percent_to_duty(20)), 20);
        assert!(percent_to_duty(20) >= 51);
    }

    #[test]
    fn unknown_pid_uses_conservative_floor() {
        assert_eq!(pump_floor_percent(0x0001), CONSERVATIVE_PUMP_FLOOR);
    }
}
