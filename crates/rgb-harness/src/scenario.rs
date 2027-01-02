use crate::invariants::check_invariants;
use crate::world::{aio_snapshot, device_id_from, patch, World, WorldOptions};
use rgb_core::ipc::{DaemonRequest, DaemonResponse};
use rgb_ui::cooling::CoolingWorker;
use rgb_ui::lianli::LianLiWorker;
use rgb_ui::Client;
use serde_json::json;
use std::thread;
use std::time::{Duration, Instant};

pub struct Scenario {
    pub name: &'static str,
    pub run: fn(),
}

pub fn named_scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "browse-then-apply-media",
            run: browse_then_apply_media,
        },
        Scenario {
            name: "rapid-brightness-and-fan",
            run: rapid_slider_drags,
        },
        Scenario {
            name: "fan-change-mid-transcode",
            run: fan_change_mid_transcode,
        },
        Scenario {
            name: "media-change-mid-transcode",
            run: media_change_mid_transcode,
        },
        Scenario {
            name: "service-restart-reconnect",
            run: service_restart_reconnect,
        },
        Scenario {
            name: "device-disappears",
            run: device_disappears,
        },
        Scenario {
            name: "extra-empty-lcd-entry",
            run: extra_empty_lcd_entry,
        },
        Scenario {
            name: "missing-or-unreadable-media",
            run: missing_or_unreadable_media,
        },
        Scenario {
            name: "boot-before-services",
            run: boot_before_services,
        },
        Scenario {
            name: "coolercontrol-token-failure",
            run: coolercontrol_token_failure,
        },
        Scenario {
            name: "randomized-user-actions",
            run: randomized_user_actions,
        },
        Scenario {
            name: "status-during-lcd-transcode",
            run: status_during_lcd_transcode,
        },
    ]
}

pub fn run_named_scenarios() {
    for scenario in named_scenarios() {
        eprintln!("scenario {}", scenario.name);
        (scenario.run)();
    }
}

fn browse_then_apply_media() {
    let world = World::boot();
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let path = world.media_file("picked.mp4");
    let client = Client::new(&world.socket);
    let worker = LianLiWorker::spawn(client);
    wait_worker_ready(&worker);
    worker.check_media(path.display().to_string(), "video".into());
    wait_path(&worker, path.to_str().unwrap());
    worker.check_media(path.display().to_string(), "video".into());
    thread::sleep(Duration::from_millis(400));
    world.wait_media_idle();
    let writes = world.recorder.count_prefix("SetLcdMedia") + world.recorder.count_prefix("SetConfig");
    assert!(
        writes <= 1,
        "browse/apply wrote media {writes} times: {:?}",
        world.recorder.methods()
    );
    let _ = device;
    check_invariants(&world).assert_ok();
}

fn rapid_slider_drags() {
    let world = World::boot();
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let worker = LianLiWorker::spawn(Client::new(&world.socket));
    wait_worker_ready(&worker);
    for brightness in [50, 55, 60, 62, 70, 71, 80] {
        worker.set_brightness(brightness);
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(400));
    for percent in [30, 35, 40, 45, 50] {
        let response = world.write_aio(patch(
            &device,
            json!({"fans": {"mode": "fixed", "percent": percent}}),
        ));
        assert!(matches!(response, DaemonResponse::Ok { .. }), "{response:?}");
    }
    check_invariants(&world).assert_ok();
}

fn fan_change_mid_transcode() {
    let world = World::boot_with(WorldOptions {
        transcode: Duration::from_millis(1200),
        ..WorldOptions::default()
    });
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let path = world.media_file("slow.mp4");
    let response = world.write_aio(patch(
        &device,
        json!({"lcd_type": "video", "lcd_path": path.display().to_string()}),
    ));
    assert!(matches!(response, DaemonResponse::Ok { .. }), "{response:?}");
    assert!(world.lianli.media_busy() || world.recorder.count_prefix("SetLcdMedia") == 1);
    let fan = world.write_aio(patch(
        &device,
        json!({"fans": {"mode": "fixed", "percent": 40}}),
    ));
    assert!(matches!(fan, DaemonResponse::Ok { .. }), "{fan:?}");
    world.wait_media_idle();
    check_invariants(&world).assert_ok();
}

fn media_change_mid_transcode() {
    let world = World::boot_with(WorldOptions {
        transcode: Duration::from_millis(1200),
        ..WorldOptions::default()
    });
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let first = world.media_file("one.mp4");
    let second = world.media_file("two.mp4");
    let _ = world.write_aio(patch(
        &device,
        json!({"lcd_type": "video", "lcd_path": first.display().to_string()}),
    ));
    let response = world.write_aio(patch(
        &device,
        json!({"lcd_type": "video", "lcd_path": second.display().to_string()}),
    ));
    assert!(matches!(response, DaemonResponse::Ok { .. }), "{response:?}");
    world.wait_media_idle();
    let path = world.lianli.config()["lcds"][0]["path"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(path, second.display().to_string());
    check_invariants(&world).assert_ok();
}

fn service_restart_reconnect() {
    let mut world = World::boot();
    let _ = wait_aio(&world);
    world.lianli.restart();
    world.openrgb.restart();
    world.cooler.restart();
    thread::sleep(Duration::from_millis(200));
    let status = world.request_ok(&DaemonRequest::Status);
    assert!(status.get("version").is_some());
    let snapshot = aio_snapshot(&world);
    assert_eq!(snapshot.get("available").and_then(|v| v.as_bool()), Some(true));
    check_invariants(&world).assert_ok();
}

fn device_disappears() {
    let world = World::boot();
    let _ = wait_aio(&world);
    world.lianli.remove_device();
    world.hidraw.disappear();
    let snapshot = aio_snapshot(&world);
    assert_eq!(
        snapshot.get("available").and_then(|v| v.as_bool()),
        Some(false)
    );
    let response = world.write_aio(json!({
        "device_id": crate::lianli::DEVICE_ID,
        "brightness": 40
    }));
    assert!(matches!(response, DaemonResponse::Error { .. }), "{response:?}");
    let status = world.request(&DaemonRequest::Status);
    assert!(matches!(status, DaemonResponse::Ok { .. }));
}

fn extra_empty_lcd_entry() {
    let world = World::boot_with(WorldOptions {
        extra_lcd: true,
        collapse_lcds: true,
        ..WorldOptions::default()
    });
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let path = world.media_file("keep-extra.mp4");
    let response = world.write_aio(patch(
        &device,
        json!({"lcd_type": "video", "lcd_path": path.display().to_string()}),
    ));
    assert!(matches!(response, DaemonResponse::Ok { .. }), "{response:?}");
    world.wait_media_idle();
    check_invariants(&world).assert_ok();
}

fn missing_or_unreadable_media() {
    let world = World::boot();
    let _ = wait_aio(&world);
    let missing = world.media_dir.join("nope.mp4");
    match world.request(&DaemonRequest::LianliCheckMedia {
        path: missing.display().to_string(),
        media_type: "video".into(),
    }) {
        DaemonResponse::Ok { data } => {
            assert_eq!(data.get("readable").and_then(|v| v.as_bool()), Some(false));
        }
        DaemonResponse::Error { message } => {
            assert!(message.contains("readable") || message.contains("not"), "{message}");
        }
    }
    let worker = LianLiWorker::spawn(Client::new(&world.socket));
    wait_worker_ready(&worker);
    worker.check_media(missing.display().to_string(), "video".into());
    let start = Instant::now();
    loop {
        let view = worker.view();
        if view.error.is_some() || view.media_offer_copy {
            break;
        }
        if start.elapsed() > Duration::from_secs(3) {
            panic!("missing media error was swallowed: {:?}", view.error);
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn boot_before_services() {
    let mut world = World::boot_with(WorldOptions {
        start_services: false,
        apply_on_boot: true,
        ..WorldOptions::default()
    });
    let status = world.request_ok(&DaemonRequest::Status);
    assert_eq!(status.get("lianli_up").and_then(|v| v.as_bool()), Some(false));
    world.lianli.bring_up();
    let start = Instant::now();
    loop {
        let snapshot = aio_snapshot(&world);
        if snapshot.get("available").and_then(|v| v.as_bool()) == Some(true) {
            break;
        }
        if start.elapsed() > Duration::from_secs(6) {
            panic!("lianli did not recover after late start: {snapshot}");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn coolercontrol_token_failure() {
    let world = World::boot();
    world.cooler.reject_token(true);
    std::env::set_var("RGB_MASTER_CONFIG_DIR", world.dir.path().join("rgb-config"));
    std::env::set_var("RGB_MASTER_DISABLE_KEYRING", "1");
    std::env::set_var("RGB_MASTER_COOLERCONTROL_TOKEN", world.cooler.token());
    std::fs::create_dir_all(world.dir.path().join("rgb-config")).unwrap();
    std::fs::write(
        world.dir.path().join("rgb-config/cooling.toml"),
        format!("host = \"127.0.0.1\"\nport = {}\n", world.cooler.port()),
    )
    .unwrap();
    let worker = CoolingWorker::spawn();
    let start = Instant::now();
    loop {
        let view = worker.view();
        match view.phase {
            rgb_coolercontrol::SessionPhase::NeedsPassword { .. }
            | rgb_coolercontrol::SessionPhase::Unavailable { .. } => break,
            rgb_coolercontrol::SessionPhase::Ready => {
                if start.elapsed() > Duration::from_secs(3) {
                    panic!("rejected token still looked ready");
                }
            }
        }
        if start.elapsed() > Duration::from_secs(4) {
            panic!("CoolerControl auth failure was not surfaced: {:?}", view.phase);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn randomized_user_actions() {
    let world = World::boot_with(WorldOptions {
        transcode: Duration::from_millis(400),
        ..WorldOptions::default()
    });
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let mut seed = 0xC0FFEE_u64;
    let media = [
        world.media_file("rand-a.mp4"),
        world.media_file("rand-b.mp4"),
        world.media_file("rand-c.gif"),
    ];
    for _ in 0..18 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        match seed % 5 {
            0 => {
                let path = &media[(seed as usize / 5) % media.len()];
                let kind = if path.extension().and_then(|e| e.to_str()) == Some("gif") {
                    "gif"
                } else {
                    "video"
                };
                let _ = world.write_aio(patch(
                    &device,
                    json!({"lcd_type": kind, "lcd_path": path.display().to_string()}),
                ));
            }
            1 => {
                let _ = world.write_aio(patch(
                    &device,
                    json!({"brightness": 40 + (seed % 50) as u8}),
                ));
            }
            2 => {
                let _ = world.write_aio(patch(
                    &device,
                    json!({"fans": {"mode": "fixed", "percent": 20 + (seed % 60) as u8}}),
                ));
            }
            3 => {
                let _ = world.write_aio(patch(
                    &device,
                    json!({"pump": {"mode": "fixed", "percent": 20 + (seed % 40) as u8}}),
                ));
            }
            _ => {
                let _ = aio_snapshot(&world);
            }
        }
        thread::sleep(Duration::from_millis(30));
    }
    world.wait_media_idle();
    check_invariants(&world).assert_ok();
}

fn wait_aio(world: &World) -> serde_json::Value {
    let start = Instant::now();
    loop {
        let snapshot = aio_snapshot(world);
        if snapshot.get("available").and_then(|v| v.as_bool()) == Some(true) {
            return snapshot;
        }
        if start.elapsed() > Duration::from_secs(4) {
            panic!("AIO snapshot unavailable: {snapshot}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_worker_ready(worker: &LianLiWorker) {
    let start = Instant::now();
    loop {
        if worker.view().snapshot.available {
            return;
        }
        if start.elapsed() > Duration::from_secs(4) {
            panic!("UI worker never saw the AIO");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn status_during_lcd_transcode() {
    let world = World::boot_with(WorldOptions {
        transcode: Duration::from_millis(2500),
        ..WorldOptions::default()
    });
    let snapshot = wait_aio(&world);
    let device = device_id_from(&snapshot);
    let path = world.media_file("stall.mp4");
    let socket = world.socket.clone();
    let patch = patch(
        &device,
        json!({"lcd_type": "video", "lcd_path": path.display().to_string()}),
    );
    let writer = thread::spawn(move || {
        let world_socket = socket;
        let mut stream = std::os::unix::net::UnixStream::connect(&world_socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(25)))
            .unwrap();
        let request = DaemonRequest::LianliAioWrite { patch };
        let mut encoded = serde_json::to_string(&request).unwrap();
        encoded.push('\n');
        use std::io::Write;
        stream.write_all(encoded.as_bytes()).unwrap();
        let mut reader = std::io::BufReader::new(stream);
        let mut line = String::new();
        use std::io::BufRead;
        reader.read_line(&mut line).unwrap();
        line
    });
    thread::sleep(Duration::from_millis(250));
    assert!(
        world.lianli.media_busy() || !writer.is_finished(),
        "media write finished before the stall check"
    );
    let start = Instant::now();
    let status = world.request_timeout(&DaemonRequest::Status, Duration::from_millis(800));
    assert!(
        matches!(status, DaemonResponse::Ok { .. }),
        "status blocked during LCD transcode: {status:?}"
    );
    assert!(
        start.elapsed() < Duration::from_millis(800),
        "status took {:?} while LCD media was preparing",
        start.elapsed()
    );
    let _ = writer.join();
    world.wait_media_idle();
    check_invariants(&world).assert_ok();
}

fn wait_path(worker: &LianLiWorker, path: &str) {
    let start = Instant::now();
    loop {
        let view = worker.view();
        if view
            .snapshot
            .lcd
            .as_ref()
            .and_then(|lcd| lcd.path.as_deref())
            == Some(path)
        {
            return;
        }
        if start.elapsed() > Duration::from_secs(6) {
            panic!("media path {path} never applied: {:?}", view.snapshot.lcd);
        }
        thread::sleep(Duration::from_millis(50));
    }
}
