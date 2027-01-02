//! Runtime checks for the desktop crates upgraded with the UI stack.
//! These calls compile either way; the failure mode is a panic once a session
//! bus is contacted. The portal file chooser is not opened here: a live portal
//! would block the test on a dialog.

use ksni::TrayMethods;
use std::time::Duration;

struct ProbeTray;

impl ksni::Tray for ProbeTray {
    fn id(&self) -> String {
        "rgb-master-probe".into()
    }
}

#[test]
fn ksni_tray_spawn_does_not_panic() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime for ksni 0.4");

    let tray = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), ProbeTray.spawn()).await
        })
    }));
    let tray = tray.expect("ksni tray spawn panicked");
    match tray {
        Ok(Ok(_handle)) => {}
        Ok(Err(err)) => {
            assert!(!err.to_string().is_empty(), "ksni returned an empty error");
        }
        Err(_) => {}
    }
}

#[test]
fn ashpd_file_chooser_builder_accepts_the_filters_the_ui_sends() {
    // ashpd 0.14 changed the request builder. Building the same request the
    // LCD picker sends must not panic before any portal call.
    let filter = ashpd::desktop::file_chooser::FileFilter::new("Media")
        .glob("*.png")
        .glob("*.mp4");
    let _request = ashpd::desktop::file_chooser::SelectedFiles::open_file()
        .title("Choose LCD media")
        .accept_label("Choose")
        .modal(true)
        .multiple(false)
        .filter(filter);
}
