use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

pub struct FakeHidraw {
    pub sys_root: PathBuf,
    pub class: PathBuf,
    pub dev_root: PathBuf,
    pub node: PathBuf,
}

impl FakeHidraw {
    pub fn create(dir: &Path) -> Self {
        let sys_root = dir.join("sys");
        let usb = sys_root.join("devices/usb1/1-7/1-7.2");
        let vendor = usb.join("1-7.2:1.1/0003:046D:C33C.0002");
        fs::create_dir_all(&vendor).unwrap();
        fs::write(usb.join("idVendor"), "046d\n").unwrap();
        fs::write(usb.join("idProduct"), "c33c\n").unwrap();
        fs::write(usb.join("serial"), "HARNESSG512\n").unwrap();
        fs::write(usb.join("product"), "G513 RGB MECHANICAL GAMING KEYBOARD\n").unwrap();
        fs::write(usb.join("1-7.2:1.1/bInterfaceNumber"), "01\n").unwrap();
        fs::write(
            vendor.join("uevent"),
            "HID_ID=0003:0000046D:0000C33C\nHID_NAME=Logitech G513 RGB MECHANICAL GAMING KEYBOARD\n",
        )
        .unwrap();
        fs::write(
            vendor.join("report_descriptor"),
            [0x06, 0x43, 0xff, 0x85, 0x11, 0x85, 0x12],
        )
        .unwrap();
        let class = sys_root.join("class/hidraw");
        fs::create_dir_all(class.join("hidraw3")).unwrap();
        symlink(&vendor, class.join("hidraw3/device")).unwrap();
        let dev_root = dir.join("dev");
        fs::create_dir_all(&dev_root).unwrap();
        let node = dev_root.join("hidraw3");
        fs::write(&node, []).unwrap();
        Self {
            sys_root,
            class,
            dev_root,
            node,
        }
    }

    pub fn disappear(&self) {
        let _ = fs::remove_file(&self.node);
        let _ = fs::remove_file(self.class.join("hidraw3/device"));
    }
}
