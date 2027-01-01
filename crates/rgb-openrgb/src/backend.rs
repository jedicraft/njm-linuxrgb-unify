use crate::client::OpenRgbClient;
use crate::error::OpenRgbError;
use crate::protocol::{OpenRgbController, OpenRgbMode};
use rgb_core::backend::{BackendAvailability, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DeviceMatch, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect};
use rgb_core::ownership::OwnershipTable;
use rgb_core::{CoreError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use tracing::{debug, warn};

static VERIFY_WRITES: AtomicBool = AtomicBool::new(true);

/// Enable or skip OpenRGB read-back after writes. Live preview skips it.
pub fn set_verify_writes(enabled: bool) {
    VERIFY_WRITES.store(enabled, Ordering::SeqCst);
}

pub fn verify_writes_enabled() -> bool {
    VERIFY_WRITES.load(Ordering::SeqCst)
}

/// OpenRGB SDK backend. Devices owned by G512 or Lian Li are excluded.
pub struct OpenRgbBackend {
    host: String,
    port: u16,
    ownership: OwnershipTable,
    exclude_names: Vec<String>,
    client: Option<OpenRgbClient>,
    cache: Vec<OpenRgbController>,
    closed: bool,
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
            closed: false,
        }
    }

    pub fn localhost(ownership: OwnershipTable) -> Self {
        Self::new("127.0.0.1", 6742, ownership)
    }

    fn connect(&mut self) -> Result<&mut OpenRgbClient> {
        if self.closed {
            return Err(CoreError::msg("OpenRGB SDK client is closed"));
        }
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
                    .map(|s| c.serial.trim() == s.trim())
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

    fn disconnect(&mut self) {
        // Close our side first so this client, not the server, owns TIME_WAIT.
        self.client = None;
        self.closed = true;
    }

    fn availability(&mut self) -> BackendAvailability {
        if self.closed {
            return BackendAvailability::down("OpenRGB SDK client is closed");
        }
        if self.client.is_some() {
            return BackendAvailability::up();
        }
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
    let applied = match effect {
        Effect::Off => apply_named_mode(backend, controller, &["Off"], Rgb::BLACK, None)?,
        Effect::Static { color } => {
            if has_addressable_zones(controller) {
                // Aura USB Static/SetMode blanks addressable headers. Direct +
                // a full per-LED buffer covering every zone LED is what lights
                // the ARGB channels on OpenRGB 1.0rc2.
                apply_addressable_fill(backend, controller, color, setting)?
            } else {
                apply_named_mode(backend, controller, &["Static", "Direct"], color, None)?
            }
        }
        Effect::Direct { fill, colors } => {
            let fill = fill.unwrap_or(Rgb::DEFAULT_PURPLE);
            let mut led_colors = vec![fill; led_color_count(controller)];
            for (key, color) in colors {
                if let Ok(idx) = key.parse::<usize>() {
                    if idx < led_colors.len() {
                        led_colors[idx] = color;
                    }
                }
            }
            apply_direct(backend, controller, fill, &led_colors)?
        }
        Effect::Breathing { color, .. } => {
            apply_named_mode(backend, controller, &["Breathing", "Static"], color, None)?
        }
        Effect::Cycle { .. } => apply_named_mode(
            backend,
            controller,
            &["Spectrum Cycle", "Rainbow", "Color Cycle", "Static"],
            Rgb::DEFAULT_PURPLE,
            None,
        )?,
        Effect::Mode { name, color, .. } => apply_named_mode(
            backend,
            controller,
            &[&name, "Static"],
            color.unwrap_or(Rgb::DEFAULT_PURPLE),
            None,
        )?,
        Effect::EchoPress { fill, .. } | Effect::Ripple { fill, .. } => {
            let color = fill.unwrap_or(Rgb::DEFAULT_PURPLE);
            apply_named_mode(backend, controller, &["Static", "Direct"], color, None)?
        }
    };

    // Zone LED packets become DeviceUpdateLEDs on some controllers (Razer
    // custom-frame + custom-mode). Only send them when the active mode is
    // actually per-LED.
    if applied.per_led {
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
    }
    if verify_writes_enabled() {
        // OpenRGB read-back is stale on several devices (Goliathus still
        // reports the previous color after a successful write). Never fail
        // or revert a write because the SDK snapshot disagrees.
        if let Err(err) = verify_write(backend, controller, &applied) {
            warn!(
                device = %controller.name,
                error = %err,
                "OpenRGB read-back did not match the write; keeping the applied color"
            );
        }
    }
    Ok(())
}

fn has_addressable_zones(controller: &OpenRgbController) -> bool {
    controller.zones.iter().any(|zone| {
        zone.name.to_ascii_lowercase().contains("addressable")
            || (zone.leds_min == 0 && zone.leds_max > zone.leds_min)
    })
}

fn led_color_count(controller: &OpenRgbController) -> usize {
    let zone_sum: usize = controller
        .zones
        .iter()
        .map(|zone| zone.leds_count as usize)
        .sum();
    controller
        .leds
        .len()
        .max(controller.colors.len())
        .max(zone_sum)
        .max(1)
}

fn apply_addressable_fill(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    fill: Rgb,
    setting: &DeviceSetting,
) -> Result<AppliedWrite> {
    let count = led_color_count(controller);
    let mut colors = vec![fill; count];
    let mut offset = 0usize;
    for (idx, zone) in controller.zones.iter().enumerate() {
        let zone_len = zone.leds_count as usize;
        if let Some(wanted) = setting.zones.iter().find(|entry| {
            entry.index == Some(idx as u8) || entry.name.eq_ignore_ascii_case(&zone.name)
        }) {
            if let Some(color) = wanted.effect.primary_color() {
                for slot in colors.iter_mut().skip(offset).take(zone_len) {
                    *slot = color;
                }
            }
        }
        offset = offset.saturating_add(zone_len);
    }
    apply_direct(backend, controller, fill, &colors)
}

struct AppliedWrite {
    mode_name: String,
    color: Option<Rgb>,
    led_colors: Option<Vec<Rgb>>,
    per_led: bool,
}

fn apply_named_mode(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    names: &[&str],
    color: Rgb,
    led_colors: Option<&[Rgb]>,
) -> Result<AppliedWrite> {
    let (idx, mode) = pick_mode(controller, names)?;
    if mode.uses_per_led_colors() && !mode.uses_mode_specific_colors() {
        let count = led_color_count(controller);
        let colors = led_colors
            .map(|c| c.to_vec())
            .unwrap_or_else(|| vec![color; count]);
        apply_per_led_mode(backend, controller, idx, mode, color, &colors)
    } else {
        apply_mode_specific(backend, controller, idx, mode, color)
    }
}

fn apply_direct(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    fill: Rgb,
    led_colors: &[Rgb],
) -> Result<AppliedWrite> {
    if let Some((idx, mode)) = controller
        .find_mode(&["Direct", "Custom"])
        .or_else(|| controller.find_per_led_mode())
    {
        return apply_per_led_mode(backend, controller, idx, mode, fill, led_colors);
    }
    apply_named_mode(
        backend,
        controller,
        &["Static", "Direct"],
        fill,
        Some(led_colors),
    )
}

fn pick_mode<'a>(
    controller: &'a OpenRgbController,
    names: &[&str],
) -> Result<(usize, &'a OpenRgbMode)> {
    controller
        .find_mode(names)
        .or_else(|| controller.modes.first().map(|m| (0, m)))
        .ok_or_else(|| CoreError::msg(format!("no modes on {}", controller.name)))
}

fn apply_mode_specific(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    idx: usize,
    mode: &OpenRgbMode,
    color: Rgb,
) -> Result<AppliedWrite> {
    let prepared = prepare_mode(mode, Some(color));
    backend
        .connect()
        .map_err(|e| CoreError::msg(e.to_string()))?
        .update_mode(controller.index, idx as i32, &prepared)
        .map_err(map_core)?;
    let mode_specific = prepared.uses_mode_specific_colors();
    Ok(AppliedWrite {
        mode_name: prepared.name,
        color: mode_specific.then_some(color),
        led_colors: None,
        per_led: false,
    })
}

fn apply_per_led_mode(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    idx: usize,
    mode: &OpenRgbMode,
    color: Rgb,
    led_colors: &[Rgb],
) -> Result<AppliedWrite> {
    let prepared = prepare_mode(mode, Some(color));
    backend
        .connect()
        .map_err(|e| CoreError::msg(e.to_string()))?
        .update_mode(controller.index, idx as i32, &prepared)
        .map_err(map_core)?;
    // SetCustomMode switches OpenRGB to Direct/Custom. Only do that when the
    // selected mode is already the per-LED Direct/Custom path. Named per-LED
    // modes such as ENE "Static" take UpdateLEDs without a custom-mode switch.
    if mode.name.eq_ignore_ascii_case("Direct") || mode.name.eq_ignore_ascii_case("Custom") {
        backend
            .connect()
            .map_err(|e| CoreError::msg(e.to_string()))?
            .set_custom_mode(controller.index)
            .map_err(map_core)?;
    }
    backend
        .connect()
        .map_err(|e| CoreError::msg(e.to_string()))?
        .update_leds(controller.index, led_colors)
        .map_err(map_core)?;
    Ok(AppliedWrite {
        mode_name: prepared.name,
        color: Some(color),
        led_colors: Some(led_colors.to_vec()),
        per_led: true,
    })
}

fn prepare_mode(mode: &OpenRgbMode, color: Option<Rgb>) -> OpenRgbMode {
    let mut prepared = mode.clone();
    if let Some(color) = color {
        if prepared.uses_mode_specific_colors()
            || !prepared.colors.is_empty()
            || prepared.colors_max > 0
        {
            let count = prepared.colors_max.max(1) as usize;
            let want = prepared.colors_min.max(1) as usize;
            prepared.colors = vec![color; want.min(count).max(1)];
        }
    }
    if prepared.has_brightness() {
        if prepared.brightness_max > 0 && prepared.brightness > prepared.brightness_max {
            prepared.brightness = prepared.brightness_max;
        }
        if prepared.brightness < prepared.brightness_min {
            prepared.brightness = prepared.brightness_min;
        }
        // A parsed brightness of 0 turns the device dark and can look like a
        // wedged controller. Keep a visible level unless the caller asked Off.
        if prepared.brightness == 0
            && color.map(|c| c != Rgb::BLACK).unwrap_or(true)
            && prepared.brightness_max > 0
        {
            prepared.brightness = prepared.brightness_max;
        }
    }
    prepared
}

fn verify_write(
    backend: &mut OpenRgbBackend,
    controller: &OpenRgbController,
    applied: &AppliedWrite,
) -> Result<()> {
    let mut last = None;
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(25));
        let live = backend
            .connect()
            .map_err(|e| CoreError::msg(e.to_string()))?
            .controller_data(controller.index)
            .map_err(map_core)?;
        last = Some(live.clone());
        if write_matches(&live, applied) {
            return Ok(());
        }
    }
    let live = last.unwrap_or_else(|| controller.clone());
    let live_mode = live
        .modes
        .get(live.active_mode.max(0) as usize)
        .map(|m| m.name.as_str())
        .unwrap_or("?");
    Err(CoreError::msg(format!(
        "OpenRGB read-back mismatch on {}: wanted mode {}{}, OpenRGB reports mode {} colors {:?}",
        controller.name,
        applied.mode_name,
        applied
            .color
            .map(|c| format!(" {}", c.to_hex()))
            .unwrap_or_default(),
        live_mode,
        live.colors
    )))
}

fn write_matches(live: &OpenRgbController, applied: &AppliedWrite) -> bool {
    let live_mode = live
        .modes
        .get(live.active_mode.max(0) as usize)
        .map(|m| m.name.as_str())
        .unwrap_or("");
    if !live_mode.eq_ignore_ascii_case(&applied.mode_name) {
        return false;
    }
    if let Some(expected) = &applied.led_colors {
        if live.colors.len() < expected.len() {
            return false;
        }
        return live
            .colors
            .iter()
            .zip(expected.iter())
            .all(|(got, want)| got == want);
    }
    if let Some(color) = applied.color {
        if let Some(mode) = live.modes.get(live.active_mode.max(0) as usize) {
            if mode.uses_mode_specific_colors() {
                return mode.colors.first().copied() == Some(color);
            }
        }
        return live.colors.first().copied() == Some(color) || live.colors.is_empty();
    }
    true
}

pub fn controller_id(controller: &OpenRgbController) -> DeviceId {
    if !controller.serial.trim().is_empty() {
        DeviceId::new(format!(
            "openrgb:{}:{}",
            controller.name,
            controller.serial.trim()
        ))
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
        serial: nonempty(controller.serial.trim()),
        location: nonempty(&controller.location),
        zones: controller
            .zones
            .iter()
            .map(|z| ZoneInfo {
                name: z.name.clone(),
                led_count: z.leds_count,
                mode: None,
                color: None,
            })
            .collect(),
        led_count: controller.leds.len() as u32,
        modes: controller.modes.iter().map(|m| m.name.clone()).collect(),
        active_mode: controller
            .modes
            .get(controller.active_mode.max(0) as usize)
            .map(|m| m.name.clone()),
        color: controller.colors.first().copied().or_else(|| {
            controller
                .modes
                .get(controller.active_mode.max(0) as usize)
                .and_then(|m| m.colors.first().copied())
        }),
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
            serial: c.serial.trim().to_string(),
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
