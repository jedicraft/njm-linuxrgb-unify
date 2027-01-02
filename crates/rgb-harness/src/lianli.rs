//! Fake lianli-daemon 1.1.6 Unix-socket IPC.
//!
//! Models GetConfig, SetConfig, SetLcdMedia (`serial:` / `index:` ids),
//! SetLcdBrightness, guarded writes, GetConfig collapsing empty LCD rows,
//! and a slow media transcode that a later reload cancels.

use crate::recorder::Recorder;
use rgb_lianli::protocol::{IpcRequest, IpcResponse};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEVICE_ID: &str = "hid:0416:7395:1-10.1";
const VERSION: &str = "1.1.6";

#[derive(Clone)]
struct Prep {
    generation: u64,
    state: &'static str,
    stage: Option<&'static str>,
    error: Option<String>,
    started: Instant,
    duration: Duration,
    cancelled: bool,
}

struct Inner {
    instance_id: String,
    config: Value,
    disk_config: Value,
    config_path: PathBuf,
    devices: Vec<Value>,
    collapse_empty_lcds: bool,
    transcode: Duration,
    prep: Prep,
    last_lcd_key: String,
    garbled: bool,
}

pub struct FakeLianLi {
    socket: PathBuf,
    recorder: Recorder,
    inner: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeLianLi {
    pub fn start(dir: &Path, recorder: Recorder) -> Self {
        Self::start_with(dir, recorder, default_config(), Duration::from_millis(700))
    }

    pub fn start_with(dir: &Path, recorder: Recorder, config: Value, transcode: Duration) -> Self {
        let socket = dir.join("lianli-daemon.sock");
        let config_path = dir.join("lianli-config.json");
        fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        let inner = Arc::new(Mutex::new(Inner {
            instance_id: "harness-1".into(),
            last_lcd_key: lcd_key(&config),
            disk_config: config.clone(),
            config,
            config_path,
            devices: vec![device_json()],
            collapse_empty_lcds: false,
            transcode,
            prep: Prep {
                generation: 0,
                state: "ready",
                stage: None,
                error: None,
                started: Instant::now(),
                duration: transcode,
                cancelled: false,
            },
            garbled: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = spawn_server(socket.clone(), inner.clone(), recorder.clone(), stop.clone());
        Self {
            socket,
            recorder,
            inner,
            stop,
            thread: Some(thread),
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn config_path(&self) -> PathBuf {
        self.inner.lock().unwrap().config_path.clone()
    }

    pub fn set_collapse_empty_lcds(&self, collapse: bool) {
        self.inner.lock().unwrap().collapse_empty_lcds = collapse;
    }

    pub fn set_transcode(&self, duration: Duration) {
        let mut inner = self.inner.lock().unwrap();
        inner.transcode = duration;
        inner.prep.duration = duration;
    }

    pub fn media_busy(&self) -> bool {
        tick(&mut self.inner.lock().unwrap());
        let prep = &self.inner.lock().unwrap().prep;
        matches!(prep.state, "preparing" | "waiting_for_device")
            || prep.stage == Some("starting_source")
    }

    pub fn garbled(&self) -> bool {
        self.inner.lock().unwrap().garbled
    }

    pub fn config(&self) -> Value {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn disk_config(&self) -> Value {
        self.inner.lock().unwrap().disk_config.clone()
    }

    pub fn recorder(&self) -> &Recorder {
        &self.recorder
    }

    pub fn remove_device(&self) {
        self.inner.lock().unwrap().devices.clear();
    }

    pub fn restore_device(&self) {
        self.inner.lock().unwrap().devices = vec![device_json()];
    }

    pub fn restart(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.instance_id = format!("harness-{}", inner.prep.generation + 2);
            inner.prep.state = "ready";
            inner.prep.stage = None;
            inner.garbled = false;
        }
        self.stop.store(false, Ordering::SeqCst);
        self.thread = Some(spawn_server(
            self.socket.clone(),
            self.inner.clone(),
            self.recorder.clone(),
            self.stop.clone(),
        ));
    }

    pub fn disconnect(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.socket);
    }

    pub fn bring_up(&mut self) {
        if self.thread.is_some() {
            return;
        }
        self.stop.store(false, Ordering::SeqCst);
        self.thread = Some(spawn_server(
            self.socket.clone(),
            self.inner.clone(),
            self.recorder.clone(),
            self.stop.clone(),
        ));
    }
}

impl Drop for FakeLianLi {
    fn drop(&mut self) {
        self.disconnect();
    }
}

pub fn default_config() -> Value {
    json!({
        "turn_off_lcds_on_shutdown": true,
        "default_fps": 30.0,
        "lcds": [{
            "serial": DEVICE_ID,
            "type": "video",
            "path": "/var/lib/lianli/media/loop.mp4",
            "fps": 30.0,
            "orientation": 0.0
        }],
        "aio": {
            DEVICE_ID: {
                "pump_target_rpm": "off",
                "fan_speeds": ["off", "off", "off", "off"],
                "theme_index": 0,
                "brightness": 46,
                "rotation": 0,
                "loop_interval": 3,
                "str_color": [90, 35, 120, 255],
                "val_color": [90, 35, 120, 255],
                "unit_color": [255, 255, 255, 255]
            }
        },
        "rgb": { "enabled": true, "devices": [] },
        "fan_curves": [{ "name": "keep-me", "curve": [[30.0, 40.0]] }]
    })
}

pub fn config_with_empty_lcd() -> Value {
    let mut config = default_config();
    config["lcds"] = json!([
        {
            "serial": DEVICE_ID,
            "type": "video",
            "path": "/var/lib/lianli/media/loop.mp4",
            "fps": 30.0,
            "orientation": 0.0
        },
        {
            "serial": DEVICE_ID,
            "type": "color",
            "rgb": [0, 0, 0]
        }
    ]);
    config
}

fn device_json() -> Value {
    json!({
        "device_id": DEVICE_ID,
        "name": "Galahad II Vision AIO",
        "serial": DEVICE_ID,
        "vid": 1046,
        "pid": 29589,
        "has_lcd": true,
        "has_rgb": true,
        "has_fan": true,
        "has_pump": true,
        "has_pump_control": true,
        "fan_count": 1,
        "rgb_zone_count": 2,
        "screen_width": 480,
        "screen_height": 480
    })
}

fn spawn_server(
    socket: PathBuf,
    inner: Arc<Mutex<Inner>>,
    recorder: Recorder,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).expect("bind fake lianli socket");
    listener
        .set_nonblocking(true)
        .expect("nonblocking fake lianli");
    thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let inner = inner.clone();
                    let recorder = recorder.clone();
                    thread::spawn(move || handle_client(stream, inner, recorder));
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    })
}

fn handle_client(mut stream: UnixStream, inner: Arc<Mutex<Inner>>, recorder: Recorder) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let response = match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(request) => dispatch(request, &inner, &recorder),
        Err(_) => dispatch_loose(line.trim(), &inner, &recorder),
    };
    let mut encoded = serde_json::to_string(&response).unwrap();
    encoded.push('\n');
    let _ = stream.write_all(encoded.as_bytes());
}

fn dispatch_loose(line: &str, inner: &Arc<Mutex<Inner>>, recorder: &Recorder) -> IpcResponse {
    let value: Value = serde_json::from_str(line).unwrap_or(json!({}));
    let method = value
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if method == "Guarded" {
        let nested = value
            .get("params")
            .and_then(|p| p.get("request"))
            .cloned()
            .unwrap_or(json!({}));
        if let Ok(request) = serde_json::from_value::<IpcRequest>(nested) {
            return dispatch(request, inner, recorder);
        }
    }
    if let Ok(request) = serde_json::from_value::<IpcRequest>(value) {
        return dispatch(request, inner, recorder);
    }
    IpcResponse::Error {
        message: format!("unknown method {method}"),
    }
}

fn dispatch(request: IpcRequest, inner: &Arc<Mutex<Inner>>, recorder: &Recorder) -> IpcResponse {
    match request {
        IpcRequest::Guarded { guard, request } => {
            let expected = inner.lock().unwrap().instance_id.clone();
            if guard.instance_id != expected || guard.client_version != VERSION {
                return IpcResponse::Error {
                    message: "guard mismatch".into(),
                };
            }
            dispatch(*request, inner, recorder)
        }
        IpcRequest::Ping => IpcResponse::Ok {
            data: json!("pong"),
        },
        IpcRequest::GetDaemonInfo => {
            let inner = inner.lock().unwrap();
            IpcResponse::Ok {
                data: json!({
                    "version": VERSION,
                    "protocol_version": 1,
                    "instance_id": inner.instance_id,
                    "pid": 42,
                    "mode": "system",
                    "config_path": inner.config_path.display().to_string(),
                    "capabilities": ["guarded_writes"]
                }),
            }
        }
        IpcRequest::ListDevices => IpcResponse::Ok {
            data: json!(inner.lock().unwrap().devices.clone()),
        },
        IpcRequest::GetConfig => {
            let inner = inner.lock().unwrap();
            IpcResponse::Ok {
                data: visible_config(&inner),
            }
        }
        IpcRequest::GetTelemetry => {
            let mut guard = inner.lock().unwrap();
            tick(&mut guard);
            IpcResponse::Ok {
                data: telemetry(&guard),
            }
        }
        IpcRequest::GetRgbCapabilities => IpcResponse::Ok {
            data: json!([{
                "device_id": DEVICE_ID,
                "device_name": "Galahad II Vision AIO",
                "supported_modes": ["Off","Static","Rainbow","Breathing"],
                "supports_direct": false,
                "zones": [{"name":"Pump Head","led_count":12},{"name":"Fans","led_count":24}]
            }]),
        },
        IpcRequest::GetLcdTemplates | IpcRequest::ListSensors => IpcResponse::Ok { data: json!([]) },
        IpcRequest::CheckMediaAccess { lcds, .. } => check_media(&lcds),
        IpcRequest::SetConfig { config } => apply_config(inner, recorder, "SetConfig", config, true),
        IpcRequest::SetLcdMedia { device_id, config } => {
            set_lcd_media(inner, recorder, &device_id, config)
        }
        IpcRequest::SetLcdBrightness {
            device_id,
            brightness,
            ..
        } => {
            if brightness > 100 {
                return IpcResponse::Error {
                    message: "LCD brightness must be between 0 and 100".into(),
                };
            }
            let busy = {
                let mut guard = inner.lock().unwrap();
                tick(&mut guard);
                if let Some(entry) = guard
                    .config
                    .get_mut("aio")
                    .and_then(|aio| aio.get_mut(DEVICE_ID))
                    .and_then(|entry| entry.as_object_mut())
                {
                    entry.insert("brightness".into(), json!(brightness));
                }
                persist_disk(&guard);
                media_busy(&guard)
            };
            recorder.record(
                "lianli",
                format!("SetLcdBrightness:{brightness}"),
                json!({"device_id": device_id, "brightness": brightness}),
                busy,
            );
            IpcResponse::Ok {
                data: json!({"accepted": true, "applied": brightness}),
            }
        }
        IpcRequest::SetRgbEffect { zone, .. } => {
            recorder.record("lianli", format!("SetRgbEffect:{zone}"), json!({}), false);
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::SetRgbConfig { config } => {
            recorder.record("lianli", "SetRgbConfig", config, false);
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::RetryMedia => {
            recorder.record("lianli", "RetryMedia", json!({}), false);
            IpcResponse::Ok { data: json!(null) }
        }
        other => {
            recorder.record("lianli", format!("{other:?}"), json!({}), false);
            IpcResponse::Ok { data: json!(null) }
        }
    }
}

fn apply_config(
    inner: &Arc<Mutex<Inner>>,
    recorder: &Recorder,
    method: &str,
    config: Value,
    reload: bool,
) -> IpcResponse {
    let mut guard = inner.lock().unwrap();
    tick(&mut guard);
    let busy = media_busy(&guard);
    let previous_key = guard.last_lcd_key.clone();
    guard.config = config.clone();
    guard.disk_config = config.clone();
    persist_disk(&guard);
    recorder.record("lianli", method, config, busy);
    if reload {
        reload_media(&mut guard, previous_key, busy);
    }
    IpcResponse::Ok { data: json!(null) }
}

fn set_lcd_media(
    inner: &Arc<Mutex<Inner>>,
    recorder: &Recorder,
    device_id: &str,
    config: Value,
) -> IpcResponse {
    let mut guard = inner.lock().unwrap();
    tick(&mut guard);
    let busy = media_busy(&guard);
    let previous_key = guard.last_lcd_key.clone();
    let lcds = guard
        .config
        .as_object_mut()
        .and_then(|obj| obj.get_mut("lcds"))
        .and_then(|v| v.as_array_mut());
    let Some(lcds) = lcds else {
        return IpcResponse::Error {
            message: "no lcds".into(),
        };
    };
    if let Some(entry) = lcds.iter_mut().find(|entry| lcd_device_id(entry) == device_id) {
        *entry = config.clone();
    } else {
        lcds.push(config.clone());
    }
    guard.disk_config = guard.config.clone();
    persist_disk(&guard);
    recorder.record(
        "lianli",
        format!("SetLcdMedia:{device_id}"),
        config,
        busy,
    );
    reload_media(&mut guard, previous_key, busy);
    IpcResponse::Ok { data: json!(null) }
}

fn reload_media(inner: &mut Inner, previous_key: String, was_busy: bool) {
    let next_key = lcd_key(&inner.config);
    inner.last_lcd_key = next_key.clone();
    if was_busy {
        inner.prep.cancelled = true;
        inner.garbled = true;
        inner.prep.state = "failed";
        inner.prep.stage = Some("failed");
        inner.prep.error = Some("preparation cancelled by config reload".into());
    }
    inner.prep.generation = inner.prep.generation.wrapping_add(1);
    inner.prep.started = Instant::now();
    inner.prep.duration = inner.transcode;
    inner.prep.cancelled = false;
    inner.prep.error = None;
    if next_key == previous_key && !was_busy {
        inner.prep.state = "ready";
        inner.prep.stage = Some("frame_submitted");
        inner.garbled = false;
        return;
    }
    inner.prep.state = "preparing";
    inner.prep.stage = Some("starting_source");
}

fn tick(inner: &mut Inner) {
    if inner.prep.state != "preparing" {
        return;
    }
    if inner.prep.started.elapsed() >= inner.prep.duration {
        inner.prep.state = "ready";
        inner.prep.stage = Some("frame_submitted");
        inner.garbled = false;
    }
}

fn media_busy(inner: &Inner) -> bool {
    inner.prep.state == "preparing" || inner.prep.stage == Some("starting_source")
}

fn persist_disk(inner: &Inner) {
    let _ = fs::write(
        &inner.config_path,
        serde_json::to_vec_pretty(&inner.disk_config).unwrap_or_default(),
    );
}

fn visible_config(inner: &Inner) -> Value {
    let mut config = inner.config.clone();
    if inner.collapse_empty_lcds {
        if let Some(lcds) = config.get_mut("lcds").and_then(|v| v.as_array_mut()) {
            lcds.retain(|entry| {
                entry
                    .get("path")
                    .and_then(|v| v.as_str())
                    .is_some_and(|path| !path.is_empty())
            });
        }
    }
    config
}

fn telemetry(inner: &Inner) -> Value {
    json!({
        "fan_rpms": { DEVICE_ID: [1180, 2460] },
        "coolant_temps": { DEVICE_ID: 32.4 },
        "streaming_active": inner.prep.state == "ready",
        "media_preparation": {
            "0": {
                "generation": inner.prep.generation,
                "device_id": format!("serial:{DEVICE_ID}"),
                "state": inner.prep.state,
                "error": inner.prep.error,
                "runtime": {
                    "stage": inner.prep.stage.unwrap_or("frame_submitted"),
                    "fps_limit": 30.0,
                    "hardware_video_allowed": false
                }
            }
        }
    })
}

fn check_media(lcds: &[Value]) -> IpcResponse {
    let mut issues = Vec::new();
    for lcd in lcds {
        let path = lcd.get("path").and_then(|v| v.as_str()).unwrap_or("");
        if path.is_empty() {
            continue;
        }
        if !Path::new(path).is_file() {
            issues.push(json!({
                "path": path,
                "error": format!("Media file is not readable: {path}")
            }));
        }
    }
    IpcResponse::Ok {
        data: json!({
            "failed": issues.len(),
            "issues": issues
        }),
    }
}

fn lcd_device_id(entry: &Value) -> String {
    if let Some(serial) = entry.get("serial").and_then(|v| v.as_str()) {
        format!("serial:{serial}")
    } else if let Some(index) = entry.get("index").and_then(|v| v.as_u64()) {
        format!("index:{index}")
    } else {
        "unknown".into()
    }
}

fn lcd_key(config: &Value) -> String {
    config
        .get("lcds")
        .cloned()
        .unwrap_or(Value::Null)
        .to_string()
}
