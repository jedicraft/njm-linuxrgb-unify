//! CoolerControl REST client written from the public 5.2.1 OpenAPI document.
//!
//! rgb-master never writes hwmon PWM or lian-li-linux fan/pump fields. CoolerControl
//! remains the only process that drives fan hardware.

pub mod client;
pub mod config;
pub mod error;
pub mod http;
pub mod protocol;
pub mod session;
pub mod token_store;

pub use client::CoolerControlClient;
pub use config::{config_dir, CoolingConfig};
pub use error::{CoolerControlError, Result};
pub use protocol::{
    rgb_master_profile_name, ChannelSetting, DeviceDto, Handshake, Profile, TempSource,
    DEFAULT_HOST, DEFAULT_PASSWORD_HINT, DEFAULT_PORT, PROFILE_NAME_PREFIX, TOKEN_LABEL,
    UNMANAGED_PROFILE_UID,
};
pub use session::{
    ChannelLive, ChannelMode, CoolingSession, CoolingSnapshot, SessionPhase, TempLive,
};
pub use token_store::{clear_token, load_token, store_token, token_file_path, TokenSource};
