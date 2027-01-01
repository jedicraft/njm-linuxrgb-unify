use rgb_daemon::evdev::find_keyboard_event_in;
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
