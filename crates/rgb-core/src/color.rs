use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// 8-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
    };
    /// Default static purple (`#5A2378`).
    pub const DEFAULT_PURPLE: Self = Self {
        r: 0x5A,
        g: 0x23,
        b: 0x78,
    };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(value: &str) -> Result<Self> {
        value.parse()
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn as_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    /// OpenRGB SDK `RGBColor` is little-endian `0x00BBGGRR`.
    pub fn to_openrgb_u32(self) -> u32 {
        u32::from(self.r) | (u32::from(self.g) << 8) | (u32::from(self.b) << 16)
    }

    pub fn from_openrgb_u32(value: u32) -> Self {
        Self {
            r: (value & 0xFF) as u8,
            g: ((value >> 8) & 0xFF) as u8,
            b: ((value >> 16) & 0xFF) as u8,
        }
    }
}

impl From<[u8; 3]> for Rgb {
    fn from(value: [u8; 3]) -> Self {
        Self {
            r: value[0],
            g: value[1],
            b: value[2],
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_hex())
    }
}

impl FromStr for Rgb {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        let trimmed = s.trim();
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(CoreError::InvalidColor(s.to_string()));
        }
        let expanded = if hex.len() == 3 {
            hex.chars().flat_map(|c| [c, c]).collect::<String>()
        } else if hex.len() == 6 {
            hex.to_string()
        } else {
            return Err(CoreError::InvalidColor(s.to_string()));
        };
        let r = u8::from_str_radix(&expanded[0..2], 16)
            .map_err(|_| CoreError::InvalidColor(s.into()))?;
        let g = u8::from_str_radix(&expanded[2..4], 16)
            .map_err(|_| CoreError::InvalidColor(s.into()))?;
        let b = u8::from_str_radix(&expanded[4..6], 16)
            .map_err(|_| CoreError::InvalidColor(s.into()))?;
        Ok(Self { r, g, b })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_with_and_without_hash() {
        assert_eq!(Rgb::from_hex("#5A2378").unwrap(), Rgb::DEFAULT_PURPLE);
        assert_eq!(Rgb::from_hex("5a2378").unwrap(), Rgb::DEFAULT_PURPLE);
        assert_eq!(Rgb::from_hex("#0f8").unwrap(), Rgb::new(0x00, 0xff, 0x88));
        assert_eq!(Rgb::from_hex("0F8").unwrap(), Rgb::new(0x00, 0xff, 0x88));
        assert!(Rgb::from_hex("nope").is_err());
        assert!(Rgb::from_hex("#12").is_err());
    }

    #[test]
    fn openrgb_u32_round_trip() {
        let color = Rgb::new(0x12, 0x34, 0x56);
        assert_eq!(Rgb::from_openrgb_u32(color.to_openrgb_u32()), color);
    }
}
