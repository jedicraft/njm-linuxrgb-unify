use rgb_core::profile::Profile;
use rgb_core::store::{sanitize_profile_name, ProfileStore};

#[test]
fn profile_names_cannot_escape_the_store() {
    for name in ["../etc/passwd", "foo/bar", "foo\\bar", "..", ".", "", "a/../b"] {
        assert!(
            sanitize_profile_name(name).is_err(),
            "expected {name:?} to be rejected"
        );
    }
    assert_eq!(sanitize_profile_name(" night ").unwrap(), "night");
}

#[test]
fn store_refuses_to_write_outside_its_root() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProfileStore::new(dir.path());
    let mut profile = Profile::new("../escape");
    assert!(store.save(&profile).is_err());
    profile.name = "safe-name".into();
    store.save(&profile).unwrap();
    assert!(dir.path().join("safe-name.toml").is_file());
    assert!(store.load("../escape").is_err());
}
