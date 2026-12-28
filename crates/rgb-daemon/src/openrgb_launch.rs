use crate::openrgb_discover::is_ephemeral_mount;
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tracing::{info, warn};

pub fn openrgb_listening(host: &str, port: u16) -> bool {
    TcpStream::connect_timeout(
        &format!("{host}:{port}")
            .parse()
            .unwrap_or_else(|_| std::net::SocketAddr::from(([127, 0, 0, 1], port))),
        Duration::from_millis(250),
    )
    .is_ok()
}

/// Launch OpenRGB from a resolved binary or AppImage, never a `/tmp/.mount_OpenRG*` leftover.
pub fn launch_openrgb(binary: &Path, port: u16) -> anyhow::Result<Child> {
    if !binary.exists() {
        anyhow::bail!("OpenRGB executable not found at {}", binary.display());
    }
    let path = binary
        .canonicalize()
        .unwrap_or_else(|_| binary.to_path_buf());
    if is_ephemeral_mount(&path) || is_ephemeral_mount(binary) {
        anyhow::bail!(
            "refusing to launch OpenRGB from temporary mount {}",
            path.display()
        );
    }
    info!(path = %path.display(), port, "launching headless OpenRGB SDK server");
    let child = Command::new(&path)
        .arg("--server")
        .arg("--server-host")
        .arg("127.0.0.1")
        .arg("--server-port")
        .arg(port.to_string())
        .arg("--noautoconnect")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(child)
}

pub fn wait_for_openrgb(host: &str, port: u16, timeout: Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if openrgb_listening(host, port) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    warn!(host, port, "OpenRGB SDK did not become ready");
    false
}
