//! Temporary full-speed identify pulse that always restores the previous setting.

use crate::error::Result;
use crate::protocol::{ChannelSetting, UNMANAGED_PROFILE_UID};
use crate::session::CoolingSession;
use std::time::{Duration, Instant};

pub const IDENTIFY_DUTY: u8 = 100;
pub const IDENTIFY_HOLD: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedSetting {
    Bios,
    Manual { duty: u8 },
    Profile { uid: String },
}

impl SavedSetting {
    pub fn from_channel(setting: Option<&ChannelSetting>) -> Self {
        let Some(setting) = setting else {
            return Self::Bios;
        };
        if let Some(duty) = setting.speed_fixed {
            return Self::Manual { duty };
        }
        match setting.profile_uid.as_deref() {
            Some(uid) if uid != UNMANAGED_PROFILE_UID => Self::Profile {
                uid: uid.to_string(),
            },
            _ => Self::Bios,
        }
    }
}

pub trait ChannelControl {
    fn capture_setting(&self, device_uid: &str, channel: &str) -> Result<SavedSetting>;
    fn set_identify_speed(&mut self, device_uid: &str, channel: &str, duty: u8) -> Result<()>;
    fn restore_setting(
        &mut self,
        device_uid: &str,
        channel: &str,
        saved: &SavedSetting,
    ) -> Result<()>;
}

impl ChannelControl for CoolingSession {
    fn capture_setting(&self, device_uid: &str, channel: &str) -> Result<SavedSetting> {
        CoolingSession::capture_setting(self, device_uid, channel)
    }

    fn set_identify_speed(&mut self, device_uid: &str, channel: &str, duty: u8) -> Result<()> {
        self.client().set_manual(device_uid, channel, duty)
    }

    fn restore_setting(
        &mut self,
        device_uid: &str,
        channel: &str,
        saved: &SavedSetting,
    ) -> Result<()> {
        CoolingSession::restore_setting(self, device_uid, channel, saved)
    }
}

pub struct IdentifyGuard<'a, C: ChannelControl> {
    control: &'a mut C,
    device_uid: String,
    channel: String,
    previous: SavedSetting,
    restored: bool,
}

impl<'a, C: ChannelControl> IdentifyGuard<'a, C> {
    pub fn start(control: &'a mut C, device_uid: &str, channel: &str) -> Result<Self> {
        let previous = control.capture_setting(device_uid, channel)?;
        control.set_identify_speed(device_uid, channel, IDENTIFY_DUTY)?;
        Ok(Self {
            control,
            device_uid: device_uid.to_string(),
            channel: channel.to_string(),
            previous,
            restored: false,
        })
    }

    pub fn previous(&self) -> &SavedSetting {
        &self.previous
    }

    pub fn finish(mut self) -> Result<()> {
        self.restore()
    }

    fn restore(&mut self) -> Result<()> {
        if self.restored {
            return Ok(());
        }
        self.control
            .restore_setting(&self.device_uid, &self.channel, &self.previous)?;
        self.restored = true;
        Ok(())
    }
}

impl<C: ChannelControl> Drop for IdentifyGuard<'_, C> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub fn run_identify<C, F>(
    control: &mut C,
    device_uid: &str,
    channel: &str,
    hold: Duration,
    mut on_tick: F,
) -> Result<()>
where
    C: ChannelControl,
    F: FnMut(u8),
{
    let guard = IdentifyGuard::start(control, device_uid, channel)?;
    let started = Instant::now();
    while started.elapsed() < hold {
        let left = hold.saturating_sub(started.elapsed()).as_secs_f32().ceil() as u8;
        on_tick(left.max(1));
        std::thread::sleep(Duration::from_millis(200));
    }
    guard.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CoolerControlError;

    #[derive(Default)]
    struct FakeControl {
        current: Option<SavedSetting>,
        writes: Vec<String>,
        fail_identify: bool,
        fail_restore: bool,
    }

    impl ChannelControl for FakeControl {
        fn capture_setting(&self, _device_uid: &str, _channel: &str) -> Result<SavedSetting> {
            Ok(self.current.clone().unwrap_or(SavedSetting::Bios))
        }

        fn set_identify_speed(&mut self, _device_uid: &str, channel: &str, duty: u8) -> Result<()> {
            if self.fail_identify {
                return Err(CoolerControlError::msg("identify failed"));
            }
            self.current = Some(SavedSetting::Manual { duty });
            self.writes.push(format!("manual:{channel}:{duty}"));
            Ok(())
        }

        fn restore_setting(
            &mut self,
            _device_uid: &str,
            channel: &str,
            saved: &SavedSetting,
        ) -> Result<()> {
            if self.fail_restore {
                return Err(CoolerControlError::msg("restore failed"));
            }
            self.current = Some(saved.clone());
            self.writes.push(format!("restore:{channel}:{saved:?}"));
            Ok(())
        }
    }

    #[test]
    fn identify_restores_previous_setting_on_success() {
        let mut control = FakeControl {
            current: Some(SavedSetting::Manual { duty: 40 }),
            ..FakeControl::default()
        };
        run_identify(
            &mut control,
            "dev",
            "fan1",
            Duration::from_millis(10),
            |_| {},
        )
        .unwrap();
        assert_eq!(control.current, Some(SavedSetting::Manual { duty: 40 }));
        assert!(control.writes.iter().any(|item| item == "manual:fan1:100"));
    }

    #[test]
    fn identify_restores_previous_setting_on_error() {
        let mut control = FakeControl {
            current: Some(SavedSetting::Profile {
                uid: "user-quiet".into(),
            }),
            ..FakeControl::default()
        };
        {
            let _guard = IdentifyGuard::start(&mut control, "dev", "fan1").unwrap();
            // The hold failed midway; dropping the guard must still restore.
        }
        assert_eq!(
            control.current,
            Some(SavedSetting::Profile {
                uid: "user-quiet".into()
            })
        );

        control.fail_identify = true;
        let err = match IdentifyGuard::start(&mut control, "dev", "fan1") {
            Ok(_) => panic!("expected identify start to fail"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("identify failed"));
        assert_eq!(
            control.current,
            Some(SavedSetting::Profile {
                uid: "user-quiet".into()
            })
        );
    }

    #[test]
    fn identify_restores_previous_setting_on_drop() {
        let mut control = FakeControl {
            current: Some(SavedSetting::Bios),
            ..FakeControl::default()
        };
        {
            let _guard = IdentifyGuard::start(&mut control, "dev", "fan7").unwrap();
        }
        assert_eq!(control.current, Some(SavedSetting::Bios));
        assert!(control.writes.iter().any(|item| item == "manual:fan7:100"));
    }
}
