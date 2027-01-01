mod app;
mod icon;
mod tray;

use app::MasterApp;
use clap::Parser;
use eframe::egui;
use rgb_core::ipc::resolve_socket_path;
use rgb_ui::Client;
use std::path::PathBuf;
use tray::{spawn_tray, TrayFlags};

#[derive(Parser, Debug)]
#[command(name = "rgb-master-ui", about = "Tray and control window for rgb-masterd")]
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
    let args = Args::parse();
    let socket = args.socket.unwrap_or_else(resolve_socket_path);
    let client = Client::new(socket);
    let flags = TrayFlags::new();
    let snapshot = std::sync::Arc::new(std::sync::Mutex::new((
        Vec::new(),
        100u8,
        true,
    )));
    if args.screenshot_window.is_none() && args.screenshot_menu.is_none() {
        spawn_tray(client.clone(), flags.clone(), snapshot);
    }

    let show_window = args.window || args.screenshot_window.is_some();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([980.0, 680.0])
        .with_min_inner_size([860.0, 560.0])
        .with_title("rgb-master");
    if args.screenshot_menu.is_some() {
        viewport = egui::ViewportBuilder::default()
            .with_inner_size([280.0, 380.0])
            .with_title("rgb-master tray");
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let screenshot_window = args.screenshot_window;
    let screenshot_menu = args.screenshot_menu;
    eframe::run_native(
        "rgb-master",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(MasterApp::new(
                client,
                flags,
                show_window,
                screenshot_window,
                screenshot_menu,
            )))
        }),
    )
}
