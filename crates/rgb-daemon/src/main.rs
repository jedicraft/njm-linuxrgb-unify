use clap::Parser;
use rgb_daemon::config::DaemonConfig;
use rgb_daemon::ipc_server;
use rgb_daemon::openrgb_discover::{resolve_openrgb, ResolveContext};
use rgb_daemon::openrgb_launch::{launch_openrgb, openrgb_listening, wait_for_openrgb};
use rgb_daemon::runtime::{load_startup_profile, wait_for_backends, DaemonRuntime};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{info, warn};

#[derive(Parser, Debug)]
#[command(name = "rgb-masterd", about = "Unified RGB lighting daemon")]
struct Args {
    #[arg(long, default_value = "/etc/rgb-master/config.toml")]
    config: PathBuf,
    #[arg(long)]
    socket: Option<PathBuf>,
    #[arg(long)]
    profile_dir: Option<PathBuf>,
    #[arg(long, default_value_t = false)]
    no_openrgb_launch: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let mut config = DaemonConfig::load(&args.config)?;
    if let Some(socket) = args.socket {
        config.socket_path = socket;
    }
    if let Some(dir) = args.profile_dir {
        config.profile_dir = dir;
    }
    if args.no_openrgb_launch {
        config.manage_openrgb = false;
    }

    let mut openrgb_child = None;
    if config.manage_openrgb && !openrgb_listening(&config.openrgb_host, config.openrgb_port) {
        let resolve_ctx = ResolveContext::from_process(
            config.openrgb_bin.clone(),
            config.openrgb_appimage.clone(),
        );
        match resolve_openrgb(&resolve_ctx)
            .and_then(|path| launch_openrgb(&path, config.openrgb_port))
        {
            Ok(child) => {
                openrgb_child = Some(child);
                wait_for_openrgb(
                    &config.openrgb_host,
                    config.openrgb_port,
                    Duration::from_secs(20),
                );
            }
            Err(err) => {
                warn!(error = %err, "could not launch OpenRGB; will keep retrying SDK connect")
            }
        }
    }

    let runtime = Arc::new(Mutex::new(DaemonRuntime::new(config.clone())));
    wait_for_backends(runtime.clone(), config.startup_retry_secs).await;
    {
        let mut rt = runtime.lock().await;
        load_startup_profile(&mut rt);
    }

    let socket = config.socket_path.clone();
    let serve = ipc_server::serve(&socket, runtime);
    tokio::select! {
        result = serve => result?,
        _ = tokio::signal::ctrl_c() => {
            info!("shutting down rgb-masterd");
        }
    }

    if let Some(mut child) = openrgb_child {
        let _ = child.kill();
    }
    let _ = std::fs::remove_file(&config.socket_path);
    Ok(())
}
