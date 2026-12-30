use crate::client::Client;
use rgb_core::color::Rgb;
use rgb_core::device::DiscoveredDevice;
use rgb_core::ipc::{BackendStatus, UiState};

#[derive(Debug, Clone)]
pub struct DeviceView {
    pub device: DiscoveredDevice,
    pub selected_zone: Option<String>,
    pub mode: String,
    pub color: Rgb,
}

#[derive(Debug, Clone)]
pub struct UiModel {
    pub connected: bool,
    pub error: Option<String>,
    pub backends: Vec<BackendStatus>,
    pub devices: Vec<DeviceView>,
    pub profiles: Vec<String>,
    pub active_profile: Option<String>,
    pub selected: usize,
    pub sync_color: Rgb,
    pub brightness: u8,
    pub lighting_on: bool,
    pub save_name: String,
}

impl Default for UiModel {
    fn default() -> Self {
        Self {
            connected: false,
            error: None,
            backends: Vec::new(),
            devices: Vec::new(),
            profiles: Vec::new(),
            active_profile: None,
            selected: 0,
            sync_color: Rgb::DEFAULT_PURPLE,
            brightness: 100,
            lighting_on: true,
            save_name: "default".into(),
        }
    }
}

impl UiModel {
    pub fn refresh(&mut self, client: &Client) {
        match client.state() {
            Ok(state) => self.apply_state(state),
            Err(err) => {
                self.connected = false;
                self.error = Some(err.to_string());
            }
        }
    }

    pub fn apply_state(&mut self, state: UiState) {
        let selected_id = self
            .devices
            .get(self.selected)
            .map(|d| d.device.id.to_string());
        self.connected = true;
        self.error = None;
        self.backends = state.status.backends;
        self.profiles = state.profiles;
        self.active_profile = state.status.active_profile;
        self.brightness = state.brightness;
        self.lighting_on = state.lighting_on;
        self.devices = state
            .devices
            .into_iter()
            .map(|device| {
                let mode = device
                    .active_mode
                    .clone()
                    .or_else(|| device.modes.first().cloned())
                    .unwrap_or_else(|| "Static".into());
                DeviceView {
                    color: device.color.unwrap_or(self.sync_color),
                    selected_zone: device.zones.first().map(|z| z.name.clone()),
                    mode,
                    device,
                }
            })
            .collect();
        if let Some(id) = selected_id {
            if let Some(idx) = self
                .devices
                .iter()
                .position(|d| d.device.id.as_str() == id)
            {
                self.selected = idx;
            }
        }
        if self.selected >= self.devices.len() {
            self.selected = 0;
        }
    }

    pub fn selected_device(&self) -> Option<&DeviceView> {
        self.devices.get(self.selected)
    }

    pub fn selected_device_mut(&mut self) -> Option<&mut DeviceView> {
        self.devices.get_mut(self.selected)
    }
}
