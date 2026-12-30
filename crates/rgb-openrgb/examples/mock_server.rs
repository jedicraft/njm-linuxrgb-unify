//! Minimal OpenRGB SDK mock with one dummy controller.
//!
//! ```bash
//! cargo run -p rgb-openrgb --example mock_server -- 16742
//! ```

use rgb_core::color::Rgb;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbZone, Packet, HEADER_LEN, MAGIC,
};
use std::env;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

fn dummy() -> OpenRgbController {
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
            sample_mode("Breathing", Rgb::DEFAULT_PURPLE),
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

fn main() {
    let port: u16 = env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(6742);
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind mock OpenRGB");
    eprintln!("mock OpenRGB SDK listening on 127.0.0.1:{port}");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        thread::spawn(move || {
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
                    0 => {
                        let pkt = Packet::new(0, 0, 1u32.to_le_bytes().to_vec());
                        let _ = stream.write_all(&pkt.encode());
                    }
                    1 => {
                        let payload = encode_controller_data(&dummy(), 5);
                        let pkt = Packet::new(device_id, 1, payload);
                        let _ = stream.write_all(&pkt.encode());
                    }
                    _ => {}
                }
            }
        });
    }
}
