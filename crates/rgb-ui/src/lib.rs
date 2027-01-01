//! Control-socket client and view-model for the rgb-master tray and window.

pub mod client;
pub mod model;
pub mod worker;

pub use client::Client;
pub use model::{DeviceView, UiModel};
pub use worker::UiWorker;
