use crate::client::CoolerControlClient;
use crate::config::CoolingConfig;
use crate::error::{CoolerControlError, Result};
use crate::protocol::{
    rgb_master_profile_name, ChannelSetting, DeviceDto, Profile, StatusResponse, TempSource,
    UNMANAGED_PROFILE_UID,
};
use crate::token_store::{self, TokenSource};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPhase {
    Unavailable { reason: String },
    NeedsPassword { reason: String },
    Ready,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelLive {
    pub device_uid: String,
    pub device_name: String,
    pub channel: String,
    pub label: String,
    pub rpm: Option<u32>,
    pub duty: Option<f64>,
    pub controllable: bool,
    pub min_duty: u8,
    pub max_duty: u8,
    pub setting: Option<ChannelSetting>,
    pub owned_profile: Option<Profile>,
    #[serde(default)]
    pub pump: bool,
    /// Firmware owns this header; leave it on Automatic (BIOS).
    #[serde(default)]
    pub locked_automatic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempLive {
    pub device_uid: String,
    pub device_name: String,
    pub name: String,
    pub label: String,
    pub temp: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CoolingSnapshot {
    pub channels: Vec<ChannelLive>,
    pub temps: Vec<TempLive>,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone)]
pub enum ChannelMode {
    Bios,
    Fixed {
        duty: u8,
    },
    Curve {
        temp_source: TempSource,
        points: Vec<(f64, u8)>,
    },
}

pub struct CoolingSession {
    client: CoolerControlClient,
    config: CoolingConfig,
    phase: SessionPhase,
    token_source: Option<TokenSource>,
}

impl CoolingSession {
    pub fn from_config(config: CoolingConfig) -> Self {
        let client = CoolerControlClient::new(config.host.clone(), config.port);
        Self {
            client,
            config,
            phase: SessionPhase::Unavailable {
                reason: "CoolerControl has not been probed yet".into(),
            },
            token_source: None,
        }
    }

    pub fn load() -> Self {
        let config = CoolingConfig::load().unwrap_or_default();
        Self::from_config(config)
    }

    pub fn config(&self) -> &CoolingConfig {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut CoolingConfig {
        &mut self.config
    }

    pub fn phase(&self) -> &SessionPhase {
        &self.phase
    }

    pub fn client(&self) -> &CoolerControlClient {
        &self.client
    }

    pub fn probe(&mut self) -> SessionPhase {
        match self.client.detect() {
            Ok(handshake) if handshake.safe_mode => {
                self.phase = SessionPhase::Unavailable {
                    reason: "CoolerControl is in safe mode. Repair its configuration and restart coolercontrold. Lighting is unaffected.".into(),
                };
            }
            Ok(_) => match token_store::load_token() {
                Ok(Some((token, source))) => {
                    self.client.set_token(token);
                    self.token_source = Some(source);
                    match self.client.devices() {
                        Ok(_) => self.phase = SessionPhase::Ready,
                        Err(err) if err.is_unauthorized() => {
                            let _ = token_store::clear_token();
                            self.client.clear_auth();
                            self.phase = SessionPhase::NeedsPassword {
                                reason: "The stored CoolerControl token was rejected. Enter the CoolerControl password to mint a new rgb-master token.".into(),
                            };
                        }
                        Err(err) => {
                            self.phase = SessionPhase::Unavailable {
                                reason: format!("{err}. Lighting is unaffected."),
                            };
                        }
                    }
                }
                Ok(None) => {
                    self.phase = SessionPhase::NeedsPassword {
                        reason: format!(
                            "Enter the CoolerControl password. This is the same password used in the CoolerControl web UI at http://{}:{}. The password is not stored.",
                            self.config.host, self.config.port
                        ),
                    };
                }
                Err(err) => {
                    self.phase = SessionPhase::NeedsPassword {
                        reason: format!("Could not read the stored CoolerControl token ({err}). Enter the CoolerControl password."),
                    };
                }
            },
            Err(err) => {
                self.phase = SessionPhase::Unavailable {
                    reason: format!(
                        "CoolerControl is not installed or not running on {}:{} ({err}). Lighting keeps working.",
                        self.config.host, self.config.port
                    ),
                };
            }
        }
        self.phase.clone()
    }

    pub fn login_and_mint(&mut self, password: &str) -> Result<()> {
        self.client.detect()?;
        self.client.login(password)?;
        self.client.verify_session()?;
        let created = self.client.create_write_token()?;
        if created.token.trim().is_empty() {
            return Err(CoolerControlError::msg(
                "CoolerControl created a token without returning the secret",
            ));
        }
        let source = token_store::store_token(created.token.trim())?;
        self.client.set_token(created.token);
        self.token_source = Some(source);
        self.phase = SessionPhase::Ready;
        Ok(())
    }

    pub fn snapshot(&mut self) -> Result<CoolingSnapshot> {
        match self.collect_snapshot() {
            Ok(snapshot) => {
                self.phase = SessionPhase::Ready;
                Ok(snapshot)
            }
            Err(err) if err.is_unauthorized() => {
                let _ = token_store::clear_token();
                self.client.clear_auth();
                self.phase = SessionPhase::NeedsPassword {
                    reason: "The CoolerControl token expired or was revoked. Enter the CoolerControl password to mint a new rgb-master token.".into(),
                };
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    pub fn apply_mode(&mut self, device_uid: &str, channel: &str, mode: ChannelMode) -> Result<()> {
        match mode {
            ChannelMode::Bios => {
                if self.client.reset_channel(device_uid, channel).is_err() {
                    self.client
                        .set_profile(device_uid, channel, UNMANAGED_PROFILE_UID)?;
                }
            }
            ChannelMode::Fixed { duty } => {
                self.client.set_manual(device_uid, channel, duty)?;
            }
            ChannelMode::Curve {
                temp_source,
                points,
            } => {
                let function_uid = self.client.default_function_uid()?;
                let uid = self
                    .config
                    .profile_uid(device_uid, channel)
                    .map(str::to_string)
                    .or_else(|| self.find_owned_profile_uid(device_uid, channel))
                    .unwrap_or_else(new_uid);
                let profile = Profile::graph(
                    uid.clone(),
                    rgb_master_profile_name(device_uid, channel),
                    function_uid,
                    temp_source,
                    points,
                );
                self.client.upsert_owned_profile(&profile)?;
                self.client.set_profile(device_uid, channel, &uid)?;
                self.config.set_profile_uid(device_uid, channel, &uid);
                self.config.save()?;
            }
        }
        Ok(())
    }

    pub fn save_friendly_name(
        &mut self,
        device_uid: &str,
        channel: &str,
        name: &str,
    ) -> Result<()> {
        self.config.set_friendly_name(device_uid, channel, name);
        self.config.save()
    }

    pub fn save_pump_mark(&mut self, device_uid: &str, channel: &str, pump: bool) -> Result<()> {
        self.config.set_pump(device_uid, channel, pump);
        self.config.save()
    }

    pub fn capture_setting(
        &self,
        device_uid: &str,
        channel: &str,
    ) -> Result<crate::identify::SavedSetting> {
        let settings = self.client.settings(device_uid)?;
        Ok(crate::identify::SavedSetting::from_channel(
            settings
                .iter()
                .find(|setting| setting.channel_name == channel),
        ))
    }

    pub fn restore_setting(
        &mut self,
        device_uid: &str,
        channel: &str,
        saved: &crate::identify::SavedSetting,
    ) -> Result<()> {
        match saved {
            crate::identify::SavedSetting::Bios => {
                self.apply_mode(device_uid, channel, ChannelMode::Bios)
            }
            crate::identify::SavedSetting::Manual { duty } => {
                self.client.set_manual(device_uid, channel, *duty)
            }
            crate::identify::SavedSetting::Profile { uid } => {
                self.client.set_profile(device_uid, channel, uid)
            }
        }
    }

    fn collect_snapshot(&self) -> Result<CoolingSnapshot> {
        let devices = self.client.devices()?.devices;
        let status = self.client.status()?;
        let profiles = self.client.profiles()?;
        let mut snapshot = CoolingSnapshot {
            profiles: profiles.clone(),
            ..CoolingSnapshot::default()
        };
        for device in &devices {
            let latest = latest_status(&status, &device.uid);
            let settings = self.client.settings(&device.uid).unwrap_or_default();
            collect_temps(&mut snapshot, device, latest);
            collect_channels(
                &mut snapshot,
                device,
                latest,
                &settings,
                &profiles,
                &self.config,
            );
        }
        Ok(snapshot)
    }

    fn find_owned_profile_uid(&self, device_uid: &str, channel: &str) -> Option<String> {
        let expected = rgb_master_profile_name(device_uid, channel);
        self.client
            .profiles()
            .ok()?
            .into_iter()
            .find_map(|profile| {
                if profile.is_rgb_master() && profile.name == expected {
                    Some(profile.uid)
                } else {
                    None
                }
            })
    }
}

fn latest_status<'a>(
    status: &'a StatusResponse,
    uid: &str,
) -> Option<&'a crate::protocol::StatusSample> {
    status
        .devices
        .iter()
        .find(|device| device.uid == uid)
        .and_then(|device| device.status_history.last())
}

fn collect_temps(
    snapshot: &mut CoolingSnapshot,
    device: &DeviceDto,
    latest: Option<&crate::protocol::StatusSample>,
) {
    if let Some(sample) = latest {
        for temp in &sample.temps {
            let label = device
                .info
                .temps
                .get(&temp.name)
                .map(|info| info.label.clone())
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| temp.name.clone());
            snapshot.temps.push(TempLive {
                device_uid: device.uid.clone(),
                device_name: device.name.clone(),
                name: temp.name.clone(),
                label,
                temp: temp.temp,
            });
        }
    }
}

struct ChannelCollect<'a> {
    latest: Option<&'a crate::protocol::StatusSample>,
    settings: &'a [ChannelSetting],
    profiles: &'a [Profile],
    config: &'a CoolingConfig,
}

fn collect_channels(
    snapshot: &mut CoolingSnapshot,
    device: &DeviceDto,
    latest: Option<&crate::protocol::StatusSample>,
    settings: &[ChannelSetting],
    profiles: &[Profile],
    config: &CoolingConfig,
) {
    let ctx = ChannelCollect {
        latest,
        settings,
        profiles,
        config,
    };
    for (channel, info) in &device.info.channels {
        push_channel(
            snapshot,
            device,
            channel,
            info.label.clone(),
            info.speed_options.as_ref(),
            &ctx,
        );
    }
    if let Some(sample) = latest {
        for status in &sample.channels {
            if device.info.channels.contains_key(&status.name) {
                continue;
            }
            push_channel(snapshot, device, &status.name, None, None, &ctx);
        }
    }
}

fn push_channel(
    snapshot: &mut CoolingSnapshot,
    device: &DeviceDto,
    channel: &str,
    info_label: Option<String>,
    speed: Option<&crate::protocol::SpeedOptions>,
    ctx: &ChannelCollect<'_>,
) {
    let latest = ctx.latest;
    let settings = ctx.settings;
    let profiles = ctx.profiles;
    let config = ctx.config;
    let live =
        latest.and_then(|sample| sample.channels.iter().find(|status| status.name == channel));
    let setting = settings
        .iter()
        .find(|setting| setting.channel_name == channel)
        .cloned();
    let owned_profile = setting.as_ref().and_then(|setting| {
        setting.profile_uid.as_ref().and_then(|uid| {
            profiles
                .iter()
                .find(|profile| profile.uid == *uid && profile.is_rgb_master())
                .cloned()
        })
    });
    let friendly = config.resolved_name(
        &device.uid,
        &device.name,
        channel,
        info_label.as_deref(),
    );
    snapshot.channels.push(ChannelLive {
        device_uid: device.uid.clone(),
        device_name: device.name.clone(),
        channel: channel.to_string(),
        label: friendly,
        rpm: live.and_then(|status| status.rpm),
        duty: live.and_then(|status| status.duty),
        controllable: speed.map(|options| options.fixed_enabled).unwrap_or(false),
        min_duty: speed.map(|options| options.min_duty).unwrap_or(0),
        max_duty: speed.map(|options| options.max_duty).unwrap_or(100),
        setting,
        owned_profile,
        pump: config.is_pump_on(&device.uid, &device.name, channel),
        locked_automatic: config.locked_automatic(&device.uid, &device.name, channel),
    });
}

fn new_uid() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = file.read_exact(&mut bytes);
    } else {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        bytes[..16].copy_from_slice(&nanos.to_le_bytes()[..16]);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}
