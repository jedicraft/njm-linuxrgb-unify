use thiserror::Error;

/// Errors produced by the unified lighting core.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML deserialize error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("TOML serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("device {0} is not owned by any registered backend")]
    UnownedDevice(String),
    #[error("backend {backend} failed for device {device}: {message}")]
    Backend {
        backend: String,
        device: String,
        message: String,
    },
    #[error("profile not found: {0}")]
    ProfileNotFound(String),
    #[error("invalid color: {0}")]
    InvalidColor(String),
    #[error("invalid profile: {0}")]
    InvalidProfile(String),
}

impl CoreError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
