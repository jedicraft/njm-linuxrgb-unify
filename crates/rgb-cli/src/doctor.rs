//! Read-only health checks. Doctor never writes files, tokens, or services.

use rgb_coolercontrol::{CoolerControlClient, CoolingConfig};
use rgb_core::ipc::{resolve_socket_path, DaemonRequest, DaemonResponse};
use rgb_g512::transport::find_keyboards;
use rgb_lianli::{resolve_lianli_socket, LianLiClient, DEFAULT_SYSTEM_SOCKET};
use rgb_openrgb::OpenRgbClient;
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Pass,
    Warn,
    Fail,
}

struct Finding {
    level: Level,
    check: String,
    detail: String,
    fix: Option<String>,
}

pub fn run(socket: Option<PathBuf>) -> i32 {
    let findings = collect(socket);
    let mut fails = 0;
    let mut warns = 0;
    for finding in &findings {
        let tag = match finding.level {
            Level::Pass => "PASS",
            Level::Warn => {
                warns += 1;
                "WARN"
            }
            Level::Fail => {
                fails += 1;
                "FAIL"
            }
        };
        println!("{tag}  {}: {}", finding.check, finding.detail);
        if let Some(fix) = &finding.fix {
            println!("      fix: {fix}");
        }
    }
    println!(
        "summary: {} pass, {warns} warn, {fails} fail",
        findings.len() - warns - fails
    );
    if fails > 0 {
        1
    } else {
        0
    }
}

fn collect(socket: Option<PathBuf>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let socket = socket.unwrap_or_else(resolve_socket_path);
    findings.push(check_user_service("rgb-master.service"));
    findings.push(check_user_service("rgb-master-tray.service"));
    findings.push(check_rgb_socket(&socket));
    findings.push(check_system_service("lianli-daemon-system.service"));
    findings.push(check_lianli_socket());
    findings.extend(check_coolercontrol());
    findings.push(check_openrgb());
    findings.extend(check_devices(&socket));
    findings.extend(check_g512_holders());
    findings.extend(check_hwmon());
    findings.extend(check_journals());
    findings
}

fn check_user_service(unit: &str) -> Finding {
    match systemctl(&["--user", "is-active", unit]) {
        Some(state) if state == "active" => pass(unit, "active"),
        Some(state) => warn(
            unit,
            format!("state is {state}"),
            format!("systemctl --user start {unit}"),
        ),
        None => warn(
            unit,
            "systemctl --user is unavailable",
            "install systemd user session tools, then re-run doctor",
        ),
    }
}

fn check_system_service(unit: &str) -> Finding {
    match systemctl(&["is-active", unit]) {
        Some(state) if state == "active" => pass(unit, "active"),
        Some(state) => fail(
            unit,
            format!("state is {state}"),
            format!("sudo systemctl start {unit}"),
        ),
        None => warn(
            unit,
            "systemctl is unavailable",
            "confirm the service with the host init system",
        ),
    }
}

fn check_rgb_socket(socket: &Path) -> Finding {
    match UnixStream::connect(socket) {
        Ok(_) => pass(
            "rgb-masterd socket",
            format!("reachable at {}", socket.display()),
        ),
        Err(err) => fail(
            "rgb-masterd socket",
            format!("{}: {err}", socket.display()),
            "systemctl --user start rgb-master.service",
        ),
    }
}

fn check_lianli_socket() -> Finding {
    let configured = PathBuf::from(DEFAULT_SYSTEM_SOCKET);
    let socket = resolve_lianli_socket(&configured);
    let mut client = LianLiClient::new(&socket);
    match client.daemon_info() {
        Ok(info) => pass(
            "lianli-daemon socket",
            format!(
                "{} version {} instance {}",
                socket.display(),
                info.version,
                info.instance_id
            ),
        ),
        Err(err) => fail(
            "lianli-daemon socket",
            format!("{}: {err}", socket.display()),
            "sudo systemctl start lianli-daemon-system.service",
        ),
    }
}

fn check_coolercontrol() -> Vec<Finding> {
    let config = CoolingConfig::load().unwrap_or_default();
    let mut client = CoolerControlClient::new(config.host.clone(), config.port);
    let mut findings = Vec::new();
    match client.detect() {
        Ok(_) => findings.push(pass(
            "CoolerControl",
            format!("reachable at {}:{}", config.host, config.port),
        )),
        Err(err) => {
            findings.push(fail(
                "CoolerControl",
                format!("{}:{}: {err}", config.host, config.port),
                "start coolercontrold, then re-run doctor",
            ));
            return findings;
        }
    }
    match rgb_coolercontrol::load_token() {
        Ok(Some((token, source))) => {
            client.set_token(token);
            match client.devices() {
                Ok(devices) => findings.push(pass(
                    "CoolerControl token",
                    format!("accepted ({source:?}), {} device(s)", devices.devices.len()),
                )),
                Err(err) if err.is_unauthorized() => findings.push(fail(
                    "CoolerControl token",
                    "stored token was rejected",
                    "open the Fans tab and enter the CoolerControl password",
                )),
                Err(err) => findings.push(warn(
                    "CoolerControl token",
                    err.to_string(),
                    "confirm coolercontrold is healthy, then re-run doctor",
                )),
            }
        }
        Ok(None) => findings.push(warn(
            "CoolerControl token",
            "no token stored",
            "open the Fans tab and enter the CoolerControl password",
        )),
        Err(err) => findings.push(warn(
            "CoolerControl token",
            format!("could not read token: {err}"),
            "check Secret Service or the rgb-master token file permissions",
        )),
    }
    findings
}

fn check_openrgb() -> Finding {
    let (host, port) = openrgb_endpoint();
    match OpenRgbClient::connect(format!("{host}:{port}")) {
        Ok(_) => pass("OpenRGB SDK", format!("listening on {host}:{port}")),
        Err(err) => fail(
            "OpenRGB SDK",
            format!("{host}:{port}: {err}"),
            "start OpenRGB with --server, or start rgb-master.service so it can launch OpenRGB",
        ),
    }
}

fn check_devices(socket: &Path) -> Vec<Finding> {
    let mut findings = Vec::new();
    match daemon_request(socket, &DaemonRequest::Devices) {
        Ok(data) => {
            let devices = data.as_array().cloned().unwrap_or_default();
            if devices.is_empty() {
                findings.push(warn(
                    "detected devices",
                    "rgb-masterd reported no devices",
                    "confirm OpenRGB, lianli-daemon, and the G512 are connected",
                ));
            } else {
                let names: Vec<String> = devices
                    .iter()
                    .map(|device| {
                        format!(
                            "{} ({})",
                            device.get("name").and_then(|v| v.as_str()).unwrap_or("device"),
                            device
                                .get("backend")
                                .and_then(|v| v.as_str())
                                .unwrap_or("?")
                        )
                    })
                    .collect();
                findings.push(pass("detected devices", names.join(", ")));
            }
        }
        Err(err) => findings.push(warn(
            "detected devices",
            format!("could not query rgb-masterd: {err}"),
            "start rgb-master.service, then re-run doctor",
        )),
    }
    findings
}

fn check_g512_holders() -> Vec<Finding> {
    let keyboards = match find_keyboards() {
        Ok(found) => found,
        Err(err) => {
            return vec![warn(
                "G512 hidraw",
                err.to_string(),
                "confirm the keyboard is plugged in and udev hidraw permissions",
            )]
        }
    };
    if keyboards.is_empty() {
        return vec![warn(
            "G512 hidraw",
            "no Logitech G512/G513 LED interface found",
            "plug in the keyboard, then re-run doctor",
        )];
    }
    let mut findings = Vec::new();
    for keyboard in keyboards {
        let holders = hidraw_holders(&keyboard.hidraw);
        if holders.is_empty() {
            findings.push(pass(
                "G512 hidraw",
                format!("{} is free", keyboard.hidraw.display()),
            ));
            continue;
        }
        let labels: Vec<String> = holders
            .iter()
            .map(|(pid, name)| format!("{name} (pid {pid})"))
            .collect();
        let foreign = holders.iter().any(|(_, name)| {
            let lower = name.to_ascii_lowercase();
            lower.contains("openrgb") || lower.contains("wine")
        });
        if foreign {
            findings.push(fail(
                "G512 hidraw",
                format!(
                    "{} held by {}",
                    keyboard.hidraw.display(),
                    labels.join(", ")
                ),
                "quit OpenRGB GUI/Wine holders so rgb-masterd can own the LED interface",
            ));
        } else {
            findings.push(warn(
                "G512 hidraw",
                format!(
                    "{} held by {}",
                    keyboard.hidraw.display(),
                    labels.join(", ")
                ),
                "stop the other process if keyboard lighting fights rgb-master",
            ));
        }
    }
    findings
}

fn check_hwmon() -> Vec<Finding> {
    let class = std::env::var_os("RGB_MASTER_HWMON_CLASS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/hwmon"));
    let Ok(entries) = fs::read_dir(&class) else {
        return vec![warn(
            "nct6798 hwmon",
            format!("{} is unreadable", class.display()),
            "load the nct6775 driver if this board uses that Super I/O chip",
        )];
    };
    for entry in entries.flatten() {
        let name = fs::read_to_string(entry.path().join("name")).unwrap_or_default();
        if name.trim().eq_ignore_ascii_case("nct6798") {
            return vec![pass(
                "nct6798 hwmon",
                format!("found at {}", entry.path().display()),
            )];
        }
    }
    vec![warn(
        "nct6798 hwmon",
        "no nct6798 chip in hwmon",
        "this check is informational on boards without that Super I/O chip",
    )]
}

fn check_journals() -> Vec<Finding> {
    let mut findings = Vec::new();
    let user = journal(&["--user", "-u", "rgb-master", "-u", "rgb-master-tray", "-n", "200", "--no-pager"]);
    let lianli = journal(&["-u", "lianli-daemon-system", "-n", "200", "--no-pager"]);
    if user.is_none() && lianli.is_none() {
        findings.push(warn(
            "journal",
            "journalctl is unavailable",
            "install systemd journal tools to scan recent logs",
        ));
        return findings;
    }
    let blob = format!(
        "{}\n{}",
        user.unwrap_or_default(),
        lianli.unwrap_or_default()
    );
    findings.push(flag_if(
        &blob,
        "duplicate media writes",
        &["applying LCD media", "LCD media write uses"],
        2,
        "avoid applying the same LCD file twice; wait for the panel to finish loading",
    ));
    findings.push(flag_if(
        &blob,
        "config-reload bursts",
        &["Config reload triggered", "SetConfig: config persisted"],
        3,
        "stop repeated LCD/fan writes until lianli-daemon finishes the current reload",
    ));
    findings.push(flag_if(
        &blob,
        "IPC errors",
        &["IPC client error", "lianli-aio-write failed", "guard mismatch", "empty IPC response"],
        1,
        "restart rgb-master.service and lianli-daemon-system.service, then re-run doctor",
    ));
    findings.push(flag_if(
        &blob,
        "tray registration",
        &["tray registration failed", "StatusNotifier", "failed to register tray"],
        1,
        "restart rgb-master-tray.service after the graphical session is up",
    ));
    findings
}

fn flag_if(blob: &str, check: &str, needles: &[&str], threshold: usize, fix: &str) -> Finding {
    let count = blob
        .lines()
        .filter(|line| needles.iter().any(|needle| line.contains(needle)))
        .count();
    if count >= threshold {
        warn(
            check,
            format!("{count} matching journal line(s)"),
            fix,
        )
    } else {
        pass(check, "no recent red flags")
    }
}

fn hidraw_holders(hidraw: &Path) -> Vec<(u32, String)> {
    let want = fs::canonicalize(hidraw).unwrap_or_else(|_| hidraw.to_path_buf());
    let self_pid = std::process::id();
    let Ok(proc) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut holders = Vec::new();
    for entry in proc.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let mut holds = false;
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                if target == want || fs::canonicalize(&target).ok().as_deref() == Some(want.as_path())
                {
                    holds = true;
                    break;
                }
            }
        }
        if holds {
            let name = fs::read_to_string(entry.path().join("comm"))
                .unwrap_or_else(|_| "unknown".into())
                .trim()
                .to_string();
            holders.push((pid, name));
        }
    }
    holders
}

fn daemon_request(socket: &Path, request: &DaemonRequest) -> Result<Value, String> {
    let stream = UnixStream::connect(socket).map_err(|err| err.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|err| err.to_string())?;
    let mut writer = stream.try_clone().map_err(|err| err.to_string())?;
    let mut encoded = serde_json::to_string(request).map_err(|err| err.to_string())?;
    encoded.push('\n');
    writer
        .write_all(encoded.as_bytes())
        .map_err(|err| err.to_string())?;
    let mut lines = BufReader::new(stream).lines();
    let line = lines
        .next()
        .ok_or_else(|| "daemon closed the connection".to_string())?
        .map_err(|err| err.to_string())?;
    match serde_json::from_str::<DaemonResponse>(&line).map_err(|err| err.to_string())? {
        DaemonResponse::Ok { data } => Ok(data),
        DaemonResponse::Error { message } => Err(message),
    }
}

fn openrgb_endpoint() -> (String, u16) {
    let config = user_config_path();
    if let Ok(raw) = fs::read_to_string(&config) {
        let host = raw
            .lines()
            .find_map(|line| line.strip_prefix("openrgb_host"))
            .and_then(|rest| rest.split('=').nth(1))
            .map(|value| value.trim().trim_matches('"').to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        let port = raw
            .lines()
            .find_map(|line| line.strip_prefix("openrgb_port"))
            .and_then(|rest| rest.split('=').nth(1))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(6742);
        return (host, port);
    }
    ("127.0.0.1".into(), 6742)
}

fn user_config_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("rgb-master/config.toml");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config/rgb-master/config.toml");
    }
    PathBuf::from("config.toml")
}

fn systemctl(args: &[&str]) -> Option<String> {
    let output = Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn journal(args: &[&str]) -> Option<String> {
    if let Ok(path) = std::env::var("RGB_MASTER_JOURNAL_FILE") {
        return fs::read_to_string(path).ok();
    }
    let output = Command::new("journalctl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn pass(check: impl Into<String>, detail: impl Into<String>) -> Finding {
    Finding {
        level: Level::Pass,
        check: check.into(),
        detail: detail.into(),
        fix: None,
    }
}

fn warn(check: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding {
        level: Level::Warn,
        check: check.into(),
        detail: detail.into(),
        fix: Some(fix.into()),
    }
}

fn fail(check: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding {
        level: Level::Fail,
        check: check.into(),
        detail: detail.into(),
        fix: Some(fix.into()),
    }
}
