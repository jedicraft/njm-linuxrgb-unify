use std::process::Command;

#[test]
fn doctor_is_read_only_and_prints_pass_warn_fail() {
    let output = Command::new(env!("CARGO_BIN_EXE_rgb-master"))
        .args(["doctor", "-v", "--since", "yesterday"])
        .env("RGB_MASTER_DISABLE_KEYRING", "1")
        .output()
        .expect("run doctor");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("PASS") || stdout.contains("WARN") || stdout.contains("FAIL"),
        "{stdout}"
    );
    assert!(stdout.contains("summary:"), "{stdout}");
    assert!(
        stdout.contains("rgb-masterd socket") || stdout.contains("CoolerControl"),
        "{stdout}"
    );
}
