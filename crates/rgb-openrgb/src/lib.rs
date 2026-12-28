//! Pure-Rust OpenRGB SDK client and LightingBackend.

pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use backend::{snapshot_live, OpenRgbBackend};
pub use client::OpenRgbClient;
pub use error::{OpenRgbError, Result};
pub use protocol::{
    encode_controller_data, parse_controller_data, sample_mode, OpenRgbController, OpenRgbMode,
    OpenRgbZone, Packet, CLIENT_PROTOCOL,
};
