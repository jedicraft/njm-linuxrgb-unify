//! Best-effort detection of another process writing the G512 LED interface.

use std::fs;
use std::path::{Path, PathBuf};

/// Return a warning if another process has the keyboard hidraw node open, or if
/// a `g810-led` process is running. Never inspects key events.
pub fn conflict_warning(hidraw: &Path) -> Option<String> {
    let mut reasons = Vec::new();
    if let Some(pids) = other_holders(hidraw) {
        if !pids.is_empty() {
            reasons.push(format!(
                "another process has {} open (pids {})",
                hidraw.display(),
                pids.iter()
                    .map(|pid| pid.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
    }
    if g810_led_running() {
        reasons.push("g810-led is running and may overwrite keyboard lighting".into());
    }
    if reasons.is_empty() {
        None
    } else {
        Some(reasons.join("; "))
    }
}

fn other_holders(hidraw: &Path) -> Option<Vec<u32>> {
    let want = fs::canonicalize(hidraw).unwrap_or_else(|_| hidraw.to_path_buf());
    let self_pid = std::process::id();
    let proc = fs::read_dir("/proc").ok()?;
    let mut pids = Vec::new();
    for entry in proc.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                if same_node(&target, &want) {
                    pids.push(pid);
                    break;
                }
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    Some(pids)
}

fn same_node(target: &Path, want: &Path) -> bool {
    if target == want {
        return true;
    }
    fs::canonicalize(target).ok().as_deref() == Some(want)
}

fn g810_led_running() -> bool {
    let Ok(proc) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in proc.flatten() {
        let comm = entry.path().join("comm");
        if let Ok(name) = fs::read_to_string(comm) {
            if name.trim() == "g810-led" {
                return true;
            }
        }
        let cmdline = entry.path().join("cmdline");
        if let Ok(raw) = fs::read(cmdline) {
            let text = String::from_utf8_lossy(&raw);
            if text.split('\0').any(|part| {
                PathBuf::from(part).file_name().and_then(|n| n.to_str()) == Some("g810-led")
            }) {
                return true;
            }
        }
    }
    false
}
