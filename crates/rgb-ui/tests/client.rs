use rgb_core::color::Rgb;
use rgb_core::ipc::DaemonRequest;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbZone, Packet, HEADER_LEN, MAGIC,
};
use rgb_ui::Client;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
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

fn dummy_controller() -> OpenRgbController {
    OpenRgbController {
        index: 0,
        device_type: 1,
        name: "OpenRGB Dummy Device".into(),
        vendor: "OpenRGB".into(),
        description: "Debug".into(),
        version: "1".into(),
        serial: "DUMMY".into(),
        location: "Dummy".into(),
        active_mode: 0,
        modes: vec![
            sample_mode("Static", Rgb::DEFAULT_PURPLE),
            sample_mode("Direct", Rgb::DEFAULT_PURPLE),
            sample_mode("Off", Rgb::BLACK),
        ],
        zones: vec![OpenRgbZone {
            name: "Dummy Zone".into(),
            zone_type: 1,
            leds_min: 1,
            leds_max: 1,
            leds_count: 1,
        }],
        leds: vec!["LED 1".into()],
        colors: vec![Rgb::DEFAULT_PURPLE],
    }
}

fn spawn_mock_openrgb(port_slot: &std::sync::Arc<std::sync::Mutex<u16>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    *port_slot.lock().unwrap() = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                stream.set_read_timeout(Some(Duration::from_secs(8))).ok();
                loop {
                    let mut header = [0u8; HEADER_LEN];
                    if stream.read_exact(&mut header).is_err() {
                        break;
                    }
                    if &header[0..4] != MAGIC {
                        break;
                    }
                    let device_id = u32::from_le_bytes(header[4..8].try_into().unwrap());
                    let packet_id = u32::from_le_bytes(header[8..12].try_into().unwrap());
                    let size = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
                    let mut payload = vec![0u8; size];
                    if size > 0 && stream.read_exact(&mut payload).is_err() {
                        break;
                    }
                    match packet_id {
                        40 => {
                            let pkt = Packet::new(0, 40, 5u32.to_le_bytes().to_vec());
                            let _ = stream.write_all(&pkt.encode());
                        }
                        50 => {}
                        0 => {
                            let pkt = Packet::new(0, 0, 1u32.to_le_bytes().to_vec());
                            let _ = stream.write_all(&pkt.encode());
                        }
                        1 => {
                            let payload = encode_controller_data(&dummy_controller(), 5);
                            let pkt = Packet::new(device_id, 1, payload);
                            let _ = stream.write_all(&pkt.encode());
                        }
                        _ => {}
                    }
                }
            });
        }
    });
}

fn daemon_bin() -> PathBuf {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_rgb-masterd") {
        return PathBuf::from(path);
    }
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    dir.pop();
    dir.pop();
    let candidate = dir.join("target/debug/rgb-masterd");
    if !candidate.is_file() {
        let status = Command::new("cargo")
            .args(["build", "-p", "rgb-daemon", "--quiet"])
            .status()
            .expect("build rgb-masterd");
        assert!(status.success(), "failed to build rgb-masterd");
    }
    candidate
}

fn wait_for_socket(socket: &Path) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if UnixStream::connect(socket).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("daemon socket {} did not appear", socket.display());
}

#[test]
fn ui_client_drives_daemon_against_openrgb_mock() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let profiles = dir.path().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("default.toml"),
        "name = \"default\"\n[devices.dummy]\nid = \"dummy\"\nbackend = \"open-rgb\"\n[devices.dummy.effect]\ntype = \"static\"\ncolor = { r = 90, g = 35, b = 120 }\n",
    )
    .unwrap();

    let port = std::sync::Arc::new(std::sync::Mutex::new(0u16));
    spawn_mock_openrgb(&port);
    thread::sleep(Duration::from_millis(50));
    let openrgb_port = *port.lock().unwrap();

    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "socket_path = \"{}\"\nprofile_dir = \"{}\"\nopenrgb_host = \"127.0.0.1\"\nopenrgb_port = {openrgb_port}\nmanage_openrgb = false\nlianli_socket = \"{}\"\n",
            socket.display(),
            profiles.display(),
            dir.path().join("missing-lianli.sock").display()
        ),
    )
    .unwrap();

    let child = Command::new(daemon_bin())
        .arg("--config")
        .arg(&config)
        .arg("--socket")
        .arg(&socket)
        .arg("--profile-dir")
        .arg(&profiles)
        .arg("--no-openrgb-launch")
        .arg("--no-apply")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = DaemonGuard { child };
    wait_for_socket(&socket);

    let client = Client::new(&socket);
    let state = client.state().expect("state");
    assert!(
        state.devices.iter().any(|d| d.name.contains("Dummy")),
        "expected dummy OpenRGB device, got {:?}",
        state.devices
    );
    let device = state
        .devices
        .iter()
        .find(|d| d.name.contains("Dummy"))
        .unwrap();
    assert!(
        device.modes.iter().any(|m| m.eq_ignore_ascii_case("Static")),
        "dummy device should report Static: {:?}",
        device.modes
    );

    let modes = client.list_modes(device.id.as_str()).expect("list-modes");
    assert!(!modes.modes.is_empty());

    client
        .set_color(device.id.as_str(), "#00FF00", Some("Dummy Zone"))
        .expect("set zone color");
    client.sync_all("#112233").expect("sync-all");
    client.brightness(50).expect("brightness");
    client.all_off().expect("all-off");
    client.all_on().expect("all-on");
    client.save_profile("night", None).expect("save-profile");
    assert!(profiles.join("night.toml").is_file());

    let listed = client
        .request(&DaemonRequest::ListProfiles)
        .expect("list-profiles");
    let names = listed
        .get("profiles")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(names.iter().any(|n| n.as_str() == Some("night")));

    client.apply("night").expect("activate saved profile");

    // Keep the unused import path honest if the daemon writes a response line.
    let mut stream = UnixStream::connect(&socket).unwrap();
    stream.write_all(b"{\"method\":\"status\"}\n").unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"status\":\"ok\""), "{line}");
}
