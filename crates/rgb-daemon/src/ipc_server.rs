use crate::runtime::DaemonRuntime;
use rgb_core::ipc::{DaemonRequest, DaemonResponse};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tracing::{error, info};

pub async fn serve(socket_path: &Path, runtime: Arc<Mutex<DaemonRuntime>>) -> anyhow::Result<()> {
    let lianli_writes = Arc::new(Mutex::new(()));
    let lianli_migrated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if socket_path.exists() {
        tokio::fs::remove_file(socket_path).await?;
    }
    let listener = UnixListener::bind(socket_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o666));
    }
    info!(path = %socket_path.display(), "rgb-masterd IPC listening");
    loop {
        let (stream, _) = listener.accept().await?;
        let runtime = runtime.clone();
        let lianli_writes = lianli_writes.clone();
        let lianli_migrated = lianli_migrated.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_client(stream, runtime, lianli_writes, lianli_migrated).await {
                error!(error = %err, "IPC client error");
            }
        });
    }
}

async fn handle_client(
    stream: UnixStream,
    runtime: Arc<Mutex<DaemonRuntime>>,
    lianli_writes: Arc<Mutex<()>>,
    lianli_migrated: Arc<std::sync::atomic::AtomicBool>,
) -> anyhow::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<DaemonRequest>(&line) {
            Ok(request) if crate::runtime::is_lianli_request(&request) => {
                dispatch_lianli(
                    runtime.clone(),
                    lianli_writes.clone(),
                    lianli_migrated.clone(),
                    request,
                )
                .await
            }
            Ok(request) => {
                let mut rt = runtime.lock().await;
                rt.handle(request)
            }
            Err(err) => DaemonResponse::error(format!("invalid request: {err}")),
        };
        let mut encoded = serde_json::to_string(&response)?;
        encoded.push('\n');
        writer.write_all(encoded.as_bytes()).await?;
    }
    Ok(())
}

async fn dispatch_lianli(
    runtime: Arc<Mutex<DaemonRuntime>>,
    lianli_writes: Arc<Mutex<()>>,
    lianli_migrated: Arc<std::sync::atomic::AtomicBool>,
    request: DaemonRequest,
) -> DaemonResponse {
    let socket = runtime.lock().await.config.lianli_socket.clone();
    let _write_guard = if crate::runtime::lianli_request_writes(&request) {
        Some(lianli_writes.lock().await)
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        crate::runtime::handle_lianli_request(&socket, &lianli_migrated, request)
    })
    .await
    .unwrap_or_else(|err| DaemonResponse::error(format!("lianli worker failed: {err}")))
}
