//! Default motherboard header names, keyed by DMI board identity.
//!
//! User names and pump flags in cooling.toml always win. Add a row here to
//! support another board; nothing in this table is machine-specific.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct HeaderDefault {
    pub channel: &'static str,
    pub name: &'static str,
    pub pump: bool,
    /// Header firmware owns this channel; leave it on Automatic (BIOS).
    pub locked_automatic: bool,
}

#[derive(Debug, Clone, Copy)]
struct BoardMap {
    vendor: &'static str,
    name: &'static str,
    /// CoolerControl device name or UID fragment for the Super I/O chip.
    device: &'static str,
    headers: &'static [HeaderDefault],
}

const DARK_HERO_HEADERS: &[HeaderDefault] = &[
    HeaderDefault {
        channel: "fan2",
        name: "CPU Fan",
        pump: false,
        locked_automatic: false,
    },
    HeaderDefault {
        channel: "fan7",
        name: "AIO Pump",
        pump: true,
        locked_automatic: true,
    },
];

const BOARDS: &[BoardMap] = &[BoardMap {
    vendor: "ASUSTeK COMPUTER INC.",
    name: "ROG MAXIMUS Z790 DARK HERO",
    device: "nct6798",
    headers: DARK_HERO_HEADERS,
}];

pub fn dmi_dir() -> PathBuf {
    std::env::var_os("RGB_MASTER_DMI_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/dmi/id"))
}

pub fn read_board_identity() -> Option<(String, String)> {
    read_board_identity_from(&dmi_dir())
}

pub fn read_board_identity_from(dir: &Path) -> Option<(String, String)> {
    let vendor = read_trim(&dir.join("board_vendor"))?;
    let name = read_trim(&dir.join("board_name"))?;
    Some((vendor, name))
}

fn read_trim(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn header_default(
    device_uid: &str,
    device_name: &str,
    channel: &str,
) -> Option<&'static HeaderDefault> {
    let (vendor, name) = read_board_identity()?;
    header_default_for(&vendor, &name, device_uid, device_name, channel)
}

pub fn header_default_for(
    vendor: &str,
    board: &str,
    device_uid: &str,
    device_name: &str,
    channel: &str,
) -> Option<&'static HeaderDefault> {
    BOARDS
        .iter()
        .find(|entry| {
            entry.vendor.eq_ignore_ascii_case(vendor.trim())
                && entry.name.eq_ignore_ascii_case(board.trim())
                && device_matches(entry.device, device_uid, device_name)
        })
        .and_then(|entry| {
            entry
                .headers
                .iter()
                .find(|header| header.channel.eq_ignore_ascii_case(channel))
        })
}

fn device_matches(needle: &str, device_uid: &str, device_name: &str) -> bool {
    let needle = needle.to_ascii_lowercase();
    device_uid.to_ascii_lowercase().contains(&needle)
        || device_name.to_ascii_lowercase().contains(&needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_hero_names_cpu_fan_and_aio_pump_only() {
        let fan2 = header_default_for(
            "ASUSTeK COMPUTER INC.",
            "ROG MAXIMUS Z790 DARK HERO",
            "nct6798",
            "nct6798",
            "fan2",
        )
        .unwrap();
        assert_eq!(fan2.name, "CPU Fan");
        assert!(!fan2.pump);
        let fan7 = header_default_for(
            "asustek computer inc.",
            "rog maximus z790 dark hero",
            "nct6798.656",
            "nct6798",
            "fan7",
        )
        .unwrap();
        assert_eq!(fan7.name, "AIO Pump");
        assert!(fan7.pump);
        assert!(fan7.locked_automatic);
        assert!(header_default_for(
            "ASUSTeK COMPUTER INC.",
            "ROG MAXIMUS Z790 DARK HERO",
            "nct6798",
            "nct6798",
            "fan1"
        )
        .is_none());
        assert!(header_default_for(
            "ASUSTeK COMPUTER INC.",
            "ROG MAXIMUS Z790 DARK HERO",
            "nct6798",
            "nct6798",
            "fan3"
        )
        .is_none());
        assert!(header_default_for(
            "ASUSTeK COMPUTER INC.",
            "ROG MAXIMUS Z790 DARK HERO",
            "gpu",
            "GPU",
            "fan2"
        )
        .is_none());
    }

    #[test]
    fn unknown_board_has_no_defaults() {
        assert!(header_default_for("Other", "Board", "nct6798", "nct6798", "fan2").is_none());
    }
}
