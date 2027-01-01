//! Tray vs window lifetime. The tray process never hosts the control window.

/// Tray mode must not create a native window. `--window` and screenshot modes do.
pub fn tray_process_creates_window() -> bool {
    false
}

/// A `--window` process never starts a tray icon.
pub fn window_process_creates_tray() -> bool {
    false
}

/// Open should spawn a window child only when none is already running.
pub fn should_spawn_window_child(window_already_running: bool) -> bool {
    !window_already_running
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_never_creates_a_window_and_window_never_creates_a_tray() {
        assert!(!tray_process_creates_window());
        assert!(!window_process_creates_tray());
    }

    #[test]
    fn open_does_not_spawn_a_second_window() {
        assert!(should_spawn_window_child(false));
        assert!(!should_spawn_window_child(true));
    }
}
