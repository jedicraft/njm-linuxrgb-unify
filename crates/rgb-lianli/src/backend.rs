use crate::client::LianLiClient;
use crate::protocol::{RgbDeviceCapabilities, RgbEffect};
use rgb_core::backend::{BackendAvailability, LcdControl, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect, LcdSetting};
use rgb_core::{CoreError, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{info, warn};

static PERSIST_WRITES: AtomicBool = AtomicBool::new(true);

/// Preview flushes update lighting without rewriting lianli config.json.
pub fn set_persist_writes(enabled: bool) {
    PERSIST_WRITES.store(enabled, Ordering::SeqCst);
}

fn persist_writes_enabled() -> bool {
    PERSIST_WRITES.load(Ordering::SeqCst)
}

/// Controls Galahad II RGB + LCD through lianli-daemon native Unix socket IPC.
///
/// OpenRGB fallback is intentionally unused: Galahad II Vision firmware does
/// not expose Direct mode, and a second writer would fight lianli-daemon.
pub struct LianLiBackend {
    client: LianLiClient,
}

impl LianLiBackend {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            client: LianLiClient::new(socket_path),
        }
    }

    pub fn system_default() -> Self {
        Self::new(crate::protocol::DEFAULT_SYSTEM_SOCKET)
    }

    pub fn with_openrgb_fallback(self, _enabled: bool, _port: u16) -> Self {
        self
    }

    fn native_available(&mut self) -> bool {
        self.client.daemon_info().is_ok()
    }

    fn resolve_device_id(&mut self, setting: &DeviceSetting) -> String {
        if let Ok(devices) = self.client.list_devices() {
            if let Some(device) = devices.into_iter().find(|device| {
                device.device_id == setting.id
                    || setting
                        .match_by
                        .serial
                        .as_deref()
                        .map(|serial| device.device_id == serial)
                        .unwrap_or(false)
                    || device.pid == 0x7395
                    || device.vid == 0x0416
            }) {
                return device.device_id;
            }
        }
        setting
            .match_by
            .serial
            .clone()
            .unwrap_or_else(|| setting.id.clone())
    }

    fn capabilities_for(&mut self, device_id: &str) -> Option<RgbDeviceCapabilities> {
        self.client
            .get_rgb_capabilities()
            .ok()?
            .into_iter()
            .find(|cap| cap.device_id == device_id)
    }

    fn apply_native(&mut self, setting: &DeviceSetting) -> Result<()> {
        let device_id = self.resolve_device_id(setting);
        let caps = self.capabilities_for(&device_id);
        let writes = zone_writes(setting);
        let mut persisted = Vec::new();
        for (zone, effect) in &writes {
            let rgb = self.apply_zone_effect(&device_id, *zone, effect, caps.as_ref())?;
            persisted.push((*zone, rgb));
        }
        if persist_writes_enabled() {
            self.persist_rgb_zones(&device_id, &persisted)?;
        }
        Ok(())
    }

    fn apply_zone_effect(
        &mut self,
        device_id: &str,
        zone: u8,
        effect: &Effect,
        caps: Option<&RgbDeviceCapabilities>,
    ) -> Result<RgbEffect> {
        if matches!(effect, Effect::Direct { .. }) {
            // Galahad II Vision has no Direct mode. Map it to Static so a UI
            // or profile request cannot land as Off or an unsupported write.
            let fill = match effect {
                Effect::Direct { fill, .. } => fill.unwrap_or(Rgb::DEFAULT_PURPLE),
                _ => Rgb::DEFAULT_PURPLE,
            };
            return self.apply_zone_effect(device_id, zone, &Effect::Static { color: fill }, caps);
        }
        let rgb = map_effect(effect, caps)?;
        info!(
            device = %device_id,
            zone,
            mode = %rgb.mode,
            brightness = rgb.brightness,
            colors = ?rgb.colors,
            "lianli SetRgbEffect"
        );
        self.client
            .set_rgb_effect(device_id, zone, rgb.clone())
            .map_err(|e| CoreError::msg(e.to_string()))?;
        Ok(rgb)
    }

    fn persist_rgb_zones(&mut self, device_id: &str, writes: &[(u8, RgbEffect)]) -> Result<()> {
        if writes.is_empty() {
            return Ok(());
        }
        let mut config = self
            .client
            .get_config()
            .map_err(|e| CoreError::msg(e.to_string()))?;
        let rgb = config
            .as_object_mut()
            .and_then(|obj| obj.get_mut("rgb"))
            .cloned()
            .unwrap_or_else(|| json!({ "enabled": true, "devices": [] }));
        let mut rgb = rgb;
        {
            let devices = rgb
                .as_object_mut()
                .ok_or_else(|| CoreError::msg("lianli rgb config is not an object"))?
                .entry("devices")
                .or_insert_with(|| json!([]));
            let list = devices
                .as_array_mut()
                .ok_or_else(|| CoreError::msg("lianli rgb.devices is not an array"))?;
            let device = if let Some(existing) = list
                .iter_mut()
                .find(|entry| entry.get("device_id").and_then(|v| v.as_str()) == Some(device_id))
            {
                existing
            } else {
                list.push(json!({ "device_id": device_id, "zones": [] }));
                list.last_mut()
                    .ok_or_else(|| CoreError::msg("failed to insert lianli rgb device"))?
            };
            let zones = device
                .as_object_mut()
                .ok_or_else(|| CoreError::msg("lianli rgb device is not an object"))?
                .entry("zones")
                .or_insert_with(|| json!([]));
            let zone_list = zones
                .as_array_mut()
                .ok_or_else(|| CoreError::msg("lianli rgb zones is not an array"))?;
            for (zone, effect) in writes {
                let encoded =
                    serde_json::to_value(effect).map_err(|e| CoreError::msg(e.to_string()))?;
                if let Some(entry) = zone_list.iter_mut().find(|entry| {
                    entry.get("zone_index").and_then(|v| v.as_u64()) == Some(u64::from(*zone))
                }) {
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("effect".into(), encoded);
                    }
                } else {
                    zone_list.push(json!({ "zone_index": zone, "effect": encoded }));
                }
            }
        }
        info!(device = %device_id, zones = writes.len(), "persisting lianli RGB config");
        self.client
            .set_rgb_config(rgb)
            .map_err(|e| CoreError::msg(e.to_string()))
    }
}

fn zone_writes(setting: &DeviceSetting) -> Vec<(u8, Effect)> {
    let whole_device = setting.zones.is_empty()
        || setting.zones.iter().all(|zone| {
            zone.index.is_none() && (zone.name.eq_ignore_ascii_case("All") || zone.name.is_empty())
        });
    if whole_device {
        let effect = setting.fallback_effect();
        return vec![(0, effect.clone()), (1, effect)];
    }
    setting
        .zones
        .iter()
        .map(|zone| (zone.index.unwrap_or(0), zone.effect.clone()))
        .collect()
}

impl LightingBackend for LianLiBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::LianLi
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        match self.client.list_devices() {
            Ok(devices) => {
                let caps = self.client.get_rgb_capabilities().unwrap_or_default();
                let config = self.client.get_config().ok();
                Ok(devices
                    .into_iter()
                    .filter(|d| d.has_rgb || d.has_lcd || d.pid == 0x7395)
                    .map(|d| {
                        let cap = caps.iter().find(|cap| cap.device_id == d.device_id);
                        let mut modes = cap
                            .map(|cap| cap.supported_modes.clone())
                            .filter(|modes| !modes.is_empty())
                            .unwrap_or_else(|| {
                                vec![
                                    "Off".into(),
                                    "Static".into(),
                                    "Breathing".into(),
                                    "Rainbow".into(),
                                    "RainbowMorph".into(),
                                    "Runway".into(),
                                    "Meteor".into(),
                                ]
                            });
                        if !cap.map(|c| c.supports_direct).unwrap_or(false) {
                            modes.retain(|mode| !mode.eq_ignore_ascii_case("Direct"));
                        }
                        let mut zones = vec![
                            ZoneInfo {
                                name: "Pump Head".into(),
                                led_count: 12,
                                mode: None,
                                color: None,
                            },
                            ZoneInfo {
                                name: "Fans".into(),
                                led_count: 24,
                                mode: None,
                                color: None,
                            },
                        ];
                        if let Some(config) = &config {
                            fill_zone_state(config, &d.device_id, &mut zones);
                        }
                        let active_mode = zones
                            .iter()
                            .find_map(|zone| zone.mode.clone())
                            .or_else(|| Some("Static".into()));
                        let color = zones.iter().find_map(|zone| zone.color);
                        DiscoveredDevice {
                            id: DeviceId::new(d.device_id.clone()),
                            name: if d.name.is_empty() {
                                "Lian Li Galahad II LCD".into()
                            } else {
                                d.name
                            },
                            backend: BackendKind::LianLi,
                            vendor: Some("Lian Li".into()),
                            serial: d.serial.or(Some(d.device_id)),
                            location: None,
                            zones,
                            led_count: 36,
                            modes,
                            active_mode,
                            color,
                        }
                    })
                    .collect())
            }
            Err(err) => {
                warn!(error = %err, "lianli-daemon discovery failed");
                Ok(Vec::new())
            }
        }
    }

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()> {
        if self.native_available() {
            return self.apply_native(setting);
        }
        Err(CoreError::msg(format!(
            "lianli-daemon is not reachable at {}",
            self.client.socket_path().display()
        )))
    }

    fn availability(&mut self) -> BackendAvailability {
        match self.client.daemon_info() {
            Ok(_) => BackendAvailability::up(),
            Err(err) => BackendAvailability::down(format!(
                "lianli-daemon socket {} is unavailable: {err}",
                self.client.socket_path().display()
            )),
        }
    }
}

impl LcdControl for LianLiBackend {
    fn apply_lcd(&mut self, device_id: &str, setting: &LcdSetting) -> Result<()> {
        if setting.is_unset() {
            return Ok(());
        }
        if !self.native_available() {
            return Err(CoreError::msg(
                "LCD control requires lianli-daemon native Unix socket IPC",
            ));
        }
        let resolved = resolve_lcd_device_id(&mut self.client, device_id, setting)?;
        if setting.wants_media_write() {
            apply_lcd_media(&mut self.client, &resolved, setting)?;
        }
        if let Some(brightness) = setting.brightness {
            apply_lcd_brightness(&mut self.client, &resolved, brightness.min(100))?;
        }
        Ok(())
    }
}

fn resolve_lcd_device_id(
    client: &mut LianLiClient,
    device_id: &str,
    setting: &LcdSetting,
) -> Result<String> {
    if let Some(serial) = &setting.serial {
        if serial.starts_with("hid:") || serial.contains(':') {
            return Ok(serial.clone());
        }
    }
    if let Ok(devices) = client.list_devices() {
        if let Some(device) = devices.into_iter().find(|device| {
            device.device_id == device_id
                || device.pid == 0x7395
                || device.vid == 0x0416
                || setting
                    .serial
                    .as_deref()
                    .map(|serial| device.device_id.contains(serial))
                    .unwrap_or(false)
        }) {
            return Ok(device.device_id);
        }
    }
    Ok(device_id.to_string())
}

fn apply_lcd_media(client: &mut LianLiClient, device_id: &str, setting: &LcdSetting) -> Result<()> {
    let config = client
        .get_config()
        .map_err(|e| CoreError::msg(e.to_string()))?;
    let existing = find_lcd_entry(&config, device_id);
    let Some(mut merged) = existing.clone() else {
        return Err(CoreError::msg(format!(
            "no existing LCD entry for {device_id}; refusing to append a new pathless LCD config"
        )));
    };
    overlay_lcd_fields(&mut merged, setting)?;
    if existing.as_ref() == Some(&merged) {
        return Ok(());
    }
    let media_type = merged
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let path = merged.get("path").and_then(|v| v.as_str()).unwrap_or("");
    if matches!(media_type.as_str(), "video" | "image" | "gif") && path.is_empty() {
        return Err(CoreError::msg(
            "LCD media write requires an existing or explicit media path",
        ));
    }
    let ipc_id = lcd_ipc_device_id(&merged);
    client
        .set_lcd_media(&ipc_id, merged)
        .map_err(|e| CoreError::msg(e.to_string()))
}

fn apply_lcd_brightness(client: &mut LianLiClient, device_id: &str, brightness: u8) -> Result<()> {
    if current_aio_brightness(client, device_id) == Some(brightness) {
        return Ok(());
    }
    client
        .set_lcd_brightness(device_id, brightness)
        .map_err(|e| CoreError::msg(e.to_string()))
}

fn current_aio_brightness(client: &mut LianLiClient, device_id: &str) -> Option<u8> {
    let config = client.get_config().ok()?;
    config
        .get("aio")
        .and_then(|aio| aio.get(device_id))
        .and_then(|entry| entry.get("brightness"))
        .and_then(|v| v.as_u64())
        .map(|v| v as u8)
}

fn find_lcd_entry(config: &Value, device_id: &str) -> Option<Value> {
    let lcds = config.get("lcds")?.as_array()?;
    let wanted = strip_hid(device_id);
    let matches = |entry: &&Value| {
        let serial = entry.get("serial").and_then(|s| s.as_str()).unwrap_or("");
        serial == device_id || strip_hid(serial) == wanted
    };
    lcds.iter()
        .find(|entry| {
            matches(entry)
                && entry
                    .get("path")
                    .and_then(|v| v.as_str())
                    .is_some_and(|path| !path.is_empty())
        })
        .or_else(|| lcds.iter().find(matches))
        .cloned()
}

fn overlay_lcd_fields(entry: &mut Value, setting: &LcdSetting) -> Result<()> {
    let obj = entry
        .as_object_mut()
        .ok_or_else(|| CoreError::msg("LCD config entry is not an object"))?;
    if let Some(media_type) = &setting.media_type {
        obj.insert("type".into(), json!(media_type.to_ascii_lowercase()));
    }
    if let Some(path) = &setting.media_path {
        obj.insert("path".into(), json!(path));
    }
    if let Some(fps) = setting.fps {
        obj.insert("fps".into(), json!(fps));
    }
    if let Some(color) = setting.overlay_color {
        obj.insert("rgb".into(), json!(color.as_array()));
    }
    if let Some(orientation) = setting.orientation {
        obj.insert("orientation".into(), json!(orientation));
    }
    if let Some(theme) = &setting.theme {
        obj.insert("template_id".into(), json!(theme));
        if setting.media_type.is_none() {
            obj.insert("type".into(), json!("custom"));
        }
    }
    Ok(())
}

/// lianli-daemon 1.1.6 `SetLcdMedia` matches `LcdConfig::device_id()`, which is
/// `serial:{serial}` or `index:{index}`, not the ListDevices `device_id`.
pub fn lcd_ipc_device_id(entry: &Value) -> String {
    if let Some(serial) = entry.get("serial").and_then(|s| s.as_str()) {
        format!("serial:{serial}")
    } else if let Some(index) = entry.get("index").and_then(|v| v.as_u64()) {
        format!("index:{index}")
    } else {
        "unknown".into()
    }
}

fn strip_hid(value: &str) -> &str {
    value.strip_prefix("hid:").unwrap_or(value)
}

fn map_effect(effect: &Effect, caps: Option<&RgbDeviceCapabilities>) -> Result<RgbEffect> {
    let mapped = match effect {
        Effect::Off => RgbEffect::off(),
        Effect::Static { color } => RgbEffect::static_color(color.as_array()),
        Effect::Breathing { color, .. } => RgbEffect::breathing(color.as_array()),
        Effect::Cycle { .. } => RgbEffect::rainbow(),
        Effect::Direct { fill, .. } => {
            RgbEffect::static_color(fill.unwrap_or(Rgb::DEFAULT_PURPLE).as_array())
        }
        Effect::EchoPress { fill, .. } | Effect::Ripple { fill, .. } => {
            RgbEffect::static_color(fill.unwrap_or(Rgb::DEFAULT_PURPLE).as_array())
        }
        Effect::Mode {
            name,
            color,
            speed,
            brightness,
        } => RgbEffect {
            mode: canonical_mode_name(name),
            colors: vec![color.unwrap_or(Rgb::DEFAULT_PURPLE).as_array()],
            speed: speed.unwrap_or(2).min(4) as u8,
            brightness: brightness.unwrap_or(4).min(4) as u8,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: false,
        },
    };
    if let Some(caps) = caps {
        if !caps.supported_modes.is_empty()
            && !caps
                .supported_modes
                .iter()
                .any(|mode| mode.eq_ignore_ascii_case(&mapped.mode))
        {
            return Err(CoreError::msg(format!(
                "RGB mode {} is not supported by {} (supported: {})",
                mapped.mode,
                caps.device_id,
                caps.supported_modes.join(", ")
            )));
        }
        if mapped.mode.eq_ignore_ascii_case("Direct") && !caps.supports_direct {
            return Err(CoreError::msg(format!(
                "{} does not support Direct mode",
                caps.device_id
            )));
        }
    }
    Ok(mapped)
}

fn canonical_mode_name(name: &str) -> String {
    match name
        .to_ascii_lowercase()
        .replace([' ', '_', '-'], "")
        .as_str()
    {
        "off" => "Off".into(),
        "static" => "Static".into(),
        "rainbow" => "Rainbow".into(),
        "rainbowmorph" => "RainbowMorph".into(),
        "breathing" => "Breathing".into(),
        "runway" => "Runway".into(),
        "meteor" => "Meteor".into(),
        "cycle" | "colorcycle" => "Rainbow".into(),
        "direct" => "Static".into(),
        other => other.to_string(),
    }
}

fn fill_zone_state(config: &Value, device_id: &str, zones: &mut [ZoneInfo]) {
    let Some(devices) = config
        .get("rgb")
        .and_then(|rgb| rgb.get("devices"))
        .and_then(|d| d.as_array())
    else {
        return;
    };
    let Some(device) = devices
        .iter()
        .find(|entry| entry.get("device_id").and_then(|v| v.as_str()) == Some(device_id))
    else {
        return;
    };
    let Some(saved) = device.get("zones").and_then(|z| z.as_array()) else {
        return;
    };
    for entry in saved {
        let Some(index) = entry.get("zone_index").and_then(|v| v.as_u64()) else {
            continue;
        };
        let Some(zone) = zones.get_mut(index as usize) else {
            continue;
        };
        if let Some(effect) = entry.get("effect") {
            zone.mode = effect
                .get("mode")
                .and_then(|v| v.as_str())
                .map(|mode| mode.to_string());
            zone.color = effect
                .get("colors")
                .and_then(|v| v.as_array())
                .and_then(|colors| colors.first())
                .and_then(|c| c.as_array())
                .and_then(|arr| {
                    Some(Rgb::new(
                        arr.first()?.as_u64()? as u8,
                        arr.get(1)?.as_u64()? as u8,
                        arr.get(2)?.as_u64()? as u8,
                    ))
                });
        }
    }
}
