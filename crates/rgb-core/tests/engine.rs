use rgb_core::backend::{LcdControl, LightingBackend};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DeviceMatch, DiscoveredDevice, ZoneInfo};
use rgb_core::effect::{DeviceSetting, Effect, LcdSetting, ZoneSetting};
use rgb_core::engine::Engine;
use rgb_core::ownership::OwnershipTable;
use rgb_core::profile::Profile;
use rgb_core::store::{load_profile_file, save_profile_file, ProfileStore};
use rgb_core::Result;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

struct MockBackend {
    kind: BackendKind,
    applied: Arc<Mutex<Vec<String>>>,
    fail_ids: Vec<String>,
}

impl LightingBackend for MockBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }

    fn discover(&mut self) -> Result<Vec<DiscoveredDevice>> {
        Ok(vec![DiscoveredDevice {
            id: DeviceId::new(format!("{}-dev", self.kind)),
            name: format!("{} device", self.kind),
            backend: self.kind,
            vendor: None,
            serial: None,
            location: None,
            zones: vec![ZoneInfo {
                name: "Zone".into(),
                led_count: 1,
                mode: None,
                color: None,
            }],
            led_count: 1,
            modes: vec!["Static".into(), "Off".into()],
            active_mode: Some("Static".into()),
            color: Some(Rgb::DEFAULT_PURPLE),
        }])
    }

    fn apply_device(&mut self, setting: &DeviceSetting) -> Result<()> {
        if self.fail_ids.iter().any(|id| id == &setting.id) {
            return Err(rgb_core::CoreError::msg(format!(
                "simulated failure for {}",
                setting.id
            )));
        }
        self.applied.lock().unwrap().push(setting.id.clone());
        Ok(())
    }
}

struct MockLcd {
    applied: Arc<Mutex<Vec<String>>>,
}

impl LcdControl for MockLcd {
    fn apply_lcd(&mut self, device_id: &str, _setting: &LcdSetting) -> Result<()> {
        self.applied.lock().unwrap().push(device_id.to_string());
        Ok(())
    }
}

fn static_device(id: &str, backend: BackendKind) -> DeviceSetting {
    DeviceSetting {
        id: id.into(),
        name: Some(id.into()),
        backend,
        match_by: DeviceMatch::default(),
        zones: vec![ZoneSetting {
            name: "All".into(),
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
    }
}

#[test]
fn engine_dispatches_each_device_to_its_single_owner() {
    let openrgb_applied = Arc::new(Mutex::new(Vec::new()));
    let g512_applied = Arc::new(Mutex::new(Vec::new()));
    let lianli_applied = Arc::new(Mutex::new(Vec::new()));
    let lcd_applied = Arc::new(Mutex::new(Vec::new()));

    let mut ownership = OwnershipTable::new();
    ownership.assign(DeviceId::new("ram"), BackendKind::OpenRgb);
    ownership.assign(DeviceId::new("g512"), BackendKind::G512);
    ownership.assign(DeviceId::new("aio"), BackendKind::LianLi);

    let mut engine = Engine::new(ownership);
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::OpenRgb,
        applied: openrgb_applied.clone(),
        fail_ids: vec![],
    }));
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::G512,
        applied: g512_applied.clone(),
        fail_ids: vec![],
    }));
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::LianLi,
        applied: lianli_applied.clone(),
        fail_ids: vec![],
    }));
    engine.register_lcd(Box::new(MockLcd {
        applied: lcd_applied.clone(),
    }));

    let mut profile = Profile::new("test");
    profile
        .devices
        .insert("ram".into(), static_device("ram", BackendKind::OpenRgb));
    profile
        .devices
        .insert("g512".into(), static_device("g512", BackendKind::G512));
    let mut aio = static_device("aio", BackendKind::LianLi);
    aio.lcd = Some(LcdSetting {
        brightness: Some(80),
        media_path: Some("media/loop.mp4".into()),
        media_type: Some("video".into()),
        fps: Some(30.0),
        ..LcdSetting::default()
    });
    profile.devices.insert("aio".into(), aio);

    let report = engine.apply_profile(&profile).unwrap();
    assert!(report.all_ok(), "{report:?}");
    assert_eq!(*openrgb_applied.lock().unwrap(), vec!["ram".to_string()]);
    assert_eq!(*g512_applied.lock().unwrap(), vec!["g512".to_string()]);
    assert_eq!(*lianli_applied.lock().unwrap(), vec!["aio".to_string()]);
    assert_eq!(*lcd_applied.lock().unwrap(), vec!["aio".to_string()]);
}

#[test]
fn engine_continues_after_partial_failure() {
    let openrgb_applied = Arc::new(Mutex::new(Vec::new()));
    let g512_applied = Arc::new(Mutex::new(Vec::new()));

    let mut ownership = OwnershipTable::new();
    ownership.assign(DeviceId::new("ram"), BackendKind::OpenRgb);
    ownership.assign(DeviceId::new("g512"), BackendKind::G512);

    let mut engine = Engine::new(ownership);
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::OpenRgb,
        applied: openrgb_applied.clone(),
        fail_ids: vec!["ram".into()],
    }));
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::G512,
        applied: g512_applied.clone(),
        fail_ids: vec![],
    }));

    let mut profile = Profile::new("partial");
    profile
        .devices
        .insert("ram".into(), static_device("ram", BackendKind::OpenRgb));
    profile
        .devices
        .insert("g512".into(), static_device("g512", BackendKind::G512));

    let report = engine.apply_profile(&profile).unwrap();
    assert!(!report.all_ok());
    assert_eq!(report.failure_count(), 1);
    assert!(openrgb_applied.lock().unwrap().is_empty());
    assert_eq!(*g512_applied.lock().unwrap(), vec!["g512".to_string()]);
}

#[test]
fn engine_rejects_profile_backend_that_is_not_the_owner() {
    let applied = Arc::new(Mutex::new(Vec::new()));
    let mut ownership = OwnershipTable::new();
    ownership.assign(DeviceId::new("g512"), BackendKind::G512);
    let mut engine = Engine::new(ownership);
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::OpenRgb,
        applied: applied.clone(),
        fail_ids: vec![],
    }));
    engine.register_backend(Box::new(MockBackend {
        kind: BackendKind::G512,
        applied: applied.clone(),
        fail_ids: vec![],
    }));

    let mut profile = Profile::new("conflict");
    profile
        .devices
        .insert("g512".into(), static_device("g512", BackendKind::OpenRgb));
    let report = engine.apply_profile(&profile).unwrap();
    assert_eq!(report.failure_count(), 1);
    assert!(applied.lock().unwrap().is_empty());
}

#[test]
fn profile_toml_and_json_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProfileStore::new(dir.path());
    let mut profile = Profile::new("default");
    profile.description = Some("round trip".into());
    profile
        .devices
        .insert("g512".into(), static_device("g512", BackendKind::G512));
    let path = store.save(&profile).unwrap();
    let loaded = store.load("default").unwrap();
    assert_eq!(loaded.name, profile.name);
    assert_eq!(loaded.devices.len(), 1);

    let json_path = dir.path().join("default.json");
    save_profile_file(&json_path, &profile).unwrap();
    let loaded_json = load_profile_file(&json_path).unwrap();
    assert_eq!(loaded_json.devices["g512"].backend, BackendKind::G512);
    assert!(path.exists());
    assert!(
        !dir.path().join("default.toml.tmp").exists(),
        "atomic save must rename the temp file into place"
    );
}

#[test]
fn sample_profile_lists_eight_devices() {
    let raw = include_str!("../../../profiles/default.toml");
    let profile: Profile = toml::from_str(raw).unwrap();
    profile.validate().unwrap();
    assert_eq!(profile.devices.len(), 8);
    assert!(!raw.contains("/dev/i2c-"));
    let galahad = profile.devices.get("galahad").unwrap();
    assert!(galahad.lcd.is_none());
    let dram = profile.devices.get("dram-70").unwrap();
    assert_eq!(dram.match_by.i2c_address.as_deref(), Some("0x70"));
}

#[test]
fn older_profiles_without_keyboard_section_still_load() {
    let raw = include_str!("../../../profiles/default.toml");
    let profile: Profile = toml::from_str(raw).unwrap();
    let g512 = profile.devices.get("g512").unwrap();
    assert!(g512.keyboard.is_empty());
    assert!(matches!(g512.effect, Some(rgb_core::Effect::Static { .. })));
}

#[test]
fn keyboard_layout_and_echo_press_round_trip() {
    let raw = r#"
name = "keys"
[devices.g512]
id = "usb:046d:c33c"
backend = "g512"
[devices.g512.effect]
type = "echo-press"
fade_ms = 650
press_color = { r = 255, g = 255, b = 0 }
random_color = false
fill = { r = 90, g = 35, b = 120 }
[devices.g512.keyboard.keys]
w = { r = 0, g = 180, b = 255 }
[devices.g512.keyboard.groups]
wasd = ["w", "a", "s", "d"]
"#;
    let profile: Profile = toml::from_str(raw).unwrap();
    profile.validate().unwrap();
    let g512 = profile.devices.get("g512").unwrap();
    assert_eq!(g512.keyboard.groups["wasd"], vec!["w", "a", "s", "d"]);
    match g512.fallback_effect() {
        rgb_core::Effect::EchoPress {
            colors, fade_ms, ..
        } => {
            assert_eq!(fade_ms, 650);
            assert_eq!(
                colors.get("w").copied(),
                Some(rgb_core::Rgb::new(0, 180, 255))
            );
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn dram_match_uses_i2c_address_not_bus_number() {
    use rgb_core::device::{BackendKind, DeviceId, DiscoveredDevice};
    let criteria = DeviceMatch {
        name: Some("ENE DRAM".into()),
        i2c_address: Some("0x70".into()),
        ..DeviceMatch::default()
    };
    let device = DiscoveredDevice {
        id: DeviceId::new("openrgb:ENE DRAM:I2C: /dev/i2c-9, address 0x70"),
        name: "ENE DRAM".into(),
        backend: BackendKind::OpenRgb,
        vendor: None,
        serial: None,
        location: Some("I2C: /dev/i2c-9, address 0x70".into()),
        zones: vec![],
        led_count: 8,
        modes: Vec::new(),
        active_mode: None,
        color: None,
    };
    assert!(criteria.matches_discovered(&device));
}

// Silence unused import if BTreeMap is only needed by DeviceSetting internals.
#[allow(dead_code)]
fn _keep() -> BTreeMap<String, u8> {
    BTreeMap::new()
}
