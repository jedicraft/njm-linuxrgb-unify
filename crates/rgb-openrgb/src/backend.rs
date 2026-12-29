use crate::client::OpenRgbClient;
use crate::error::OpenRgbError;
use crate::protocol::OpenRgbController;
use rgb_core::backend::{BackendAvailability, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DeviceMatch, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect};
use rgb_core::ownership::OwnershipTable;
use rgb_core::{CoreError, Result};
use tracing::{debug, warn};

/// OpenRGB SDK backend. Devices owned by G512 or Lian Li are excluded.
pub struct OpenRgbBackend {
    host: String,
    port: u16,
    ownership: OwnershipTable,
    exclude_names: Vec<String>,
    client: Option<OpenRgbClient>,
    cache: Vec<OpenRgbController>,
}

impl OpenRgbBackend {
    pub fn new(host: impl Into<String>, port: u16, ownership: OwnershipTable) -> Self {
        Self {
            host: host.into(),
            port,
            ownership,
            exclude_names: vec!["g512".into(), "g513".into(), "galahad".into()],
            client: None,
            cache: Vec::new(),
        }
    }

    pub fn localhost(ownership: OwnershipTable) -> Self {
        Self::new("127.0.0.1", 6742, ownership)
    }

    fn connect(&mut self) -> Result<&mut OpenRgbClient> {
        if self.client.is_none() {
            let addr = format!("{}:{}", self.host, self.port);
            let client = OpenRgbClient::connect(&addr).map_err(map_err)?;
            self.client = Some(client);
        }
        Ok(self.client.as_mut().unwrap())
    }

    fn refresh(&mut self) -> Result<()> {
        let controllers = match self.list_controllers_once() {
            Ok(controllers) => controllers,
            Err(_) => {
                self.client = None;
                self.list_controllers_once()?
            }
        };
        self.cache = controllers
            .into_iter()
            .filter(|c| !self.should_skip(c))
            .collect();
        Ok(())
    }

    fn list_controllers_once(&mut self) -> Result<Vec<crate::protocol::OpenRgbController>> {
        let client = self.connect()?;
        client.list_controllers().map_err(map_err)
    }

    fn should_skip(&self, controller: &OpenRgbController) -> bool {
        let id = controller_id(controller);
        if self.ownership.openrgb_should_skip(&id, &controller.name) {
            return true;
        }
        let lower = controller.name.to_ascii_lowercase();
        self.exclude_names.iter().any(|n| lower.contains(n))
    }

    fn find_controller(&self, setting: &DeviceSetting) -> Option<&OpenRgbController> {
        self.cache.iter().find(|c| {
            let id = controller_id(c);
            if id.as_str() == setting.id {
                return true;
            }
            setting.match_by.matches_discovered(&to_discovered(c))
                || (setting.match_by.name.is_none()
                    && setting.match_by.serial.is_none()
                    && setting.match_by.location.is_none()
                    && setting.match_by.i2c_address.is_none()
                    && setting
                        .name
                        .as_ref()
                        .map(|n| c.name.eq_ignore_ascii_case(n) || c.name.contains(n))
                        .unwrap_or(false))
                || setting
                    .match_by
                    .serial
                    .as_ref()
                    .map(|s| c.serial == *s)
                    .unwrap_or(false)
        })
    }
}

impl LightingBackend for OpenRgbBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::OpenRgb
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        self.refresh()?;
        Ok(self.cache.iter().map(to_discovered).collect())
    }

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()> {
        if self.cache.is_empty() {
            self.refresh()?;
        }
        let controller = self
            .find_controller(setting)
            .cloned()
            .ok_or_else(|| CoreError::msg(format!("OpenRGB device not found: {}", setting.id)))?;
        apply_to_controller(self, &controller, setting)
    }

    fn availability(&mut self) -> BackendAvailability {
        match OpenRgbClient::connect(format!("{}:{}", self.host, self.port)) {
            Ok(client) => {
                self.client = Some(client);
                BackendAvailability::up()
            }
            Err(err) => {
                debug!(error = %err, "OpenRGB SDK not reachable");
                self.client = None;
                BackendAvailability::down(format!(
                    "OpenRGB SDK is not listening on {}:{} ({err}). OpenRGB 1.0rc2 starts the SDK server only with --server or when the GUI SDK Server is enabled.",
                    self.host, self.port
                ))
            }
        }
    }
}

fn apply_to_controller(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    setting: &DeviceSetting,
) -> Result<()> {
    let effect = setting.fallback_effect();
    match effect {
        Effect::Off => set_named_mode(backend, controller, &["Off"], Rgb::BLACK, false),
        Effect::Static { color } => {
            set_named_mode(backend, controller, &["Static", "Direct"], color, true)
        }
        Effect::Direct { fill, colors } => {
            let fill = fill.unwrap_or(Rgb::DEFAULT_PURPLE);
            set_named_mode(backend, controller, &["Direct", "Static"], fill, true)?;
            let mut led_colors =
                vec![fill; controller.leds.len().max(controller.colors.len()).max(1)];
            for (key, color) in colors {
                if let Ok(idx) = key.parse::<usize>() {
                    if idx < led_colors.len() {
                        led_colors[idx] = color;
                    }
                }
            }
            backend
                .connect()
                .map_err(|e| CoreError::msg(e.to_string()))?
                .set_custom_mode(controller.index)
                .map_err(map_core)?;
            backend
                .connect()
                .map_err(|e| CoreError::msg(e.to_string()))?
                .update_leds(controller.index, &led_colors)
                .map_err(map_core)?;
            Ok(())
        }
        Effect::Breathing { color, .. } => {
            set_named_mode(backend, controller, &["Breathing", "Static"], color, true)
        }
        Effect::Cycle { .. } => set_named_mode(
            backend,
            controller,
            &["Spectrum Cycle", "Rainbow", "Color Cycle", "Static"],
            Rgb::DEFAULT_PURPLE,
            false,
        ),
        Effect::Mode { name, color, .. } => set_named_mode(
            backend,
            controller,
            &[&name, "Static"],
            color.unwrap_or(Rgb::DEFAULT_PURPLE),
            color.is_some(),
        ),
    }?;

    for zone in &setting.zones {
        if let Some(color) = zone.effect.primary_color() {
            if let Some(index) = zone.index {
                if let Some(info) = controller.zones.get(index as usize) {
                    let colors = vec![color; info.leds_count.max(1) as usize];
                    if let Err(err) = backend
                        .connect()
                        .map_err(|e| CoreError::msg(e.to_string()))?
                        .update_zone_leds(controller.index, u32::from(index), &colors)
                    {
                        warn!(zone = %zone.name, error = %err, "zone LED update failed");
                    }
                }
            }
        }
    }
    Ok(())
}

fn set_named_mode(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    names: &[&str],
    color: Rgb,
    apply_leds: bool,
) -> Result<()> {
    let (idx, mode) = controller
        .find_mode(names)
        .or_else(|| controller.modes.first().map(|m| (0, m)))
        .ok_or_else(|| CoreError::msg(format!("no modes on {}", controller.name)))?;
    let mut mode = mode.clone();
    if !mode.colors.is_empty() || mode.colors_max > 0 {
        mode.colors = vec![color];
    }
    backend
        .connect()
        .map_err(|e| CoreError::msg(e.to_string()))?
        .update_mode(controller.index, idx as i32, &mode)
        .map_err(map_core)?;
    if apply_leds {
        let count = controller.leds.len().max(controller.colors.len()).max(1);
        let colors = vec![color; count];
        let _ = backend
            .connect()
            .map_err(|e| CoreError::msg(e.to_string()))?
            .set_custom_mode(controller.index);
        backend
            .connect()
            .map_err(|e| CoreError::msg(e.to_string()))?
            .update_leds(controller.index, &colors)
            .map_err(map_core)?;
    }
    Ok(())
}

pub fn controller_id(controller: &OpenRgbController) -> DeviceId {
    if !controller.serial.is_empty() {
        DeviceId::new(format!("openrgb:{}:{}", controller.name, controller.serial))
    } else if !controller.location.is_empty() {
        DeviceId::new(format!(
            "openrgb:{}:{}",
            controller.name, controller.location
        ))
    } else {
        DeviceId::new(format!("openrgb:{}:{}", controller.name, controller.index))
    }
}

fn to_discovered(controller: &OpenRgbController) -> DiscoveredDevice {
    DiscoveredDevice {
        id: controller_id(controller),
        name: controller.name.clone(),
        backend: BackendKind::OpenRgb,
        vendor: nonempty(&controller.vendor),
        serial: nonempty(&controller.serial),
        location: nonempty(&controller.location),
        zones: controller
            .zones
            .iter()
            .map(|z| ZoneInfo {
                name: z.name.clone(),
                led_count: z.leds_count,
            })
            .collect(),
        led_count: controller.leds.len() as u32,
    }
}

fn nonempty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn map_err(err: OpenRgbError) -> CoreError {
    CoreError::msg(err.to_string())
}

fn map_core(err: OpenRgbError) -> CoreError {
    CoreError::msg(err.to_string())
}

/// Capture live OpenRGB state for profile import.
pub fn snapshot_live(
    host: &str,
    port: u16,
    ownership: &OwnershipTable,
) -> Result<Vec<rgb_core::import_openrgb::OpenRgbSnapshotDevice>> {
    let mut client = OpenRgbClient::connect(format!("{host}:{port}")).map_err(map_err)?;
    let controllers = client.list_controllers().map_err(map_err)?;
    Ok(controllers
        .into_iter()
        .filter(|c| {
            let id = controller_id(c);
            !ownership.openrgb_should_skip(&id, &c.name)
        })
        .map(|c| rgb_core::import_openrgb::OpenRgbSnapshotDevice {
            name: c.name,
            vendor: c.vendor,
            serial: c.serial,
            location: c.location,
            active_mode: c
                .modes
                .get(c.active_mode.max(0) as usize)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "Static".into()),
            colors: c.colors,
            zones: c
                .zones
                .into_iter()
                .map(|z| (z.name, z.leds_count))
                .collect(),
        })
        .collect())
}

// Keep DeviceMatch visible for rustc unused-import checks in some cfgs.
#[allow(dead_code)]
fn _match_ty(_: DeviceMatch) {}
