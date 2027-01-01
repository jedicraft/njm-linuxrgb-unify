use rgb_ui::window_ipc::{
    decide_existing_window, ping_socket, read_holder_pid, same_binary, send_command,
    terminate_pid, wait_for_lock_release, ExistingWindowDecision, WindowCommand,
};
use rgb_ui::ExclusiveLock;
use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

struct Holder {
    child: Child,
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_lock_holder(lock: &Path, socket: Option<&Path>, respond: bool) -> Holder {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg("hold_lock_helper")
        .env("RGB_MASTER_TEST_HOLD_LOCK", lock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(socket) = socket {
        command.env("RGB_MASTER_TEST_HOLD_SOCK", socket);
        if respond {
            command.env("RGB_MASTER_TEST_HOLD_REPLY", "1");
        }
    }
    Holder {
        child: command.spawn().unwrap(),
    }
}

fn spawn_foreign_holder(lock: &Path) -> Holder {
    let script = format!(
        "import fcntl, os, time\nf=open({lock:?}, 'w')\nfcntl.flock(f, fcntl.LOCK_EX)\nf.write(str(os.getpid())+'\\n')\nf.flush()\ntime.sleep(30)\n",
        lock = lock.display().to_string()
    );
    Holder {
        child: Command::new("python3")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    }
}

fn wait_for_pid(lock: &Path) -> u32 {
    for _ in 0..50 {
        if let Some(pid) = read_holder_pid(lock) {
            return pid;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("lock holder never wrote a pid");
}

#[test]
fn hold_lock_helper() {
    let Ok(lock) = std::env::var("RGB_MASTER_TEST_HOLD_LOCK") else {
        return;
    };
    let lock = PathBuf::from(lock);
    let held = ExclusiveLock::try_acquire(&lock).unwrap();
    assert!(held.is_some());
    let _listener = std::env::var("RGB_MASTER_TEST_HOLD_SOCK").ok().map(|socket| {
        let path = PathBuf::from(socket);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let respond = std::env::var("RGB_MASTER_TEST_HOLD_REPLY").ok().as_deref() == Some("1");
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                if !respond {
                    continue;
                }
                use std::io::{BufRead, BufReader, Write};
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let _ = stream.write_all(b"{\"ok\":true,\"message\":\"pong\"}\n");
            }
        });
        path
    });
    thread::sleep(Duration::from_secs(30));
}

#[test]
fn stale_lock_without_reply_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("window.lock");
    let sock = dir.path().join("window.sock");
    let holder = spawn_lock_holder(&lock, Some(&sock), false);
    let pid = wait_for_pid(&lock);
    assert!(same_binary(pid, &std::env::current_exe().unwrap()));
    assert!(!ping_socket(&sock, Duration::from_millis(200)));
    assert_eq!(
        decide_existing_window(true, false),
        ExistingWindowDecision::ReplaceStale
    );
    terminate_pid(pid);
    assert!(wait_for_lock_release(&lock, Duration::from_secs(1)));
    drop(holder);
}

#[test]
fn different_binary_holder_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("window.lock");
    let holder = spawn_foreign_holder(&lock);
    let pid = wait_for_pid(&lock);
    assert!(!same_binary(pid, &std::env::current_exe().unwrap()));
    assert_eq!(
        decide_existing_window(false, false),
        ExistingWindowDecision::ReplaceDifferentBinary
    );
    terminate_pid(pid);
    assert!(wait_for_lock_release(&lock, Duration::from_secs(1)));
    drop(holder);
}

#[test]
fn responding_same_binary_is_raised() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("window.lock");
    let sock = dir.path().join("window.sock");
    let holder = spawn_lock_holder(&lock, Some(&sock), true);
    let pid = wait_for_pid(&lock);
    assert!(same_binary(pid, &std::env::current_exe().unwrap()));
    let mut replied = false;
    for _ in 0..25 {
        if ping_socket(&sock, Duration::from_millis(200)) {
            replied = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(replied);
    let reply = send_command(
        &sock,
        &WindowCommand::Raise {
            token: None,
            cooling: false,
        },
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(reply.ok);
    assert_eq!(
        decide_existing_window(true, true),
        ExistingWindowDecision::Raise
    );
    drop(holder);
}
