//! Time-stepped echo-press and ripple renderers. Deterministic given a seed.

use crate::keys::KeyAddr;
use crate::layout::{distance, writable_addrs};
use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactiveKind {
    EchoPress,
    Ripple,
}

#[derive(Debug, Clone)]
pub struct ReactiveConfig {
    pub kind: ReactiveKind,
    pub duration_ms: u32,
    pub press_color: Rgb,
    pub random_color: bool,
    pub fill: Rgb,
    pub colors: BTreeMap<String, Rgb>,
}

impl ReactiveConfig {
    pub fn from_effect(effect: &Effect) -> Option<Self> {
        match effect {
            Effect::EchoPress {
                fade_ms,
                press_color,
                random_color,
                colors,
                fill,
            } => Some(Self {
                kind: ReactiveKind::EchoPress,
                duration_ms: (*fade_ms).max(1),
                press_color: *press_color,
                random_color: *random_color,
                fill: fill.unwrap_or(Rgb::DEFAULT_PURPLE),
                colors: colors.clone(),
            }),
            Effect::Ripple {
                duration_ms,
                press_color,
                random_color,
                colors,
                fill,
            } => Some(Self {
                kind: ReactiveKind::Ripple,
                duration_ms: (*duration_ms).max(1),
                press_color: *press_color,
                random_color: *random_color,
                fill: fill.unwrap_or(Rgb::DEFAULT_PURPLE),
                colors: colors.clone(),
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Pulse {
    origin: KeyAddr,
    start_ms: u64,
    color: Rgb,
}

/// Renders reactive overlays on top of a per-key base layer.
#[derive(Debug, Clone)]
pub struct ReactiveRenderer {
    config: ReactiveConfig,
    base: BTreeMap<KeyAddr, Rgb>,
    pulses: Vec<Pulse>,
    rng: u32,
}

impl ReactiveRenderer {
    pub fn new(config: ReactiveConfig, seed: u32) -> Self {
        let mut renderer = Self {
            config,
            base: BTreeMap::new(),
            pulses: Vec::new(),
            rng: seed.max(1),
        };
        renderer.rebuild_base();
        renderer
    }

    pub fn set_config(&mut self, config: ReactiveConfig) {
        self.config = config;
        self.rebuild_base();
    }

    pub fn is_idle(&self, now_ms: u64) -> bool {
        self.pulses
            .iter()
            .all(|pulse| now_ms.saturating_sub(pulse.start_ms) >= self.config.duration_ms as u64)
    }

    /// Record a press. `origin` is an LED id, never a typed character.
    pub fn press(&mut self, origin: KeyAddr, now_ms: u64) {
        let color = if self.config.random_color {
            self.next_color()
        } else {
            self.config.press_color
        };
        self.pulses.push(Pulse {
            origin,
            start_ms: now_ms,
            color,
        });
    }

    pub fn render(&self, now_ms: u64) -> BTreeMap<KeyAddr, Rgb> {
        let mut frame = self.base.clone();
        for pulse in &self.pulses {
            let elapsed = now_ms.saturating_sub(pulse.start_ms);
            if elapsed >= self.config.duration_ms as u64 {
                continue;
            }
            match self.config.kind {
                ReactiveKind::EchoPress => self.paint_echo(&mut frame, pulse, elapsed),
                ReactiveKind::Ripple => self.paint_ripple(&mut frame, pulse, elapsed),
            }
        }
        frame
    }

    fn paint_echo(&self, frame: &mut BTreeMap<KeyAddr, Rgb>, pulse: &Pulse, elapsed: u64) {
        let t = elapsed as f32 / self.config.duration_ms as f32;
        let intensity = (1.0 - t).clamp(0.0, 1.0);
        if let Some(base) = frame.get(&pulse.origin).copied() {
            frame.insert(pulse.origin, lerp(base, pulse.color, intensity));
        }
    }

    fn paint_ripple(&self, frame: &mut BTreeMap<KeyAddr, Rgb>, pulse: &Pulse, elapsed: u64) {
        let t = elapsed as f32 / self.config.duration_ms as f32;
        let radius = t * 12.0;
        let width = 1.15;
        let fade = (1.0 - t).clamp(0.0, 1.0);
        let keys: Vec<KeyAddr> = frame.keys().copied().collect();
        for addr in keys {
            let Some(dist) = distance(pulse.origin, addr) else {
                continue;
            };
            let ring = (1.0 - ((dist - radius).abs() / width)).clamp(0.0, 1.0) * fade;
            if ring <= 0.0 {
                continue;
            }
            if let Some(base) = frame.get(&addr).copied() {
                frame.insert(addr, lerp(base, pulse.color, ring));
            }
        }
    }

    fn rebuild_base(&mut self) {
        self.base.clear();
        for addr in writable_addrs() {
            self.base.insert(addr, self.config.fill);
        }
        for (name, color) in &self.config.colors {
            if let Ok(addr) = crate::keys::lookup_key(name) {
                if self.base.contains_key(&addr) {
                    self.base.insert(addr, *color);
                }
            }
        }
    }

    fn next_color(&mut self) -> Rgb {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        Rgb::new(
            (self.rng & 0xff) as u8,
            ((self.rng >> 8) & 0xff) as u8,
            ((self.rng >> 16) & 0xff) as u8,
        )
    }

    pub fn prune(&mut self, now_ms: u64) {
        let duration = self.config.duration_ms as u64;
        self.pulses
            .retain(|pulse| now_ms.saturating_sub(pulse.start_ms) < duration);
    }
}

pub fn lerp(from: Rgb, to: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb::new(
        mix(from.r, to.r, t),
        mix(from.g, to.g, t),
        mix(from.b, to.b, t),
    )
}

fn mix(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round() as u8
}

/// Resolve a profile/UI base layer into fill + per-key colors.
pub fn base_from_effect(effect: &Effect) -> (Rgb, BTreeMap<String, Rgb>) {
    match effect.base_layer() {
        Effect::Static { color } => (color, BTreeMap::new()),
        Effect::Direct { colors, fill } => (fill.unwrap_or(Rgb::BLACK), colors),
        Effect::Off => (Rgb::BLACK, BTreeMap::new()),
        other => (
            other.primary_color().unwrap_or(Rgb::DEFAULT_PURPLE),
            BTreeMap::new(),
        ),
    }
}
