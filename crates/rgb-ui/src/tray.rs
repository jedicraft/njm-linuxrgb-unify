use crate::icon::argb_icon;
use eframe::egui;
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use ksni::TrayMethods;
use rgb_ui::Client;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct TrayFlags {
    pub open_window: AtomicBool,
    pub quit: AtomicBool,
    ctx: Mutex<Option<egui::Context>>,
}

impl TrayFlags {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            open_window: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            ctx: Mutex::new(None),
        })
    }

    pub fn attach_ctx(&self, ctx: &egui::Context) {
        *self.ctx.lock().unwrap() = Some(ctx.clone());
    }

    fn wake(&self) {
        if let Some(ctx) = self.ctx.lock().unwrap().as_ref() {
            ctx.request_repaint();
        }
    }

    pub fn request_open(&self) {
        self.open_window.store(true, Ordering::SeqCst);
        self.wake();
    }

    pub fn request_quit(&self) {
        self.quit.store(true, Ordering::SeqCst);
        self.wake();
    }
}

pub struct MasterTray {
    pub client: Client,
    pub flags: Arc<TrayFlags>,
    pub profiles: Vec<String>,
    pub brightness: u8,
    pub lighting_on: bool,
}

impl ksni::Tray for MasterTray {
    fn id(&self) -> String {
        "rgb-master".into()
    }

    fn title(&self) -> String {
        "rgb-master".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![argb_icon()]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.flags.request_open();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();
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
                label: "Quit UI".into(),
                activate: Box::new(|this: &mut Self| {
                    this.flags.request_quit();
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub fn spawn_tray(
    client: Client,
    flags: Arc<TrayFlags>,
    snapshot: Arc<Mutex<(Vec<String>, u8, bool)>>,
) {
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
            let (profiles, brightness, lighting_on) = snapshot.lock().unwrap().clone();
            let tray = MasterTray {
                client: client.clone(),
                flags: flags.clone(),
                profiles,
                brightness,
                lighting_on,
            };
            let handle = match tray.spawn().await {
                Ok(handle) => handle,
                Err(err) => {
                    eprintln!("tray unavailable: {err}");
                    return;
                }
            };
            loop {
                if flags.quit.load(Ordering::SeqCst) {
                    let _ = handle.shutdown().await;
                    break;
                }
                if let Ok(state) = client.state() {
                    {
                        let mut slot = snapshot.lock().unwrap();
                        *slot = (state.profiles.clone(), state.brightness, state.lighting_on);
                    }
                    handle
                        .update(|tray: &mut MasterTray| {
                            tray.profiles = state.profiles;
                            tray.brightness = state.brightness;
                            tray.lighting_on = state.lighting_on;
                        })
                        .await;
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        });
    });
}
