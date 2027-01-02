use std::fs;
use std::path::{Path, PathBuf};

pub struct FakeHwmon {
    pub root: PathBuf,
}

impl FakeHwmon {
    pub fn create(dir: &Path) -> Self {
        let root = dir.join("sys/class/hwmon");
        let chip = root.join("hwmon0");
        fs::create_dir_all(&chip).unwrap();
        fs::write(chip.join("name"), "nct6798\n").unwrap();
        fs::write(chip.join("fan1_input"), "980\n").unwrap();
        fs::write(chip.join("fan7_input"), "2100\n").unwrap();
        fs::write(chip.join("pwm1"), "102\n").unwrap();
        fs::write(chip.join("pwm7"), "255\n").unwrap();
        fs::write(chip.join("temp1_input"), "42000\n").unwrap();
        Self { root }
    }
}
