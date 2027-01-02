use rgb_lianli::protocol::{IpcRequest, IpcResponse};
use rgb_lianli::{apply_aio_patch, pump_floor_percent, AioPatch, SpeedWrite};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

static ENV: OnceLock<Mutex<()>> = OnceLock::new();

struct Fake {
    config: Value,
    last_set: Option<Value>,
    methods: Vec<String>,
}

fn nick_config() -> Value {
    json!({
        "turn_off_lcds_on_shutdown": true,
        "default_fps": 30.0,
        "lcds": [
            {
                "serial": "hid:0416:7395:1-10.1",
                "type": "video",
                "path": "/mnt/media/loop.mp4",
                "fps": 30.0,
                "orientation": 0.0
            },
            {
                "serial": "hid:0416:7395:1-10.1",
                "type": "color",
                "rgb": [0, 0, 0]
            }
        ],
        "aio": {
            "hid:0416:7395:1-10.1": {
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

fn spawn_fake(socket: PathBuf) -> Arc<Mutex<Fake>> {
    spawn_fake_with_disk(socket, None)
}

fn spawn_fake_with_disk(socket: PathBuf, disk: Option<PathBuf>) -> Arc<Mutex<Fake>> {
    let state = Arc::new(Mutex::new(Fake {
        config: nick_config(),
        last_set: None,
        methods: Vec::new(),
    }));
    let config_path = disk
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "/var/lib/lianli/config.json".into());
    let thread_state = state.clone();
    let thread_config_path = config_path.clone();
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
            let value: Value = serde_json::from_str(line.trim()).unwrap_or(json!({}));
            let method = value.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let inner = if method == "Guarded" {
                value
                    .get("params")
                    .and_then(|p| p.get("request"))
                    .cloned()
                    .unwrap_or(json!({}))
            } else {
                value.clone()
            };
            let inner_method = inner.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let response = handle(
                inner_method,
                inner.get("params"),
                &thread_state,
                &thread_config_path,
            );
            let mut encoded = serde_json::to_string(&response).unwrap();
            encoded.push('\n');
            let _ = stream.write_all(encoded.as_bytes());
        }
    });
    thread::sleep(Duration::from_millis(30));
    state
}

fn handle(
    method: &str,
    params: Option<&Value>,
    state: &Arc<Mutex<Fake>>,
    config_path: &str,
) -> IpcResponse {
    match method {
        "GetDaemonInfo" => IpcResponse::Ok {
            data: json!({
                "version": "1.1.6",
                "protocol_version": 1,
                "instance_id": "test-instance",
                "pid": 42,
                "mode": "system",
                "config_path": config_path,
                "capabilities": ["guarded_writes"]
            }),
        },
        "ListDevices" => IpcResponse::Ok {
            data: json!([{
                "device_id": "hid:0416:7395:1-10.1",
                "name": "Galahad II Vision AIO",
                "serial": "hid:0416:7395:1-10.1",
                "vid": 1046,
                "pid": 29589,
                "has_lcd": true,
                "has_rgb": true,
                "has_fan": true,
                "has_pump": true,
                "has_pump_control": true,
                "fan_count": 1
            }]),
        },
        "GetConfig" => IpcResponse::Ok {
            data: state.lock().unwrap().config.clone(),
        },
        "GetTelemetry" => IpcResponse::Ok {
            data: json!({
                "fan_rpms": { "hid:0416:7395:1-10.1": [1180, 2460] },
                "coolant_temps": { "hid:0416:7395:1-10.1": 32.4 },
                "streaming_active": true
            }),
        },
        "GetLcdTemplates" | "ListSensors" => IpcResponse::Ok { data: json!([]) },
        "SetConfig" => {
            let config = params
                .and_then(|p| p.get("config"))
                .cloned()
                .unwrap_or(Value::Null);
            let mut fake = state.lock().unwrap();
            fake.methods.push("SetConfig".into());
            fake.last_set = Some(config.clone());
            fake.config = config;
            IpcResponse::Ok { data: json!(null) }
        }
        "SetLcdMedia" => {
            let device_id = params
                .and_then(|p| p.get("device_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let config = params
                .and_then(|p| p.get("config"))
                .cloned()
                .unwrap_or(Value::Null);
            let mut fake = state.lock().unwrap();
            fake.methods.push(format!("SetLcdMedia:{device_id}"));
            fake.last_set = Some(config.clone());
            if let Some(lcds) = fake.config.get_mut("lcds").and_then(|v| v.as_array_mut()) {
                if let Some(entry) = lcds.first_mut() {
                    *entry = config;
                }
            }
            IpcResponse::Ok { data: json!(null) }
        }
        "SetLcdBrightness" => {
            state
                .lock()
                .unwrap()
                .methods
                .push("SetLcdBrightness".into());
            IpcResponse::Ok { data: json!(null) }
        }
        _ => IpcResponse::Ok { data: json!(null) },
    }
}

#[test]
fn read_modify_write_changes_only_requested_aio_fields() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    let snapshot = apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            rotation: Some(1),
            ..AioPatch::default()
        },
    )
    .unwrap();
    assert_eq!(snapshot.lcd.as_ref().unwrap().rotation, 1);
    let written = fake.lock().unwrap().last_set.clone().unwrap();
    let aio = &written["aio"]["hid:0416:7395:1-10.1"];
    assert_eq!(aio["rotation"], 1);
    assert_eq!(aio["brightness"], 46);
    assert_eq!(aio["pump_target_rpm"], "off");
    assert_eq!(aio["fan_speeds"], json!(["off", "off", "off", "off"]));
    assert_eq!(aio["theme_index"], 0);
    assert_eq!(aio["str_color"], json!([90, 35, 120, 255]));
    assert_eq!(written["lcds"].as_array().unwrap().len(), 2);
    assert_eq!(written["lcds"][1]["type"], "color");
    assert_eq!(written["fan_curves"][0]["name"], "keep-me");
    assert_eq!(written["rgb"]["enabled"], true);
}

#[test]
fn concurrent_gui_fields_survive_a_later_write() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    {
        let mut state = fake.lock().unwrap();
        state.config["aio"]["hid:0416:7395:1-10.1"]["theme_index"] = json!(4);
        state.config["aio"]["hid:0416:7395:1-10.1"]["rotation"] = json!(2);
    }
    apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            fans: Some(SpeedWrite::Fixed { percent: 40 }),
            ..AioPatch::default()
        },
    )
    .unwrap();
    let written = fake.lock().unwrap().last_set.clone().unwrap();
    let aio = &written["aio"]["hid:0416:7395:1-10.1"];
    assert_eq!(aio["theme_index"], 4);
    assert_eq!(aio["rotation"], 2);
    assert_eq!(aio["fan_speeds"][0], json!(102));
    assert_eq!(aio["fan_speeds"][1], "off");
    assert_eq!(aio["pump_target_rpm"], "off");
}

#[test]
fn pump_floor_rejects_speeds_below_vision_limit() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    let err = apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            pump: Some(SpeedWrite::Fixed { percent: 10 }),
            ..AioPatch::default()
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("20%"));
    assert!(fake.lock().unwrap().last_set.is_none());
    assert_eq!(pump_floor_percent(0x7395), 20);

    apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            pump: Some(SpeedWrite::Fixed { percent: 70 }),
            ..AioPatch::default()
        },
    )
    .unwrap();
    let written = fake.lock().unwrap().last_set.clone().unwrap();
    assert_ne!(
        written["aio"]["hid:0416:7395:1-10.1"]["pump_target_rpm"],
        "off"
    );
}

#[test]
fn media_path_change_lands_and_keeps_extra_lcd_entries() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let disk = dir.path().join("config.json");
    let mut on_disk = nick_config();
    // Daemon GetConfig returns the collapsed in-memory view; the file still
    // has the duplicate empty entry Nick asked to leave alone.
    std::fs::write(&disk, serde_json::to_vec_pretty(&on_disk).unwrap()).unwrap();
    let fake = spawn_fake_with_disk(socket.clone(), Some(disk));
    {
        let mut state = fake.lock().unwrap();
        state.config["lcds"] = json!([on_disk["lcds"][0].clone()]);
    }
    let new_path = "/var/lib/rgb-master/lcd-media/next.mp4";
    apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            lcd_type: Some("video".into()),
            lcd_path: Some(new_path.into()),
            ..AioPatch::default()
        },
    )
    .unwrap();
    let fake = fake.lock().unwrap();
    assert!(fake.methods.iter().any(|method| method == "SetConfig"));
    assert!(!fake.methods.iter().any(|method| method.starts_with("SetLcdMedia")));
    let written = fake.last_set.clone().unwrap();
    assert_eq!(written["lcds"][0]["path"], new_path);
    assert_eq!(written["lcds"].as_array().unwrap().len(), 2);
    assert_eq!(written["lcds"][1]["type"], "color");
    assert_eq!(
        written["aio"]["hid:0416:7395:1-10.1"]["pump_target_rpm"],
        "off"
    );
    on_disk["lcds"][0]["path"] = json!(new_path);
}

#[test]
fn migrates_tmp_media_and_repoints_the_lcd_path() {
    let _guard = ENV.get_or_init(|| Mutex::new(())).lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let disk = dir.path().join("config.json");
    let legacy = dir.path().join("legacy");
    let dest = dir.path().join("lcd-media");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(legacy.join("clip one.mp4"), b"video").unwrap();
    let mut on_disk = nick_config();
    on_disk["lcds"][0]["path"] = json!(legacy.join("clip one.mp4").display().to_string());
    std::fs::write(&disk, serde_json::to_vec_pretty(&on_disk).unwrap()).unwrap();
    let fake = spawn_fake_with_disk(socket.clone(), Some(disk));
    fake.lock().unwrap().config = on_disk;
    std::env::set_var("RGB_MASTER_LIANLI_MEDIA_DIR", &dest);
    std::env::set_var("RGB_MASTER_LIANLI_MEDIA_LEGACY_DIR", &legacy);
    rgb_lianli::migrate_staged_media(&socket).unwrap();
    std::env::remove_var("RGB_MASTER_LIANLI_MEDIA_DIR");
    std::env::remove_var("RGB_MASTER_LIANLI_MEDIA_LEGACY_DIR");
    assert!(dest.join("clip_one.mp4").is_file());
    let written = fake.lock().unwrap().last_set.clone().unwrap();
    assert_eq!(
        written["lcds"][0]["path"],
        dest.join("clip_one.mp4").display().to_string()
    );
    assert_eq!(written["lcds"].as_array().unwrap().len(), 2);
}

#[test]
fn media_change_uses_set_lcd_media_and_identical_retry_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    let patch = AioPatch {
        device_id: "hid:0416:7395:1-10.1".into(),
        lcd_type: Some("video".into()),
        lcd_path: Some("/ntfs/multimediaFiles/videos/Milky Way - 10339.mp4".into()),
        ..AioPatch::default()
    };
    apply_aio_patch(&socket, &patch).unwrap();
    apply_aio_patch(&socket, &patch).unwrap();
    let fake = fake.lock().unwrap();
    let media_writes = fake
        .methods
        .iter()
        .filter(|method| method.starts_with("SetLcdMedia"))
        .count();
    assert_eq!(media_writes, 1);
    assert!(!fake.methods.iter().any(|method| method == "SetConfig"));
    assert_eq!(
        fake.config["lcds"][0]["path"],
        "/ntfs/multimediaFiles/videos/Milky Way - 10339.mp4"
    );
    assert_eq!(fake.config["lcds"].as_array().unwrap().len(), 2);
}

#[test]
fn fan_change_uses_set_config_and_leaves_lcd_media_alone() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            fans: Some(SpeedWrite::Fixed { percent: 40 }),
            ..AioPatch::default()
        },
    )
    .unwrap();
    let fake = fake.lock().unwrap();
    assert!(fake.methods.iter().any(|method| method == "SetConfig"));
    assert!(!fake.methods.iter().any(|method| method.starts_with("SetLcdMedia")));
    assert_eq!(fake.config["lcds"][0]["path"], "/mnt/media/loop.mp4");
}

#[test]
fn brightness_change_uses_set_lcd_brightness() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("lianli.sock");
    let fake = spawn_fake(socket.clone());
    apply_aio_patch(
        &socket,
        &AioPatch {
            device_id: "hid:0416:7395:1-10.1".into(),
            brightness: Some(70),
            ..AioPatch::default()
        },
    )
    .unwrap();
    let fake = fake.lock().unwrap();
    assert_eq!(fake.methods, vec!["SetLcdBrightness".to_string()]);
}

#[test]
fn unused_ipc_request_variants_round_trip() {
    let request = IpcRequest::SetConfig {
        config: json!({"aio": {}}),
    };
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(encoded["method"], "SetConfig");
}
