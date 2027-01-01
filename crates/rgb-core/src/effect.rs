use crate::color::Rgb;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Lighting effect requested by a profile or CLI command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Effect {
    Off,
    Static {
        color: Rgb,
    },
    Direct {
        /// Per-LED or per-key colors. Keys may be LED indices (`"0"`) or key names (`"esc"`).
        #[serde(default)]
        colors: BTreeMap<String, Rgb>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Rgb>,
    },
    Breathing {
        color: Rgb,
        #[serde(default = "default_period_ms")]
        period_ms: u16,
    },
    Cycle {
        #[serde(default = "default_period_ms")]
        period_ms: u16,
    },
    Mode {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Rgb>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brightness: Option<u32>,
    },
    /// Pressed key lights, then fades back to the base layer.
    EchoPress {
        #[serde(default = "default_fade_ms")]
        fade_ms: u32,
        press_color: Rgb,
        #[serde(default)]
        random_color: bool,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        colors: BTreeMap<String, Rgb>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Rgb>,
    },
    /// Ring spreading from the pressed key across the physical key grid.
    Ripple {
        #[serde(default = "default_ripple_ms")]
        duration_ms: u32,
        press_color: Rgb,
        #[serde(default)]
        random_color: bool,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        colors: BTreeMap<String, Rgb>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Rgb>,
    },
}

fn default_fade_ms() -> u32 {
    700
}

fn default_ripple_ms() -> u32 {
    900
}

/// Per-key static layout and named key groups stored on a G512 profile device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardLayout {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, Rgb>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, Vec<String>>,
}

impl KeyboardLayout {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.groups.is_empty()
    }
}

fn default_period_ms() -> u16 {
    2000
}

impl Effect {
    pub fn static_color(color: Rgb) -> Self {
        Self::Static { color }
    }

    pub fn primary_color(&self) -> Option<Rgb> {
        match self {
            Self::Off => Some(Rgb::BLACK),
            Self::Static { color } | Self::Breathing { color, .. } => Some(*color),
            Self::Direct { fill, colors } => fill.or_else(|| colors.values().next().copied()),
            Self::Cycle { .. } => None,
            Self::Mode { color, .. } => *color,
            Self::EchoPress { fill, colors, .. } | Self::Ripple { fill, colors, .. } => {
                fill.or_else(|| colors.values().next().copied())
            }
        }
    }

    pub fn is_reactive(&self) -> bool {
        matches!(self, Self::EchoPress { .. } | Self::Ripple { .. })
    }

    /// Static / per-key colors that reactive effects paint over.
    pub fn base_layer(&self) -> Effect {
        match self {
            Self::EchoPress { colors, fill, .. } | Self::Ripple { colors, fill, .. } => {
                if colors.is_empty() {
                    Effect::Static {
                        color: fill.unwrap_or(Rgb::DEFAULT_PURPLE),
                    }
                } else {
                    Effect::Direct {
                        colors: colors.clone(),
                        fill: *fill,
                    }
                }
            }
            other => other.clone(),
        }
    }
}

/// Per-zone lighting request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneSetting {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u8>,
    pub effect: Effect,
}

/// Lian Li Galahad II LCD request stored in a unified profile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LcdSetting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_color: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

/// Complete lighting + optional LCD request for one device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceSetting {
    pub id: DeviceIdRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub backend: crate::device::BackendKind,
    #[serde(default)]
    pub match_by: crate::device::DeviceMatch,
    #[serde(default)]
    pub zones: Vec<ZoneSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lcd: Option<LcdSetting>,
    /// Optional G512 per-key layout and named groups. Absent on older profiles.
    #[serde(default, skip_serializing_if = "KeyboardLayout::is_empty")]
    pub keyboard: KeyboardLayout,
}

/// Profile device keys are stored as strings and converted to [`crate::device::DeviceId`].
pub type DeviceIdRef = String;

impl LcdSetting {
    /// True when every LCD field is unset, so applying the profile must not
    /// write LCD media or brightness.
    pub fn is_unset(&self) -> bool {
        self.brightness.is_none()
            && self.media_type.is_none()
            && self.media_path.is_none()
            && self.fps.is_none()
            && self.theme.is_none()
            && self.overlay_color.is_none()
            && self.orientation.is_none()
            && self.serial.is_none()
    }

    pub fn wants_media_write(&self) -> bool {
        self.media_type.is_some()
            || self.media_path.is_some()
            || self.fps.is_some()
            || self.theme.is_some()
            || self.overlay_color.is_some()
            || self.orientation.is_some()
    }
}

impl DeviceSetting {
    pub fn device_id(&self) -> crate::device::DeviceId {
        crate::device::DeviceId::new(self.id.clone())
    }

    pub fn resolved_effect_for_zone(&self, zone: &ZoneSetting) -> Effect {
        zone.effect.clone()
    }

    pub fn fallback_effect(&self) -> Effect {
        let effect = self
            .effect
            .clone()
            .or_else(|| self.zones.first().map(|z| z.effect.clone()))
            .unwrap_or(Effect::Off);
        merge_keyboard_base(effect, &self.keyboard)
    }
}

fn merge_keyboard_base(effect: Effect, keyboard: &KeyboardLayout) -> Effect {
    if keyboard.keys.is_empty() {
        return effect;
    }
    match effect {
        Effect::Static { color } => Effect::Direct {
            colors: keyboard.keys.clone(),
            fill: Some(color),
        },
        Effect::Direct { mut colors, fill } => {
            for (key, value) in &keyboard.keys {
                colors.entry(key.clone()).or_insert(*value);
            }
            Effect::Direct { colors, fill }
        }
        Effect::EchoPress {
            fade_ms,
            press_color,
            random_color,
            mut colors,
            fill,
        } => {
            for (key, value) in &keyboard.keys {
                colors.entry(key.clone()).or_insert(*value);
            }
            Effect::EchoPress {
                fade_ms,
                press_color,
                random_color,
                colors,
                fill,
            }
        }
        Effect::Ripple {
            duration_ms,
            press_color,
            random_color,
            mut colors,
            fill,
        } => {
            for (key, value) in &keyboard.keys {
                colors.entry(key.clone()).or_insert(*value);
            }
            Effect::Ripple {
                duration_ms,
                press_color,
                random_color,
                colors,
                fill,
            }
        }
        other => other,
    }
}
