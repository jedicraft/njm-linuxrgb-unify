use crate::icon::argb_icon;
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use ksni::TrayMethods;
use rgb_ui::Client;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct TrayFlags {
    pub open_window: AtomicBool,
    activation_token: Mutex<Option<String>>,
    pub open_cooling: AtomicBool,
}

impl TrayFlags {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            open_window: AtomicBool::new(false),
            activation_token: Mutex::new(None),
            open_cooling: AtomicBool::new(false),
        })
    }

    pub fn request_open(&self) {
        self.request_open_with_token(tray_activation_token(), false);
    }

    pub fn request_open_cooling(&self) {
        self.request_open_with_token(tray_activation_token(), true);
    }

    pub fn request_open_with_token(&self, token: Option<String>, cooling: bool) {
        *self.activation_token.lock().unwrap() = token;
        self.open_cooling.store(cooling, Ordering::SeqCst);
        self.open_window.store(true, Ordering::SeqCst);
    }

    pub fn take_token(&self) -> Option<String> {
        self.activation_token.lock().unwrap().take()
    }
}

fn tray_activation_token() -> Option<String> {
    ksni::current_xdg_activation_token().or_else(|| {
        std::thread::sleep(std::time::Duration::from_millis(1));
        ksni::current_xdg_activation_token()
    })
}

pub struct MasterTray {
    pub client: Client,
    pub flags: Arc<TrayFlags>,
    pub profiles: Vec<String>,
    pub brightness: u8,
    pub lighting_on: bool,
    pub daemon_up: bool,
}

pub fn stop_lighting_service() {
    let _ = Command::new("systemctl")
        .args(["--user", "stop", "rgb-master.service"])
        .status();
}

impl ksni::Tray for MasterTray {
    fn id(&self) -> String {
        "rgb-master".into()
    }

    fn title(&self) -> String {
        if self.daemon_up {
            "rgb-master".into()
        } else {
            "rgb-master (lighting service unreachable)".into()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![argb_icon()]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.flags.request_open();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();
        if !self.daemon_up {
            items.push(
                StandardItem {
                    label: "Lighting service unreachable".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
            items.push(MenuItem::Separator);
        }
        let profile_items = if self.profiles.is_empty() {
            vec![StandardItem {
                label: "(no profiles)".into(),
                enabled: false,
                ..Default::default()
            }
            .into()]
        } else {
            self.profiles
                .iter()
                .map(|name| {
                    let profile = name.clone();
                    StandardItem {
                        label: name.clone(),
                        activate: Box::new(move |this: &mut Self| {
                            let _ = this.client.apply(&profile);
                        }),
                        enabled: self.daemon_up,
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        };
        items.push(
            SubMenu {
                label: "Profiles".into(),
                submenu: profile_items,
                enabled: self.daemon_up,
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: if self.lighting_on {
                    "All off".into()
                } else {
                    "All on".into()
                },
                enabled: self.daemon_up,
                activate: Box::new(|this: &mut Self| {
                    if this.lighting_on {
                        let _ = this.client.all_off();
                        this.lighting_on = false;
                    } else {
                        let _ = this.client.all_on();
                        this.lighting_on = true;
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            SubMenu {
                label: format!("Brightness ({}%)", self.brightness),
                enabled: self.daemon_up,
                submenu: [25u8, 50, 75, 100]
                    .into_iter()
                    .map(|percent| {
                        StandardItem {
                            label: format!("{percent}%"),
                            activate: Box::new(move |this: &mut Self| {
                                let _ = this.client.brightness(percent);
                                this.brightness = percent;
                            }),
                            ..Default::default()
                        }
                        .into()
                    })
                    .collect(),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Open window".into(),
                activate: Box::new(|this: &mut Self| {
                    this.flags.request_open();
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Open Fans".into(),
                activate: Box::new(|this: &mut Self| {
                    this.flags.request_open_cooling();
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Stop lighting service".into(),
                activate: Box::new(|_this: &mut Self| {
                    stop_lighting_service();
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub type TraySnapshot = (Vec<String>, u8, bool, bool);

pub fn spawn_tray(client: Client, flags: Arc<TrayFlags>, snapshot: Arc<Mutex<TraySnapshot>>) {
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(err) => {
                eprintln!("tray runtime failed: {err}");
                return;
            }
        };
        runtime.block_on(async move {
            let mut delay = std::time::Duration::from_millis(500);
            let handle = loop {
                let (profiles, brightness, lighting_on, daemon_up) =
                    snapshot.lock().unwrap().clone();
                let tray = MasterTray {
                    client: client.clone(),
                    flags: flags.clone(),
                    profiles,
                    brightness,
                    lighting_on,
                    daemon_up,
                };
                match tray.spawn().await {
                    Ok(handle) => break handle,
                    Err(err) => {
                        eprintln!("tray unavailable: {err}; retrying");
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(std::time::Duration::from_secs(15));
                    }
                }
            };
            loop {
                match client.state() {
                    Ok(state) => {
                        {
                            let mut slot = snapshot.lock().unwrap();
                            *slot = (
                                state.profiles.clone(),
                                state.brightness,
                                state.lighting_on,
                                true,
                            );
                        }
                        handle
                            .update(|tray: &mut MasterTray| {
                                tray.profiles = state.profiles;
                                tray.brightness = state.brightness;
                                tray.lighting_on = state.lighting_on;
                                tray.daemon_up = true;
                            })
                            .await;
                    }
                    Err(_) => {
                        {
                            let mut slot = snapshot.lock().unwrap();
                            slot.3 = false;
                        }
                        handle
                            .update(|tray: &mut MasterTray| {
                                tray.daemon_up = false;
                            })
                            .await;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        });
    });
}
