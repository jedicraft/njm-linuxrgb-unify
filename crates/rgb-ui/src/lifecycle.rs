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

/// A held lock is not enough to skip Open. The holder must be this binary and answer.
pub fn should_replace_existing_window(same_binary: bool, responded: bool) -> bool {
    !same_binary || !responded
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

    #[test]
    fn stale_or_replaced_window_is_not_treated_as_open() {
        assert!(should_replace_existing_window(true, false));
        assert!(should_replace_existing_window(false, true));
        assert!(!should_replace_existing_window(true, true));
    }
}
