//! HID report encoding for Logitech G512/G513 (same packets as g810-led).

use crate::keys::{KeyAddr, KeyGroup};
use rgb_core::color::Rgb;

pub const SHORT_REPORT: usize = 20;
pub const LONG_REPORT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeEffect {
    Off,
    Static,
    Breathing,
    Cycle,
}

impl NativeEffect {
    fn group_byte(self) -> u8 {
        match self {
            Self::Off => 0x00,
            Self::Static => 0x01,
            Self::Breathing => 0x02,
            Self::Cycle => 0x03,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectPart {
    Keys = 0x00,
    Logo = 0x01,
}

pub fn commit_packet() -> [u8; SHORT_REPORT] {
    let mut pkt = [0u8; SHORT_REPORT];
    pkt[0] = 0x11;
    pkt[1] = 0xff;
    pkt[2] = 0x0c;
    pkt[3] = 0x5a;
    pkt
}

pub fn native_effect_packet(
    effect: NativeEffect,
    part: EffectPart,
    color: Rgb,
    period_ms: u16,
) -> [u8; SHORT_REPORT] {
    let mut pkt = [0u8; SHORT_REPORT];
    pkt[0] = 0x11;
    pkt[1] = 0xff;
    pkt[2] = 0x0d;
    pkt[3] = 0x3c;
    pkt[4] = part as u8;
    pkt[5] = effect.group_byte();
    pkt[6] = color.r;
    pkt[7] = color.g;
    pkt[8] = color.b;
    pkt[9] = (period_ms >> 8) as u8;
    pkt[10] = (period_ms & 0xff) as u8;
    pkt[11] = (period_ms >> 8) as u8;
    pkt[12] = (period_ms & 0xff) as u8;
    pkt[13] = 0x00;
    pkt[14] = 0x64;
    pkt
}

pub fn group_header(group: KeyGroup) -> Vec<u8> {
    match group {
        KeyGroup::Logo => vec![0x11, 0xff, 0x0c, 0x3a, 0x00, 0x10, 0x00, 0x01],
        KeyGroup::Indicators => vec![0x12, 0xff, 0x0c, 0x3a, 0x00, 0x40, 0x00, 0x05],
        KeyGroup::Multimedia => vec![0x12, 0xff, 0x0c, 0x3a, 0x00, 0x02, 0x00, 0x05],
        KeyGroup::Keys => vec![0x12, 0xff, 0x0c, 0x3a, 0x00, 0x01, 0x00, 0x0e],
    }
}

pub fn report_len(group: KeyGroup) -> usize {
    match group {
        KeyGroup::Logo => SHORT_REPORT,
        _ => LONG_REPORT,
    }
}

/// Encode per-key color updates into one or more HID reports.
///
/// g810-led 0.4.3 does not accept per-key logo or multimedia writes on the
/// G512/G513 (`getKeyGroupAddress` returns empty for multimedia, and `setKeys`
/// skips the logo group). Logo color is applied with the native effect path.
pub fn encode_key_colors(entries: &[(KeyAddr, Rgb)]) -> Vec<Vec<u8>> {
    let mut reports = Vec::new();
    for group in [KeyGroup::Indicators, KeyGroup::Keys] {
        let grouped: Vec<(KeyAddr, Rgb)> = entries
            .iter()
            .copied()
            .filter(|(addr, _)| addr.group() == group)
            .collect();
        if grouped.is_empty() {
            continue;
        }
        let max_keys = (report_len(group) - 8) / 4;
        for chunk in grouped.chunks(max_keys) {
            let mut pkt = group_header(group);
            for (addr, color) in chunk {
                pkt.push(addr.code());
                pkt.push(color.r);
                pkt.push(color.g);
                pkt.push(color.b);
            }
            pkt.resize(report_len(group), 0);
            reports.push(pkt);
        }
    }
    reports
}

pub fn encode_all_keys(color: Rgb) -> Vec<Vec<u8>> {
    let entries: Vec<(KeyAddr, Rgb)> = crate::keys::all_keys()
        .map(|(_, addr)| (addr, color))
        .collect();
    encode_key_colors(&entries)
}
