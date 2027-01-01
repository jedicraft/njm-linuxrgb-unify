use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoolerControlError {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("CoolerControl is not reachable: {0}")]
    Unreachable(String),
    #[error(
        "CoolerControl rejected the password (HTTP 401). Use the same password as the CoolerControl web UI. If the password is forgotten, `sudo coolercontrold --reset-password` restores the default, which then has to be changed once in the CoolerControl web UI."
    )]
    Unauthorized,
    #[error(
        "CoolerControl still requires its default password to be changed (HTTP {status}). Open the CoolerControl web UI at {ui_url} and change the password once, then return here and enter the new password."
    )]
    PasswordChangeRequired { status: u16, ui_url: String },
    #[error("CoolerControl refused the request: {0}")]
    Forbidden(String),
    #[error("CoolerControl HTTP {status}: {body}")]
    Http { status: u16, body: String },
}

impl CoolerControlError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }
}

pub type Result<T> = std::result::Result<T, CoolerControlError>;
