//! Unified Linux RGB domain model, profile store, ownership table, and engine.

pub mod backend;
pub mod color;
pub mod device;
pub mod effect;
pub mod engine;
pub mod error;
pub mod import_lianli;
pub mod import_openrgb;
pub mod ipc;
pub mod ownership;
pub mod profile;
pub mod store;

pub use backend::{BackendAvailability, LcdControl, LightingBackend};
pub use color::Rgb;
pub use device::{BackendKind, DeviceId, DeviceMatch, DiscoveredDevice, ZoneInfo};
pub use effect::{DeviceSetting, Effect, KeyboardLayout, LcdSetting, ZoneSetting};
pub use engine::{ApplyReport, DeviceApplyResult, Engine};
pub use error::{CoreError, Result};
pub use ipc::{
    resolve_socket_path, scale_color, BackendStatus, DaemonRequest, DaemonResponse, DaemonStatus,
    ModesPayload, ProfilesPayload, UiState, DEFAULT_SOCKET_PATH, MAX_IPC_LINE_BYTES,
};
pub use ownership::OwnershipTable;
pub use profile::Profile;
pub use store::{load_profile_file, sanitize_profile_name, save_profile_file, ProfileStore};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
