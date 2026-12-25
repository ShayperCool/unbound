#[cfg(target_os = "macos")]
use std::{path::PathBuf, sync::Arc};

#[cfg(target_os = "macos")]
use crate::{backend::GpuBackend, host_display, render};

#[cfg(target_os = "macos")]
use super::{display::fitted_window_size, headless::HeadlessRenderer};
use super::{
    display::{MONITOR_POLL_FRAMES, collect_video_modes_guarded, should_query_monitor},
    events::x11_window_needs_borderless,
};

/// A request the main screen holds is kept; a larger one gets the largest content AppKit
/// gives a window there.
#[cfg(target_os = "macos")]
#[test]
fn a_window_larger_than_the_screen_is_fitted_to_it() {
    let (width, height) =
        host_display::largest_window_content().expect("macOS reports its main screen");
    assert!(width > 0 && height > 0);
    assert_eq!(
        fitted_window_size(320, 180),
        (320.min(width), 180.min(height))
    );
    assert_eq!(fitted_window_size(100_000, 100_000), (width, height));
    assert_eq!(fitted_window_size(100_000, 180), (width, 180.min(height)));
}

#[test]
fn should_query_monitor_gates_x11_and_polls_wayland_and_macos() {
    // X11 only queries on window events or host display changes (never periodic polling).
    assert!(should_query_monitor(true, false, true, false, 0));
    assert!(should_query_monitor(false, true, true, true, 1));
    assert!(!should_query_monitor(false, false, true, false, 0));
    assert!(!should_query_monitor(false, false, true, true, 30));

    // Wayland / macOS retry immediately while no monitor handle has been discovered yet
    // (e.g. after Wayland's initial buffer commit), then poll every MONITOR_POLL_FRAMES.
    assert!(should_query_monitor(false, false, false, false, 1));
    assert!(!should_query_monitor(false, false, false, true, 1));
    assert!(!should_query_monitor(false, false, false, true, 29));
    assert!(should_query_monitor(
        false,
        false,
        false,
        true,
        MONITOR_POLL_FRAMES
    ));
    assert!(should_query_monitor(true, false, false, true, 5));
    assert!(should_query_monitor(false, true, false, true, 5));
}

#[test]
fn collect_video_modes_guarded_returns_modes_and_recovers_from_panic() {
    use unbound_runtime::display::DisplayMode;

    let expected = vec![DisplayMode {
        width: 1920,
        height: 1080,
        refresh_rate_millihertz: 60_000,
        refresh_ratio: None,
    }];
    let ok = collect_video_modes_guarded(|| expected.clone(), 1280, 720, Some(60_000));
    assert_eq!(ok, expected);

    let fallback = collect_video_modes_guarded(
        || panic!("assertion failed: has_flag(mode.dmFields, REQUIRED_FIELDS)"),
        1600,
        900,
        Some(60_000),
    );
    assert_eq!(
        fallback,
        vec![DisplayMode {
            width: 1600,
            height: 900,
            refresh_rate_millihertz: 60_000,
            refresh_ratio: None,
        }]
    );

    let empty = collect_video_modes_guarded(|| panic!("driver failed"), 0, 0, None);
    assert!(empty.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn headless_renderer_drop_drains_render_thread_and_persists_metal_pso_shards() {
    use wgpu::hal::api::Metal;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let _gpu = render::gpu_test_lock();
    let tmp = TempDir(
        std::env::temp_dir().join(format!("unbound-headless-pso-test-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&tmp.0);
    std::fs::create_dir_all(&tmp.0).expect("create temp dir");

    let make_resources = || {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
            backend_options: wgpu::BackendOptions::default(),
        });
        let adapter =
            render::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
            .expect("Metal adapter");
        let adapter_info = adapter.get_info();
        let (device, queue) =
            render::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("headless-pso-test"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            }))
            .expect("Metal device");
        render::device::RenderResources {
            device,
            queue,
            adapter_info,
            adapter,
            instance,
            pipeline_cache: None,
        }
    };

    let list_shards = |dir: &std::path::Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("binarchive"))
            .collect()
    };

    // Cold headless run: keep `backend` (and its render thread + device clone) alive past
    // `drop(headless)` just like `unbound_runtime::state::BACKEND`, verifying `HeadlessRenderer`
    // flushes the render thread and writes `.binarchive` shards on drop.
    {
        let resources = make_resources();
        let hal = unsafe { resources.device.as_hal::<Metal>() }.expect("Metal HAL");
        assert_eq!(hal.configure_binary_archive(tmp.0.clone()).unwrap(), 0);
        let backend = Arc::new(GpuBackend::new());
        let captures = render::install_renderer(&resources, &backend, &[], None, true);
        let headless = HeadlessRenderer {
            backend: Arc::clone(&backend),
            resources: resources.clone(),
            captures,
            summary_logged: false,
        };

        let mut batch = unbound_render::commands::CommandBatch::new();
        batch.push(unbound_render::commands::Command::BeginFrame {
            screen_width: 64,
            screen_height: 64,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(unbound_render::commands::Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: unbound_render::commands::ArenaRange::EMPTY,
        });
        batch.push(unbound_render::commands::Command::Viewport([
            0.0, 0.0, 0.5, 0.5,
        ]));
        batch.push(unbound_render::commands::Command::Clear {
            flags: 1,
            color: [0.2, 0.4, 0.6, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(unbound_render::commands::Command::EndFrame);
        use unbound_render::protocol::RenderBackend as _;
        backend.submit_commands(batch);

        drop(headless);
        assert!(
            !list_shards(&tmp.0).is_empty(),
            "HeadlessRenderer::drop must drain the render thread and persist Metal PSO shards"
        );
        // Keep `backend` and `resources` alive until after the assertion.
        drop(backend);
        drop(resources);
    }

    // Warm headless run: fresh Metal device reloads shards (> 0) from disk.
    {
        let resources = make_resources();
        let hal = unsafe { resources.device.as_hal::<Metal>() }.expect("Metal HAL");
        let loaded = hal.configure_binary_archive(tmp.0.clone()).unwrap();
        assert!(
            loaded > 0,
            "warm headless run must reload persisted Metal PSO shards (got {loaded})"
        );
    }
}

#[test]
fn x11_borderless_avoids_workarea_decoration_clamp_without_affecting_normal_windows() {
    let gnome_1080p_workarea = [0, 32, 1920, 960];
    // Portrait 540x960 fits in 1920x960 undecorated, but a decorated titlebar would exceed
    // 960px and be clamped by the WM (e.g. to 540x923).
    assert!(x11_window_needs_borderless(
        540,
        960,
        gnome_1080p_workarea,
        1.0
    ));
    // Landscape 1280x720 and 960x540 fit comfortably with decorations: keep titlebar.
    assert!(!x11_window_needs_borderless(
        1280,
        720,
        gnome_1080p_workarea,
        1.0
    ));
    assert!(!x11_window_needs_borderless(
        960,
        540,
        gnome_1080p_workarea,
        1.0
    ));
    // Exact boundary: 960 - 48 = 912 fits with decorations; 913 triggers borderless.
    assert!(!x11_window_needs_borderless(
        540,
        912,
        gnome_1080p_workarea,
        1.0
    ));
    assert!(x11_window_needs_borderless(
        540,
        913,
        gnome_1080p_workarea,
        1.0
    ));
    // HiDPI 2x scales the decoration margin (96px vertical): 1920 - 96 = 1824.
    let hidpi_workarea = [0, 64, 3840, 1920];
    assert!(!x11_window_needs_borderless(540, 1824, hidpi_workarea, 2.0));
    assert!(x11_window_needs_borderless(540, 1825, hidpi_workarea, 2.0));
    // Control: requested size exceeding work area entirely cannot be rescued by dropping
    // decorations alone.
    assert!(!x11_window_needs_borderless(
        540,
        1080,
        gnome_1080p_workarea,
        1.0
    ));
    // Control: empty or negative work area never forces borderless.
    assert!(!x11_window_needs_borderless(540, 960, [0, 0, 0, 0], 1.0));
    assert!(!x11_window_needs_borderless(
        540,
        960,
        [0, 0, -1, 960],
        f64::NAN
    ));
}
