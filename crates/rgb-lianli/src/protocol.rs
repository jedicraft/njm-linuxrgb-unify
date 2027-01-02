use serde::{Deserialize, Serialize};

pub const DEFAULT_SYSTEM_SOCKET: &str = "/run/lianli/lianli-daemon.sock";
pub const DEFAULT_OPENRGB_PORT: u16 = 6743;
pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const CLIENT_VERSION: &str = "1.1.6";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteGuard {
    pub client_version: String,
    pub protocol_version: u32,
    pub instance_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub version: String,
    pub protocol_version: u32,
    pub instance_id: String,
    pub pid: u32,
    pub mode: String,
    pub config_path: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl DaemonInfo {
    pub fn write_guard(&self) -> WriteGuard {
        WriteGuard {
            // The daemon requires the client version to match its own version.
            client_version: self.version.clone(),
            protocol_version: self.protocol_version,
            instance_id: self.instance_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum IpcRequest {
    Ping,
    GetDaemonInfo,
    ListDevices,
    GetConfig,
    GetRgbCapabilities,
    GetTelemetry,
    ListSensors,
    GetLcdTemplates,
    CheckMediaAccess {
        lcds: Vec<serde_json::Value>,
        templates: Vec<serde_json::Value>,
    },
    RenderTemplatePreview {
        template: serde_json::Value,
        width: u32,
        height: u32,
    },
    RetryMedia,
    Guarded {
        guard: WriteGuard,
        request: Box<IpcRequest>,
    },
    SetConfig {
        config: serde_json::Value,
    },
    SetRgbEffect {
        device_id: String,
        zone: u8,
        effect: RgbEffect,
    },
    SetRgbDirect {
        device_id: String,
        zone: u8,
        colors: Vec<[u8; 3]>,
    },
    SetLcdMedia {
        device_id: String,
        config: serde_json::Value,
    },
    SetLcdBrightness {
        device_id: String,
        brightness: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    SetRgbConfig {
        config: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RgbEffect {
    pub mode: String,
    #[serde(default = "default_colors")]
    pub colors: Vec<[u8; 3]>,
    #[serde(default = "default_speed")]
    pub speed: u8,
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    #[serde(default)]
    pub direction: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    #[serde(default)]
    pub disabled: bool,
}

fn default_colors() -> Vec<[u8; 3]> {
    vec![[0, 0, 0]]
}
fn default_speed() -> u8 {
    2
}
fn default_brightness() -> u8 {
    4
}
fn default_scope() -> String {
    "All".into()
}

impl RgbEffect {
    pub fn static_color(color: [u8; 3]) -> Self {
        Self {
            mode: "Static".into(),
            colors: vec![color],
            speed: 2,
            brightness: 4,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: false,
        }
    }

    pub fn off() -> Self {
        Self {
            mode: "Off".into(),
            colors: vec![[0, 0, 0]],
            speed: 2,
            brightness: 0,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: true,
        }
    }

    pub fn breathing(color: [u8; 3]) -> Self {
        Self {
            mode: "Breathing".into(),
            colors: vec![color],
            speed: 2,
            brightness: 4,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: false,
        }
    }

    pub fn rainbow() -> Self {
        Self {
            mode: "Rainbow".into(),
            colors: vec![],
            speed: 2,
            brightness: 4,
            direction: "Clockwise".into(),
            scope: "All".into(),
            disabled: false,
        }
    }

    /// Kept for callers that still request a cycle; Galahad II Vision firmware
    /// has no ColorCycle mode, so this maps to Rainbow.
    pub fn cycle() -> Self {
        Self::rainbow()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RgbDeviceCapabilities {
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub supported_modes: Vec<String>,
    #[serde(default)]
    pub supports_direct: bool,
    #[serde(default)]
    pub zones: Vec<RgbZoneCaps>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RgbZoneCaps {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub led_count: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LcdConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(rename = "type")]
    pub media_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgb: Option<[u8; 3]>,
    #[serde(default)]
    pub orientation: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum IpcResponse {
    #[serde(rename = "ok")]
    Ok { data: serde_json::Value },
    #[serde(rename = "error")]
    Error { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub serial: Option<String>,
    #[serde(default)]
    pub vid: u16,
    #[serde(default)]
    pub pid: u16,
    #[serde(default)]
    pub has_lcd: bool,
    #[serde(default)]
    pub has_rgb: bool,
    #[serde(default)]
    pub has_fan: bool,
    #[serde(default)]
    pub has_pump: bool,
    #[serde(default)]
    pub has_pump_control: bool,
    #[serde(default)]
    pub fan_count: Option<u8>,
    #[serde(default)]
    pub rgb_zone_count: Option<u8>,
    #[serde(default)]
    pub screen_width: Option<u32>,
    #[serde(default)]
    pub screen_height: Option<u32>,
}
