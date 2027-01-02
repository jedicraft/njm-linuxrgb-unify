use crate::error::{LianLiError, Result};
use crate::protocol::{
    DaemonInfo, IpcRequest, IpcResponse, RgbEffect, WriteGuard, DEFAULT_SYSTEM_SOCKET,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Native Unix-socket JSON IPC client for lianli-daemon.
pub struct LianLiClient {
    socket_path: PathBuf,
    info: Option<DaemonInfo>,
}

impl LianLiClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            info: None,
        }
    }

    pub fn system_default() -> Self {
        Self::new(DEFAULT_SYSTEM_SOCKET)
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn ping(&mut self) -> Result<()> {
        match self.call(IpcRequest::Ping)? {
            IpcResponse::Ok { .. } => Ok(()),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn daemon_info(&mut self) -> Result<DaemonInfo> {
        match self.call(IpcRequest::GetDaemonInfo)? {
            IpcResponse::Ok { data } => {
                let info: DaemonInfo = serde_json::from_value(data)?;
                self.info = Some(info.clone());
                Ok(info)
            }
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn list_devices(&mut self) -> Result<Vec<crate::protocol::DeviceInfo>> {
        match self.call(IpcRequest::ListDevices)? {
            IpcResponse::Ok { data } => Ok(serde_json::from_value(data)?),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn get_config(&mut self) -> Result<serde_json::Value> {
        match self.call(IpcRequest::GetConfig)? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn get_rgb_capabilities(&mut self) -> Result<Vec<crate::protocol::RgbDeviceCapabilities>> {
        match self.call(IpcRequest::GetRgbCapabilities)? {
            IpcResponse::Ok { data } => Ok(serde_json::from_value(data)?),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn get_telemetry(&mut self) -> Result<serde_json::Value> {
        match self.call(IpcRequest::GetTelemetry)? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn set_rgb_effect(&mut self, device_id: &str, zone: u8, effect: RgbEffect) -> Result<()> {
        self.guarded(IpcRequest::SetRgbEffect {
            device_id: device_id.to_string(),
            zone,
            effect,
        })
    }

    pub fn set_rgb_direct(
        &mut self,
        device_id: &str,
        zone: u8,
        colors: Vec<[u8; 3]>,
    ) -> Result<()> {
        self.guarded(IpcRequest::SetRgbDirect {
            device_id: device_id.to_string(),
            zone,
            colors,
        })
    }

    pub fn set_lcd_media(&mut self, device_id: &str, config: serde_json::Value) -> Result<()> {
        self.guarded(IpcRequest::SetLcdMedia {
            device_id: device_id.to_string(),
            config,
        })
    }

    pub fn set_lcd_brightness(&mut self, device_id: &str, brightness: u8) -> Result<()> {
        self.guarded(IpcRequest::SetLcdBrightness {
            device_id: device_id.to_string(),
            brightness,
            request_id: None,
        })
    }

    pub fn set_rgb_config(&mut self, config: serde_json::Value) -> Result<()> {
        self.guarded(IpcRequest::SetRgbConfig { config })
    }

    pub fn set_config(&mut self, config: serde_json::Value) -> Result<()> {
        self.guarded(IpcRequest::SetConfig { config })
    }

    pub fn list_sensors(&mut self) -> Result<serde_json::Value> {
        match self.call(IpcRequest::ListSensors)? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn get_lcd_templates(&mut self) -> Result<serde_json::Value> {
        match self.call(IpcRequest::GetLcdTemplates)? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn check_media_access(
        &mut self,
        lcds: Vec<serde_json::Value>,
        templates: Vec<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        match self.call_timeout(
            IpcRequest::CheckMediaAccess { lcds, templates },
            Duration::from_secs(8),
        )? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn render_template_preview(
        &mut self,
        template: serde_json::Value,
        width: u32,
        height: u32,
    ) -> Result<serde_json::Value> {
        match self.call_timeout(
            IpcRequest::RenderTemplatePreview {
                template,
                width,
                height,
            },
            Duration::from_secs(8),
        )? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    pub fn retry_media(&mut self) -> Result<()> {
        self.guarded(IpcRequest::RetryMedia)
    }

    fn guarded(&mut self, request: IpcRequest) -> Result<()> {
        self.guarded_data(request).map(|_| ())
    }

    fn guarded_data(&mut self, request: IpcRequest) -> Result<serde_json::Value> {
        let info = match &self.info {
            Some(info) => info.clone(),
            None => self.daemon_info()?,
        };
        let guard: WriteGuard = info.write_guard();
        match self.call(IpcRequest::Guarded {
            guard,
            request: Box::new(request),
        })? {
            IpcResponse::Ok { data } => Ok(data),
            IpcResponse::Error { message } => Err(LianLiError::Daemon(message)),
        }
    }

    fn call(&mut self, request: IpcRequest) -> Result<IpcResponse> {
        self.call_timeout(request, Duration::from_secs(5))
    }

    fn call_timeout(&mut self, request: IpcRequest, timeout: Duration) -> Result<IpcResponse> {
        let mut stream = UnixStream::connect(&self.socket_path)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut line = serde_json::to_string(&request)?;
        line.push('\n');
        stream.write_all(line.as_bytes())?;
        stream.flush()?;
        let mut reader = BufReader::new(stream).take(rgb_core::MAX_IPC_LINE_BYTES as u64 + 1);
        let mut response = String::new();
        reader.read_line(&mut response)?;
        if response.len() > rgb_core::MAX_IPC_LINE_BYTES {
            return Err(LianLiError::msg("lianli-daemon IPC response exceeds size limit"));
        }
        if response.trim().is_empty() {
            return Err(LianLiError::msg("empty IPC response"));
        }
        Ok(serde_json::from_str(response.trim())?)
    }
}
