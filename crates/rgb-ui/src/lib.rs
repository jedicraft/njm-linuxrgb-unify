//! Control-socket client and view-model for the rgb-master tray and window.

pub mod client;
pub mod cooling;
pub mod ime;
pub mod instance;
pub mod lifecycle;
pub mod model;
pub mod window_ipc;
pub mod worker;

pub use client::Client;
pub use cooling::{draw_cooling, CoolingView, CoolingWorker};
pub use ime::{keep_ime_disabled_on_wayland, prepare_wayland_text_input, promote_ime_commits};
pub use instance::{
    tray_instance_running, try_acquire_tray_lock, try_acquire_window_lock, window_instance_running,
    ExclusiveLock,
};
pub use lifecycle::{
    should_spawn_window_child, tray_process_creates_window, window_process_creates_tray,
};
pub use model::{DeviceView, UiModel};
pub use window_ipc::{
    decide_existing_window, inspect_window_holder, raise_running_window, replace_window_holder,
    raise_running_window_tab, request_tray_open, request_tray_open_tab, ControlServer,
    ExistingWindowDecision, RaiseRequest,
};
pub use worker::UiWorker;
