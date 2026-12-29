use crate::device::DiscoveredDevice;
use crate::effect::{DeviceSetting, LcdSetting};
use crate::error::Result;
use serde::{Deserialize, Serialize};

/// Availability of one lighting backend, including a human-readable reason
/// when the backend cannot currently talk to hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendAvailability {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl BackendAvailability {
    pub fn up() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub fn down(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
        }
    }
}

/// Unified write path implemented by every hardware backend.
pub trait LightingBackend: Send {
    fn kind(&self) -> crate::device::BackendKind;

    fn name(&self) -> &'static str {
        self.kind().as_str()
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>>;

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()>;

    fn is_available(&mut self) -> bool {
        self.availability().available
    }

    fn availability(&mut self) -> BackendAvailability {
        match self.discover() {
            Ok(devices) if !devices.is_empty() => BackendAvailability::up(),
            Ok(_) => BackendAvailability::down(format!("{} found no devices", self.name())),
            Err(err) => BackendAvailability::down(err.to_string()),
        }
    }
}

/// LCD control implemented by the Lian Li backend.
pub trait LcdControl: Send {
    fn apply_lcd(&mut self, device_id: &str, setting: &LcdSetting) -> Result<()>;
}
