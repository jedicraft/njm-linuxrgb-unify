use crate::client::LianLiClient;
use crate::protocol::{LcdConfig, RgbEffect, DEFAULT_OPENRGB_PORT};
use rgb_core::backend::{LcdControl, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect, LcdSetting};
use rgb_core::ownership::OwnershipTable;
use rgb_core::{CoreError, Result};
use rgb_openrgb::OpenRgbBackend;
use std::path::PathBuf;
use tracing::{info, warn};

/// Controls Galahad II RGB + LCD through lianli-daemon.
///
/// Native Unix socket IPC is preferred. If `openrgb_fallback` is enabled and the
/// native socket is unavailable, RGB is applied through the daemon's optional
/// OpenRGB SDK server on port 6743. LCD writes always require native IPC.
pub struct LianLiBackend {
    client: LianLiClient,
    openrgb_fallback: bool,
    openrgb_port: u16,
    fallback: Option<OpenRgbBackend>,
}

impl LianLiBackend {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            client: LianLiClient::new(socket_path),
            openrgb_fallback: true,
            openrgb_port: DEFAULT_OPENRGB_PORT,
            fallback: None,
        }
    }

    pub fn system_default() -> Self {
        Self::new(crate::protocol::DEFAULT_SYSTEM_SOCKET)
    }

    pub fn with_openrgb_fallback(mut self, enabled: bool, port: u16) -> Self {
        self.openrgb_fallback = enabled;
        self.openrgb_port = port;
        self
    }

    fn native_available(&mut self) -> bool {
        self.client.daemon_info().is_ok()
    }

    fn resolve_device_id(&mut self, setting: &DeviceSetting) -> String {
        if let Some(serial) = &setting.match_by.serial {
            return serial.clone();
        }
        if let Ok(devices) = self.client.list_devices() {
            if let Some(device) = devices.into_iter().find(|device| {
                device.device_id == setting.id
                    || device.pid == 0x7395
                    || device.vid == 0x0416
                    || device
                        .serial
                        .as_deref()
                        .map(|serial| serial.contains("0416:7395"))
                        .unwrap_or(false)
            }) {
                return device.device_id;
            }
        }
        setting.id.clone()
    }

    fn apply_native(&mut self, setting: &DeviceSetting) -> Result<()> {
        let device_id = self.resolve_device_id(setting);
        if setting.zones.is_empty() {
            let effect = setting.fallback_effect();
            self.apply_zone_effect(&device_id, 0, &effect)?;
            self.apply_zone_effect(&device_id, 1, &effect)?;
        } else {
            for zone in &setting.zones {
                let index = zone.index.unwrap_or(0);
                self.apply_zone_effect(&device_id, index, &zone.effect)?;
            }
        }
        Ok(())
    }

    fn apply_zone_effect(&mut self, device_id: &str, zone: u8, effect: &Effect) -> Result<()> {
        match effect {
            Effect::Direct { fill, colors } => {
                let fill = fill.unwrap_or(Rgb::DEFAULT_PURPLE);
                let count = if zone == 1 { 24 } else { 12 };
                let mut leds = vec![fill.as_array(); count];
                for (key, color) in colors {
                    if let Ok(idx) = key.parse::<usize>() {
                        if idx < leds.len() {
                            leds[idx] = color.as_array();
                        }
                    }
                }
                self.client
                    .set_rgb_direct(device_id, zone, leds)
                    .map_err(|e| CoreError::msg(e.to_string()))
            }
            other => {
                let rgb = map_effect(other);
                self.client
                    .set_rgb_effect(device_id, zone, rgb)
                    .map_err(|e| CoreError::msg(e.to_string()))
            }
        }
    }

    fn apply_openrgb_fallback(&mut self, setting: &DeviceSetting) -> Result<()> {
        if self.fallback.is_none() {
            let mut ownership = OwnershipTable::new();
            ownership.assign(DeviceId::new(setting.id.clone()), BackendKind::OpenRgb);
            self.fallback = Some(OpenRgbBackend::new(
                "127.0.0.1",
                self.openrgb_port,
                ownership,
            ));
        }
        self.fallback.as_mut().unwrap().apply_device(setting)
    }
}

impl LightingBackend for LianLiBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::LianLi
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        match self.client.list_devices() {
            Ok(devices) => Ok(devices
                .into_iter()
                .filter(|d| d.has_rgb || d.has_lcd || d.pid == 0x7395)
                .map(|d| DiscoveredDevice {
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
                    zones: vec![
                        ZoneInfo {
                            name: "Pump block".into(),
                            led_count: 12,
                        },
                        ZoneInfo {
                            name: "Cooler fans".into(),
                            led_count: 24,
                        },
                    ],
                    led_count: 36,
                })
                .collect()),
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
        if self.openrgb_fallback {
            info!("lianli-daemon native IPC unavailable; trying OpenRGB SDK fallback");
            return self.apply_openrgb_fallback(setting);
        }
        Err(CoreError::msg("lianli-daemon is not reachable"))
    }

    fn is_available(&mut self) -> bool {
        self.native_available()
            || (self.openrgb_fallback
                && std::net::TcpStream::connect(format!("127.0.0.1:{}", self.openrgb_port)).is_ok())
    }
}

impl LcdControl for LianLiBackend {
    fn apply_lcd(&mut self, device_id: &str, setting: &LcdSetting) -> Result<()> {
        if !self.native_available() {
            return Err(CoreError::msg(
                "LCD control requires lianli-daemon native Unix socket IPC",
            ));
        }
        let serial = if let Some(serial) = setting.serial.clone() {
            serial
        } else if let Ok(devices) = self.client.list_devices() {
            devices
                .into_iter()
                .find(|device| device.pid == 0x7395 || device.vid == 0x0416)
                .map(|device| device.device_id)
                .unwrap_or_else(|| device_id.to_string())
        } else {
            device_id.to_string()
        };
        if setting.media_type.is_some() || setting.media_path.is_some() || setting.theme.is_some() {
            let media_type = setting
                .media_type
                .clone()
                .unwrap_or_else(|| {
                    if setting.theme.is_some() {
                        "custom".into()
                    } else {
                        "video".into()
                    }
                })
                .to_ascii_lowercase();
            let config = LcdConfig {
                index: None,
                serial: Some(serial.clone()),
                media_type,
                path: setting.media_path.clone(),
                fps: setting.fps,
                rgb: setting.overlay_color.map(|c| c.as_array()),
                orientation: setting.orientation.unwrap_or(0.0),
                template_id: setting.theme.clone(),
                brightness: setting.brightness,
            };
            self.client
                .set_lcd_media(device_id, config)
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
        if let Some(brightness) = setting.brightness {
            self.client
                .set_lcd_brightness(device_id, brightness.min(100))
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
        Ok(())
    }
}

fn map_effect(effect: &Effect) -> RgbEffect {
    match effect {
        Effect::Off => RgbEffect::off(),
        Effect::Static { color } => RgbEffect::static_color(color.as_array()),
        Effect::Breathing { color, .. } => RgbEffect::breathing(color.as_array()),
        Effect::Cycle { .. } => RgbEffect::cycle(),
        Effect::Direct { fill, .. } => {
            RgbEffect::static_color(fill.unwrap_or(Rgb::DEFAULT_PURPLE).as_array())
        }
        Effect::Mode {
            name,
            color,
            speed,
            brightness,
        } => RgbEffect {
            mode: name.clone(),
            colors: vec![color.unwrap_or(Rgb::DEFAULT_PURPLE).as_array()],
            speed: speed.unwrap_or(2) as u8,
            brightness: brightness.unwrap_or(4) as u8,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: false,
        },
    }
}
