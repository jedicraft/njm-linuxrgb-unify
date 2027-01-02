use rgb_core::backend::{LcdControl, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceMatch};
use rgb_core::effect::{DeviceSetting, Effect, LcdSetting, ZoneSetting};
use rgb_lianli::protocol::{IpcRequest, IpcResponse};
use rgb_lianli::{LianLiBackend, LianLiClient};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct Recorded {
    methods: Vec<String>,
    guarded: usize,
}

fn spawn_mock(socket: PathBuf) -> Arc<Mutex<Recorded>> {
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_thread = recorded.clone();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let request: IpcRequest = match serde_json::from_str(line.trim()) {
                Ok(req) => req,
                Err(_) => {
                    // Accept loosely typed JSON so Guarded nested requests still record.
                    let value: serde_json::Value =
                        serde_json::from_str(line.trim()).unwrap_or(json!({}));
                    let method = value
                        .get("method")
                        .and_then(|m| m.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    recorded_thread.lock().unwrap().methods.push(method);
                    let response = IpcResponse::Ok { data: json!(null) };
                    let mut encoded = serde_json::to_string(&response).unwrap();
                    encoded.push('\n');
                    let _ = stream.write_all(encoded.as_bytes());
                    continue;
                }
            };
            let response = handle(&request, &recorded_thread);
            let mut encoded = serde_json::to_string(&response).unwrap();
            encoded.push('\n');
            let _ = stream.write_all(encoded.as_bytes());
        }
    });
    thread::sleep(Duration::from_millis(30));
    recorded
}

fn handle(request: &IpcRequest, recorded: &Arc<Mutex<Recorded>>) -> IpcResponse {
    match request {
        IpcRequest::Ping => {
            recorded.lock().unwrap().methods.push("Ping".into());
            IpcResponse::Ok {
                data: json!("pong"),
            }
        }
        IpcRequest::GetDaemonInfo => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push("GetDaemonInfo".into());
            IpcResponse::Ok {
                data: json!({
                    "version": "1.1.6",
                    "protocol_version": 1,
                    "instance_id": "test-instance",
                    "pid": 42,
                    "mode": "system",
                    "config_path": "/var/lib/lianli/config.json",
                    "capabilities": ["guarded_writes"]
                }),
            }
        }
        IpcRequest::ListDevices => {
            recorded.lock().unwrap().methods.push("ListDevices".into());
            IpcResponse::Ok {
                data: json!([{
                    "device_id": "hid:0416:7395:1-10.1",
                    "name": "Galahad II LCD",
                    "serial": "hid:0416:7395:1-10.1",
                    "vid": 1046,
                    "pid": 29589,
                    "has_lcd": true,
                    "has_rgb": true,
                    "rgb_zone_count": 2
                }]),
            }
        }
        IpcRequest::Guarded { request, guard } => {
            recorded.lock().unwrap().guarded += 1;
            recorded
                .lock()
                .unwrap()
                .methods
                .push(format!("Guarded:{}", method_name(request)));
            if guard.instance_id != "test-instance" || guard.client_version != "1.1.6" {
                return IpcResponse::Error {
                    message: "guard mismatch".into(),
                };
            }
            handle(request, recorded)
        }
        IpcRequest::SetRgbEffect { zone, .. } => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push(format!("SetRgbEffect:{zone}"));
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::SetRgbConfig { .. } => {
            recorded.lock().unwrap().methods.push("SetRgbConfig".into());
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::SetRgbDirect { .. } => {
            recorded.lock().unwrap().methods.push("SetRgbDirect".into());
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::GetConfig => {
            recorded.lock().unwrap().methods.push("GetConfig".into());
            IpcResponse::Ok {
                data: json!({
                    "lcds": [{
                        "index": null,
                        "serial": "hid:0416:7395:1-10.1",
                        "type": "video",
                        "path": "/var/lib/lianli/media/loop.mp4",
                        "fps": 30.0,
                        "rgb": [90, 35, 120],
                        "orientation": 0.0
                    }],
                    "aio": {
                        "hid:0416:7395:1-10.1": { "brightness": 46 }
                    },
                    "rgb": {
                        "devices": [{
                            "device_id": "hid:0416:7395:1-10.1",
                            "zones": [
                                {"zone_index": 0, "effect": {"mode": "Static", "colors": [[1,2,3]], "speed": 2, "brightness": 4, "direction": "Clockwise", "scope": "All", "disabled": false}},
                                {"zone_index": 1, "effect": {"mode": "Static", "colors": [[1,2,3]], "speed": 2, "brightness": 4, "direction": "Clockwise", "scope": "All", "disabled": false}}
                            ]
                        }]
                    }
                }),
            }
        }
        IpcRequest::GetRgbCapabilities => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push("GetRgbCapabilities".into());
            IpcResponse::Ok {
                data: json!([{
                    "device_id": "hid:0416:7395:1-10.1",
                    "device_name": "Galahad II Vision AIO",
                    "supported_modes": ["Off","Static","Rainbow","RainbowMorph","Breathing","Runway","Meteor"],
                    "supports_direct": false,
                    "zones": [{"name":"Pump Head","led_count":12},{"name":"Fans","led_count":24}]
                }]),
            }
        }
        IpcRequest::SetLcdMedia { device_id, .. } => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push(format!("SetLcdMedia:{device_id}"));
            IpcResponse::Ok { data: json!(null) }
        }
        IpcRequest::SetLcdBrightness { brightness, .. } => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push(format!("SetLcdBrightness:{brightness}"));
            IpcResponse::Ok { data: json!(null) }
        }
        other => {
            recorded
                .lock()
                .unwrap()
                .methods
                .push(method_name(other).into());
            IpcResponse::Ok { data: json!(null) }
        }
    }
}

fn method_name(request: &IpcRequest) -> &'static str {
    match request {
        IpcRequest::Ping => "Ping",
        IpcRequest::GetDaemonInfo => "GetDaemonInfo",
        IpcRequest::ListDevices => "ListDevices",
        IpcRequest::GetConfig => "GetConfig",
        IpcRequest::GetRgbCapabilities => "GetRgbCapabilities",
        IpcRequest::GetTelemetry => "GetTelemetry",
        IpcRequest::Guarded { .. } => "Guarded",
        IpcRequest::SetRgbEffect { .. } => "SetRgbEffect",
        IpcRequest::SetRgbDirect { .. } => "SetRgbDirect",
        IpcRequest::SetLcdMedia { .. } => "SetLcdMedia",
        IpcRequest::SetLcdBrightness { .. } => "SetLcdBrightness",
        IpcRequest::SetRgbConfig { .. } => "SetRgbConfig",
        IpcRequest::SetConfig { .. } => "SetConfig",
        IpcRequest::ListSensors => "ListSensors",
        IpcRequest::GetLcdTemplates => "GetLcdTemplates",
        IpcRequest::CheckMediaAccess { .. } => "CheckMediaAccess",
        IpcRequest::RenderTemplatePreview { .. } => "RenderTemplatePreview",
        IpcRequest::RetryMedia => "RetryMedia",
    }
}

#[test]
fn json_ipc_framing_get_daemon_info_and_guarded_write() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let recorded = spawn_mock(socket.clone());

    let mut client = LianLiClient::new(&socket);
    client.ping().unwrap();
    let info = client.daemon_info().unwrap();
    assert_eq!(info.version, "1.1.6");
    assert_eq!(info.instance_id, "test-instance");
    client
        .set_rgb_effect(
            "hid:0416:7395:1-10.1",
            0,
            rgb_lianli::protocol::RgbEffect::static_color([0x5A, 0x23, 0x78]),
        )
        .unwrap();

    let rec = recorded.lock().unwrap();
    assert!(rec.methods.iter().any(|m| m == "Ping"));
    assert!(rec.methods.iter().any(|m| m == "GetDaemonInfo"));
    assert!(rec.guarded >= 1);
    assert!(rec.methods.iter().any(|m| m.starts_with("SetRgbEffect")));
}

#[test]
fn backend_applies_rgb_and_lcd_over_unix_socket() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let recorded = spawn_mock(socket.clone());
    let mut backend = LianLiBackend::new(&socket);

    let devices = backend.discover().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id.as_str(), "hid:0416:7395:1-10.1");
    assert!(
        !devices[0]
            .modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case("Direct")),
        "Galahad II Vision must not advertise Direct"
    );
    assert_eq!(devices[0].active_mode.as_deref(), Some("Static"));

    backend
        .apply_device(&DeviceSetting {
            id: "hid:0416:7395:1-10.1".into(),
            name: Some("Lian Li Galahad II LCD".into()),
            backend: BackendKind::LianLi,
            match_by: DeviceMatch {
                serial: Some("hid:0416:7395:1-10.1".into()),
                ..DeviceMatch::default()
            },
            zones: vec![
                ZoneSetting {
                    name: "Pump block".into(),
                    index: Some(0),
                    effect: Effect::Static {
                        color: Rgb::DEFAULT_PURPLE,
                    },
                },
                ZoneSetting {
                    name: "Cooler fans".into(),
                    index: Some(1),
                    effect: Effect::Static {
                        color: Rgb::DEFAULT_PURPLE,
                    },
                },
            ],
            effect: None,
            lcd: None,
            keyboard: Default::default(),
        })
        .unwrap();

    backend
        .apply_lcd(
            "hid:0416:7395:1-10.1",
            &LcdSetting {
                brightness: Some(80),
                media_type: Some("video".into()),
                media_path: Some("/var/lib/lianli/media/loop.mp4".into()),
                fps: Some(30.0),
                overlay_color: Some(Rgb::new(1, 2, 3)),
                serial: Some("hid:0416:7395:1-10.1".into()),
                ..LcdSetting::default()
            },
        )
        .unwrap();

    let rec = recorded.lock().unwrap();
    assert!(rec.methods.iter().any(|m| m == "SetRgbEffect:0"));
    assert!(rec.methods.iter().any(|m| m == "SetRgbEffect:1"));
    assert!(rec.methods.iter().any(|m| m == "SetRgbConfig"));
    assert!(rec
        .methods
        .iter()
        .any(|m| m == "SetLcdMedia:serial:hid:0416:7395:1-10.1"));
    assert!(rec.methods.iter().any(|m| m == "SetLcdBrightness:80"));
}

#[test]
fn unset_lcd_fields_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let recorded = spawn_mock(socket.clone());
    let mut backend = LianLiBackend::new(&socket);
    backend
        .apply_lcd("hid:0416:7395:1-10.1", &LcdSetting::default())
        .unwrap();
    let rec = recorded.lock().unwrap();
    assert!(!rec.methods.iter().any(|m| m.starts_with("SetLcdMedia")));
    assert!(!rec
        .methods
        .iter()
        .any(|m| m.starts_with("SetLcdBrightness")));
}

#[test]
fn identical_brightness_is_not_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let recorded = spawn_mock(socket.clone());
    let mut backend = LianLiBackend::new(&socket);
    backend
        .apply_lcd(
            "hid:0416:7395:1-10.1",
            &LcdSetting {
                brightness: Some(46),
                ..LcdSetting::default()
            },
        )
        .unwrap();
    let rec = recorded.lock().unwrap();
    assert!(!rec
        .methods
        .iter()
        .any(|m| m.starts_with("SetLcdBrightness")));
}

#[test]
fn newline_delimited_request_round_trip() {
    let request = IpcRequest::GetDaemonInfo;
    let encoded = serde_json::to_string(&request).unwrap();
    assert!(encoded.contains("GetDaemonInfo"));
    let decoded: IpcRequest = serde_json::from_str(&encoded).unwrap();
    assert!(matches!(decoded, IpcRequest::GetDaemonInfo));
}
