use crate::openrgb_discover::is_ephemeral_mount;
use std::fs;
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone)]
pub struct OpenRgbProcess {
    pub pid: u32,
    pub cmdline: String,
}

/// Detect already-running OpenRGB processes so a second instance is never spawned.
pub fn running_openrgb_processes() -> Vec<OpenRgbProcess> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let pid: u32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let cmdline_path = entry.path().join("cmdline");
        let Ok(raw) = fs::read(&cmdline_path) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let cmdline = raw
            .split(|b| *b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        if cmdline_looks_like_openrgb(&cmdline) {
            found.push(OpenRgbProcess { pid, cmdline });
        }
    }
    found
}

pub fn gui_without_sdk_reason(host: &str, port: u16) -> Option<String> {
    if openrgb_listening(host, port) {
        return None;
    }
    let processes = running_openrgb_processes();
    if processes.is_empty() {
        return None;
    }
    Some(format!(
        "OpenRGB is already running ({} process{}) but the SDK server is not listening on {host}:{port}. OpenRGB 1.0rc2 starts the SDK only with --server or when the GUI SDK Server is enabled; a GUI launched without --server prints \"Connection attempt failed\" while probing localhost and then owns the hardware directly. rgb-master will not start a second OpenRGB instance because two detectors would fight over the same devices. Enable the SDK server in the running OpenRGB instance, or close OpenRGB and let rgb-master start a headless --server.",
        processes.len(),
        if processes.len() == 1 { "" } else { "es" }
    ))
}

/// User OpenRGB configuration directory (`sizes.ors`, `OpenRGB.json`, detectors).
pub fn user_openrgb_config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let dir = PathBuf::from(xdg).join("OpenRGB");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    if let Some(home) = effective_home() {
        let dir = home.join(".config/OpenRGB");
        if dir.is_dir() {
            return Some(dir);
        }
        return Some(dir);
    }
    None
}

fn effective_home() -> Option<PathBuf> {
    if let Ok(sudo_user) = std::env::var("SUDO_USER") {
        if !sudo_user.is_empty() && sudo_user != "root" {
            if let Some(home) = home_for_user(&sudo_user) {
                return Some(home);
            }
        }
    }
    std::env::var_os("HOME").map(PathBuf::from)
}

fn home_for_user(user: &str) -> Option<PathBuf> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let mut parts = line.split(':');
        let name = parts.next()?;
        let _ = parts.next()?;
        let _ = parts.next()?;
        let _ = parts.next()?;
        let _ = parts.next()?;
        let home = parts.next()?;
        if name == user {
            return Some(PathBuf::from(home));
        }
    }
    None
}

/// Launch OpenRGB from a resolved binary or AppImage, never a `/tmp/.mount_OpenRG*` leftover.
/// `--config` points at the invoking user's OpenRGB directory so saved ARGB zone
/// sizes (`sizes.ors`) and detector settings stay in place.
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
    if let Some(reason) = gui_without_sdk_reason("127.0.0.1", port) {
        anyhow::bail!("{reason}");
    }
    if !running_openrgb_processes().is_empty() {
        anyhow::bail!(
            "refusing to launch a second OpenRGB instance while another OpenRGB process is already running"
        );
    }
    info!(path = %path.display(), port, "launching headless OpenRGB SDK server");
    let mut command = Command::new(&path);
    command
        .arg("--server")
        .arg("--server-host")
        .arg("127.0.0.1")
        .arg("--server-port")
        .arg(port.to_string())
        .arg("--noautoconnect")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(config_dir) = user_openrgb_config_dir() {
        if config_dir.is_dir() {
            command.arg("--config").arg(&config_dir);
        }
    }
    // Keep the AppImage runtime and AppRun.wrapped in one process group so
    // daemon stop can tear the whole server tree down.
    command.process_group(0);
    let child = command.spawn()?;
    Ok(child)
}

/// True for OpenRGB binaries, AppImages, and the AppImage runtime children
/// (`AppRun` / `AppRun.wrapped` under `/tmp/.mount_OpenRG*`).
pub fn cmdline_looks_like_openrgb(cmdline: &str) -> bool {
    let lower = cmdline.to_ascii_lowercase();
    if lower.contains("openrgb") {
        return true;
    }
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    let base = Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(argv0)
        .to_ascii_lowercase();
    (base == "apprun" || base == "apprun.wrapped" || base == "appimage")
        && (lower.contains("openrg") || lower.contains(".mount_openrg"))
}

pub fn descendant_pids(root: u32) -> Vec<u32> {
    let mut children: Vec<(u32, u32)> = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let pid: u32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        if let Some(ppid) = stat_ppid(&stat) {
            children.push((pid, ppid));
        }
    }
    let mut tree = vec![root];
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i];
        for (pid, ppid) in &children {
            if *ppid == parent && !tree.contains(pid) {
                tree.push(*pid);
            }
        }
        i += 1;
    }
    tree
}

fn stat_ppid(stat: &str) -> Option<u32> {
    let end = stat.rfind(')')?;
    let rest = stat.get(end + 2..)?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Stop an OpenRGB server this daemon started, including AppImage children.
pub fn stop_openrgb_child(child: &mut Child) {
    let root = child.id();
    let tree = descendant_pids(root);
    unsafe {
        libc::killpg(root as i32, libc::SIGTERM);
    }
    for pid in &tree {
        unsafe {
            libc::kill(*pid as i32, libc::SIGTERM);
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if descendant_pids(root).iter().all(|pid| !pid_alive(*pid)) {
            let _ = child.wait();
            info!(pid = root, "stopped managed OpenRGB server");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::killpg(root as i32, libc::SIGKILL);
    }
    for pid in descendant_pids(root) {
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    warn!(
        pid = root,
        "killed managed OpenRGB server after SIGTERM timeout"
    );
}

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub fn wait_for_openrgb(host: &str, port: u16, timeout: Duration) -> bool {
    wait_for_openrgb_backoff(host, port, timeout)
}

/// Retry the SDK port with exponential backoff until `timeout`.
pub fn wait_for_openrgb_backoff(host: &str, port: u16, timeout: Duration) -> bool {
    let start = std::time::Instant::now();
    let mut delay = Duration::from_millis(100);
    while start.elapsed() < timeout {
        if openrgb_listening(host, port) {
            return true;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(1));
    }
    warn!(host, port, "OpenRGB SDK did not become ready");
    false
}
