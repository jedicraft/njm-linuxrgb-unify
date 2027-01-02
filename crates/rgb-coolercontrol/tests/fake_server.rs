use rgb_coolercontrol::protocol::{
    ChannelSetting, CreateTokenRequest, Profile, SettingManualRequest, SettingProfileUid,
    TempSource, ADMIN_USERNAME, PROFILE_NAME_PREFIX, TOKEN_LABEL,
};
use rgb_coolercontrol::{
    ChannelMode, CoolerControlClient, CoolingConfig, CoolingSession, SessionPhase,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Clone)]
struct FakeState {
    password: String,
    default_password: bool,
    session: Option<String>,
    tokens: HashMap<String, bool>,
    revoked: bool,
    settings: HashMap<(String, String), ChannelSetting>,
    profiles: Vec<Profile>,
    writes: Vec<String>,
    minted: Vec<CreateTokenRequest>,
}

impl Default for FakeState {
    fn default() -> Self {
        let mut settings = HashMap::new();
        settings.insert(
            ("dev-hwmon".into(), "fan1".into()),
            ChannelSetting {
                channel_name: "fan1".into(),
                speed_fixed: Some(40),
                profile_uid: None,
            },
        );
        Self {
            password: "changed-password".into(),
            default_password: false,
            session: None,
            tokens: HashMap::new(),
            revoked: false,
            settings,
            profiles: vec![Profile {
                uid: "user-quiet".into(),
                name: "Quiet".into(),
                function_uid: "0".into(),
                p_type: "Graph".into(),
                speed_fixed: None,
                speed_profile: Some(vec![(30.0, 20), (70.0, 80)]),
                temp_source: Some(TempSource {
                    device_uid: "dev-cpu".into(),
                    temp_name: "Tctl".into(),
                }),
                temp_min: None,
                temp_max: None,
            }],
            writes: Vec::new(),
            minted: Vec::new(),
        }
    }
}

struct FakeServer {
    port: u16,
    state: Arc<Mutex<FakeState>>,
}

impl FakeServer {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(FakeState::default()));
        let thread_state = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = handle(&mut stream, &thread_state);
            }
        });
        thread::sleep(Duration::from_millis(20));
        Self { port, state }
    }

    fn client(&self) -> CoolerControlClient {
        CoolerControlClient::new("127.0.0.1", self.port)
    }
}

fn handle(stream: &mut std::net::TcpStream, state: &Arc<Mutex<FakeState>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    let header_end = buf
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf.get(header_end + 4..).unwrap_or(&[]).to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);

    let (status, extra_headers, response_body) = route(&method, &path, &headers, &body, state);
    let mut response = format!(
        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n",
        response_body.len()
    );
    for (name, value) in extra_headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("\r\n");
    stream.write_all(response.as_bytes())?;
    stream.write_all(&response_body)?;
    Ok(())
}

fn route(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
    state: &Arc<Mutex<FakeState>>,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    if method == "GET" && path == "/handshake" {
        return json_ok(json!({"shake": true, "safe_mode": false}));
    }
    if method == "POST" && path == "/login" {
        let expected = basic(ADMIN_USERNAME, &state.lock().unwrap().password);
        if headers.get("authorization").map(String::as_str) != Some(expected.as_str()) {
            return (401, vec![], b"unauthorized".to_vec());
        }
        let mut guard = state.lock().unwrap();
        guard.session = Some("session-1".into());
        return (
            200,
            vec![("Set-Cookie".into(), "cc=session-1; HttpOnly".into())],
            Vec::new(),
        );
    }

    let authed = authorized(headers, state);
    if !authed.ok {
        return (401, vec![], b"unauthorized".to_vec());
    }
    if method == "POST" && path == "/verify-session" {
        if state.lock().unwrap().default_password {
            return (
                401,
                vec![],
                b"The Default password or a reset has invalidated the session.".to_vec(),
            );
        }
        return (200, vec![], Vec::new());
    }

    match (method, path) {
        ("POST", "/tokens") => {
            if !authed.session {
                return (401, vec![], b"session required".to_vec());
            }
            let request: CreateTokenRequest = serde_json::from_slice(body).unwrap();
            let mut guard = state.lock().unwrap();
            guard.minted.push(request.clone());
            let token = "cc_test-token-0001".to_string();
            guard.tokens.insert(token.clone(), request.write_access);
            json_ok(json!({
                "id": "tok-1",
                "label": request.label,
                "token": token,
                "created_at": "2026-01-01T00:00:00Z",
                "expires_at": null,
                "write_access": request.write_access
            }))
        }
        ("GET", "/devices") => json_ok(devices_payload()),
        ("GET", "/status") => json_ok(status_payload()),
        ("GET", "/profiles") => {
            let profiles = state.lock().unwrap().profiles.clone();
            json_ok(json!({ "profiles": profiles }))
        }
        ("GET", "/functions") => json_ok(json!({
            "functions": [{"uid": "0", "name": "Default"}]
        })),
        ("POST", "/profiles") => {
            if !authed.write {
                return (403, vec![], b"read only".to_vec());
            }
            let profile: Profile = serde_json::from_slice(body).unwrap();
            let mut guard = state.lock().unwrap();
            guard.writes.push(format!("create-profile:{}", profile.uid));
            guard.profiles.push(profile);
            (200, vec![], Vec::new())
        }
        ("PUT", "/profiles") => {
            if !authed.write {
                return (403, vec![], b"read only".to_vec());
            }
            let profile: Profile = serde_json::from_slice(body).unwrap();
            let mut guard = state.lock().unwrap();
            guard.writes.push(format!("update-profile:{}", profile.uid));
            if let Some(existing) = guard
                .profiles
                .iter_mut()
                .find(|item| item.uid == profile.uid)
            {
                *existing = profile;
            }
            (200, vec![], Vec::new())
        }
        _ => route_device(method, path, body, authed.write, state),
    }
}

struct Auth {
    ok: bool,
    session: bool,
    write: bool,
}

fn authorized(headers: &HashMap<String, String>, state: &Arc<Mutex<FakeState>>) -> Auth {
    let guard = state.lock().unwrap();
    if guard.revoked {
        return Auth {
            ok: false,
            session: false,
            write: false,
        };
    }
    if let Some(auth) = headers.get("authorization") {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            if let Some(write) = guard.tokens.get(token) {
                return Auth {
                    ok: true,
                    session: false,
                    write: *write,
                };
            }
            return Auth {
                ok: false,
                session: false,
                write: false,
            };
        }
    }
    if let Some(cookie) = headers.get("cookie") {
        if cookie.split(';').any(|part| part.trim() == "cc=session-1")
            && guard.session.as_deref() == Some("session-1")
        {
            return Auth {
                ok: true,
                session: true,
                write: true,
            };
        }
    }
    Auth {
        ok: false,
        session: false,
        write: false,
    }
}

fn route_device(
    method: &str,
    path: &str,
    body: &[u8],
    write: bool,
    state: &Arc<Mutex<FakeState>>,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    if method == "GET" {
        if let Some(uid) = path
            .strip_prefix("/devices/")
            .and_then(|rest| rest.strip_suffix("/settings"))
        {
            let guard = state.lock().unwrap();
            let settings: Vec<ChannelSetting> = guard
                .settings
                .iter()
                .filter(|((device, _), _)| device == uid)
                .map(|(_, setting)| setting.clone())
                .collect();
            return json_ok(json!({ "settings": settings }));
        }
    }
    if !write {
        return (403, vec![], b"read only".to_vec());
    }
    let parts: Vec<&str> = path.split('/').collect();
    // /devices/{uid}/settings/{channel}/{action}
    if parts.len() == 6 && parts[1] == "devices" && parts[3] == "settings" && method == "PUT" {
        let uid = parts[2];
        let channel = parts[4];
        let action = parts[5];
        let mut guard = state.lock().unwrap();
        match action {
            "manual" => {
                let request: SettingManualRequest = serde_json::from_slice(body).unwrap();
                guard
                    .writes
                    .push(format!("manual:{channel}:{}", request.speed_fixed));
                guard.settings.insert(
                    (uid.into(), channel.into()),
                    ChannelSetting {
                        channel_name: channel.into(),
                        speed_fixed: Some(request.speed_fixed),
                        profile_uid: None,
                    },
                );
                return (200, vec![], Vec::new());
            }
            "profile" => {
                let request: SettingProfileUid = serde_json::from_slice(body).unwrap();
                guard
                    .writes
                    .push(format!("profile:{channel}:{}", request.profile_uid));
                guard.settings.insert(
                    (uid.into(), channel.into()),
                    ChannelSetting {
                        channel_name: channel.into(),
                        speed_fixed: None,
                        profile_uid: Some(request.profile_uid),
                    },
                );
                return (200, vec![], Vec::new());
            }
            "reset" => {
                guard.writes.push(format!("reset:{channel}"));
                guard.settings.remove(&(uid.into(), channel.into()));
                return (200, vec![], Vec::new());
            }
            _ => {}
        }
    }
    (404, vec![], b"missing".to_vec())
}

fn devices_payload() -> Value {
    json!({
        "devices": [
            {
                "uid": "dev-cpu",
                "name": "CPU",
                "system_name": "CPU",
                "type": "CPU",
                "type_index": 0,
                "info": {
                    "channels": {},
                    "temps": { "Tctl": { "label": "CPU Temp", "number": 1 } },
                    "temp_min": 20,
                    "temp_max": 100,
                    "profile_min_length": 2,
                    "profile_max_length": 21
                }
            },
            {
                "uid": "dev-hwmon",
                "name": "nct6798",
                "system_name": "nct6798",
                "type": "Hwmon",
                "type_index": 1,
                "info": {
                    "channels": {
                        "fan1": {
                            "label": "Fan 1",
                            "speed_options": { "fixed_enabled": true, "min_duty": 0, "max_duty": 100 }
                        },
                        "fan7": {
                            "label": "Fan 7",
                            "speed_options": { "fixed_enabled": true, "min_duty": 0, "max_duty": 100 }
                        },
                        "fan8": {
                            "label": "Spare header"
                        }
                    },
                    "temps": {},
                    "temp_min": 20,
                    "temp_max": 100,
                    "profile_min_length": 2,
                    "profile_max_length": 21
                }
            }
        ]
    })
}

fn status_payload() -> Value {
    json!({
        "devices": [
            {
                "uid": "dev-cpu",
                "type": "CPU",
                "type_index": 0,
                "status_history": [{
                    "timestamp": "2026-01-01T00:00:00Z",
                    "temps": [{ "name": "Tctl", "temp": 54.5 }],
                    "channels": []
                }]
            },
            {
                "uid": "dev-hwmon",
                "type": "Hwmon",
                "type_index": 1,
                "status_history": [{
                    "timestamp": "2026-01-01T00:00:00Z",
                    "temps": [],
                    "channels": [
                        { "name": "fan1", "rpm": 980, "duty": 40.0 },
                        { "name": "fan7", "rpm": 2100, "duty": 100.0 },
                        { "name": "fan8", "rpm": 0, "duty": 0.0 }
                    ]
                }]
            }
        ]
    })
}

fn json_ok(value: Value) -> (u16, Vec<(String, String)>, Vec<u8>) {
    (
        200,
        vec![("Content-Type".into(), "application/json".into())],
        serde_json::to_vec(&value).unwrap(),
    )
}

fn basic(username: &str, password: &str) -> String {
    rgb_coolercontrol::http::basic_auth(username, password)
}

fn with_isolated_config<T>(f: impl FnOnce() -> T) -> T {
    let _guard = env_lock().lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("RGB_MASTER_CONFIG_DIR", dir.path());
    std::env::set_var("RGB_MASTER_DISABLE_KEYRING", "1");
    std::env::remove_var("RGB_MASTER_COOLERCONTROL_TOKEN");
    let result = f();
    std::env::remove_var("RGB_MASTER_CONFIG_DIR");
    std::env::remove_var("RGB_MASTER_DISABLE_KEYRING");
    result
}

#[test]
fn handshake_detects_without_auth() {
    let server = FakeServer::spawn();
    let handshake = server.client().detect().unwrap();
    assert!(handshake.shake);
}

#[test]
fn wrong_password_reports_http_401() {
    let server = FakeServer::spawn();
    let mut client = server.client();
    let err = client.login("not-the-password").unwrap_err();
    let message = err.to_string();
    assert!(message.contains("rejected the password"));
    assert!(message.contains("HTTP 401"));
    assert!(message.contains("CoolerControl web UI"));
    assert!(message.contains("coolercontrold --reset-password"));
}

#[test]
fn unchanged_default_password_asks_for_a_web_ui_change() {
    let server = FakeServer::spawn();
    server.state.lock().unwrap().password = "coolAdmin".into();
    server.state.lock().unwrap().default_password = true;
    let config = CoolingConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        ..CoolingConfig::default()
    };
    let mut session = CoolingSession::from_config(config);
    let err = session.login_and_mint("coolAdmin").unwrap_err();
    let message = err.to_string();
    assert!(message.contains("default password"));
    assert!(message.contains("HTTP 401"));
    assert!(message.contains("web UI"));
    assert!(server.state.lock().unwrap().minted.is_empty());
}

#[test]
fn login_mints_write_token_labelled_rgb_master() {
    let server = FakeServer::spawn();
    let mut client = server.client();
    client.login("changed-password").unwrap();
    let created = client.create_write_token().unwrap();
    assert_eq!(created.label, TOKEN_LABEL);
    assert!(created.write_access);
    assert!(created.token.starts_with("cc_"));
    let minted = server.state.lock().unwrap().minted.clone();
    assert_eq!(minted.len(), 1);
    assert_eq!(minted[0].label, TOKEN_LABEL);
    assert!(minted[0].write_access);
}

#[test]
fn bearer_token_reads_devices_and_status() {
    let server = FakeServer::spawn();
    let mut client = server.client();
    client.login("changed-password").unwrap();
    let token = client.create_write_token().unwrap().token;
    client.set_token(token);
    let devices = client.devices().unwrap();
    assert_eq!(devices.devices.len(), 2);
    let status = client.status().unwrap();
    assert_eq!(
        status.devices[1].status_history[0].channels[1].rpm,
        Some(2100)
    );
}

#[test]
fn settings_writes_manual_profile_and_reset() {
    let server = FakeServer::spawn();
    let mut client = server.client();
    client.login("changed-password").unwrap();
    client.set_token(client.create_write_token().unwrap().token);
    client.set_manual("dev-hwmon", "fan7", 100).unwrap();
    client
        .set_profile("dev-hwmon", "fan1", "user-quiet")
        .unwrap();
    client.reset_channel("dev-hwmon", "fan1").unwrap();
    let writes = server.state.lock().unwrap().writes.clone();
    assert!(writes.iter().any(|item| item == "manual:fan7:100"));
    assert!(writes.iter().any(|item| item == "profile:fan1:user-quiet"));
    assert!(writes.iter().any(|item| item == "reset:fan1"));
}

#[test]
fn profile_upsert_creates_then_updates_without_clobbering_user_profiles() {
    let server = FakeServer::spawn();
    let mut client = server.client();
    client.login("changed-password").unwrap();
    client.set_token(client.create_write_token().unwrap().token);
    let profile = Profile::graph(
        "owned-1",
        format!("{PROFILE_NAME_PREFIX}fan1"),
        "0",
        TempSource {
            device_uid: "dev-cpu".into(),
            temp_name: "Tctl".into(),
        },
        vec![(35.0, 30), (75.0, 90)],
    );
    client.upsert_owned_profile(&profile).unwrap();
    let mut updated = profile.clone();
    updated.speed_profile = Some(vec![(40.0, 35), (80.0, 95)]);
    client.upsert_owned_profile(&updated).unwrap();
    let profiles = client.profiles().unwrap();
    assert!(profiles
        .iter()
        .any(|item| item.uid == "user-quiet" && item.name == "Quiet"));
    let owned = profiles.iter().find(|item| item.uid == "owned-1").unwrap();
    assert_eq!(owned.speed_profile.as_ref().unwrap()[0], (40.0, 35));
    let writes = server.state.lock().unwrap().writes.clone();
    assert!(writes.iter().any(|item| item == "create-profile:owned-1"));
    assert!(writes.iter().any(|item| item == "update-profile:owned-1"));
}

#[test]
fn session_mints_token_and_reprompts_after_401() {
    with_isolated_config(|| {
        let server = FakeServer::spawn();
        let config = CoolingConfig {
            host: "127.0.0.1".into(),
            port: server.port,
            ..CoolingConfig::default()
        };
        let mut session = CoolingSession::from_config(config);
        assert!(matches!(
            session.probe(),
            SessionPhase::NeedsPassword { .. }
        ));
        session.login_and_mint("changed-password").unwrap();
        assert_eq!(session.phase(), &SessionPhase::Ready);
        let snapshot = session.snapshot().unwrap();
        assert!(snapshot
            .channels
            .iter()
            .any(|channel| channel.channel == "fan7"));
        assert!(snapshot.channels.iter().any(|channel| {
            channel.channel == "fan8" && channel.rpm == Some(0) && !channel.controllable
        }));
        assert!(snapshot.temps.iter().any(|temp| temp.name == "Tctl"));

        session
            .apply_mode(
                "dev-hwmon",
                "fan1",
                ChannelMode::Curve {
                    temp_source: TempSource {
                        device_uid: "dev-cpu".into(),
                        temp_name: "Tctl".into(),
                    },
                    points: vec![(30.0, 25), (70.0, 85)],
                },
            )
            .unwrap();
        let profiles = server.state.lock().unwrap().profiles.clone();
        assert!(profiles
            .iter()
            .any(|item| item.name.starts_with(PROFILE_NAME_PREFIX)));
        assert!(profiles.iter().any(|item| item.uid == "user-quiet"));

        server.state.lock().unwrap().revoked = true;
        let err = session.snapshot().unwrap_err();
        assert!(err.is_unauthorized());
        assert!(matches!(
            session.phase(),
            SessionPhase::NeedsPassword { .. }
        ));
    });
}

#[test]
fn missing_daemon_is_non_fatal() {
    let config = CoolingConfig {
        host: "127.0.0.1".into(),
        port: 1,
        ..CoolingConfig::default()
    };
    let mut session = CoolingSession::from_config(config);
    match session.probe() {
        SessionPhase::Unavailable { reason } => {
            assert!(reason.contains("Lighting keeps working"));
        }
        other => panic!("expected unavailable, got {other:?}"),
    }
}

#[test]
fn token_file_fallback_uses_mode_0600() {
    with_isolated_config(|| {
        rgb_coolercontrol::store_token("cc_file-token").unwrap();
        let path = rgb_coolercontrol::token_file_path();
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&path).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        let loaded = rgb_coolercontrol::load_token().unwrap().unwrap();
        assert_eq!(loaded.0, "cc_file-token");
    });
}

#[test]
fn world_readable_token_file_is_rejected() {
    with_isolated_config(|| {
        rgb_coolercontrol::store_token("cc_file-token").unwrap();
        let path = rgb_coolercontrol::token_file_path();
        std::fs::set_permissions(
            &path,
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        let err = rgb_coolercontrol::load_token().unwrap_err();
        assert!(err.to_string().contains("readable by group or others"));
    });
}

#[test]
fn coolercontrol_rejects_non_loopback_hosts() {
    let err = rgb_coolercontrol::http::request(
        "example.com",
        80,
        "GET",
        "/",
        &[],
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("loopback"));
    assert!(!rgb_coolercontrol::is_loopback_host("8.8.8.8"));
    assert!(rgb_coolercontrol::is_loopback_host("127.0.0.1"));
}
