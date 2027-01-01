use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct DaemonGuard {
    child: Child,
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_mock_keyboard(root: &Path) {
    let usb = root.join("devices/usb1/1-7/1-7.2");
    let vendor = usb.join("1-7.2:1.1/0003:046D:C33C.0002");
    let input = usb.join("1-7.2:1.0/0003:046D:C33C.0001/input/input4");
    fs::create_dir_all(&vendor).unwrap();
    fs::create_dir_all(&input).unwrap();
    fs::write(usb.join("idVendor"), "046d\n").unwrap();
    fs::write(usb.join("idProduct"), "c33c\n").unwrap();
    fs::write(usb.join("serial"), "0C76315F3931\n").unwrap();
    fs::write(usb.join("product"), "G513 RGB MECHANICAL GAMING KEYBOARD\n").unwrap();
    fs::write(usb.join("1-7.2:1.1/bInterfaceNumber"), "01\n").unwrap();
    fs::write(
        vendor.join("uevent"),
        "HID_ID=0003:0000046D:0000C33C\nHID_NAME=Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
    )
    .unwrap();
    fs::write(
        vendor.join("report_descriptor"),
        [0x06, 0x43, 0xff, 0x85, 0x11, 0x85, 0x12],
    )
    .unwrap();
    fs::create_dir_all(input.join("id")).unwrap();
    fs::write(input.join("id/vendor"), "046d\n").unwrap();
    fs::write(input.join("id/product"), "c33c\n").unwrap();
    fs::write(
        input.join("name"),
        "Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
    )
    .unwrap();
    fs::create_dir_all(input.join("capabilities")).unwrap();
    fs::write(input.join("capabilities/key"), "0 0 0 40000000\n").unwrap();

    let hidraw_class = root.join("class/hidraw");
    fs::create_dir_all(hidraw_class.join("hidraw3")).unwrap();
    symlink(&vendor, hidraw_class.join("hidraw3/device")).unwrap();
    fs::create_dir_all(root.join("dev")).unwrap();
    fs::write(root.join("dev/hidraw3"), []).unwrap();

    let input_class = root.join("class/input");
    fs::create_dir_all(input_class.join("event14")).unwrap();
    symlink(&input, input_class.join("event14/device")).unwrap();
    fs::create_dir_all(root.join("dev/input")).unwrap();
    fs::write(root.join("dev/input/event14"), []).unwrap();
}

fn request(socket: &Path, body: &str) -> String {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line
}

fn wait_for_socket(socket: &Path) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if UnixStream::connect(socket).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("daemon socket {} did not appear", socket.display());
}

#[test]
fn non_preview_echo_press_starts_loop_when_profile_key_differs_from_usb_id() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_mock_keyboard(root);
    let profiles = root.join("profiles");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("default.toml"),
        r#"
name = "default"
[devices.g512]
id = "usb:046d:c33c"
name = "Logitech G512 RGB"
backend = "g512"
[devices.g512.match_by]
name = "G513 RGB MECHANICAL GAMING KEYBOARD"
vid = "046d"
pid = "c33c"
[devices.g512.effect]
type = "static"
color = { r = 90, g = 35, b = 120 }
"#,
    )
    .unwrap();
    let socket = root.join("rgb-master.sock");
    let config = root.join("config.toml");
    fs::write(
        &config,
        format!(
            "socket_path = \"{}\"\nprofile_dir = \"{}\"\nopenrgb_host = \"127.0.0.1\"\nopenrgb_port = 1\nmanage_openrgb = false\nlianli_socket = \"{}\"\n",
            socket.display(),
            profiles.display(),
            root.join("missing-lianli.sock").display()
        ),
    )
    .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_rgb-masterd"))
        .arg("--config")
        .arg(&config)
        .arg("--socket")
        .arg(&socket)
        .arg("--profile-dir")
        .arg(&profiles)
        .arg("--no-openrgb-launch")
        .env("RGB_MASTER_HIDRAW_CLASS", root.join("class/hidraw"))
        .env("RGB_MASTER_INPUT_CLASS", root.join("class/input"))
        .env("RGB_MASTER_DEV_ROOT", root.join("dev"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _daemon = DaemonGuard { child };
    wait_for_socket(&socket);

    let devices = request(&socket, r#"{"method":"devices"}"#);
    assert!(
        devices.contains("usb:046d:c33c:0C76315F3931"),
        "discovered keyboard id must include the serial, got {devices}"
    );

    let set = request(
        &socket,
        r##"{"method":"set-keyboard","params":{"device":"usb:046d:c33c:0C76315F3931","preview":false,"generation":0,"effect":{"type":"echo-press","fade_ms":700,"press_color":{"r":255,"g":255,"b":0},"random_color":false,"fill":{"r":90,"g":35,"b":120}}}}"##,
    );
    assert!(set.contains("\"status\":\"ok\""), "{set}");
    assert!(
        !set.contains("\"ok\":false"),
        "non-preview echo-press must start the reactive loop, got {set}"
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut stats = String::new();
    while Instant::now() < deadline {
        stats = request(&socket, r#"{"method":"keyboard-stats"}"#);
        if stats.contains("\"running\":true")
            && stats.contains("hidraw3")
            && stats.contains("event14")
        {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        stats.contains("\"running\":true"),
        "reactive loop must be running after non-preview echo-press, got {stats}"
    );
    assert!(
        stats.contains("hidraw3"),
        "loop must open the mock hidraw node, got {stats}"
    );
    assert!(
        stats.contains("event14"),
        "loop must open the mock evdev node, got {stats}"
    );

    let live = request(&socket, r#"{"method":"state"}"#);
    assert!(
        live.contains("echo-press"),
        "live keyboard effect must be echo-press, got {live}"
    );
}

fn start_keyboard_daemon(
    root: &Path,
    socket: &Path,
    profiles: &Path,
    config: &Path,
) -> DaemonGuard {
    let child = Command::new(env!("CARGO_BIN_EXE_rgb-masterd"))
        .arg("--config")
        .arg(config)
        .arg("--socket")
        .arg(socket)
        .arg("--profile-dir")
        .arg(profiles)
        .arg("--no-openrgb-launch")
        .env("RGB_MASTER_HIDRAW_CLASS", root.join("class/hidraw"))
        .env("RGB_MASTER_INPUT_CLASS", root.join("class/input"))
        .env("RGB_MASTER_DEV_ROOT", root.join("dev"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for_socket(socket);
    DaemonGuard { child }
}

#[test]
fn echo_press_persists_across_daemon_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_mock_keyboard(root);
    let profiles = root.join("profiles");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("default.toml"),
        r#"
name = "default"
[devices.g512]
id = "usb:046d:c33c"
name = "Logitech G512 RGB"
backend = "g512"
[devices.g512.match_by]
name = "G513 RGB MECHANICAL GAMING KEYBOARD"
vid = "046d"
pid = "c33c"
[devices.g512.effect]
type = "static"
color = { r = 90, g = 35, b = 120 }
"#,
    )
    .unwrap();
    let socket = root.join("rgb-master.sock");
    let config = root.join("config.toml");
    fs::write(
        &config,
        format!(
            "socket_path = \"{}\"\nprofile_dir = \"{}\"\nopenrgb_host = \"127.0.0.1\"\nopenrgb_port = 1\nmanage_openrgb = false\nlianli_socket = \"{}\"\n",
            socket.display(),
            profiles.display(),
            root.join("missing-lianli.sock").display()
        ),
    )
    .unwrap();

    {
        let _daemon = start_keyboard_daemon(root, &socket, &profiles, &config);
        thread::sleep(Duration::from_millis(300));
        let set = request(
            &socket,
            r##"{"method":"set-keyboard","params":{"device":"usb:046d:c33c:0C76315F3931","preview":true,"generation":0,"effect":{"type":"echo-press","fade_ms":650,"press_color":{"r":255,"g":255,"b":0},"random_color":true,"fill":{"r":90,"g":35,"b":120},"colors":{"w":{"r":0,"g":180,"b":255}}}}}"##,
        );
        assert!(set.contains("\"status\":\"ok\""), "{set}");

        let profile_path = profiles.join("default.toml");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saved = String::new();
        while Instant::now() < deadline {
            saved = fs::read_to_string(&profile_path).unwrap_or_default();
            if saved.contains("echo-press") {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            saved.contains("echo-press"),
            "committed echo-press must persist to the active profile, got {saved}"
        );
        assert!(
            saved.contains("[devices.g512]"),
            "persist must keep the g512 profile key, got {saved}"
        );
        assert!(
            saved.contains("vid = \"046d\"") && saved.contains("pid = \"c33c\""),
            "persist must keep match_by, got {saved}"
        );
        assert_eq!(
            saved.matches("backend = \"g512\"").count(),
            1,
            "persist must not duplicate the keyboard entry, got {saved}"
        );
        assert!(
            saved.contains("random_color = true") && saved.contains("fade_ms = 650"),
            "reactive options must round-trip, got {saved}"
        );
        assert!(
            saved.contains("[devices.g512.keyboard.keys.w]")
                || saved.contains("[devices.g512.effect.colors.w]"),
            "per-key base layer must persist, got {saved}"
        );
        assert!(
            saved.contains("r = 0") && saved.contains("g = 180") && saved.contains("b = 255"),
            "per-key W color must persist, got {saved}"
        );
    }

    let _daemon = start_keyboard_daemon(root, &socket, &profiles, &config);
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut live = String::new();
    let mut stats = String::new();
    while Instant::now() < deadline {
        live = request(&socket, r#"{"method":"state"}"#);
        stats = request(&socket, r#"{"method":"keyboard-stats"}"#);
        if live.contains("echo-press") && stats.contains("\"running\":true") {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        live.contains("echo-press"),
        "restarted daemon must load echo-press from the active profile, got {live}"
    );
    assert!(
        stats.contains("\"running\":true"),
        "reactive loop must start after restart, got {stats}"
    );
}
