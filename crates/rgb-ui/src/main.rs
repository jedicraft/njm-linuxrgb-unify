mod app;
mod icon;
mod tray;

use app::MasterApp;
use clap::Parser;
use eframe::egui;
use rgb_core::ipc::resolve_socket_path;
use rgb_ui::{
    inspect_window_holder, raise_running_window_tab, replace_window_holder, request_tray_open_tab,
    tray_instance_running, try_acquire_tray_lock, try_acquire_window_lock, window_instance_running,
    Client, ControlServer, ExistingWindowDecision, RaiseRequest,
};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tray::{spawn_tray, TrayFlags};

/// Wayland app_id / X11 WM_CLASS. Must match `rgb-master.desktop`.
const APP_ID: &str = "rgb-master";
static STOP_TRAY: AtomicBool = AtomicBool::new(false);

#[derive(Parser, Debug)]
#[command(
    name = "rgb-master-ui",
    about = "Tray and control window for rgb-masterd"
)]
struct Args {
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Open the control window immediately.
    #[arg(long, default_value_t = false)]
    window: bool,
    /// Write a screenshot of the control window and exit.
    #[arg(long)]
    screenshot_window: Option<PathBuf>,
    /// Write a screenshot of the tray menu preview and exit.
    #[arg(long)]
    screenshot_menu: Option<PathBuf>,
    /// Open the Cooling tab.
    #[arg(long, default_value_t = false)]
    cooling: bool,
    /// Screenshot view: dashboard, lighting, device, cooling, curve, temperatures, or lianli.
    #[arg(long)]
    screenshot_view: Option<String>,
    /// Screenshot window size as WIDTHxHEIGHT, for example 1024x740.
    #[arg(long)]
    screenshot_size: Option<String>,
    /// Load fixture lighting and cooling data. Used for layout checks.
    #[arg(long, default_value_t = false, hide = true)]
    demo: bool,
    /// Internal: this `--window` was spawned by the tray and must not delegate back.
    #[arg(long, default_value_t = false, hide = true)]
    from_tray: bool,
    /// Render this many frames, then exit. Used by the headless smoke test.
    #[arg(long, hide = true)]
    smoke_frames: Option<u32>,
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let args = Args::parse();
    let socket = args.socket.clone().unwrap_or_else(resolve_socket_path);
    let screenshot = args.screenshot_window.is_some() || args.screenshot_menu.is_some();

    tracing::info!(
        backend = "wgpu",
        app_id = APP_ID,
        window = args.window,
        screenshot,
        "rgb-master-ui starting"
    );

    if screenshot {
        let client = Client::new(socket);
        return run_window(
            client,
            WindowLaunch {
                screenshot_window: args.screenshot_window,
                screenshot_menu: args.screenshot_menu,
                cooling: args.cooling,
                raise: RaiseRequest::new(),
                screenshot_view: args.screenshot_view,
                screenshot_size: args.screenshot_size,
                smoke_frames: args.smoke_frames,
            },
        );
    }

    if args.window {
        if args.demo {
            return run_window(
                Client::new(socket),
                WindowLaunch {
                    screenshot_window: None,
                    screenshot_menu: None,
                    cooling: args.cooling,
                    raise: RaiseRequest::new(),
                    screenshot_view: args.screenshot_view.or_else(|| {
                        Some(if args.cooling {
                            "cooling".into()
                        } else {
                            "dashboard".into()
                        })
                    }),
                    screenshot_size: args.screenshot_size,
                    smoke_frames: args.smoke_frames,
                },
            );
        }
        if args.from_tray {
            return run_window_process(socket, args.cooling, args.smoke_frames);
        }
        return run_window_or_delegate(socket, args.cooling, args.smoke_frames);
    }

    run_tray_process(socket, args.socket)
}

fn run_window_or_delegate(
    socket: PathBuf,
    cooling: bool,
    smoke_frames: Option<u32>,
) -> eframe::Result<()> {
    if tray_instance_running() {
        let token = activation_token();
        if request_tray_open_tab(token, cooling, Duration::from_secs(1)) {
            tracing::info!("delegated --window to the running tray");
            return Ok(());
        }
        tracing::warn!("tray is running but did not accept the open request");
    }
    run_window_process(socket, cooling, smoke_frames)
}

fn run_window_process(
    socket: PathBuf,
    cooling: bool,
    smoke_frames: Option<u32>,
) -> eframe::Result<()> {
    let _lock = match try_acquire_window_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            if raise_or_replace_existing(None, cooling) {
                return Ok(());
            }
            match try_acquire_window_lock() {
                Ok(Some(lock)) => lock,
                Ok(None) => {
                    tracing::warn!("control window lock is still held after replace");
                    return Ok(());
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not acquire window lock");
                    return Ok(());
                }
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not acquire window lock");
            return Ok(());
        }
    };
    // Keep the control window out of KDE/X11 session restore.
    std::env::remove_var("SESSION_MANAGER");
    let raise = RaiseRequest::new();
    let _server = match ControlServer::spawn_window(raise.clone()) {
        Ok(server) => server,
        Err(err) => {
            tracing::warn!(error = %err, "could not bind window control socket");
            return Ok(());
        }
    };
    tracing::info!("control window open");
    let result = run_window(
        Client::new(socket),
        WindowLaunch {
            screenshot_window: None,
            screenshot_menu: None,
            cooling,
            raise,
            screenshot_view: None,
            screenshot_size: None,
            smoke_frames,
        },
    );
    tracing::info!("control window close");
    result
}

fn run_tray_process(socket: PathBuf, socket_arg: Option<PathBuf>) -> eframe::Result<()> {
    let _lock = match try_acquire_tray_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            tracing::info!("rgb-master tray already running; opening the control window");
            return run_window_or_delegate(socket, false, None);
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not acquire tray lock");
            return Ok(());
        }
    };

    install_stop_handler();
    reap_unusable_window();

    let client = Client::new(socket);
    let flags = TrayFlags::new();
    let snapshot = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 100u8, true, false)));
    spawn_tray(client, flags.clone(), snapshot);
    let open_flags = flags.clone();
    let _tray_server = match ControlServer::spawn_tray(Arc::new(move |token, cooling| {
        open_flags.request_open_with_token(token, cooling);
    })) {
        Ok(server) => server,
        Err(err) => {
            tracing::warn!(error = %err, "could not bind tray control socket");
            return Ok(());
        }
    };
    tracing::info!("rgb-master tray running");

    let mut window_child: Option<Child> = None;
    while !STOP_TRAY.load(Ordering::SeqCst) {
        reap_window_child(&mut window_child);
        if flags.open_window.swap(false, Ordering::SeqCst) {
            let token = flags.take_token();
            let cooling = flags.open_cooling.load(Ordering::SeqCst);
            open_or_raise_from_tray(&mut window_child, socket_arg.as_ref(), token, cooling);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    stop_window_child(&mut window_child);
    tracing::info!("rgb-master tray stopping");
    Ok(())
}

fn open_or_raise_from_tray(
    window_child: &mut Option<Child>,
    socket: Option<&PathBuf>,
    token: Option<String>,
    cooling: bool,
) {
    if window_child_running(window_child) || window_instance_running() {
        if raise_or_replace_existing(token.clone(), cooling) {
            tracing::info!("raised the existing control window");
            return;
        }
        reap_window_child(window_child);
    }
    match spawn_window_child(socket, token, cooling) {
        Ok(child) => {
            tracing::info!(pid = child.id(), "spawned control window");
            *window_child = Some(child);
        }
        Err(err) => tracing::warn!(error = %err, "could not spawn control window"),
    }
}

fn raise_or_replace_existing(token: Option<String>, cooling: bool) -> bool {
    let current = match std::env::current_exe() {
        Ok(path) => path,
        Err(_) => return false,
    };
    let Some((pid, decision)) = inspect_window_holder(&current) else {
        return raise_running_window_tab(token, cooling, Duration::from_secs(1));
    };
    match decision {
        ExistingWindowDecision::Raise => {
            if raise_running_window_tab(token, cooling, Duration::from_secs(1)) {
                true
            } else {
                tracing::warn!(pid, "window holder did not raise; replacing it");
                replace_window_holder(pid);
                false
            }
        }
        ExistingWindowDecision::ReplaceStale => {
            tracing::warn!(pid, "stale control window lock; replacing holder");
            replace_window_holder(pid);
            false
        }
        ExistingWindowDecision::ReplaceDifferentBinary => {
            tracing::warn!(
                pid,
                "control window is a different or replaced binary; replacing holder"
            );
            replace_window_holder(pid);
            false
        }
    }
}

fn reap_unusable_window() {
    let Ok(current) = std::env::current_exe() else {
        return;
    };
    if let Some((pid, decision)) = inspect_window_holder(&current) {
        if decision != ExistingWindowDecision::Raise {
            tracing::warn!(
                pid,
                ?decision,
                "reaping leftover control window at tray start"
            );
            replace_window_holder(pid);
        }
    }
}

fn spawn_window_child(
    socket: Option<&PathBuf>,
    token: Option<String>,
    cooling: bool,
) -> std::io::Result<Child> {
    import_session_display_env();
    wait_for_display_env();
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command.arg("--window").arg("--from-tray");
    if cooling {
        command.arg("--cooling");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .env_remove("SESSION_MANAGER");
    if let Some(socket) = socket {
        command.arg("--socket").arg(socket);
    }
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    if let Ok(wayland) = std::env::var("WAYLAND_DISPLAY") {
        command.env("WAYLAND_DISPLAY", wayland);
    }
    if let Ok(display) = std::env::var("DISPLAY") {
        command.env("DISPLAY", display);
    }
    command.spawn()
}

fn import_session_display_env() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
        return;
    }
    let output = Command::new("/usr/bin/systemctl")
        .args(["--user", "show-environment"])
        .output();
    let Ok(output) = output else {
        return;
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if let Some((key, value)) = line.split_once('=') {
            if matches!(key, "WAYLAND_DISPLAY" | "DISPLAY" | "XDG_RUNTIME_DIR")
                && std::env::var_os(key).is_none()
            {
                std::env::set_var(key, value);
            }
        }
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            let socket = PathBuf::from(runtime).join("wayland-0");
            if socket.exists() {
                std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
            }
        }
    }
}

fn wait_for_display_env() {
    for _ in 0..40 {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
            return;
        }
        import_session_display_env();
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn window_child_running(child: &Option<Child>) -> bool {
    child.is_some()
}

fn reap_window_child(child: &mut Option<Child>) {
    if let Some(running) = child.as_mut() {
        match running.try_wait() {
            Ok(Some(_)) => *child = None,
            Ok(None) => {}
            Err(_) => *child = None,
        }
    }
}

fn stop_window_child(child: &mut Option<Child>) {
    if let Some(running) = child.as_mut() {
        let _ = running.kill();
        let _ = running.wait();
    }
    *child = None;
    if let Ok(current) = std::env::current_exe() {
        if let Some((pid, _)) = inspect_window_holder(&current) {
            replace_window_holder(pid);
        }
    }
}

fn activation_token() -> Option<String> {
    if let Some(token) = ksni_token() {
        return Some(token);
    }
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}

fn ksni_token() -> Option<String> {
    None
}

extern "C" fn on_stop_signal(_: libc::c_int) {
    STOP_TRAY.store(true, Ordering::SeqCst);
}

fn install_stop_handler() {
    unsafe {
        libc::signal(libc::SIGTERM, on_stop_signal as *const () as usize);
        libc::signal(libc::SIGINT, on_stop_signal as *const () as usize);
    }
}

fn parse_screenshot_size(value: &str) -> Option<[f32; 2]> {
    let (width, height) = value.split_once('x')?;
    Some([width.parse().ok()?, height.parse().ok()?])
}

struct WindowLaunch {
    screenshot_window: Option<PathBuf>,
    screenshot_menu: Option<PathBuf>,
    cooling: bool,
    raise: RaiseRequest,
    screenshot_view: Option<String>,
    screenshot_size: Option<String>,
    smoke_frames: Option<u32>,
}

fn run_window(client: Client, launch: WindowLaunch) -> eframe::Result<()> {
    let WindowLaunch {
        screenshot_window,
        screenshot_menu,
        cooling,
        raise,
        screenshot_view,
        screenshot_size,
        smoke_frames,
    } = launch;
    let (icon_w, icon_h, icon_rgba) = crate::icon::rgba_icon_sized(64);
    let icon = egui::IconData {
        rgba: icon_rgba,
        width: icon_w as u32,
        height: icon_h as u32,
    };
    let screenshot_dims = screenshot_size.as_deref().and_then(parse_screenshot_size);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(screenshot_dims.unwrap_or([1280.0, 860.0]))
        .with_min_inner_size([700.0, 560.0])
        .with_title("rgb-master")
        .with_app_id(APP_ID)
        .with_visible(true)
        .with_icon(icon);
    if screenshot_menu.is_some() {
        let (icon_w, icon_h, icon_rgba) = crate::icon::rgba_icon_sized(64);
        viewport = egui::ViewportBuilder::default()
            .with_inner_size([280.0, 380.0])
            .with_title("rgb-master tray")
            .with_app_id(APP_ID)
            .with_visible(true)
            .with_icon(egui::IconData {
                rgba: icon_rgba,
                width: icon_w as u32,
                height: icon_h as u32,
            });
    }
    // Fifo avoids Mailbox and vendor modes such as FIFO_LATEST_READY (1000361000),
    // which wgpu 24 logs as unrecognized on some NVIDIA Wayland stacks.
    let wgpu_options = eframe::egui_wgpu::WgpuConfiguration {
        present_mode: eframe::wgpu::PresentMode::Fifo,
        ..Default::default()
    };
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        run_and_return: true,
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| {
            rgb_ui::theme::apply(&cc.egui_ctx);
            let parsed_view = screenshot_view
                .as_deref()
                .and_then(app::ScreenshotView::parse);
            let tab = if cooling
                || matches!(
                    parsed_view,
                    Some(
                        app::ScreenshotView::Cooling
                            | app::ScreenshotView::Curve
                            | app::ScreenshotView::Identify
                    )
                ) {
                app::AppTab::Cooling
            } else if matches!(parsed_view, Some(app::ScreenshotView::Temperatures)) {
                app::AppTab::Temperatures
            } else if matches!(parsed_view, Some(app::ScreenshotView::LianLi)) {
                app::AppTab::LianLi
            } else if matches!(
                parsed_view,
                Some(app::ScreenshotView::Lighting | app::ScreenshotView::Device)
            ) {
                app::AppTab::Lighting
            } else {
                app::AppTab::Dashboard
            };
            Ok(Box::new(MasterApp::new(
                client,
                screenshot_window,
                screenshot_menu,
                tab,
                raise,
                parsed_view,
                smoke_frames,
            )))
        }),
    )
}
