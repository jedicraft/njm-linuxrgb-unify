//! Validate rgb-lianli IPC JSON against the request/config shapes used by
//! lian-li-linux v1.1.6 (`SetLcdMedia`, `SetRgbEffect`, `LcdConfig`).

use rgb_lianli::protocol::{IpcRequest, LcdConfig, RgbEffect, WriteGuard};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
#[serde(tag = "method", content = "params")]
enum UpstreamRequest {
    GetDaemonInfo,
    GetConfig,
    GetRgbCapabilities,
    ListDevices,
    Guarded {
        guard: UpstreamGuard,
        request: Box<UpstreamRequest>,
    },
    SetRgbEffect {
        device_id: String,
        zone: u8,
        effect: UpstreamEffect,
    },
    SetLcdMedia {
        device_id: String,
        config: UpstreamLcd,
    },
    SetLcdBrightness {
        device_id: String,
        brightness: u8,
        #[serde(default)]
        request_id: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
struct UpstreamGuard {
    client_version: String,
    protocol_version: u32,
    instance_id: String,
}

#[derive(Debug, Deserialize)]
struct UpstreamEffect {
    mode: String,
    colors: Vec<[u8; 3]>,
    speed: u8,
    brightness: u8,
    direction: String,
    scope: String,
    disabled: bool,
}

#[derive(Debug, Deserialize)]
struct UpstreamLcd {
    serial: Option<String>,
    #[serde(rename = "type")]
    media_type: String,
    path: Option<String>,
    fps: Option<f32>,
    rgb: Option<[u8; 3]>,
    orientation: f32,
}

#[test]
fn guarded_rgb_and_lcd_requests_match_v116_shapes() {
    let effect = IpcRequest::Guarded {
        guard: WriteGuard {
            client_version: "1.1.6".into(),
            protocol_version: 1,
            instance_id: "abc".into(),
        },
        request: Box::new(IpcRequest::SetRgbEffect {
            device_id: "hid:0416:7395:1-10.1".into(),
            zone: 0,
            effect: RgbEffect::static_color([90, 35, 120]),
        }),
    };
    let encoded = serde_json::to_value(&effect).unwrap();
    let parsed: UpstreamRequest = serde_json::from_value(encoded).unwrap();
    match parsed {
        UpstreamRequest::Guarded { guard, request } => {
            assert_eq!(guard.client_version, "1.1.6");
            match *request {
                UpstreamRequest::SetRgbEffect {
                    device_id,
                    effect,
                    zone,
                } => {
                    assert_eq!(device_id, "hid:0416:7395:1-10.1");
                    assert_eq!(zone, 0);
                    assert_eq!(effect.mode, "Static");
                    assert_eq!(effect.colors, vec![[90, 35, 120]]);
                    assert_eq!(effect.speed, 2);
                    assert_eq!(effect.brightness, 4);
                    assert_eq!(effect.direction, "Clockwise");
                    assert_eq!(effect.scope, "All");
                    assert!(!effect.disabled);
                }
                other => panic!("unexpected {other:?}"),
            }
            assert_eq!(guard.protocol_version, 1);
            assert_eq!(guard.instance_id, "abc");
        }
        other => panic!("unexpected {other:?}"),
    }

    let lcd = IpcRequest::SetLcdMedia {
        device_id: "serial:hid:0416:7395:1-10.1".into(),
        config: LcdConfig {
            index: None,
            serial: Some("hid:0416:7395:1-10.1".into()),
            media_type: "video".into(),
            path: Some("/var/lib/lianli/media/loop.mp4".into()),
            fps: Some(30.0),
            rgb: Some([90, 35, 120]),
            orientation: 0.0,
            template_id: None,
            brightness: None,
        },
    };
    let parsed: UpstreamRequest = serde_json::from_value(serde_json::to_value(&lcd).unwrap()).unwrap();
    match parsed {
        UpstreamRequest::SetLcdMedia { device_id, config } => {
            assert_eq!(device_id, "serial:hid:0416:7395:1-10.1");
            assert_eq!(config.serial.as_deref(), Some("hid:0416:7395:1-10.1"));
            assert_eq!(config.media_type, "video");
            assert_eq!(
                config.path.as_deref(),
                Some("/var/lib/lianli/media/loop.mp4")
            );
            assert_eq!(config.fps, Some(30.0));
            assert_eq!(config.rgb, Some([90, 35, 120]));
            assert_eq!(config.orientation, 0.0);
        }
        other => panic!("unexpected {other:?}"),
    }

    let brightness = IpcRequest::SetLcdBrightness {
        device_id: "hid:0416:7395:1-10.1".into(),
        brightness: 46,
        request_id: None,
    };
    let parsed: UpstreamRequest =
        serde_json::from_value(serde_json::to_value(&brightness).unwrap()).unwrap();
    match parsed {
        UpstreamRequest::SetLcdBrightness {
            device_id,
            brightness,
            request_id,
        } => {
            assert_eq!(device_id, "hid:0416:7395:1-10.1");
            assert_eq!(brightness, 46);
            assert!(request_id.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }

    let live = json!({
        "device_id": "hid:0416:7395:1-10.1",
        "supported_modes": ["Off","Static","Rainbow","RainbowMorph","Breathing","Runway","Meteor"],
        "supports_direct": false
    });
    assert_eq!(live["supports_direct"], false);
    assert!(!live["supported_modes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m == "ColorCycle" || m == "Direct"));
}
