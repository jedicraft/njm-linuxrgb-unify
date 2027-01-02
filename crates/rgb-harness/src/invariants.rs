use crate::lianli::DEVICE_ID;
use crate::recorder::WriteEvent;
use crate::world::World;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Default)]
pub struct InvariantReport {
    pub failures: Vec<String>,
}

impl InvariantReport {
    pub fn assert_ok(&self) {
        assert!(
            self.failures.is_empty(),
            "invariants failed:\n{}",
            self.failures.join("\n")
        );
    }
}

pub fn check_invariants(world: &World) -> InvariantReport {
    let mut report = InvariantReport::default();
    let events = world.recorder.events();
    no_duplicate_identical_writes(&events, &mut report);
    no_lcd_write_while_busy(&events, &mut report);
    bounded_write_rate(&events, &mut report);
    unrelated_fields_preserved(world, &mut report);
    pump_floor(world, &mut report);
    if world.lianli.garbled() && world.expect_clean_lcd {
        report
            .failures
            .push("LCD media preparation was cancelled and left a garbled panel".into());
    }
    if let Some(status) = world.daemon_exit_status() {
        report
            .failures
            .push(format!("rgb-masterd exited unexpectedly: {status}"));
    }
    report
}

fn no_duplicate_identical_writes(events: &[WriteEvent], report: &mut InvariantReport) {
    let mut last: Option<(String, Value)> = None;
    for event in events {
        if !is_lcd_or_config_write(&event.method) {
            continue;
        }
        if let Some((method, payload)) = &last {
            if method == &event.method && payload == &event.payload {
                report.failures.push(format!(
                    "duplicate identical write {} within a scenario",
                    event.method
                ));
            }
        }
        last = Some((event.method.clone(), event.payload.clone()));
    }
}

fn no_lcd_write_while_busy(events: &[WriteEvent], report: &mut InvariantReport) {
    for event in events {
        if event.media_busy && is_reload_write(&event.method) {
            report.failures.push(format!(
                "{} landed while LCD media preparation was busy",
                event.method
            ));
        }
    }
}

fn bounded_write_rate(events: &[WriteEvent], report: &mut InvariantReport) {
    let writes: Vec<_> = events
        .iter()
        .filter(|event| is_lcd_or_config_write(&event.method) || event.method.starts_with("SetLcdBrightness"))
        .collect();
    for window in writes.windows(12) {
        if window
            .last()
            .unwrap()
            .at
            .duration_since(window.first().unwrap().at)
            < Duration::from_millis(200)
        {
            report
                .failures
                .push("write burst exceeded 12 hardware writes in 200ms".into());
            break;
        }
    }
}

fn unrelated_fields_preserved(world: &World, report: &mut InvariantReport) {
    let baseline = &world.baseline_config;
    let current = world.lianli.disk_config();
    for key in ["turn_off_lcds_on_shutdown", "default_fps", "fan_curves", "rgb"] {
        if baseline.get(key) != current.get(key) && world.preserve_unrelated {
            // Fan curve writes may add rgb-master curves; keep-me must remain.
            if key == "fan_curves" {
                let kept = current
                    .get("fan_curves")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .any(|entry| entry.get("name").and_then(|v| v.as_str()) == Some("keep-me"));
                if !kept {
                    report
                        .failures
                        .push("unrelated fan curve keep-me was dropped".into());
                }
                continue;
            }
            report.failures.push(format!(
                "unrelated config field {key} changed from {} to {}",
                baseline.get(key).cloned().unwrap_or(Value::Null),
                current.get(key).cloned().unwrap_or(Value::Null)
            ));
        }
    }
    if world.expect_extra_lcd {
        let count = current
            .get("lcds")
            .and_then(|v| v.as_array())
            .map(|v| v.len())
            .unwrap_or(0);
        if count < 2 {
            report
                .failures
                .push("extra empty LCD entry was dropped from config".into());
        }
    }
}

fn pump_floor(world: &World, report: &mut InvariantReport) {
    let config = world.lianli.config();
    let Some(speed) = config
        .get("aio")
        .and_then(|aio| aio.get(DEVICE_ID))
        .and_then(|entry| entry.get("pump_target_rpm"))
    else {
        return;
    };
    if let Some(duty) = speed.as_u64() {
        let percent = rgb_lianli::aio::duty_to_percent(duty as u8);
        if percent < 20 {
            report
                .failures
                .push(format!("pump duty {duty} is below the 20% floor ({percent}%)"));
        }
    }
}

fn is_lcd_or_config_write(method: &str) -> bool {
    method == "SetConfig" || method.starts_with("SetLcdMedia")
}

fn is_reload_write(method: &str) -> bool {
    method == "SetConfig" || method.starts_with("SetLcdMedia")
}
