use rgb_g512::transport::{HidTransport, HidrawTransport};
use std::fs::OpenOptions;

#[test]
fn hid_reports_must_fit_the_long_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hidraw-fake");
    OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut transport = HidrawTransport::open(&path).unwrap();
    let err = transport.write_report(&[0u8; 65]).unwrap_err();
    assert!(err.to_string().contains("HID report length"));
    transport.write_report(&[0u8; 64]).unwrap();
}
