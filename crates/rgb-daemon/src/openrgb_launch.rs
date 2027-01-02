use crate::openrgb_discover::is_ephemeral_mount;
use rgb_openrgb::OpenRgbClient;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{info, warn};

/// OpenRGB 1.0rc2 detector names for the G512/G513 LED interfaces.
/// `046d:c342` is `Logitech G512`; `046d:c33c` is `Logitech G512 RGB`.
pub const G512_OPENRGB_DETECTORS: &[&str] = &["Logitech G512", "Logitech G512 RGB"];

static MANAGED_CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// OpenRGB 1.0rc2 can take 12–25 s to finish HID/I2C detection and bind the SDK.
/// A live launch is never killed just because the port is not ready yet.
pub const OPENRGB_READY_GRACE: Duration = Duration::from_secs(90);

/// OpenRGB needs longer than a few seconds to release HID devices and the SDK port.
pub const OPENRGB_STOP_GRACE: Duration = Duration::from_secs(12);

/// TIME_WAIT on local port 6742 can block OpenRGB's bind for up to about a minute.
pub const OPENRGB_PORT_WAIT: Duration = Duration::from_secs(90);

/// True when `127.0.0.1:port` can be bound without `SO_REUSEADDR`.
///
/// OpenRGB 1.0rc2 binds that way, so a leftover TIME_WAIT on the local port
/// makes this fail even when nothing is listening. Rust's `TcpListener` sets
/// `SO_REUSEADDR` on Unix and would miss that case.
pub fn openrgb_port_bindable(port: u16) -> bool {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return false;
        }
        let addr = libc::sockaddr_in {
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from(std::net::Ipv4Addr::LOCALHOST).to_be(),
            },
            sin_zero: [0; 8],
        };
        let rc = libc::bind(
            fd,
            &addr as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        );
        libc::close(fd);
        rc == 0
    }
}

/// True when the kernel has a LISTEN socket on `port`. This does not open a
/// TCP connection, so OpenRGB never sees a bare probe.
pub fn openrgb_listening(host: &str, port: u16) -> bool {
    let _ = host;
    port_has_listen_socket(port)
}

/// Confirm the SDK with a real handshake. Use this only while waiting for the
/// first ready state, never as a periodic liveness probe.
pub fn openrgb_sdk_ready(host: &str, port: u16) -> bool {
    OpenRgbClient::connect(format!("{host}:{port}")).is_ok()
}

fn port_has_listen_socket(port: u16) -> bool {
    listen_socket_in("/proc/net/tcp", port) || listen_socket_in("/proc/net/tcp6", port)
}

fn listen_socket_in(path: &str, port: u16) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let want = format!("{port:04X}");
    for line in raw.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let Some(local) = cols.nth(1) else {
            continue;
        };
        let Some(_remote) = cols.next() else {
            continue;
        };
        let Some(state) = cols.next() else {
            continue;
        };
        // 0A is TCP_LISTEN.
        if state != "0A" {
            continue;
        }
        let Some((_, port_hex)) = local.rsplit_once(':') else {
            continue;
        };
        if port_hex.eq_ignore_ascii_case(&want) {
            return true;
        }
    }
    false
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

/// Dedicated config directory for the OpenRGB instance rgb-masterd launches.
/// Paths come from `RGB_MASTER_OPENRGB_CONFIG`, then XDG, then `$HOME/.config`.
pub fn managed_openrgb_config_dir() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("RGB_MASTER_OPENRGB_CONFIG") {
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("rgb-master/openrgb"));
        }
    }
    effective_home().map(|home| home.join(".config/rgb-master/openrgb"))
}

/// Build the managed OpenRGB config: copy `sizes.ors` and other settings from
/// the user's OpenRGB directory, then disable the G512 detectors in this copy.
/// The user's own `OpenRGB.json` is never written.
pub fn prepare_managed_openrgb_config() -> anyhow::Result<PathBuf> {
    let managed = managed_openrgb_config_dir()
        .ok_or_else(|| anyhow::anyhow!("could not resolve a managed OpenRGB config directory"))?;
    let user = user_openrgb_config_dir();
    prepare_managed_openrgb_config_in(user.as_deref(), &managed)?;
    Ok(managed)
}

/// Same as [`prepare_managed_openrgb_config`], with explicit directories for tests.
pub fn prepare_managed_openrgb_config_in(
    user_dir: Option<&Path>,
    managed_dir: &Path,
) -> anyhow::Result<()> {
    let _guard = MANAGED_CONFIG_LOCK.lock().unwrap();
    fs::create_dir_all(managed_dir)?;
    if let Some(user_dir) = user_dir {
        let sizes = user_dir.join("sizes.ors");
        if sizes.is_file() {
            fs::copy(&sizes, managed_dir.join("sizes.ors"))?;
        }
    }
    let mut settings = json!({});
    if let Some(user_dir) = user_dir {
        let user_settings = user_dir.join("OpenRGB.json");
        if user_settings.is_file() {
            if let Ok(raw) = fs::read_to_string(&user_settings) {
                if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                    settings = value;
                }
            }
        }
    }
    disable_g512_detectors(&mut settings);
    let encoded = serde_json::to_vec_pretty(&settings)?;
    fs::write(managed_dir.join("OpenRGB.json"), encoded)?;
    Ok(())
}

fn disable_g512_detectors(settings: &mut Value) {
    if !settings.is_object() {
        *settings = json!({});
    }
    let root = settings.as_object_mut().expect("settings object");
    let detectors = root.entry("Detectors").or_insert_with(|| json!({}));
    if !detectors.is_object() {
        *detectors = json!({});
    }
    let detectors = detectors.as_object_mut().expect("Detectors object");
    let map = detectors.entry("detectors").or_insert_with(|| json!({}));
    if !map.is_object() {
        *map = json!({});
    }
    let map = map.as_object_mut().expect("detectors map");
    for name in G512_OPENRGB_DETECTORS {
        map.insert((*name).to_string(), Value::Bool(false));
    }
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
    launched_wall: std::time::SystemTime,
    known_pids: Vec<u32>,
    stderr_tail: Arc<Mutex<Vec<String>>>,
    exit_logged: bool,
}

/// Launch OpenRGB from a resolved binary or AppImage, never a `/tmp/.mount_OpenRG*` leftover.
/// `--config` points at a dedicated rgb-master directory so saved ARGB zone
/// sizes (`sizes.ors`) stay in place and the G512 detectors stay disabled
/// without rewriting the user's OpenRGB GUI settings.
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
        .stderr(Stdio::piped());
    let config_dir = prepare_managed_openrgb_config()?;
    command.arg("--config").arg(&config_dir);
    // Keep the AppImage runtime and AppRun.wrapped in one process group so
    // daemon stop can tear the whole server tree down.
    command.process_group(0);
    let mut child = command.spawn()?;
    let pgid = child.id();
    let stderr_tail = Arc::new(Mutex::new(Vec::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = stderr_tail.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                let mut slot = tail.lock().unwrap();
                slot.push(line);
                if slot.len() > 40 {
                    let extra = slot.len() - 40;
                    slot.drain(0..extra);
                }
            }
        });
    }
    let mut managed = ManagedOpenRgb {
        child,
        pgid,
        binary: path,
        launched_at: Instant::now(),
        launched_wall: std::time::SystemTime::now(),
        known_pids: Vec::new(),
        stderr_tail,
        exit_logged: false,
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

    pub fn launched_for(&self) -> Duration {
        self.launched_at.elapsed()
    }

    pub fn stderr_text(&self) -> String {
        self.stderr_tail.lock().unwrap().join("\n")
    }

    /// Give the stderr helper a moment to copy the child's last lines. A FUSE
    /// failure can otherwise be classified before its message arrives.
    pub fn wait_for_exit_output(&self) {
        let deadline = Instant::now() + Duration::from_millis(300);
        while self.stderr_text().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn exited_with_bind_error(&self) -> bool {
        let text = self.stderr_text();
        // A FUSE mount failure can exit before OpenRGB writes a new log. An
        // older bind-error log must not hide that crash from the relaunch stop.
        if detail_looks_like_fuse_failure(&text) {
            return false;
        }
        let lower = text.to_ascii_lowercase();
        if lower.contains("could not bind") || lower.contains("already being used") {
            return true;
        }
        latest_openrgb_log_has_bind_error(self.launched_wall)
    }

    /// Log the direct child's exit status once. AppImage runtimes often exit
    /// immediately after forking, so this is informational until the launch set dies.
    pub fn log_exit_status(&mut self) {
        if self.exit_logged {
            return;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.exit_logged = true;
                log_openrgb_exit(self.pgid, status, &self.stderr_text());
            }
            Ok(None) => {}
            Err(err) => warn!(error = %err, "could not read OpenRGB exit status"),
        }
    }
}

fn latest_openrgb_log_has_bind_error(launched_wall: std::time::SystemTime) -> bool {
    let dir = managed_openrgb_config_dir().or_else(user_openrgb_config_dir);
    let Some(dir) = dir else {
        return false;
    };
    let logs = dir.join("logs");
    let Ok(entries) = fs::read_dir(logs) else {
        return false;
    };
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(when, _)| modified > *when) {
            newest = Some((modified, path));
        }
    }
    let Some((modified, path)) = newest else {
        return false;
    };
    if !log_belongs_to_launch(modified, launched_wall) {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let tail = text
        .lines()
        .rev()
        .take(40)
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    tail.contains("could not bind") || tail.contains("already being used")
}

/// True when the log was written at or after this launch started. A log from
/// the previous process, even one written a second earlier, is ignored.
pub fn log_belongs_to_launch(
    modified: std::time::SystemTime,
    launched_wall: std::time::SystemTime,
) -> bool {
    modified >= launched_wall
}

fn log_openrgb_exit(pid: u32, status: ExitStatus, stderr: &str) {
    if stderr.is_empty() {
        info!(pid, %status, "managed OpenRGB process exited");
    } else {
        info!(pid, %status, stderr, "managed OpenRGB process exited");
    }
}

/// Restart when every process from our launch is gone and the SDK is not
/// listening. A live launch is never restarted, even after the ready grace.
/// A dead launch does not wait out the grace period: a bind failure must retry
/// once the port is free.
pub fn should_restart_managed_launch(alive: bool, grace_elapsed: bool, listening: bool) -> bool {
    let _ = grace_elapsed;
    !listening && !alive
}

/// A launch that dies before OpenRGB can bind is a quick failure.
/// AppImage FUSE failures exit in well under this window.
pub const OPENRGB_QUICK_FAILURE_WINDOW: Duration = Duration::from_secs(15);
/// Stop relaunching after this many quick failures in a row.
pub const OPENRGB_MAX_QUICK_FAILURES: u32 = 5;
pub const OPENRGB_BACKOFF_START: Duration = Duration::from_secs(1);
pub const OPENRGB_BACKOFF_CAP: Duration = Duration::from_secs(30);

/// Shared with the daemon status path so doctor and the UI can show why
/// OpenRGB stopped being relaunched.
#[derive(Debug, Clone, Default)]
pub struct OpenRgbLaunchStatus {
    pub gave_up: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashLoopDecision {
    pub delay: Duration,
    pub give_up: bool,
    pub quick_failures: u32,
}

/// Exponential backoff for an OpenRGB child that exits quickly or fails to start.
#[derive(Debug, Clone)]
pub struct OpenRgbCrashLoop {
    quick_failures: u32,
    delay: Duration,
    gave_up: bool,
    reason: Option<String>,
}

impl Default for OpenRgbCrashLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenRgbCrashLoop {
    pub fn new() -> Self {
        Self {
            quick_failures: 0,
            delay: OPENRGB_BACKOFF_START,
            gave_up: false,
            reason: None,
        }
    }

    pub fn gave_up(&self) -> bool {
        self.gave_up
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub fn status(&self) -> OpenRgbLaunchStatus {
        OpenRgbLaunchStatus {
            gave_up: self.gave_up,
            reason: self.reason.clone(),
        }
    }

    /// The SDK is up, or the launch survived the quick-failure window.
    pub fn note_healthy(&mut self) {
        self.quick_failures = 0;
        self.delay = OPENRGB_BACKOFF_START;
        self.gave_up = false;
        self.reason = None;
    }

    /// A new child is starting. Drop the previous failure text so doctor and
    /// the UI do not treat a recovery attempt as a finished crash loop.
    pub fn note_launch_started(&mut self) {
        self.reason = None;
    }

    /// Back off after a condition that should keep retrying: the OpenRGB
    /// binary is missing, the spawn failed, or the SDK port was still bound.
    /// These do not count toward the quick-failure stop.
    pub fn note_transient(&mut self, detail: &str) -> Duration {
        self.reason = Some(launch_failure_reason(detail));
        let delay = self.delay;
        self.delay = (self.delay * 2).min(OPENRGB_BACKOFF_CAP);
        delay
    }

    /// Record a launch that exited before it could serve the SDK, or that
    /// failed to start. `lived` is how long the launch set stayed alive.
    pub fn note_failure(&mut self, lived: Duration, detail: &str) -> CrashLoopDecision {
        let quick = lived < OPENRGB_QUICK_FAILURE_WINDOW;
        if quick {
            self.quick_failures = self.quick_failures.saturating_add(1);
        } else {
            self.quick_failures = 0;
        }
        let mut reason = launch_failure_reason(detail);
        if quick && self.quick_failures >= OPENRGB_MAX_QUICK_FAILURES {
            self.gave_up = true;
            reason.push_str(&format!(
                " Stopped relaunching after {} quick failures.",
                self.quick_failures
            ));
            self.reason = Some(reason);
            return CrashLoopDecision {
                delay: self.delay,
                give_up: true,
                quick_failures: self.quick_failures,
            };
        }
        self.reason = Some(reason);
        let delay = self.delay;
        self.delay = (self.delay * 2).min(OPENRGB_BACKOFF_CAP);
        CrashLoopDecision {
            delay,
            give_up: false,
            quick_failures: self.quick_failures,
        }
    }
}

pub fn launch_failure_reason(detail: &str) -> String {
    let detail = detail.trim();
    if detail_looks_like_fuse_failure(detail) {
        "OpenRGB AppImage failed to mount (FUSE). NoNewPrivileges on rgb-master.service blocks the setuid fusermount helper.".to_string()
    } else if detail.is_empty() {
        "OpenRGB exited before the SDK was ready".to_string()
    } else {
        format!("OpenRGB launch failed: {detail}")
    }
}

pub fn detail_looks_like_fuse_failure(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("cannot mount appimage")
        || lower.contains("please check your fuse")
        || lower.contains("fusermount")
        || (lower.contains("fuse") && lower.contains("mount"))
}

/// Processes left over from an earlier launch of this OpenRGB binary or its
/// AppImage mount. Used at daemon startup, when the previous daemon's children
/// may still be dying.
pub fn previous_launch_pids(binary: &Path) -> Vec<u32> {
    let path = binary
        .canonicalize()
        .unwrap_or_else(|_| binary.to_path_buf());
    let needle = path.to_string_lossy();
    let mut mount_dirs = Vec::new();
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let pid: u32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        if pid == std::process::id() {
            continue;
        }
        let cmdline = read_cmdline(pid).unwrap_or_default();
        let exe = process_exe(pid);
        let same_image = !needle.is_empty() && cmdline.contains(needle.as_ref());
        if same_image {
            pids.push(pid);
            if let Some(dir) = exe.as_ref().and_then(|path| mount_dir_from_path(path)) {
                mount_dirs.push(dir);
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
            if pids.contains(&pid) || pid == std::process::id() {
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
    pids.retain(|pid| pid_alive(*pid));
    pids
}

/// Wait until a no-`SO_REUSEADDR` bind to the SDK port succeeds and no leftover
/// process from this OpenRGB binary or mount is alive. Returns false if
/// cancelled or timed out. Logs once while waiting, not on every tick.
pub fn wait_for_openrgb_launch_slot(
    port: u16,
    binary: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> bool {
    let start = Instant::now();
    let mut delay = Duration::from_millis(100);
    let mut logged = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let leftovers = previous_launch_pids(binary);
        if leftovers.is_empty() && openrgb_port_bindable(port) {
            return true;
        }
        if start.elapsed() >= timeout {
            warn!(
                port,
                leftovers = leftovers.len(),
                bindable = openrgb_port_bindable(port),
                "OpenRGB launch slot did not become free"
            );
            return false;
        }
        if !logged {
            info!(
                port,
                leftovers = leftovers.len(),
                "waiting for OpenRGB SDK port to become bindable"
            );
            logged = true;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(2));
    }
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
    let deadline = std::time::Instant::now() + OPENRGB_STOP_GRACE;
    while std::time::Instant::now() < deadline {
        managed.log_exit_status();
        if managed_openrgb_pids(managed)
            .iter()
            .all(|pid| !pid_alive(*pid))
        {
            let status = managed.child.wait().ok();
            if let Some(status) = status {
                log_openrgb_exit(managed.pgid, status, &managed.stderr_text());
            }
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
    let status = managed.child.wait().ok();
    if let Some(status) = status {
        log_openrgb_exit(managed.pgid, status, &managed.stderr_text());
    }
    warn!(
        pid = managed.pgid,
        grace_secs = OPENRGB_STOP_GRACE.as_secs(),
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
    wait_for_openrgb_backoff_until(host, port, timeout, &AtomicBool::new(false))
}

/// Same as [`wait_for_openrgb_backoff`], but returns immediately when `cancel` is set.
pub fn wait_for_openrgb_backoff_until(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: &AtomicBool,
) -> bool {
    let start = std::time::Instant::now();
    let mut delay = Duration::from_millis(100);
    while start.elapsed() < timeout {
        if cancel.load(Ordering::SeqCst) {
            info!(host, port, "OpenRGB readiness wait cancelled");
            return false;
        }
        // Check the listen table first so a down server is not probed at all.
        // Once the port is bound, confirm with one SDK handshake. Dropping the
        // client closes our side first.
        if port_has_listen_socket(port) && openrgb_sdk_ready(host, port) {
            return true;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(1));
    }
    if cancel.load(Ordering::SeqCst) {
        info!(host, port, "OpenRGB readiness wait cancelled");
        return false;
    }
    warn!(host, port, "OpenRGB SDK did not become ready");
    false
}
