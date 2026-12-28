use crate::device::{BackendKind, DeviceId};
use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Single-owner table: each device id maps to exactly one backend.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OwnershipTable {
    owners: HashMap<String, BackendKind>,
}

impl OwnershipTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Nick's desktop defaults: G512 owned by rgb-g512, Galahad II by lianli-daemon,
    /// everything else by OpenRGB.
    pub fn nick_defaults() -> Self {
        let mut table = Self::new();
        table.assign(
            DeviceId::from_usb(0x046d, 0xc33c, Some("0C76315F3931")),
            BackendKind::G512,
        );
        table.assign(DeviceId::new("usb:046d:c33c"), BackendKind::G512);
        table.assign(DeviceId::new("g512"), BackendKind::G512);
        table.assign(DeviceId::new("hid:0416:7395:1-10.1"), BackendKind::LianLi);
        table.assign(DeviceId::new("lianli-galahad"), BackendKind::LianLi);
        table.assign(
            DeviceId::from_usb(0x0b05, 0x18f3, Some("9876543210")),
            BackendKind::OpenRgb,
        );
        table.assign(
            DeviceId::from_usb(0x1532, 0x0c02, Some("382416V02101054")),
            BackendKind::OpenRgb,
        );
        for addr in [0x70, 0x71, 0x72, 0x73] {
            table.assign(DeviceId::from_i2c("i2c-3", addr), BackendKind::OpenRgb);
        }
        table
    }

    pub fn assign(&mut self, id: DeviceId, backend: BackendKind) {
        self.owners.insert(id.0, backend);
    }

    pub fn owner_of(&self, id: &DeviceId) -> Option<BackendKind> {
        if let Some(owner) = self.owners.get(id.as_str()) {
            return Some(*owner);
        }
        // Fall back to USB VID:PID prefix matches (serial may change formatting).
        for (key, owner) in &self.owners {
            if id.as_str().starts_with(key) || key.starts_with(id.as_str()) {
                return Some(*owner);
            }
        }
        if id.as_str().contains("046d:c33c") || id.as_str().contains("046d:c342") {
            return Some(BackendKind::G512);
        }
        if id.as_str().contains("0416:7395") || id.as_str().starts_with("hid:0416:7395") {
            return Some(BackendKind::LianLi);
        }
        None
    }

    pub fn require_owner(&self, id: &DeviceId) -> Result<BackendKind> {
        self.owner_of(id)
            .ok_or_else(|| CoreError::UnownedDevice(id.to_string()))
    }

    pub fn is_owned_by(&self, id: &DeviceId, backend: BackendKind) -> bool {
        self.owner_of(id) == Some(backend)
    }

    /// True when OpenRGB must skip this device because another backend owns it.
    pub fn openrgb_should_skip(&self, id: &DeviceId, name: &str) -> bool {
        if matches!(
            self.owner_of(id),
            Some(BackendKind::G512 | BackendKind::LianLi)
        ) {
            return true;
        }
        let lower = name.to_ascii_lowercase();
        lower.contains("g512")
            || lower.contains("g513")
            || lower.contains("galahad")
            || id.as_str().contains("046d:c33c")
            || id.as_str().contains("0416:7395")
    }

    pub fn entries(&self) -> impl Iterator<Item = (&String, &BackendKind)> {
        self.owners.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g512_and_galahad_are_not_owned_by_openrgb() {
        let table = OwnershipTable::nick_defaults();
        let g512 = DeviceId::from_usb(0x046d, 0xc33c, Some("0C76315F3931"));
        let aio = DeviceId::new("hid:0416:7395:1-10.1");
        assert_eq!(table.owner_of(&g512), Some(BackendKind::G512));
        assert_eq!(table.owner_of(&aio), Some(BackendKind::LianLi));
        assert!(table.openrgb_should_skip(&g512, "Logitech G513 RGB"));
        assert!(table.openrgb_should_skip(&aio, "Lian Li Galahad II LCD"));
    }
}
