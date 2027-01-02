//! Client for lianli-daemon native IPC (Galahad II RGB and LCD).

pub mod aio;
pub mod backend;
pub mod client;
pub mod error;
pub mod protocol;

pub use aio::{
    apply_aio_patch, check_lcd_media, import_lcd_media, migrate_staged_media, preview_lcd_template,
    pump_floor_percent, read_aio_snapshot, resolve_lianli_socket, retry_lcd_media, AioPatch,
    AioSnapshot, MediaAccess, SpeedWrite,
};
pub use backend::lcd_ipc_device_id;
pub use backend::{set_persist_writes, LianLiBackend};
pub use client::LianLiClient;
pub use error::{LianLiError, Result};
pub use protocol::{DaemonInfo, IpcRequest, IpcResponse, DEFAULT_SYSTEM_SOCKET};
