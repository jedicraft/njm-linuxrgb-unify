//! Launch the real control window for a few frames and fail if wgpu panics.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn control_window_renders_a_few_frames_without_panicking() {
    let _display = HeadlessDisplay::start();
    let socket =
        std::env::temp_dir().join(format!("rgb-master-ui-smoke-{}.sock", std::process::id()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_rgb-master-ui"))
        .args([
            "--window",
            "--demo",
            "--smoke-frames",
            "8",
            "--socket",
            socket.to_str().unwrap(),
        ])
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("RUST_BACKTRACE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rgb-master-ui --window");

    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait for rgb-master-ui") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("rgb-master-ui --window did not exit after smoke frames");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let combined = format!(
        "{}{}",
        stdout_thread.join().unwrap_or_default(),
        stderr_thread.join().unwrap_or_default()
    );
    assert!(
        !combined.contains("panicked") && !combined.contains("No wgpu backend feature"),
        "rgb-master-ui panicked:\n{combined}"
    );
    assert!(
        status.success(),
        "rgb-master-ui --window exited {status}:\n{combined}"
    );
    assert!(
        combined.contains("smoke frames rendered"),
        "window exited before rendering smoke frames:\n{combined}"
    );
}

struct HeadlessDisplay {
    child: Option<std::process::Child>,
}

impl HeadlessDisplay {
    fn start() -> Self {
        if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return Self { child: None };
        }
        let display = format!(":{}", 90 + (std::process::id() % 10));
        let child = Command::new("Xvfb")
            .args([&display, "-screen", "0", "1280x860x24", "-nolisten", "tcp"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|err| {
                panic!("no DISPLAY and Xvfb failed to start ({err}); install xvfb for the window smoke test")
            });
        std::thread::sleep(Duration::from_millis(400));
        std::env::set_var("DISPLAY", &display);
        Self { child: Some(child) }
    }
}

impl Drop for HeadlessDisplay {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
