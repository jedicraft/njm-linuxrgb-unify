use crate::config::DaemonConfig;
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceMatch};
use rgb_core::effect::{DeviceSetting, Effect, ZoneSetting};
use rgb_core::engine::Engine;
use rgb_core::import_lianli::import_lianli_config;
use rgb_core::import_openrgb::{import_openrgb_orp, snapshot_to_profile};
use rgb_core::ipc::{DaemonRequest, DaemonResponse, DaemonStatus};
use rgb_core::ownership::OwnershipTable;
use rgb_core::profile::Profile;
use rgb_core::store::ProfileStore;
use rgb_core::VERSION;
use rgb_g512::OptionalG512Backend;
use rgb_lianli::LianLiBackend;
use rgb_openrgb::{snapshot_live, OpenRgbBackend};
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

pub struct DaemonRuntime {
    pub config: DaemonConfig,
    pub engine: Engine,
    pub store: ProfileStore,
    pub active_profile: Option<String>,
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
        let lianli = LianLiBackend::new(config.lianli_socket.clone())
            .with_openrgb_fallback(config.lianli_openrgb_fallback, config.lianli_openrgb_port);
        engine.register_backend(Box::new(lianli));
        engine.register_lcd(Box::new(
            LianLiBackend::new(config.lianli_socket.clone()).with_openrgb_fallback(false, 6743),
        ));
        engine.register_backend(Box::new(OptionalG512Backend::probe()));
        let store = ProfileStore::new(config.profile_dir.clone());
        Self {
            config,
            engine,
            store,
            active_profile: None,
        }
    }

    pub fn apply_named_profile(&mut self, name: &str) -> rgb_core::Result<rgb_core::ApplyReport> {
        let profile = self.store.load(name)?;
        let report = self.engine.apply_profile(&profile)?;
        self.active_profile = Some(name.to_string());
        Ok(report)
    }

    pub fn reload_and_reapply(&mut self) -> rgb_core::Result<rgb_core::ApplyReport> {
        let name = self
            .active_profile
            .clone()
            .unwrap_or_else(|| self.config.default_profile.clone());
        info!(profile = %name, "re-applying profile");
        self.apply_named_profile(&name)
    }

    pub fn handle(&mut self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::Status => {
                let devices = self.engine.discover_all();
                DaemonResponse::ok(DaemonStatus {
                    version: VERSION.into(),
                    active_profile: self.active_profile.clone(),
                    openrgb_up: self.engine.backend_available(BackendKind::OpenRgb),
                    lianli_up: self.engine.backend_available(BackendKind::LianLi),
                    g512_up: self.engine.backend_available(BackendKind::G512),
                    device_count: devices.len(),
                })
            }
            DaemonRequest::Devices => DaemonResponse::ok(self.engine.discover_all()),
            DaemonRequest::Apply { profile } => match self.apply_named_profile(&profile) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::SetColor {
                device,
                color,
                zone,
            } => match self.set_color(&device, &color, zone.as_deref()) {
                Ok(report) => DaemonResponse::ok(report),
                Err(err) => DaemonResponse::error(err.to_string()),
            },
            DaemonRequest::ImportLianLi { path, save_as } => {
                let path = path
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| self.config.lianli_config.clone());
                match import_lianli_config(&path) {
                    Ok(mut profile) => {
                        if let Some(name) = save_as {
                            profile.name = name;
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
        }
    }

    fn import_openrgb(&mut self, path: Option<String>, save_as: Option<String>) -> DaemonResponse {
        let ownership = self.engine.ownership().clone();
        let imported = if let Some(path) = path {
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
                    profile.name = name;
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
    ) -> rgb_core::Result<rgb_core::engine::DeviceApplyResult> {
        let rgb = Rgb::from_hex(color)?;
        let owner = self
            .engine
            .ownership()
            .owner_of(&rgb_core::DeviceId::new(device))
            .unwrap_or(BackendKind::OpenRgb);
        let setting = DeviceSetting {
            id: device.to_string(),
            name: Some(device.to_string()),
            backend: owner,
            match_by: DeviceMatch {
                serial: Some(device.to_string()),
                name: Some(device.to_string()),
                ..DeviceMatch::default()
            },
            zones: vec![ZoneSetting {
                name: zone.unwrap_or("All").to_string(),
                index: zone.and_then(|z| z.parse().ok()),
                effect: Effect::Static { color: rgb },
            }],
            effect: Some(Effect::Static { color: rgb }),
            lcd: None,
        };
        Ok(self.engine.apply_device_setting(&setting))
    }
}

pub async fn wait_for_backends(runtime: Arc<Mutex<DaemonRuntime>>, timeout_secs: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        let (openrgb, lianli, g512) = {
            let mut rt = runtime.lock().await;
            (
                rt.engine.backend_available(BackendKind::OpenRgb),
                rt.engine.backend_available(BackendKind::LianLi),
                rt.engine.backend_available(BackendKind::G512),
            )
        };
        if openrgb && lianli && g512 {
            info!("all lighting backends are available");
            return;
        }
        if std::time::Instant::now() >= deadline {
            warn!(
                openrgb,
                lianli, g512, "startup retry window elapsed; continuing with available backends"
            );
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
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
            }
        }
        Err(err) => warn!(profile = %name, error = %err, "startup profile not applied"),
    }
}

// Keep Profile visible for docs/tests.
#[allow(dead_code)]
fn _profile_ty(_: Profile) {}
