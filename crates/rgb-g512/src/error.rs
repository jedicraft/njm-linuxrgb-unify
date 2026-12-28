use thiserror::Error;

#[derive(Debug, Error)]
pub enum G512Error {
    #[error("{0}")]
    Message(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown key name: {0}")]
    UnknownKey(String),
    #[error("core error: {0}")]
    Core(#[from] rgb_core::CoreError),
}

impl G512Error {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
}

pub type Result<T> = std::result::Result<T, G512Error>;
