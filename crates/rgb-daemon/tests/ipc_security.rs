use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn control_socket_is_owner_only_and_rejects_oversized_lines() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "socket_path = \"{}\"\nprofile_dir = \"{}\"\nmanage_openrgb = false\nstartup_retry_secs = 60\n",
            socket.display(),
            dir.path().join("profiles").display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("profiles")).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_rgb-masterd"))
        .arg("--config")
        .arg(&config)
        .arg("--socket")
        .arg(&socket)
        .arg("--profile-dir")
        .arg(dir.path().join("profiles"))
        .arg("--no-apply")
        .arg("--no-openrgb-launch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if socket.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let mut stream = UnixStream::connect(&socket).unwrap();
    let huge = format!("{}\n", "x".repeat(rgb_core::MAX_IPC_LINE_BYTES + 8));
    let _ = stream.write_all(huge.as_bytes());
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let _ = reader.read_line(&mut line);
    assert!(
        line.is_empty() || line.contains("error") || line.contains("size"),
        "oversized request should not be accepted: {line}"
    );

    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .write_all(br#"{"method":"status"}"#)
        .unwrap();
    stream.write_all(b"\n").unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"status\":\"ok\""), "{line}");

    let _ = child.kill();
    let _ = child.wait();
}
