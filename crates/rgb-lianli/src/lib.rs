//! Client for lianli-daemon native IPC and optional OpenRGB SDK fallback.

pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use backend::LianLiBackend;
pub use client::LianLiClient;
pub use error::{LianLiError, Result};
pub use protocol::{DaemonInfo, IpcRequest, IpcResponse, DEFAULT_SYSTEM_SOCKET};
