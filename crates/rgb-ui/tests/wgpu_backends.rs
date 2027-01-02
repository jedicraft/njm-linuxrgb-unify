//! wgpu 27 panics at window startup when no Linux backend feature is enabled.
//! eframe 0.33 disables wgpu's default features, so rgb-ui must turn vulkan
//! and gles back on.

#[cfg(target_os = "linux")]
#[test]
fn linux_wgpu_enables_vulkan_and_gles() {
    let backends = wgpu::Instance::enabled_backend_features();
    assert!(
        !backends.is_empty(),
        "wgpu has no Linux backend enabled; rgb-master-ui --window panics in Instance::new"
    );
    assert!(
        backends.contains(wgpu::Backends::VULKAN),
        "vulkan backend missing: {backends:?}"
    );
    assert!(
        backends.contains(wgpu::Backends::GL),
        "gles/GL fallback missing: {backends:?}"
    );
}
