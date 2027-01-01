mod app;
mod icon;
mod tray;

use app::MasterApp;
use clap::Parser;
use eframe::egui;
use rgb_core::ipc::resolve_socket_path;
use rgb_ui::{
    should_spawn_window_child, try_acquire_tray_lock, try_acquire_window_lock,
    window_instance_running, Client,
};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tray::{spawn_tray, TrayFlags};

/// Wayland app_id / X11 WM_CLASS. Must match `rgb-master.desktop`.
const APP_ID: &str = "rgb-master";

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
            TrayFlags::new(),
            args.screenshot_window,
            args.screenshot_menu,
        );
    }

    if args.window {
        return run_window_process(socket);
    }

    run_tray_process(socket, args.socket)
}

fn run_window_process(socket: PathBuf) -> eframe::Result<()> {
    let _lock = match try_acquire_window_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            tracing::info!("control window already running");
            return Ok(());
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not acquire window lock");
            return Ok(());
        }
    };
    // Keep the control window out of KDE/X11 session restore.
    std::env::remove_var("SESSION_MANAGER");
    tracing::info!("control window open");
    let result = run_window(Client::new(socket), TrayFlags::new(), None, None);
    tracing::info!("control window close");
    result
}

fn run_tray_process(socket: PathBuf, socket_arg: Option<PathBuf>) -> eframe::Result<()> {
    let _lock = match try_acquire_tray_lock() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            tracing::info!("rgb-master tray already running");
            return Ok(());
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not acquire tray lock");
            return Ok(());
        }
    };

    let client = Client::new(socket);
    let flags = TrayFlags::new();
    let snapshot = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 100u8, true)));
    spawn_tray(client, flags.clone(), snapshot);
    tracing::info!("rgb-master tray running");

    let mut window_child: Option<Child> = None;
    loop {
        reap_window_child(&mut window_child);
        if flags.quit.load(Ordering::SeqCst) {
            stop_window_child(&mut window_child);
            tracing::info!("rgb-master-ui exiting");
            return Ok(());
        }
        if flags.open_window.swap(false, Ordering::SeqCst) {
            let already_open = window_child_running(&window_child) || window_instance_running();
            if should_spawn_window_child(already_open) {
                match spawn_window_child(socket_arg.as_ref()) {
                    Ok(child) => {
                        tracing::info!(pid = child.id(), "spawned control window");
                        window_child = Some(child);
                    }
                    Err(err) => tracing::warn!(error = %err, "could not spawn control window"),
                }
            } else {
                tracing::info!("control window already running");
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn spawn_window_child(socket: Option<&PathBuf>) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .arg("--window")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .env_remove("SESSION_MANAGER");
    if let Some(socket) = socket {
        command.arg("--socket").arg(socket);
    }
    command.spawn()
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
    if let Some(mut running) = child.take() {
        let _ = running.kill();
        let _ = running.wait();
    }
}

fn run_window(
    client: Client,
    flags: std::sync::Arc<TrayFlags>,
    screenshot_window: Option<PathBuf>,
    screenshot_menu: Option<PathBuf>,
) -> eframe::Result<()> {
    let (icon_w, icon_h, icon_rgba) = crate::icon::rgba_icon_sized(64);
    let icon = egui::IconData {
        rgba: icon_rgba,
        width: icon_w as u32,
        height: icon_h as u32,
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([960.0, 640.0])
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
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        run_and_return: true,
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(move |_cc| {
            Ok(Box::new(MasterApp::new(
                client,
                flags,
                screenshot_window,
                screenshot_menu,
            )))
        }),
    )
}
