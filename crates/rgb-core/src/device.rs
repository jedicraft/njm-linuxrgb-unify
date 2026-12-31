use serde::{Deserialize, Serialize};
use std::fmt;

/// Which hardware backend owns a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    OpenRgb,
    LianLi,
    G512,
}

impl BackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenRgb => "openrgb",
            Self::LianLi => "lianli",
            Self::G512 => "g512",
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stable identifier for a lighting device.
///
/// Prefer hardware serials when present so USB reconnects keep the same id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

impl DeviceId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn from_usb(vid: u16, pid: u16, serial: Option<&str>) -> Self {
        match serial.filter(|s| !s.is_empty()) {
            Some(serial) => Self(format!("usb:{vid:04x}:{pid:04x}:{serial}")),
            None => Self(format!("usb:{vid:04x}:{pid:04x}")),
        }
    }

    pub fn from_i2c(bus: &str, address: u8) -> Self {
        Self(format!("i2c:{bus}:{address:02x}"))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for DeviceId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl From<String> for DeviceId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// A zone reported by a backend during discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneInfo {
    pub name: String,
    pub led_count: u32,
    /// Last desired or reported mode for this zone, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Last desired or reported color for this zone, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::color::Rgb>,
}

/// Device snapshot returned by discovery / status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    pub id: DeviceId,
    pub name: String,
    pub backend: BackendKind,
    pub vendor: Option<String>,
    pub serial: Option<String>,
    pub location: Option<String>,
    pub zones: Vec<ZoneInfo>,
    pub led_count: u32,
    /// Lighting modes this device currently reports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::color::Rgb>,
}

/// USB / I2C / HID match criteria stored in a profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// I2C slave address such as `0x70`. Matches regardless of bus number so
    /// DRAM sticks survive adapter renumbering after a reinstall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i2c_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidraw: Option<String>,
}

impl DeviceMatch {
    pub fn matches_discovered(&self, device: &DiscoveredDevice) -> bool {
        if let Some(serial) = &self.serial {
            let wanted = serial.trim();
            let got = device.serial.as_deref().map(str::trim);
            if got != Some(wanted) && !device.id.as_str().contains(wanted) {
                return false;
            }
        }
        if let Some(name) = &self.name {
            if !device
                .name
                .to_ascii_lowercase()
                .contains(&name.to_ascii_lowercase())
            {
                return false;
            }
        }
        if let Some(location) = &self.location {
            if device.location.as_deref() != Some(location.as_str()) {
                return false;
            }
        }
        if let Some(address) = &self.i2c_address {
            if !location_has_i2c_address(device.location.as_deref(), address) {
                return false;
            }
        }
        true
    }
}

fn location_has_i2c_address(location: Option<&str>, address: &str) -> bool {
    let Some(location) = location else {
        return false;
    };
    let wanted = normalize_i2c_address(address);
    location
        .split(|c: char| !c.is_ascii_hexdigit() && c != 'x' && c != 'X')
        .any(|token| normalize_i2c_address(token) == wanted)
}

fn normalize_i2c_address(value: &str) -> String {
    let trimmed = value
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    trimmed.to_ascii_lowercase()
}
