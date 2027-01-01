//! Reactive G512 frame loop. Opens evdev only while echo-press or ripple is active.

use crate::evdev::{find_keyboard_event, EvdevKeyboard};
use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use rgb_core::ipc::KeyboardLoopStatus;
use rgb_g512::frame::{FrameWriter, WritePacer, MAX_REACTIVE_WRITES_PER_SEC};
use rgb_g512::reactive::{base_from_effect, ReactiveConfig, ReactiveRenderer};
use rgb_g512::transport::{find_keyboards, HidrawTransport};
use rgb_g512::{conflict_warning, KeyAddr};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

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
                    state.snapshot.status.evdev = opened
                        .input
                        .as_ref()
                        .map(|dev| dev.path().display().to_string());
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
            debug!(
                hidraw = %active.hidraw.display(),
                evdev = %active.input_path(),
                frames = frames_in_window,
                writes = writes_in_window,
                presses = presses_in_window,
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
            state.snapshot.status.evdev = active
                .input
                .as_ref()
                .map(|dev| dev.path().display().to_string());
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
    input: Option<EvdevKeyboard>,
    input_error: Option<String>,
    renderer: ReactiveRenderer,
    config: ReactiveConfig,
    brightness: u8,
    last_reports: usize,
    hidraw: std::path::PathBuf,
    frames: u64,
    writes: u64,
    presses: u64,
    pacer: WritePacer,
    pending: Option<BTreeMap<KeyAddr, Rgb>>,
    last_sent: BTreeMap<KeyAddr, Rgb>,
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
        let last_sent = base;
        info!(
            path = %first.hidraw.display(),
            reports,
            "exited onboard keyboard effect and wrote reactive base layer"
        );
        let (input, input_error) = match open_input() {
            Ok(Some(dev)) => {
                info!(path = %dev.path().display(), "opened G512 evdev node");
                (Some(dev), None)
            }
            Ok(None) => {
                warn!("G512 evdev node not found");
                (None, Some("G512 evdev node not found".into()))
            }
            Err(err) => {
                warn!(error = %err, "could not open G512 evdev node");
                (None, Some(err))
            }
        };
        Ok(Self {
            writer,
            input,
            input_error,
            renderer,
            config,
            brightness,
            last_reports: reports,
            hidraw: first.hidraw,
            frames: 1,
            writes: 1,
            presses: 0,
            pacer: WritePacer::new(MAX_REACTIVE_WRITES_PER_SEC),
            pending: None,
            last_sent,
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
        self.last_sent = base;
        self.pending = None;
        self.pacer = WritePacer::new(MAX_REACTIVE_WRITES_PER_SEC);
    }

    fn input_path(&self) -> String {
        self.input
            .as_ref()
            .map(|dev| dev.path().display().to_string())
            .unwrap_or_else(|| "none".into())
    }

    fn tick(&mut self, now_ms: u64) -> Result<TickResult, String> {
        if self.input.is_none() {
            match open_input() {
                Ok(Some(dev)) => {
                    info!(path = %dev.path().display(), "opened G512 evdev node");
                    self.input = Some(dev);
                    self.input_error = None;
                }
                Ok(None) => {
                    self.input_error = Some("G512 evdev node not found".into());
                }
                Err(err) => {
                    self.input_error = Some(err);
                }
            }
        }
        let mut presses = 0u32;
        if let Some(input) = self.input.as_mut() {
            match input.poll_presses() {
                Ok(found) => {
                    presses = found.len() as u32;
                    for addr in found {
                        self.renderer.press(addr, now_ms);
                    }
                }
                Err(err) => {
                    warn!(error = %err, path = %input.path().display(), "G512 evdev read failed");
                    self.input = None;
                    self.input_error = Some(err.to_string());
                }
            }
        }
        self.presses += u64::from(presses);
        self.renderer.prune(now_ms);
        let frame = self.renderer.render(now_ms);
        if frame != self.last_sent {
            self.pending = Some(frame);
            self.pacer.note_change();
        }
        self.frames += 1;
        let mut reports = 0;
        if self.pacer.take_ready(Instant::now()) {
            if let Some(pending) = self.pending.take() {
                reports = self
                    .writer
                    .push_frame(&pending, None)
                    .map_err(|e| e.to_string())?;
                self.last_sent = pending;
                if reports > 0 {
                    self.writes += 1;
                    self.last_reports = reports;
                }
            }
        }
        Ok(TickResult { reports, presses })
    }
}

fn open_input() -> Result<Option<EvdevKeyboard>, String> {
    match find_keyboard_event() {
        Ok(Some(node)) => match EvdevKeyboard::open(&node.path) {
            Ok(dev) => Ok(Some(dev)),
            Err(err) => Err(format!(
                "cannot read G512 input node {} (install udev uaccess rule): {err}",
                node.path.display()
            )),
        },
        Ok(None) => Ok(None),
        Err(err) => Err(err.to_string()),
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
