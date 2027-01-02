use crate::runtime::DaemonRuntime;
use rgb_core::ipc::{DaemonRequest, DaemonResponse, MAX_IPC_LINE_BYTES};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, Semaphore};
use tracing::{error, info, warn};

const MAX_IPC_CLIENTS: usize = 32;
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn serve(socket_path: &Path, runtime: Arc<Mutex<DaemonRuntime>>) -> anyhow::Result<()> {
    let lianli_writes = Arc::new(Mutex::new(()));
    let lianli_migrated = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let clients = Arc::new(Semaphore::new(MAX_IPC_CLIENTS));
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    remove_stale_socket(socket_path)?;
    let listener = UnixListener::bind(socket_path)?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))?;
    info!(path = %socket_path.display(), "rgb-masterd IPC listening");
    loop {
        let (stream, _) = listener.accept().await?;
        if let Err(err) = authorize_peer(&stream) {
            warn!(error = %err, "rejected IPC client");
            continue;
        }
        let permit = match clients.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                warn!("IPC client limit reached; dropping connection");
                continue;
            }
        };
        let runtime = runtime.clone();
        let lianli_writes = lianli_writes.clone();
        let lianli_migrated = lianli_migrated.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(err) = handle_client(stream, runtime, lianli_writes, lianli_migrated).await {
                error!(error = %err, "IPC client error");
            }
        });
    }
}

fn remove_stale_socket(socket_path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(socket_path) {
        Ok(meta) if meta.file_type().is_socket() => {
            std::fs::remove_file(socket_path)?;
            Ok(())
        }
        Ok(_) => anyhow::bail!(
            "refusing to replace non-socket path {}",
            socket_path.display()
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn authorize_peer(stream: &UnixStream) -> std::io::Result<()> {
    let uid = peer_uid(stream)?;
    let allowed = unsafe { libc::geteuid() };
    if uid == allowed || uid == 0 {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("peer uid {uid} is not allowed"),
        ))
    }
}

fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let fd = stream.as_raw_fd();
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

async fn handle_client(
    stream: UnixStream,
    runtime: Arc<Mutex<DaemonRuntime>>,
    lianli_writes: Arc<Mutex<()>>,
    lianli_migrated: Arc<std::sync::atomic::AtomicBool>,
) -> anyhow::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    loop {
        let line = match tokio::time::timeout(IPC_READ_TIMEOUT, read_capped_line(&mut reader)).await
        {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => break,
            Ok(Err(err)) => return Err(err.into()),
            Err(_) => {
                anyhow::bail!("IPC client timed out");
            }
        };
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

async fn read_capped_line<R>(reader: &mut BufReader<R>) -> std::io::Result<Option<String>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len() + pos > MAX_IPC_LINE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "IPC request exceeds size limit",
                ));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + available.len() > MAX_IPC_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "IPC request exceeds size limit",
            ));
        }
        buf.extend_from_slice(available);
        let consumed = available.len();
        reader.consume(consumed);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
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
