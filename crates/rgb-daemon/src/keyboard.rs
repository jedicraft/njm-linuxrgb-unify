//! Reactive G512 frame loop. Opens evdev only while echo-press or ripple is active.

use crate::evdev::{find_keyboard_event, EvdevKeyboard};
use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use rgb_g512::frame::FrameWriter;
use rgb_g512::reactive::{base_from_effect, ReactiveConfig, ReactiveRenderer};
use rgb_g512::transport::{find_keyboards, HidrawTransport};
use rgb_g512::{conflict_warning, KeyAddr};
use std::collections::BTreeMap;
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
    }

    pub fn snapshot(&self) -> KeyboardSnapshot {
        self.inner.lock().unwrap().snapshot.clone()
    }

    pub fn spawn(&self) {
        let hub = self.inner.clone();
        thread::Builder::new()
            .name("g512-reactive".into())
            .spawn(move || run_loop(hub))
            .expect("spawn g512 reactive thread");
    }
}

fn run_loop(hub: Arc<Mutex<HubState>>) {
    let started = Instant::now();
    let mut session: Option<Session> = None;
    let mut frames_in_window = 0u32;
    let mut window_start = Instant::now();
    loop {
        let (desired, brightness) = {
            let state = hub.lock().unwrap();
            (state.desired.clone(), state.brightness)
        };
        let reactive = desired.as_ref().and_then(ReactiveConfig::from_effect);
        if reactive.is_none() {
            if session.take().is_some() {
                rgb_g512::set_reactive_owns_hid(false);
                info!("reactive keyboard effect stopped; closed G512 input device");
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let config = reactive.unwrap();
        if session.is_none() {
            match Session::open(config.clone(), brightness) {
                Ok(opened) => {
                    rgb_g512::set_reactive_owns_hid(true);
                    info!("reactive keyboard effect started; opened G512 input device");
                    session = Some(opened);
                }
                Err(err) => {
                    warn!(error = %err, "could not start reactive keyboard session");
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
        if let Err(err) = active.tick(now_ms) {
            warn!(error = %err, "reactive keyboard frame failed; will rediscover devices");
            rgb_g512::set_reactive_owns_hid(false);
            session = None;
            thread::sleep(Duration::from_millis(200));
            continue;
        }
        frames_in_window += 1;
        if window_start.elapsed() >= Duration::from_secs(1) {
            let fps = frames_in_window as f32 / window_start.elapsed().as_secs_f32();
            let last_frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
            let mut state = hub.lock().unwrap();
            state.snapshot.fps = fps;
            state.snapshot.last_frame_ms = last_frame_ms;
            state.snapshot.reports_per_press = active.last_reports;
            frames_in_window = 0;
            window_start = Instant::now();
        }
        let spent = frame_start.elapsed();
        if spent < Duration::from_millis(FRAME_MS) {
            thread::sleep(Duration::from_millis(FRAME_MS) - spent);
        }
    }
}

struct Session {
    writer: FrameWriter<HidrawTransport>,
    input: Option<EvdevKeyboard>,
    renderer: ReactiveRenderer,
    config: ReactiveConfig,
    brightness: u8,
    last_reports: usize,
    hidraw: std::path::PathBuf,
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
        let transport = HidrawTransport::open(&first.hidraw).map_err(|e| e.to_string())?;
        let mut writer = FrameWriter::new(transport);
        let scaled = scale_config(&config, brightness);
        let renderer = ReactiveRenderer::new(scaled.clone(), 1);
        let base = renderer.render(0);
        writer
            .apply_base(&base, scaled.fill)
            .map_err(|e| e.to_string())?;
        let input = open_input()?;
        Ok(Self {
            writer,
            input,
            renderer,
            config,
            brightness,
            last_reports: 0,
            hidraw: first.hidraw,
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

    fn tick(&mut self, now_ms: u64) -> Result<(), String> {
        if self.input.is_none() {
            self.input = open_input()?;
        }
        if let Some(input) = self.input.as_mut() {
            match input.poll_presses() {
                Ok(presses) => {
                    for addr in presses {
                        self.renderer.press(addr, now_ms);
                    }
                }
                Err(_) => {
                    self.input = None;
                }
            }
        }
        self.renderer.prune(now_ms);
        let frame = self.renderer.render(now_ms);
        let reports = self
            .writer
            .push_frame(&frame, None)
            .map_err(|e| e.to_string())?;
        if reports > 0 {
            self.last_reports = reports;
        }
        let _ = &self.hidraw;
        Ok(())
    }
}

fn open_input() -> Result<Option<EvdevKeyboard>, String> {
    match find_keyboard_event() {
        Ok(Some(node)) => match EvdevKeyboard::open(&node.path) {
            Ok(dev) => Ok(Some(dev)),
            Err(err) => Err(format!(
                "cannot read G512 input node (install udev uaccess rule): {err}"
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
