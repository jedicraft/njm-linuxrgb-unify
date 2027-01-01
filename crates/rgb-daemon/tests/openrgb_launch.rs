use rgb_daemon::openrgb_launch::cmdline_looks_like_openrgb;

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
