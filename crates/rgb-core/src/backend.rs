use crate::device::DiscoveredDevice;
use crate::effect::{DeviceSetting, LcdSetting};
use crate::error::Result;

/// Unified write path implemented by every hardware backend.
pub trait LightingBackend: Send {
    fn kind(&self) -> crate::device::BackendKind;

    fn name(&self) -> &'static str {
        self.kind().as_str()
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>>;

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()>;

    fn is_available(&mut self) -> bool {
        self.discover().map(|d| !d.is_empty()).unwrap_or(false)
    }
}

/// LCD control implemented by the Lian Li backend.
pub trait LcdControl: Send {
    fn apply_lcd(&mut self, device_id: &str, setting: &LcdSetting) -> Result<()>;
}
