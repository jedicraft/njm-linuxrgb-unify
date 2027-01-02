//! CoolerControl REST client written from the public 5.2.1 OpenAPI document.
//!
//! rgb-master never writes hwmon PWM or lian-li-linux fan/pump fields. CoolerControl
//! remains the only process that drives fan hardware.

pub mod board;
pub mod client;
pub mod config;
pub mod error;
pub mod http;
pub mod identify;
pub mod protocol;
pub mod session;
pub mod token_store;

pub use board::{header_default, header_default_for, read_board_identity, HeaderDefault};
pub use client::CoolerControlClient;
pub use http::is_loopback_host;
pub use config::{config_dir, CoolingConfig};
pub use error::{CoolerControlError, Result};
pub use protocol::{
    rgb_master_profile_name, ChannelSetting, DeviceDto, Handshake, Profile, TempSource,
    DEFAULT_HOST, DEFAULT_PORT, PROFILE_NAME_PREFIX, TOKEN_LABEL,
    UNMANAGED_PROFILE_UID,
};
pub use identify::{
    run_identify, ChannelControl, IdentifyGuard, SavedSetting, IDENTIFY_DUTY, IDENTIFY_HOLD,
};
pub use session::{
    ChannelLive, ChannelMode, CoolingSession, CoolingSnapshot, SessionPhase, TempLive,
};
pub use token_store::{clear_token, load_token, store_token, token_file_path, TokenSource};
