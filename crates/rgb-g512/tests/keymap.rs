use rgb_g512::keys::{lookup_key, KeyGroup};
use rgb_g512::layout::{
    addr_from_hid_usage, addr_from_linux_key, all_defs, builtin_groups, def_by_name, hid_usage_for,
    linux_key_for,
};

#[test]
fn hid_usage_matches_g512_led_id_for_letters() {
    let a = lookup_key("a").unwrap();
    assert_eq!(a.group(), KeyGroup::Keys);
    assert_eq!(a.code(), 0x04);
    assert_eq!(hid_usage_for(a), Some(0x04));
    assert_eq!(addr_from_hid_usage(0x04), Some(a));
    assert_eq!(linux_key_for(a), Some(30)); // KEY_A
    assert_eq!(addr_from_linux_key(30), Some(a));
}

#[test]
fn linux_key_esc_and_wasd_resolve() {
    assert_eq!(addr_from_linux_key(1), lookup_key("esc").ok());
    assert_eq!(addr_from_linux_key(17), lookup_key("w").ok());
    assert_eq!(addr_from_linux_key(32), lookup_key("d").ok());
    assert_eq!(addr_from_linux_key(103), lookup_key("up").ok());
}

#[test]
fn logo_and_indicators_are_in_the_typed_map() {
    let logo = def_by_name("logo").unwrap();
    assert_eq!(logo.addr.group(), KeyGroup::Logo);
    assert!(logo.linux_key.is_none());
    let caps = def_by_name("caps").unwrap();
    assert_eq!(caps.addr.group(), KeyGroup::Indicators);
    assert_eq!(caps.addr.code(), 0x03);
}

#[test]
fn named_groups_cover_wasd_arrows_f_row_and_number_row() {
    let groups = builtin_groups();
    assert_eq!(groups["wasd"], vec!["w", "a", "s", "d"]);
    assert_eq!(groups["arrows"], vec!["up", "left", "down", "right"]);
    assert!(groups["f_row"].contains(&"f1".into()));
    assert!(groups["f_row"].contains(&"f12".into()));
    assert_eq!(groups["number_row"].len(), 10);
}

#[test]
fn ansi_layout_places_w_above_s_and_esc_left_of_f1() {
    let w = def_by_name("w").unwrap();
    let s = def_by_name("s").unwrap();
    let esc = def_by_name("esc").unwrap();
    let f1 = def_by_name("f1").unwrap();
    assert!(w.y < s.y);
    assert!(esc.x < f1.x);
    assert!(all_defs().iter().any(|key| key.name == "space"));
}

#[test]
fn aliases_share_led_ids() {
    assert_eq!(lookup_key("n1").unwrap(), lookup_key("1").unwrap());
    assert_eq!(lookup_key("delete").unwrap(), lookup_key("del").unwrap());
    assert_eq!(
        def_by_name("right").unwrap().addr,
        lookup_key("arrow_right").unwrap()
    );
}
