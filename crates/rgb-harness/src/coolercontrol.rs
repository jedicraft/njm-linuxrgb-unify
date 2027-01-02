use crate::recorder::Recorder;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone)]
struct State {
    password: String,
    token: String,
    reject_token: bool,
    writes: Vec<String>,
}

pub struct FakeCoolerControl {
    port: u16,
    recorder: Recorder,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCoolerControl {
    pub fn start(recorder: Recorder) -> Self {
        Self::start_on(0, recorder)
    }

    fn start_on(port: u16, recorder: Recorder) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind fake CoolerControl");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(State {
            password: "cooler-pass".into(),
            token: "cc_harness_token".into(),
            reject_token: false,
            writes: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = spawn(listener, recorder.clone(), state.clone(), stop.clone());
        Self {
            port,
            recorder,
            state,
            stop,
            thread: Some(thread),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> String {
        self.state.lock().unwrap().token.clone()
    }

    pub fn reject_token(&self, reject: bool) {
        self.state.lock().unwrap().reject_token = reject;
    }

    pub fn writes(&self) -> Vec<String> {
        self.state.lock().unwrap().writes.clone()
    }

    pub fn restart(&mut self) {
        let port = self.port;
        let recorder = self.recorder.clone();
        let token = self.token();
        self.disconnect();
        *self = Self::start_on(port, recorder);
        self.state.lock().unwrap().token = token;
    }

    pub fn disconnect(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for FakeCoolerControl {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn spawn(
    listener: TcpListener,
    recorder: Recorder,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).ok();
                    let _ = handle(&mut stream, &recorder, &state);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    })
}

fn handle(stream: &mut TcpStream, recorder: &Recorder, state: &Arc<Mutex<State>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    let header_end = buf
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf.get(header_end + 4..).unwrap_or(&[]).to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    let (status, response_body) = route(&method, &path, &headers, &body, recorder, state);
    let response = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response_body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.write_all(&response_body)?;
    Ok(())
}

fn route(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
    recorder: &Recorder,
    state: &Arc<Mutex<State>>,
) -> (u16, Vec<u8>) {
    if method == "GET" && path == "/handshake" {
        return (200, serde_json::to_vec(&json!({"shake": true, "safe_mode": false})).unwrap());
    }
    if method == "POST" && path == "/login" {
        let expected = basic("CCAdmin", &state.lock().unwrap().password);
        if headers.get("authorization").map(String::as_str) != Some(expected.as_str()) {
            return (401, b"unauthorized".to_vec());
        }
        return (200, Vec::new());
    }
    if !authorized(headers, state) {
        return (401, b"unauthorized".to_vec());
    }
    match (method, path) {
        ("GET", "/devices") => (200, serde_json::to_vec(&devices()).unwrap()),
        ("GET", "/status") => (200, serde_json::to_vec(&status()).unwrap()),
        ("GET", "/profiles") => (200, br#"{"profiles":[]}"#.to_vec()),
        ("GET", "/functions") => (200, br#"{"functions":[{"uid":"0","name":"Default"}]}"#.to_vec()),
        ("POST", "/verify-session") => (200, Vec::new()),
        _ if method == "PUT" && path.contains("/settings/") => {
            recorder.record(
                "coolercontrol",
                format!("{method} {path}"),
                serde_json::from_slice(body).unwrap_or(Value::Null),
                false,
            );
            state
                .lock()
                .unwrap()
                .writes
                .push(format!("{method} {path}"));
            (200, Vec::new())
        }
        _ => (404, b"missing".to_vec()),
    }
}

fn authorized(headers: &HashMap<String, String>, state: &Arc<Mutex<State>>) -> bool {
    let guard = state.lock().unwrap();
    if guard.reject_token {
        return false;
    }
    headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| token == guard.token)
}

fn devices() -> Value {
    json!({
        "devices": [{
            "uid": "dev-hwmon",
            "name": "nct6798",
            "system_name": "nct6798",
            "type": "Hwmon",
            "type_index": 1,
            "info": {
                "channels": {
                    "fan1": { "label": "Fan 1", "speed_options": { "fixed_enabled": true, "min_duty": 0, "max_duty": 100 } },
                    "fan7": { "label": "Fan 7", "speed_options": { "fixed_enabled": true, "min_duty": 20, "max_duty": 100 } }
                },
                "temps": {},
                "temp_min": 20,
                "temp_max": 100,
                "profile_min_length": 2,
                "profile_max_length": 21
            }
        }]
    })
}

fn status() -> Value {
    json!({
        "devices": [{
            "uid": "dev-hwmon",
            "type": "Hwmon",
            "type_index": 1,
            "status_history": [{
                "timestamp": "2026-01-01T00:00:00Z",
                "temps": [],
                "channels": [
                    { "name": "fan1", "rpm": 980, "duty": 40.0 },
                    { "name": "fan7", "rpm": 2100, "duty": 100.0 }
                ]
            }]
        }]
    })
}

fn basic(username: &str, password: &str) -> String {
    rgb_coolercontrol::http::basic_auth(username, password)
}
