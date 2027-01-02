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
        let config: Self = toml::from_str(&raw)?;
        if !crate::http::is_loopback_host(&config.host) {
            return Err(crate::error::CoolerControlError::msg(format!(
                "CoolerControl host must be loopback, got {}",
                config.host
            )));
        }
        Ok(config)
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
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        Ok(())
    }

    pub fn friendly_name(&self, device_uid: &str, channel: &str) -> Option<&str> {
        self.channel_names
            .get(&channel_key(device_uid, channel))
            .map(String::as_str)
    }

    /// User name from cooling.toml, otherwise the board default for this header.
    pub fn resolved_name(
        &self,
        device_uid: &str,
        device_name: &str,
        channel: &str,
        fallback: Option<&str>,
    ) -> String {
        if let Some(name) = self.friendly_name(device_uid, channel) {
            return name.to_string();
        }
        if let Some(header) = crate::board::header_default(device_uid, device_name, channel) {
            return header.name.to_string();
        }
        fallback
            .map(str::to_string)
            .unwrap_or_else(|| channel.to_string())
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
        self.is_pump_on(device_uid, device_uid, channel)
    }

    pub fn is_pump_on(&self, device_uid: &str, device_name: &str, channel: &str) -> bool {
        if let Some(pump) = self
            .channel_pumps
            .get(&channel_key(device_uid, channel))
            .copied()
        {
            return pump;
        }
        crate::board::header_default(device_uid, device_name, channel)
            .map(|header| header.pump)
            .unwrap_or(false)
    }

    pub fn locked_automatic(&self, device_uid: &str, device_name: &str, channel: &str) -> bool {
        crate::board::header_default(device_uid, device_name, channel)
            .map(|header| header.locked_automatic)
            .unwrap_or(false)
    }

    pub fn set_pump(&mut self, device_uid: &str, channel: &str, pump: bool) {
        self.channel_pumps
            .insert(channel_key(device_uid, channel), pump);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());

    #[test]
    fn user_cooling_toml_overrides_board_defaults() {
        let _guard = ENV.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("board_vendor"), "ASUSTeK COMPUTER INC.\n").unwrap();
        std::fs::write(
            dir.path().join("board_name"),
            "ROG MAXIMUS Z790 DARK HERO\n",
        )
        .unwrap();
        std::env::set_var("RGB_MASTER_DMI_DIR", dir.path());
        let mut config = CoolingConfig::default();
        assert_eq!(
            config.resolved_name("nct6798", "nct6798", "fan2", Some("fan2")),
            "CPU Fan"
        );
        assert!(config.is_pump_on("nct6798", "nct6798", "fan7"));
        config.set_friendly_name("nct6798", "fan2", "Radiator intake");
        config.set_pump("nct6798", "fan7", false);
        assert_eq!(
            config.resolved_name("nct6798", "nct6798", "fan2", Some("fan2")),
            "Radiator intake"
        );
        assert!(!config.is_pump_on("nct6798", "nct6798", "fan7"));
        std::env::remove_var("RGB_MASTER_DMI_DIR");
    }
}
