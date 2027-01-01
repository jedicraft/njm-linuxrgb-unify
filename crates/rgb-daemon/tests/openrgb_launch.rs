use rgb_daemon::openrgb_launch::{
    cmdline_is_openrgb_runtime, cmdline_is_openrgb_server, cmdline_looks_like_openrgb,
};

#[test]
fn detects_openrgb_binaries_appimages_and_apprun_children() {
    assert!(cmdline_looks_like_openrgb(
        "/usr/bin/openrgb --server --server-port 6742"
    ));
    assert!(cmdline_looks_like_openrgb(
        "/home/user/Applications/OpenRGB_1.0rc2_x86_64.AppImage --server --server-port 6742"
    ));
    assert!(cmdline_looks_like_openrgb(
        "/tmp/.mount_OpenRGrD2pcq/AppRun.wrapped --server --server-port 6742"
    ));
    assert!(cmdline_looks_like_openrgb(
        "/tmp/.mount_OpenRGabc123/AppRun --server"
    ));
    assert!(!cmdline_looks_like_openrgb(
        "/usr/bin/rgb-masterd --config x"
    ));
    assert!(!cmdline_looks_like_openrgb(
        "/usr/bin/AppRun.wrapped --help"
    ));
}

#[test]
fn appimage_runtime_is_not_counted_as_a_second_server() {
    let runtime =
        "/home/user/Applications/OpenRGB_1.0rc2_x86_64.AppImage --server --server-port 6742";
    let server = "/tmp/.mount_OpenRG0LKlIM/AppRun.wrapped --server --server-port 6742";
    assert!(cmdline_is_openrgb_runtime(runtime));
    assert!(!cmdline_is_openrgb_server(runtime));
    assert!(cmdline_is_openrgb_server(server));
    assert!(!cmdline_is_openrgb_runtime(server));
}
