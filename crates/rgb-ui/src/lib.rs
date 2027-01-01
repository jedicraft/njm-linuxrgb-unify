//! Control-socket client and view-model for the rgb-master tray and window.

pub mod client;
pub mod lifecycle;
pub mod model;
pub mod worker;

pub use client::Client;
pub use lifecycle::{action_for_window_close, create_window_at_startup, CloseAction};
pub use model::{DeviceView, UiModel};
pub use worker::UiWorker;
