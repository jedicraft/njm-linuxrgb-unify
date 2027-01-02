use crate::coolercontrol::FakeCoolerControl;
use crate::hidraw::FakeHidraw;
use crate::hwmon::FakeHwmon;
use crate::lianli::{config_with_empty_lcd, default_config, FakeLianLi};
use crate::openrgb::FakeOpenRgb;
use crate::recorder::Recorder;
use rgb_core::ipc::{DaemonRequest, DaemonResponse};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub struct World {
    pub dir: TempDir,
    pub recorder: Recorder,
    pub lianli: FakeLianLi,
    pub openrgb: FakeOpenRgb,
    pub cooler: FakeCoolerControl,
    pub hidraw: FakeHidraw,
    pub hwmon: FakeHwmon,
    pub socket: PathBuf,
    pub media_dir: PathBuf,
    pub baseline_config: Value,
    pub preserve_unrelated: bool,
    pub expect_extra_lcd: bool,
    pub expect_clean_lcd: bool,
    daemon: Option<Child>,
    daemon_log: PathBuf,
}

pub struct WorldOptions {
    pub extra_lcd: bool,
    pub collapse_lcds: bool,
    pub start_services: bool,
    pub apply_on_boot: bool,
    pub transcode: Duration,
}

impl Default for WorldOptions {
    fn default() -> Self {
        Self {
            extra_lcd: false,
            collapse_lcds: false,
            start_services: true,
            apply_on_boot: false,
            transcode: Duration::from_millis(700),
        }
    }
}

impl World {
    pub fn boot() -> Self {
        Self::boot_with(WorldOptions::default())
    }

    pub fn boot_with(options: WorldOptions) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Recorder::new();
        let media_dir = dir.path().join("lcd-media");
        fs::create_dir_all(&media_dir).unwrap();
        fs::write(media_dir.join("loop.mp4"), b"video-bytes").unwrap();
        let baseline = if options.extra_lcd {
            config_with_empty_lcd()
        } else {
            default_config()
        };
        let mut lianli = FakeLianLi::start_with(
            dir.path(),
            recorder.clone(),
            baseline.clone(),
            options.transcode,
        );
        lianli.set_collapse_empty_lcds(options.collapse_lcds);
        if !options.start_services {
            lianli.disconnect();
        }
        let openrgb = FakeOpenRgb::start(recorder.clone());
        let cooler = FakeCoolerControl::start(recorder.clone());
        let hidraw = FakeHidraw::create(dir.path());
        let hwmon = FakeHwmon::create(dir.path());
        let socket = dir.path().join("rgb-master.sock");
        let profiles = dir.path().join("profiles");
        fs::create_dir_all(&profiles).unwrap();
        fs::write(
            profiles.join("default.toml"),
            "name = \"default\"\ndescription = \"harness\"\n",
        )
        .unwrap();
        let config = dir.path().join("config.toml");
        fs::write(
            &config,
            format!(
                "socket_path = \"{}\"\nprofile_dir = \"{}\"\nopenrgb_host = \"127.0.0.1\"\nopenrgb_port = {}\nmanage_openrgb = false\nlianli_socket = \"{}\"\nlianli_config = \"{}\"\nstartup_retry_secs = 2\n",
                socket.display(),
                profiles.display(),
                openrgb.port(),
                lianli.socket().display(),
                lianli.config_path().display()
            ),
        )
        .unwrap();
        let daemon_log = dir.path().join("rgb-masterd.log");
        let mut world = Self {
            dir,
            recorder,
            lianli,
            openrgb,
            cooler,
            hidraw,
            hwmon,
            socket,
            media_dir,
            baseline_config: baseline,
            preserve_unrelated: true,
            expect_extra_lcd: options.extra_lcd,
            expect_clean_lcd: true,
            daemon: None,
            daemon_log,
        };
        world.spawn_daemon(&config, options.apply_on_boot);
        world.wait_for_socket();
        world
    }

    fn spawn_daemon(&mut self, config: &Path, apply: bool) {
        let log = fs::File::create(&self.daemon_log).unwrap();
        let mut command = Command::new(daemon_bin());
        command
            .arg("--config")
            .arg(config)
            .arg("--socket")
            .arg(&self.socket)
            .arg("--profile-dir")
            .arg(self.dir.path().join("profiles"))
            .arg("--no-openrgb-launch")
            .env("RGB_MASTER_HIDRAW_CLASS", &self.hidraw.class)
            .env("RGB_MASTER_DEV_ROOT", &self.hidraw.dev_root)
            .env("RGB_MASTER_LIANLI_MEDIA_DIR", &self.media_dir)
            .env(
                "RGB_MASTER_LIANLI_MEDIA_LEGACY_DIR",
                self.dir.path().join("legacy-media"),
            )
            .env("RGB_MASTER_CONFIG_DIR", self.dir.path().join("rgb-config"))
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log));
        if !apply {
            command.arg("--no-apply");
        }
        self.daemon = Some(command.spawn().expect("spawn rgb-masterd"));
    }

    pub fn wait_for_socket(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if UnixStream::connect(&self.socket).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
        panic!(
            "rgb-masterd socket did not appear. log:\n{}",
            fs::read_to_string(&self.daemon_log).unwrap_or_default()
        );
    }

    pub fn request(&self, request: &DaemonRequest) -> DaemonResponse {
        self.request_timeout(request, Duration::from_secs(25))
    }

    pub fn request_timeout(&self, request: &DaemonRequest, timeout: Duration) -> DaemonResponse {
        let mut stream = UnixStream::connect(&self.socket).expect("connect rgb-masterd");
        stream.set_read_timeout(Some(timeout)).unwrap();
        let mut encoded = serde_json::to_string(request).unwrap();
        encoded.push('\n');
        stream.write_all(encoded.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap_or(DaemonResponse::Error {
            message: format!("bad daemon response: {line}"),
        })
    }

    pub fn request_ok(&self, request: &DaemonRequest) -> Value {
        match self.request(request) {
            DaemonResponse::Ok { data } => data,
            DaemonResponse::Error { message } => panic!("daemon error: {message}"),
        }
    }

    pub fn write_aio(&self, patch: Value) -> DaemonResponse {
        self.request(&DaemonRequest::LianliAioWrite { patch })
    }

    pub fn media_file(&self, name: &str) -> PathBuf {
        let path = self.media_dir.join(name);
        fs::write(&path, b"clip").unwrap();
        path
    }

    pub fn wait_media_idle(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            if !self.lianli.media_busy() {
                return;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn daemon_log(&self) -> String {
        fs::read_to_string(&self.daemon_log).unwrap_or_default()
    }

    pub fn daemon_exit_status(&self) -> Option<String> {
        let child = self.daemon.as_ref()?;
        // try_wait needs mut; probe via /proc instead.
        let pid = child.id();
        if Path::new(&format!("/proc/{pid}")).exists() {
            None
        } else {
            Some("process disappeared".into())
        }
    }

    pub fn stop_daemon(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.stop_daemon();
    }
}

pub fn daemon_bin() -> PathBuf {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_rgb-masterd") {
        return PathBuf::from(path);
    }
    workspace_bin("rgb-masterd")
}

pub fn cli_bin() -> PathBuf {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_rgb-master") {
        return PathBuf::from(path);
    }
    workspace_bin("rgb-master")
}

fn workspace_bin(name: &str) -> PathBuf {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    dir.pop();
    dir.pop();
    let candidate = dir.join("target/debug").join(name);
    if !candidate.is_file() {
        let status = Command::new("cargo")
            .args(["build", "-p", "rgb-daemon", "-p", "rgb-cli", "--quiet"])
            .status()
            .expect("build workspace bins");
        assert!(status.success(), "failed to build {name}");
    }
    candidate
}

pub fn aio_snapshot(world: &World) -> Value {
    world.request_ok(&DaemonRequest::LianliAio)
}

pub fn device_id_from(snapshot: &Value) -> String {
    snapshot
        .get("device_id")
        .and_then(|v| v.as_str())
        .unwrap_or(crate::lianli::DEVICE_ID)
        .to_string()
}

pub fn patch(device_id: &str, extra: Value) -> Value {
    let mut patch = json!({ "device_id": device_id });
    if let (Some(dst), Some(src)) = (patch.as_object_mut(), extra.as_object()) {
        for (key, value) in src {
            dst.insert(key.clone(), value.clone());
        }
    }
    patch
}
