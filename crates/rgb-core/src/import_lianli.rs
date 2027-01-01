use crate::color::Rgb;
use crate::device::{BackendKind, DeviceMatch};
use crate::effect::{DeviceSetting, Effect, LcdSetting, ZoneSetting};
use crate::error::{CoreError, Result};
use crate::profile::Profile;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Subset of `/var/lib/lianli/config.json` needed to import RGB + LCD state.
#[derive(Debug, Deserialize)]
struct LianLiConfig {
    #[serde(default)]
    lcds: Vec<LianLiLcd>,
    #[serde(default)]
    rgb: Option<LianLiRgb>,
}

#[derive(Debug, Deserialize)]
struct LianLiLcd {
    serial: Option<String>,
    index: Option<usize>,
    #[serde(rename = "type")]
    media_type: Option<String>,
    path: Option<String>,
    fps: Option<f32>,
    rgb: Option<[u8; 3]>,
    brightness: Option<u8>,
    orientation: Option<f32>,
    template_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LianLiRgb {
    #[serde(default)]
    devices: Vec<LianLiRgbDevice>,
}

#[derive(Debug, Deserialize)]
struct LianLiRgbDevice {
    device_id: String,
    #[serde(default)]
    zones: Vec<LianLiRgbZone>,
}

#[derive(Debug, Deserialize)]
struct LianLiRgbZone {
    zone_index: u8,
    effect: LianLiEffect,
}

#[derive(Debug, Deserialize)]
struct LianLiEffect {
    mode: String,
    #[serde(default)]
    colors: Vec<[u8; 3]>,
    #[serde(default)]
    speed: Option<u8>,
    #[serde(default)]
    brightness: Option<u8>,
}

/// Import a lianli-daemon config.json into a unified profile fragment.
pub fn import_lianli_config(path: &Path) -> Result<Profile> {
    let raw = fs::read_to_string(path)?;
    import_lianli_json(&raw)
}

pub fn import_lianli_json(raw: &str) -> Result<Profile> {
    let cfg: LianLiConfig = serde_json::from_str(raw)?;
    let mut profile = Profile::new("imported-lianli");
    profile.description = Some("Imported from lianli-daemon config.json".into());

    if let Some(rgb) = cfg.rgb {
        for device in rgb.devices {
            let mut zones = Vec::new();
            for zone in device.zones {
                zones.push(ZoneSetting {
                    name: galahad_zone_name(zone.zone_index),
                    index: Some(zone.zone_index),
                    effect: map_lianli_effect(&zone.effect),
                });
            }
            let id = device.device_id.clone();
            profile.devices.insert(
                id.clone(),
                DeviceSetting {
                    id,
                    name: Some("Lian Li Galahad II LCD".into()),
                    backend: BackendKind::LianLi,
                    match_by: DeviceMatch {
                        serial: Some(device.device_id.clone()),
                        vid: Some("0416".into()),
                        pid: Some("7395".into()),
                        ..DeviceMatch::default()
                    },
                    zones,
                    effect: None,
                    lcd: None,
                    keyboard: Default::default(),
                },
            );
        }
    }

    for lcd in cfg.lcds {
        let serial = lcd
            .serial
            .clone()
            .or_else(|| lcd.index.map(|i| format!("index:{i}")))
            .ok_or_else(|| CoreError::msg("LCD entry missing serial and index"))?;
        let device_id = if serial.starts_with("hid:") || serial.contains(':') {
            serial.clone()
        } else {
            format!("hid:{serial}")
        };
        let lcd_setting = LcdSetting {
            brightness: lcd.brightness.or(Some(80)),
            media_type: lcd.media_type.clone(),
            media_path: lcd.path.clone(),
            fps: lcd.fps.or(Some(30.0)),
            theme: lcd.template_id.clone(),
            overlay_color: lcd.rgb.map(Rgb::from),
            orientation: lcd.orientation,
            serial: Some(serial.clone()),
        };
        profile
            .devices
            .entry(device_id.clone())
            .and_modify(|existing| existing.lcd = Some(lcd_setting.clone()))
            .or_insert(DeviceSetting {
                id: device_id,
                name: Some("Lian Li Galahad II LCD".into()),
                backend: BackendKind::LianLi,
                match_by: DeviceMatch {
                    serial: Some(serial),
                    vid: Some("0416".into()),
                    pid: Some("7395".into()),
                    ..DeviceMatch::default()
                },
                zones: Vec::new(),
                effect: None,
                lcd: Some(lcd_setting),
                keyboard: Default::default(),
            });
    }

    if profile.devices.is_empty() {
        return Err(CoreError::msg(
            "Lian Li config contained no RGB devices or LCD entries",
        ));
    }
    Ok(profile)
}

fn galahad_zone_name(index: u8) -> String {
    match index {
        0 => "Pump block".into(),
        1 => "Cooler fans".into(),
        other => format!("Zone {other}"),
    }
}

fn map_lianli_effect(effect: &LianLiEffect) -> Effect {
    let color = effect
        .colors
        .first()
        .copied()
        .map(Rgb::from)
        .unwrap_or(Rgb::DEFAULT_PURPLE);
    match effect.mode.to_ascii_lowercase().as_str() {
        "off" => Effect::Off,
        "static" => Effect::Static { color },
        "breathing" => Effect::Breathing {
            color,
            period_ms: 2000,
        },
        "colorcycle" | "cycle" | "rainbow" => Effect::Cycle { period_ms: 2000 },
        "direct" => Effect::Direct {
            colors: BTreeMap::new(),
            fill: Some(color),
        },
        other => Effect::Mode {
            name: other.to_string(),
            color: Some(color),
            speed: effect.speed.map(u32::from),
            brightness: effect.brightness.map(u32::from),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r##"{
        "lcds": [{
            "serial": "hid:0416:7395:1-10.1",
            "type": "video",
            "path": "/var/lib/lianli/media/loop.mp4",
            "fps": 30.0,
            "brightness": 80,
            "orientation": 0.0,
            "rgb": [90, 35, 120]
        }],
        "rgb": {
            "enabled": true,
            "devices": [{
                "device_id": "hid:0416:7395:1-10.1",
                "zones": [
                    {"zone_index": 0, "effect": {"mode": "Static", "colors": [[90, 35, 120]], "brightness": 4, "speed": 2}},
                    {"zone_index": 1, "effect": {"mode": "Static", "colors": [[90, 35, 120]], "brightness": 4, "speed": 2}}
                ]
            }]
        }
    }"##;

    #[test]
    fn imports_purple_zones_and_lcd() {
        let profile = import_lianli_json(SAMPLE).unwrap();
        let device = profile
            .devices
            .get("hid:0416:7395:1-10.1")
            .expect("galahad device");
        assert_eq!(device.backend, BackendKind::LianLi);
        assert_eq!(device.zones.len(), 2);
        assert_eq!(
            device.zones[0].effect,
            Effect::Static {
                color: Rgb::DEFAULT_PURPLE
            }
        );
        let lcd = device.lcd.as_ref().unwrap();
        assert_eq!(lcd.brightness, Some(80));
        assert_eq!(lcd.fps, Some(30.0));
        assert_eq!(lcd.media_type.as_deref(), Some("video"));
        assert_eq!(lcd.overlay_color, Some(Rgb::DEFAULT_PURPLE));
    }
}
