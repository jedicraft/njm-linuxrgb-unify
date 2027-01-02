//! Fixture snapshots used when screenshot captures have no live backends.

use rgb_coolercontrol::{
    ChannelLive, ChannelSetting, CoolingSnapshot, Profile, TempLive, TempSource,
};
use rgb_core::color::Rgb;
use rgb_core::device::{BackendKind, DeviceId, DiscoveredDevice, ZoneInfo};
use rgb_core::ipc::{BackendStatus, DaemonStatus, UiState};

pub fn demo_ui_state() -> UiState {
    UiState {
        status: DaemonStatus {
            version: "demo".into(),
            active_profile: Some("default".into()),
            openrgb_up: true,
            lianli_up: true,
            g512_up: true,
            device_count: 5,
            backends: vec![
                BackendStatus {
                    name: "openrgb".into(),
                    available: true,
                    reason: None,
                },
                BackendStatus {
                    name: "lianli".into(),
                    available: true,
                    reason: None,
                },
                BackendStatus {
                    name: "g512".into(),
                    available: true,
                    reason: None,
                },
            ],
            keyboard_loop: Default::default(),
        },
        devices: vec![
            device(
                "pci:aura",
                "ASUS ROG MAXIMUS Z790 DARK HERO",
                BackendKind::OpenRgb,
                Rgb::DEFAULT_PURPLE,
                "Static",
                vec![
                    zone("Aura", 4, Rgb::DEFAULT_PURPLE),
                    zone("ARGB 1", 24, Rgb::new(90, 35, 120)),
                    zone("ARGB 2", 24, Rgb::new(40, 120, 200)),
                ],
                vec!["Off", "Static", "Breathing", "Rainbow"],
            ),
            device(
                "i2c:dram:70",
                "ENE DRAM 0x70",
                BackendKind::OpenRgb,
                Rgb::new(0, 180, 255),
                "Static",
                vec![zone("DRAM", 8, Rgb::new(0, 180, 255))],
                vec!["Off", "Static", "Breathing"],
            ),
            device(
                "usb:goliathus",
                "Razer Goliathus Extended Chroma",
                BackendKind::OpenRgb,
                Rgb::new(180, 40, 90),
                "Static",
                vec![zone("Strip", 15, Rgb::new(180, 40, 90))],
                vec!["Off", "Static", "Wave"],
            ),
            device(
                "usb:046d:c33c",
                "Logitech G512",
                BackendKind::G512,
                Rgb::DEFAULT_PURPLE,
                "Static",
                vec![
                    zone("Keys", 104, Rgb::DEFAULT_PURPLE),
                    zone("Logo", 1, Rgb::new(255, 255, 255)),
                ],
                vec!["Off", "Static", "EchoPress", "Ripple", "Breathing", "Cycle"],
            ),
            device(
                "hid:0416:7395",
                "Galahad II Vision AIO",
                BackendKind::LianLi,
                Rgb::new(90, 35, 120),
                "Static",
                vec![
                    zone("Pump Head", 12, Rgb::new(90, 35, 120)),
                    zone("Fans", 24, Rgb::new(40, 160, 220)),
                ],
                vec!["Off", "Static", "Rainbow", "Breathing"],
            ),
        ],
        profiles: vec!["default".into(), "night".into(), "game".into()],
        brightness: 85,
        lighting_on: true,
        keyboard: None,
        keyboard_layout: Default::default(),
        generations: Default::default(),
        keyboard_loop: Default::default(),
    }
}

pub fn demo_cooling_snapshot() -> CoolingSnapshot {
    CoolingSnapshot {
        channels: vec![
            fan(
                "nct6798",
                "fan1",
                "fan1",
                Some(980),
                Some(42.0),
                Some(42),
                None,
            ),
            fan(
                "nct6798",
                "fan2",
                "CPU Fan",
                Some(2250),
                Some(55.0),
                None,
                Some("0"),
            ),
            fan(
                "nct6798",
                "fan3",
                "fan3",
                Some(740),
                Some(35.0),
                None,
                None,
            ),
            fan(
                "nct6798",
                "fan4",
                "Top Exhaust",
                Some(810),
                Some(38.0),
                Some(38),
                None,
            ),
            fan(
                "nct6798",
                "fan5",
                "fan5",
                Some(0),
                Some(0.0),
                None,
                Some("0"),
            ),
            {
                let mut pump = fan(
                    "nct6798",
                    "fan7",
                    "AIO Pump",
                    Some(2480),
                    Some(100.0),
                    None,
                    Some("0"),
                );
                pump.pump = true;
                pump.locked_automatic = true;
                pump
            },
            fan("gpu", "fan1", "GPU Fan", Some(0), Some(0.0), None, None),
        ],
        temps: large_demo_temps(),
        profiles: vec![Profile::graph(
            "demo-curve",
            "rgb-master:nct6798:fan1",
            "0",
            TempSource {
                device_uid: "cpu".into(),
                temp_name: "Tctl".into(),
            },
            vec![(30.0, 30), (50.0, 50), (70.0, 80), (85.0, 100)],
        )],
    }
}

fn device(
    id: &str,
    name: &str,
    backend: BackendKind,
    color: Rgb,
    mode: &str,
    zones: Vec<ZoneInfo>,
    modes: Vec<&str>,
) -> DiscoveredDevice {
    let led_count = zones.iter().map(|zone| zone.led_count).sum();
    DiscoveredDevice {
        id: DeviceId::new(id),
        name: name.into(),
        backend,
        vendor: None,
        serial: Some(id.into()),
        location: None,
        zones,
        led_count,
        modes: modes.into_iter().map(str::to_string).collect(),
        active_mode: Some(mode.into()),
        color: Some(color),
    }
}

fn zone(name: &str, led_count: u32, color: Rgb) -> ZoneInfo {
    ZoneInfo {
        name: name.into(),
        led_count,
        mode: Some("Static".into()),
        color: Some(color),
    }
}

fn fan(
    device_uid: &str,
    channel: &str,
    label: &str,
    rpm: Option<u32>,
    duty: Option<f64>,
    speed_fixed: Option<u8>,
    profile_uid: Option<&str>,
) -> ChannelLive {
    ChannelLive {
        device_uid: device_uid.into(),
        device_name: device_uid.into(),
        channel: channel.into(),
        label: label.into(),
        rpm,
        duty,
        controllable: true,
        min_duty: 0,
        max_duty: 100,
        setting: Some(ChannelSetting {
            channel_name: channel.into(),
            speed_fixed,
            profile_uid: profile_uid.map(str::to_string),
        }),
        owned_profile: None,
        pump: false,
        locked_automatic: false,
    }
}

pub fn large_demo_temps() -> Vec<TempLive> {
    vec![
        temp("cpu", "CPU", "Tctl", "CPU Temp", 54.5),
        temp("gpu", "GPU", "edge", "GPU Temp", 48.0),
        temp("galahad", "Galahad II", "liquid", "AIO Liquid", 32.4),
        temp("nct6798", "nct6798", "SYSTIN", "Systin", 35.0),
        temp("nct6798", "nct6798", "CPUTIN", "Cputin", 38.5),
        temp("nct6798", "nct6798", "AUXTIN0", "Motherboard", 36.0),
        temp("nct6798", "nct6798", "AUXTIN1", "Auxtin1", 19.0),
        temp("nct6798", "nct6798", "AUXTIN2", "Auxtin2", 30.0),
        temp("nct6798", "nct6798", "AUXTIN3", "Auxtin3", 32.0),
        temp("nct6798", "nct6798", "AUXTIN4", "Auxtin4", 51.0),
        temp("nct6798", "nct6798", "PECI0", "Peci Agent 0", 36.0),
        temp(
            "nct6798",
            "nct6798",
            "PECI0CAL",
            "Peci Agent 0 Calibration",
            36.0,
        ),
        temp(
            "nct6798",
            "nct6798",
            "PCH_CHIP",
            "PCH Chip Temperature",
            41.0,
        ),
        temp("nct6798", "nct6798", "PCH_CPU", "PCH CPU Temperature", 39.0),
        temp("nct6798", "nct6798", "PCH_MCH", "PCH MCH Temperature", 40.0),
        temp("nct6798", "nct6798", "TSI0", "TSI0 Temperature", 37.0),
        temp("gpu", "GPU", "hotspot", "GPU Hot Spot", 56.0),
        temp("gpu", "GPU", "mem", "GPU Memory Junction", 52.0),
        temp(
            "nvme0",
            "Samsung 990 PRO",
            "composite",
            "NVMe Composite",
            34.0,
        ),
        temp(
            "nvme1",
            "WD_BLACK SN850X",
            "composite",
            "NVMe Composite 2",
            33.0,
        ),
        temp(
            "nct6798",
            "nct6798",
            "AUXTIN5",
            "Very Long Auxiliary Sensor Name That Should Truncate",
            28.0,
        ),
        temp("nct6798", "nct6798", "INTRUSION0", "Intrusion0", 0.0),
    ]
}

fn temp(device_uid: &str, device_name: &str, name: &str, label: &str, temp: f64) -> TempLive {
    TempLive {
        device_uid: device_uid.into(),
        device_name: device_name.into(),
        name: name.into(),
        label: label.into(),
        temp,
    }
}
