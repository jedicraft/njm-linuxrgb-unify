use crate::error::{G512Error, Result};
use crate::keys::{PID_G512, PID_G513, VID};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Byte sink for HID reports. Tests use an in-memory recorder.
pub trait HidTransport: Send {
    fn write_report(&mut self, report: &[u8]) -> Result<()>;
}

#[derive(Debug, Default)]
pub struct RecordingTransport {
    pub reports: Vec<Vec<u8>>,
}

impl HidTransport for RecordingTransport {
    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        self.reports.push(report.to_vec());
        Ok(())
    }
}

/// Writes LED reports to a Linux hidraw node.
pub struct HidrawTransport {
    path: PathBuf,
    file: File,
}

impl HidrawTransport {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let file = OpenOptions::new().write(true).open(&path)?;
        Ok(Self { path, file })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl HidTransport for HidrawTransport {
    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        self.file.write_all(report)?;
        self.file.flush()?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct KeyboardDevice {
    pub hidraw: PathBuf,
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
}

/// Locate G512/G513 hidraw nodes. Prefers interface 1 (LED control).
pub fn find_keyboards() -> Result<Vec<KeyboardDevice>> {
    let mut found = Vec::new();
    let class = Path::new("/sys/class/hidraw");
    if !class.exists() {
        return Ok(found);
    }
    for entry in fs::read_dir(class)? {
        let entry = entry?;
        let name = entry.file_name();
        let hidraw = PathBuf::from("/dev").join(&name);
        if let Some(dev) = inspect_hidraw(&hidraw, &entry.path()) {
            found.push(dev);
        }
    }
    found.sort_by_key(|d| interface_rank(&d.hidraw));
    Ok(found)
}

fn inspect_hidraw(devnode: &Path, sys: &Path) -> Option<KeyboardDevice> {
    let device = sys.join("device");
    let (vid, pid) = read_vid_pid(&device)?;
    if vid != VID || (pid != PID_G512 && pid != PID_G513) {
        return None;
    }
    Some(KeyboardDevice {
        hidraw: devnode.to_path_buf(),
        vid,
        pid,
        serial: read_usb_string(&device, "serial"),
        product: read_usb_string(&device, "product"),
    })
}

fn read_vid_pid(start: &Path) -> Option<(u16, u16)> {
    let mut current = start.to_path_buf();
    for _ in 0..8 {
        let vid_path = current.join("idVendor");
        let pid_path = current.join("idProduct");
        if vid_path.exists() && pid_path.exists() {
            let vid = u16::from_str_radix(fs::read_to_string(vid_path).ok()?.trim(), 16).ok()?;
            let pid = u16::from_str_radix(fs::read_to_string(pid_path).ok()?.trim(), 16).ok()?;
            return Some((vid, pid));
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

fn read_usb_string(start: &Path, field: &str) -> Option<String> {
    let mut current = start.to_path_buf();
    for _ in 0..8 {
        let path = current.join(field);
        if path.exists() {
            return fs::read_to_string(path).ok().map(|s| s.trim().to_string());
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

fn interface_rank(hidraw: &Path) -> u8 {
    let sys = PathBuf::from("/sys/class/hidraw").join(hidraw.file_name().unwrap_or_default());
    let mut current = sys.join("device");
    for _ in 0..6 {
        let iface = current.join("bInterfaceNumber");
        if iface.exists() {
            if let Ok(raw) = fs::read_to_string(iface) {
                if raw.trim() == "01" || raw.trim() == "1" {
                    return 0;
                }
                return 1;
            }
        }
        if let Some(parent) = current.parent() {
            current = parent.to_path_buf();
        } else {
            break;
        }
    }
    2
}

pub fn open_first_keyboard() -> Result<HidrawTransport> {
    let keyboards = find_keyboards()?;
    let first = keyboards
        .first()
        .ok_or_else(|| G512Error::msg("Logitech G512/G513 not found"))?;
    HidrawTransport::open(&first.hidraw)
}
