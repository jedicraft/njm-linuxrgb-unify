use crate::backend::{LcdControl, LightingBackend};
use crate::device::{BackendKind, DeviceId, DiscoveredDevice};
use crate::effect::DeviceSetting;
use crate::error::{CoreError, Result};
use crate::ownership::OwnershipTable;
use crate::profile::Profile;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Result of applying one device from a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceApplyResult {
    pub device_id: String,
    pub backend: BackendKind,
    pub ok: bool,
    pub message: String,
}

/// Aggregate result of [`Engine::apply_profile`]. Partial failures do not abort
/// remaining devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub profile: String,
    pub results: Vec<DeviceApplyResult>,
}

impl ApplyReport {
    pub fn all_ok(&self) -> bool {
        self.results.iter().all(|r| r.ok)
    }

    pub fn failure_count(&self) -> usize {
        self.results.iter().filter(|r| !r.ok).count()
    }
}

/// Hosts backends and is the single writer for lighting state.
pub struct Engine {
    ownership: OwnershipTable,
    backends: Vec<Box<dyn LightingBackend>>,
    lcd: Option<Box<dyn LcdControl>>,
}

impl Engine {
    pub fn new(ownership: OwnershipTable) -> Self {
        Self {
            ownership,
            backends: Vec::new(),
            lcd: None,
        }
    }

    pub fn ownership(&self) -> &OwnershipTable {
        &self.ownership
    }

    pub fn ownership_mut(&mut self) -> &mut OwnershipTable {
        &mut self.ownership
    }

    pub fn register_backend(&mut self, backend: Box<dyn LightingBackend>) {
        self.backends.push(backend);
    }

    pub fn register_lcd(&mut self, lcd: Box<dyn LcdControl>) {
        self.lcd = Some(lcd);
    }

    pub fn discover_all(&mut self) -> Vec<DiscoveredDevice> {
        let mut devices = Vec::new();
        for backend in &mut self.backends {
            match backend.discover() {
                Ok(found) => devices.extend(found),
                Err(err) => warn!(backend = backend.name(), error = %err, "discover failed"),
            }
        }
        devices
    }

    /// Unified write path used by boot, suspend/resume, USB hotplug, CLI, and GUI.
    pub fn apply_profile(&mut self, profile: &Profile) -> Result<ApplyReport> {
        profile.validate()?;
        info!(profile = %profile.name, devices = profile.device_count(), "applying profile");
        let mut results = Vec::new();
        for setting in profile.devices.values() {
            results.push(self.apply_device_setting(setting));
        }
        Ok(ApplyReport {
            profile: profile.name.clone(),
            results,
        })
    }

    pub fn apply_device_setting(&mut self, setting: &DeviceSetting) -> DeviceApplyResult {
        let id = setting.device_id();
        let owner = match self.ownership.owner_of(&id).or(Some(setting.backend)) {
            Some(owner) => owner,
            None => {
                return DeviceApplyResult {
                    device_id: setting.id.clone(),
                    backend: setting.backend,
                    ok: false,
                    message: format!("no owner for {}", setting.id),
                };
            }
        };

        if owner != setting.backend {
            return DeviceApplyResult {
                device_id: setting.id.clone(),
                backend: setting.backend,
                ok: false,
                message: format!(
                    "profile backend {} does not match owner {owner}",
                    setting.backend
                ),
            };
        }

        let apply_result = self.dispatch_lighting(owner, setting);
        let lcd_result = if let Some(lcd) = &setting.lcd {
            self.dispatch_lcd(&setting.id, lcd)
        } else {
            Ok(())
        };

        match (apply_result, lcd_result) {
            (Ok(()), Ok(())) => DeviceApplyResult {
                device_id: setting.id.clone(),
                backend: owner,
                ok: true,
                message: "applied".into(),
            },
            (Err(err), Ok(())) | (Ok(()), Err(err)) => DeviceApplyResult {
                device_id: setting.id.clone(),
                backend: owner,
                ok: false,
                message: err.to_string(),
            },
            (Err(light), Err(lcd)) => DeviceApplyResult {
                device_id: setting.id.clone(),
                backend: owner,
                ok: false,
                message: format!("{light}; LCD: {lcd}"),
            },
        }
    }

    fn dispatch_lighting(&mut self, owner: BackendKind, setting: &DeviceSetting) -> Result<()> {
        let backend = self
            .backends
            .iter_mut()
            .find(|b| b.kind() == owner)
            .ok_or_else(|| CoreError::msg(format!("backend {owner} is not registered")))?;
        backend.apply_device(setting)
    }

    fn dispatch_lcd(&mut self, device_id: &str, setting: &crate::effect::LcdSetting) -> Result<()> {
        match self.lcd.as_mut() {
            Some(lcd) => lcd.apply_lcd(device_id, setting),
            None => Err(CoreError::msg("LCD control backend is not registered")),
        }
    }

    pub fn backend_available(&mut self, kind: BackendKind) -> bool {
        self.backends
            .iter_mut()
            .find(|b| b.kind() == kind)
            .map(|b| b.is_available())
            .unwrap_or(false)
    }

    pub fn set_owner(&mut self, id: DeviceId, backend: BackendKind) {
        self.ownership.assign(id, backend);
    }
}
