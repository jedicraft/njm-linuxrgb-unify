use crate::client::Client;
use rgb_core::color::Rgb;
use rgb_core::device::DiscoveredDevice;
use rgb_core::ipc::{BackendStatus, UiState};
use std::collections::BTreeMap;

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
    pub keyboard_effect: String,
    pub fade_ms: u32,
    pub press_color: Rgb,
    pub random_color: bool,
    pub key_colors: BTreeMap<String, Rgb>,
    pub selected_keys: Vec<String>,
    pending_colors: BTreeMap<String, Rgb>,
    pending_modes: BTreeMap<String, String>,
    pending_sync_color: Option<Rgb>,
    pending_brightness: Option<u8>,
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
            keyboard_effect: "static".into(),
            fade_ms: 700,
            press_color: Rgb::new(255, 255, 0),
            random_color: false,
            key_colors: BTreeMap::new(),
            selected_keys: Vec::new(),
            pending_colors: BTreeMap::new(),
            pending_modes: BTreeMap::new(),
            pending_sync_color: None,
            pending_brightness: None,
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

    pub fn note_color(&mut self, device_id: &str, color: Rgb) {
        self.pending_colors.insert(device_id.to_string(), color);
        if let Some(view) = self
            .devices
            .iter_mut()
            .find(|view| view.device.id.as_str() == device_id)
        {
            view.color = color;
        }
    }

    pub fn note_mode(&mut self, device_id: &str, mode: String) {
        self.pending_modes
            .insert(device_id.to_string(), mode.clone());
        if let Some(view) = self
            .devices
            .iter_mut()
            .find(|view| view.device.id.as_str() == device_id)
        {
            view.mode = mode;
        }
    }

    pub fn note_sync_color(&mut self, color: Rgb) {
        self.sync_color = color;
        self.pending_sync_color = Some(color);
        for view in &mut self.devices {
            view.color = color;
            self.pending_colors
                .insert(view.device.id.to_string(), color);
        }
    }

    pub fn note_brightness(&mut self, percent: u8) {
        self.brightness = percent;
        self.pending_brightness = Some(percent);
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
        if self.pending_brightness == Some(state.brightness) {
            self.pending_brightness = None;
        }
        if self.pending_brightness.is_none() {
            self.brightness = state.brightness;
        }
        self.lighting_on = state.lighting_on;
        if let Some(effect) = &state.keyboard {
            self.keyboard_effect = match effect {
                rgb_core::Effect::EchoPress { .. } => "echo-press".into(),
                rgb_core::Effect::Ripple { .. } => "ripple".into(),
                rgb_core::Effect::Direct { .. } => "static".into(),
                _ => "static".into(),
            };
            match effect {
                rgb_core::Effect::EchoPress {
                    fade_ms,
                    press_color,
                    random_color,
                    colors,
                    fill,
                } => {
                    self.fade_ms = *fade_ms;
                    self.press_color = *press_color;
                    self.random_color = *random_color;
                    self.key_colors = colors.clone();
                    if self.key_colors.is_empty() {
                        self.key_colors = state.keyboard_layout.keys.clone();
                    }
                    let _ = fill;
                }
                rgb_core::Effect::Ripple {
                    duration_ms,
                    press_color,
                    random_color,
                    colors,
                    ..
                } => {
                    self.fade_ms = *duration_ms;
                    self.press_color = *press_color;
                    self.random_color = *random_color;
                    self.key_colors = colors.clone();
                }
                rgb_core::Effect::Direct { colors, .. } => {
                    self.key_colors = colors.clone();
                }
                _ => {
                    if !state.keyboard_layout.keys.is_empty() {
                        self.key_colors = state.keyboard_layout.keys.clone();
                    }
                }
            }
        } else if !state.keyboard_layout.keys.is_empty() {
            self.key_colors = state.keyboard_layout.keys.clone();
        }
        if let Some(pending) = self.pending_sync_color {
            if state
                .devices
                .iter()
                .all(|device| device.color == Some(pending))
            {
                self.pending_sync_color = None;
            } else {
                self.sync_color = pending;
            }
        }
        let previous = self.devices.clone();
        let mut next = Vec::new();
        for device in state.devices {
            let id = device.id.to_string();
            let prior = previous
                .iter()
                .find(|view| view.device.id.as_str() == device.id.as_str());
            let daemon_mode = reported_mode(&device);
            let daemon_color = device.color;
            if self.pending_modes.get(&id).is_some_and(|mode| {
                daemon_mode
                    .as_deref()
                    .is_some_and(|reported| reported.eq_ignore_ascii_case(mode))
            }) {
                self.pending_modes.remove(&id);
            }
            if self
                .pending_colors
                .get(&id)
                .is_some_and(|color| daemon_color == Some(*color))
            {
                self.pending_colors.remove(&id);
            }
            let mode = self
                .pending_modes
                .get(&id)
                .cloned()
                .or(daemon_mode)
                .or_else(|| prior.map(|view| view.mode.clone()))
                .unwrap_or_else(|| fallback_mode(&device.modes));
            let mode = if device.modes.is_empty()
                || device
                    .modes
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(&mode))
            {
                mode
            } else {
                fallback_mode(&device.modes)
            };
            let color = self
                .pending_colors
                .get(&id)
                .copied()
                .or(daemon_color)
                .or_else(|| prior.map(|view| view.color))
                .unwrap_or(self.sync_color);
            next.push(DeviceView {
                color,
                selected_zone: prior
                    .and_then(|view| view.selected_zone.clone())
                    .or_else(|| device.zones.first().map(|z| z.name.clone())),
                mode,
                device,
            });
        }
        self.devices = next;
        if let Some(id) = selected_id {
            if let Some(idx) = self.devices.iter().position(|d| d.device.id.as_str() == id) {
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

fn reported_mode(device: &DiscoveredDevice) -> Option<String> {
    device
        .active_mode
        .clone()
        .or_else(|| device.zones.iter().find_map(|zone| zone.mode.clone()))
}

fn fallback_mode(modes: &[String]) -> String {
    modes
        .iter()
        .find(|mode| mode.eq_ignore_ascii_case("Static"))
        .cloned()
        .or_else(|| {
            modes
                .iter()
                .find(|mode| !mode.eq_ignore_ascii_case("Off"))
                .cloned()
        })
        .or_else(|| modes.first().cloned())
        .unwrap_or_else(|| "Static".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgb_core::device::{BackendKind, DeviceId, ZoneInfo};
    use rgb_core::ipc::{DaemonStatus, UiState};

    fn galahad(mode: Option<&str>, color: Option<Rgb>) -> DiscoveredDevice {
        DiscoveredDevice {
            id: DeviceId::new("hid:0416:7395:1-10.1"),
            name: "Galahad II Vision AIO".into(),
            backend: BackendKind::LianLi,
            vendor: Some("Lian Li".into()),
            serial: Some("hid:0416:7395:1-10.1".into()),
            location: None,
            zones: vec![
                ZoneInfo {
                    name: "Pump Head".into(),
                    led_count: 12,
                    mode: mode.map(|m| m.to_string()),
                    color,
                },
                ZoneInfo {
                    name: "Fans".into(),
                    led_count: 24,
                    mode: mode.map(|m| m.to_string()),
                    color,
                },
            ],
            led_count: 36,
            modes: vec![
                "Off".into(),
                "Static".into(),
                "Rainbow".into(),
                "RainbowMorph".into(),
                "Breathing".into(),
                "Runway".into(),
                "Meteor".into(),
            ],
            active_mode: mode.map(|m| m.to_string()),
            color,
        }
    }

    fn state_with(device: DiscoveredDevice) -> UiState {
        UiState {
            status: DaemonStatus {
                version: "test".into(),
                active_profile: Some("default".into()),
                openrgb_up: true,
                lianli_up: true,
                g512_up: true,
                device_count: 1,
                backends: Vec::new(),
            },
            devices: vec![device],
            profiles: vec!["default".into()],
            brightness: 100,
            lighting_on: true,
            keyboard: None,
            keyboard_layout: Default::default(),
        }
    }

    #[test]
    fn pending_mode_and_color_survive_stale_polls_until_daemon_acks() {
        let mut model = UiModel::default();
        model.apply_state(state_with(galahad(Some("Off"), Some(Rgb::DEFAULT_PURPLE))));
        assert_eq!(model.devices[0].mode, "Off");
        assert!(!model.devices[0]
            .device
            .modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case("Direct")));

        model.note_mode("hid:0416:7395:1-10.1", "Static".into());
        model.note_color("hid:0416:7395:1-10.1", Rgb::new(0, 255, 0));

        // Daemon still reports the previous Off/purple snapshot.
        model.apply_state(state_with(galahad(Some("Off"), Some(Rgb::DEFAULT_PURPLE))));
        assert_eq!(model.devices[0].mode, "Static");
        assert_eq!(model.devices[0].color, Rgb::new(0, 255, 0));

        // Once the daemon reports the desired mode and color, pending clears
        // and later polls keep the acknowledged values.
        model.apply_state(state_with(galahad(
            Some("Static"),
            Some(Rgb::new(0, 255, 0)),
        )));
        assert_eq!(model.devices[0].mode, "Static");
        assert_eq!(model.devices[0].color, Rgb::new(0, 255, 0));
        model.apply_state(state_with(galahad(
            Some("Static"),
            Some(Rgb::new(0, 255, 0)),
        )));
        assert_eq!(model.devices[0].mode, "Static");
        assert_eq!(model.devices[0].color, Rgb::new(0, 255, 0));
    }

    #[test]
    fn missing_active_mode_does_not_fall_back_to_off() {
        let mut model = UiModel::default();
        model.apply_state(state_with(galahad(None, None)));
        assert_eq!(model.devices[0].mode, "Static");
    }
}
