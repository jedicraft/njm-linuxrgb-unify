use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_socket")]
    pub socket_path: PathBuf,
    #[serde(default = "default_profile_dir")]
    pub profile_dir: PathBuf,
    #[serde(default = "default_profile")]
    pub default_profile: String,
    #[serde(default = "default_openrgb_host")]
    pub openrgb_host: String,
    #[serde(default = "default_openrgb_port")]
    pub openrgb_port: u16,
    #[serde(default = "default_true")]
    pub manage_openrgb: bool,
    /// Optional explicit OpenRGB executable. Auto-discovered when unset.
    #[serde(default)]
    pub openrgb_bin: Option<PathBuf>,
    /// Optional explicit OpenRGB AppImage. Auto-discovered when unset.
    #[serde(default)]
    pub openrgb_appimage: Option<PathBuf>,
    #[serde(default = "default_lianli_socket")]
    pub lianli_socket: PathBuf,
    #[serde(default = "default_lianli_config")]
    pub lianli_config: PathBuf,
    #[serde(default = "default_true")]
    pub lianli_openrgb_fallback: bool,
    #[serde(default = "default_lianli_openrgb_port")]
    pub lianli_openrgb_port: u16,
    #[serde(default = "default_retry_secs")]
    pub startup_retry_secs: u64,
}

fn default_socket() -> PathBuf {
    PathBuf::from(rgb_core::DEFAULT_SOCKET_PATH)
}
fn default_profile_dir() -> PathBuf {
    PathBuf::from("/etc/rgb-master/profiles")
}
fn default_profile() -> String {
    "default".into()
}
fn default_openrgb_host() -> String {
    "127.0.0.1".into()
}
fn default_openrgb_port() -> u16 {
    6742
}
fn default_lianli_socket() -> PathBuf {
    PathBuf::from("/run/lianli/lianli-daemon.sock")
}
fn default_lianli_config() -> PathBuf {
    PathBuf::from("/var/lib/lianli/config.json")
}
fn default_lianli_openrgb_port() -> u16 {
    6743
}
fn default_retry_secs() -> u64 {
    60
}
fn default_true() -> bool {
    true
}

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .map(|addr| addr.is_loopback())
        .unwrap_or(false)
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: default_socket(),
            profile_dir: default_profile_dir(),
            default_profile: default_profile(),
            openrgb_host: default_openrgb_host(),
            openrgb_port: default_openrgb_port(),
            manage_openrgb: true,
            openrgb_bin: None,
            openrgb_appimage: None,
            lianli_socket: default_lianli_socket(),
            lianli_config: default_lianli_config(),
            lianli_openrgb_fallback: true,
            lianli_openrgb_port: default_lianli_openrgb_port(),
            startup_retry_secs: default_retry_secs(),
        }
    }
}

impl DaemonConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let config: Self = toml::from_str(&raw)?;
        if !is_loopback_host(&config.openrgb_host) {
            anyhow::bail!(
                "OpenRGB host must be loopback, got {}",
                config.openrgb_host
            );
        }
        Ok(config)
    }
}
