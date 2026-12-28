use crate::device::BackendKind;
use crate::effect::DeviceSetting;
use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Unified lighting + LCD profile applied by boot, resume, hotplug, CLI, and GUI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceSetting>,
}

impl Profile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            devices: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(CoreError::InvalidProfile("profile name is empty".into()));
        }
        for (key, device) in &self.devices {
            if device.id.is_empty() {
                return Err(CoreError::InvalidProfile(format!(
                    "device '{key}' is missing an id"
                )));
            }
            if device.backend == BackendKind::LianLi
                && device.lcd.is_none()
                && device.zones.is_empty()
            {
                return Err(CoreError::InvalidProfile(format!(
                    "Lian Li device '{key}' has neither zones nor LCD settings"
                )));
            }
        }
        Ok(())
    }

    pub fn device_count(&self) -> usize {
        self.devices.len()
    }
}
