use crate::error::{G512Error, Result};
use crate::keys::{PID_G512, PID_G513, VID};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Byte sink for HID reports. Tests use an in-memory recorder.
pub trait HidTransport: Send {
    fn write_report(&mut self, report: &[u8]) -> Result<()>;

    /// Write a batch of reports. Hardware implementations skip the per-packet
    /// reply wait so reactive frames can stay in the 30–60 fps range.
    fn write_reports_fast(&mut self, reports: &[Vec<u8>]) -> Result<()> {
        for report in reports {
            self.write_report(report)?;
        }
        Ok(())
    }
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

/// Writes LED reports to a Linux hidraw node and drains the matching reply.
pub struct HidrawTransport {
    path: PathBuf,
    file: File,
}

impl HidrawTransport {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        set_nonblocking(&file)?;
        Ok(Self { path, file })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn drain_reply(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(20);
        let mut buf = [0u8; 64];
        while Instant::now() < deadline {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => break,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => break,
            }
        }
        // Drain any leftover boot-keyboard or stale reports without blocking.
        loop {
            match self.file.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    }
}

impl HidTransport for HidrawTransport {
    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        check_report_len(report)?;
        self.file.write_all(report)?;
        self.file.flush()?;
        self.drain_reply();
        Ok(())
    }

    fn write_reports_fast(&mut self, reports: &[Vec<u8>]) -> Result<()> {
        for report in reports {
            check_report_len(report)?;
            self.file.write_all(report)?;
        }
        self.file.flush()?;
        self.drain_reply_fast();
        Ok(())
    }
}

impl HidrawTransport {
    fn drain_reply_fast(&mut self) {
        let mut buf = [0u8; 64];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    }
}

fn check_report_len(report: &[u8]) -> Result<()> {
    if report.is_empty() || report.len() > crate::protocol::LONG_REPORT {
        return Err(G512Error::msg(format!(
            "HID report length {} is outside 1..={}",
            report.len(),
            crate::protocol::LONG_REPORT
        )));
    }
    Ok(())
}

fn set_nonblocking(file: &File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let fd = file.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(G512Error::Io(std::io::Error::last_os_error()));
        }
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        if rc < 0 {
            return Err(G512Error::Io(std::io::Error::last_os_error()));
        }
    }
    let _ = file;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct KeyboardDevice {
    pub hidraw: PathBuf,
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
    pub interface: Option<u8>,
}

/// Locate G512/G513 hidraw nodes. Prefers the vendor interface that carries
/// LED reports 0x11 and 0x12.
pub fn find_keyboards() -> Result<Vec<KeyboardDevice>> {
    let class = std::env::var_os("RGB_MASTER_HIDRAW_CLASS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/hidraw"));
    let dev_root = std::env::var_os("RGB_MASTER_DEV_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/dev"));
    find_keyboards_in(&class, &dev_root)
}

pub fn find_keyboards_in(class: &Path, dev_root: &Path) -> Result<Vec<KeyboardDevice>> {
    let mut found = Vec::new();
    if !class.exists() {
        return Ok(found);
    }
    for entry in fs::read_dir(class)? {
        let entry = entry?;
        let name = entry.file_name();
        let hidraw = dev_root.join(&name);
        if let Some(dev) = inspect_hidraw(&hidraw, &entry.path()) {
            found.push(dev);
        }
    }
    found.sort_by_key(|d| interface_rank(d.interface, &d.hidraw));
    found.dedup_by(|a, b| a.vid == b.vid && a.pid == b.pid && a.serial == b.serial);
    Ok(found)
}

fn inspect_hidraw(devnode: &Path, sys: &Path) -> Option<KeyboardDevice> {
    let device = resolve_device_dir(sys)?;
    let (vid, pid) = read_vid_pid(&device)?;
    if vid != VID || (pid != PID_G512 && pid != PID_G513) {
        return None;
    }
    if !has_vendor_led_reports(&device) {
        return None;
    }
    Some(KeyboardDevice {
        hidraw: devnode.to_path_buf(),
        vid,
        pid,
        serial: read_usb_string(&device, "serial"),
        product: read_usb_string(&device, "product"),
        interface: read_interface_number(&device),
    })
}

/// `/sys/class/hidraw/hidrawN/device` is a symlink. Resolve it before walking
/// parents so `idVendor` is read from the USB device, not from `/sys/class`.
pub fn resolve_device_dir(sys_hidraw: &Path) -> Option<PathBuf> {
    let device = sys_hidraw.join("device");
    fs::canonicalize(&device)
        .ok()
        .or_else(|| if device.exists() { Some(device) } else { None })
}

fn read_vid_pid(start: &Path) -> Option<(u16, u16)> {
    if let Some(ids) = read_hid_id(start) {
        return Some(ids);
    }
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

fn read_hid_id(start: &Path) -> Option<(u16, u16)> {
    let mut current = start.to_path_buf();
    for _ in 0..6 {
        let uevent = current.join("uevent");
        if let Ok(raw) = fs::read_to_string(&uevent) {
            for line in raw.lines() {
                if let Some(value) = line.strip_prefix("HID_ID=") {
                    let parts: Vec<&str> = value.split(':').collect();
                    if parts.len() == 3 {
                        let vid = u16::from_str_radix(parts[1], 16).ok()?;
                        let pid = u16::from_str_radix(parts[2], 16).ok()?;
                        return Some((vid, pid));
                    }
                }
            }
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

fn has_vendor_led_reports(start: &Path) -> bool {
    let mut current = start.to_path_buf();
    for _ in 0..4 {
        let desc = current.join("report_descriptor");
        if let Ok(bytes) = fs::read(&desc) {
            return descriptor_has_led_reports(&bytes);
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }
    // If the descriptor cannot be read, keep interface 1 as a fallback.
    read_interface_number(start) == Some(1)
}

/// G512/G513 LED control uses HID reports 0x11 (short) and 0x12 (long).
pub fn descriptor_has_led_reports(desc: &[u8]) -> bool {
    let mut has_short = false;
    let mut has_long = false;
    let mut i = 0;
    while i + 1 < desc.len() {
        if desc[i] == 0x85 {
            match desc[i + 1] {
                0x11 => has_short = true,
                0x12 => has_long = true,
                _ => {}
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    has_short && has_long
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

fn read_interface_number(start: &Path) -> Option<u8> {
    let mut current = start.to_path_buf();
    for _ in 0..6 {
        let iface = current.join("bInterfaceNumber");
        if iface.exists() {
            return fs::read_to_string(iface)
                .ok()
                .and_then(|raw| raw.trim().parse().ok());
        }
        if let Some(parent) = current.parent() {
            current = parent.to_path_buf();
        } else {
            break;
        }
    }
    None
}

fn interface_rank(interface: Option<u8>, hidraw: &Path) -> (u8, String) {
    let rank = match interface {
        Some(1) => 0,
        Some(_) => 1,
        None => 2,
    };
    (rank, hidraw.display().to_string())
}

pub fn open_first_keyboard() -> Result<HidrawTransport> {
    let keyboards = find_keyboards()?;
    let first = keyboards
        .first()
        .ok_or_else(|| G512Error::msg("Logitech G512/G513 vendor LED interface not found"))?;
    HidrawTransport::open(&first.hidraw)
}
