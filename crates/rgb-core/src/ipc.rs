use crate::color::Rgb;
use crate::device::DiscoveredDevice;
use crate::engine::ApplyReport;
use crate::profile::Profile;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Default system socket for rgb-masterd.
pub const DEFAULT_SOCKET_PATH: &str = "/run/rgb-master/rgb-master.sock";

/// Maximum JSON-line IPC request or response, including the trailing newline.
pub const MAX_IPC_LINE_BYTES: usize = 2 * 1024 * 1024;

/// Resolve the control socket from the environment.
///
/// Order: `RGB_MASTER_SOCKET`, `$XDG_RUNTIME_DIR/rgb-master.sock` when it
/// exists or when a user runtime dir is present, then the system path.
pub fn resolve_socket_path() -> PathBuf {
    if let Some(explicit) = std::env::var_os("RGB_MASTER_SOCKET") {
        return PathBuf::from(explicit);
    }
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let user = PathBuf::from(&runtime).join("rgb-master.sock");
        if user.exists() {
            return user;
        }
        let nested = PathBuf::from(&runtime)
            .join("rgb-master")
            .join("rgb-master.sock");
        if nested.exists() {
            return nested;
        }
        if !PathBuf::from(DEFAULT_SOCKET_PATH).exists() {
            return user;
        }
    }
    PathBuf::from(DEFAULT_SOCKET_PATH)
}

/// JSON-line request from CLI/GUI to rgb-masterd.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum DaemonRequest {
    #[serde(rename = "status")]
    Status,
    #[serde(rename = "devices")]
    Devices,
    #[serde(rename = "state")]
    State,
    #[serde(rename = "list-modes")]
    ListModes { device: String },
    #[serde(rename = "apply")]
    Apply { profile: String },
    #[serde(rename = "set-color")]
    SetColor {
        device: String,
        color: String,
        #[serde(default)]
        zone: Option<String>,
        /// Live preview: record desired state and return before hardware settles.
        #[serde(default)]
        preview: bool,
        /// Client write generation. Older values are ignored. 0 lets the daemon assign one.
        #[serde(default)]
        generation: u64,
    },
    #[serde(rename = "set-effect")]
    SetEffect {
        device: String,
        #[serde(default)]
        zone: Option<String>,
        mode: String,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        preview: bool,
        #[serde(default)]
        generation: u64,
    },
    #[serde(rename = "sync-all")]
    SyncAll {
        color: String,
        #[serde(default)]
        preview: bool,
        #[serde(default)]
        generation: u64,
    },
    #[serde(rename = "all-off")]
    AllOff,
    #[serde(rename = "all-on")]
    AllOn,
    #[serde(rename = "brightness")]
    Brightness {
        percent: u8,
        #[serde(default)]
        preview: bool,
    },
    #[serde(rename = "list-profiles")]
    ListProfiles,
    #[serde(rename = "save-profile")]
    SaveProfile {
        name: String,
        #[serde(default)]
        profile: Option<Profile>,
    },
    #[serde(rename = "import-lianli")]
    ImportLianLi {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        save_as: Option<String>,
    },
    #[serde(rename = "import-openrgb")]
    ImportOpenRgb {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        save_as: Option<String>,
    },
    #[serde(rename = "reload")]
    Reload,
    #[serde(rename = "hotplug")]
    Hotplug,
    #[serde(rename = "snapshot")]
    Snapshot,
    #[serde(rename = "restore")]
    Restore { snapshot: serde_json::Value },
    #[serde(rename = "set-keyboard")]
    SetKeyboard {
        device: String,
        effect: crate::effect::Effect,
        #[serde(default)]
        preview: bool,
        #[serde(default)]
        generation: u64,
    },
    #[serde(rename = "keyboard-stats")]
    KeyboardStats,
    #[serde(rename = "lianli-aio")]
    LianliAio,
    #[serde(rename = "lianli-aio-write")]
    LianliAioWrite { patch: serde_json::Value },
    #[serde(rename = "lianli-check-media")]
    LianliCheckMedia {
        path: String,
        media_type: String,
    },
    #[serde(rename = "lianli-import-media")]
    LianliImportMedia { path: String },
    #[serde(rename = "lianli-preview")]
    LianliPreview { template_id: String },
    #[serde(rename = "lianli-retry-media")]
    LianliRetryMedia,
}

/// Live reactive-loop counters. Paths only; never key codes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyboardLoopStatus {
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidraw: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evdev: Option<String>,
    #[serde(default)]
    pub fps: f32,
    #[serde(default)]
    pub frames: u64,
    #[serde(default)]
    pub writes: u64,
    #[serde(default)]
    pub presses: u64,
    #[serde(default)]
    pub frames_last_second: u32,
    #[serde(default)]
    pub writes_last_second: u32,
    #[serde(default)]
    pub presses_last_second: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendStatus {
    pub name: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub active_profile: Option<String>,
    pub openrgb_up: bool,
    pub lianli_up: bool,
    pub g512_up: bool,
    pub device_count: usize,
    #[serde(default)]
    pub backends: Vec<BackendStatus>,
    #[serde(default)]
    pub keyboard_loop: KeyboardLoopStatus,
}

/// Combined snapshot used by the tray and window. Cheap enough to poll.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiState {
    pub status: DaemonStatus,
    pub devices: Vec<DiscoveredDevice>,
    pub profiles: Vec<String>,
    pub brightness: u8,
    pub lighting_on: bool,
    /// Live G512 keyboard effect, when the daemon has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<crate::effect::Effect>,
    #[serde(
        default,
        skip_serializing_if = "crate::effect::KeyboardLayout::is_empty"
    )]
    pub keyboard_layout: crate::effect::KeyboardLayout,
    /// Monotonic write generation per device id. Older values must not replace newer ones.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub generations: std::collections::BTreeMap<String, u64>,
    #[serde(default)]
    pub keyboard_loop: KeyboardLoopStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModesPayload {
    pub device: String,
    pub modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilesPayload {
    pub profiles: Vec<String>,
    pub active_profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum DaemonResponse {
    #[serde(rename = "ok")]
    Ok { data: serde_json::Value },
    #[serde(rename = "error")]
    Error { message: String },
}

impl DaemonResponse {
    pub fn ok(data: impl Serialize) -> Self {
        Self::Ok {
            data: serde_json::to_value(data).unwrap_or(serde_json::Value::Null),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::Error {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicesPayload {
    pub devices: Vec<DiscoveredDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyPayload {
    pub report: ApplyReport,
}

/// Scale an RGB color by a 0–100 brightness percent.
pub fn scale_color(color: Rgb, percent: u8) -> Rgb {
    let percent = percent.min(100) as u16;
    Rgb::new(
        ((color.r as u16 * percent) / 100) as u8,
        ((color.g as u16 * percent) / 100) as u8,
        ((color.b as u16 * percent) / 100) as u8,
    )
}
