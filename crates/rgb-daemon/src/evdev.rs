//! G512/G513 evdev discovery and press events.
//!
//! Privacy: the input node is opened only while a reactive effect is active.
//! Key codes are mapped to LED ids immediately and never logged or stored.

use rgb_g512::keys::{KeyAddr, PID_G512, PID_G513, VID};
use rgb_g512::layout::addr_from_linux_key;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const EV_KEY: u16 = 0x01;
const KEY_A: u16 = 30;
const INPUT_EVENT_LEN: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardEventNode {
    pub path: PathBuf,
    pub name: String,
}

/// Locate the G512/G513 keyboard event node by USB VID/PID. Event numbers are
/// never hardcoded; discovery walks sysfs so replug and renumbering work.
pub fn find_keyboard_event() -> io::Result<Option<KeyboardEventNode>> {
    let class = std::env::var_os("RGB_MASTER_INPUT_CLASS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/input"));
    let dev_root = std::env::var_os("RGB_MASTER_DEV_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/dev"));
    find_keyboard_event_in(&class, &dev_root)
}

pub fn find_keyboard_event_in(
    class_input: &Path,
    dev_root: &Path,
) -> io::Result<Option<KeyboardEventNode>> {
    if !class_input.exists() {
        return Ok(None);
    }
    let mut candidates = Vec::new();
    for entry in fs::read_dir(class_input)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(event) = name.to_str() else {
            continue;
        };
        if !event.starts_with("event") {
            continue;
        }
        if let Some(node) = inspect_event(&entry.path(), &dev_root.join("input").join(event)) {
            candidates.push(node);
        }
    }
    candidates.sort_by_key(rank);
    Ok(candidates.into_iter().next())
}

fn inspect_event(sys_event: &Path, devnode: &Path) -> Option<KeyboardEventNode> {
    let device = sys_event.join("device");
    let resolved = fs::canonicalize(&device).unwrap_or(device);
    let (vid, pid) = read_vid_pid(&resolved)?;
    if vid != VID || (pid != PID_G512 && pid != PID_G513) {
        return None;
    }
    if !has_key_a(&resolved) {
        return None;
    }
    let name = fs::read_to_string(resolved.join("name"))
        .unwrap_or_default()
        .trim()
        .to_string();
    Some(KeyboardEventNode {
        path: devnode.to_path_buf(),
        name,
    })
}

fn rank(node: &KeyboardEventNode) -> (u8, String) {
    let lower = node.name.to_ascii_lowercase();
    let rank = if lower.contains("keyboard") && !lower.contains("consumer") {
        0
    } else {
        1
    };
    (rank, node.path.display().to_string())
}

fn read_vid_pid(start: &Path) -> Option<(u16, u16)> {
    let mut current = start.to_path_buf();
    for _ in 0..8 {
        let vendor = current.join("id/vendor");
        let product = current.join("id/product");
        if vendor.exists() && product.exists() {
            let vid = u16::from_str_radix(fs::read_to_string(vendor).ok()?.trim(), 16).ok()?;
            let pid = u16::from_str_radix(fs::read_to_string(product).ok()?.trim(), 16).ok()?;
            return Some((vid, pid));
        }
        let usb_vid = current.join("idVendor");
        let usb_pid = current.join("idProduct");
        if usb_vid.exists() && usb_pid.exists() {
            let vid = u16::from_str_radix(fs::read_to_string(usb_vid).ok()?.trim(), 16).ok()?;
            let pid = u16::from_str_radix(fs::read_to_string(usb_pid).ok()?.trim(), 16).ok()?;
            return Some((vid, pid));
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

fn has_key_a(device: &Path) -> bool {
    let path = device.join("capabilities/key");
    let Ok(raw) = fs::read_to_string(path) else {
        return true;
    };
    bitmask_has_key(raw.trim(), KEY_A)
}

fn bitmask_has_key(raw: &str, key: u16) -> bool {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // sysfs prints the highest word first.
    let bits_per_word = (std::mem::size_of::<usize>() * 8) as u16;
    let index_from_low = key / bits_per_word;
    let Some(word) = words.iter().rev().nth(index_from_low as usize) else {
        return false;
    };
    let Ok(value) = u64::from_str_radix(word, 16) else {
        return false;
    };
    value & (1u64 << (key % bits_per_word)) != 0
}

/// Shared, non-exclusive reader. Never calls EVIOCGRAB.
pub struct EvdevKeyboard {
    file: File,
    path: PathBuf,
}

impl EvdevKeyboard {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc_nonblock())
            .open(path)?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Drain pending events and return LED ids for key-down events only.
    /// Raw codes are discarded before this function returns.
    pub fn poll_presses(&mut self) -> io::Result<Vec<KeyAddr>> {
        let mut presses = Vec::new();
        let mut buf = [0u8; INPUT_EVENT_LEN];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if n == INPUT_EVENT_LEN => {
                    if let Some(addr) = press_from_event(&buf) {
                        presses.push(addr);
                    }
                }
                Ok(_) => break,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) => return Err(err),
            }
        }
        Ok(presses)
    }
}

fn press_from_event(buf: &[u8; INPUT_EVENT_LEN]) -> Option<KeyAddr> {
    let type_ = u16::from_ne_bytes(buf[16..18].try_into().ok()?);
    let code = u16::from_ne_bytes(buf[18..20].try_into().ok()?);
    let value = i32::from_ne_bytes(buf[20..24].try_into().ok()?);
    if type_ != EV_KEY || value != 1 {
        return None;
    }
    addr_from_linux_key(code)
}

fn libc_nonblock() -> i32 {
    // O_NONBLOCK on Linux.
    0o4000
}
