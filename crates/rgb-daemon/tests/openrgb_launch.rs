use rgb_daemon::openrgb_launch::{
    cmdline_is_openrgb_runtime, cmdline_is_openrgb_server, cmdline_looks_like_openrgb,
    launch_openrgb, log_belongs_to_launch, openrgb_listening, openrgb_port_bindable,
    prepare_managed_openrgb_config_in, should_restart_managed_launch, stop_managed_openrgb,
    wait_for_openrgb_launch_slot,
    OpenRgbCrashLoop, G512_OPENRGB_DETECTORS, OPENRGB_BACKOFF_CAP, OPENRGB_BACKOFF_START,
    OPENRGB_MAX_QUICK_FAILURES, OPENRGB_QUICK_FAILURE_WINDOW, OPENRGB_READY_GRACE,
    OPENRGB_STOP_GRACE,
};
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicBool;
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
fn shipped_user_unit_does_not_set_no_new_privileges() {
    // Type-2 OpenRGB AppImages mount through setuid fusermount/fusermount3.
    // NoNewPrivileges=yes blocks that helper, so the child exits immediately
    // and the desktop reports "Cannot mount AppImage, please check your FUSE setup".
    let unit = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../deploy/rgb-master.user.service"
    ))
    .expect("shipped user unit");
    let sets_nnp = unit.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("NoNewPrivileges") && !trimmed.starts_with('#')
    });
    assert!(
        !sets_nnp,
        "deploy/rgb-master.user.service must not set NoNewPrivileges; AppImage FUSE mounts need fusermount"
    );
}

#[test]
fn crash_loop_backs_off_and_stops_after_quick_failures() {
    let mut crash = OpenRgbCrashLoop::new();
    let mut previous = Duration::ZERO;
    for failure in 1..OPENRGB_MAX_QUICK_FAILURES {
        let decision = crash.note_failure(
            Duration::from_millis(200),
            "AppImage: Cannot mount AppImage, please check your FUSE setup.",
        );
        assert!(!decision.give_up, "failure {failure} should still retry");
        assert!(
            decision.delay >= previous,
            "backoff must not shrink: {:?} then {:?}",
            previous,
            decision.delay
        );
        assert!(decision.delay <= OPENRGB_BACKOFF_CAP);
        previous = decision.delay;
    }
    assert!(previous >= OPENRGB_BACKOFF_START);
    let last = crash.note_failure(
        Duration::from_millis(200),
        "AppImage: Cannot mount AppImage, please check your FUSE setup.",
    );
    assert!(last.give_up);
    assert_eq!(last.quick_failures, OPENRGB_MAX_QUICK_FAILURES);
    assert!(crash.gave_up());
    let reason = crash.reason().expect("surfaced reason");
    assert!(reason.contains("FUSE"), "{reason}");
    assert!(reason.contains("Stopped relaunching"), "{reason}");

    crash.note_healthy();
    assert!(!crash.gave_up());
    let slow = crash.note_failure(
        OPENRGB_QUICK_FAILURE_WINDOW + Duration::from_secs(1),
        "exited",
    );
    assert!(!slow.give_up);
    assert_eq!(slow.quick_failures, 0);

    for _ in 0..OPENRGB_MAX_QUICK_FAILURES + 2 {
        let delay = crash.note_transient("OpenRGB executable not found");
        assert!(delay <= OPENRGB_BACKOFF_CAP);
        assert!(!crash.gave_up());
    }
    crash.note_launch_started();
    assert!(crash.reason().is_none());
}

#[test]
fn fuse_mount_exit_is_a_quick_failure_and_stops_the_relaunch_loop() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let appimage = dir.path().join("OpenRGB_fuse.AppImage");
    fs::write(
        &appimage,
        r#"#!/bin/sh
echo "AppImage: Cannot mount AppImage, please check your FUSE setup." >&2
exit 1
"#,
    )
    .unwrap();
    let mut perms = fs::metadata(&appimage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&appimage, perms).unwrap();

    let mut crash = OpenRgbCrashLoop::new();
    let mut launches = 0;
    for _ in 0..OPENRGB_MAX_QUICK_FAILURES {
        let mut managed = launch_openrgb(&appimage, port).expect("launch crashing AppImage");
        launches += 1;
        let deadline = Instant::now() + Duration::from_secs(3);
        while managed.launch_set_alive() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !managed.launch_set_alive(),
            "FUSE failure must exit instead of staying mounted"
        );
        // stderr is copied on a helper thread; give the FUSE line a moment to land.
        let stderr_deadline = Instant::now() + Duration::from_secs(1);
        while managed.stderr_text().is_empty() && Instant::now() < stderr_deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let lived = managed.launched_for();
        let stderr = managed.stderr_text();
        stop_managed_openrgb(&mut managed);
        assert!(
            lived < OPENRGB_QUICK_FAILURE_WINDOW,
            "FUSE mount failure exited after {lived:?}"
        );
        let decision = crash.note_failure(lived, &stderr);
        if launches < OPENRGB_MAX_QUICK_FAILURES {
            assert!(!decision.give_up);
        } else {
            assert!(decision.give_up);
        }
    }
    assert_eq!(launches, OPENRGB_MAX_QUICK_FAILURES);
    assert!(crash.gave_up());
    let reason = crash.reason().unwrap_or_default();
    assert!(reason.contains("FUSE"), "{reason}");
}

#[test]
fn bind_error_log_from_a_previous_launch_is_ignored() {
    let launched_for = Duration::from_secs(1);
    let stale = std::time::SystemTime::now() - Duration::from_secs(30);
    let current = std::time::SystemTime::now();
    assert!(!log_belongs_to_launch(stale, launched_for));
    assert!(log_belongs_to_launch(current, launched_for));
}

#[test]
fn live_launch_is_never_restarted_before_or_after_the_ready_grace() {
    assert!(!should_restart_managed_launch(true, false, false));
    assert!(!should_restart_managed_launch(true, true, false));
    // A dead launch retries as soon as the port is free, without waiting out the grace.
    assert!(should_restart_managed_launch(false, false, false));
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

#[test]
fn dying_previous_server_holds_port_then_launch_once() {
    assert!(OPENRGB_STOP_GRACE >= Duration::from_secs(10));

    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Hold the SDK port in-process so the test does not depend on a helper
    // script surviving long enough for python to open it.
    let holder_child = thread::spawn(move || {
        thread::sleep(Duration::from_secs(2));
        drop(listener);
    });

    let launches = dir.path().join("launches");
    let appimage = dir.path().join("OpenRGB_fake.AppImage");
    fs::write(
        &appimage,
        format!(
            r#"#!/bin/sh
port={port}
for arg in "$@"; do
  :
done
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
echo launch >> "{launches}"
python3 - "$port" <<'PY'
import socket, sys, time
port = int(sys.argv[1])
sock = socket.socket()
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
try:
    sock.bind(("127.0.0.1", port))
except OSError:
    print("Could not bind network socket. Is port already being used?", file=sys.stderr)
    sys.exit(1)
sock.listen(1)
time.sleep(30)
PY
"#,
            launches = launches.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&appimage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&appimage, perms).unwrap();

    let listen_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < listen_deadline && !openrgb_listening("127.0.0.1", port) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        openrgb_listening("127.0.0.1", port),
        "previous server should still hold the SDK port"
    );

    let cancel = AtomicBool::new(false);
    let waited = wait_for_openrgb_launch_slot(port, &appimage, Duration::from_millis(400), &cancel);
    assert!(
        !waited,
        "must not treat a still-bound port as a free launch slot"
    );
    assert!(
        !launches.exists(),
        "must not launch while the previous server still holds the port"
    );

    let slot_free = wait_for_openrgb_launch_slot(port, &appimage, Duration::from_secs(5), &cancel);
    let _ = holder_child.join();
    assert!(
        slot_free,
        "launch slot should free after the previous server exits"
    );
    assert!(!openrgb_listening("127.0.0.1", port));

    let mut managed = launch_openrgb(&appimage, port).expect("launch after port freed");
    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < ready_deadline && !openrgb_listening("127.0.0.1", port) {
        thread::sleep(Duration::from_millis(50));
    }
    let listening = openrgb_listening("127.0.0.1", port);
    let launch_count = fs::read_to_string(&launches)
        .unwrap_or_default()
        .lines()
        .count();
    stop_managed_openrgb(&mut managed);
    assert!(
        listening,
        "replacement OpenRGB should bind after the port is free"
    );
    assert_eq!(
        launch_count, 1,
        "dying previous server must produce exactly one launch"
    );
}

#[test]
fn bound_port_blocks_launch_until_test_bind_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    // Bound, not listening, and without SO_REUSEADDR: the same bind OpenRGB uses
    // fails while this socket exists, even though nothing is in LISTEN.
    let holder_script = dir.path().join("hold_bound.py");
    fs::write(
        &holder_script,
        format!(
            r#"#!/usr/bin/env python3
import socket, time
sock = socket.socket()
sock.bind(("127.0.0.1", {port}))
time.sleep(30)
"#
        ),
    )
    .unwrap();
    let mut holder = std::process::Command::new("python3")
        .arg(&holder_script)
        .spawn()
        .unwrap();
    let hold_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < hold_deadline && openrgb_port_bindable(port) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !openrgb_listening("127.0.0.1", port),
        "a bound non-listening socket must not look like a listener"
    );
    assert!(
        !openrgb_port_bindable(port),
        "test bind without SO_REUSEADDR must fail while the port is held"
    );

    let launches = dir.path().join("launches");
    let appimage = dir.path().join("OpenRGB_fake.AppImage");
    fs::write(
        &appimage,
        format!(
            r#"#!/bin/sh
port={port}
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
echo launch >> "{launches}"
python3 - "$port" <<'PY'
import socket, sys, time
port = int(sys.argv[1])
sock = socket.socket()
try:
    sock.bind(("127.0.0.1", port))
except OSError:
    print("Could not bind network socket. Is port already being used?", file=sys.stderr)
    sys.exit(1)
sock.listen(1)
time.sleep(30)
PY
"#,
            launches = launches.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&appimage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&appimage, perms).unwrap();

    let cancel = AtomicBool::new(false);
    let waited = wait_for_openrgb_launch_slot(port, &appimage, Duration::from_millis(400), &cancel);
    assert!(
        !waited,
        "must not launch while a no-REUSEADDR bind would fail"
    );
    assert!(!launches.exists());

    let _ = holder.kill();
    let _ = holder.wait();
    let slot_free = wait_for_openrgb_launch_slot(port, &appimage, Duration::from_secs(3), &cancel);
    assert!(slot_free, "launch slot should free after the holder closes");
    assert!(openrgb_port_bindable(port));

    let mut managed = launch_openrgb(&appimage, port).expect("launch after bind succeeds");
    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < ready_deadline && !openrgb_listening("127.0.0.1", port) {
        thread::sleep(Duration::from_millis(50));
    }
    let listening = openrgb_listening("127.0.0.1", port);
    let launch_count = fs::read_to_string(&launches)
        .unwrap_or_default()
        .lines()
        .count();
    stop_managed_openrgb(&mut managed);
    assert!(
        listening,
        "OpenRGB stand-in should bind after the port is free"
    );
    assert_eq!(launch_count, 1, "held port must produce exactly one launch");
}

#[test]
fn managed_openrgb_config_disables_g512_without_writing_user_settings() {
    let root = tempfile::tempdir().unwrap();
    let user = root.path().join("OpenRGB");
    let managed = root.path().join("rgb-master/openrgb");
    fs::create_dir_all(&user).unwrap();
    fs::write(user.join("sizes.ors"), b"zone-sizes").unwrap();
    fs::write(
        user.join("OpenRGB.json"),
        r#"{
            "Detectors": {
                "detectors": {
                    "Logitech G512 RGB": true,
                    "ENE SMBus DRAM": true
                }
            }
        }"#,
    )
    .unwrap();
    let before = fs::read_to_string(user.join("OpenRGB.json")).unwrap();

    prepare_managed_openrgb_config_in(Some(&user), &managed).unwrap();

    assert_eq!(
        fs::read_to_string(user.join("OpenRGB.json")).unwrap(),
        before,
        "user OpenRGB.json must stay unchanged"
    );
    assert_eq!(fs::read(managed.join("sizes.ors")).unwrap(), b"zone-sizes");
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(managed.join("OpenRGB.json")).unwrap()).unwrap();
    for name in G512_OPENRGB_DETECTORS {
        assert_eq!(written["Detectors"]["detectors"][name], false);
    }
    assert_eq!(written["Detectors"]["detectors"]["ENE SMBus DRAM"], true);
}
