use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use rgb_core::import_lianli::import_lianli_config;
use std::path::Path;

#[test]
fn imports_testdata_lianli_config() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/lianli-config.json");
    let profile = import_lianli_config(&path).unwrap();
    let device = profile.devices.get("hid:0416:7395:1-10.1").unwrap();
    assert_eq!(
        device.zones[0].effect,
        Effect::Static {
            color: Rgb::DEFAULT_PURPLE
        }
    );
    assert_eq!(device.lcd.as_ref().unwrap().brightness, Some(80));
}
