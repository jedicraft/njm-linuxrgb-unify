use rgb_g512::transport::{descriptor_has_led_reports, find_keyboards_in};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

fn write_uevent(dir: &Path, vid: &str, pid: &str) {
    fs::write(
        dir.join("uevent"),
        format!("HID_ID=0003:0000{vid}:0000{pid}\nHID_NAME=Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n"),
    )
    .unwrap();
}

#[test]
fn vendor_descriptor_requires_reports_11_and_12() {
    let descriptor = [
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, 0xc0, 0x06, 0x43, 0xff, 0x0a, 0x02, 0x06,
        0xa1, 0x01, 0x85, 0x11, 0xc0, 0x06, 0x43, 0xff, 0x0a, 0x04, 0x06, 0xa1, 0x01, 0x85, 0x12,
        0xc0,
    ];
    assert!(descriptor_has_led_reports(&descriptor));
    assert!(!descriptor_has_led_reports(&[0x05, 0x01, 0x85, 0x01]));
}

#[test]
fn sysfs_walk_resolves_hidraw_device_symlink_and_picks_vendor_interface() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let usb = root.join("devices/usb1/1-7/1-7.2");
    let boot = usb.join("1-7.2:1.0/0003:046D:C33C.0001");
    let vendor = usb.join("1-7.2:1.1/0003:046D:C33C.0002");
    fs::create_dir_all(&boot).unwrap();
    fs::create_dir_all(&vendor).unwrap();
    fs::create_dir_all(usb.join("1-7.2:1.0")).unwrap();
    fs::create_dir_all(usb.join("1-7.2:1.1")).unwrap();
    fs::write(usb.join("idVendor"), "046d\n").unwrap();
    fs::write(usb.join("idProduct"), "c33c\n").unwrap();
    fs::write(usb.join("product"), "G513 RGB MECHANICAL GAMING KEYBOARD\n").unwrap();
    fs::write(usb.join("1-7.2:1.0/bInterfaceNumber"), "00\n").unwrap();
    fs::write(usb.join("1-7.2:1.1/bInterfaceNumber"), "01\n").unwrap();
    write_uevent(&boot, "046D", "C33C");
    write_uevent(&vendor, "046D", "C33C");
    fs::write(boot.join("report_descriptor"), [0x05, 0x01, 0x85, 0x01]).unwrap();
    fs::write(
        vendor.join("report_descriptor"),
        [0x06, 0x43, 0xff, 0x85, 0x11, 0x85, 0x12],
    )
    .unwrap();

    let class = root.join("class/hidraw");
    fs::create_dir_all(class.join("hidraw12")).unwrap();
    fs::create_dir_all(class.join("hidraw13")).unwrap();
    symlink(&boot, class.join("hidraw12/device")).unwrap();
    symlink(&vendor, class.join("hidraw13/device")).unwrap();

    let found = find_keyboards_in(&class, &root.join("dev")).unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].hidraw.ends_with("hidraw13"));
    assert_eq!(found[0].pid, 0xc33c);
}
