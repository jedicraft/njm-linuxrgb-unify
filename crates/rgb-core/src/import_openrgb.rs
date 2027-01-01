use crate::color::Rgb;
use crate::device::{BackendKind, DeviceId, DeviceMatch};
use crate::effect::{DeviceSetting, Effect, ZoneSetting};
use crate::error::{CoreError, Result};
use crate::ownership::OwnershipTable;
use crate::profile::Profile;
use std::fs;
use std::path::Path;

const ORP_MAGIC: &[u8; 16] = b"OPENRGB_PROFILE\0";

/// Parsed OpenRGB controller snapshot used by `.orp` import and live capture.
#[derive(Debug, Clone)]
pub struct OpenRgbSnapshotDevice {
    pub name: String,
    pub vendor: String,
    pub serial: String,
    pub location: String,
    pub active_mode: String,
    pub colors: Vec<Rgb>,
    pub zones: Vec<(String, u32)>,
}

/// Import an OpenRGB `.orp` profile file into a unified profile.
///
/// Devices owned by `rgb-g512` or `rgb-lianli` are skipped so OpenRGB never
/// becomes a second writer for those pieces of hardware.
pub fn import_openrgb_orp(path: &Path, ownership: &OwnershipTable) -> Result<Profile> {
    let bytes = fs::read(path)?;
    import_openrgb_orp_bytes(&bytes, ownership)
}

pub fn import_openrgb_orp_bytes(bytes: &[u8], ownership: &OwnershipTable) -> Result<Profile> {
    let devices = parse_orp(bytes)?;
    snapshot_to_profile("imported-openrgb", &devices, ownership)
}

pub fn snapshot_to_profile(
    name: &str,
    devices: &[OpenRgbSnapshotDevice],
    ownership: &OwnershipTable,
) -> Result<Profile> {
    let mut profile = Profile::new(name);
    profile.description = Some("Imported from OpenRGB profile or live SDK snapshot".into());
    for device in devices {
        let id = openrgb_device_id(device);
        if ownership.openrgb_should_skip(&id, &device.name) {
            continue;
        }
        let fill = device
            .colors
            .first()
            .copied()
            .unwrap_or(Rgb::DEFAULT_PURPLE);
        let effect = if device.active_mode.eq_ignore_ascii_case("off") {
            Effect::Off
        } else if device.active_mode.eq_ignore_ascii_case("direct") && device.colors.len() > 1 {
            let mut colors = std::collections::BTreeMap::new();
            for (idx, color) in device.colors.iter().enumerate() {
                colors.insert(idx.to_string(), *color);
            }
            Effect::Direct {
                colors,
                fill: Some(fill),
            }
        } else {
            Effect::Static { color: fill }
        };
        let zones = if device.zones.is_empty() {
            vec![ZoneSetting {
                name: "All".into(),
                index: Some(0),
                effect: effect.clone(),
            }]
        } else {
            device
                .zones
                .iter()
                .enumerate()
                .map(|(idx, (zone_name, _))| ZoneSetting {
                    name: zone_name.clone(),
                    index: Some(idx as u8),
                    effect: effect.clone(),
                })
                .collect()
        };
        profile.devices.insert(
            id.0.clone(),
            DeviceSetting {
                id: id.0,
                name: Some(device.name.clone()),
                backend: BackendKind::OpenRgb,
                match_by: DeviceMatch {
                    name: Some(device.name.clone()),
                    serial: nonempty(&device.serial),
                    location: nonempty(&device.location),
                    ..DeviceMatch::default()
                },
                zones,
                effect: Some(effect),
                lcd: None,
                keyboard: Default::default(),
            },
        );
    }
    Ok(profile)
}

fn nonempty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn openrgb_device_id(device: &OpenRgbSnapshotDevice) -> DeviceId {
    if !device.serial.is_empty() {
        DeviceId::new(format!("openrgb:{}:{}", device.name, device.serial))
    } else if !device.location.is_empty() {
        DeviceId::new(format!("openrgb:{}:{}", device.name, device.location))
    } else {
        DeviceId::new(format!("openrgb:{}", device.name))
    }
}

pub fn parse_orp(bytes: &[u8]) -> Result<Vec<OpenRgbSnapshotDevice>> {
    if bytes.len() < 20 {
        return Err(CoreError::msg("OpenRGB profile is truncated"));
    }
    if &bytes[0..16] != ORP_MAGIC {
        return Err(CoreError::msg("not an OpenRGB .orp profile"));
    }
    let mut version = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    if version == 1 {
        version = 0;
    }
    let mut offset = 20;
    let mut devices = Vec::new();
    while offset + 4 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        if size < 4 || offset + size > bytes.len() {
            return Err(CoreError::msg(
                "OpenRGB profile controller block is truncated",
            ));
        }
        let block = &bytes[offset + 4..offset + size];
        devices.push(parse_controller(block, version)?);
        offset += size;
    }
    Ok(devices)
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            return Err(CoreError::msg("OpenRGB profile parse overrun"));
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn string(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        let raw = self.take(len)?;
        let trimmed = raw.split(|b| *b == 0).next().unwrap_or(raw);
        Ok(String::from_utf8_lossy(trimmed).into_owned())
    }
}

fn parse_controller(block: &[u8], version: u32) -> Result<OpenRgbSnapshotDevice> {
    let mut cur = Cursor::new(block);
    let _device_type = cur.i32()?;
    let name = cur.string()?;
    let vendor = if version >= 1 {
        cur.string()?
    } else {
        String::new()
    };
    let _description = cur.string()?;
    let _fw_version = cur.string()?;
    let serial = cur.string()?;
    let location = cur.string()?;
    let num_modes = cur.u16()?;
    let active_mode = cur.i32()?;
    let mut mode_names = Vec::new();
    for _ in 0..num_modes {
        mode_names.push(parse_mode(&mut cur, version)?);
    }
    let active_mode_name = mode_names
        .get(active_mode.max(0) as usize)
        .cloned()
        .unwrap_or_else(|| "Static".into());
    let num_zones = cur.u16()?;
    let mut zones = Vec::new();
    for _ in 0..num_zones {
        zones.push(parse_zone(&mut cur, version)?);
    }
    let num_leds = cur.u16()?;
    for _ in 0..num_leds {
        let _led_name = cur.string()?;
        if version < 6 {
            let _led_value = cur.u32()?;
        }
    }
    let num_colors = cur.u16()?;
    let mut colors = Vec::new();
    for _ in 0..num_colors {
        colors.push(Rgb::from_openrgb_u32(cur.u32()?));
    }
    if version >= 5 && cur.remaining() >= 2 {
        let num_alt = cur.u16()?;
        for _ in 0..num_alt {
            let _ = cur.string()?;
        }
        if cur.remaining() >= 4 {
            let _flags = cur.u32()?;
        }
    }
    Ok(OpenRgbSnapshotDevice {
        name,
        vendor,
        serial,
        location,
        active_mode: active_mode_name,
        colors,
        zones,
    })
}

fn parse_mode(cur: &mut Cursor<'_>, version: u32) -> Result<String> {
    let name = cur.string()?;
    if version < 6 {
        let _value = cur.i32()?;
    }
    let _flags = cur.u32()?;
    let _speed_min = cur.u32()?;
    let _speed_max = cur.u32()?;
    if version >= 3 {
        let _brightness_min = cur.u32()?;
        let _brightness_max = cur.u32()?;
    }
    let _colors_min = cur.u32()?;
    let _colors_max = cur.u32()?;
    let _speed = cur.u32()?;
    if version >= 3 {
        let _brightness = cur.u32()?;
    }
    let _direction = cur.u32()?;
    let _color_mode = cur.u32()?;
    let num_colors = cur.u16()?;
    for _ in 0..num_colors {
        let _ = cur.u32()?;
    }
    Ok(name)
}

fn parse_zone(cur: &mut Cursor<'_>, version: u32) -> Result<(String, u32)> {
    let name = cur.string()?;
    let _zone_type = cur.i32()?;
    let _leds_min = cur.u32()?;
    let _leds_max = cur.u32()?;
    let leds_count = cur.u32()?;
    let matrix_len = cur.u16()? as usize;
    if matrix_len > 0 {
        let _ = cur.take(matrix_len)?;
    }
    if version >= 4 {
        let num_segments = cur.u16()?;
        for _ in 0..num_segments {
            let _ = cur.string()?;
            let _ = cur.i32()?;
            let _ = cur.u32()?;
            let _ = cur.u32()?;
        }
    }
    if version >= 5 {
        let _flags = cur.u32()?;
    }
    Ok((name, leds_count))
}

/// Build a minimal protocol-v5 `.orp` blob for tests.
pub fn encode_test_orp(devices: &[OpenRgbSnapshotDevice]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(ORP_MAGIC);
    out.extend_from_slice(&5u32.to_le_bytes());
    for device in devices {
        let body = encode_controller(device);
        let size = (body.len() + 4) as u32;
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&body);
    }
    out
}

fn encode_controller(device: &OpenRgbSnapshotDevice) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&0i32.to_le_bytes());
    write_string(&mut body, &device.name);
    write_string(&mut body, &device.vendor);
    write_string(&mut body, "imported");
    write_string(&mut body, "1.0");
    write_string(&mut body, &device.serial);
    write_string(&mut body, &device.location);
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&0i32.to_le_bytes());
    write_string(&mut body, &device.active_mode);
    body.extend_from_slice(&0i32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&(device.zones.len() as u16).to_le_bytes());
    for (name, leds) in &device.zones {
        write_string(&mut body, name);
        body.extend_from_slice(&1i32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&leds.to_le_bytes());
        body.extend_from_slice(&leds.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
    }
    body.extend_from_slice(&(device.colors.len() as u16).to_le_bytes());
    for _ in &device.colors {
        write_string(&mut body, "LED");
        body.extend_from_slice(&0u32.to_le_bytes());
    }
    body.extend_from_slice(&(device.colors.len() as u16).to_le_bytes());
    for color in &device.colors {
        body.extend_from_slice(&color.to_openrgb_u32().to_le_bytes());
    }
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body
}

fn write_string(buf: &mut Vec<u8>, value: &str) {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(0);
    buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orp_round_trip_skips_g512() {
        let devices = vec![
            OpenRgbSnapshotDevice {
                name: "ASUS ROG MAXIMUS Z790 DARK HERO".into(),
                vendor: "ASUS".into(),
                serial: "BOARD".into(),
                location: "HID: /dev/hidraw6".into(),
                active_mode: "Static".into(),
                colors: vec![Rgb::DEFAULT_PURPLE; 5],
                zones: vec![
                    ("Aura Mainboard".into(), 1),
                    ("Aura Addressable 1".into(), 1),
                ],
            },
            OpenRgbSnapshotDevice {
                name: "Logitech G513 RGB".into(),
                vendor: "Logitech".into(),
                serial: "KEYBOARD".into(),
                location: "HID: /dev/hidraw14".into(),
                active_mode: "Static".into(),
                colors: vec![Rgb::WHITE],
                zones: vec![("Keyboard".into(), 1)],
            },
        ];
        let bytes = encode_test_orp(&devices);
        let parsed = parse_orp(&bytes).unwrap();
        assert_eq!(parsed.len(), 2);
        let profile =
            import_openrgb_orp_bytes(&bytes, &OwnershipTable::hardware_defaults()).unwrap();
        assert_eq!(profile.devices.len(), 1);
        assert!(profile
            .devices
            .values()
            .any(|d| d.name.as_deref() == Some("ASUS ROG MAXIMUS Z790 DARK HERO")));
    }
}
