use crate::config::DaemonConfig;
use crate::keyboard::KeyboardHub;
use crate::openrgb_launch::gui_without_sdk_reason;
use rgb_core::backend::BackendAvailability;
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceMatch};
use rgb_core::effect::{DeviceSetting, Effect, ZoneSetting};
use rgb_core::engine::Engine;
use rgb_core::import_lianli::import_lianli_config;
use rgb_core::import_openrgb::{import_openrgb_orp, snapshot_to_profile};
use rgb_core::ipc::{
    scale_color, BackendStatus, DaemonRequest, DaemonResponse, DaemonStatus, ModesPayload,
    ProfilesPayload, UiState,
};
use rgb_core::ownership::OwnershipTable;
use rgb_core::profile::Profile;
use rgb_core::store::{sanitize_profile_name, ProfileStore};
use rgb_core::VERSION;
use rgb_g512::OptionalG512Backend;
use rgb_lianli::LianLiBackend;
use rgb_openrgb::{set_verify_writes, snapshot_live, OpenRgbBackend};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;
use tracing::{info, warn};

pub struct DaemonRuntime {
    pub config: DaemonConfig,
    pub engine: Engine,
    pub store: ProfileStore,
    pub active_profile: Option<String>,
    applied_backends: HashSet<BackendKind>,
    live: Option<Profile>,
    brightness: u8,
    lighting_on: bool,
    pending: BTreeMap<String, DeviceSetting>,
    last_preview: Option<Instant>,
    preview_needs_verify: bool,
    device_cache: Vec<rgb_core::DiscoveredDevice>,
    pub keyboard: KeyboardHub,
    generations: BTreeMap<String, u64>,
    pending_generation: BTreeMap<String, u64>,
    settle_generation: BTreeMap<String, u64>,
    settle_devices: Vec<String>,
    persist_dirty: bool,
    persist_after: Option<Instant>,
    openrgb_closed: bool,
    pub lcd_media_migrated: std::sync::atomic::AtomicBool,
    pub openrgb_launch_status: Arc<std::sync::Mutex<crate::openrgb_launch::OpenRgbLaunchStatus>>,
}

impl DaemonRuntime {
    pub fn new(config: DaemonConfig) -> Self {
        let ownership = OwnershipTable::hardware_defaults();
        let mut engine = Engine::new(ownership.clone());
        engine.register_backend(Box::new(OpenRgbBackend::new(
            config.openrgb_host.clone(),
            config.openrgb_port,
            ownership,
        )));
        let lianli = LianLiBackend::new(config.lianli_socket.clone());
        engine.register_backend(Box::new(lianli));
        engine.register_lcd(Box::new(LianLiBackend::new(config.lianli_socket.clone())));
        engine.register_backend(Box::new(OptionalG512Backend::probe()));
        let store = ProfileStore::new(config.profile_dir.clone());
        let default_profile = config.default_profile.clone();
        Self {
            config,
            engine,
            store,
            active_profile: Some(default_profile),
            applied_backends: HashSet::new(),
            live: None,
            brightness: 100,
            lighting_on: true,
            pending: BTreeMap::new(),
            last_preview: None,
            preview_needs_verify: false,
            device_cache: Vec::new(),
            keyboard: KeyboardHub::new(),
            generations: BTreeMap::new(),
            pending_generation: BTreeMap::new(),
            settle_generation: BTreeMap::new(),
            settle_devices: Vec::new(),
            persist_dirty: false,
            persist_after: None,
            openrgb_closed: false,
            lcd_media_migrated: std::sync::atomic::AtomicBool::new(false),
            openrgb_launch_status: Arc::new(std::sync::Mutex::new(
                crate::openrgb_launch::OpenRgbLaunchStatus::default(),
            )),
        }
    }

    /// Close the SDK client before OpenRGB is signalled, so TIME_WAIT stays on
    /// our ephemeral port instead of local port 6742.
    pub fn close_openrgb_client(&mut self) {
        self.openrgb_closed = true;
        self.engine.disconnect_backend(BackendKind::OpenRgb);
    }

    fn mark_live_dirty(&mut self) {
        self.persist_dirty = true;
        self.persist_after = Some(Instant::now() + std::time::Duration::from_millis(1500));
    }

    pub fn persist_live_if_due(&mut self) {
        if !self.persist_dirty {
            return;
        }
        if !self.pending.is_empty() || self.preview_needs_verify {
            return;
        }
        let Some(after) = self.persist_after else {
            return;
        };
        if Instant::now() < after {
            return;
        }
        if let Err(err) = self.persist_live_now() {
            warn!(error = %err, "failed to persist live state to the active profile");
        }
    }

    pub fn persist_live_now(&mut self) -> rgb_core::Result<()> {
        if !self.persist_dirty {
            return Ok(());
        }
        let Some(live) = self.live.clone() else {
            self.persist_dirty = false;
            return Ok(());
        };
        let name = self
            .active_profile
            .clone()
            .unwrap_or_else(|| self.config.default_profile.clone());
        let mut stored = match self.store.load(&name) {
            Ok(profile) => profile,
            Err(_) => {
                let mut profile = live;
                profile.name = name;
                self.store.save(&profile)?;
                self.persist_dirty = false;
                self.persist_after = None;
                return Ok(());
            }
        };
        stored.name = name;
        merge_live_into_stored(&mut stored, &live);
        let path = self.store.save(&stored)?;
        info!(path = %path.display(), "persisted live state to active profile");
        self.persist_dirty = false;
        self.persist_after = None;
        Ok(())
    }

    fn current_generation(&self, device_id: &str) -> u64 {
        self.generations.get(device_id).copied().unwrap_or(0)
    }

    fn accept_generation(&mut self, device_id: &str, requested: u64) -> Option<u64> {
        let current = self.current_generation(device_id);
        if requested != 0 && requested < current {
            return None;
        }
        let next = if requested == 0 {
            current + 1
        } else {
            requested.max(current + 1)
        };
        self.generations.insert(device_id.to_string(), next);
        Some(next)
    }

    fn bump_all_generations(&mut self) {
        let ids: Vec<String> = self
            .live
            .as_ref()
            .map(|profile| {
                profile
                    .devices
                    .values()
                    .map(|setting| setting.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            let next = self.current_generation(&id) + 1;
            self.generations.insert(id, next);
        }
    }

    fn sync_keyboard_hub(&self) {
        let g512: Vec<&DeviceSetting> = self
            .live
            .as_ref()
            .map(|profile| {
                profile
                    .devices
                    .values()
                    .filter(|setting| setting.backend == BackendKind::G512)
                    .collect()
            })
            .unwrap_or_default();
        if g512.len() > 1 {
            warn!(
                entries = g512.len(),
                "live profile has more than one G512 entry; using the reactive effect if any"
            );
        }
        let effect = g512
            .iter()
            .map(|setting| setting.fallback_effect())
            .find(|effect| effect.is_reactive())
            .or_else(|| g512.first().map(|setting| setting.fallback_effect()));
        let reactive = effect.filter(|effect| effect.is_reactive());
        let previous = self.keyboard.snapshot().effect;
        if previous != reactive {
            match &reactive {
                Some(effect) => info!(?effect, "keyboard reactive effect requested"),
                None => info!("keyboard reactive effect cleared"),
            }
        }
        self.keyboard.set_desired(reactive, self.brightness);
    }

    fn ensure_reactive_loop(&self, setting: &DeviceSetting) -> Option<String> {
        if setting.backend != BackendKind::G512 || !setting.fallback_effect().is_reactive() {
            return None;
        }
        match self
            .keyboard
            .wait_until_running(std::time::Duration::from_millis(1500))
        {
            Ok(()) => None,
            Err(err) => {
                warn!(error = %err, device = %setting.id, "reactive keyboard loop did not start");
                Some(err)
            }
        }
    }

    pub fn apply_named_profile(&mut self, name: &str) -> rgb_core::Result<rgb_core::ApplyReport> {
        if let Err(err) = self.persist_live_now() {
            warn!(error = %err, "failed to persist live state before applying another profile");
        }
        let profile = self.store.load(name)?;
        info!(source = "apply-profile", profile = %name, "applying lighting write");
        let report = self.apply_live_profile(&profile)?;
        self.active_profile = Some(name.to_string());
        self.live = Some(profile);
        self.bump_all_generations();
        self.lighting_on = true;
        self.applied_backends = [BackendKind::OpenRgb, BackendKind::LianLi, BackendKind::G512]
            .into_iter()
            .filter(|kind| self.engine.backend_available(*kind))
            .collect();
        self.sync_keyboard_hub();
        self.persist_dirty = false;
        self.persist_after = None;
        Ok(report)
    }

    pub fn reload_and_reapply(&mut self) -> rgb_core::Result<rgb_core::ApplyReport> {
        if let Some(live) = self.live.clone() {
            info!(profile = %live.name, "re-applying live lighting state");
            let report = self.apply_live_profile(&live)?;
            self.sync_keyboard_hub();
            return Ok(report);
        }
        let name = self
            .active_profile
            .clone()
            .unwrap_or_else(|| self.config.default_profile.clone());
        info!(profile = %name, "re-applying profile");
        self.apply_named_profile(&name)
    }

    /// If a backend came up after the profile was first applied, push the
    /// current live state to that backend only.
    pub fn apply_late_backends(&mut self) {
        let profile = if let Some(live) = self.live.clone() {
            live
        } else {
            let Some(name) = self.active_profile.clone() else {
                return;
            };
            let Ok(profile) = self.store.load(&name) else {
                return;
            };
            profile
        };
        for kind in [BackendKind::OpenRgb, BackendKind::LianLi, BackendKind::G512] {
            if self.applied_backends.contains(&kind) {
                continue;
            }
            if !self.engine.backend_available(kind) {
                continue;
            }
            match self.engine.apply_profile_for_backend(&profile, kind) {
                Ok(report) => {
                    info!(backend = %kind, failures = report.failure_count(), "applied live state to late backend");
                    self.applied_backends.insert(kind);
                }
                Err(err) => warn!(backend = %kind, error = %err, "late backend apply failed"),
            }
        }
    }

    pub fn flush_preview(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        let pending_generation = std::mem::take(&mut self.pending_generation);
        let mut settings = Vec::new();
        for (id, setting) in pending {
            let queued = pending_generation.get(&id).copied().unwrap_or(0);
            let current = self.current_generation(&id);
            if queued != 0 && queued < current {
                continue;
            }
            settings.push(setting);
        }
        if settings.is_empty() {
            return;
        }
        info!(
            source = "preview-flush",
            devices = settings.len(),
            "applying queued lighting writes"
        );
        let hardware: Vec<DeviceSetting> = settings
            .iter()
            .filter(|setting| {
                !(setting.backend == BackendKind::G512 && setting.fallback_effect().is_reactive())
            })
            .cloned()
            .collect();
        set_verify_writes(false);
        rgb_lianli::set_persist_writes(false);
        if !hardware.is_empty() {
            let _ = self.engine.apply_settings(&hardware);
        }
        rgb_lianli::set_persist_writes(true);
        set_verify_writes(true);
        self.last_preview = Some(Instant::now());
        self.preview_needs_verify = true;
        self.settle_generation = self.generations.clone();
        self.settle_devices = settings.iter().map(|setting| setting.id.clone()).collect();
    }

    pub fn verify_preview_if_settled(&mut self) {
        if !self.preview_needs_verify || !self.pending.is_empty() {
            return;
        }
        let Some(last) = self.last_preview else {
            return;
        };
        if last.elapsed() < std::time::Duration::from_millis(180) {
            return;
        }
        if self
            .settle_generation
            .iter()
            .any(|(id, gen)| self.current_generation(id) > *gen)
        {
            // A newer write landed after the flush snapshot; do not re-apply older live state.
            self.preview_needs_verify = false;
            return;
        }
        if let Some(live) = self.live.clone() {
            let settings: Vec<DeviceSetting> = live
                .devices
                .values()
                .filter(|setting| {
                    self.settle_devices.iter().any(|id| {
                        id == &setting.id
                            || setting
                                .match_by
                                .serial
                                .as_deref()
                                .is_some_and(|serial| id.contains(serial))
                    })
                })
                .filter(|setting| {
                    !(setting.backend == BackendKind::G512
                        && setting.fallback_effect().is_reactive())
                })
                .cloned()
                .collect();
            info!(
                source = "preview-settle",
                devices = settings.len(),
                "re-applying changed lighting state"
            );
            set_verify_writes(true);
            rgb_lianli::set_persist_writes(true);
            if !settings.is_empty() {
                let _ = self.engine.apply_settings(&settings);
            }
            self.sync_keyboard_hub();
        }
        self.preview_needs_verify = false;
        self.settle_devices.clear();
    }

    pub fn handle(&mut self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::Status => DaemonResponse::ok(self.status()),
            DaemonRequest::Devices => DaemonResponse::ok(self.refresh_devices()),
            DaemonRequest::State => DaemonResponse::ok(self.ui_state()),
            DaemonRequest::ListModes { device } => match self.list_modes(&device) {
                Ok(payload) => DaemonResponse::ok(payload),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::Apply { profile } => match self.apply_named_profile(&profile) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::SetColor {
                device,
                color,
                zone,
                preview,
                generation,
            } => match self.set_color(&device, &color, zone.as_deref(), preview, generation) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::SetEffect {
                device,
                zone,
                mode,
                color,
                preview,
                generation,
            } => {
                match self.set_effect(
                    &device,
                    zone.as_deref(),
                    &mode,
                    color.as_deref(),
                    preview,
                    generation,
                ) {
                    Ok(report) => DaemonResponse::ok(report),
                    Err(err) => DaemonResponse::error(err.to_string()),
                }
            }
            DaemonRequest::SyncAll {
                color,
                preview,
                generation,
            } => match self.sync_all(&color, preview, generation) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::AllOff => match self.all_off() {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::AllOn => match self.all_on() {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::Brightness { percent, preview } => {
                match self.set_brightness(percent, preview) {
                    Ok(report) => DaemonResponse::ok(report),
                    Err(err) => DaemonResponse::error(err.to_string()),
                }
            }
            DaemonRequest::ListProfiles => match self.store.list() {
                Ok(profiles) => DaemonResponse::ok(ProfilesPayload {
                    profiles,
                    active_profile: self.active_profile.clone(),
                }),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::SaveProfile { name, profile } => {
                match self.save_profile(&name, profile) {
                    Ok(path) => DaemonResponse::ok(serde_json::json!({
                        "saved": path,
                        "name": name,
                    })),
                    Err(err) => DaemonResponse::error(err.to_string()),
                }
            }
            DaemonRequest::ImportLianLi { path, save_as } => {
                let path = path
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| self.config.lianli_config.clone());
                match import_lianli_config(&path) {
                    Ok(mut profile) => {
                        if let Some(name) = save_as {
                            match sanitize_profile_name(&name) {
                                Ok(name) => profile.name = name,
                                Err(err) => return DaemonResponse::error(err.to_string()),
                            }
                        }
                        match self.store.save(&profile) {
                            Ok(saved) => DaemonResponse::ok(serde_json::json!({
                                "saved": saved,
                                "profile": profile
                            })),
                            Err(err) => DaemonResponse::error(err.to_string()),
                        }
                    }
                    Err(err) => DaemonResponse::error(err.to_string()),
                }
            }
            DaemonRequest::ImportOpenRgb { path, save_as } => self.import_openrgb(path, save_as),
            DaemonRequest::Reload | DaemonRequest::Hotplug => match self.reload_and_reapply() {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::Snapshot => match self.snapshot() {
                Ok(snapshot) => DaemonResponse::ok(snapshot),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::Restore { snapshot } => match self.restore(&snapshot) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::SetKeyboard {
                device,
                effect,
                preview,
                generation,
            } => match self.set_keyboard(&device, effect, preview, generation) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::KeyboardStats => DaemonResponse::ok(self.keyboard.snapshot().status),
            request @ (DaemonRequest::LianliAio
            | DaemonRequest::LianliAioWrite { .. }
            | DaemonRequest::LianliCheckMedia { .. }
            | DaemonRequest::LianliImportMedia { .. }
            | DaemonRequest::LianliPreview { .. }
            | DaemonRequest::LianliRetryMedia) => {
                let socket = self.config.lianli_socket.clone();
                handle_lianli_request(&socket, &self.lcd_media_migrated, request)
            }
        }
    }

    fn status(&mut self) -> DaemonStatus {
        let _ = self.refresh_devices();
        self.status_from_cache()
    }

    fn status_from_cache(&mut self) -> DaemonStatus {
        let devices = self.device_cache.clone();
        let openrgb = self.openrgb_availability();
        let lianli = self.engine.backend_availability(BackendKind::LianLi);
        let g512 = self.engine.backend_availability(BackendKind::G512);
        DaemonStatus {
            version: VERSION.into(),
            active_profile: self.active_profile.clone(),
            openrgb_up: openrgb.available,
            lianli_up: lianli.available,
            g512_up: g512.available,
            device_count: devices.len(),
            backends: vec![
                backend_status("openrgb", openrgb),
                backend_status("lianli", lianli),
                backend_status("g512", g512),
            ],
            keyboard_loop: self.keyboard.snapshot().status,
        }
    }

    fn openrgb_availability(&mut self) -> BackendAvailability {
        let availability = self.engine.backend_availability(BackendKind::OpenRgb);
        if availability.available {
            return availability;
        }
        if let Some(reason) =
            gui_without_sdk_reason(&self.config.openrgb_host, self.config.openrgb_port)
        {
            return BackendAvailability::down(reason);
        }
        if let Ok(status) = self.openrgb_launch_status.lock() {
            if let Some(reason) = status.reason.clone() {
                return BackendAvailability::down(reason);
            }
        }
        availability
    }

    fn snapshot(&mut self) -> rgb_core::Result<serde_json::Value> {
        let devices = self.engine.discover_all();
        let mut openrgb = Vec::new();
        if !self.openrgb_closed && self.engine.backend_available(BackendKind::OpenRgb) {
            if let Ok(snapshot) = snapshot_live(
                &self.config.openrgb_host,
                self.config.openrgb_port,
                self.engine.ownership(),
            ) {
                openrgb = snapshot
                    .into_iter()
                    .map(|device| {
                        serde_json::json!({
                            "name": device.name,
                            "serial": device.serial,
                            "location": device.location,
                            "active_mode": device.active_mode,
                            "colors": device.colors,
                        })
                    })
                    .collect();
            }
        }
        let mut lianli = serde_json::Value::Null;
        if self.engine.backend_available(BackendKind::LianLi) {
            let mut client = rgb_lianli::LianLiClient::new(&self.config.lianli_socket);
            if let Ok(config) = client.get_config() {
                lianli = serde_json::json!({
                    "rgb": config.get("rgb").cloned().unwrap_or(serde_json::Value::Null),
                });
            }
        }
        Ok(serde_json::json!({
            "devices": devices,
            "openrgb": openrgb,
            "lianli": lianli,
            "g512_restore": "G512/G513 firmware does not expose a read-back of the current per-key colors. Pass --restore-g512 with the color you want after the smoke test.",
        }))
    }

    fn restore(&mut self, snapshot: &serde_json::Value) -> rgb_core::Result<rgb_core::ApplyReport> {
        let mut results = Vec::new();
        if let Some(devices) = snapshot.get("openrgb").and_then(|v| v.as_array()) {
            for device in devices {
                let name = device
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("openrgb");
                let colors: Vec<Rgb> = device
                    .get("colors")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|c| serde_json::from_value::<Rgb>(c.clone()).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let setting = DeviceSetting {
                    id: name.to_string(),
                    name: Some(name.to_string()),
                    backend: BackendKind::OpenRgb,
                    match_by: DeviceMatch {
                        name: Some(name.to_string()),
                        serial: device
                            .get("serial")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string()),
                        location: device
                            .get("location")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string()),
                        ..DeviceMatch::default()
                    },
                    zones: Vec::new(),
                    effect: Some(restore_openrgb_effect(device, &colors)),
                    lcd: None,
                    keyboard: Default::default(),
                };
                results.push(self.engine.apply_device_setting(&setting));
            }
        }
        if let Some(rgb) = snapshot.get("lianli").and_then(|v| v.get("rgb")) {
            if let Some(devices) = rgb.get("devices").and_then(|v| v.as_array()) {
                for device in devices {
                    let id = device
                        .get("device_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("usb:0416:7395");
                    let mut zones = Vec::new();
                    if let Some(zone_list) = device.get("zones").and_then(|v| v.as_array()) {
                        for zone in zone_list {
                            let index =
                                zone.get("zone_index").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                            let effect = zone.get("effect");
                            let mode = effect
                                .and_then(|e| e.get("mode"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("Static");
                            let color = effect
                                .and_then(|e| e.get("colors"))
                                .and_then(|v| v.as_array())
                                .and_then(|c| c.first())
                                .and_then(|c| c.as_array())
                                .map(|arr| {
                                    Rgb::new(
                                        arr.first().and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                                        arr.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                                        arr.get(2).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                                    )
                                })
                                .unwrap_or(Rgb::DEFAULT_PURPLE);
                            zones.push(ZoneSetting {
                                name: format!("Zone {index}"),
                                index: Some(index),
                                effect: Effect::Mode {
                                    name: mode.to_string(),
                                    color: Some(color),
                                    speed: None,
                                    brightness: None,
                                },
                            });
                        }
                    }
                    let setting = DeviceSetting {
                        id: id.to_string(),
                        name: Some("Lian Li Galahad II LCD".into()),
                        backend: BackendKind::LianLi,
                        match_by: DeviceMatch {
                            serial: Some(id.to_string()),
                            vid: Some("0416".into()),
                            pid: Some("7395".into()),
                            ..DeviceMatch::default()
                        },
                        zones,
                        effect: None,
                        lcd: None,
                        keyboard: Default::default(),
                    };
                    results.push(self.engine.apply_device_setting(&setting));
                }
            }
        }
        Ok(rgb_core::ApplyReport {
            profile: "restore".into(),
            results,
        })
    }

    fn import_openrgb(&mut self, path: Option<String>, save_as: Option<String>) -> DaemonResponse {
        let ownership = self.engine.ownership().clone();
        let imported = if self.openrgb_closed {
            Err(rgb_core::CoreError::msg("OpenRGB SDK client is closed"))
        } else if let Some(path) = path {
            import_openrgb_orp(std::path::Path::new(&path), &ownership)
        } else {
            match snapshot_live(
                &self.config.openrgb_host,
                self.config.openrgb_port,
                &ownership,
            ) {
                Ok(snapshot) => snapshot_to_profile("imported-openrgb", &snapshot, &ownership),
                Err(err) => Err(err),
            }
        };
        match imported {
            Ok(mut profile) => {
                if let Some(name) = save_as {
                    match sanitize_profile_name(&name) {
                        Ok(name) => profile.name = name,
                        Err(err) => return DaemonResponse::error(err.to_string()),
                    }
                }
                match self.store.save(&profile) {
                    Ok(saved) => DaemonResponse::ok(serde_json::json!({
                        "saved": saved,
                        "profile": profile
                    })),
                    Err(err) => DaemonResponse::error(err.to_string()),
                }
            }
            Err(err) => DaemonResponse::error(err.to_string()),
        }
    }

    fn set_color(
        &mut self,
        device: &str,
        color: &str,
        zone: Option<&str>,
        preview: bool,
        generation: u64,
    ) -> rgb_core::Result<rgb_core::engine::DeviceApplyResult> {
        let rgb = Rgb::from_hex(color)?;
        let setting = self.setting_for(device, zone, Effect::Static { color: rgb })?;
        info!(
            source = "set-color",
            device,
            zone = zone.unwrap_or("All"),
            color = %rgb.to_hex(),
            preview,
            "applying lighting write"
        );
        self.commit_setting(setting, preview, true, generation)
    }

    fn ui_state(&mut self) -> UiState {
        let devices = self.refresh_devices();
        let status = self.status_from_cache();
        let profiles = self.store.list().unwrap_or_default();
        let (keyboard, keyboard_layout) = self.live_keyboard();
        let mut generations = self.generations.clone();
        for device in &devices {
            if generations.contains_key(device.id.as_str()) {
                continue;
            }
            if let Some(live) = &self.live {
                if let Some(setting) = live.devices.values().find(|setting| {
                    setting.backend == device.backend
                        && (setting.id == device.id.as_str()
                            || setting
                                .name
                                .as_deref()
                                .is_some_and(|name| name.eq_ignore_ascii_case(&device.name)))
                }) {
                    if let Some(generation) = self.generations.get(&setting.id).copied() {
                        generations.insert(device.id.to_string(), generation);
                    }
                }
            }
        }
        UiState {
            status,
            devices,
            profiles,
            brightness: self.brightness,
            lighting_on: self.lighting_on,
            keyboard,
            keyboard_layout,
            generations,
            keyboard_loop: self.keyboard.snapshot().status,
        }
    }

    fn live_keyboard(&self) -> (Option<Effect>, rgb_core::KeyboardLayout) {
        let Some(live) = &self.live else {
            return (None, rgb_core::KeyboardLayout::default());
        };
        let g512: Vec<&DeviceSetting> = live
            .devices
            .values()
            .filter(|setting| setting.backend == BackendKind::G512)
            .collect();
        g512.iter()
            .find(|setting| setting.fallback_effect().is_reactive())
            .or(g512.first())
            .map(|setting| (Some(setting.fallback_effect()), setting.keyboard.clone()))
            .unwrap_or((None, rgb_core::KeyboardLayout::default()))
    }

    fn refresh_devices(&mut self) -> Vec<rgb_core::DiscoveredDevice> {
        let mut devices = self.engine.discover_all();
        self.overlay_live_state(&mut devices);
        self.device_cache = devices;
        self.device_cache.clone()
    }

    fn overlay_live_state(&self, devices: &mut [rgb_core::DiscoveredDevice]) {
        let Some(live) = &self.live else {
            return;
        };
        for device in devices {
            let Some(setting) = live
                .devices
                .values()
                .find(|setting| setting.id == device.id.as_str())
                .or_else(|| {
                    live.devices.values().find(|setting| {
                        setting
                            .match_by
                            .serial
                            .as_deref()
                            .is_some_and(|serial| device.serial.as_deref() == Some(serial))
                    })
                })
                .or_else(|| {
                    live.devices.values().find(|setting| {
                        setting
                            .name
                            .as_deref()
                            .is_some_and(|name| device.name.eq_ignore_ascii_case(name))
                            || setting.match_by.name.as_deref().is_some_and(|name| {
                                device
                                    .name
                                    .to_ascii_lowercase()
                                    .contains(&name.to_ascii_lowercase())
                            })
                    })
                })
            else {
                continue;
            };
            let effect = setting.fallback_effect();
            device.active_mode = Some(mode_name_for_effect(&effect, &device.modes));
            if let Some(color) = effect.primary_color() {
                device.color = Some(color);
            }
            for (idx, zone) in device.zones.iter_mut().enumerate() {
                let zone_effect = setting
                    .zones
                    .iter()
                    .find(|entry| {
                        entry.index == Some(idx as u8)
                            || entry.name.eq_ignore_ascii_case(&zone.name)
                    })
                    .map(|entry| entry.effect.clone())
                    .unwrap_or_else(|| effect.clone());
                zone.mode = Some(mode_name_for_effect(&zone_effect, &device.modes));
                zone.color = zone_effect.primary_color();
            }
        }
    }

    fn cached_devices(&mut self) -> Vec<rgb_core::DiscoveredDevice> {
        if self.device_cache.is_empty() {
            self.refresh_devices()
        } else {
            self.device_cache.clone()
        }
    }

    fn list_modes(&mut self, device: &str) -> rgb_core::Result<ModesPayload> {
        let devices = self.engine.discover_all();
        let matched = find_device(&devices, device)
            .ok_or_else(|| rgb_core::CoreError::msg(format!("device not found: {device}")))?;
        Ok(ModesPayload {
            device: matched.id.to_string(),
            modes: matched.modes.clone(),
            active_mode: matched.active_mode.clone(),
        })
    }

    fn set_effect(
        &mut self,
        device: &str,
        zone: Option<&str>,
        mode: &str,
        color: Option<&str>,
        preview: bool,
        generation: u64,
    ) -> rgb_core::Result<rgb_core::engine::DeviceApplyResult> {
        let rgb = match color {
            Some(value) => Some(Rgb::from_hex(value)?),
            None => None,
        };
        let effect = effect_from_mode(mode, rgb);
        let setting = self.setting_for(device, zone, effect)?;
        info!(
            source = "set-effect",
            device,
            zone = zone.unwrap_or("All"),
            mode,
            preview,
            "applying lighting write"
        );
        self.commit_setting(
            setting,
            preview,
            !mode.eq_ignore_ascii_case("off"),
            generation,
        )
    }

    fn sync_all(
        &mut self,
        color: &str,
        preview: bool,
        generation: u64,
    ) -> rgb_core::Result<rgb_core::ApplyReport> {
        let rgb = Rgb::from_hex(color)?;
        info!(source = "sync-all", color = %rgb.to_hex(), preview, "applying lighting write");
        let devices = if preview {
            self.cached_devices()
        } else {
            self.refresh_devices()
        };
        let mut settings = Vec::new();
        for device in devices {
            let setting = setting_from_discovered(&device, Effect::Static { color: rgb });
            let Some(gen) = self.accept_generation(&setting.id, generation) else {
                continue;
            };
            self.remember_setting(setting.clone());
            if preview {
                self.pending.insert(setting.id.clone(), setting.clone());
                self.pending_generation.insert(setting.id.clone(), gen);
            }
            settings.push(setting);
        }
        self.lighting_on = true;
        if preview {
            self.last_preview = Some(Instant::now());
            return Ok(rgb_core::ApplyReport {
                profile: "sync-all".into(),
                results: settings
                    .into_iter()
                    .map(|setting| rgb_core::DeviceApplyResult {
                        device_id: setting.id,
                        backend: setting.backend,
                        ok: true,
                        message: "queued".into(),
                    })
                    .collect(),
            });
        }
        Ok(rgb_core::ApplyReport {
            profile: "sync-all".into(),
            results: self.engine.apply_settings(&settings),
        })
    }

    fn commit_setting(
        &mut self,
        setting: DeviceSetting,
        preview: bool,
        lighting_on: bool,
        generation: u64,
    ) -> rgb_core::Result<rgb_core::engine::DeviceApplyResult> {
        info!(
            source = "commit",
            device = %setting.id,
            preview,
            "recording desired lighting state"
        );
        let Some(gen) = self.accept_generation(&setting.id, generation) else {
            return Ok(rgb_core::DeviceApplyResult {
                device_id: setting.id,
                backend: setting.backend,
                ok: true,
                message: "ignored stale generation".into(),
            });
        };
        self.remember_setting(setting.clone());
        self.lighting_on = lighting_on;
        if setting.backend == BackendKind::G512 && !setting.fallback_effect().is_reactive() {
            rgb_g512::set_reactive_owns_hid(false);
        }
        self.sync_keyboard_hub();
        if preview {
            self.pending.insert(setting.id.clone(), setting.clone());
            self.pending_generation.insert(setting.id.clone(), gen);
            self.last_preview = Some(Instant::now());
            if let Some(err) = self.ensure_reactive_loop(&setting) {
                return Ok(rgb_core::DeviceApplyResult {
                    device_id: setting.id,
                    backend: setting.backend,
                    ok: false,
                    message: err,
                });
            }
            return Ok(rgb_core::DeviceApplyResult {
                device_id: setting.id,
                backend: setting.backend,
                ok: true,
                message: "queued".into(),
            });
        }
        let mut result = self.engine.apply_device_setting(&setting);
        if let Some(err) = self.ensure_reactive_loop(&setting) {
            result.ok = false;
            result.message = err;
        }
        Ok(result)
    }

    fn all_off(&mut self) -> rgb_core::Result<rgb_core::ApplyReport> {
        if self.live.is_none() {
            self.live = Some(self.capture_profile("live")?);
        }
        let devices = self.engine.discover_all();
        let mut results = Vec::new();
        for device in devices {
            let setting = setting_from_discovered(&device, Effect::Off);
            results.push(self.engine.apply_device_setting(&setting));
        }
        self.lighting_on = false;
        Ok(rgb_core::ApplyReport {
            profile: "all-off".into(),
            results,
        })
    }

    fn all_on(&mut self) -> rgb_core::Result<rgb_core::ApplyReport> {
        if let Some(profile) = self.live.clone() {
            let report = self.apply_live_profile(&profile)?;
            self.lighting_on = true;
            return Ok(report);
        }
        self.reload_and_reapply()
    }

    fn set_brightness(
        &mut self,
        percent: u8,
        preview: bool,
    ) -> rgb_core::Result<rgb_core::ApplyReport> {
        self.brightness = percent.min(100);
        let profile = match self.live.clone() {
            Some(profile) => profile,
            None => self.capture_profile("live")?,
        };
        self.live = Some(profile.clone());
        self.lighting_on = self.brightness > 0;
        if preview {
            let scaled = if self.brightness == 100 {
                profile.clone()
            } else {
                scale_profile(&profile, self.brightness)
            };
            for setting in scaled.devices.values() {
                self.pending.insert(setting.id.clone(), setting.clone());
            }
            self.last_preview = Some(Instant::now());
            return Ok(rgb_core::ApplyReport {
                profile: profile.name,
                results: Vec::new(),
            });
        }
        let report = self.apply_live_profile(&profile)?;
        self.sync_keyboard_hub();
        Ok(report)
    }

    fn set_keyboard(
        &mut self,
        device: &str,
        effect: Effect,
        preview: bool,
        generation: u64,
    ) -> rgb_core::Result<rgb_core::engine::DeviceApplyResult> {
        let mut setting = self.setting_for(device, None, effect.clone())?;
        if let Some(live) = &self.live {
            if let Some(existing) = live.devices.get(&setting.id).or_else(|| {
                live.devices
                    .values()
                    .find(|entry| entry.backend == BackendKind::G512)
            }) {
                setting.keyboard = existing.keyboard.clone();
            }
        }
        if let Effect::Direct { colors, .. }
        | Effect::EchoPress { colors, .. }
        | Effect::Ripple { colors, .. } = &effect
        {
            setting.keyboard.keys = colors.clone();
        }
        info!(
            source = "set-keyboard",
            device, preview, "applying keyboard lighting write"
        );
        self.commit_setting(setting, preview, true, generation)
    }

    fn save_profile(
        &mut self,
        name: &str,
        profile: Option<Profile>,
    ) -> rgb_core::Result<std::path::PathBuf> {
        let name = sanitize_profile_name(name)?;
        let mut profile = match profile {
            Some(mut profile) => {
                profile.name = name.clone();
                profile
            }
            None => self.capture_profile(&name)?,
        };
        profile.name = name;
        self.store.save(&profile)
    }

    fn capture_profile(&mut self, name: &str) -> rgb_core::Result<Profile> {
        if let Some(live) = &self.live {
            let mut profile = live.clone();
            profile.name = name.to_string();
            return Ok(profile);
        }
        let mut profile = Profile::new(name);
        for device in self.engine.discover_all() {
            let color = device.color.unwrap_or(Rgb::DEFAULT_PURPLE);
            let mode = device
                .active_mode
                .clone()
                .unwrap_or_else(|| "Static".into());
            let setting = setting_from_discovered(&device, effect_from_mode(&mode, Some(color)));
            profile.devices.insert(device.id.to_string(), setting);
        }
        Ok(profile)
    }

    fn apply_live_profile(&mut self, profile: &Profile) -> rgb_core::Result<rgb_core::ApplyReport> {
        let reactive = profile.devices.values().any(|setting| {
            setting.backend == BackendKind::G512 && setting.fallback_effect().is_reactive()
        });
        if !reactive {
            rgb_g512::set_reactive_owns_hid(false);
        }
        if self.brightness == 100 {
            return self.engine.apply_profile(profile);
        }
        let scaled = scale_profile(profile, self.brightness);
        self.engine.apply_profile(&scaled)
    }

    fn setting_for(
        &mut self,
        device: &str,
        zone: Option<&str>,
        effect: Effect,
    ) -> rgb_core::Result<DeviceSetting> {
        let discovered = self.cached_devices();
        let matched = find_device(&discovered, device);
        let owner = matched
            .map(|d| d.backend)
            .or_else(|| {
                self.engine
                    .ownership()
                    .owner_of(&rgb_core::DeviceId::new(device))
            })
            .unwrap_or(BackendKind::OpenRgb);
        let id = matched
            .map(|d| d.id.to_string())
            .unwrap_or_else(|| device.to_string());
        let keyboard = self
            .live
            .as_ref()
            .and_then(|live| live.devices.get(&id))
            .map(|existing| existing.keyboard.clone())
            .unwrap_or_default();
        Ok(DeviceSetting {
            id,
            name: matched
                .map(|d| d.name.clone())
                .or_else(|| Some(device.to_string())),
            backend: owner,
            match_by: DeviceMatch {
                serial: matched
                    .and_then(|d| d.serial.clone())
                    .or_else(|| Some(device.to_string())),
                name: matched
                    .map(|d| d.name.clone())
                    .or_else(|| Some(device.to_string())),
                location: matched.and_then(|d| d.location.clone()),
                ..DeviceMatch::default()
            },
            zones: match zone {
                Some(zone) if !zone.eq_ignore_ascii_case("All") => vec![ZoneSetting {
                    name: zone.to_string(),
                    index: zone.parse().ok().or_else(|| {
                        matched.and_then(|d| {
                            d.zones
                                .iter()
                                .position(|z| z.name.eq_ignore_ascii_case(zone))
                                .map(|idx| idx as u8)
                        })
                    }),
                    effect: effect.clone(),
                }],
                _ => matched
                    .map(|d| {
                        d.zones
                            .iter()
                            .enumerate()
                            .map(|(idx, z)| ZoneSetting {
                                name: z.name.clone(),
                                index: Some(idx as u8),
                                effect: effect.clone(),
                            })
                            .collect()
                    })
                    .unwrap_or_else(|| {
                        vec![ZoneSetting {
                            name: "All".into(),
                            index: None,
                            effect: effect.clone(),
                        }]
                    }),
            },
            effect: Some(effect),
            lcd: None,
            keyboard,
        })
    }

    fn remember_setting(&mut self, mut setting: DeviceSetting) {
        let profile = self.live.get_or_insert_with(|| Profile::new("live"));
        let existing_key = profile.devices.iter().find_map(|(key, existing)| {
            if same_live_device(key, existing, &setting) {
                Some(key.clone())
            } else {
                None
            }
        });
        if let Some(key) = &existing_key {
            if let Some(existing) = profile.devices.get(key) {
                setting.id = existing.id.clone();
                setting.match_by = existing.match_by.clone();
                setting.backend = existing.backend;
                if setting.name.is_none() {
                    setting.name = existing.name.clone();
                }
                if setting.lcd.is_none() {
                    setting.lcd = existing.lcd.clone();
                }
                if setting.keyboard.is_empty() && !existing.keyboard.is_empty() {
                    setting.keyboard = existing.keyboard.clone();
                }
            }
        }
        profile
            .devices
            .retain(|key, existing| !same_live_device(key, existing, &setting));
        let key = existing_key.unwrap_or_else(|| setting.id.clone());
        profile.devices.insert(key, setting);
        self.mark_live_dirty();
    }
}

fn merge_live_into_stored(stored: &mut Profile, live: &Profile) {
    for (live_key, live_setting) in &live.devices {
        let stored_key = stored.devices.iter().find_map(|(key, existing)| {
            if same_live_device(key, existing, live_setting) {
                Some(key.clone())
            } else {
                None
            }
        });
        let Some(stored_key) = stored_key else {
            if !stored.devices.contains_key(live_key) {
                stored
                    .devices
                    .insert(live_key.clone(), live_setting.clone());
            }
            continue;
        };
        if let Some(existing) = stored.devices.get_mut(&stored_key) {
            existing.effect = live_setting.effect.clone();
            existing.zones = live_setting.zones.clone();
            existing.keyboard = live_setting.keyboard.clone();
        }
    }
}

fn usb_ids_compatible(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    long.starts_with(short) && long.as_bytes().get(short.len()) == Some(&b':')
}

fn same_live_device(key: &str, existing: &DeviceSetting, setting: &DeviceSetting) -> bool {
    if key == setting.id || existing.id == setting.id {
        return true;
    }
    if existing.backend != setting.backend {
        return false;
    }
    // The keyboard profile is keyed `g512` with id `usb:046d:c33c`, while
    // discovery reports `usb:046d:c33c:<serial>`. Those are the same device.
    if existing.backend == BackendKind::G512 {
        return true;
    }
    if usb_ids_compatible(key, &setting.id)
        || usb_ids_compatible(&existing.id, &setting.id)
        || usb_ids_compatible(key, &existing.id)
    {
        return true;
    }
    if existing
        .match_by
        .serial
        .as_deref()
        .zip(setting.match_by.serial.as_deref())
        .is_some_and(|(a, b)| a == b)
    {
        return true;
    }
    if existing
        .match_by
        .i2c_address
        .as_deref()
        .zip(setting.match_by.i2c_address.as_deref())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return true;
    }
    if existing
        .match_by
        .location
        .as_deref()
        .zip(setting.match_by.location.as_deref())
        .is_some_and(|(a, b)| a == b)
    {
        return true;
    }
    // Name-only match is safe only when both sides lack a stronger identity.
    existing
        .name
        .as_deref()
        .zip(setting.name.as_deref())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        && existing.match_by.serial.is_none()
        && setting.match_by.serial.is_none()
        && existing.match_by.i2c_address.is_none()
        && setting.match_by.i2c_address.is_none()
}

fn find_device<'a>(
    devices: &'a [rgb_core::DiscoveredDevice],
    device: &str,
) -> Option<&'a rgb_core::DiscoveredDevice> {
    devices.iter().find(|d| {
        d.id.as_str() == device
            || d.name.eq_ignore_ascii_case(device)
            || d.serial.as_deref() == Some(device)
            || d.location.as_deref() == Some(device)
    })
}

fn setting_from_discovered(device: &rgb_core::DiscoveredDevice, effect: Effect) -> DeviceSetting {
    DeviceSetting {
        id: device.id.to_string(),
        name: Some(device.name.clone()),
        backend: device.backend,
        match_by: DeviceMatch {
            serial: device.serial.clone(),
            name: Some(device.name.clone()),
            location: device.location.clone(),
            ..DeviceMatch::default()
        },
        zones: device
            .zones
            .iter()
            .enumerate()
            .map(|(idx, zone)| ZoneSetting {
                name: zone.name.clone(),
                index: Some(idx as u8),
                effect: effect.clone(),
            })
            .collect(),
        effect: Some(effect),
        lcd: None,
        keyboard: Default::default(),
    }
}

fn mode_name_for_effect(effect: &Effect, modes: &[String]) -> String {
    let wanted = match effect {
        Effect::Off => "Off",
        Effect::Static { .. } => "Static",
        Effect::Direct { .. } => "Direct",
        Effect::Breathing { .. } => "Breathing",
        Effect::Cycle { .. } => "Rainbow",
        Effect::Mode { name, .. } => name.as_str(),
        Effect::EchoPress { .. } => "EchoPress",
        Effect::Ripple { .. } => "Ripple",
    };
    modes
        .iter()
        .find(|mode| mode.eq_ignore_ascii_case(wanted))
        .cloned()
        .or_else(|| {
            if wanted.eq_ignore_ascii_case("Rainbow") {
                modes
                    .iter()
                    .find(|mode| mode.eq_ignore_ascii_case("Cycle"))
                    .cloned()
            } else if wanted.eq_ignore_ascii_case("Direct") {
                modes
                    .iter()
                    .find(|mode| mode.eq_ignore_ascii_case("Static"))
                    .cloned()
            } else {
                None
            }
        })
        .unwrap_or_else(|| wanted.to_string())
}

fn effect_from_mode(mode: &str, color: Option<Rgb>) -> Effect {
    match mode.to_ascii_lowercase().as_str() {
        "off" => Effect::Off,
        "static" => Effect::Static {
            color: color.unwrap_or(Rgb::DEFAULT_PURPLE),
        },
        "breathing" => Effect::Breathing {
            color: color.unwrap_or(Rgb::DEFAULT_PURPLE),
            period_ms: 2000,
        },
        "cycle" | "rainbow" | "spectrum cycle" | "color cycle" => Effect::Cycle { period_ms: 2000 },
        "direct" => Effect::Direct {
            colors: Default::default(),
            fill: color,
        },
        "echo-press" | "echo_press" | "echopress" => Effect::EchoPress {
            fade_ms: 700,
            press_color: color.unwrap_or(Rgb::new(255, 255, 0)),
            random_color: false,
            colors: Default::default(),
            fill: color,
        },
        "ripple" => Effect::Ripple {
            duration_ms: 900,
            press_color: color.unwrap_or(Rgb::new(0, 255, 255)),
            random_color: false,
            colors: Default::default(),
            fill: color,
        },
        _ => Effect::Mode {
            name: mode.to_string(),
            color,
            speed: None,
            brightness: None,
        },
    }
}

fn scale_profile(profile: &Profile, percent: u8) -> Profile {
    let mut scaled = profile.clone();
    for setting in scaled.devices.values_mut() {
        if let Some(effect) = &setting.effect {
            setting.effect = Some(scale_effect(effect, percent));
        }
        for zone in &mut setting.zones {
            zone.effect = scale_effect(&zone.effect, percent);
        }
    }
    scaled
}

fn scale_effect(effect: &Effect, percent: u8) -> Effect {
    match effect {
        Effect::Off => Effect::Off,
        Effect::Static { color } => Effect::Static {
            color: scale_color(*color, percent),
        },
        Effect::Direct { colors, fill } => Effect::Direct {
            colors: colors
                .iter()
                .map(|(k, c)| (k.clone(), scale_color(*c, percent)))
                .collect(),
            fill: fill.map(|c| scale_color(c, percent)),
        },
        Effect::Breathing { color, period_ms } => Effect::Breathing {
            color: scale_color(*color, percent),
            period_ms: *period_ms,
        },
        Effect::Cycle { period_ms } => Effect::Cycle {
            period_ms: *period_ms,
        },
        Effect::Mode {
            name,
            color,
            speed,
            brightness,
        } => Effect::Mode {
            name: name.clone(),
            color: color.map(|c| scale_color(c, percent)),
            speed: *speed,
            brightness: *brightness,
        },
        Effect::EchoPress {
            fade_ms,
            press_color,
            random_color,
            colors,
            fill,
        } => Effect::EchoPress {
            fade_ms: *fade_ms,
            press_color: scale_color(*press_color, percent),
            random_color: *random_color,
            colors: colors
                .iter()
                .map(|(k, c)| (k.clone(), scale_color(*c, percent)))
                .collect(),
            fill: fill.map(|c| scale_color(c, percent)),
        },
        Effect::Ripple {
            duration_ms,
            press_color,
            random_color,
            colors,
            fill,
        } => Effect::Ripple {
            duration_ms: *duration_ms,
            press_color: scale_color(*press_color, percent),
            random_color: *random_color,
            colors: colors
                .iter()
                .map(|(k, c)| (k.clone(), scale_color(*c, percent)))
                .collect(),
            fill: fill.map(|c| scale_color(c, percent)),
        },
    }
}

fn restore_openrgb_effect(device: &serde_json::Value, colors: &[Rgb]) -> Effect {
    let fill = colors.first().copied().unwrap_or(Rgb::DEFAULT_PURPLE);
    let mixed = colors.windows(2).any(|pair| pair[0] != pair[1]);
    if mixed {
        let mut map = std::collections::BTreeMap::new();
        for (idx, color) in colors.iter().enumerate() {
            map.insert(idx.to_string(), *color);
        }
        return Effect::Direct {
            colors: map,
            fill: Some(fill),
        };
    }
    let mode = device
        .get("active_mode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Static");
    if mode.eq_ignore_ascii_case("Direct") || mode.eq_ignore_ascii_case("Custom") {
        return Effect::Direct {
            colors: std::collections::BTreeMap::new(),
            fill: Some(fill),
        };
    }
    if mode.eq_ignore_ascii_case("Static") {
        return Effect::Static { color: fill };
    }
    Effect::Mode {
        name: mode.to_string(),
        color: Some(fill),
        speed: None,
        brightness: None,
    }
}

fn backend_status(name: &str, availability: BackendAvailability) -> BackendStatus {
    BackendStatus {
        name: name.into(),
        available: availability.available,
        reason: availability.reason,
    }
}

pub async fn watch_backends(runtime: Arc<Mutex<DaemonRuntime>>) {
    loop {
        {
            let mut rt = runtime.lock().await;
            rt.apply_late_backends();
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

pub async fn preview_loop(runtime: Arc<Mutex<DaemonRuntime>>) {
    loop {
        {
            let mut rt = runtime.lock().await;
            rt.flush_preview();
            rt.verify_preview_if_settled();
            rt.persist_live_if_due();
        }
        tokio::time::sleep(std::time::Duration::from_millis(33)).await;
    }
}

pub fn load_startup_profile(runtime: &mut DaemonRuntime) {
    let name = runtime.config.default_profile.clone();
    match runtime.apply_named_profile(&name) {
        Ok(report) => {
            if report.all_ok() {
                info!(profile = %name, "startup profile applied");
            } else {
                warn!(
                    profile = %name,
                    failures = report.failure_count(),
                    "startup profile applied with partial failures"
                );
                for result in &report.results {
                    if !result.ok {
                        warn!(
                            device = %result.device_id,
                            backend = %result.backend,
                            reason = %result.message,
                            "device apply failed"
                        );
                    }
                }
            }
        }
        Err(err) => warn!(profile = %name, error = %err, "startup profile not applied"),
    }
}

pub fn is_lianli_request(request: &DaemonRequest) -> bool {
    matches!(
        request,
        DaemonRequest::LianliAio
            | DaemonRequest::LianliAioWrite { .. }
            | DaemonRequest::LianliCheckMedia { .. }
            | DaemonRequest::LianliImportMedia { .. }
            | DaemonRequest::LianliPreview { .. }
            | DaemonRequest::LianliRetryMedia
    )
}

pub fn lianli_request_writes(request: &DaemonRequest) -> bool {
    matches!(
        request,
        DaemonRequest::LianliAioWrite { .. }
            | DaemonRequest::LianliImportMedia { .. }
            | DaemonRequest::LianliRetryMedia
    )
}

/// Lian Li IPC that can wait on media preparation. Callers must not hold the
/// runtime mutex across this, or lighting and UI refresh stall.
pub fn handle_lianli_request(
    configured_socket: &std::path::Path,
    migrated: &std::sync::atomic::AtomicBool,
    request: DaemonRequest,
) -> DaemonResponse {
    let socket = rgb_lianli::resolve_lianli_socket(configured_socket);
    match request {
        DaemonRequest::LianliAio => {
            if !migrated.load(std::sync::atomic::Ordering::SeqCst) {
                match rgb_lianli::migrate_staged_media(&socket) {
                    Ok(()) => migrated.store(true, std::sync::atomic::Ordering::SeqCst),
                    Err(err) => tracing::debug!(error = %err, "LCD media migration skipped"),
                }
            }
            DaemonResponse::ok(rgb_lianli::read_aio_snapshot(&socket))
        }
        DaemonRequest::LianliAioWrite { patch } => {
            match serde_json::from_value::<rgb_lianli::AioPatch>(patch) {
                Ok(patch) => {
                    info!(
                        device = %patch.device_id,
                        lcd_path = ?patch.lcd_path,
                        lcd_type = ?patch.lcd_type,
                        brightness = ?patch.brightness,
                        "lianli-aio-write"
                    );
                    match rgb_lianli::apply_aio_patch(&socket, &patch) {
                        Ok(snapshot) => {
                            info!(
                                path = snapshot.lcd.as_ref().and_then(|lcd| lcd.path.clone()),
                                "lianli-aio-write applied"
                            );
                            DaemonResponse::ok(snapshot)
                        }
                        Err(err) => {
                            warn!(error = %err, "lianli-aio-write failed");
                            DaemonResponse::error(err.to_string())
                        }
                    }
                }
                Err(err) => DaemonResponse::error(format!("invalid AIO patch: {err}")),
            }
        }
        DaemonRequest::LianliCheckMedia { path, media_type } => {
            match rgb_lianli::check_lcd_media(&socket, &path, &media_type) {
                Ok(access) => {
                    info!(
                        path = %path,
                        media_type = %media_type,
                        readable = access.readable,
                        message = ?access.message,
                        "lianli CheckMediaAccess"
                    );
                    DaemonResponse::ok(access)
                }
                Err(err) => {
                    warn!(path = %path, error = %err, "lianli CheckMediaAccess failed");
                    DaemonResponse::error(err.to_string())
                }
            }
        }
        DaemonRequest::LianliImportMedia { path } => {
            match rgb_lianli::import_lcd_media(&socket, std::path::Path::new(&path)) {
                Ok(dest) => {
                    info!(source = %path, dest = %dest.display(), "lianli media staged");
                    DaemonResponse::ok(serde_json::json!({
                        "path": dest.display().to_string()
                    }))
                }
                Err(err) => {
                    warn!(path = %path, error = %err, "lianli media stage failed");
                    DaemonResponse::error(err.to_string())
                }
            }
        }
        DaemonRequest::LianliPreview { template_id } => {
            match rgb_lianli::preview_lcd_template(&socket, &template_id) {
                Ok(jpeg_base64) => {
                    DaemonResponse::ok(serde_json::json!({ "jpeg_base64": jpeg_base64 }))
                }
                Err(err) => DaemonResponse::error(err.to_string()),
            }
        }
        DaemonRequest::LianliRetryMedia => match rgb_lianli::retry_lcd_media(&socket) {
            Ok(()) => DaemonResponse::ok(serde_json::json!({ "retried": true })),
            Err(err) => DaemonResponse::error(err.to_string()),
        },
        other => DaemonResponse::error(format!("not a Lian Li request: {other:?}")),
    }
}

// Keep Profile visible for docs/tests.
#[allow(dead_code)]
fn _profile_ty(_: Profile) {}
