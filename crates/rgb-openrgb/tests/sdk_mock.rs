use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceMatch};
use rgb_core::effect::{DeviceSetting, Effect, ZoneSetting};
use rgb_core::ownership::OwnershipTable;
use rgb_core::LightingBackend;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbMode, OpenRgbZone, Packet,
    HEADER_LEN, MAGIC, MODE_COLORS_PER_LED, MODE_FLAG_HAS_BRIGHTNESS,
    MODE_FLAG_HAS_MODE_SPECIFIC_COLOR, MODE_FLAG_HAS_PER_LED_COLOR, PKT_REQUEST_CONTROLLER_COUNT,
    PKT_REQUEST_CONTROLLER_DATA, PKT_REQUEST_PROTOCOL_VERSION, PKT_SET_CLIENT_NAME,
    PKT_SET_CUSTOM_MODE, PKT_UPDATE_LEDS, PKT_UPDATE_MODE, PKT_UPDATE_ZONE_LEDS,
};
use rgb_openrgb::{OpenRgbBackend, OpenRgbClient};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct Recorded {
    packets: Vec<(u32, u32, Vec<u8>)>,
}

fn sample_controllers() -> Vec<OpenRgbController> {
    vec![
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
            zones: vec![
                OpenRgbZone {
                    name: "Aura Mainboard".into(),
                    zone_type: 1,
                    leds_min: 1,
                    leds_max: 1,
                    leds_count: 1,
                },
                OpenRgbZone {
                    name: "Aura Addressable 1".into(),
                    zone_type: 1,
                    leds_min: 0,
                    leds_max: 120,
                    leds_count: 8,
                },
            ],
            leds: vec!["LED 1".into(), "LED 2".into()],
            colors: vec![Rgb::DEFAULT_PURPLE, Rgb::DEFAULT_PURPLE],
        },
        OpenRgbController {
            index: 1,
            device_type: 5,
            name: "Logitech G513 RGB MECHANICAL GAMING KEYBOARD".into(),
            vendor: "Logitech".into(),
            description: "Keyboard".into(),
            version: "1".into(),
            serial: "KEYBOARD".into(),
            location: "HID: /dev/hidraw14".into(),
            active_mode: 0,
            modes: vec![sample_mode("Static", Rgb::WHITE)],
            zones: vec![OpenRgbZone {
                name: "Keyboard".into(),
                zone_type: 2,
                leds_min: 1,
                leds_max: 1,
                leds_count: 1,
            }],
            leds: vec!["Esc".into()],
            colors: vec![Rgb::WHITE],
        },
    ]
}

fn goliathus_controller() -> OpenRgbController {
    OpenRgbController {
        index: 0,
        device_type: 4,
        name: "Razer Goliathus Extended".into(),
        vendor: "Razer".into(),
        description: "Razer Device".into(),
        version: "1".into(),
        serial: "382416V02101054".into(),
        location: "HID: /dev/hidraw9".into(),
        active_mode: 2,
        modes: vec![
            OpenRgbMode {
                name: "Direct".into(),
                value: 0,
                flags: MODE_FLAG_HAS_PER_LED_COLOR | MODE_FLAG_HAS_BRIGHTNESS,
                speed_min: 0,
                speed_max: 0,
                brightness_min: 0,
                brightness_max: 255,
                colors_min: 0,
                colors_max: 0,
                speed: 0,
                brightness: 255,
                direction: 0,
                color_mode: MODE_COLORS_PER_LED,
                colors: vec![],
            },
            OpenRgbMode {
                name: "Off".into(),
                value: 1,
                flags: 0,
                speed_min: 0,
                speed_max: 0,
                brightness_min: 0,
                brightness_max: 0,
                colors_min: 0,
                colors_max: 0,
                speed: 0,
                brightness: 0,
                direction: 0,
                color_mode: 0,
                colors: vec![],
            },
            OpenRgbMode {
                name: "Static".into(),
                value: 2,
                flags: MODE_FLAG_HAS_MODE_SPECIFIC_COLOR | MODE_FLAG_HAS_BRIGHTNESS,
                speed_min: 0,
                speed_max: 0,
                brightness_min: 0,
                brightness_max: 255,
                colors_min: 1,
                colors_max: 1,
                speed: 0,
                brightness: 255,
                direction: 0,
                color_mode: 2,
                colors: vec![Rgb::DEFAULT_PURPLE],
            },
        ],
        zones: vec![OpenRgbZone {
            name: "LED Strip".into(),
            zone_type: 1,
            leds_min: 1,
            leds_max: 1,
            leds_count: 1,
        }],
        leds: vec!["LED Strip".into()],
        colors: vec![Rgb::DEFAULT_PURPLE],
    }
}

fn ene_dram_controller() -> OpenRgbController {
    OpenRgbController {
        index: 0,
        device_type: 2,
        name: "ENE DRAM".into(),
        vendor: "ENE".into(),
        description: "DRAM".into(),
        version: "1".into(),
        serial: "".into(),
        location: "I2C: /dev/i2c-3, address 0x70".into(),
        active_mode: 2,
        modes: vec![
            OpenRgbMode {
                name: "Direct".into(),
                value: 0xFFFF,
                flags: MODE_FLAG_HAS_PER_LED_COLOR,
                speed_min: 0,
                speed_max: 0,
                brightness_min: 0,
                brightness_max: 0,
                colors_min: 0,
                colors_max: 0,
                speed: 0,
                brightness: 0,
                direction: 0,
                color_mode: MODE_COLORS_PER_LED,
                colors: vec![],
            },
            sample_mode("Off", Rgb::BLACK),
            OpenRgbMode {
                name: "Static".into(),
                value: 1,
                flags: MODE_FLAG_HAS_PER_LED_COLOR,
                speed_min: 0,
                speed_max: 0,
                brightness_min: 0,
                brightness_max: 0,
                colors_min: 0,
                colors_max: 0,
                speed: 0,
                brightness: 0,
                direction: 0,
                color_mode: MODE_COLORS_PER_LED,
                colors: vec![],
            },
        ],
        zones: vec![OpenRgbZone {
            name: "DRAM".into(),
            zone_type: 1,
            leds_min: 1,
            leds_max: 1,
            leds_count: 5,
        }],
        leds: vec![
            "LED 1".into(),
            "LED 2".into(),
            "LED 3".into(),
            "LED 4".into(),
            "LED 5".into(),
        ],
        colors: vec![Rgb::DEFAULT_PURPLE; 5],
    }
}

fn spawn_mock(controllers: Vec<OpenRgbController>) -> (u16, Arc<Mutex<Recorded>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_thread = recorded.clone();
    let state = Arc::new(Mutex::new(controllers));
    thread::spawn(move || {
        listener.set_nonblocking(false).ok();
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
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
                recorded_thread.lock().unwrap().packets.push((
                    device_id,
                    packet_id,
                    payload.clone(),
                ));
                match packet_id {
                    PKT_REQUEST_PROTOCOL_VERSION => {
                        let pkt = Packet::new(
                            0,
                            PKT_REQUEST_PROTOCOL_VERSION,
                            5u32.to_le_bytes().to_vec(),
                        );
                        let _ = stream.write_all(&pkt.encode());
                    }
                    PKT_SET_CLIENT_NAME => {}
                    PKT_REQUEST_CONTROLLER_COUNT => {
                        let count = state.lock().unwrap().len() as u32;
                        let pkt = Packet::new(
                            0,
                            PKT_REQUEST_CONTROLLER_COUNT,
                            count.to_le_bytes().to_vec(),
                        );
                        let _ = stream.write_all(&pkt.encode());
                    }
                    PKT_REQUEST_CONTROLLER_DATA => {
                        let controllers = state.lock().unwrap();
                        if let Some(controller) = controllers.get(device_id as usize) {
                            let payload = encode_controller_data(controller, 5);
                            let pkt = Packet::new(device_id, PKT_REQUEST_CONTROLLER_DATA, payload);
                            let _ = stream.write_all(&pkt.encode());
                        }
                    }
                    PKT_UPDATE_MODE => {
                        apply_mock_update_mode(&mut state.lock().unwrap(), device_id, &payload);
                    }
                    PKT_SET_CUSTOM_MODE => {
                        apply_mock_custom_mode(&mut state.lock().unwrap(), device_id);
                    }
                    PKT_UPDATE_LEDS => {
                        apply_mock_update_leds(&mut state.lock().unwrap(), device_id, &payload);
                    }
                    PKT_UPDATE_ZONE_LEDS => {}
                    _ => {}
                }
            }
        }
    });
    thread::sleep(Duration::from_millis(30));
    (port, recorded)
}

fn apply_mock_update_mode(controllers: &mut [OpenRgbController], device_id: u32, payload: &[u8]) {
    if payload.len() < 10 {
        return;
    }
    let Some(controller) = controllers.get_mut(device_id as usize) else {
        return;
    };
    let mode_idx = i32::from_le_bytes(payload[4..8].try_into().unwrap());
    if mode_idx < 0 || mode_idx as usize >= controller.modes.len() {
        return;
    }
    controller.active_mode = mode_idx;
    if let Some(color) = first_mode_color(&payload[8..]) {
        let mode = &mut controller.modes[mode_idx as usize];
        if !mode.colors.is_empty() || mode.colors_max > 0 {
            mode.colors = vec![color];
        }
    }
}

fn apply_mock_custom_mode(controllers: &mut [OpenRgbController], device_id: u32) {
    let Some(controller) = controllers.get_mut(device_id as usize) else {
        return;
    };
    if let Some((idx, _)) = controller
        .modes
        .iter()
        .enumerate()
        .find(|(_, mode)| mode.name.eq_ignore_ascii_case("Direct"))
    {
        controller.active_mode = idx as i32;
    }
}

fn apply_mock_update_leds(controllers: &mut [OpenRgbController], device_id: u32, payload: &[u8]) {
    if payload.len() < 6 {
        return;
    }
    let Some(controller) = controllers.get_mut(device_id as usize) else {
        return;
    };
    let count = u16::from_le_bytes(payload[4..6].try_into().unwrap()) as usize;
    let mut colors = Vec::new();
    for i in 0..count {
        let start = 6 + i * 4;
        if start + 4 > payload.len() {
            break;
        }
        let value = u32::from_le_bytes(payload[start..start + 4].try_into().unwrap());
        colors.push(Rgb::from_openrgb_u32(value));
    }
    if !colors.is_empty() {
        controller.colors = colors;
    }
}

fn first_mode_color(mode_bytes: &[u8]) -> Option<Rgb> {
    if mode_bytes.len() < 2 {
        return None;
    }
    let name_len = u16::from_le_bytes(mode_bytes[0..2].try_into().ok()?) as usize;
    let mut ptr = 2 + name_len;
    // value + flags + speed_min/max + brightness_min/max + colors_min/max + speed
    // + brightness + direction + color_mode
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

fn write_ids(recorded: &Recorded) -> Vec<u32> {
    recorded
        .packets
        .iter()
        .filter(|(_, id, _)| {
            matches!(
                *id,
                PKT_UPDATE_MODE | PKT_UPDATE_LEDS | PKT_UPDATE_ZONE_LEDS | PKT_SET_CUSTOM_MODE
            )
        })
        .map(|(_, id, _)| *id)
        .collect()
}

#[test]
fn packet_header_round_trip() {
    let packet = Packet::new(3, PKT_UPDATE_LEDS, vec![1, 2, 3, 4]);
    let encoded = packet.encode();
    assert_eq!(&encoded[0..4], MAGIC);
    let mut header = [0u8; HEADER_LEN];
    header.copy_from_slice(&encoded[0..HEADER_LEN]);
    let decoded = Packet::decode_header(&header).unwrap();
    assert_eq!(decoded.device_id, 3);
    assert_eq!(decoded.packet_id, PKT_UPDATE_LEDS);
    assert_eq!(decoded.size, 4);
}

#[test]
fn client_discovers_controllers_against_mock_server() {
    let (port, recorded) = spawn_mock(sample_controllers());
    let mut client = OpenRgbClient::connect(format!("127.0.0.1:{port}")).unwrap();
    assert_eq!(client.protocol(), 5);
    let controllers = client.list_controllers().unwrap();
    assert_eq!(controllers.len(), 2);
    assert_eq!(controllers[0].name, "ASUS ROG MAXIMUS Z790 DARK HERO");
    assert_eq!(controllers[0].serial, "BOARD");
    assert_eq!(controllers[0].zones[0].name, "Aura Mainboard");
    let packets = recorded.lock().unwrap();
    assert!(packets
        .packets
        .iter()
        .any(|(_, id, _)| *id == PKT_REQUEST_PROTOCOL_VERSION));
}

#[test]
fn backend_skips_g512_and_applies_static_color() {
    let (port, recorded) = spawn_mock(sample_controllers());
    let mut backend = OpenRgbBackend::new("127.0.0.1", port, OwnershipTable::hardware_defaults());
    let devices = backend.discover().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "ASUS ROG MAXIMUS Z790 DARK HERO");

    backend
        .apply_device(&DeviceSetting {
            id: devices[0].id.to_string(),
            name: Some(devices[0].name.clone()),
            backend: BackendKind::OpenRgb,
            match_by: DeviceMatch {
                serial: Some("BOARD".into()),
                ..DeviceMatch::default()
            },
            zones: vec![ZoneSetting {
                name: "Aura Mainboard".into(),
                index: Some(0),
                effect: Effect::Static {
                    color: Rgb::DEFAULT_PURPLE,
                },
            }],
            effect: Some(Effect::Static {
                color: Rgb::DEFAULT_PURPLE,
            }),
            lcd: None,
            keyboard: Default::default(),
        })
        .unwrap();

    thread::sleep(Duration::from_millis(50));
    let packets = recorded.lock().unwrap();
    let writes = write_ids(&packets);
    assert!(writes.contains(&PKT_UPDATE_MODE));
    assert!(
        writes.contains(&PKT_UPDATE_LEDS),
        "Aura addressable Static must send a full per-LED buffer so ARGB headers stay lit"
    );
}

#[test]
fn goliathus_static_write_does_not_send_direct_or_custom_frames() {
    let (port, recorded) = spawn_mock(vec![goliathus_controller()]);
    let mut backend = OpenRgbBackend::new("127.0.0.1", port, OwnershipTable::hardware_defaults());
    let devices = backend.discover().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].serial.as_deref(), Some("382416V02101054"));

    backend
        .apply_device(&DeviceSetting {
            id: devices[0].id.to_string(),
            name: Some(devices[0].name.clone()),
            backend: BackendKind::OpenRgb,
            match_by: DeviceMatch {
                serial: Some("382416V02101054       ".into()),
                ..DeviceMatch::default()
            },
            zones: Vec::new(),
            effect: Some(Effect::Static {
                color: Rgb::new(0, 255, 0),
            }),
            lcd: None,
            keyboard: Default::default(),
        })
        .unwrap();

    thread::sleep(Duration::from_millis(50));
    let packets = recorded.lock().unwrap();
    let writes = write_ids(&packets);
    assert_eq!(writes, vec![PKT_UPDATE_MODE]);
    let update = packets
        .packets
        .iter()
        .find(|(_, id, _)| *id == PKT_UPDATE_MODE)
        .unwrap();
    let mode_idx = i32::from_le_bytes(update.2[4..8].try_into().unwrap());
    assert_eq!(mode_idx, 2, "Goliathus Static is mode index 2");
}

#[test]
fn ene_static_per_led_mode_updates_leds_without_custom_mode() {
    let (port, recorded) = spawn_mock(vec![ene_dram_controller()]);
    let mut backend = OpenRgbBackend::new("127.0.0.1", port, OwnershipTable::hardware_defaults());
    let devices = backend.discover().unwrap();
    backend
        .apply_device(&DeviceSetting {
            id: devices[0].id.to_string(),
            name: Some(devices[0].name.clone()),
            backend: BackendKind::OpenRgb,
            match_by: DeviceMatch {
                name: Some("ENE DRAM".into()),
                ..DeviceMatch::default()
            },
            zones: Vec::new(),
            effect: Some(Effect::Static {
                color: Rgb::new(0, 255, 0),
            }),
            lcd: None,
            keyboard: Default::default(),
        })
        .unwrap();

    thread::sleep(Duration::from_millis(50));
    let packets = recorded.lock().unwrap();
    let writes = write_ids(&packets);
    assert!(writes.contains(&PKT_UPDATE_MODE));
    assert!(writes.contains(&PKT_UPDATE_LEDS));
    assert!(!writes.contains(&PKT_SET_CUSTOM_MODE));
}

#[test]
fn parse_encoded_v5_controller() {
    let controller = &sample_controllers()[0];
    let payload = encode_controller_data(controller, 5);
    let parsed = rgb_openrgb::parse_controller_data(0, &payload, 5).unwrap();
    assert_eq!(parsed.name, controller.name);
    assert_eq!(parsed.modes.len(), 3);
    assert_eq!(parsed.colors[0], Rgb::DEFAULT_PURPLE);
}

#[test]
fn parse_trims_trailing_serial_spaces() {
    let mut controller = goliathus_controller();
    controller.serial = "382416V02101054       ".into();
    let payload = encode_controller_data(&controller, 5);
    let parsed = rgb_openrgb::parse_controller_data(0, &payload, 5).unwrap();
    assert_eq!(parsed.serial, "382416V02101054");
}
