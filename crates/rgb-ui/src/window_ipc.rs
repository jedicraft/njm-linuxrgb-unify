//! Raise, replace, and delegate control for the rgb-master window.

use crate::instance::{runtime_dir, window_lock_path, ExclusiveLock};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const RAISE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum WindowCommand {
    Ping,
    Raise {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        cooling: bool,
    },
    Open {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        cooling: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowReply {
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingWindowDecision {
    Raise,
    ReplaceStale,
    ReplaceDifferentBinary,
}

pub fn window_socket_path() -> PathBuf {
    runtime_dir().join("rgb-master-ui.window.sock")
}

pub fn tray_socket_path() -> PathBuf {
    runtime_dir().join("rgb-master-ui.tray.sock")
}

pub fn decide_existing_window(same_binary: bool, responded: bool) -> ExistingWindowDecision {
    if !same_binary {
        ExistingWindowDecision::ReplaceDifferentBinary
    } else if !responded {
        ExistingWindowDecision::ReplaceStale
    } else {
        ExistingWindowDecision::Raise
    }
}

pub fn read_holder_pid(path: &Path) -> Option<u32> {
    let raw = fs::read_to_string(path).ok()?;
    raw.trim().parse().ok()
}

pub fn process_exe(pid: u32) -> Option<PathBuf> {
    let link = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let text = link.to_string_lossy();
    let cleaned = text.strip_suffix(" (deleted)").unwrap_or(&text);
    Some(PathBuf::from(cleaned))
}

pub fn exe_was_deleted(pid: u32) -> bool {
    fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|path| path.to_string_lossy().ends_with(" (deleted)"))
        .unwrap_or(false)
}

pub fn same_binary(pid: u32, current: &Path) -> bool {
    if exe_was_deleted(pid) {
        return false;
    }
    let Some(holder) = process_exe(pid) else {
        return false;
    };
    let holder = fs::canonicalize(&holder).unwrap_or(holder);
    let current = fs::canonicalize(current).unwrap_or_else(|_| current.to_path_buf());
    holder == current
}

pub fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub fn terminate_pid(pid: u32) {
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn wait_for_lock_release(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match ExclusiveLock::try_acquire(path) {
            Ok(Some(_)) => return true,
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
    false
}

pub fn send_command(socket: &Path, command: &WindowCommand, timeout: Duration) -> std::io::Result<WindowReply> {
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut writer = stream.try_clone()?;
    let mut encoded = serde_json::to_string(command).unwrap_or_else(|_| "{\"cmd\":\"ping\"}".into());
    encoded.push('\n');
    writer.write_all(encoded.as_bytes())?;
    let mut reader = BufReader::new(stream).take(rgb_core::MAX_IPC_LINE_BYTES as u64 + 1);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "no reply",
        ));
    }
    if line.len() > rgb_core::MAX_IPC_LINE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "window IPC reply exceeds size limit",
        ));
    }
    serde_json::from_str(&line).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub fn ping_socket(socket: &Path, timeout: Duration) -> bool {
    matches!(
        send_command(socket, &WindowCommand::Ping, timeout),
        Ok(reply) if reply.ok
    )
}

#[derive(Debug, Clone, Default)]
pub struct RaisePayload {
    pub token: Option<String>,
    pub cooling: bool,
}

#[derive(Clone, Default)]
pub struct RaiseRequest {
    inner: Arc<Mutex<Option<RaisePayload>>>,
}

impl RaiseRequest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request(&self, token: Option<String>, cooling: bool) {
        *self.inner.lock().unwrap() = Some(RaisePayload { token, cooling });
    }

    pub fn take(&self) -> Option<RaisePayload> {
        self.inner.lock().unwrap().take()
    }
}

pub struct ControlServer {
    stop: Arc<AtomicBool>,
}

impl ControlServer {
    pub fn spawn_window(raise: RaiseRequest) -> std::io::Result<Self> {
        spawn_server(window_socket_path(), move |command| match command {
            WindowCommand::Ping => WindowReply {
                ok: true,
                message: "pong".into(),
            },
            WindowCommand::Raise { token, cooling } | WindowCommand::Open { token, cooling } => {
                raise.request(token, cooling);
                WindowReply {
                    ok: true,
                    message: "raised".into(),
                }
            }
        })
    }

    pub fn spawn_tray(open: Arc<dyn Fn(Option<String>, bool) + Send + Sync>) -> std::io::Result<Self> {
        spawn_server(tray_socket_path(), move |command| match command {
            WindowCommand::Ping => WindowReply {
                ok: true,
                message: "pong".into(),
            },
            WindowCommand::Open { token, cooling } | WindowCommand::Raise { token, cooling } => {
                open(token, cooling);
                WindowReply {
                    ok: true,
                    message: "opening".into(),
                }
            }
        })
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn spawn_server<F>(path: PathBuf, handler: F) -> std::io::Result<ControlServer>
where
    F: Fn(WindowCommand) -> WindowReply + Send + 'static,
{
    remove_stale_socket(&path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    thread::spawn(move || {
        while !stop_thread.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if peer_allowed(&stream) {
                        let _ = handle_client(stream, &handler);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        let _ = fs::remove_file(&path);
    });
    Ok(ControlServer { stop })
}

fn handle_client<F>(stream: UnixStream, handler: &F) -> std::io::Result<()>
where
    F: Fn(WindowCommand) -> WindowReply,
{
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut reader = BufReader::new(stream.try_clone()?).take(rgb_core::MAX_IPC_LINE_BYTES as u64 + 1);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.len() > rgb_core::MAX_IPC_LINE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "window IPC request exceeds size limit",
        ));
    }
    let command: WindowCommand = serde_json::from_str(line.trim()).unwrap_or(WindowCommand::Ping);
    let reply = handler(command);
    let mut encoded = serde_json::to_string(&reply).unwrap_or_else(|_| "{\"ok\":false}".into());
    encoded.push('\n');
    let mut writer = stream;
    writer.write_all(encoded.as_bytes())?;
    Ok(())
}

/// Ask a running window to raise. Returns true when it acknowledged.
pub fn raise_running_window(token: Option<String>, timeout: Duration) -> bool {
    raise_running_window_tab(token, false, timeout)
}

pub fn raise_running_window_tab(token: Option<String>, cooling: bool, timeout: Duration) -> bool {
    matches!(
        send_command(
            &window_socket_path(),
            &WindowCommand::Raise { token, cooling },
            timeout
        ),
        Ok(reply) if reply.ok
    )
}

pub fn request_tray_open(token: Option<String>, timeout: Duration) -> bool {
    request_tray_open_tab(token, false, timeout)
}

pub fn request_tray_open_tab(token: Option<String>, cooling: bool, timeout: Duration) -> bool {
    matches!(
        send_command(
            &tray_socket_path(),
            &WindowCommand::Open { token, cooling },
            timeout
        ),
        Ok(reply) if reply.ok
    )
}

pub fn pids_holding_lock(path: &Path) -> Vec<u32> {
    let Ok(target) = fs::canonicalize(path) else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|text| text.parse::<u32>().ok()) else {
            continue;
        };
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(link) = fs::read_link(fd.path()) {
                if link == target || link == path {
                    pids.push(pid);
                    break;
                }
            }
        }
    }
    pids
}

fn remove_stale_socket(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("refusing to replace non-socket path {}", path.display()),
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn peer_allowed(stream: &UnixStream) -> bool {
    peer_uid(stream)
        .map(|uid| uid == unsafe { libc::geteuid() } || uid == 0)
        .unwrap_or(false)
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

pub fn inspect_window_holder(current_exe: &Path) -> Option<(u32, ExistingWindowDecision)> {
    if !crate::instance::window_instance_running() {
        return None;
    }
    let pid = read_holder_pid(&window_lock_path()).or_else(|| {
        pids_holding_lock(&window_lock_path())
            .into_iter()
            .find(|pid| *pid != std::process::id())
    })?;
    let same = same_binary(pid, current_exe);
    let responded = ping_socket(&window_socket_path(), RAISE_TIMEOUT);
    Some((pid, decide_existing_window(same, responded)))
}

pub fn replace_window_holder(pid: u32) -> bool {
    terminate_pid(pid);
    wait_for_lock_release(&window_lock_path(), Duration::from_secs(1))
}
