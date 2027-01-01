//! G512/G513 evdev discovery and press events.
//!
//! Privacy: input nodes are opened only while a reactive effect is active.
//! Key codes are mapped to LED ids immediately and never logged or stored.

use rgb_g512::keys::{KeyAddr, PID_G512, PID_G513, VID};
use rgb_g512::layout::addr_from_linux_key;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const EV_KEY: u16 = 0x01;
const EV_SYN: u16 = 0x00;
/// 64-bit Linux `struct input_event`: timeval (16) + type (2) + code (2) + value (4).
pub const INPUT_EVENT_LEN: usize = 24;
const READ_EVENTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardEventNode {
    pub path: PathBuf,
    pub name: String,
}

/// Locate every G512/G513 event node that reports EV_KEY. Event numbers are
/// never hardcoded; discovery walks sysfs so replug and renumbering work.
pub fn find_keyboard_events() -> io::Result<Vec<KeyboardEventNode>> {
    let class = std::env::var_os("RGB_MASTER_INPUT_CLASS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/input"));
    let dev_root = std::env::var_os("RGB_MASTER_DEV_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/dev"));
    find_keyboard_events_in(&class, &dev_root)
}

pub fn find_keyboard_event() -> io::Result<Option<KeyboardEventNode>> {
    Ok(find_keyboard_events()?.into_iter().next())
}

pub fn find_keyboard_events_in(
    class_input: &Path,
    dev_root: &Path,
) -> io::Result<Vec<KeyboardEventNode>> {
    if !class_input.exists() {
        return Ok(Vec::new());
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
    Ok(candidates)
}

pub fn find_keyboard_event_in(
    class_input: &Path,
    dev_root: &Path,
) -> io::Result<Option<KeyboardEventNode>> {
    Ok(find_keyboard_events_in(class_input, dev_root)?
        .into_iter()
        .next())
}

fn inspect_event(sys_event: &Path, devnode: &Path) -> Option<KeyboardEventNode> {
    let device = sys_event.join("device");
    let resolved = fs::canonicalize(&device).unwrap_or(device);
    let (vid, pid) = read_vid_pid(&resolved)?;
    if vid != VID || (pid != PID_G512 && pid != PID_G513) {
        return None;
    }
    if !has_ev_key(&resolved) {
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

fn has_ev_key(device: &Path) -> bool {
    let path = device.join("capabilities/ev");
    let Ok(raw) = fs::read_to_string(path) else {
        // If the capability file cannot be read, keep KEY_A as a fallback so a
        // keyboard node is not dropped, and still accept nodes we cannot classify.
        return has_key_a(device);
    };
    bitmask_has_bit(raw.trim(), EV_KEY)
}

fn has_key_a(device: &Path) -> bool {
    let path = device.join("capabilities/key");
    let Ok(raw) = fs::read_to_string(path) else {
        return true;
    };
    bitmask_has_bit(raw.trim(), 30)
}

fn bitmask_has_bit(raw: &str, bit: u16) -> bool {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // sysfs prints the highest word first. A 64-bit kernel uses 64-bit words;
    // a 32-bit kernel uses 32-bit words. Detect width from the longest word,
    // and treat a short last word as belonging to the low bits either way.
    let bits_per_word = if words.iter().any(|word| word.len() > 8) {
        64
    } else {
        32
    };
    let index_from_low = bit / bits_per_word;
    let Some(word) = words.iter().rev().nth(index_from_low as usize) else {
        return false;
    };
    let Ok(value) = u64::from_str_radix(word, 16) else {
        return false;
    };
    value & (1u64 << (bit % bits_per_word)) != 0
}

/// Shared, non-exclusive reader. Never calls EVIOCGRAB.
pub struct EvdevKeyboard {
    file: File,
    path: PathBuf,
    pending: Vec<u8>,
    raw_events: u64,
}

#[derive(Debug, Default)]
pub struct PollResult {
    pub presses: Vec<KeyAddr>,
    pub raw_events: u64,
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
            pending: Vec::new(),
            raw_events: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn raw_events(&self) -> u64 {
        self.raw_events
    }

    /// Drain pending events and return LED ids for key-down events only.
    /// Raw codes are discarded before this function returns.
    pub fn poll_presses(&mut self) -> io::Result<PollResult> {
        let mut buf = [0u8; INPUT_EVENT_LEN * READ_EVENTS];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) => return Err(err),
            }
        }
        let parsed = parse_presses(&self.pending);
        let consumed = parsed.raw_events as usize * INPUT_EVENT_LEN;
        self.pending.drain(..consumed.min(self.pending.len()));
        self.raw_events += parsed.raw_events;
        Ok(parsed)
    }
}

/// Parse complete `input_event` records. Incomplete trailing bytes are ignored
/// by the caller, which keeps them for the next read.
pub fn parse_presses(bytes: &[u8]) -> PollResult {
    let mut presses = Vec::new();
    let mut raw_events = 0u64;
    for chunk in bytes.as_chunks::<INPUT_EVENT_LEN>().0 {
        raw_events += 1;
        if let Some(addr) = press_from_event(chunk) {
            presses.push(addr);
        }
    }
    PollResult {
        presses,
        raw_events,
    }
}

fn press_from_event(buf: &[u8; INPUT_EVENT_LEN]) -> Option<KeyAddr> {
    let type_ = u16::from_ne_bytes(buf[16..18].try_into().ok()?);
    let code = u16::from_ne_bytes(buf[18..20].try_into().ok()?);
    let value = i32::from_ne_bytes(buf[20..24].try_into().ok()?);
    // value 1 is a press. value 2 is auto-repeat and is ignored so a held key
    // does not retrigger the effect. EV_SYN and releases are counted as raw
    // events only.
    if type_ == EV_SYN || type_ != EV_KEY || value != 1 {
        return None;
    }
    addr_from_linux_key(code)
}

fn libc_nonblock() -> i32 {
    // O_NONBLOCK on Linux.
    0o4000
}

/// Build one native-endian `input_event` for tests. The timeval bytes are zero.
pub fn encode_input_event(event_type: u16, code: u16, value: i32) -> [u8; INPUT_EVENT_LEN] {
    let mut buf = [0u8; INPUT_EVENT_LEN];
    buf[16..18].copy_from_slice(&event_type.to_ne_bytes());
    buf[18..20].copy_from_slice(&code.to_ne_bytes());
    buf[20..24].copy_from_slice(&value.to_ne_bytes());
    buf
}
