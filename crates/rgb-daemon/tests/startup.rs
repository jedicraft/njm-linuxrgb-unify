use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn control_socket_is_available_before_backends_settle() {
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
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(3) {
        if UnixStream::connect(&socket).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "control socket was not ready within 3 seconds");

    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .write_all(b"{\"method\":\"status\"}\n")
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"status\":\"ok\""), "{line}");
    assert!(line.contains("backends"), "{line}");

    let _ = child.kill();
    let _ = child.wait();
}
