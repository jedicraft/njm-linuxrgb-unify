//! Client for lianli-daemon native IPC (Galahad II RGB and LCD).

pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use backend::lcd_ipc_device_id;
pub use backend::{set_persist_writes, LianLiBackend};
pub use client::LianLiClient;
pub use error::{LianLiError, Result};
pub use protocol::{DaemonInfo, IpcRequest, IpcResponse, DEFAULT_SYSTEM_SOCKET};
