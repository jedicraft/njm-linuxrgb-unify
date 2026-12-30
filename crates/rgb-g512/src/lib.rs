//! Direct Logitech G512/G513 HID lighting backend.

pub mod backend;
pub mod error;
pub mod keys;
pub mod protocol;
pub mod transport;

pub use backend::{G512Backend, OptionalG512Backend};
pub use error::{G512Error, Result};
pub use keys::{lookup_key, KeyAddr, KeyGroup, PID_G512, PID_G513, VID};
pub use protocol::{
    commit_packet, encode_all_keys, encode_key_colors, native_effect_packet, EffectPart,
    NativeEffect,
};
pub use transport::{
    descriptor_has_led_reports, find_keyboards, find_keyboards_in, resolve_device_dir, HidTransport,
    HidrawTransport, RecordingTransport,
};
