//! Tray vs window lifetime. Closing the window hides it; only Quit exits the UI.

/// What the UI process should do when the control window is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// Close/hide the window and keep the tray process running.
    HideWindow,
    /// Tear down the UI process. The daemon is a separate service and keeps running.
    ExitUi,
}

/// Decide close-vs-quit. The window X button hides; tray **Quit UI** exits.
pub fn action_for_window_close(quit_requested: bool) -> CloseAction {
    if quit_requested {
        CloseAction::ExitUi
    } else {
        CloseAction::HideWindow
    }
}

/// Tray mode must not create a native window until the user opens one.
pub fn create_window_at_startup(open_window: bool, screenshot: bool) -> bool {
    open_window || screenshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_close_hides_and_tray_quit_exits_ui() {
        assert_eq!(action_for_window_close(false), CloseAction::HideWindow);
        assert_eq!(action_for_window_close(true), CloseAction::ExitUi);
    }

    #[test]
    fn tray_mode_creates_no_window_until_open() {
        assert!(!create_window_at_startup(false, false));
        assert!(create_window_at_startup(true, false));
        assert!(create_window_at_startup(false, true));
    }
}
