use crate::device::DiscoveredDevice;
use crate::engine::ApplyReport;
use serde::{Deserialize, Serialize};

/// Default system socket for rgb-masterd.
pub const DEFAULT_SOCKET_PATH: &str = "/run/rgb-master/rgb-master.sock";

/// JSON-line request from CLI/GUI to rgb-masterd.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum DaemonRequest {
    #[serde(rename = "status")]
    Status,
    #[serde(rename = "devices")]
    Devices,
    #[serde(rename = "apply")]
    Apply { profile: String },
    #[serde(rename = "set-color")]
    SetColor {
        device: String,
        color: String,
        #[serde(default)]
        zone: Option<String>,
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
