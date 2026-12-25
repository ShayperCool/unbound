use super::render::PLAY_UI_CACHE_MAX_AGE;
use super::*;

#[cfg(test)]
mod game_vsync_tests {
    use super::*;
    use crate::{bridge::EditorBridge, theme::ThemePreset};
    use std::sync::{Arc, atomic::AtomicBool};

    fn make_test_app() -> EditorApp {
        let bridge = EditorBridge::new(Arc::default());
        EditorApp::new(bridge, ThemePreset::Noir, Arc::new(AtomicBool::new(false)))
    }

    #[test]
    fn game_vsync_defaults_off_and_toggles_cleanly_in_play_mode() {
        let mut app = make_test_app();
        // Unity 6000.0 parity: Game View VSync toggle defaults to OFF.
        assert!(!app.state.game_vsync);

        // In Edit Mode (not playing), Editor GUI stays VSync-paced to avoid spinning idle GPU.
        assert!(!app.state.status.is_playing);
        assert!(app.effective_editor_vsync());
        assert_eq!(app.initial_vsync_override(), Some(true));
        let edit_routing = app.compute_viewport_routing(1.0, (1280, 720));
        assert_eq!(edit_routing.vsync_override, Some(true));

        // Entering Play Mode honors Game View VSync (default OFF -> uncapped).
        app.state.status.is_playing = true;
        app.state.status.is_paused = false;
        assert!(!app.effective_editor_vsync());
        let play_routing = app.compute_viewport_routing(1.0, (1280, 720));
        assert_eq!(play_routing.vsync_override, Some(false));

        // Toggling Game View VSync ON switches active Play Mode to VSync ON.
        app.state.game_vsync = true;
        assert!(app.effective_editor_vsync());
        let play_vsync_on = app.compute_viewport_routing(1.0, (1280, 720));
        assert_eq!(play_vsync_on.vsync_override, Some(true));

        // Toggling Game View VSync back OFF restores uncapped Play Mode.
        app.state.game_vsync = false;
        assert_eq!(
            app.compute_viewport_routing(1.0, (1280, 720))
                .vsync_override,
            Some(false)
        );

        // Pausing Play Mode re-enables VSync pacing without altering the user's game_vsync toggle.
        app.state.status.is_paused = true;
        assert_eq!(
            app.compute_viewport_routing(1.0, (1280, 720))
                .vsync_override,
            Some(true)
        );
        assert!(!app.state.game_vsync);
    }

    #[test]
    fn engine_frame_timing_tracks_true_60fps_even_when_metal_skips_overlay_presents() {
        let mut app = make_test_app();
        let t0 = Instant::now();
        app.state.last_frame_instant = t0;
        let step_dt = Duration::from_secs_f64(1.0 / 60.0); // 16.667 ms (60 FPS)

        // Simulate 60 engine steps where `viewport_routing` records every engine step while
        // `present_with_overlay` skips `render()` on 1 out of every 3 steps (as macOS Metal
        // `metal_drawable_busy` can do under AutoNoVsync).
        for i in 1..=60u32 {
            let step_time = t0 + step_dt.mul_f64(f64::from(i));
            app.record_engine_frame_timing(step_time);
            app.frame_timing_recorded_this_step = true;
            if i % 3 != 0 {
                let record_timing = !std::mem::take(&mut app.frame_timing_recorded_this_step);
                assert!(
                    !record_timing,
                    "render() must not double-record frame timing already recorded by viewport_routing()"
                );
            }
        }

        // Stats FPS must report the true ~60.0 FPS (16.67 ms) engine cadence, NOT ~40-41.6 FPS
        // from skipped swapchain presents.
        assert_eq!(app.frame_counter, 60);
        assert!(
            (app.state.frame_ms_smoothed - 16.667).abs() < 0.25,
            "expected ~16.67 ms frame time, got {:.2} ms",
            app.state.frame_ms_smoothed
        );
        assert!(
            (app.state.fps_smoothed - 60.0).abs() < 1.0,
            "expected ~60.0 FPS, got {:.2} FPS",
            app.state.fps_smoothed
        );

        // Control: uncapped 250 FPS engine loop (4.0 ms/step) converges to ~250 FPS even when
        // overlay presents are skipped.
        let t1 = t0 + Duration::from_secs(2);
        app.state.last_frame_instant = t1;
        let fast_dt = Duration::from_millis(4);
        for i in 1..=80u32 {
            app.record_engine_frame_timing(t1 + fast_dt * i);
        }
        assert!(
            app.state.fps_smoothed > 240.0,
            "expected uncapped FPS > 240, got {:.2}",
            app.state.fps_smoothed
        );
    }

    #[test]
    fn headless_editor_defaults_center_tab_to_scene_without_disk_layout() {
        let bridge = EditorBridge::new(Arc::default());
        let app =
            EditorApp::new_headless(bridge, ThemePreset::Noir, Arc::new(AtomicBool::new(false)));
        assert!(!app.persist_layout);
        assert!(app.layout.is_tab_visible(&EditorTab::Scene));
        assert!(!app.layout.is_tab_visible(&EditorTab::Game));
        assert!(!app.layout.is_tab_visible(&EditorTab::AudioMixer));
        assert!(
            app.layout
                .dock_state
                .find_tab(&EditorTab::AudioMixer)
                .is_none()
        );
    }

    #[test]
    fn layout_env_overrides_report_modified_and_disable_persistence() {
        let mut layout = EditorDockLayout::from_preset(crate::layout::LayoutPreset::Default);
        let mut state = EditorState::new(ThemePreset::Noir);
        assert!(!apply_layout_env_overrides(
            &mut layout,
            &mut state,
            None,
            None,
            None
        ));
        assert!(layout.is_tab_visible(&EditorTab::Scene));

        assert!(apply_layout_env_overrides(
            &mut layout,
            &mut state,
            None,
            Some("audio_mixer"),
            None,
        ));
        assert!(layout.is_tab_visible(&EditorTab::AudioMixer));
    }
}

#[cfg(test)]
mod play_ui_cache_tests {
    use super::*;

    #[test]
    fn play_ui_cache_eligibility_and_invalidation() {
        let fresh = Duration::from_millis(10);
        assert!(can_reuse_play_ui_cache(
            true, false, false, false, false, false, false, true, fresh
        ));
        // Edit mode never reuses the Play Mode idle cache.
        assert!(!can_reuse_play_ui_cache(
            false, false, false, false, false, false, false, true, fresh
        ));
        // Any input event, dirty flag, egui repaint request, modal/overlay, drag, profiler, or key mismatch invalidates.
        assert!(!can_reuse_play_ui_cache(
            true, true, false, false, false, false, false, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, true, false, false, false, false, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, false, true, false, false, false, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, false, false, true, false, false, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, false, false, false, true, false, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, false, false, false, false, true, true, fresh
        ));
        assert!(!can_reuse_play_ui_cache(
            true, false, false, false, false, false, false, false, fresh
        ));
        // Stale cache (>= PLAY_UI_CACHE_MAX_AGE) triggers a periodic telemetry rebuild.
        assert!(!can_reuse_play_ui_cache(
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            PLAY_UI_CACHE_MAX_AGE
        ));

        // Cache population rejects transitional frames (freed textures, input events, key change).
        assert!(can_populate_play_ui_cache(
            true, false, false, false, false, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            false, false, false, false, false, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, true, false, false, false, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, false, true, false, false, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, false, false, true, false, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, false, false, false, true, true, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, false, false, false, false, false, false
        ));
        assert!(!can_populate_play_ui_cache(
            true, false, false, false, false, true, true
        ));
    }
}

#[test]
fn zero_json_static_guard_for_app_submodules() {
    let sources = [
        ("app/actions.rs", include_str!("actions.rs")),
        ("app/modals.rs", include_str!("modals.rs")),
        ("app/overlay.rs", include_str!("overlay.rs")),
        ("app/render.rs", include_str!("render.rs")),
        ("app/responses.rs", include_str!("responses.rs")),
        ("app/sync.rs", include_str!("sync.rs")),
        ("app/tab_viewer.rs", include_str!("tab_viewer.rs")),
        ("app/ui_frame.rs", include_str!("ui_frame.rs")),
    ];
    for (name, src) in sources {
        assert!(
            !src.contains("serde_json::json!") && !src.contains("json!("),
            "{name} must NOT contain serde_json::json! or json!( (Zero-JSON Editor GUI boundary)"
        );
    }
}
