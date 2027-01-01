use rgb_core::color::Rgb;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbZone, Packet, HEADER_LEN, MAGIC,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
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

fn aura_like_controller() -> OpenRgbController {
    let leds: Vec<String> = (0..261).map(|i| format!("LED {i}")).collect();
    OpenRgbController {
        index: 0,
        device_type: 1,
        name: "ASUS ROG MAXIMUS Z790 DARK HERO".into(),
        vendor: "ASUS".into(),
        description: "Aura".into(),
        version: "1".into(),
        serial: "BOARD".into(),
        location: "HID: /dev/hidraw6".into(),
        active_mode: 0,
        modes: vec![
            sample_mode("Static", Rgb::DEFAULT_PURPLE),
            sample_mode("Direct", Rgb::DEFAULT_PURPLE),
            sample_mode("Off", Rgb::BLACK),
        ],
        zones: vec![OpenRgbZone {
            name: "Aura Mainboard".into(),
            zone_type: 1,
            leds_min: 1,
            leds_max: 261,
            leds_count: 261,
        }],
        colors: vec![Rgb::DEFAULT_PURPLE; 261],
        leds,
    }
}

fn spawn_delayed_mock(delay: Duration) -> (u16, Arc<Mutex<OpenRgbController>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(aura_like_controller()));
    let thread_state = state.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let state = thread_state.clone();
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
                    thread::sleep(delay);
                    match packet_id {
                        40 => {
                            let pkt = Packet::new(0, 40, 5u32.to_le_bytes().to_vec());
                            let _ = stream.write_all(&pkt.encode());
                        }
                        0 => {
                            let pkt = Packet::new(0, 0, 1u32.to_le_bytes().to_vec());
                            let _ = stream.write_all(&pkt.encode());
                        }
                        1 => {
                            let controller = state.lock().unwrap().clone();
                            let payload = encode_controller_data(&controller, 5);
                            let pkt = Packet::new(device_id, 1, payload);
                            let _ = stream.write_all(&pkt.encode());
                        }
                        1101 => apply_mock_update_mode(&state, &payload),
                        1050 => apply_mock_update_leds(&state, &payload),
                        _ => {}
                    }
                }
            });
        }
    });
    thread::sleep(Duration::from_millis(40));
    (port, state)
}

fn apply_mock_update_mode(state: &Arc<Mutex<OpenRgbController>>, payload: &[u8]) {
    if payload.len() < 8 {
        return;
    }
    let mut controller = state.lock().unwrap();
    let mode_idx = i32::from_le_bytes(payload[4..8].try_into().unwrap());
    if mode_idx >= 0 && (mode_idx as usize) < controller.modes.len() {
        controller.active_mode = mode_idx;
    }
    if let Some(color) = first_mode_color(&payload[8..]) {
        controller.colors = vec![color; controller.colors.len().max(1)];
        if let Some(mode) = controller.modes.get_mut(mode_idx.max(0) as usize) {
            mode.colors = vec![color];
        }
    }
}

fn apply_mock_update_leds(state: &Arc<Mutex<OpenRgbController>>, payload: &[u8]) {
    if payload.len() < 6 {
        return;
    }
    let count = u16::from_le_bytes(payload[4..6].try_into().unwrap()) as usize;
    let mut colors = Vec::new();
    for i in 0..count {
        let off = 6 + i * 4;
        if off + 3 <= payload.len() {
            colors.push(Rgb::from_openrgb_u32(u32::from_le_bytes(
                payload[off..off + 4].try_into().unwrap(),
            )));
        }
    }
    if !colors.is_empty() {
        state.lock().unwrap().colors = colors;
    }
}

fn first_mode_color(mode_bytes: &[u8]) -> Option<Rgb> {
    if mode_bytes.len() < 2 {
        return None;
    }
    let name_len = u16::from_le_bytes(mode_bytes[0..2].try_into().ok()?) as usize;
    let mut ptr = 2 + name_len;
    ptr += 4 * 12;
    if ptr + 2 > mode_bytes.len() {
        return None;
    }
    let num_colors = u16::from_le_bytes(mode_bytes[ptr..ptr + 2].try_into().ok()?) as usize;
    ptr += 2;
    if num_colors == 0 || ptr + 4 > mode_bytes.len() {
        return None;
    }
    let value = u32::from_le_bytes(mode_bytes[ptr..ptr + 4].try_into().ok()?);
    Some(Rgb::from_openrgb_u32(value))
}

fn start_daemon_with_profile(dir: &Path, socket: &Path, port: u16, profile: &str) -> DaemonGuard {
    let profiles = dir.join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(profiles.join("default.toml"), profile).unwrap();
    let config = dir.join("config.toml");
    std::fs::write(
        &config,
        format!(
            "socket_path = \"{}\"\nprofile_dir = \"{}\"\nopenrgb_host = \"127.0.0.1\"\nopenrgb_port = {port}\nmanage_openrgb = false\nlianli_socket = \"{}\"\n",
            socket.display(),
            profiles.display(),
            dir.join("missing-lianli.sock").display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rgb-masterd"))
        .arg("--config")
        .arg(&config)
        .arg("--socket")
        .arg(socket)
        .arg("--profile-dir")
        .arg(&profiles)
        .arg("--no-openrgb-launch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for_socket(socket);
    DaemonGuard { child }
}

fn start_daemon(dir: &Path, socket: &Path, port: u16) -> DaemonGuard {
    start_daemon_with_profile(
        dir,
        socket,
        port,
        r#"
name = "default"
[devices.board]
id = "openrgb:ASUS ROG MAXIMUS Z790 DARK HERO:BOARD"
name = "ASUS ROG MAXIMUS Z790 DARK HERO"
backend = "open-rgb"
[devices.board.match_by]
name = "MAXIMUS Z790"
serial = "BOARD"
[devices.board.effect]
type = "static"
color = { r = 90, g = 35, b = 120 }
"#,
    )
}

fn wait_for_socket(socket: &Path) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if UnixStream::connect(socket).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(40));
    }
    panic!("daemon socket did not appear");
}

fn request(socket: &Path, body: &str) -> String {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream.write_all(format!("{body}\n").as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line
}

#[test]
fn preview_acks_stay_fast_with_delayed_openrgb_packets() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let (port, state) = spawn_delayed_mock(Duration::from_millis(12));
    let _daemon = start_daemon(dir.path(), &socket, port);
    thread::sleep(Duration::from_millis(400));

    let devices = request(&socket, r#"{"method":"devices"}"#);
    assert!(devices.contains("MAXIMUS"), "{devices}");

    let start = Instant::now();
    for i in 0..12 {
        let color = format!("#{:02X}4000", 20 + i);
        let body = format!(
            r#"{{"method":"set-color","params":{{"device":"openrgb:ASUS ROG MAXIMUS Z790 DARK HERO:BOARD","color":"{color}","preview":true}}}}"#
        );
        let reply = request(&socket, &body);
        assert!(reply.contains("\"status\":\"ok\""), "{reply}");
    }
    let ack_elapsed = start.elapsed();
    assert!(
        ack_elapsed < Duration::from_millis(800),
        "preview ACKs took {ack_elapsed:?}; UI would stall on a delayed 261-LED controller"
    );

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut last = Rgb::DEFAULT_PURPLE;
    while Instant::now() < deadline {
        last = state.lock().unwrap().colors[0];
        if last == Rgb::new(31, 0x40, 0) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        last,
        Rgb::new(31, 0x40, 0),
        "hardware should settle on the last preview color, got {last}"
    );
}

#[test]
fn stale_preview_and_settle_do_not_restore_the_previous_color() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let (port, state) = spawn_delayed_mock(Duration::from_millis(4));
    let _daemon = start_daemon(dir.path(), &socket, port);
    thread::sleep(Duration::from_millis(400));

    let apply = request(
        &socket,
        r#"{"method":"apply","params":{"profile":"default"}}"#,
    );
    assert!(apply.contains("\"status\":\"ok\""), "{apply}");

    let device = "openrgb:ASUS ROG MAXIMUS Z790 DARK HERO:BOARD";
    let first = request(
        &socket,
        &format!(
            r##"{{"method":"set-color","params":{{"device":"{device}","color":"#00FF00","preview":true,"generation":2}}}}"##
        ),
    );
    assert!(first.contains("\"status\":\"ok\""), "{first}");

    let mid = request(&socket, r#"{"method":"state"}"#);
    assert!(
        mid.contains("#00FF00") || mid.contains("\"g\":255"),
        "state after preview must report the new color, got {mid}"
    );

    let stale = request(
        &socket,
        &format!(
            r##"{{"method":"set-color","params":{{"device":"{device}","color":"#5A2378","preview":true,"generation":1}}}}"##
        ),
    );
    assert!(stale.contains("\"status\":\"ok\""), "{stale}");
    assert!(
        stale.contains("ignored stale generation") || stale.contains("\"ok\":true"),
        "{stale}"
    );

    let after_stale = request(&socket, r#"{"method":"state"}"#);
    assert!(
        after_stale.contains("#00FF00") || after_stale.contains("\"g\":255"),
        "stale generation must not restore the old color, got {after_stale}"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if state.lock().unwrap().colors[0] == Rgb::new(0, 255, 0) {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
    thread::sleep(Duration::from_millis(350));
    let last = state.lock().unwrap().colors[0];
    assert_eq!(
        last,
        Rgb::new(0, 255, 0),
        "settle/commit must not hop back to the pre-preview color, got {last}"
    );

    let settled = request(&socket, r#"{"method":"state"}"#);
    assert!(
        settled.contains("#00FF00") || settled.contains("\"g\":255"),
        "settled state must keep the newer color, got {settled}"
    );
}

#[test]
fn set_keyboard_echo_press_becomes_the_live_effect() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let (port, _state) = spawn_delayed_mock(Duration::from_millis(2));
    let _daemon = start_daemon_with_profile(
        dir.path(),
        &socket,
        port,
        r#"
name = "default"
[devices.g512]
id = "usb:046d:c33c"
name = "Logitech G512 RGB"
backend = "g512"
[devices.g512.effect]
type = "static"
color = { r = 90, g = 35, b = 120 }
"#,
    );
    thread::sleep(Duration::from_millis(400));
    let apply = request(
        &socket,
        r#"{"method":"apply","params":{"profile":"default"}}"#,
    );
    assert!(apply.contains("\"status\":\"ok\""), "{apply}");

    // Generation-0 writes, like the old Mode dropdown, advance the daemon clock.
    for _ in 0..3 {
        let bump = request(
            &socket,
            r##"{"method":"set-effect","params":{"device":"usb:046d:c33c","mode":"Static","color":"#5A2378","preview":true,"generation":0}}"##,
        );
        assert!(bump.contains("\"status\":\"ok\""), "{bump}");
    }

    let stale = request(
        &socket,
        r##"{"method":"set-keyboard","params":{"device":"usb:046d:c33c","preview":true,"generation":1,"effect":{"type":"echo-press","fade_ms":700,"press_color":{"r":255,"g":255,"b":0},"random_color":false,"fill":{"r":90,"g":35,"b":120}}}}"##,
    );
    assert!(stale.contains("\"status\":\"ok\""), "{stale}");
    let after_stale = request(&socket, r#"{"method":"state"}"#);
    assert!(
        !after_stale.contains("echo-press"),
        "stale keyboard generation must not be required for the regression, but a generation of 1 after newer writes should be ignored: {after_stale}"
    );

    let state = request(&socket, r#"{"method":"state"}"#);
    let generation = state
        .split("\"usb:046d:c33c\":")
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(1);
    let next = generation + 1;
    let set = request(
        &socket,
        &format!(
            r##"{{"method":"set-keyboard","params":{{"device":"usb:046d:c33c","preview":true,"generation":{next},"effect":{{"type":"echo-press","fade_ms":700,"press_color":{{"r":255,"g":255,"b":0}},"random_color":false,"fill":{{"r":90,"g":35,"b":120}}}}}}}}"##
        ),
    );
    assert!(set.contains("\"status\":\"ok\""), "{set}");
    thread::sleep(Duration::from_millis(250));
    let live = request(&socket, r#"{"method":"state"}"#);
    assert!(
        live.contains("echo-press"),
        "daemon must report Echo press as the live keyboard effect, got {live}"
    );
    let stats = request(&socket, r#"{"method":"keyboard-stats"}"#);
    assert!(
        stats.contains("\"status\":\"ok\""),
        "keyboard-stats must be available after Echo press, got {stats}"
    );
}

#[test]
fn set_effect_survives_hotplug_reapply() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("rgb-master.sock");
    let (port, state) = spawn_delayed_mock(Duration::from_millis(2));
    let _daemon = start_daemon(dir.path(), &socket, port);
    thread::sleep(Duration::from_millis(500));

    let apply = request(
        &socket,
        r#"{"method":"apply","params":{"profile":"default"}}"#,
    );
    assert!(apply.contains("\"status\":\"ok\""), "{apply}");

    let set = request(
        &socket,
        r##"{"method":"set-effect","params":{"device":"openrgb:ASUS ROG MAXIMUS Z790 DARK HERO:BOARD","mode":"Static","color":"#00FF00"}}"##,
    );
    assert!(set.contains("\"status\":\"ok\""), "{set}");

    let hotplug = request(&socket, r#"{"method":"hotplug"}"#);
    assert!(hotplug.contains("\"status\":\"ok\""), "{hotplug}");
    thread::sleep(Duration::from_millis(2500));

    let color = state.lock().unwrap().colors[0];
    assert_eq!(
        color,
        Rgb::new(0, 255, 0),
        "hotplug/late reapply must keep the live color, not the saved purple profile; got {color}"
    );

    let snapshot = request(&socket, r#"{"method":"state"}"#);
    assert!(
        snapshot.contains("#00FF00") || snapshot.contains("\"g\":255"),
        "daemon state must report the desired live color, got {snapshot}"
    );
    assert!(
        snapshot.contains("\"active_mode\":\"Static\"") || snapshot.contains("Static"),
        "daemon state must report the desired live mode, got {snapshot}"
    );
}
