//! Logitech G512/G513 key-name to HID address map (g810-led compatible).

use crate::error::{G512Error, Result};

pub const VID: u16 = 0x046d;
pub const PID_G512: u16 = 0xc342;
pub const PID_G513: u16 = 0xc33c;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum KeyGroup {
    Logo = 0x00,
    Indicators = 0x01,
    Multimedia = 0x02,
    Keys = 0x04,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyAddr(pub u16);

impl KeyAddr {
    pub const fn new(group: KeyGroup, code: u8) -> Self {
        Self(((group as u16) << 8) | code as u16)
    }

    pub fn group(self) -> KeyGroup {
        match (self.0 >> 8) as u8 {
            0x00 => KeyGroup::Logo,
            0x01 => KeyGroup::Indicators,
            0x02 => KeyGroup::Multimedia,
            _ => KeyGroup::Keys,
        }
    }

    pub fn code(self) -> u8 {
        (self.0 & 0xff) as u8
    }
}

/// Resolve a profile/CLI key name to a G512/G513 LED address.
pub fn lookup_key(name: &str) -> Result<KeyAddr> {
    let key = normalize(name);
    KEYS.iter()
        .find(|(n, _)| *n == key)
        .map(|(_, addr)| *addr)
        .ok_or_else(|| G512Error::UnknownKey(name.to_string()))
}

pub fn all_keys() -> impl Iterator<Item = (&'static str, KeyAddr)> {
    KEYS.iter().copied()
}

pub fn keys_in_group(group: KeyGroup) -> Vec<KeyAddr> {
    KEYS.iter()
        .filter(|(_, addr)| addr.group() == group)
        .map(|(_, addr)| *addr)
        .collect()
}

fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

macro_rules! keys {
    ($($name:expr => $group:expr, $code:expr);+ $(;)?) => {
        &[
            $(($name, KeyAddr::new($group, $code))),+
        ]
    };
}

const KEYS: &[(&str, KeyAddr)] = keys! {
    "logo" => KeyGroup::Logo, 0x01;
    "backlight" => KeyGroup::Indicators, 0x01;
    "game" => KeyGroup::Indicators, 0x02;
    "caps" => KeyGroup::Indicators, 0x03;
    "caps_indicator" => KeyGroup::Indicators, 0x03;
    "scroll" => KeyGroup::Indicators, 0x04;
    "num" => KeyGroup::Indicators, 0x05;
    "next" => KeyGroup::Multimedia, 0xb5;
    "prev" => KeyGroup::Multimedia, 0xb6;
    "stop" => KeyGroup::Multimedia, 0xb7;
    "play" => KeyGroup::Multimedia, 0xcd;
    "mute" => KeyGroup::Multimedia, 0xe2;
    "a" => KeyGroup::Keys, 0x04;
    "b" => KeyGroup::Keys, 0x05;
    "c" => KeyGroup::Keys, 0x06;
    "d" => KeyGroup::Keys, 0x07;
    "e" => KeyGroup::Keys, 0x08;
    "f" => KeyGroup::Keys, 0x09;
    "g" => KeyGroup::Keys, 0x0a;
    "h" => KeyGroup::Keys, 0x0b;
    "i" => KeyGroup::Keys, 0x0c;
    "j" => KeyGroup::Keys, 0x0d;
    "k" => KeyGroup::Keys, 0x0e;
    "l" => KeyGroup::Keys, 0x0f;
    "m" => KeyGroup::Keys, 0x10;
    "n" => KeyGroup::Keys, 0x11;
    "o" => KeyGroup::Keys, 0x12;
    "p" => KeyGroup::Keys, 0x13;
    "q" => KeyGroup::Keys, 0x14;
    "r" => KeyGroup::Keys, 0x15;
    "s" => KeyGroup::Keys, 0x16;
    "t" => KeyGroup::Keys, 0x17;
    "u" => KeyGroup::Keys, 0x18;
    "v" => KeyGroup::Keys, 0x19;
    "w" => KeyGroup::Keys, 0x1a;
    "x" => KeyGroup::Keys, 0x1b;
    "y" => KeyGroup::Keys, 0x1c;
    "z" => KeyGroup::Keys, 0x1d;
    "1" => KeyGroup::Keys, 0x1e;
    "2" => KeyGroup::Keys, 0x1f;
    "3" => KeyGroup::Keys, 0x20;
    "4" => KeyGroup::Keys, 0x21;
    "5" => KeyGroup::Keys, 0x22;
    "6" => KeyGroup::Keys, 0x23;
    "7" => KeyGroup::Keys, 0x24;
    "8" => KeyGroup::Keys, 0x25;
    "9" => KeyGroup::Keys, 0x26;
    "0" => KeyGroup::Keys, 0x27;
    "n1" => KeyGroup::Keys, 0x1e;
    "n2" => KeyGroup::Keys, 0x1f;
    "n3" => KeyGroup::Keys, 0x20;
    "n4" => KeyGroup::Keys, 0x21;
    "n5" => KeyGroup::Keys, 0x22;
    "n6" => KeyGroup::Keys, 0x23;
    "n7" => KeyGroup::Keys, 0x24;
    "n8" => KeyGroup::Keys, 0x25;
    "n9" => KeyGroup::Keys, 0x26;
    "n0" => KeyGroup::Keys, 0x27;
    "enter" => KeyGroup::Keys, 0x28;
    "esc" => KeyGroup::Keys, 0x29;
    "backspace" => KeyGroup::Keys, 0x2a;
    "tab" => KeyGroup::Keys, 0x2b;
    "space" => KeyGroup::Keys, 0x2c;
    "minus" => KeyGroup::Keys, 0x2d;
    "equal" => KeyGroup::Keys, 0x2e;
    "open_bracket" => KeyGroup::Keys, 0x2f;
    "close_bracket" => KeyGroup::Keys, 0x30;
    "backslash" => KeyGroup::Keys, 0x31;
    "dollar" => KeyGroup::Keys, 0x32;
    "semicolon" => KeyGroup::Keys, 0x33;
    "quote" => KeyGroup::Keys, 0x34;
    "tilde" => KeyGroup::Keys, 0x35;
    "comma" => KeyGroup::Keys, 0x36;
    "period" => KeyGroup::Keys, 0x37;
    "slash" => KeyGroup::Keys, 0x38;
    "caps_lock" => KeyGroup::Keys, 0x39;
    "f1" => KeyGroup::Keys, 0x3a;
    "f2" => KeyGroup::Keys, 0x3b;
    "f3" => KeyGroup::Keys, 0x3c;
    "f4" => KeyGroup::Keys, 0x3d;
    "f5" => KeyGroup::Keys, 0x3e;
    "f6" => KeyGroup::Keys, 0x3f;
    "f7" => KeyGroup::Keys, 0x40;
    "f8" => KeyGroup::Keys, 0x41;
    "f9" => KeyGroup::Keys, 0x42;
    "f10" => KeyGroup::Keys, 0x43;
    "f11" => KeyGroup::Keys, 0x44;
    "f12" => KeyGroup::Keys, 0x45;
    "print_screen" => KeyGroup::Keys, 0x46;
    "scroll_lock" => KeyGroup::Keys, 0x47;
    "pause_break" => KeyGroup::Keys, 0x48;
    "insert" => KeyGroup::Keys, 0x49;
    "home" => KeyGroup::Keys, 0x4a;
    "page_up" => KeyGroup::Keys, 0x4b;
    "del" => KeyGroup::Keys, 0x4c;
    "delete" => KeyGroup::Keys, 0x4c;
    "end" => KeyGroup::Keys, 0x4d;
    "page_down" => KeyGroup::Keys, 0x4e;
    "arrow_right" => KeyGroup::Keys, 0x4f;
    "right" => KeyGroup::Keys, 0x4f;
    "arrow_left" => KeyGroup::Keys, 0x50;
    "left" => KeyGroup::Keys, 0x50;
    "arrow_bottom" => KeyGroup::Keys, 0x51;
    "down" => KeyGroup::Keys, 0x51;
    "arrow_top" => KeyGroup::Keys, 0x52;
    "up" => KeyGroup::Keys, 0x52;
    "num_lock" => KeyGroup::Keys, 0x53;
    "num_slash" => KeyGroup::Keys, 0x54;
    "num_asterisk" => KeyGroup::Keys, 0x55;
    "num_minus" => KeyGroup::Keys, 0x56;
    "num_plus" => KeyGroup::Keys, 0x57;
    "num_enter" => KeyGroup::Keys, 0x58;
    "num_1" => KeyGroup::Keys, 0x59;
    "num_2" => KeyGroup::Keys, 0x5a;
    "num_3" => KeyGroup::Keys, 0x5b;
    "num_4" => KeyGroup::Keys, 0x5c;
    "num_5" => KeyGroup::Keys, 0x5d;
    "num_6" => KeyGroup::Keys, 0x5e;
    "num_7" => KeyGroup::Keys, 0x5f;
    "num_8" => KeyGroup::Keys, 0x60;
    "num_9" => KeyGroup::Keys, 0x61;
    "num_0" => KeyGroup::Keys, 0x62;
    "num_dot" => KeyGroup::Keys, 0x63;
    "intl_backslash" => KeyGroup::Keys, 0x64;
    "menu" => KeyGroup::Keys, 0x65;
    "ctrl_left" => KeyGroup::Keys, 0xe0;
    "shift_left" => KeyGroup::Keys, 0xe1;
    "alt_left" => KeyGroup::Keys, 0xe2;
    "win_left" => KeyGroup::Keys, 0xe3;
    "ctrl_right" => KeyGroup::Keys, 0xe4;
    "shift_right" => KeyGroup::Keys, 0xe5;
    "alt_right" => KeyGroup::Keys, 0xe6;
    "win_right" => KeyGroup::Keys, 0xe7;
};
