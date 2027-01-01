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
    pending_generations: BTreeMap<String, u64>,
    seen_generations: BTreeMap<String, u64>,
    pending_keyboard: bool,
    keyboard_generation: u64,
    pub hex_drafts: BTreeMap<String, String>,
    pub hex_invalid: BTreeMap<String, bool>,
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
            pending_generations: BTreeMap::new(),
            seen_generations: BTreeMap::new(),
            pending_keyboard: false,
            keyboard_generation: 0,
            hex_drafts: BTreeMap::new(),
            hex_invalid: BTreeMap::new(),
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

    pub fn note_color(&mut self, device_id: &str, color: Rgb) -> u64 {
        let generation = self.next_generation(device_id);
        self.pending_colors.insert(device_id.to_string(), color);
        self.pending_generations
            .insert(device_id.to_string(), generation);
        if let Some(view) = self
            .devices
            .iter_mut()
            .find(|view| view.device.id.as_str() == device_id)
        {
            view.color = color;
        }
        generation
    }

    pub fn next_generation(&mut self, device_id: &str) -> u64 {
        let next = self
            .seen_generations
            .get(device_id)
            .copied()
            .unwrap_or(0)
            .max(
                self.pending_generations
                    .get(device_id)
                    .copied()
                    .unwrap_or(0),
            )
            + 1;
        self.pending_generations.insert(device_id.to_string(), next);
        self.seen_generations
            .entry(device_id.to_string())
            .and_modify(|seen| *seen = (*seen).max(next.saturating_sub(1)))
            .or_insert(0);
        next
    }

    pub fn observe_generation(&mut self, device_id: &str, generation: u64) {
        let seen = self.seen_generations.get(device_id).copied().unwrap_or(0);
        if generation >= seen {
            self.seen_generations
                .insert(device_id.to_string(), generation);
        }
    }

    pub fn note_keyboard_edit(&mut self, device_id: &str) -> u64 {
        self.pending_keyboard = true;
        let generation = self.next_generation(device_id);
        self.keyboard_generation = generation;
        generation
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

    pub fn note_sync_color(&mut self, color: Rgb) -> u64 {
        self.sync_color = color;
        self.pending_sync_color = Some(color);
        let mut generation = 0;
        let ids: Vec<String> = self
            .devices
            .iter()
            .map(|view| view.device.id.to_string())
            .collect();
        for id in ids {
            generation = self.note_color(&id, color);
        }
        generation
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
        if let Some(name) = state.status.active_profile {
            self.active_profile = Some(name);
        } else if self.active_profile.is_none() {
            self.active_profile = self
                .profiles
                .iter()
                .find(|name| name.as_str() == "default")
                .cloned()
                .or_else(|| self.profiles.first().cloned());
        }
        if self.pending_brightness == Some(state.brightness) {
            self.pending_brightness = None;
        }
        if self.pending_brightness.is_none() {
            self.brightness = state.brightness;
        }
        self.lighting_on = state.lighting_on;
        for (id, generation) in &state.generations {
            self.observe_generation(id, *generation);
        }
        let keyboard_gen = state
            .devices
            .iter()
            .find(|device| device.backend == rgb_core::BackendKind::G512)
            .and_then(|device| state.generations.get(device.id.as_str()).copied())
            .unwrap_or(0);
        let daemon_keyboard_effect = state.keyboard.as_ref().map(keyboard_effect_id);
        let keyboard_acked = daemon_keyboard_effect.as_deref()
            == Some(self.keyboard_effect.as_str())
            && keyboard_gen >= self.keyboard_generation;
        let stale_keyboard = self.pending_keyboard && !keyboard_acked;
        if !stale_keyboard {
            if keyboard_acked || !self.pending_keyboard {
                self.pending_keyboard = false;
            }
            if let Some(effect) = &state.keyboard {
                self.keyboard_effect = keyboard_effect_id(effect);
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
            let daemon_gen = state.generations.get(&id).copied().unwrap_or(0);
            let seen = self.seen_generations.get(&id).copied().unwrap_or(0);
            let pending_gen = self.pending_generations.get(&id).copied().unwrap_or(0);
            let stale = daemon_gen < seen || (pending_gen != 0 && daemon_gen < pending_gen);
            if !stale {
                self.seen_generations
                    .insert(id.clone(), daemon_gen.max(seen));
            }
            if self.pending_modes.get(&id).is_some_and(|mode| {
                daemon_mode
                    .as_deref()
                    .is_some_and(|reported| reported.eq_ignore_ascii_case(mode))
            }) && !stale
            {
                self.pending_modes.remove(&id);
            }
            if !stale
                && self
                    .pending_colors
                    .get(&id)
                    .is_some_and(|color| daemon_color == Some(*color))
                && daemon_gen >= pending_gen
            {
                self.pending_colors.remove(&id);
                self.pending_generations.remove(&id);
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
                .or_else(|| {
                    if stale {
                        prior.map(|view| view.color)
                    } else {
                        daemon_color
                    }
                })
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

fn keyboard_effect_id(effect: &rgb_core::Effect) -> String {
    match effect {
        rgb_core::Effect::EchoPress { .. } => "echo-press".into(),
        rgb_core::Effect::Ripple { .. } => "ripple".into(),
        rgb_core::Effect::Direct { .. } | rgb_core::Effect::Static { .. } => "static".into(),
        rgb_core::Effect::Off => "off".into(),
        rgb_core::Effect::Breathing { .. } => "breathing".into(),
        rgb_core::Effect::Cycle { .. } => "cycle".into(),
        rgb_core::Effect::Mode { name, .. } => name.to_ascii_lowercase(),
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
                keyboard_loop: Default::default(),
            },
            devices: vec![device],
            profiles: vec!["default".into()],
            brightness: 100,
            lighting_on: true,
            keyboard: None,
            keyboard_layout: Default::default(),
            generations: Default::default(),
            keyboard_loop: Default::default(),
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
        let _ = model.note_color("hid:0416:7395:1-10.1", Rgb::new(0, 255, 0));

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

    #[test]
    fn stale_poll_after_newer_preview_does_not_hop_back_to_old_color() {
        let mut model = UiModel::default();
        let mut first = state_with(galahad(Some("Static"), Some(Rgb::DEFAULT_PURPLE)));
        first.generations.insert("hid:0416:7395:1-10.1".into(), 1);
        model.apply_state(first);

        let newer = Rgb::new(0, 255, 0);
        let generation = model.note_color("hid:0416:7395:1-10.1", newer);
        assert_eq!(model.devices[0].color, newer);

        // Cached poll from before the preview ACK still reports the old color.
        let mut stale = state_with(galahad(Some("Static"), Some(Rgb::DEFAULT_PURPLE)));
        stale.generations.insert("hid:0416:7395:1-10.1".into(), 1);
        model.apply_state(stale);
        assert_eq!(
            model.devices[0].color, newer,
            "stale poll must not restore the pre-drag color"
        );

        // Daemon ACK of the newer generation may clear pending.
        let mut ack = state_with(galahad(Some("Static"), Some(newer)));
        ack.generations
            .insert("hid:0416:7395:1-10.1".into(), generation.max(2));
        model.apply_state(ack);
        assert_eq!(model.devices[0].color, newer);

        // A later stale snapshot with the old generation must still be ignored.
        let mut replay = state_with(galahad(Some("Static"), Some(Rgb::DEFAULT_PURPLE)));
        replay.generations.insert("hid:0416:7395:1-10.1".into(), 1);
        model.apply_state(replay);
        assert_eq!(model.devices[0].color, newer);
    }

    #[test]
    fn active_profile_stays_visible_when_openrgb_is_down() {
        let mut model = UiModel::default();
        let mut state = state_with(galahad(Some("Static"), Some(Rgb::DEFAULT_PURPLE)));
        model.apply_state(state.clone());
        assert_eq!(model.active_profile.as_deref(), Some("default"));

        state.status.active_profile = None;
        state.status.openrgb_up = false;
        model.apply_state(state);
        assert_eq!(model.active_profile.as_deref(), Some("default"));
    }

    #[test]
    fn echo_press_selection_survives_stale_static_poll() {
        let mut model = UiModel::default();
        let mut device = galahad(Some("Static"), Some(Rgb::DEFAULT_PURPLE));
        device.backend = BackendKind::G512;
        device.id = DeviceId::new("usb:046d:c33c");
        device.modes = vec![
            "Off".into(),
            "Static".into(),
            "EchoPress".into(),
            "Ripple".into(),
        ];
        let mut first = state_with(device.clone());
        first.generations.insert("usb:046d:c33c".into(), 4);
        first.keyboard = Some(rgb_core::Effect::Static {
            color: Rgb::DEFAULT_PURPLE,
        });
        model.apply_state(first);
        assert_eq!(model.keyboard_effect, "static");

        model.keyboard_effect = "echo-press".into();
        let generation = model.note_keyboard_edit("usb:046d:c33c");
        assert!(generation > 4);

        let mut stale = state_with(device);
        stale.generations.insert("usb:046d:c33c".into(), 4);
        stale.keyboard = Some(rgb_core::Effect::Static {
            color: Rgb::DEFAULT_PURPLE,
        });
        model.apply_state(stale);
        assert_eq!(
            model.keyboard_effect, "echo-press",
            "stale Static poll must not undo the Echo press selection"
        );
    }
}
