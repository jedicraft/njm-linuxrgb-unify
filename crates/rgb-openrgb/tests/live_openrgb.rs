use rgb_core::color::Rgb;
use rgb_openrgb::OpenRgbClient;

fn live_addr() -> Option<String> {
    std::env::var("RGB_MASTER_OPENRGB_LIVE")
        .ok()
        .filter(|v| !v.is_empty())
}

#[test]
fn live_openrgb_1_0_rc2_lists_and_updates_dummy_device() {
    let Some(addr) = live_addr() else {
        eprintln!("skipping live OpenRGB test; set RGB_MASTER_OPENRGB_LIVE=127.0.0.1:16742");
        return;
    };
    let mut client = OpenRgbClient::connect(&addr).expect("connect to live OpenRGB SDK");
    assert_eq!(
        client.protocol(),
        5,
        "OpenRGB 1.0rc2 should negotiate SDK protocol 5"
    );
    let controllers = client
        .list_controllers()
        .expect("parse live controller descriptions");
    assert!(
        !controllers.is_empty(),
        "expected at least the dummy/debug device"
    );
    let device = &controllers[0];
    assert!(!device.name.is_empty());
    assert!(!device.modes.is_empty());
    let count = device.leds.len().max(device.colors.len()).max(1);
    client
        .set_custom_mode(device.index)
        .expect("set custom/direct mode");
    client
        .update_leds(device.index, &vec![Rgb::new(255, 0, 170); count])
        .expect("update dummy LEDs");
}
