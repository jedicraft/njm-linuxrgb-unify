use std::os::unix::fs::symlink;
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

#[test]
fn media_import_does_not_follow_a_destination_symlink() {
    let _guard = ENV.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("lcd-media");
    std::fs::create_dir_all(&media).unwrap();
    let source = dir.path().join("clip.mp4");
    std::fs::write(&source, b"video-bytes").unwrap();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, b"keep-me").unwrap();
    symlink(&outside, media.join("clip.mp4")).unwrap();

    std::env::set_var("RGB_MASTER_LIANLI_MEDIA_DIR", &media);
    let socket = dir.path().join("missing.sock");
    let dest = rgb_lianli::import_lcd_media(&socket, &source).unwrap();
    std::env::remove_var("RGB_MASTER_LIANLI_MEDIA_DIR");

    assert_eq!(std::fs::read(&outside).unwrap(), b"keep-me");
    assert_ne!(dest, media.join("clip.mp4"));
    assert_eq!(std::fs::read(&dest).unwrap(), b"video-bytes");
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&dest).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o640);
}

#[test]
fn importing_a_symlinked_source_reuses_the_staged_copy() {
    let _guard = ENV.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("lcd-media");
    std::fs::create_dir_all(&media).unwrap();
    let real = dir.path().join("clip.mp4");
    std::fs::write(&real, b"video-bytes").unwrap();
    let source = dir.path().join("clip-link.mp4");
    symlink(&real, &source).unwrap();

    std::env::set_var("RGB_MASTER_LIANLI_MEDIA_DIR", &media);
    let socket = dir.path().join("missing.sock");
    let first = rgb_lianli::import_lcd_media(&socket, &source).unwrap();
    let second = rgb_lianli::import_lcd_media(&socket, &source).unwrap();
    std::env::remove_var("RGB_MASTER_LIANLI_MEDIA_DIR");

    assert_eq!(first, second);
    assert_eq!(std::fs::read(&first).unwrap(), b"video-bytes");
    assert!(!media.join("1-clip-link.mp4").exists());
}
