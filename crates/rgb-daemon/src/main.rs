use clap::Parser;
use rgb_daemon::config::DaemonConfig;
use rgb_daemon::ipc_server;
use rgb_daemon::openrgb_discover::{resolve_openrgb, ResolveContext};
use rgb_daemon::openrgb_launch::{
    gui_without_sdk_reason, launch_openrgb, openrgb_listening, running_openrgb_processes,
    stop_openrgb_child, wait_for_openrgb, wait_for_openrgb_backoff,
};
use rgb_daemon::runtime::{load_startup_profile, preview_loop, watch_backends, DaemonRuntime};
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
    /// Bind the control socket and skip applying the default profile.
    #[arg(long, default_value_t = false)]
    no_apply: bool,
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

    let runtime = Arc::new(Mutex::new(DaemonRuntime::new(config.clone())));
    runtime.lock().await.keyboard.spawn();
    let socket = config.socket_path.clone();
    let serve_runtime = runtime.clone();
    let serve = ipc_server::serve(&socket, serve_runtime);

    let mut openrgb_child = None;
    if config.manage_openrgb && !openrgb_listening(&config.openrgb_host, config.openrgb_port) {
        if let Some(reason) = gui_without_sdk_reason(&config.openrgb_host, config.openrgb_port) {
            warn!("{reason}");
        } else {
            // A leftover OpenRGB autostart can race the daemon at login. Recheck
            // after a short settle so we never start a second SDK server.
            tokio::time::sleep(Duration::from_millis(400)).await;
            if openrgb_listening(&config.openrgb_host, config.openrgb_port)
                || !running_openrgb_processes().is_empty()
            {
                info!(
                    "OpenRGB already present after startup settle; not launching a second server"
                );
            } else {
                let resolve_ctx = ResolveContext::from_process(
                    config.openrgb_bin.clone(),
                    config.openrgb_appimage.clone(),
                );
                match resolve_openrgb(&resolve_ctx)
                    .and_then(|path| launch_openrgb(&path, config.openrgb_port))
                {
                    Ok(child) => {
                        openrgb_child = Some(child);
                        let host = config.openrgb_host.clone();
                        let port = config.openrgb_port;
                        tokio::task::spawn_blocking(move || {
                            wait_for_openrgb(&host, port, Duration::from_secs(20));
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "could not launch OpenRGB; SDK will stay unavailable until a server appears")
                    }
                }
            }
        }
    }

    if !args.no_apply {
        let apply_runtime = runtime.clone();
        let host = config.openrgb_host.clone();
        let port = config.openrgb_port;
        let retry_secs = config.startup_retry_secs;
        let manage_openrgb = config.manage_openrgb;
        tokio::spawn(async move {
            // Give backends a brief chance to appear, but never block the socket.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let listening = {
                let host = host.clone();
                tokio::task::spawn_blocking(move || openrgb_listening(&host, port))
                    .await
                    .unwrap_or(false)
            };
            if !listening && manage_openrgb && retry_secs > 0 {
                info!(
                    host = %host,
                    port,
                    retry_secs,
                    "waiting for OpenRGB SDK before first apply"
                );
                let wait_host = host.clone();
                let ready = tokio::task::spawn_blocking(move || {
                    wait_for_openrgb_backoff(&wait_host, port, Duration::from_secs(retry_secs))
                })
                .await
                .unwrap_or(false);
                if ready {
                    info!(host = %host, port, "OpenRGB SDK is ready");
                }
            }
            let mut rt = apply_runtime.lock().await;
            load_startup_profile(&mut rt);
        });
    } else {
        info!("startup profile apply disabled (--no-apply)");
    }

    let watch = watch_backends(runtime.clone());
    let preview = preview_loop(runtime.clone());
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = serve => result?,
        _ = watch => {}
        _ = preview => {}
        _ = tokio::signal::ctrl_c() => {
            info!("shutting down rgb-masterd");
        }
        _ = sigterm.recv() => {
            info!("shutting down rgb-masterd");
        }
    }

    {
        let mut rt = runtime.lock().await;
        if let Err(err) = rt.persist_live_now() {
            warn!(error = %err, "failed to persist live state on shutdown");
        }
    }

    if let Some(mut child) = openrgb_child {
        stop_openrgb_child(&mut child);
    }
    let _ = std::fs::remove_file(&config.socket_path);
    Ok(())
}
