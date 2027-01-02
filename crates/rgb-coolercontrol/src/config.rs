use crate::error::Result;
use crate::protocol::{channel_key, DEFAULT_HOST, DEFAULT_PORT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoolingConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Friendly names keyed by `{device_uid}/{channel}`.
    #[serde(default)]
    pub channel_names: BTreeMap<String, String>,
    /// rgb-master Graph profile UIDs keyed by `{device_uid}/{channel}`.
    #[serde(default)]
    pub channel_profiles: BTreeMap<String, String>,
    /// Channels the user marked as the pump, keyed by `{device_uid}/{channel}`.
    #[serde(default)]
    pub channel_pumps: BTreeMap<String, bool>,
}

fn default_host() -> String {
    DEFAULT_HOST.into()
}
fn default_port() -> u16 {
    DEFAULT_PORT
}

impl Default for CoolingConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            channel_names: BTreeMap::new(),
            channel_profiles: BTreeMap::new(),
            channel_pumps: BTreeMap::new(),
        }
    }
}

impl CoolingConfig {
    pub fn path() -> PathBuf {
        config_dir().join("cooling.toml")
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(toml::from_str(&raw)?)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)
            .map_err(|err| crate::error::CoolerControlError::msg(err.to_string()))?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(encoded.as_bytes())?;
        Ok(())
    }

    pub fn friendly_name(&self, device_uid: &str, channel: &str) -> Option<&str> {
        self.channel_names
            .get(&channel_key(device_uid, channel))
            .map(String::as_str)
    }

    pub fn set_friendly_name(&mut self, device_uid: &str, channel: &str, name: &str) {
        let key = channel_key(device_uid, channel);
        let trimmed = name.trim();
        if trimmed.is_empty() {
            self.channel_names.remove(&key);
        } else {
            self.channel_names.insert(key, trimmed.to_string());
        }
    }

    pub fn profile_uid(&self, device_uid: &str, channel: &str) -> Option<&str> {
        self.channel_profiles
            .get(&channel_key(device_uid, channel))
            .map(String::as_str)
    }

    pub fn set_profile_uid(&mut self, device_uid: &str, channel: &str, uid: &str) {
        self.channel_profiles
            .insert(channel_key(device_uid, channel), uid.to_string());
    }

    pub fn is_pump(&self, device_uid: &str, channel: &str) -> bool {
        self.channel_pumps
            .get(&channel_key(device_uid, channel))
            .copied()
            .unwrap_or(false)
    }

    pub fn set_pump(&mut self, device_uid: &str, channel: &str, pump: bool) {
        let key = channel_key(device_uid, channel);
        if pump {
            self.channel_pumps.insert(key, true);
        } else {
            self.channel_pumps.remove(&key);
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(explicit) = std::env::var_os("RGB_MASTER_CONFIG_DIR") {
        return PathBuf::from(explicit);
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("rgb-master");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("rgb-master");
    }
    PathBuf::from("rgb-master")
}
