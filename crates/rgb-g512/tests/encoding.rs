use rgb_core::color::Rgb;
use rgb_core::effect::Effect;
use rgb_core::LightingBackend;
use rgb_g512::backend::G512Backend;
use rgb_g512::keys::{lookup_key, KeyGroup};
use rgb_g512::protocol::{
    commit_packet, encode_key_colors, native_effect_packet, EffectPart, NativeEffect, LONG_REPORT,
    SHORT_REPORT,
};
use rgb_g512::transport::RecordingTransport;
use std::collections::BTreeMap;

#[test]
fn commit_packet_matches_g810_led() {
    let pkt = commit_packet();
    assert_eq!(pkt.len(), SHORT_REPORT);
    assert_eq!(&pkt[0..4], &[0x11, 0xff, 0x0c, 0x5a]);
}

#[test]
fn native_effect_packets_for_all_modes() {
    let color = Rgb::DEFAULT_PURPLE;
    let static_keys = native_effect_packet(NativeEffect::Static, EffectPart::Keys, color, 0);
    assert_eq!(&static_keys[0..6], &[0x11, 0xff, 0x0d, 0x3c, 0x00, 0x01]);
    assert_eq!(&static_keys[6..9], &[0x5A, 0x23, 0x78]);

    let off = native_effect_packet(NativeEffect::Off, EffectPart::Logo, Rgb::BLACK, 0);
    assert_eq!(off[4], 0x01);
    assert_eq!(off[5], 0x00);

    let breathing = native_effect_packet(NativeEffect::Breathing, EffectPart::Keys, color, 2000);
    assert_eq!(breathing[5], 0x02);
    assert_eq!(u16::from_be_bytes([breathing[9], breathing[10]]), 2000);

    let cycle = native_effect_packet(NativeEffect::Cycle, EffectPart::Keys, Rgb::WHITE, 5000);
    assert_eq!(cycle[5], 0x03);
    assert_eq!(u16::from_be_bytes([cycle[11], cycle[12]]), 5000);
}

#[test]
fn per_key_direct_packets_use_g512_headers() {
    let esc = lookup_key("esc").unwrap();
    let logo = lookup_key("logo").unwrap();
    let caps = lookup_key("caps").unwrap();
    let mute = lookup_key("mute").unwrap();
    assert_eq!(esc.group(), KeyGroup::Keys);
    assert_eq!(esc.code(), 0x29);

    let reports = encode_key_colors(&[
        (logo, Rgb::DEFAULT_PURPLE),
        (caps, Rgb::WHITE),
        (mute, Rgb::new(255, 0, 0)),
        (esc, Rgb::DEFAULT_PURPLE),
        (lookup_key("a").unwrap(), Rgb::new(0, 255, 0)),
    ]);
    assert!(
        reports.iter().all(|r| r[0] != 0x11 || r.len() != SHORT_REPORT),
        "G512/G513 logo is driven by native effects, not per-key 0x11 packets"
    );
    assert!(reports
        .iter()
        .any(|r| r.len() == LONG_REPORT
            && r[0..8] == [0x12, 0xff, 0x0c, 0x3a, 0x00, 0x01, 0x00, 0x0e]));
    assert!(reports.iter().any(|r| r.len() == LONG_REPORT
        && r[0..8] == [0x12, 0xff, 0x0c, 0x3a, 0x00, 0x40, 0x00, 0x05]));
    let keys = reports
        .iter()
        .find(|r| r[0..8] == [0x12, 0xff, 0x0c, 0x3a, 0x00, 0x01, 0x00, 0x0e])
        .unwrap();
    assert_eq!(keys[8], 0x29);
    assert_eq!(&keys[9..12], &[0x5A, 0x23, 0x78]);
}

#[test]
fn backend_records_static_and_direct_sequences() {
    let mut backend = G512Backend::new(RecordingTransport::default());
    backend
        .apply_effect(&Effect::Static {
            color: Rgb::DEFAULT_PURPLE,
        })
        .unwrap();
    backend.apply_effect(&Effect::Off).unwrap();
    backend
        .apply_effect(&Effect::Breathing {
            color: Rgb::DEFAULT_PURPLE,
            period_ms: 1500,
        })
        .unwrap();
    backend
        .apply_effect(&Effect::Cycle { period_ms: 3000 })
        .unwrap();

    let mut colors = BTreeMap::new();
    colors.insert("esc".into(), Rgb::DEFAULT_PURPLE);
    colors.insert("f1".into(), Rgb::WHITE);
    backend
        .apply_effect(&Effect::Direct {
            colors,
            fill: Some(Rgb::BLACK),
        })
        .unwrap();

    let devices = backend.discover().unwrap();
    assert_eq!(devices[0].backend, rgb_core::BackendKind::G512);
}

#[test]
fn key_name_aliases_resolve() {
    assert_eq!(lookup_key("ESC").unwrap(), lookup_key("esc").unwrap());
    assert_eq!(lookup_key("caps-lock").unwrap().code(), 0x39);
    assert!(lookup_key("not-a-key").is_err());
}
