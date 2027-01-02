//! OpenRGB SDK protocol v5 framing and device-description parsing.

use crate::error::{OpenRgbError, Result};
use rgb_core::color::Rgb;

pub const MAGIC: &[u8; 4] = b"ORGB";
pub const HEADER_LEN: usize = 16;
pub const CLIENT_PROTOCOL: u32 = 5;
/// Upper bound for a single SDK payload. Device descriptions are far smaller.
pub const MAX_PACKET_BYTES: u32 = 8 * 1024 * 1024;
pub const MAX_CONTROLLERS: u32 = 256;

pub const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
pub const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
pub const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
pub const PKT_SET_CLIENT_NAME: u32 = 50;
pub const PKT_DEVICE_LIST_UPDATED: u32 = 100;
pub const PKT_UPDATE_LEDS: u32 = 1050;
pub const PKT_UPDATE_ZONE_LEDS: u32 = 1051;
pub const PKT_UPDATE_SINGLE_LED: u32 = 1052;
pub const PKT_SET_CUSTOM_MODE: u32 = 1100;
pub const PKT_UPDATE_MODE: u32 = 1101;

/// OpenRGB `MODE_FLAG_HAS_PER_LED_COLOR`.
pub const MODE_FLAG_HAS_PER_LED_COLOR: u32 = 1 << 5;
/// OpenRGB `MODE_FLAG_HAS_MODE_SPECIFIC_COLOR`.
pub const MODE_FLAG_HAS_MODE_SPECIFIC_COLOR: u32 = 1 << 6;
/// OpenRGB `MODE_FLAG_HAS_BRIGHTNESS`.
pub const MODE_FLAG_HAS_BRIGHTNESS: u32 = 1 << 4;
/// OpenRGB `MODE_COLORS_PER_LED`.
pub const MODE_COLORS_PER_LED: u32 = 1;
/// OpenRGB `MODE_COLORS_MODE_SPECIFIC`.
pub const MODE_COLORS_MODE_SPECIFIC: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketHeader {
    pub device_id: u32,
    pub packet_id: u32,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub header: PacketHeader,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn new(device_id: u32, packet_id: u32, payload: Vec<u8>) -> Self {
        Self {
            header: PacketHeader {
                device_id,
                packet_id,
                size: payload.len() as u32,
            },
            payload,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.header.device_id.to_le_bytes());
        out.extend_from_slice(&self.header.packet_id.to_le_bytes());
        out.extend_from_slice(&self.header.size.to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode_header(buf: &[u8; HEADER_LEN]) -> Result<PacketHeader> {
        if &buf[0..4] != MAGIC {
            return Err(OpenRgbError::Protocol("missing ORGB magic".into()));
        }
        Ok(PacketHeader {
            device_id: u32::from_le_bytes(buf[4..8].try_into().unwrap()),
            packet_id: u32::from_le_bytes(buf[8..12].try_into().unwrap()),
            size: u32::from_le_bytes(buf[12..16].try_into().unwrap()),
        })
    }
}

#[derive(Debug, Clone)]
pub struct OpenRgbMode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

#[derive(Debug, Clone)]
pub struct OpenRgbZone {
    pub name: String,
    pub zone_type: i32,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
}

#[derive(Debug, Clone)]
pub struct OpenRgbController {
    pub index: u32,
    pub device_type: i32,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<OpenRgbMode>,
    pub zones: Vec<OpenRgbZone>,
    pub leds: Vec<String>,
    pub colors: Vec<Rgb>,
}

impl OpenRgbMode {
    /// True when this mode paints from the per-LED color buffer (`UpdateLEDs`).
    pub fn uses_per_led_colors(&self) -> bool {
        self.color_mode == MODE_COLORS_PER_LED || self.flags & MODE_FLAG_HAS_PER_LED_COLOR != 0
    }

    /// True when this mode takes one (or a few) colors on the mode itself.
    pub fn uses_mode_specific_colors(&self) -> bool {
        self.color_mode == MODE_COLORS_MODE_SPECIFIC
            || self.flags & MODE_FLAG_HAS_MODE_SPECIFIC_COLOR != 0
    }

    pub fn has_brightness(&self) -> bool {
        self.flags & MODE_FLAG_HAS_BRIGHTNESS != 0
    }
}

impl OpenRgbController {
    pub fn find_mode(&self, names: &[&str]) -> Option<(usize, &OpenRgbMode)> {
        for wanted in names {
            if let Some((idx, mode)) = self
                .modes
                .iter()
                .enumerate()
                .find(|(_, mode)| mode.name.eq_ignore_ascii_case(wanted))
            {
                return Some((idx, mode));
            }
        }
        None
    }

    pub fn find_per_led_mode(&self) -> Option<(usize, &OpenRgbMode)> {
        self.modes
            .iter()
            .enumerate()
            .find(|(_, mode)| mode.uses_per_led_colors() && !mode.uses_mode_specific_colors())
            .or_else(|| {
                self.modes
                    .iter()
                    .enumerate()
                    .find(|(_, mode)| mode.uses_per_led_colors())
            })
    }
}

pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            return Err(OpenRgbError::Protocol(
                "truncated device description".into(),
            ));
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

pub fn parse_controller_data(
    index: u32,
    payload: &[u8],
    protocol: u32,
) -> Result<OpenRgbController> {
    if payload.len() < 4 {
        return Err(OpenRgbError::Protocol("controller data too short".into()));
    }
    let data_size = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
    let body = if payload.len() >= data_size && data_size >= 4 {
        &payload[4..data_size.min(payload.len())]
    } else {
        &payload[4..]
    };
    parse_device_block(index, body, protocol)
}

pub fn parse_device_block(index: u32, body: &[u8], protocol: u32) -> Result<OpenRgbController> {
    let mut cur = Cursor::new(body);
    let device_type = cur.i32()?;
    let name = cur.string()?;
    let vendor = if protocol >= 1 {
        cur.string()?
    } else {
        String::new()
    };
    let description = cur.string()?;
    let version = cur.string()?;
    let serial = cur.string()?.trim().to_string();
    let location = cur.string()?;
    let num_modes = cur.u16()?;
    let active_mode = cur.i32()?;
    let mut modes = Vec::new();
    for _ in 0..num_modes {
        modes.push(parse_mode(&mut cur, protocol)?);
    }
    let num_zones = cur.u16()?;
    let mut zones = Vec::new();
    for _ in 0..num_zones {
        zones.push(parse_zone(&mut cur, protocol)?);
    }
    let num_leds = cur.u16()?;
    let mut leds = Vec::new();
    for _ in 0..num_leds {
        leds.push(cur.string()?);
        if protocol < 6 {
            let _value = cur.u32()?;
        }
    }
    // OpenRGB 1.0rc2 protocol 5 serializes colors, then alternate LED names,
    // then controller flags. See RGBController::GetDeviceDescription.
    let num_colors = cur.u16()?;
    let mut colors = Vec::new();
    for _ in 0..num_colors {
        colors.push(Rgb::from_openrgb_u32(cur.u32()?));
    }
    if protocol >= 5 {
        let num_alt = cur.u16()?;
        for _ in 0..num_alt {
            let _ = cur.string()?;
        }
        let _flags = cur.u32()?;
    }
    Ok(OpenRgbController {
        index,
        device_type,
        name,
        vendor,
        description,
        version,
        serial,
        location,
        active_mode,
        modes,
        zones,
        leds,
        colors,
    })
}

fn parse_mode(cur: &mut Cursor<'_>, protocol: u32) -> Result<OpenRgbMode> {
    let name = cur.string()?;
    let value = if protocol < 6 { cur.i32()? } else { 0 };
    let flags = cur.u32()?;
    let speed_min = cur.u32()?;
    let speed_max = cur.u32()?;
    let (brightness_min, brightness_max) = if protocol >= 3 {
        (cur.u32()?, cur.u32()?)
    } else {
        (0, 0)
    };
    let colors_min = cur.u32()?;
    let colors_max = cur.u32()?;
    let speed = cur.u32()?;
    let brightness = if protocol >= 3 { cur.u32()? } else { 0 };
    let direction = cur.u32()?;
    let color_mode = cur.u32()?;
    let num_colors = cur.u16()?;
    let mut colors = Vec::new();
    for _ in 0..num_colors {
        colors.push(Rgb::from_openrgb_u32(cur.u32()?));
    }
    Ok(OpenRgbMode {
        name,
        value,
        flags,
        speed_min,
        speed_max,
        brightness_min,
        brightness_max,
        colors_min,
        colors_max,
        speed,
        brightness,
        direction,
        color_mode,
        colors,
    })
}

fn parse_zone(cur: &mut Cursor<'_>, protocol: u32) -> Result<OpenRgbZone> {
    let name = cur.string()?;
    let zone_type = cur.i32()?;
    let leds_min = cur.u32()?;
    let leds_max = cur.u32()?;
    let leds_count = cur.u32()?;
    let matrix_len = cur.u16()? as usize;
    if matrix_len > 0 {
        let _ = cur.take(matrix_len)?;
    }
    if protocol >= 4 {
        let num_segments = cur.u16()?;
        for _ in 0..num_segments {
            let _ = cur.string()?;
            let _ = cur.i32()?;
            let _ = cur.u32()?;
            let _ = cur.u32()?;
        }
    }
    if protocol >= 5 {
        let _flags = cur.u32()?;
    }
    Ok(OpenRgbZone {
        name,
        zone_type,
        leds_min,
        leds_max,
        leds_count,
    })
}

pub fn encode_mode(mode: &OpenRgbMode, protocol: u32) -> Vec<u8> {
    let mut out = Vec::new();
    write_string(&mut out, &mode.name);
    if protocol < 6 {
        out.extend_from_slice(&mode.value.to_le_bytes());
    }
    out.extend_from_slice(&mode.flags.to_le_bytes());
    out.extend_from_slice(&mode.speed_min.to_le_bytes());
    out.extend_from_slice(&mode.speed_max.to_le_bytes());
    if protocol >= 3 {
        out.extend_from_slice(&mode.brightness_min.to_le_bytes());
        out.extend_from_slice(&mode.brightness_max.to_le_bytes());
    }
    out.extend_from_slice(&mode.colors_min.to_le_bytes());
    out.extend_from_slice(&mode.colors_max.to_le_bytes());
    out.extend_from_slice(&mode.speed.to_le_bytes());
    if protocol >= 3 {
        out.extend_from_slice(&mode.brightness.to_le_bytes());
    }
    out.extend_from_slice(&mode.direction.to_le_bytes());
    out.extend_from_slice(&mode.color_mode.to_le_bytes());
    out.extend_from_slice(&(mode.colors.len() as u16).to_le_bytes());
    for color in &mode.colors {
        out.extend_from_slice(&color.to_openrgb_u32().to_le_bytes());
    }
    out
}

pub fn encode_update_mode(mode_idx: i32, mode: &OpenRgbMode, protocol: u32) -> Vec<u8> {
    let mode_bytes = encode_mode(mode, protocol);
    let mut out = Vec::new();
    let data_size = 4 + 4 + mode_bytes.len();
    out.extend_from_slice(&(data_size as u32).to_le_bytes());
    out.extend_from_slice(&mode_idx.to_le_bytes());
    out.extend_from_slice(&mode_bytes);
    out
}

pub fn encode_update_leds(colors: &[Rgb]) -> Vec<u8> {
    let mut out = Vec::new();
    let data_size = 4 + 2 + colors.len() * 4;
    out.extend_from_slice(&(data_size as u32).to_le_bytes());
    out.extend_from_slice(&(colors.len() as u16).to_le_bytes());
    for color in colors {
        out.extend_from_slice(&color.to_openrgb_u32().to_le_bytes());
    }
    out
}

pub fn encode_update_zone_leds(zone_idx: u32, colors: &[Rgb]) -> Vec<u8> {
    let mut out = Vec::new();
    let data_size = 4 + 4 + 2 + colors.len() * 4;
    out.extend_from_slice(&(data_size as u32).to_le_bytes());
    out.extend_from_slice(&zone_idx.to_le_bytes());
    out.extend_from_slice(&(colors.len() as u16).to_le_bytes());
    for color in colors {
        out.extend_from_slice(&color.to_openrgb_u32().to_le_bytes());
    }
    out
}

pub fn write_string(buf: &mut Vec<u8>, value: &str) {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(0);
    buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(&bytes);
}

/// Encode a protocol-v5 controller description for mock servers and tests.
pub fn encode_controller_data(controller: &OpenRgbController, protocol: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&controller.device_type.to_le_bytes());
    write_string(&mut body, &controller.name);
    if protocol >= 1 {
        write_string(&mut body, &controller.vendor);
    }
    write_string(&mut body, &controller.description);
    write_string(&mut body, &controller.version);
    write_string(&mut body, &controller.serial);
    write_string(&mut body, &controller.location);
    body.extend_from_slice(&(controller.modes.len() as u16).to_le_bytes());
    body.extend_from_slice(&controller.active_mode.to_le_bytes());
    for mode in &controller.modes {
        body.extend_from_slice(&encode_mode(mode, protocol));
    }
    body.extend_from_slice(&(controller.zones.len() as u16).to_le_bytes());
    for zone in &controller.zones {
        write_string(&mut body, &zone.name);
        body.extend_from_slice(&zone.zone_type.to_le_bytes());
        body.extend_from_slice(&zone.leds_min.to_le_bytes());
        body.extend_from_slice(&zone.leds_max.to_le_bytes());
        body.extend_from_slice(&zone.leds_count.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        if protocol >= 4 {
            body.extend_from_slice(&0u16.to_le_bytes());
        }
        if protocol >= 5 {
            body.extend_from_slice(&0u32.to_le_bytes());
        }
    }
    body.extend_from_slice(&(controller.leds.len() as u16).to_le_bytes());
    for led in &controller.leds {
        write_string(&mut body, led);
        if protocol < 6 {
            body.extend_from_slice(&0u32.to_le_bytes());
        }
    }
    body.extend_from_slice(&(controller.colors.len() as u16).to_le_bytes());
    for color in &controller.colors {
        body.extend_from_slice(&color.to_openrgb_u32().to_le_bytes());
    }
    if protocol >= 5 {
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
    }
    let mut payload = Vec::new();
    payload.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    payload.extend_from_slice(&body);
    payload
}

pub fn sample_mode(name: &str, color: Rgb) -> OpenRgbMode {
    OpenRgbMode {
        name: name.into(),
        value: 0,
        flags: MODE_FLAG_HAS_MODE_SPECIFIC_COLOR,
        speed_min: 0,
        speed_max: 0,
        brightness_min: 0,
        brightness_max: 100,
        colors_min: 1,
        colors_max: 1,
        speed: 0,
        brightness: 100,
        direction: 0,
        color_mode: MODE_COLORS_MODE_SPECIFIC,
        colors: vec![color],
    }
}
