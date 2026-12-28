use rgb_daemon::openrgb_discover::{discover_openrgb, resolve_openrgb, ResolveContext};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

fn write_exec(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    File::create(path).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn ctx(root: &Path) -> ResolveContext {
    ResolveContext {
        env_bin: None,
        config_bin: None,
        config_appimage: None,
        path_var: String::new(),
        home: root.join("home/user"),
        home_scan_root: root.join("home"),
        system_bins: vec![
            root.join("usr/bin/openrgb"),
            root.join("usr/local/bin/openrgb"),
            root.join("opt/openrgb/openrgb"),
        ],
        opt_dir: root.join("opt"),
    }
}

#[test]
fn explicit_env_override_wins_over_path_and_appimage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let env_bin = root.join("custom/openrgb");
    let path_bin = root.join("path/openrgb");
    let appimage = root.join("home/user/Applications/OpenRGB_old.AppImage");
    write_exec(&env_bin);
    write_exec(&path_bin);
    write_exec(&appimage);

    let mut options = ctx(root);
    options.env_bin = Some(env_bin.clone());
    options.path_var = root.join("path").display().to_string();
    let resolved = resolve_openrgb(&options).unwrap();
    assert_eq!(resolved, env_bin);
}

#[test]
fn config_override_is_used_when_env_is_unset() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config_bin = root.join("configured/openrgb");
    write_exec(&config_bin);
    write_exec(&root.join("path/openrgb"));

    let mut options = ctx(root);
    options.config_bin = Some(config_bin.clone());
    options.path_var = root.join("path").display().to_string();
    assert_eq!(resolve_openrgb(&options).unwrap(), config_bin);
}

#[test]
fn path_beats_system_and_appimage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path_bin = root.join("path/openrgb");
    write_exec(&path_bin);
    write_exec(&root.join("usr/bin/openrgb"));
    write_exec(&root.join("home/user/Applications/OpenRGB.AppImage"));

    let mut options = ctx(root);
    options.path_var = root.join("path").display().to_string();
    assert_eq!(discover_openrgb(&options).unwrap(), path_bin);
}

#[test]
fn newest_appimage_is_selected_when_no_binary_exists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let older = root.join("home/user/Applications/OpenRGB_1.AppImage");
    let newer = root.join("opt/OpenRGB_2.AppImage");
    write_exec(&older);
    thread::sleep(Duration::from_millis(20));
    write_exec(&newer);

    let options = ctx(root);
    assert_eq!(discover_openrgb(&options).unwrap(), newer);
}

#[test]
fn root_service_scans_user_application_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let user_app = root.join("home/alice/Applications/OpenRGB_user.AppImage");
    write_exec(&user_app);

    let mut options = ctx(root);
    options.home = PathBuf::from("/root");
    assert_eq!(discover_openrgb(&options).unwrap(), user_app);
}

#[test]
fn rejects_ephemeral_tmp_mount_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = ctx(dir.path());
    options.env_bin = Some(PathBuf::from("/tmp/.mount_OpenRGabc123/usr/bin/openrgb"));
    let err = resolve_openrgb(&options).unwrap_err().to_string();
    assert!(err.contains("temporary mount"), "{err}");
}

#[test]
fn ignores_non_executable_appimages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("home/user/Applications/OpenRGB.AppImage");
    fs::create_dir_all(app.parent().unwrap()).unwrap();
    File::create(&app).unwrap();
    let options = ctx(root);
    assert!(discover_openrgb(&options).is_err());
}
