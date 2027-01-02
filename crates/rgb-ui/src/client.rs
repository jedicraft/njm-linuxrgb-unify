use rgb_core::ipc::{resolve_socket_path, DaemonRequest, DaemonResponse, UiState};
use rgb_core::profile::Profile;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Blocking JSON-line client for rgb-masterd. The UI never talks to hardware.
#[derive(Debug, Clone)]
pub struct Client {
    socket: PathBuf,
}

impl Client {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(resolve_socket_path())
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn request(&self, request: &DaemonRequest) -> anyhow::Result<serde_json::Value> {
        match self.request_raw(request)? {
            DaemonResponse::Ok { data } => Ok(data),
            DaemonResponse::Error { message } => anyhow::bail!("{message}"),
        }
    }

    pub fn request_raw(&self, request: &DaemonRequest) -> anyhow::Result<DaemonResponse> {
        let stream = UnixStream::connect(&self.socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(25)))?;
        stream.set_write_timeout(Some(Duration::from_secs(25)))?;
        let mut writer = stream.try_clone()?;
        let mut encoded = serde_json::to_string(request)?;
        encoded.push('\n');
        writer.write_all(encoded.as_bytes())?;
        let mut reader =
            BufReader::new(stream).take(rgb_core::MAX_IPC_LINE_BYTES as u64 + 1);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.is_empty() {
            anyhow::bail!("daemon closed the connection");
        }
        if line.len() > rgb_core::MAX_IPC_LINE_BYTES {
            anyhow::bail!("daemon IPC response exceeds size limit");
        }
        Ok(serde_json::from_str(line.trim())?)
    }

    pub fn state(&self) -> anyhow::Result<UiState> {
        let data = self.request(&DaemonRequest::State)?;
        Ok(serde_json::from_value(data)?)
    }

    pub fn apply(&self, profile: &str) -> anyhow::Result<()> {
        self.request(&DaemonRequest::Apply {
            profile: profile.to_string(),
        })?;
        Ok(())
    }

    pub fn set_color(&self, device: &str, color: &str, zone: Option<&str>) -> anyhow::Result<()> {
        self.request(&DaemonRequest::SetColor {
            device: device.to_string(),
            color: color.to_string(),
            zone: zone.map(|z| z.to_string()),
            preview: false,
            generation: 0,
        })?;
        Ok(())
    }

    pub fn set_effect(
        &self,
        device: &str,
        zone: Option<&str>,
        mode: &str,
        color: Option<&str>,
    ) -> anyhow::Result<()> {
        self.request(&DaemonRequest::SetEffect {
            device: device.to_string(),
            zone: zone.map(|z| z.to_string()),
            mode: mode.to_string(),
            color: color.map(|c| c.to_string()),
            preview: false,
            generation: 0,
        })?;
        Ok(())
    }

    pub fn sync_all(&self, color: &str) -> anyhow::Result<()> {
        self.request(&DaemonRequest::SyncAll {
            color: color.to_string(),
            preview: false,
            generation: 0,
        })?;
        Ok(())
    }

    pub fn all_off(&self) -> anyhow::Result<()> {
        self.request(&DaemonRequest::AllOff)?;
        Ok(())
    }

    pub fn all_on(&self) -> anyhow::Result<()> {
        self.request(&DaemonRequest::AllOn)?;
        Ok(())
    }

    pub fn brightness(&self, percent: u8) -> anyhow::Result<()> {
        self.request(&DaemonRequest::Brightness {
            percent,
            preview: false,
        })?;
        Ok(())
    }

    pub fn save_profile(&self, name: &str, profile: Option<Profile>) -> anyhow::Result<()> {
        self.request(&DaemonRequest::SaveProfile {
            name: name.to_string(),
            profile,
        })?;
        Ok(())
    }

    pub fn list_modes(&self, device: &str) -> anyhow::Result<rgb_core::ModesPayload> {
        let data = self.request(&DaemonRequest::ListModes {
            device: device.to_string(),
        })?;
        Ok(serde_json::from_value(data)?)
    }
}
