//! Reactive G512 frame loop. Opens evdev only while echo-press or ripple is active.

use crate::evdev::{find_keyboard_events, EvdevKeyboard};
use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use rgb_core::ipc::{EvdevNodeStats, KeyboardLoopStatus};
use rgb_g512::frame::FrameWriter;
use rgb_g512::reactive::{base_from_effect, ReactiveConfig, ReactiveRenderer};
use rgb_g512::transport::{find_keyboards, HidrawTransport};
use rgb_g512::{conflict_warning, KeyAddr};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tracing::{info, warn};

const FRAME_MS: u64 = 16;

#[derive(Debug, Clone, Default)]
pub struct KeyboardSnapshot {
    pub effect: Option<Effect>,
    pub fps: f32,
    pub last_frame_ms: f32,
    pub reports_per_press: usize,
    pub status: KeyboardLoopStatus,
}

#[derive(Clone, Default)]
pub struct KeyboardHub {
    inner: Arc<Mutex<HubState>>,
}

#[derive(Default)]
struct HubState {
    desired: Option<Effect>,
    brightness: u8,
    snapshot: KeyboardSnapshot,
}

impl KeyboardHub {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HubState {
                brightness: 100,
                ..HubState::default()
            })),
        }
    }

    pub fn set_desired(&self, effect: Option<Effect>, brightness: u8) {
        let mut state = self.inner.lock().unwrap();
        state.desired = effect;
        state.brightness = brightness.max(1);
        state.snapshot.effect = state.desired.clone();
        state.snapshot.status.effect = state.desired.as_ref().map(effect_label);
    }

    pub fn snapshot(&self) -> KeyboardSnapshot {
        self.inner.lock().unwrap().snapshot.clone()
    }

    pub fn wait_until_running(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            let snapshot = self.snapshot();
            if snapshot.status.running {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(snapshot.status.last_error.unwrap_or_else(|| {
                    "reactive keyboard loop did not start".into()
                }));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn spawn(&self) {
        let hub = self.inner.clone();
        thread::Builder::new()
            .name("g512-reactive".into())
            .spawn(move || run_loop(hub))
            .expect("spawn g512 reactive thread");
    }
}

fn effect_label(effect: &Effect) -> String {
    match effect {
        Effect::EchoPress { .. } => "echo-press".into(),
        Effect::Ripple { .. } => "ripple".into(),
        other => format!("{other:?}"),
    }
}

fn run_loop(hub: Arc<Mutex<HubState>>) {
    let started = Instant::now();
    let mut session: Option<Session> = None;
    let mut frames_in_window = 0u32;
    let mut writes_in_window = 0u32;
    let mut presses_in_window = 0u32;
    let mut window_start = Instant::now();
    loop {
        let (desired, brightness) = {
            let state = hub.lock().unwrap();
            (state.desired.clone(), state.brightness)
        };
        let reactive = desired.as_ref().and_then(ReactiveConfig::from_effect);
        if reactive.is_none() {
            if let Some(stopped) = session.take() {
                rgb_g512::set_reactive_owns_hid(false);
                info!(
                    hidraw = %stopped.hidraw.display(),
                    evdev = %stopped.input_path(),
                    frames = stopped.frames,
                    writes = stopped.writes,
                    presses = stopped.presses,
                    "reactive keyboard effect stopped; closed G512 input device"
                );
                let mut state = hub.lock().unwrap();
                state.snapshot.status.running = false;
                state.snapshot.fps = 0.0;
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let config = reactive.unwrap();
        if session.is_none() {
            match Session::open(config.clone(), brightness) {
                Ok(opened) => {
                    rgb_g512::set_reactive_owns_hid(true);
                    info!(
                        hidraw = %opened.hidraw.display(),
                        evdev = %opened.input_path(),
                        "reactive keyboard effect started; opened G512 input device"
                    );
                    let mut state = hub.lock().unwrap();
                    state.snapshot.status.running = true;
                    state.snapshot.status.hidraw = Some(opened.hidraw.display().to_string());
                    state.snapshot.status.evdev = Some(opened.input_path());
                    state.snapshot.status.raw_events = opened.raw_events();
                    state.snapshot.status.evdev_nodes = opened.node_stats();
                    state.snapshot.status.last_error = opened.input_error.clone();
                    session = Some(opened);
                }
                Err(err) => {
                    warn!(error = %err, "could not start reactive keyboard session");
                    let mut state = hub.lock().unwrap();
                    state.snapshot.status.running = false;
                    state.snapshot.status.last_error = Some(err);
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            }
        }
        let Some(active) = session.as_mut() else {
            continue;
        };
        if active.config_changed(&config, brightness) {
            active.reconfigure(config, brightness);
        }
        let frame_start = Instant::now();
        let now_ms = started.elapsed().as_millis() as u64;
        match active.tick(now_ms) {
            Ok(tick) => {
                frames_in_window += 1;
                if tick.reports > 0 {
                    writes_in_window += 1;
                }
                presses_in_window += tick.presses;
            }
            Err(err) => {
                warn!(error = %err, "reactive keyboard frame failed; will rediscover devices");
                rgb_g512::set_reactive_owns_hid(false);
                let mut state = hub.lock().unwrap();
                state.snapshot.status.running = false;
                state.snapshot.status.last_error = Some(err);
                session = None;
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        }
        if window_start.elapsed() >= Duration::from_secs(1) {
            let elapsed = window_start.elapsed().as_secs_f32();
            let fps = frames_in_window as f32 / elapsed;
            let writes_per_sec = writes_in_window as f32 / elapsed;
            let last_frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
            info!(
                hidraw = %active.hidraw.display(),
                evdev = %active.input_path(),
                frames = frames_in_window,
                writes = writes_in_window,
                presses = presses_in_window,
                raw_events = active.raw_events(),
                fps,
                writes_per_sec,
                "reactive keyboard frames written"
            );
            let mut state = hub.lock().unwrap();
            state.snapshot.fps = fps;
            state.snapshot.last_frame_ms = last_frame_ms;
            state.snapshot.reports_per_press = active.last_reports;
            state.snapshot.status.running = true;
            state.snapshot.status.hidraw = Some(active.hidraw.display().to_string());
            state.snapshot.status.evdev = Some(active.input_path());
            state.snapshot.status.raw_events = active.raw_events();
            state.snapshot.status.evdev_nodes = active.node_stats();
            state.snapshot.status.fps = fps;
            state.snapshot.status.frames = active.frames;
            state.snapshot.status.writes = active.writes;
            state.snapshot.status.presses = active.presses;
            state.snapshot.status.frames_last_second = frames_in_window;
            state.snapshot.status.writes_last_second = writes_in_window;
            state.snapshot.status.presses_last_second = presses_in_window;
            state.snapshot.status.last_error = active.input_error.clone();
            frames_in_window = 0;
            writes_in_window = 0;
            presses_in_window = 0;
            window_start = Instant::now();
        }
        let spent = frame_start.elapsed();
        if spent < Duration::from_millis(FRAME_MS) {
            thread::sleep(Duration::from_millis(FRAME_MS) - spent);
        }
    }
}

struct TickResult {
    reports: usize,
    presses: u32,
}

struct Session {
    writer: FrameWriter<HidrawTransport>,
    inputs: Vec<EvdevKeyboard>,
    input_error: Option<String>,
    renderer: ReactiveRenderer,
    config: ReactiveConfig,
    brightness: u8,
    last_reports: usize,
    hidraw: std::path::PathBuf,
    frames: u64,
    writes: u64,
    presses: u64,
}

impl Session {
    fn open(config: ReactiveConfig, brightness: u8) -> Result<Self, String> {
        let keyboards = find_keyboards().map_err(|e| e.to_string())?;
        let first = keyboards
            .into_iter()
            .next()
            .ok_or_else(|| "G512/G513 LED interface not found".to_string())?;
        if let Some(warning) = conflict_warning(&first.hidraw) {
            warn!("{warning}");
        }
        info!(path = %first.hidraw.display(), "opening G512 LED hidraw node");
        let transport = HidrawTransport::open(&first.hidraw).map_err(|e| e.to_string())?;
        let mut writer = FrameWriter::new(transport);
        let scaled = scale_config(&config, brightness);
        let renderer = ReactiveRenderer::new(scaled.clone(), 1);
        let base = renderer.render(0);
        let reports = writer
            .apply_base(&base, scaled.fill)
            .map_err(|e| e.to_string())?;
        info!(
            path = %first.hidraw.display(),
            reports,
            "exited onboard keyboard effect and wrote reactive base layer"
        );
        let (inputs, input_error) = open_inputs();
        for dev in &inputs {
            info!(path = %dev.path().display(), "opened G512 evdev node");
        }
        if inputs.is_empty() {
            warn!(
                error = input_error.as_deref().unwrap_or("G512 evdev node not found"),
                "G512 evdev node not found"
            );
        }
        Ok(Self {
            writer,
            inputs,
            input_error,
            renderer,
            config,
            brightness,
            last_reports: reports,
            hidraw: first.hidraw,
            frames: 1,
            writes: 1,
            presses: 0,
        })
    }

    fn config_changed(&self, config: &ReactiveConfig, brightness: u8) -> bool {
        self.brightness != brightness
            || self.config.kind != config.kind
            || self.config.duration_ms != config.duration_ms
            || self.config.press_color != config.press_color
            || self.config.random_color != config.random_color
            || self.config.fill != config.fill
            || self.config.colors != config.colors
    }

    fn reconfigure(&mut self, config: ReactiveConfig, brightness: u8) {
        self.config = config;
        self.brightness = brightness;
        let scaled = scale_config(&self.config, brightness);
        self.renderer.set_config(scaled.clone());
        let base = self.renderer.render(0);
        let _ = self.writer.apply_base(&base, scaled.fill);
    }

    fn input_path(&self) -> String {
        if self.inputs.is_empty() {
            return "none".into();
        }
        self.inputs
            .iter()
            .map(|dev| dev.path().display().to_string())
            .collect::<Vec<_>>()
            .join(",")
    }

    fn raw_events(&self) -> u64 {
        self.inputs.iter().map(EvdevKeyboard::raw_events).sum()
    }

    fn node_stats(&self) -> Vec<EvdevNodeStats> {
        self.inputs
            .iter()
            .map(|dev| EvdevNodeStats {
                path: dev.path().display().to_string(),
                raw_events: dev.raw_events(),
            })
            .collect()
    }

    fn tick(&mut self, now_ms: u64) -> Result<TickResult, String> {
        if self.inputs.is_empty() {
            let (inputs, error) = open_inputs();
            for dev in &inputs {
                info!(path = %dev.path().display(), "opened G512 evdev node");
            }
            self.inputs = inputs;
            self.input_error = error;
        }
        let mut presses = 0u32;
        let mut failed = Vec::new();
        for input in &mut self.inputs {
            match input.poll_presses() {
                Ok(found) => {
                    presses += found.presses.len() as u32;
                    for addr in found.presses {
                        self.renderer.press(addr, now_ms);
                    }
                }
                Err(err) => {
                    warn!(error = %err, path = %input.path().display(), "G512 evdev read failed");
                    failed.push(input.path().display().to_string());
                    self.input_error = Some(err.to_string());
                }
            }
        }
        if !failed.is_empty() {
            self.inputs
                .retain(|input| !failed.iter().any(|path| input.path() == Path::new(path)));
        }
        self.presses += u64::from(presses);
        self.renderer.prune(now_ms);
        let frame = self.renderer.render(now_ms);
        let reports = self
            .writer
            .push_frame(&frame, None)
            .map_err(|e| e.to_string())?;
        self.frames += 1;
        if reports > 0 {
            self.writes += 1;
            self.last_reports = reports;
        }
        Ok(TickResult { reports, presses })
    }
}

fn open_inputs() -> (Vec<EvdevKeyboard>, Option<String>) {
    match find_keyboard_events() {
        Ok(nodes) if nodes.is_empty() => (Vec::new(), Some("G512 evdev node not found".into())),
        Ok(nodes) => {
            let mut opened = Vec::new();
            let mut errors = Vec::new();
            for node in nodes {
                match EvdevKeyboard::open(&node.path) {
                    Ok(dev) => opened.push(dev),
                    Err(err) => errors.push(format!(
                        "cannot read G512 input node {} (install udev uaccess rule): {err}",
                        node.path.display()
                    )),
                }
            }
            let error = if opened.is_empty() {
                Some(errors.join("; "))
            } else if errors.is_empty() {
                None
            } else {
                Some(errors.join("; "))
            };
            (opened, error)
        }
        Err(err) => (Vec::new(), Some(err.to_string())),
    }
}

fn scale_config(config: &ReactiveConfig, brightness: u8) -> ReactiveConfig {
    let mut scaled = config.clone();
    scaled.fill = scale(scaled.fill, brightness);
    scaled.press_color = scale(scaled.press_color, brightness);
    for color in scaled.colors.values_mut() {
        *color = scale(*color, brightness);
    }
    scaled
}

fn scale(color: Rgb, percent: u8) -> Rgb {
    rgb_core::ipc::scale_color(color, percent)
}

/// Used by tests that drive the renderer without hardware.
#[allow(dead_code)]
pub fn preview_frame(
    effect: &Effect,
    presses: &[(KeyAddr, u64)],
    now_ms: u64,
) -> Option<BTreeMap<KeyAddr, Rgb>> {
    let config = ReactiveConfig::from_effect(effect)?;
    let mut renderer = ReactiveRenderer::new(config, 1);
    for (addr, at) in presses {
        renderer.press(*addr, *at);
    }
    Some(renderer.render(now_ms))
}

#[allow(dead_code)]
fn _keep_base(effect: &Effect) {
    let _ = base_from_effect(effect);
}
