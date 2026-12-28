use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceMatch};
use rgb_core::effect::{DeviceSetting, Effect, ZoneSetting};
use rgb_core::ownership::OwnershipTable;
use rgb_core::LightingBackend;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbZone, Packet, HEADER_LEN, MAGIC,
    PKT_REQUEST_CONTROLLER_COUNT, PKT_REQUEST_CONTROLLER_DATA, PKT_REQUEST_PROTOCOL_VERSION,
    PKT_SET_CLIENT_NAME, PKT_SET_CUSTOM_MODE, PKT_UPDATE_LEDS, PKT_UPDATE_MODE,
    PKT_UPDATE_ZONE_LEDS,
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
            serial: "9876543210".into(),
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
            serial: "0C76315F3931".into(),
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

fn spawn_mock(controllers: Vec<OpenRgbController>) -> (u16, Arc<Mutex<Recorded>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_thread = recorded.clone();
    thread::spawn(move || {
        listener.set_nonblocking(false).ok();
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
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
                        let pkt = Packet::new(
                            0,
                            PKT_REQUEST_CONTROLLER_COUNT,
                            (controllers.len() as u32).to_le_bytes().to_vec(),
                        );
                        let _ = stream.write_all(&pkt.encode());
                    }
                    PKT_REQUEST_CONTROLLER_DATA => {
                        if let Some(controller) = controllers.get(device_id as usize) {
                            let payload = encode_controller_data(controller, 5);
                            let pkt = Packet::new(device_id, PKT_REQUEST_CONTROLLER_DATA, payload);
                            let _ = stream.write_all(&pkt.encode());
                        }
                    }
                    PKT_UPDATE_MODE | PKT_UPDATE_LEDS | PKT_UPDATE_ZONE_LEDS
                    | PKT_SET_CUSTOM_MODE => {}
                    _ => {}
                }
            }
        }
    });
    thread::sleep(Duration::from_millis(30));
    (port, recorded)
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
    assert_eq!(controllers[0].serial, "9876543210");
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
                serial: Some("9876543210".into()),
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
        })
        .unwrap();

    thread::sleep(Duration::from_millis(50));
    let packets = recorded.lock().unwrap();
    assert!(packets
        .packets
        .iter()
        .any(|(_, id, _)| *id == PKT_UPDATE_MODE || *id == PKT_UPDATE_LEDS));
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
