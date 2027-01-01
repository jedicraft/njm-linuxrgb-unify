//! Single-instance locks for the tray and control window.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Directory for per-session UI locks. Prefers `$XDG_RUNTIME_DIR`.
pub fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    std::env::temp_dir()
}

pub fn tray_lock_path() -> PathBuf {
    runtime_dir().join("rgb-master-ui.tray.lock")
}

pub fn window_lock_path() -> PathBuf {
    runtime_dir().join("rgb-master-ui.window.lock")
}

/// Holds an exclusive flock for the lifetime of the tray or window process.
#[derive(Debug)]
pub struct ExclusiveLock {
    _file: File,
}

impl ExclusiveLock {
    /// Returns `Ok(None)` when another process already holds the lock.
    pub fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => {
                let _ = std::fs::write(path, format!("{}\n", std::process::id()));
                Ok(Some(Self { _file: file }))
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(err)) => Err(err),
        }
    }
}

pub fn try_acquire_tray_lock() -> io::Result<Option<ExclusiveLock>> {
    ExclusiveLock::try_acquire(&tray_lock_path())
}

pub fn try_acquire_window_lock() -> io::Result<Option<ExclusiveLock>> {
    ExclusiveLock::try_acquire(&window_lock_path())
}

/// True when another process currently holds `path`.
pub fn lock_is_held(path: &Path) -> bool {
    match ExclusiveLock::try_acquire(path) {
        Ok(Some(_lock)) => false,
        Ok(None) => true,
        Err(_) => false,
    }
}

pub fn window_instance_running() -> bool {
    lock_is_held(&window_lock_path())
}

pub fn tray_instance_running() -> bool {
    lock_is_held(&tray_lock_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_tray_lock_is_rejected_until_the_first_drops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb-master-ui.tray.lock");
        let first = ExclusiveLock::try_acquire(&path).unwrap();
        assert!(first.is_some());
        assert!(ExclusiveLock::try_acquire(&path).unwrap().is_none());
        drop(first);
        assert!(ExclusiveLock::try_acquire(&path).unwrap().is_some());
    }

    #[test]
    fn window_and_tray_locks_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let tray = dir.path().join("tray.lock");
        let window = dir.path().join("window.lock");
        let _tray = ExclusiveLock::try_acquire(&tray).unwrap().unwrap();
        assert!(ExclusiveLock::try_acquire(&window).unwrap().is_some());
    }
}
