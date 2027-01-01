use rgb_daemon::openrgb_launch::{
    cmdline_is_openrgb_runtime, cmdline_is_openrgb_server, cmdline_looks_like_openrgb,
    launch_openrgb, openrgb_listening, should_restart_managed_launch, stop_managed_openrgb,
    OPENRGB_READY_GRACE,
};
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::thread;
use std::time::{Duration, Instant};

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
    assert!(!cmdline_looks_like_openrgb(
        "/tmp/rgb-daemon/openrgb_launch-test --nocapture"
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

#[test]
fn live_launch_is_never_restarted_before_or_after_the_ready_grace() {
    assert!(!should_restart_managed_launch(true, false, false));
    assert!(!should_restart_managed_launch(true, true, false));
    assert!(!should_restart_managed_launch(false, false, false));
    assert!(should_restart_managed_launch(false, true, false));
    assert!(!should_restart_managed_launch(false, true, true));
    assert!(OPENRGB_READY_GRACE >= Duration::from_secs(90));
}

#[test]
fn appimage_fork_with_delayed_bind_launches_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let appimage = dir.path().join("OpenRGB_fake.AppImage");
    fs::write(
        &appimage,
        r#"#!/bin/sh
port=6742
child=0
for arg in "$@"; do
  if [ "$child" = 1 ]; then
    port="$arg"
    child=0
  fi
  if [ "$arg" = "--server-port" ]; then
    child=1
  fi
done
if [ "$OPENRGB_FAKE_CHILD" = 1 ]; then
  sleep 20
  python3 - "$port" <<'PY'
import socket, sys, time
port = int(sys.argv[1])
sock = socket.socket()
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
sock.bind(("127.0.0.1", port))
sock.listen(1)
time.sleep(90)
PY
  exit 0
fi
# Detach so the parent runtime can exit without SIGHUP'ing the server child.
setsid env OPENRGB_FAKE_CHILD=1 "$0" "$@" >/dev/null 2>&1 &
exit 0
"#,
    )
    .unwrap();
    let mut perms = fs::metadata(&appimage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&appimage, perms).unwrap();

    let mut launches = 0;
    let mut managed = launch_openrgb(&appimage, port).expect("first launch");
    launches += 1;

    let deadline = Instant::now() + Duration::from_secs(28);
    let mut saw_alive_after_parent_exit = false;
    while Instant::now() < deadline {
        let listening = openrgb_listening("127.0.0.1", port);
        let alive = managed.launch_set_alive();
        if alive && !listening {
            saw_alive_after_parent_exit = true;
        }
        if should_restart_managed_launch(alive, managed.ready_grace_elapsed(), listening) {
            stop_managed_openrgb(&mut managed);
            managed = launch_openrgb(&appimage, port).expect("relaunch");
            launches += 1;
        }
        if listening && saw_alive_after_parent_exit {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }

    let listening = openrgb_listening("127.0.0.1", port);
    stop_managed_openrgb(&mut managed);
    assert!(
        saw_alive_after_parent_exit,
        "launch set must stay alive after the AppImage parent exits"
    );
    assert!(listening, "fake server should bind after 20s");
    assert_eq!(launches, 1, "delayed bind must not trigger a second launch");
}
