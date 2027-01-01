use crate::error::G512Error;
use crate::keys::{lookup_key, KeyAddr};
use crate::protocol::{
    commit_packet, encode_all_keys, encode_key_colors, native_effect_packet, EffectPart,
    NativeEffect,
};
use crate::transport::{find_keyboards, HidTransport, HidrawTransport};
use rgb_core::backend::{BackendAvailability, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect};
use rgb_core::{CoreError, Result};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

static REACTIVE_OWNS_HID: AtomicBool = AtomicBool::new(false);

/// While a reactive frame loop owns the LED interface, profile applies skip
/// hardware writes so they cannot interleave with per-frame packets.
pub fn set_reactive_owns_hid(owns: bool) {
    REACTIVE_OWNS_HID.store(owns, Ordering::SeqCst);
}

pub fn reactive_owns_hid() -> bool {
    REACTIVE_OWNS_HID.load(Ordering::SeqCst)
}

pub struct G512Backend<T: HidTransport> {
    transport: T,
    serial: Option<String>,
}

impl G512Backend<HidrawTransport> {
    pub fn open_hardware() -> std::result::Result<Self, G512Error> {
        let keyboards = find_keyboards()?;
        let first = keyboards
            .into_iter()
            .next()
            .ok_or_else(|| G512Error::msg("Logitech G512/G513 vendor LED interface not found"))?;
        Ok(Self {
            transport: HidrawTransport::open(&first.hidraw)?,
            serial: first.serial,
        })
    }
}

impl<T: HidTransport> G512Backend<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            serial: None,
        }
    }

    pub fn with_serial(mut self, serial: impl Into<String>) -> Self {
        self.serial = Some(serial.into());
        self
    }

    fn write(&mut self, report: &[u8]) -> Result<()> {
        self.transport
            .write_report(report)
            .map_err(|e| CoreError::msg(e.to_string()))
    }

    fn commit(&mut self) -> Result<()> {
        self.write(&commit_packet())
    }

    pub fn apply_effect(&mut self, effect: &Effect) -> Result<()> {
        match effect {
            Effect::Off => self.apply_native(NativeEffect::Off, Rgb::BLACK, 0),
            Effect::Static { color } => {
                self.apply_native(NativeEffect::Static, *color, 0)?;
                self.apply_direct_fill(*color)
            }
            Effect::Breathing { color, period_ms } => {
                self.apply_native(NativeEffect::Breathing, *color, *period_ms)
            }
            Effect::Cycle { period_ms } => {
                self.apply_native(NativeEffect::Cycle, Rgb::WHITE, *period_ms)
            }
            Effect::Direct { colors, fill } => self.apply_direct_map(colors, *fill),
            Effect::EchoPress { .. } | Effect::Ripple { .. } => {
                self.apply_effect(&effect.base_layer())
            }
            Effect::Mode { name, color, .. } => match name.to_ascii_lowercase().as_str() {
                "echo-press" | "echo_press" | "ripple" => self.apply_effect(&Effect::Static {
                    color: color.unwrap_or(Rgb::DEFAULT_PURPLE),
                }),
                "off" => self.apply_effect(&Effect::Off),
                "breathing" => self.apply_effect(&Effect::Breathing {
                    color: color.unwrap_or(Rgb::DEFAULT_PURPLE),
                    period_ms: 2000,
                }),
                "cycle" => self.apply_effect(&Effect::Cycle { period_ms: 2000 }),
                _ => self.apply_effect(&Effect::Static {
                    color: color.unwrap_or(Rgb::DEFAULT_PURPLE),
                }),
            },
        }
    }

    fn apply_native(&mut self, effect: NativeEffect, color: Rgb, period_ms: u16) -> Result<()> {
        self.write(&native_effect_packet(
            effect,
            EffectPart::Keys,
            color,
            period_ms,
        ))?;
        self.write(&native_effect_packet(
            effect,
            EffectPart::Logo,
            color,
            period_ms,
        ))?;
        self.commit()
    }

    fn apply_direct_fill(&mut self, color: Rgb) -> Result<()> {
        for report in encode_all_keys(color) {
            self.write(&report)?;
        }
        self.commit()
    }

    fn apply_direct_map(
        &mut self,
        colors: &BTreeMap<String, rgb_core::Rgb>,
        fill: Option<Rgb>,
    ) -> Result<()> {
        self.apply_native(NativeEffect::Static, fill.unwrap_or(Rgb::BLACK), 0)?;
        let mut entries: Vec<(KeyAddr, Rgb)> = Vec::new();
        if let Some(fill) = fill {
            entries.extend(crate::keys::all_keys().map(|(_, addr)| (addr, fill)));
        }
        for (name, color) in colors {
            let addr = lookup_key(name).map_err(|e| CoreError::msg(e.to_string()))?;
            if let Some(existing) = entries.iter_mut().find(|(a, _)| *a == addr) {
                existing.1 = *color;
            } else {
                entries.push((addr, *color));
            }
        }
        for report in encode_key_colors(&entries) {
            self.write(&report)?;
        }
        self.commit()
    }
}

impl<T: HidTransport> LightingBackend for G512Backend<T> {
    fn kind(&self) -> BackendKind {
        BackendKind::G512
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        let serial = self.serial.clone();
        Ok(vec![DiscoveredDevice {
            id: DeviceId::from_usb(0x046d, 0xc33c, serial.as_deref()),
            name: "Logitech G512 RGB".into(),
            backend: BackendKind::G512,
            vendor: Some("Logitech".into()),
            serial,
            location: None,
            zones: vec![
                ZoneInfo {
                    name: "Keys".into(),
                    led_count: 110,
                    mode: None,
                    color: None,
                },
                ZoneInfo {
                    name: "Logo".into(),
                    led_count: 1,
                    mode: None,
                    color: None,
                },
                ZoneInfo {
                    name: "Indicators".into(),
                    led_count: 5,
                    mode: None,
                    color: None,
                },
            ],
            led_count: 116,
            modes: vec![
                "Off".into(),
                "Static".into(),
                "Breathing".into(),
                "Cycle".into(),
                "Direct".into(),
                "EchoPress".into(),
                "Ripple".into(),
            ],
            active_mode: None,
            color: None,
        }])
    }

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()> {
        if let Some(zone) = setting
            .zones
            .iter()
            .find(|z| matches!(z.effect, Effect::Direct { .. }))
        {
            return self.apply_effect(&zone.effect);
        }
        self.apply_effect(&setting.fallback_effect())
    }

    fn availability(&mut self) -> BackendAvailability {
        BackendAvailability::up()
    }
}

/// Hardware-backed backend that re-probes when the keyboard is absent or a
/// previous hidraw handle went stale after unplug.
pub struct OptionalG512Backend {
    inner: Option<G512Backend<HidrawTransport>>,
    last_error: Option<String>,
}

impl OptionalG512Backend {
    pub fn probe() -> Self {
        let mut backend = Self {
            inner: None,
            last_error: None,
        };
        backend.reconnect();
        backend
    }

    fn reconnect(&mut self) {
        match G512Backend::open_hardware() {
            Ok(inner) => {
                self.inner = Some(inner);
                self.last_error = None;
            }
            Err(err) => {
                self.inner = None;
                self.last_error = Some(err.to_string());
            }
        }
    }
}

impl LightingBackend for OptionalG512Backend {
    fn kind(&self) -> BackendKind {
        BackendKind::G512
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        if self.inner.is_none() {
            self.reconnect();
        }
        match self.inner.as_mut() {
            Some(inner) => inner.discover(),
            None => Ok(Vec::new()),
        }
    }

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()> {
        if reactive_owns_hid() {
            return Ok(());
        }
        if self.inner.is_none() {
            self.reconnect();
        }
        let first = match self.inner.as_mut() {
            Some(inner) => inner.apply_device(setting),
            None => {
                Err(CoreError::msg(self.last_error.clone().unwrap_or_else(
                    || "Logitech G512/G513 is not connected".into(),
                )))
            }
        };
        if first.is_ok() {
            return first;
        }
        self.reconnect();
        match self.inner.as_mut() {
            Some(inner) => inner.apply_device(setting),
            None => first,
        }
    }

    fn availability(&mut self) -> BackendAvailability {
        if self.inner.is_none() {
            self.reconnect();
        }
        if self.inner.is_some() {
            BackendAvailability::up()
        } else {
            BackendAvailability::down(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "Logitech G512/G513 is not connected".into()),
            )
        }
    }
}
