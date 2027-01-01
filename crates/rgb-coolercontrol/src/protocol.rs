use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Documented CoolerControl admin username. It is part of the public API.
pub const ADMIN_USERNAME: &str = "CCAdmin";
/// Documented default password, shown as a hint during first-run setup.
pub const DEFAULT_PASSWORD_HINT: &str = "coolAdmin";
pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 11987;
pub const TOKEN_LABEL: &str = "rgb-master";
pub const PROFILE_NAME_PREFIX: &str = "rgb-master:";
pub const UNMANAGED_PROFILE_UID: &str = "0";
pub const SESSION_COOKIE: &str = "cc";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Handshake {
    pub shake: bool,
    #[serde(default)]
    pub safe_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicesResponse {
    pub devices: Vec<DeviceDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceDto {
    pub uid: String,
    pub name: String,
    #[serde(default)]
    pub system_name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    #[serde(default)]
    pub type_index: u8,
    pub info: DeviceInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    #[serde(default)]
    pub channels: BTreeMap<String, ChannelInfo>,
    #[serde(default)]
    pub temps: BTreeMap<String, TempInfo>,
    #[serde(default)]
    pub temp_min: u8,
    #[serde(default = "default_temp_max")]
    pub temp_max: u8,
    #[serde(default)]
    pub profile_min_length: u8,
    #[serde(default = "default_profile_max")]
    pub profile_max_length: u8,
}

fn default_temp_max() -> u8 {
    100
}
fn default_profile_max() -> u8 {
    21
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelInfo {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub speed_options: Option<SpeedOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedOptions {
    #[serde(default)]
    pub fixed_enabled: bool,
    #[serde(default)]
    pub min_duty: u8,
    #[serde(default = "default_max_duty")]
    pub max_duty: u8,
}

fn default_max_duty() -> u8 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempInfo {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub number: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub devices: Vec<DeviceStatusDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceStatusDto {
    pub uid: String,
    #[serde(default)]
    pub status_history: Vec<StatusSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSample {
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub temps: Vec<TempStatus>,
    #[serde(default)]
    pub channels: Vec<ChannelStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempStatus {
    pub name: String,
    pub temp: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelStatus {
    pub name: String,
    #[serde(default)]
    pub rpm: Option<u32>,
    #[serde(default)]
    pub duty: Option<f64>,
    #[serde(default)]
    pub pwm_mode: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsResponse {
    #[serde(default)]
    pub settings: Vec<ChannelSetting>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelSetting {
    pub channel_name: String,
    #[serde(default)]
    pub speed_fixed: Option<u8>,
    #[serde(default)]
    pub profile_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingManualRequest {
    pub speed_fixed: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingProfileUid {
    pub profile_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilesDto {
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub uid: String,
    pub name: String,
    #[serde(default = "default_function_uid")]
    pub function_uid: String,
    pub p_type: String,
    #[serde(default)]
    pub speed_fixed: Option<u8>,
    #[serde(default)]
    pub speed_profile: Option<Vec<(f64, u8)>>,
    #[serde(default)]
    pub temp_source: Option<TempSource>,
    #[serde(default)]
    pub temp_min: Option<f64>,
    #[serde(default)]
    pub temp_max: Option<f64>,
}

fn default_function_uid() -> String {
    "0".into()
}

impl Profile {
    pub fn is_rgb_master(&self) -> bool {
        self.name.starts_with(PROFILE_NAME_PREFIX)
    }

    pub fn graph(
        uid: impl Into<String>,
        name: impl Into<String>,
        function_uid: impl Into<String>,
        temp_source: TempSource,
        points: Vec<(f64, u8)>,
    ) -> Self {
        Self {
            uid: uid.into(),
            name: name.into(),
            function_uid: function_uid.into(),
            p_type: "Graph".into(),
            speed_fixed: None,
            speed_profile: Some(points),
            temp_source: Some(temp_source),
            temp_min: None,
            temp_max: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TempSource {
    pub device_uid: String,
    pub temp_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionsDto {
    #[serde(default)]
    pub functions: Vec<FunctionDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionDto {
    pub uid: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTokenRequest {
    pub label: String,
    pub write_access: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTokenResponse {
    pub id: String,
    pub label: String,
    pub token: String,
    #[serde(default)]
    pub write_access: bool,
}

pub fn rgb_master_profile_name(device_uid: &str, channel: &str) -> String {
    let short_uid: String = device_uid.chars().take(8).collect();
    let mut name = format!("{PROFILE_NAME_PREFIX}{short_uid}:{channel}");
    if name.len() > 50 {
        name.truncate(50);
    }
    name
}

pub fn channel_key(device_uid: &str, channel: &str) -> String {
    format!("{device_uid}/{channel}")
}
