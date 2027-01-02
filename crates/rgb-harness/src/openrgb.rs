use crate::recorder::Recorder;
use rgb_core::color::Rgb;
use rgb_openrgb::protocol::{
    encode_controller_data, sample_mode, OpenRgbController, OpenRgbZone, Packet, HEADER_LEN, MAGIC,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct FakeOpenRgb {
    port: u16,
    recorder: Recorder,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    clients: Arc<Mutex<Vec<TcpStream>>>,
}

impl FakeOpenRgb {
    pub fn start(recorder: Recorder) -> Self {
        Self::start_on(0, recorder)
    }

    fn start_on(port: u16, recorder: Recorder) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind fake OpenRGB");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(Mutex::new(Vec::new()));
        let thread = spawn(listener, recorder.clone(), stop.clone(), clients.clone());
        Self {
            port,
            recorder,
            stop,
            thread: Some(thread),
            clients,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn restart(&mut self) {
        let port = self.port;
        let recorder = self.recorder.clone();
        self.disconnect();
        *self = Self::start_on(port, recorder);
    }

    pub fn disconnect(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        for client in self.clients.lock().unwrap().drain(..) {
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for FakeOpenRgb {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn spawn(
    listener: TcpListener,
    recorder: Recorder,
    stop: Arc<AtomicBool>,
    clients: Arc<Mutex<Vec<TcpStream>>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).ok();
                    clients.lock().unwrap().push(stream.try_clone().unwrap());
                    let recorder = recorder.clone();
                    thread::spawn(move || handle(stream, recorder));
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    })
}

fn handle(mut stream: TcpStream, recorder: Recorder) {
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
                let payload = encode_controller_data(&dummy(), 5);
                let pkt = Packet::new(device_id, 1, payload);
                let _ = stream.write_all(&pkt.encode());
            }
            1050 | 1051 | 1100 | 1101 => {
                recorder.record(
                    "openrgb",
                    format!("pkt:{packet_id}"),
                    serde_json::json!({"device": device_id, "size": size}),
                    false,
                );
            }
            _ => {}
        }
    }
}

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
