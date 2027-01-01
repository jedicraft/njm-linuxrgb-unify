use crate::backend::{BackendAvailability, LcdControl, LightingBackend};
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
        for device in &mut devices {
            if device.modes.is_empty() {
                if let Some(backend) = self
                    .backends
                    .iter_mut()
                    .find(|b| b.kind() == device.backend)
                {
                    device.modes = backend.device_modes(device);
                }
            }
        }
        devices
    }

    /// Unified write path used by boot, suspend/resume, USB hotplug, CLI, and GUI.
    pub fn apply_profile(&mut self, profile: &Profile) -> Result<ApplyReport> {
        profile.validate()?;
        info!(profile = %profile.name, devices = profile.device_count(), "applying profile");
        let settings: Vec<DeviceSetting> = profile.devices.values().cloned().collect();
        Ok(ApplyReport {
            profile: profile.name.clone(),
            results: self.apply_settings(&settings),
        })
    }

    /// Apply device settings with one thread per backend so OpenRGB, G512, and
    /// Lian Li writes overlap. Latest setting per device should already be chosen
    /// by the caller.
    pub fn apply_settings(&mut self, settings: &[DeviceSetting]) -> Vec<DeviceApplyResult> {
        if settings.len() <= 1 {
            return settings
                .iter()
                .map(|setting| self.apply_device_setting(setting))
                .collect();
        }
        let mut grouped: Vec<(BackendKind, Vec<DeviceSetting>)> = Vec::new();
        for setting in settings {
            let owner = self
                .ownership
                .owner_of(&setting.device_id())
                .unwrap_or(setting.backend);
            if let Some((_, list)) = grouped.iter_mut().find(|(kind, _)| *kind == owner) {
                list.push(setting.clone());
            } else {
                grouped.push((owner, vec![setting.clone()]));
            }
        }
        if grouped.len() <= 1 {
            return settings
                .iter()
                .map(|setting| self.apply_device_setting(setting))
                .collect();
        }

        let mut backends = std::mem::take(&mut self.backends);
        let ownership = self.ownership.clone();
        let lcd_settings: Vec<(String, crate::effect::LcdSetting)> = settings
            .iter()
            .filter_map(|setting| {
                setting
                    .lcd
                    .as_ref()
                    .filter(|lcd| !lcd.is_unset())
                    .map(|lcd| (setting.id.clone(), lcd.clone()))
            })
            .collect();
        let mut results = Vec::new();
        std::thread::scope(|scope| {
            let mut joins = Vec::new();
            for mut backend in backends.drain(..) {
                let kind = backend.kind();
                let owned: Vec<DeviceSetting> = grouped
                    .iter()
                    .find(|(group, _)| *group == kind)
                    .map(|(_, list)| list.clone())
                    .unwrap_or_default();
                let ownership = ownership.clone();
                joins.push(scope.spawn(move || {
                    let mut applied = Vec::new();
                    for setting in owned {
                        let id = setting.device_id();
                        let owner = ownership.owner_of(&id).unwrap_or(setting.backend);
                        if owner != setting.backend {
                            applied.push(DeviceApplyResult {
                                device_id: setting.id.clone(),
                                backend: setting.backend,
                                ok: false,
                                message: format!(
                                    "profile backend {} does not match owner {owner}",
                                    setting.backend
                                ),
                            });
                            continue;
                        }
                        match backend.apply_device(&setting) {
                            Ok(()) => applied.push(DeviceApplyResult {
                                device_id: setting.id.clone(),
                                backend: owner,
                                ok: true,
                                message: "applied".into(),
                            }),
                            Err(err) => applied.push(DeviceApplyResult {
                                device_id: setting.id.clone(),
                                backend: owner,
                                ok: false,
                                message: err.to_string(),
                            }),
                        }
                    }
                    (backend, applied)
                }));
            }
            for join in joins {
                let (backend, applied) = join.join().expect("backend apply thread");
                backends.push(backend);
                results.extend(applied);
            }
        });
        self.backends = backends;
        for (device_id, lcd) in lcd_settings {
            if let Err(err) = self.dispatch_lcd(&device_id, &lcd) {
                if let Some(result) = results.iter_mut().find(|r| r.device_id == device_id) {
                    result.ok = false;
                    result.message = format!("{}; LCD: {err}", result.message);
                }
            }
        }
        results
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
            if lcd.is_unset() {
                Ok(())
            } else {
                self.dispatch_lcd(&setting.id, lcd)
            }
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
        self.backend_availability(kind).available
    }

    pub fn disconnect_backend(&mut self, kind: BackendKind) {
        if let Some(backend) = self.backends.iter_mut().find(|b| b.kind() == kind) {
            backend.disconnect();
        }
    }

    pub fn backend_availability(&mut self, kind: BackendKind) -> BackendAvailability {
        self.backends
            .iter_mut()
            .find(|b| b.kind() == kind)
            .map(|b| b.availability())
            .unwrap_or_else(|| {
                BackendAvailability::down(format!("backend {kind} is not registered"))
            })
    }

    /// Apply only the profile devices owned by `kind`. Used when a backend
    /// becomes available after the control socket is already listening.
    pub fn apply_profile_for_backend(
        &mut self,
        profile: &Profile,
        kind: BackendKind,
    ) -> Result<ApplyReport> {
        profile.validate()?;
        let settings: Vec<DeviceSetting> = profile
            .devices
            .values()
            .filter(|setting| setting.backend == kind)
            .cloned()
            .collect();
        Ok(ApplyReport {
            profile: profile.name.clone(),
            results: self.apply_settings(&settings),
        })
    }

    pub fn set_owner(&mut self, id: DeviceId, backend: BackendKind) {
        self.ownership.assign(id, backend);
    }
}
