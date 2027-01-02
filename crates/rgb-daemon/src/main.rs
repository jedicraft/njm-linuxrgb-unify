use clap::Parser;
use rgb_daemon::config::DaemonConfig;
use rgb_daemon::ipc_server;
use rgb_daemon::openrgb_discover::{resolve_openrgb, ResolveContext};
use rgb_daemon::openrgb_launch::{
    foreign_openrgb_servers, gui_without_sdk_reason_excluding, launch_openrgb, openrgb_listening,
    should_restart_managed_launch, stop_managed_openrgb, wait_for_openrgb_backoff_until,
    wait_for_openrgb_launch_slot, ManagedOpenRgb, OpenRgbCrashLoop, OpenRgbLaunchStatus,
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
    let lianli_socket = rgb_lianli::resolve_lianli_socket(&config.lianli_socket);
    match rgb_lianli::migrate_staged_media(&lianli_socket) {
        Ok(()) => info!("LCD media migration checked"),
        Err(err) => warn!(error = %err, "LCD media migration skipped"),
    }
    let socket = config.socket_path.clone();
    let serve_runtime = runtime.clone();
    let serve = ipc_server::serve(&socket, serve_runtime);

    let openrgb_managed = Arc::new(Mutex::new(None::<ManagedOpenRgb>));
    let openrgb_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let openrgb_launch_status = runtime.lock().await.openrgb_launch_status.clone();
    if config.manage_openrgb {
        let host = config.openrgb_host.clone();
        let port = config.openrgb_port;
        let resolve_ctx = ResolveContext::from_process(
            config.openrgb_bin.clone(),
            config.openrgb_appimage.clone(),
        );
        let slot = openrgb_managed.clone();
        let stop = openrgb_stop.clone();
        let launch_status = openrgb_launch_status.clone();
        tokio::spawn(async move {
            supervise_openrgb(host, port, resolve_ctx, slot, stop, launch_status).await;
        });
    }

    if !args.no_apply {
        let apply_runtime = runtime.clone();
        let host = config.openrgb_host.clone();
        let port = config.openrgb_port;
        let retry_secs = config.startup_retry_secs;
        let manage_openrgb = config.manage_openrgb;
        let stop = openrgb_stop.clone();
        tokio::spawn(async move {
            // Give backends a brief chance to appear, but never block the socket.
            tokio::time::sleep(Duration::from_millis(200)).await;
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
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
                let wait_stop = stop.clone();
                let ready = tokio::task::spawn_blocking(move || {
                    wait_for_openrgb_backoff_until(
                        &wait_host,
                        port,
                        Duration::from_secs(retry_secs),
                        &wait_stop,
                    )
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
    openrgb_stop.store(true, std::sync::atomic::Ordering::SeqCst);

    {
        let mut rt = runtime.lock().await;
        if let Err(err) = rt.persist_live_now() {
            warn!(error = %err, "failed to persist live state on shutdown");
        }
        rt.close_openrgb_client();
    }

    if let Some(mut managed) = openrgb_managed.lock().await.take() {
        let stop_task = tokio::task::spawn_blocking(move || {
            stop_managed_openrgb(&mut managed);
        });
        let _ = stop_task.await;
    }
    let _ = std::fs::remove_file(&config.socket_path);
    Ok(())
}

async fn supervise_openrgb(
    host: String,
    port: u16,
    resolve_ctx: ResolveContext,
    slot: Arc<Mutex<Option<ManagedOpenRgb>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    launch_status: Arc<std::sync::Mutex<OpenRgbLaunchStatus>>,
) {
    let mut crash = OpenRgbCrashLoop::new();
    loop {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let listening = {
            let host = host.clone();
            tokio::task::spawn_blocking(move || openrgb_listening(&host, port))
                .await
                .unwrap_or(false)
        };
        if listening {
            // Port is up. Do not open a bare TCP connection; the SDK client
            // owns the live session after the first handshake.
            crash.note_healthy();
            publish_launch_status(&launch_status, &crash);
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        if crash.gave_up() {
            // Do not relaunch. An external OpenRGB server can still recover
            // the SDK, and a service restart clears this state.
            publish_launch_status(&launch_status, &crash);
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        {
            let mut guard = slot.lock().await;
            if let Some(managed) = guard.as_mut() {
                managed.log_exit_status();
                let alive = managed.launch_set_alive();
                let restart =
                    should_restart_managed_launch(alive, managed.ready_grace_elapsed(), false);
                if alive || !restart {
                    if alive
                        && managed.launched_for()
                            >= rgb_daemon::openrgb_launch::OPENRGB_QUICK_FAILURE_WINDOW
                    {
                        crash.note_healthy();
                        publish_launch_status(&launch_status, &crash);
                    }
                    drop(guard);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
                let lived = managed.launched_for();
                managed.wait_for_exit_output();
                let stderr = managed.stderr_text();
                let bind_error = managed.exited_with_bind_error();
                if bind_error {
                    warn!("managed OpenRGB exited because the SDK port was still bound; waiting to relaunch");
                } else {
                    warn!("managed OpenRGB launch set exited; relaunching once the port is free");
                }
                stop_managed_openrgb(managed);
                *guard = None;
                drop(guard);
                if bind_error {
                    let delay =
                        crash.note_transient("OpenRGB exited because the SDK port was still bound");
                    publish_launch_status(&launch_status, &crash);
                    tokio::time::sleep(delay).await;
                    continue;
                }
                let decision = crash.note_failure(lived, &stderr);
                publish_launch_status(&launch_status, &crash);
                if decision.give_up {
                    warn!(
                        failures = decision.quick_failures,
                        reason = crash.reason().unwrap_or("OpenRGB launch failed"),
                        "OpenRGB crash loop; stopped relaunching"
                    );
                    continue;
                }
                warn!(
                    delay_ms = decision.delay.as_millis() as u64,
                    failures = decision.quick_failures,
                    "backing off before the next OpenRGB launch"
                );
                tokio::time::sleep(decision.delay).await;
                continue;
            }
        }

        let managed_snapshot = slot.lock().await;
        let managed_ref = managed_snapshot.as_ref();
        if let Some(reason) = gui_without_sdk_reason_excluding(&host, port, managed_ref) {
            drop(managed_snapshot);
            warn!("{reason}");
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        if !foreign_openrgb_servers(managed_ref).is_empty() {
            drop(managed_snapshot);
            info!("OpenRGB server already present; not launching a second server");
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        drop(managed_snapshot);

        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let binary = match resolve_openrgb(&resolve_ctx) {
            Ok(path) => path,
            Err(err) => {
                let delay = crash.note_transient(&err.to_string());
                publish_launch_status(&launch_status, &crash);
                warn!(error = %err, "could not find OpenRGB; will retry");
                tokio::time::sleep(delay).await;
                continue;
            }
        };
        let wait_binary = binary.clone();
        let wait_stop = stop.clone();
        let slot_free = tokio::task::spawn_blocking(move || {
            wait_for_openrgb_launch_slot(
                port,
                &wait_binary,
                rgb_daemon::openrgb_launch::OPENRGB_PORT_WAIT,
                &wait_stop,
            )
        })
        .await
        .unwrap_or(false);
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if !slot_free {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        match launch_openrgb(&binary, port) {
            Ok(managed) => {
                info!(pid = managed.pgid, "managed OpenRGB launch started");
                crash.note_launch_started();
                publish_launch_status(&launch_status, &crash);
                *slot.lock().await = Some(managed);
            }
            Err(err) => {
                let delay = crash.note_transient(&err.to_string());
                publish_launch_status(&launch_status, &crash);
                warn!(error = %err, "could not launch OpenRGB; will retry");
                tokio::time::sleep(delay).await;
            }
        }
    }
}

fn publish_launch_status(slot: &std::sync::Mutex<OpenRgbLaunchStatus>, crash: &OpenRgbCrashLoop) {
    if let Ok(mut status) = slot.lock() {
        *status = crash.status();
    }
}
