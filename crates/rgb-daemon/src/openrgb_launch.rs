use crate::openrgb_discover::is_ephemeral_mount;
use std::fs;
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// OpenRGB 1.0rc2 can take 12–25 s to finish HID/I2C detection and bind the SDK.
/// Never restart a launch before this grace period.
pub const OPENRGB_READY_GRACE: Duration = Duration::from_secs(90);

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
    scan_openrgb_processes(cmdline_looks_like_openrgb)
}

/// OpenRGB server processes only. The type-2 AppImage runtime holds the FUSE
/// mount and is not a second SDK server.
pub fn running_openrgb_servers() -> Vec<OpenRgbProcess> {
    scan_openrgb_processes(cmdline_is_openrgb_server)
}

fn scan_openrgb_processes(pred: fn(&str) -> bool) -> Vec<OpenRgbProcess> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let pid: u32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let Some(cmdline) = read_cmdline(pid) else {
            continue;
        };
        if pred(&cmdline) {
            found.push(OpenRgbProcess { pid, cmdline });
        }
    }
    found
}

fn read_cmdline(pid: u32) -> Option<String> {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.split(|b| *b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub fn gui_without_sdk_reason(host: &str, port: u16) -> Option<String> {
    gui_without_sdk_reason_excluding(host, port, None)
}

pub fn gui_without_sdk_reason_excluding(
    host: &str,
    port: u16,
    managed: Option<&ManagedOpenRgb>,
) -> Option<String> {
    if openrgb_listening(host, port) {
        return None;
    }
    let processes = foreign_openrgb_servers(managed);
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

/// OpenRGB instance started by this daemon.
pub struct ManagedOpenRgb {
    pub child: Child,
    pub pgid: u32,
    pub binary: PathBuf,
    pub launched_at: Instant,
    known_pids: Vec<u32>,
}

/// Launch OpenRGB from a resolved binary or AppImage, never a `/tmp/.mount_OpenRG*` leftover.
/// `--config` points at the invoking user's OpenRGB directory so saved ARGB zone
/// sizes (`sizes.ors`) and detector settings stay in place.
pub fn launch_openrgb(binary: &Path, port: u16) -> anyhow::Result<ManagedOpenRgb> {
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
    if !foreign_openrgb_servers(None).is_empty() {
        anyhow::bail!(
            "refusing to launch a second OpenRGB instance while another OpenRGB server is already running"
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
    let pgid = child.id();
    let mut managed = ManagedOpenRgb {
        child,
        pgid,
        binary: path,
        launched_at: Instant::now(),
        known_pids: Vec::new(),
    };
    managed.refresh_known_pids();
    Ok(managed)
}

impl ManagedOpenRgb {
    /// Reap the direct child if it already exited. AppImage runtimes often fork
    /// and exit while `AppRun.wrapped` and the mount holder stay alive.
    pub fn reap_direct_child(&mut self) {
        let _ = self.child.try_wait();
    }

    pub fn refresh_known_pids(&mut self) {
        for pid in managed_openrgb_pids(self) {
            if !self.known_pids.contains(&pid) {
                self.known_pids.push(pid);
            }
        }
        self.known_pids.retain(|pid| pid_alive(*pid));
    }

    /// True while any process from this launch is still alive.
    pub fn launch_set_alive(&mut self) -> bool {
        self.reap_direct_child();
        self.refresh_known_pids();
        if self.known_pids.iter().any(|pid| pid_alive(*pid)) {
            return true;
        }
        managed_openrgb_pids(self).into_iter().any(pid_alive)
    }

    pub fn ready_grace_elapsed(&self) -> bool {
        self.launched_at.elapsed() >= OPENRGB_READY_GRACE
    }
}

/// Restart only when every process from our launch is gone and the SDK has had
/// at least [`OPENRGB_READY_GRACE`] to bind. A live launch is never killed just
/// because the port is not ready yet.
pub fn should_restart_managed_launch(alive: bool, grace_elapsed: bool, listening: bool) -> bool {
    !listening && !alive && grace_elapsed
}

pub fn foreign_openrgb_servers(managed: Option<&ManagedOpenRgb>) -> Vec<OpenRgbProcess> {
    let ours = managed.map(managed_openrgb_pids).unwrap_or_default();
    running_openrgb_servers()
        .into_iter()
        .filter(|process| !ours.contains(&process.pid))
        .collect()
}

/// True for OpenRGB binaries, AppImages, and the AppImage runtime children
/// (`AppRun` / `AppRun.wrapped` under `/tmp/.mount_OpenRG*`).
pub fn cmdline_looks_like_openrgb(cmdline: &str) -> bool {
    cmdline_is_openrgb_runtime(cmdline) || cmdline_is_openrgb_server(cmdline)
}

fn cmdline_argv0_base(cmdline: &str) -> String {
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(argv0)
        .to_ascii_lowercase()
}

/// Type-2 AppImage runtime. It holds the FUSE mount; `AppRun.wrapped` depends on it.
pub fn cmdline_is_openrgb_runtime(cmdline: &str) -> bool {
    let base = cmdline_argv0_base(cmdline);
    base.contains("openrgb") && base.ends_with(".appimage")
}

/// The process that actually serves the SDK: `openrgb` or `AppRun.wrapped`.
pub fn cmdline_is_openrgb_server(cmdline: &str) -> bool {
    if cmdline_is_openrgb_runtime(cmdline) {
        return false;
    }
    let base = cmdline_argv0_base(cmdline);
    if base == "openrgb" || base.starts_with("openrgb.") {
        return true;
    }
    let lower = cmdline.to_ascii_lowercase();
    (base == "apprun" || base == "apprun.wrapped") && lower.contains(".mount_openrg")
}

pub fn process_group_id(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.rfind(')')?;
    let rest = stat.get(end + 2..)?;
    rest.split_whitespace().nth(2)?.parse().ok()
}

fn process_exe(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

fn mount_dir_from_path(path: &Path) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    let marker = "/.mount_OpenRG";
    let idx = text.find(marker)?;
    let start = idx + 1;
    let rest = &text[start..];
    let end = rest.find('/').unwrap_or(rest.len());
    Some(PathBuf::from(&text[..start + end]))
}

/// PIDs that belong to this daemon's OpenRGB launch, including the reparented
/// AppImage runtime that holds the FUSE mount.
pub fn managed_openrgb_pids(managed: &ManagedOpenRgb) -> Vec<u32> {
    let mut mount_dirs = Vec::new();
    let mut pids = Vec::new();
    let binary = managed.binary.to_string_lossy();
    let Ok(entries) = fs::read_dir("/proc") else {
        return vec![managed.child.id()];
    };
    for entry in entries.flatten() {
        let pid: u32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let cmdline = read_cmdline(pid).unwrap_or_default();
        let exe = process_exe(pid);
        let in_group = process_group_id(pid) == Some(managed.pgid)
            && pid != std::process::id()
            && (cmdline_looks_like_openrgb(&cmdline)
                || exe
                    .as_ref()
                    .is_some_and(|path| mount_dir_from_path(path).is_some()));
        let same_image = !binary.is_empty() && cmdline.contains(binary.as_ref());
        if in_group || same_image {
            pids.push(pid);
            if let Some(exe) = exe.as_ref().and_then(|path| mount_dir_from_path(path)) {
                mount_dirs.push(exe);
            }
            if let Some(dir) =
                mount_dir_from_path(Path::new(cmdline.split_whitespace().next().unwrap_or("")))
            {
                mount_dirs.push(dir);
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let pid: u32 = match entry.file_name().to_string_lossy().parse() {
                Ok(pid) => pid,
                Err(_) => continue,
            };
            if pids.contains(&pid) {
                continue;
            }
            let cmdline = read_cmdline(pid).unwrap_or_default();
            let exe = process_exe(pid);
            let under_mount = mount_dirs.iter().any(|dir| {
                cmdline.contains(&*dir.to_string_lossy())
                    || exe.as_ref().is_some_and(|path| path.starts_with(dir))
            });
            if under_mount {
                pids.push(pid);
            }
        }
    }
    if pids.is_empty() {
        pids.push(managed.child.id());
    }
    pids
}

/// Stop an OpenRGB server this daemon started, including the reparented
/// AppImage runtime. Foreign OpenRGB instances are left alone.
pub fn stop_managed_openrgb(managed: &mut ManagedOpenRgb) {
    let pids = managed_openrgb_pids(managed);
    unsafe {
        libc::killpg(managed.pgid as i32, libc::SIGTERM);
    }
    for pid in &pids {
        unsafe {
            libc::kill(*pid as i32, libc::SIGTERM);
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if managed_openrgb_pids(managed)
            .iter()
            .all(|pid| !pid_alive(*pid))
        {
            let _ = managed.child.wait();
            info!(pid = managed.pgid, "stopped managed OpenRGB server");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::killpg(managed.pgid as i32, libc::SIGKILL);
    }
    for pid in managed_openrgb_pids(managed) {
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    let _ = managed.child.kill();
    let _ = managed.child.wait();
    warn!(
        pid = managed.pgid,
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
