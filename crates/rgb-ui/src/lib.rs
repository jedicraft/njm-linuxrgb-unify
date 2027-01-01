//! Control-socket client and view-model for the rgb-master tray and window.

pub mod client;
pub mod cooling;
pub mod instance;
pub mod lifecycle;
pub mod model;
pub mod worker;

pub use client::Client;
pub use cooling::{draw_cooling, CoolingView, CoolingWorker};
pub use instance::{
    tray_instance_running, try_acquire_tray_lock, try_acquire_window_lock, window_instance_running,
    ExclusiveLock,
};
pub use lifecycle::{
    should_spawn_window_child, tray_process_creates_window, window_process_creates_tray,
};
pub use model::{DeviceView, UiModel};
pub use worker::UiWorker;
