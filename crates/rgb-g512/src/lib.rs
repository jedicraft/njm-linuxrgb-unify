//! Direct Logitech G512/G513 HID lighting backend.

pub mod backend;
pub mod conflict;
pub mod error;
pub mod frame;
pub mod keys;
pub mod layout;
pub mod protocol;
pub mod reactive;
pub mod transport;

pub use backend::{set_reactive_owns_hid, G512Backend, OptionalG512Backend};
pub use conflict::conflict_warning;
pub use error::{G512Error, Result};
pub use frame::{delta_report_count, FrameWriter, WritePacer, MAX_REACTIVE_WRITES_PER_SEC};
pub use keys::{lookup_key, KeyAddr, KeyGroup, PID_G512, PID_G513, VID};
pub use layout::{
    addr_from_hid_usage, addr_from_linux_key, all_defs, builtin_groups, def_by_name, hid_usage_for,
    linux_key_for, merged_groups, writable_addrs, KeyDef,
};
pub use protocol::{
    commit_packet, encode_all_keys, encode_key_colors, native_effect_packet, EffectPart,
    NativeEffect,
};
pub use reactive::{base_from_effect, ReactiveConfig, ReactiveKind, ReactiveRenderer};
pub use transport::{
    descriptor_has_led_reports, find_keyboards, find_keyboards_in, resolve_device_dir,
    HidTransport, HidrawTransport, RecordingTransport,
};
