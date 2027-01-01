use rgb_daemon::evdev::{
    encode_input_event, find_keyboard_event_in, find_keyboard_events_in, parse_presses,
    EvdevKeyboard,
};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

fn write_ids(dir: &Path, vid: &str, pid: &str) {
    fs::create_dir_all(dir.join("id")).unwrap();
    fs::write(dir.join("id/vendor"), format!("{vid}\n")).unwrap();
    fs::write(dir.join("id/product"), format!("{pid}\n")).unwrap();
}

#[test]
fn discovers_g513_keyboard_event_by_vid_pid_without_hardcoded_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let usb = root.join("devices/usb1/1-7/1-7.2");
    let keyboard = usb.join("1-7.2:1.0/0003:046D:C33C.0001/input/input4");
    let consumer = usb.join("1-7.2:1.1/0003:046D:C33C.0002/input/input5");
    fs::create_dir_all(&keyboard).unwrap();
    fs::create_dir_all(&consumer).unwrap();
    write_ids(&keyboard, "046d", "c33c");
    write_ids(&consumer, "046d", "c33c");
    fs::write(
        keyboard.join("name"),
        "Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
    )
    .unwrap();
    fs::write(consumer.join("name"), "Logitech G513 Consumer Control\n").unwrap();
    // KEY_A is bit 30. Highest word printed first.
    fs::create_dir_all(keyboard.join("capabilities")).unwrap();
    fs::create_dir_all(consumer.join("capabilities")).unwrap();
    fs::write(keyboard.join("capabilities/key"), "0 0 0 40000000\n").unwrap();
    fs::write(consumer.join("capabilities/key"), "0 0 0 0\n").unwrap();

    let class = root.join("class/input");
    fs::create_dir_all(class.join("event11")).unwrap();
    fs::create_dir_all(class.join("event12")).unwrap();
    symlink(&consumer, class.join("event11/device")).unwrap();
    symlink(&keyboard, class.join("event12/device")).unwrap();

    let found = find_keyboard_event_in(&class, &root.join("dev"))
        .unwrap()
        .expect("keyboard event");
    assert!(found.path.ends_with("event12"));
    assert!(found.name.to_ascii_lowercase().contains("keyboard"));
}

#[test]
fn ignores_other_vendors_and_survives_renumbering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let other = root.join("devices/input/input1");
    let keyboard = root.join("devices/input/input9");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&keyboard).unwrap();
    write_ids(&other, "046d", "c52b");
    write_ids(&keyboard, "046d", "c33c");
    fs::write(other.join("name"), "USB Receiver\n").unwrap();
    fs::write(keyboard.join("name"), "G513 Keyboard\n").unwrap();
    fs::create_dir_all(keyboard.join("capabilities")).unwrap();
    fs::write(keyboard.join("capabilities/key"), "40000000\n").unwrap();

    let class = root.join("class/input");
    fs::create_dir_all(class.join("event2")).unwrap();
    fs::create_dir_all(class.join("event19")).unwrap();
    symlink(&other, class.join("event2/device")).unwrap();
    symlink(&keyboard, class.join("event19/device")).unwrap();

    let found = find_keyboard_event_in(&class, &root.join("dev"))
        .unwrap()
        .unwrap();
    assert!(found.path.ends_with("event19"));
}

#[test]
fn opens_every_g513_event_node_that_reports_ev_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let usb = root.join("devices/usb1/1-7/1-7.2");
    let boot = usb.join("1-7.2:1.0/0003:046D:C33C.0001/input/input4");
    let extra = usb.join("1-7.2:1.1/0003:046D:C33C.0002/input/input5");
    fs::create_dir_all(&boot).unwrap();
    fs::create_dir_all(&extra).unwrap();
    write_ids(&boot, "046d", "c33c");
    write_ids(&extra, "046d", "c33c");
    fs::write(
        boot.join("name"),
        "Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
    )
    .unwrap();
    fs::write(
        extra.join("name"),
        "Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
    )
    .unwrap();
    fs::create_dir_all(boot.join("capabilities")).unwrap();
    fs::create_dir_all(extra.join("capabilities")).unwrap();
    // EV_KEY is bit 1.
    fs::write(boot.join("capabilities/ev"), "3\n").unwrap();
    fs::write(extra.join("capabilities/ev"), "3\n").unwrap();

    let class = root.join("class/input");
    fs::create_dir_all(class.join("event14")).unwrap();
    fs::create_dir_all(class.join("event15")).unwrap();
    symlink(&boot, class.join("event14/device")).unwrap();
    symlink(&extra, class.join("event15/device")).unwrap();

    let found = find_keyboard_events_in(&class, &root.join("dev")).unwrap();
    let paths: Vec<String> = found
        .iter()
        .map(|node| node.path.display().to_string())
        .collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.iter().any(|path| path.ends_with("event14")));
    assert!(paths.iter().any(|path| path.ends_with("event15")));
}

#[test]
fn reader_counts_presses_from_raw_input_event_bytes() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&encode_input_event(0x01, 30, 1)); // KEY_A press
    bytes.extend_from_slice(&encode_input_event(0x00, 0, 0)); // SYN
    bytes.extend_from_slice(&encode_input_event(0x01, 30, 0)); // release
    bytes.extend_from_slice(&encode_input_event(0x01, 30, 2)); // repeat
    bytes.extend_from_slice(&encode_input_event(0x01, 31, 1)); // KEY_S press
    let parsed = parse_presses(&bytes);
    assert_eq!(parsed.raw_events, 5);
    assert_eq!(parsed.presses.len(), 2);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("event-test");
    fs::write(&path, &bytes).unwrap();
    let mut reader = EvdevKeyboard::open(&path).unwrap();
    let polled = reader.poll_presses().unwrap();
    assert_eq!(polled.raw_events, 5);
    assert_eq!(polled.presses.len(), 2);
    assert_eq!(reader.raw_events(), 5);
}
