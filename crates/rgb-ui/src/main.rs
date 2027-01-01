mod app;
mod icon;
mod tray;

use app::MasterApp;
use clap::Parser;
use eframe::egui;
use rgb_core::ipc::resolve_socket_path;
use rgb_ui::{create_window_at_startup, Client};
use std::path::PathBuf;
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
    let socket = args.socket.unwrap_or_else(resolve_socket_path);
    let client = Client::new(socket);
    let flags = TrayFlags::new();
    let snapshot = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 100u8, true)));
    let screenshot = args.screenshot_window.is_some() || args.screenshot_menu.is_some();
    if !screenshot {
        spawn_tray(client.clone(), flags.clone(), snapshot);
    }

    tracing::info!(
        backend = "wgpu",
        app_id = APP_ID,
        tray = !screenshot,
        "rgb-master-ui starting"
    );

    if screenshot {
        return run_window(client, flags, args.screenshot_window, args.screenshot_menu);
    }

    // Do not start eframe in tray mode. Creating a hidden viewport still maps a
    // blank Wayland window that never gets painted.
    let mut open_now = create_window_at_startup(args.window, false);
    loop {
        if flags.quit.load(Ordering::SeqCst) {
            tracing::info!("rgb-master-ui exiting");
            return Ok(());
        }
        if open_now || flags.open_window.swap(false, Ordering::SeqCst) {
            open_now = false;
            tracing::info!("control window open");
            run_window(client.clone(), flags.clone(), None, None)?;
            tracing::info!("control window close");
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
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
        // Return to the tray loop when the window closes instead of exiting.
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
                true,
                screenshot_window,
                screenshot_menu,
            )))
        }),
    )
}
