//! Control-socket client and view-model for the rgb-master tray and window.

pub mod client;
pub mod cooling;
pub mod dashboard;
pub mod demo;
pub mod ime;
pub mod instance;
pub mod lifecycle;
pub mod lighting;
pub mod lianli;
pub mod model;
pub mod temperatures;
pub mod theme;
pub mod widgets;
pub mod window_ipc;
pub mod worker;

pub use client::Client;
pub use cooling::{
    channel_key, draw_cooling, featured_temps, is_pump, key_temp, live_mode, pump_needs_warning,
    CoolingView, CoolingWorker, FeaturedTemp, ModeDraft,
};
pub use dashboard::draw_dashboard;
pub use demo::{demo_cooling_snapshot, demo_ui_state};
pub use ime::{keep_ime_disabled_on_wayland, prepare_wayland_text_input, promote_ime_commits};
pub use instance::{
    tray_instance_running, try_acquire_tray_lock, try_acquire_window_lock, window_instance_running,
    ExclusiveLock,
};
pub use lifecycle::{
    should_spawn_window_child, tray_process_creates_window, window_process_creates_tray,
};
pub use lighting::{draw_lighting, LightingUi};
pub use lianli::{
    apply_media_draft, demo_aio_snapshot, draw_lianli, media_type_from_path, refresh_lianli_view,
    LianLiView, LianLiWorker,
};
pub use model::{DeviceView, UiModel};
pub use temperatures::draw_temperatures;
pub use window_ipc::{
    decide_existing_window, inspect_window_holder, raise_running_window, raise_running_window_tab,
    replace_window_holder, request_tray_open, request_tray_open_tab, ControlServer,
    ExistingWindowDecision, RaiseRequest,
};
pub use worker::UiWorker;
