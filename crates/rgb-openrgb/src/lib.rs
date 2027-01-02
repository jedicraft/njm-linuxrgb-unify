//! Pure-Rust OpenRGB SDK client and LightingBackend.

pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use backend::{set_verify_writes, snapshot_live, OpenRgbBackend};
pub use client::OpenRgbClient;
pub use error::{OpenRgbError, Result};
pub use protocol::{
    encode_controller_data, parse_controller_data, sample_mode, OpenRgbController, OpenRgbMode,
    OpenRgbZone, Packet, CLIENT_PROTOCOL, MODE_COLORS_MODE_SPECIFIC, MODE_COLORS_PER_LED,
    MODE_FLAG_HAS_BRIGHTNESS, MODE_FLAG_HAS_MODE_SPECIFIC_COLOR, MODE_FLAG_HAS_PER_LED_COLOR,
    MAX_CONTROLLERS, MAX_PACKET_BYTES, PKT_REQUEST_CONTROLLER_DATA, PKT_SET_CUSTOM_MODE,
    PKT_UPDATE_LEDS, PKT_UPDATE_MODE, PKT_UPDATE_ZONE_LEDS,
};
