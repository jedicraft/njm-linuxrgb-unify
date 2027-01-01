use rgb_core::color::Rgb;
use rgb_g512::frame::{delta_report_count, FrameWriter, WritePacer, MAX_REACTIVE_WRITES_PER_SEC};
use rgb_g512::layout::def_by_name;
use rgb_g512::reactive::{ReactiveConfig, ReactiveKind, ReactiveRenderer};
use rgb_g512::transport::RecordingTransport;
use std::collections::BTreeMap;
use std::time::Instant;

fn echo_config() -> ReactiveConfig {
    ReactiveConfig {
        kind: ReactiveKind::EchoPress,
        duration_ms: 400,
        press_color: Rgb::new(255, 255, 0),
        random_color: false,
        fill: Rgb::new(10, 20, 30),
        colors: BTreeMap::new(),
    }
}

fn ripple_config() -> ReactiveConfig {
    ReactiveConfig {
        kind: ReactiveKind::Ripple,
        duration_ms: 500,
        press_color: Rgb::new(0, 255, 255),
        random_color: false,
        fill: Rgb::BLACK,
        colors: BTreeMap::new(),
    }
}

#[test]
fn echo_press_lights_then_fades_back_to_base() {
    let mut renderer = ReactiveRenderer::new(echo_config(), 1);
    let w = def_by_name("w").unwrap().addr;
    renderer.press(w, 0);
    let lit = renderer.render(0);
    assert_eq!(lit[&w], Rgb::new(255, 255, 0));
    let mid = renderer.render(200);
    assert_ne!(mid[&w], Rgb::new(255, 255, 0));
    assert_ne!(mid[&w], Rgb::new(10, 20, 30));
    let done = renderer.render(400);
    assert_eq!(done[&w], Rgb::new(10, 20, 30));
    assert!(renderer.is_idle(400));
}

#[test]
fn echo_press_is_deterministic_for_a_fixed_seed() {
    let mut a = ReactiveRenderer::new(
        ReactiveConfig {
            random_color: true,
            ..echo_config()
        },
        42,
    );
    let mut b = ReactiveRenderer::new(
        ReactiveConfig {
            random_color: true,
            ..echo_config()
        },
        42,
    );
    let esc = def_by_name("esc").unwrap().addr;
    a.press(esc, 0);
    b.press(esc, 0);
    assert_eq!(a.render(0)[&esc], b.render(0)[&esc]);
}

#[test]
fn ripple_spreads_from_origin_over_time() {
    let mut renderer = ReactiveRenderer::new(ripple_config(), 1);
    let origin = def_by_name("g").unwrap().addr;
    let near = def_by_name("f").unwrap().addr;
    let far = def_by_name("esc").unwrap().addr;
    renderer.press(origin, 0);
    let start = renderer.render(0);
    assert_eq!(start[&origin], Rgb::new(0, 255, 255));
    // duration 500 ms, radius = t * 12; F is one key-width from G.
    let later = renderer.render(42);
    assert_ne!(later[&near], Rgb::BLACK);
    let early_far = renderer.render(20);
    assert_eq!(early_far[&far], Rgb::BLACK);
}

#[test]
fn mock_hid_sink_writes_only_changed_keys_and_idles() {
    let mut renderer = ReactiveRenderer::new(echo_config(), 1);
    let mut writer = FrameWriter::new(RecordingTransport::default());
    let base = renderer.render(0);
    let first = writer.apply_base(&base, Rgb::new(10, 20, 30)).unwrap();
    assert!(
        first > 4,
        "base layer exits onboard mode, then writes batched key packets plus commit"
    );
    let reports = &writer.transport().reports;
    assert_eq!(&reports[0][0..6], &[0x11, 0xff, 0x0d, 0x3c, 0x00, 0x01]);
    assert_eq!(&reports[1][0..6], &[0x11, 0xff, 0x0d, 0x3c, 0x01, 0x01]);
    assert_eq!(&reports[2][0..4], &[0x11, 0xff, 0x0c, 0x5a]);

    let idle = writer.push_frame(&renderer.render(0), None).unwrap();
    assert_eq!(idle, 0, "unchanged idle frames must not write");

    let w = def_by_name("w").unwrap().addr;
    renderer.press(w, 0);
    let pressed = writer.push_frame(&renderer.render(0), None).unwrap();
    assert_eq!(pressed, 2, "one key packet plus commit");
    assert_eq!(writer.stats.last_changed_keys, 1);

    renderer.prune(400);
    let restored = writer.push_frame(&renderer.render(400), None).unwrap();
    assert_eq!(restored, 2);
    let idle_again = writer.push_frame(&renderer.render(400), None).unwrap();
    assert_eq!(idle_again, 0);
}

#[test]
fn delta_report_count_matches_g810_batching() {
    assert_eq!(delta_report_count(0, 0), 0);
    assert_eq!(delta_report_count(1, 0), 2);
    assert_eq!(delta_report_count(14, 0), 2);
    assert_eq!(delta_report_count(15, 0), 3);
}

#[test]
fn software_frame_timing_stays_well_under_a_30fps_budget() {
    let mut renderer = ReactiveRenderer::new(ripple_config(), 7);
    let origin = def_by_name("space").unwrap().addr;
    renderer.press(origin, 0);
    let start = Instant::now();
    for step in 0..60 {
        let _ = renderer.render(step * 16);
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 50,
        "60 ripple frames took {elapsed:?}, which would miss 30 fps even before USB"
    );
}

#[test]
fn report_software_and_protocol_frame_budget() {
    let mut echo = ReactiveRenderer::new(echo_config(), 1);
    let start = Instant::now();
    for i in 0..600 {
        let _ = echo.render(i);
    }
    let idle_us = start.elapsed().as_secs_f64() * 1e6 / 600.0;

    let w = def_by_name("w").unwrap().addr;
    echo.press(w, 0);
    let start = Instant::now();
    for i in 0..600 {
        let _ = echo.render(i);
    }
    let echo_us = start.elapsed().as_secs_f64() * 1e6 / 600.0;

    let mut ripple = ReactiveRenderer::new(ripple_config(), 1);
    ripple.press(def_by_name("space").unwrap().addr, 0);
    let start = Instant::now();
    for i in 0..600 {
        let _ = ripple.render(i);
    }
    let ripple_us = start.elapsed().as_secs_f64() * 1e6 / 600.0;

    let mut renderer = ReactiveRenderer::new(echo_config(), 1);
    let mut writer = FrameWriter::new(RecordingTransport::default());
    let base_reports = writer
        .apply_base(&renderer.render(0), Rgb::new(10, 20, 30))
        .unwrap();
    renderer.press(w, 0);
    let press_reports = writer.push_frame(&renderer.render(0), None).unwrap();
    let mut fade_reports = 0usize;
    for step in 1..44 {
        fade_reports += writer
            .push_frame(&renderer.render(step * 16), None)
            .unwrap();
    }
    let idle = writer.push_frame(&renderer.render(800), None).unwrap();

    // Protocol budget: each HID report is one interrupt transfer. USB full-speed
    // polling is typically 1 ms, so N reports cost about N ms. The previous
    // per-packet 20 ms reply wait would have capped a 2-report echo frame at
    // ~25 fps; batched writes with a single non-blocking drain remove that wait.
    let usb_ms_per_echo_frame = press_reports as f64; // 1 ms poll assumption
    let max_fps_usb = 1000.0 / usb_ms_per_echo_frame.max(1.0);
    println!("idle_render_us={idle_us:.2}");
    println!("echo_render_us={echo_us:.2}");
    println!("ripple_render_us={ripple_us:.2}");
    println!("base_reports={base_reports}");
    println!("echo_press_reports={press_reports}");
    println!("echo_fade_reports_over_700ms={fade_reports}");
    println!("idle_reports_after_fade={idle}");
    println!("usb_fs_budget_ms_per_echo_frame={usb_ms_per_echo_frame:.1}");
    println!("usb_fs_budget_max_fps={max_fps_usb:.1}");
    println!("target_loop_fps=62.5 (16 ms)");
    assert_eq!(press_reports, 2);
    assert_eq!(idle, 0);
    assert!(echo_us < 1000.0 && ripple_us < 1000.0);
}

#[test]
fn write_pacer_coalesces_and_caps_reactive_hid_writes() {
    let mut pacer = WritePacer::new(MAX_REACTIVE_WRITES_PER_SEC);
    let start = Instant::now();
    let mut writes = 0u32;
    // 62 fade frames in one second, matching the old 16 ms loop.
    for step in 0..62 {
        pacer.note_change();
        let now = start + std::time::Duration::from_millis(step * 16);
        if pacer.take_ready(now) {
            writes += 1;
        }
    }
    assert!(
        writes <= MAX_REACTIVE_WRITES_PER_SEC,
        "write cap exceeded: {writes}"
    );
    assert!(writes >= 14, "cap should still allow a visible fade, got {writes}");

    let mut idle = WritePacer::new(MAX_REACTIVE_WRITES_PER_SEC);
    assert!(!idle.take_ready(start));
}
