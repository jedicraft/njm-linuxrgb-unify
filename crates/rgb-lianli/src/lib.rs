//! Client for lianli-daemon native IPC (Galahad II RGB and LCD).

pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use backend::LianLiBackend;
pub use client::LianLiClient;
pub use error::{LianLiError, Result};
pub use backend::lcd_ipc_device_id;
pub use protocol::{DaemonInfo, IpcRequest, IpcResponse, DEFAULT_SYSTEM_SOCKET};
