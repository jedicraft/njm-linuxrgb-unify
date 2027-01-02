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
    notes: Vec<String>,
}

pub fn run(socket: Option<PathBuf>, since: Option<String>, verbose: bool) -> i32 {
    let findings = collect(socket, since, verbose);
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
        if verbose {
            for note in &finding.notes {
                println!("      {note}");
            }
        }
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

fn collect(socket: Option<PathBuf>, since: Option<String>, verbose: bool) -> Vec<Finding> {
    let mut findings = Vec::new();
    let socket = socket.unwrap_or_else(resolve_socket_path);
    findings.push(check_user_service("rgb-master.service"));
    findings.push(check_user_service("rgb-master-tray.service"));
    findings.push(check_rgb_socket(&socket));
    findings.push(check_system_service("lianli-daemon-system.service"));
    findings.push(check_lianli_socket());
    findings.extend(check_coolercontrol());
    let (openrgb, openrgb_starting) = check_openrgb(&socket, since.as_deref());
    let sdk_up = openrgb.level == Level::Pass;
    findings.push(openrgb);
    if let Some(appimage) = check_openrgb_appimage(&socket, since.as_deref(), sdk_up) {
        findings.push(appimage);
    }
    findings.extend(check_devices(&socket, openrgb_starting));
    findings.extend(check_g512_holders(&socket));
    findings.extend(check_hwmon());
    findings.extend(check_journals(since, verbose));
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

fn check_openrgb(socket: &Path, since: Option<&str>) -> (Finding, bool) {
    let (host, port) = openrgb_endpoint();
    match OpenRgbClient::connect(format!("{host}:{port}")) {
        Ok(_) => (
            pass("OpenRGB SDK", format!("listening on {host}:{port}")),
            false,
        ),
        Err(err) => {
            // A FUSE/NoNewPrivileges failure is not a slow start. Do not wait
            // out the startup window and hide the one-line fix.
            let launch_blocked = openrgb_appimage_blocked(since, false).is_some()
                || openrgb_launch_gave_up(socket)
                || daemon_reports_current_fuse_failure(socket);
            if !launch_blocked && openrgb_starting(socket) {
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                while std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(500));
                    if OpenRgbClient::connect(format!("{host}:{port}")).is_ok() {
                        return (
                            pass("OpenRGB SDK", format!("listening on {host}:{port}")),
                            false,
                        );
                    }
                    if !openrgb_starting(socket) {
                        break;
                    }
                }
                if openrgb_starting(socket) {
                    return (
                        warn(
                            "OpenRGB SDK",
                            format!("OpenRGB starting ({host}:{port}: {err})"),
                            "wait for rgb-masterd to finish launching OpenRGB, then re-run doctor",
                        ),
                        true,
                    );
                }
            }
            (
                fail(
                    "OpenRGB SDK",
                    format!("{host}:{port}: {err}"),
                    openrgb_sdk_fix(socket, since),
                ),
                false,
            )
        }
    }
}

fn openrgb_nnp_fix() -> String {
    format!(
        "remove NoNewPrivileges from rgb-master.service and any drop-in under {}, then systemctl --user daemon-reload && systemctl --user restart rgb-master.service",
        user_unit_dropin_dir().display()
    )
}

fn user_unit_dropin_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("systemd/user/rgb-master.service.d");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config/systemd/user/rgb-master.service.d");
    }
    PathBuf::from("systemd/user/rgb-master.service.d")
}

fn openrgb_sdk_fix(socket: &Path, since: Option<&str>) -> String {
    if openrgb_appimage_blocked(since, false).is_some() {
        return openrgb_nnp_fix();
    }
    if let Some(reason) = daemon_openrgb_reason(socket) {
        if launch_reason_is_fuse(&reason) {
            return openrgb_nnp_fix();
        }
        return reason;
    }
    "start OpenRGB with --server, or start rgb-master.service so it can launch OpenRGB".to_string()
}

fn check_openrgb_appimage(socket: &Path, since: Option<&str>, sdk_up: bool) -> Option<Finding> {
    if sdk_up {
        if user_unit_no_new_privileges() {
            return Some(warn(
                "OpenRGB AppImage",
                "rgb-master.service has NoNewPrivileges=yes, which blocks the setuid fusermount helper OpenRGB AppImages need",
                openrgb_nnp_fix(),
            ));
        }
        return None;
    }
    if let Some(blocked) = openrgb_appimage_blocked(since, false) {
        return Some(fail("OpenRGB AppImage", blocked, openrgb_nnp_fix()));
    }
    if daemon_reports_current_fuse_failure(socket) {
        return Some(fail(
            "OpenRGB AppImage",
            "OpenRGB AppImage failed with a FUSE mount error (Cannot mount AppImage)",
            openrgb_nnp_fix(),
        ));
    }
    None
}

/// The daemon publishes a FUSE reason after a failed launch and clears it when
/// the next launch starts. A current reason with no live OpenRGB process is an
/// active failure, even if the journal line was missed.
fn daemon_reports_current_fuse_failure(socket: &Path) -> bool {
    if openrgb_process_alive() {
        return false;
    }
    daemon_openrgb_reason(socket).is_some_and(|reason| launch_reason_is_fuse(&reason))
}

fn openrgb_appimage_blocked(since: Option<&str>, sdk_up: bool) -> Option<String> {
    if sdk_up {
        return None;
    }
    if user_unit_no_new_privileges() {
        return Some(
            "rgb-master.service has NoNewPrivileges=yes, which blocks the setuid fusermount helper OpenRGB AppImages need"
                .into(),
        );
    }
    // Only the current daemon lifetime counts. A FUSE line from before
    // NoNewPrivileges was removed must not diagnose a later unrelated outage.
    if !user_service_active("rgb-master.service") {
        return None;
    }
    let window = daemon_start_since().or_else(|| since.map(str::to_string));
    let journal = journal_unit(true, &["rgb-master"], window.as_deref()).unwrap_or_default();
    if journal_has_fuse_mount_failure(&journal) {
        return Some(
            "OpenRGB AppImage failed with a FUSE mount error (Cannot mount AppImage)".into(),
        );
    }
    None
}

fn launch_reason_is_fuse(reason: &str) -> bool {
    let lower = reason.to_ascii_lowercase();
    lower.contains("failed to mount (fuse)")
        || lower.contains("cannot mount appimage")
        || lower.contains("please check your fuse")
        || (lower.contains("nonewprivileges") && lower.contains("fusermount"))
}

fn openrgb_launch_gave_up(socket: &Path) -> bool {
    daemon_openrgb_reason(socket).is_some_and(|reason| launch_reason_gave_up(&reason))
}

fn launch_reason_gave_up(reason: &str) -> bool {
    reason.to_ascii_lowercase().contains("stopped relaunching")
}

fn user_unit_no_new_privileges() -> bool {
    systemctl(&[
        "--user",
        "show",
        "rgb-master.service",
        "-p",
        "NoNewPrivileges",
        "--value",
    ])
    .is_some_and(|value| value.eq_ignore_ascii_case("yes"))
}

fn journal_has_fuse_mount_failure(journal: &str) -> bool {
    let lower = journal.to_ascii_lowercase();
    lower.contains("cannot mount appimage")
        || lower.contains("please check your fuse setup")
        || (lower.contains("fusermount") && lower.contains("operation not permitted"))
}

fn daemon_openrgb_reason(socket: &Path) -> Option<String> {
    let data = daemon_request(socket, &DaemonRequest::Status).ok()?;
    let backends = data.get("backends")?.as_array()?;
    backends.iter().find_map(|backend| {
        let name = backend.get("name")?.as_str()?;
        if !name.eq_ignore_ascii_case("openrgb") {
            return None;
        }
        backend
            .get("reason")
            .and_then(|reason| reason.as_str())
            .map(str::to_string)
    })
}

fn openrgb_starting(socket: &Path) -> bool {
    if openrgb_launch_gave_up(socket) {
        return false;
    }
    openrgb_startup_in_progress(
        manage_openrgb_enabled(),
        user_service_active("rgb-master.service"),
        rgb_master_service_age(),
        openrgb_process_alive(),
    )
}

fn openrgb_startup_in_progress(
    manage_openrgb: bool,
    service_active: bool,
    service_age: Option<Duration>,
    openrgb_alive: bool,
) -> bool {
    if openrgb_alive {
        return true;
    }
    manage_openrgb
        && service_active
        && service_age.is_some_and(|age| age <= Duration::from_secs(90))
}

fn manage_openrgb_enabled() -> bool {
    let path = user_config_path();
    let Ok(raw) = fs::read_to_string(path) else {
        return true;
    };
    raw.lines()
        .find_map(|line| {
            let line = line.trim();
            line.strip_prefix("manage_openrgb")
                .and_then(|rest| rest.split('=').nth(1))
                .map(|value| value.trim() != "false")
        })
        .unwrap_or(true)
}

fn user_service_active(unit: &str) -> bool {
    systemctl(&["--user", "is-active", unit]).as_deref() == Some("active")
}

fn rgb_master_service_age() -> Option<Duration> {
    let raw = systemctl(&[
        "--user",
        "show",
        "rgb-master.service",
        "-p",
        "ActiveEnterTimestampUSec",
        "--value",
    ])?;
    let started_usec: u64 = raw.parse().ok()?;
    if started_usec == 0 {
        return None;
    }
    let now_usec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_micros() as u64;
    now_usec
        .checked_sub(started_usec)
        .map(Duration::from_micros)
}

fn openrgb_process_alive() -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(raw) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let cmdline = raw
            .split(|b| *b == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        if cmdline_is_openrgb_process(&cmdline) {
            return true;
        }
    }
    false
}

fn cmdline_is_openrgb_process(cmdline: &str) -> bool {
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    let base = Path::new(argv0)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(argv0)
        .to_ascii_lowercase();
    if base == "openrgb" || (base.contains("openrgb") && base.ends_with(".appimage")) {
        return true;
    }
    let lower = cmdline.to_ascii_lowercase();
    (base == "apprun" || base == "apprun.wrapped") && lower.contains(".mount_openrg")
}

fn check_devices(socket: &Path, openrgb_starting: bool) -> Vec<Finding> {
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
                            device
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("device"),
                            device
                                .get("backend")
                                .and_then(|v| v.as_str())
                                .unwrap_or("?")
                        )
                    })
                    .collect();
                if openrgb_starting {
                    findings.push(warn(
                        "detected devices",
                        format!("OpenRGB starting; currently {}", names.join(", ")),
                        "wait for OpenRGB detection to finish, then re-run doctor",
                    ));
                } else {
                    findings.push(pass("detected devices", names.join(", ")));
                }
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

fn check_g512_holders(socket: &Path) -> Vec<Finding> {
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
    let writes_ok = g512_writes_succeed(socket);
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
        findings.push(g512_holder_finding(&keyboard.hidraw, &holders, writes_ok));
    }
    findings
}

fn g512_holder_finding(hidraw: &Path, holders: &[Holder], writes_ok: bool) -> Finding {
    let labels: Vec<String> = holders.iter().map(Holder::label).collect();
    let daemon_holds = holders
        .iter()
        .any(|holder| holder.kind == HolderKind::RgbMasterd);
    let wine = holders.iter().any(|holder| holder.kind == HolderKind::Wine);
    let openrgb = holders
        .iter()
        .any(|holder| holder.kind == HolderKind::OpenRgb);
    let other = holders
        .iter()
        .any(|holder| holder.kind == HolderKind::Other);
    let mut detail = format!("{} held by {}", hidraw.display(), labels.join(", "));
    if wine {
        detail
            .push_str("; Wine hidraw open is harmless HID enumeration and does not send lighting");
        detail.push_str(
            ". Optional: Wine winebus DisableHidraw (HKLM\\System\\CurrentControlSet\\Services\\winebus) can hide HID devices from Wine, but it also affects controllers in Wine apps; rgb-master does not change that setting",
        );
    }
    if !openrgb && !other {
        if writes_ok
            || wine && !daemon_holds && holders.iter().all(|holder| holder.kind == HolderKind::Wine)
        {
            return pass("G512 hidraw", detail);
        }
        return warn(
            "G512 hidraw",
            detail,
            "confirm rgb-masterd can write the keyboard, then re-run doctor",
        );
    }
    if daemon_holds && writes_ok {
        warn("G512 hidraw", detail, g512_holder_fix(openrgb, other, true))
    } else {
        fail(
            "G512 hidraw",
            detail,
            g512_holder_fix(openrgb, other, false),
        )
    }
}

fn g512_writes_succeed(socket: &Path) -> bool {
    daemon_request(socket, &DaemonRequest::Status)
        .ok()
        .and_then(|data| data.get("g512_up").and_then(|v| v.as_bool()))
        .unwrap_or(false)
}

fn g512_holder_fix(openrgb: bool, other: bool, writes_ok: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if openrgb {
        parts.push(
            "leave the OpenRGB SDK server running; rgb-masterd launches OpenRGB with a dedicated config directory that disables the Logitech G512 and Logitech G512 RGB detectors. If a separate OpenRGB GUI still claims the keyboard, disable those detectors in that GUI under Settings → Supported Devices, then restart only that GUI"
                .into(),
        );
    }
    if other {
        parts.push(
            "another process has the keyboard open; stop it only if lighting fights rgb-master"
                .into(),
        );
    }
    if !writes_ok {
        parts.push("confirm rgb-masterd is running and can write the keyboard".into());
    }
    if parts.is_empty() {
        "another process has the keyboard open; stop it only if lighting fights rgb-master".into()
    } else {
        parts.join("; ")
    }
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

fn check_journals(since: Option<String>, verbose: bool) -> Vec<Finding> {
    let mut findings = Vec::new();
    let window = since.or_else(daemon_start_since);
    let user = journal_unit(true, &["rgb-master", "rgb-master-tray"], window.as_deref());
    let lianli = journal_unit(false, &["lianli-daemon-system"], window.as_deref());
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
    let scope = window
        .as_deref()
        .map(|value| format!("since {value}"))
        .unwrap_or_else(|| "recent journal".into());
    findings.push(journal_finding(
        &blob,
        "duplicate media writes",
        duplicate_media_lines(&blob),
        1,
        "avoid applying the same LCD file twice; wait for the panel to finish loading",
        verbose,
        &scope,
    ));
    findings.push(journal_finding(
        &blob,
        "config-reload bursts",
        matching_lines(
            &blob,
            &[
                "Config reload triggered via IPC",
                "SetConfig: config persisted",
            ],
        ),
        3,
        "stop repeated LCD/fan writes until lianli-daemon finishes the current reload",
        verbose,
        &scope,
    ));
    findings.push(journal_finding(
        &blob,
        "IPC errors",
        matching_lines(
            &blob,
            &[
                "IPC client error",
                "lianli-aio-write failed",
                "guard mismatch",
                "empty IPC response",
            ],
        ),
        1,
        "restart rgb-master.service and lianli-daemon-system.service, then re-run doctor",
        verbose,
        &scope,
    ));
    findings.push(journal_finding(
        &blob,
        "tray registration",
        matching_lines(
            &blob,
            &[
                "tray unavailable",
                "tray runtime failed",
                "tray registration failed",
            ],
        ),
        1,
        "restart rgb-master-tray.service after the graphical session is up",
        verbose,
        &scope,
    ));
    findings
}

fn journal_finding(
    _blob: &str,
    check: &str,
    lines: Vec<String>,
    threshold: usize,
    fix: &str,
    verbose: bool,
    scope: &str,
) -> Finding {
    let notes = if verbose { lines.clone() } else { Vec::new() };
    if lines.len() >= threshold {
        let mut finding = warn(
            check,
            format!("{} matching journal line(s) {scope}", lines.len()),
            fix,
        );
        finding.notes = notes;
        finding
    } else {
        let mut finding = pass(check, format!("no red flags {scope}"));
        finding.notes = notes;
        finding
    }
}

fn matching_lines(blob: &str, needles: &[&str]) -> Vec<String> {
    blob.lines()
        .filter(|line| needles.iter().any(|needle| line.contains(needle)))
        .map(str::to_string)
        .collect()
}

fn duplicate_media_lines(blob: &str) -> Vec<String> {
    let mut last: Option<String> = None;
    let mut hits = Vec::new();
    for line in blob.lines() {
        let Some(path) = applied_media_path(line) else {
            continue;
        };
        if last.as_deref() == Some(path.as_str()) {
            hits.push(line.to_string());
        }
        last = Some(path);
    }
    hits
}

fn applied_media_path(line: &str) -> Option<String> {
    if !(line.contains("lianli-aio-write applied") || line.contains("applying LCD media")) {
        return None;
    }
    if let Some(rest) = line.split("path=").nth(1) {
        let path = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches('"');
        if !path.is_empty() && path != "None" {
            return Some(path.to_string());
        }
    }
    Some(line.to_string())
}

fn daemon_start_since() -> Option<String> {
    systemctl(&[
        "--user",
        "show",
        "rgb-master.service",
        "-p",
        "ActiveEnterTimestamp",
        "--value",
    ])
    .filter(|value| !value.is_empty() && value != "n/a")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HolderKind {
    RgbMasterd,
    OpenRgb,
    Wine,
    Other,
}

struct Holder {
    pid: u32,
    kind: HolderKind,
    label: String,
}

impl Holder {
    fn label(&self) -> String {
        format!("{} (pid {})", self.label, self.pid)
    }
}

fn hidraw_holders(hidraw: &Path) -> Vec<Holder> {
    let want = fs::canonicalize(hidraw).unwrap_or_else(|_| hidraw.to_path_buf());
    let self_pid = std::process::id();
    let Ok(proc) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut holders = Vec::new();
    for entry in proc.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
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
                if target == want
                    || fs::canonicalize(&target).ok().as_deref() == Some(want.as_path())
                {
                    holds = true;
                    break;
                }
            }
        }
        if holds {
            holders.push(classify_holder(pid));
        }
    }
    holders
}

fn classify_holder(pid: u32) -> Holder {
    let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_else(|_| "unknown".into())
        .trim()
        .to_string();
    let cmdline = fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .map(|raw| String::from_utf8_lossy(&raw).replace('\0', " "))
        .unwrap_or_default();
    let exe = fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let hay = format!("{comm} {cmdline} {exe}").to_ascii_lowercase();
    let (kind, label) = if hay.contains("rgb-masterd") {
        (HolderKind::RgbMasterd, "rgb-masterd".into())
    } else if hay.contains("winedevice")
        || hay.contains("wine64")
        || hay.contains("wineserver")
        || comm.eq_ignore_ascii_case("wine")
        || hay.contains("/wine")
    {
        (HolderKind::Wine, format!("Wine {comm}"))
    } else if hay.contains("openrgb")
        || hay.contains("apprun.wrapped")
        || hay.contains(".mount_openrg")
    {
        (HolderKind::OpenRgb, "OpenRGB AppImage/SDK server".into())
    } else {
        (HolderKind::Other, comm)
    };
    Holder { pid, kind, label }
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
    let output = Command::new("/usr/bin/systemctl")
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

fn journal_unit(user: bool, units: &[&str], since: Option<&str>) -> Option<String> {
    if let Ok(path) = std::env::var("RGB_MASTER_JOURNAL_FILE") {
        return fs::read_to_string(path).ok();
    }
    let mut args = Vec::new();
    if user {
        args.push("--user".to_string());
    }
    for unit in units {
        args.push("-u".into());
        args.push((*unit).to_string());
    }
    args.push("--no-pager".into());
    args.push("-o".into());
    args.push("short-iso".into());
    if let Some(since) = since {
        args.push("--since".into());
        args.push(since.to_string());
    } else {
        args.push("-n".into());
        args.push("200".into());
    }
    let output = Command::new("/usr/bin/journalctl")
        .args(&args)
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
        notes: Vec::new(),
    }
}

fn warn(check: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding {
        level: Level::Warn,
        check: check.into(),
        detail: detail.into(),
        fix: Some(fix.into()),
        notes: Vec::new(),
    }
}

fn fail(check: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding {
        level: Level::Fail,
        check: check.into(),
        detail: detail.into(),
        fix: Some(fix.into()),
        notes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_media_requires_the_same_path_twice() {
        let blob = "\
lianli-aio-write applied path=Some(\"/media/one.mp4\")
lianli-aio-write applied path=Some(\"/media/two.mp4\")
";
        assert!(duplicate_media_lines(blob).is_empty());
        let repeated = "\
lianli-aio-write applied path=Some(\"/media/one.mp4\")
lianli-aio-write applied path=Some(\"/media/one.mp4\")
";
        assert_eq!(duplicate_media_lines(repeated).len(), 1);
    }

    #[test]
    fn tray_pattern_ignores_statusnotifier_docs() {
        let blob = "tray uses StatusNotifierItem through ksni\n";
        assert!(matching_lines(blob, &["tray unavailable", "tray runtime failed"]).is_empty());
    }

    #[test]
    fn verbose_journal_lines_stay_on_the_finding() {
        let finding = journal_finding(
            "",
            "config-reload bursts",
            vec!["Config reload triggered via IPC".into()],
            3,
            "wait",
            true,
            "since start",
        );
        assert_eq!(finding.level, Level::Pass);
        assert_eq!(finding.notes, vec!["Config reload triggered via IPC"]);
    }

    #[test]
    fn openrgb_starting_when_child_alive_or_service_just_started() {
        assert!(openrgb_startup_in_progress(
            true,
            true,
            Some(Duration::from_secs(1)),
            false
        ));
        assert!(openrgb_startup_in_progress(true, false, None, true));
        assert!(!openrgb_startup_in_progress(
            true,
            true,
            Some(Duration::from_secs(120)),
            false
        ));
        assert!(!openrgb_startup_in_progress(false, false, None, false));
    }

    #[test]
    fn wine_holder_is_informational_and_does_not_warn() {
        let holders = vec![
            Holder {
                pid: 10,
                kind: HolderKind::RgbMasterd,
                label: "rgb-masterd".into(),
            },
            Holder {
                pid: 11,
                kind: HolderKind::Wine,
                label: "Wine winedevice.exe".into(),
            },
        ];
        let finding = g512_holder_finding(Path::new("/dev/hidraw7"), &holders, true);
        assert_eq!(finding.level, Level::Pass);
        assert!(finding.detail.contains("Wine"));
        assert!(finding.detail.contains("harmless"));
        assert!(finding.fix.is_none());
        assert!(!finding
            .detail
            .to_ascii_lowercase()
            .contains("stop the wine"));
    }

    #[test]
    fn current_fuse_reason_is_distinct_from_a_finished_crash_loop() {
        let fuse = "OpenRGB AppImage failed to mount (FUSE). NoNewPrivileges on rgb-master.service blocks the setuid fusermount helper.";
        assert!(launch_reason_is_fuse(fuse));
        assert!(!launch_reason_gave_up(fuse));
        assert!(!launch_reason_is_fuse(
            "OpenRGB launch failed: error while loading shared libraries: libfuse.so.2"
        ));
    }

    #[test]
    fn launch_give_up_requires_the_stopped_relaunch_marker() {
        assert!(!launch_reason_gave_up(
            "OpenRGB AppImage failed to mount (FUSE). NoNewPrivileges on rgb-master.service blocks the setuid fusermount helper."
        ));
        assert!(launch_reason_gave_up(
            "OpenRGB AppImage failed to mount (FUSE). Stopped relaunching after 5 quick failures."
        ));
    }

    #[test]
    fn fuse_mount_journal_is_detected() {
        assert!(journal_has_fuse_mount_failure(
            "AppImage: Cannot mount AppImage, please check your FUSE setup."
        ));
        assert!(!journal_has_fuse_mount_failure(
            "managed OpenRGB launch started"
        ));
    }

    #[test]
    fn openrgb_process_detection_ignores_unrelated_paths() {
        assert!(cmdline_is_openrgb_process(
            "/usr/bin/openrgb --server --server-port 6742"
        ));
        assert!(cmdline_is_openrgb_process(
            "/home/user/Applications/OpenRGB_1.0rc2_x86_64.AppImage --server"
        ));
        assert!(cmdline_is_openrgb_process(
            "/tmp/.mount_OpenRGabc/AppRun.wrapped --server --config /home/user/.config/rgb-master/openrgb"
        ));
        assert!(!cmdline_is_openrgb_process(
            "/tmp/rgb-daemon/openrgb_launch-test --nocapture"
        ));
    }

    #[test]
    fn openrgb_holder_still_warns_when_writes_succeed() {
        let holders = vec![
            Holder {
                pid: 10,
                kind: HolderKind::RgbMasterd,
                label: "rgb-masterd".into(),
            },
            Holder {
                pid: 12,
                kind: HolderKind::OpenRgb,
                label: "OpenRGB AppImage/SDK server".into(),
            },
        ];
        let finding = g512_holder_finding(Path::new("/dev/hidraw7"), &holders, true);
        assert_eq!(finding.level, Level::Warn);
        let fix = finding.fix.expect("fix");
        assert!(fix.contains("dedicated config"));
        assert!(!fix.to_ascii_lowercase().contains("stop the wine"));
    }
}
