use thiserror::Error;

#[derive(Debug, Error)]
pub enum OpenRgbError {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("core error: {0}")]
    Core(#[from] rgb_core::CoreError),
}

impl OpenRgbError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

pub type Result<T> = std::result::Result<T, OpenRgbError>;
