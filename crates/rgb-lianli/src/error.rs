use thiserror::Error;

#[derive(Debug, Error)]
pub enum LianLiError {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("daemon error: {0}")]
    Daemon(String),
    #[error("core error: {0}")]
    Core(#[from] rgb_core::CoreError),
}

impl LianLiError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

pub type Result<T> = std::result::Result<T, LianLiError>;
