mod doctor;

use clap::{Parser, Subcommand};
use rgb_core::ipc::{resolve_socket_path, DaemonRequest, DaemonResponse};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// Kills a smoke-spawned daemon and removes its socket on every exit path.
struct SmokeChild {
    child: Option<Child>,
    socket: PathBuf,
}

impl Drop for SmokeChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "rgb-master", about = "CLI client for rgb-masterd")]
struct Args {
    #[arg(long)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand, Debug)]
enum CommandKind {
    Status,
    Devices,
    Apply {
        profile: String,
    },
    SetColor {
        device: String,
        color: String,
        #[arg(long)]
        zone: Option<String>,
    },
    ImportLianli {
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        save_as: Option<String>,
    },
    ImportOpenrgb {
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        save_as: Option<String>,
    },
    Reload,
    Hotplug,
    /// Unprivileged lighting smoke test. Does not install anything and does
    /// not apply the default profile. LCD media and brightness stay untouched.
    Smoke {
        /// Color shown briefly on each discovered device.
        #[arg(long, default_value = "#FF00AA")]
        color: String,
        /// Color restored on the G512/G513 after the test. The keyboard cannot
        /// report its previous per-key colors.
        #[arg(long, default_value = "#FFFFFF")]
        restore_g512: String,
        /// How long the test color stays visible, in milliseconds.
        #[arg(long, default_value_t = 1500)]
        hold_ms: u64,
        /// Profile directory used when this command starts a temporary daemon.
        #[arg(long, default_value = "profiles")]
        profile_dir: PathBuf,
        /// Daemon config used when this command starts a temporary daemon.
        #[arg(long, default_value = "deploy/config.toml")]
        config: PathBuf,
    },
    /// Run Echo press for a few seconds and print loop, evdev, and frame stats.
    KeyboardTest {
        /// How long to leave Echo press active, in seconds.
        #[arg(long, default_value_t = 10)]
        seconds: u64,
    },
    /// Read-only health check. Never writes files, tokens, or services.
    Doctor {
        /// Journal window. Defaults to the current rgb-masterd start.
        #[arg(long)]
        since: Option<String>,
        /// Print matching journal lines with timestamps.
        #[arg(short, long)]
        verbose: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let socket = args.socket.clone().unwrap_or_else(resolve_socket_path);
    if let CommandKind::Smoke {
        color,
        restore_g512,
        hold_ms,
        profile_dir,
        config,
    } = args.command
    {
        return run_smoke(socket, color, restore_g512, hold_ms, profile_dir, config).await;
    }
    if let CommandKind::KeyboardTest { seconds } = args.command {
        return run_keyboard_test(socket, seconds).await;
    }
    if let CommandKind::Doctor { since, verbose } = args.command {
        std::process::exit(doctor::run(args.socket.clone(), since, verbose));
    }
    let request = match args.command {
        CommandKind::Status => DaemonRequest::Status,
        CommandKind::Devices => DaemonRequest::Devices,
        CommandKind::Apply { profile } => DaemonRequest::Apply { profile },
        CommandKind::SetColor {
            device,
            color,
            zone,
        } => DaemonRequest::SetColor {
            device,
            color,
            zone,
            preview: false,
            generation: 0,
        },
        CommandKind::ImportLianli { path, save_as } => {
            DaemonRequest::ImportLianLi { path, save_as }
        }
        CommandKind::ImportOpenrgb { path, save_as } => {
            DaemonRequest::ImportOpenRgb { path, save_as }
        }
        CommandKind::Reload => DaemonRequest::Reload,
        CommandKind::Hotplug => DaemonRequest::Hotplug,
        CommandKind::Smoke { .. }
        | CommandKind::KeyboardTest { .. }
        | CommandKind::Doctor { .. } => {
            unreachable!()
        }
    };
    let response = send(&socket, &request).await?;
    match response {
        DaemonResponse::Ok { data } => {
            println!("{}", serde_json::to_string_pretty(&data)?);
            Ok(())
        }
        DaemonResponse::Error { message } => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
}

async fn run_keyboard_test(socket: PathBuf, seconds: u64) -> anyhow::Result<()> {
    let devices = expect_ok(send(&socket, &DaemonRequest::Devices).await?)?;
    let device_list = devices.as_array().cloned().unwrap_or_default();
    let g512 = device_list.iter().find(|device| {
        device
            .get("backend")
            .and_then(|v| v.as_str())
            .is_some_and(|backend| backend == "g512")
    });
    let Some(g512) = g512 else {
        anyhow::bail!("G512/G513 was not discovered");
    };
    let device_id = g512
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("usb:046d:c33c")
        .to_string();
    let state = expect_ok(send(&socket, &DaemonRequest::State).await?)?;
    let previous = state.get("keyboard").cloned();

    println!("starting Echo press on {device_id} for {seconds}s");
    println!("type on the G512/G513; key codes are never printed");
    match send(
        &socket,
        &DaemonRequest::SetKeyboard {
            device: device_id.clone(),
            effect: rgb_core::Effect::EchoPress {
                fade_ms: 700,
                press_color: rgb_core::Rgb::new(255, 255, 0),
                random_color: false,
                colors: Default::default(),
                fill: Some(rgb_core::Rgb::new(90, 35, 120)),
            },
            preview: false,
            generation: 0,
        },
    )
    .await?
    {
        DaemonResponse::Ok { data } => {
            if data.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                anyhow::bail!(
                    "set-keyboard failed: {}",
                    data.get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown error")
                );
            }
        }
        DaemonResponse::Error { message } => anyhow::bail!("{message}"),
    }

    let mut last = serde_json::Value::Null;
    for second in 1..=seconds.max(1) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        last = expect_ok(send(&socket, &DaemonRequest::KeyboardStats).await?)?;
        println!(
            "t={second}s running={} hidraw={} evdev={} fps={:.1} frames/s={} writes/s={} presses/s={} total_frames={} total_writes={} total_presses={} error={}",
            last.get("running").and_then(|v| v.as_bool()).unwrap_or(false),
            last.get("hidraw").and_then(|v| v.as_str()).unwrap_or("none"),
            last.get("evdev").and_then(|v| v.as_str()).unwrap_or("none"),
            last.get("fps").and_then(|v| v.as_f64()).unwrap_or(0.0),
            last.get("frames_last_second")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            last.get("writes_last_second")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            last.get("presses_last_second")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            last.get("frames").and_then(|v| v.as_u64()).unwrap_or(0),
            last.get("writes").and_then(|v| v.as_u64()).unwrap_or(0),
            last.get("presses").and_then(|v| v.as_u64()).unwrap_or(0),
            last.get("last_error")
                .and_then(|v| v.as_str())
                .unwrap_or("none"),
        );
    }

    println!("keyboard-test summary:");
    println!("{}", serde_json::to_string_pretty(&last)?);
    let mut failed = false;
    if last.get("running").and_then(|v| v.as_bool()) != Some(true) {
        println!("reactive loop did not stay running");
        failed = true;
    }
    if last.get("hidraw").and_then(|v| v.as_str()).is_none() {
        println!("hidraw node was not opened");
        failed = true;
    }
    if last.get("evdev").and_then(|v| v.as_str()).is_none() {
        println!("evdev node was not opened");
        failed = true;
    }
    if let Some(err) = last.get("last_error").and_then(|v| v.as_str()) {
        println!("reactive loop error: {err}");
        failed = true;
    }
    if last.get("frames").and_then(|v| v.as_u64()).unwrap_or(0) == 0 {
        println!("reactive loop wrote no frames");
        failed = true;
    }
    if last.get("presses").and_then(|v| v.as_u64()).unwrap_or(0) == 0 {
        println!("no key presses were counted; type on the keyboard during the test");
    }

    if let Some(effect) = previous {
        if let Ok(effect) = serde_json::from_value::<rgb_core::Effect>(effect) {
            let _ = send(
                &socket,
                &DaemonRequest::SetKeyboard {
                    device: device_id,
                    effect,
                    preview: false,
                    generation: 0,
                },
            )
            .await?;
            println!("restored the previous keyboard effect");
        }
    }
    if failed {
        anyhow::bail!("keyboard-test failed");
    }
    Ok(())
}

async fn run_smoke(
    socket: PathBuf,
    color: String,
    restore_g512: String,
    hold_ms: u64,
    profile_dir: PathBuf,
    config: PathBuf,
) -> anyhow::Result<()> {
    let mut child = SmokeChild {
        child: None,
        socket: socket.clone(),
    };
    if UnixStream::connect(&socket).await.is_err() {
        let daemon = find_daemon_binary()?;
        let spawned = Command::new(&daemon)
            .arg("--config")
            .arg(&config)
            .arg("--profile-dir")
            .arg(&profile_dir)
            .arg("--socket")
            .arg(&socket)
            .arg("--no-apply")
            .arg("--no-openrgb-launch")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        child.child = Some(spawned);
        wait_for_socket(&socket).await?;
    }

    let status = expect_ok(send(&socket, &DaemonRequest::Status).await?)?;
    println!("status:");
    println!("{}", serde_json::to_string_pretty(&status)?);

    let devices = expect_ok(send(&socket, &DaemonRequest::Devices).await?)?;
    println!("devices:");
    println!("{}", serde_json::to_string_pretty(&devices)?);

    let snapshot = expect_ok(send(&socket, &DaemonRequest::Snapshot).await?)?;
    let device_list = devices.as_array().cloned().unwrap_or_default();
    if device_list.is_empty() {
        println!("no devices discovered; nothing to light");
    }
    for device in &device_list {
        let id = device
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let name = device.get("name").and_then(|v| v.as_str()).unwrap_or(id);
        let backend = device
            .get("backend")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        println!("lighting {backend} {name} ({id}) -> {color}");
        match send(
            &socket,
            &DaemonRequest::SetColor {
                device: id.to_string(),
                color: color.clone(),
                zone: None,
                preview: false,
                generation: 0,
            },
        )
        .await?
        {
            DaemonResponse::Ok { data } => {
                if data.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                    println!(
                        "  failed: {}",
                        data.get("message")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown error")
                    );
                } else {
                    println!("  ok");
                }
            }
            DaemonResponse::Error { message } => println!("  failed: {message}"),
        }
    }

    tokio::time::sleep(Duration::from_millis(hold_ms)).await;

    println!("restoring captured lighting where the hardware can report it");
    match send(
        &socket,
        &DaemonRequest::Restore {
            snapshot: snapshot.clone(),
        },
    )
    .await?
    {
        DaemonResponse::Ok { data } => println!("{}", serde_json::to_string_pretty(&data)?),
        DaemonResponse::Error { message } => println!("restore failed: {message}"),
    }

    let has_g512 = device_list.iter().any(|device| {
        device
            .get("backend")
            .and_then(|v| v.as_str())
            .map(|b| b == "g512")
            .unwrap_or(false)
    });
    if has_g512 {
        println!("G512/G513 cannot report previous colors; applying restore color {restore_g512}");
        if let Some(device) = device_list.iter().find(|device| {
            device
                .get("backend")
                .and_then(|v| v.as_str())
                .map(|b| b == "g512")
                .unwrap_or(false)
        }) {
            let id = device.get("id").and_then(|v| v.as_str()).unwrap_or("g512");
            let _ = send(
                &socket,
                &DaemonRequest::SetColor {
                    device: id.to_string(),
                    color: restore_g512.clone(),
                    zone: None,
                    preview: false,
                    generation: 0,
                },
            )
            .await?;
        }
    } else {
        println!("G512/G513 was not discovered; no keyboard restore was applied");
    }
    println!("LCD media and brightness were left unchanged");
    if let Some(note) = snapshot.get("g512_restore").and_then(|v| v.as_str()) {
        println!("{note}");
    }

    drop(child);
    Ok(())
}

fn find_daemon_binary() -> anyhow::Result<PathBuf> {
    if let Ok(path) = std::env::var("RGB_MASTERD") {
        return Ok(PathBuf::from(path));
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("rgb-masterd"));
        }
    }
    candidates.push(PathBuf::from("target/debug/rgb-masterd"));
    candidates.push(PathBuf::from("target/release/rgb-masterd"));
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    anyhow::bail!(
        "rgb-masterd was not found next to rgb-master or under target/debug. Build with `cargo build --workspace` first."
    )
}

async fn wait_for_socket(socket: &PathBuf) -> anyhow::Result<()> {
    for _ in 0..50 {
        if UnixStream::connect(socket).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("timed out waiting for {}", socket.display())
}

fn expect_ok(response: DaemonResponse) -> anyhow::Result<serde_json::Value> {
    match response {
        DaemonResponse::Ok { data } => Ok(data),
        DaemonResponse::Error { message } => anyhow::bail!("{message}"),
    }
}

async fn send(socket: &PathBuf, request: &DaemonRequest) -> anyhow::Result<DaemonResponse> {
    let stream = UnixStream::connect(socket).await?;
    let (reader, mut writer) = stream.into_split();
    let mut encoded = serde_json::to_string(request)?;
    encoded.push('\n');
    writer.write_all(encoded.as_bytes()).await?;
    let mut reader = BufReader::new(reader).take(rgb_core::MAX_IPC_LINE_BYTES as u64 + 1);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.is_empty() {
        anyhow::bail!("daemon closed the connection");
    }
    if line.len() > rgb_core::MAX_IPC_LINE_BYTES {
        anyhow::bail!("daemon IPC response exceeds size limit");
    }
    Ok(serde_json::from_str(line.trim())?)
}
