use super::*;
use protocol::{AudioSourceCommand, command, voice_state};

pub(super) mod allocations {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };
    thread_local! {
        static COUNT: Cell<Option<u64>> = const { Cell::new(None) };
        static REALLOC_COUNT: Cell<Option<u64>> = const { Cell::new(None) };
        static DEALLOC_COUNT: Cell<Option<u64>> = const { Cell::new(None) };
    }
    struct Allocator;
    #[global_allocator]
    static ALLOCATOR: Allocator = Allocator;
    unsafe impl GlobalAlloc for Allocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = COUNT.try_with(|count| {
                if let Some(n) = count.get() {
                    count.set(Some(n + 1));
                }
            });
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            let _ = DEALLOC_COUNT.try_with(|count| {
                if let Some(n) = count.get() {
                    count.set(Some(n + 1));
                }
            });
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let _ = COUNT.try_with(|count| {
                if let Some(n) = count.get() {
                    count.set(Some(n + 1));
                }
            });
            let _ = REALLOC_COUNT.try_with(|count| {
                if let Some(n) = count.get() {
                    count.set(Some(n + 1));
                }
            });
            unsafe { System.realloc(ptr, layout, size) }
        }
    }
    pub fn start() {
        COUNT.with(|count| count.set(Some(0)));
        REALLOC_COUNT.with(|count| count.set(Some(0)));
        DEALLOC_COUNT.with(|count| count.set(Some(0)));
    }
    pub fn finish() -> u64 {
        REALLOC_COUNT.with(|count| count.set(None));
        DEALLOC_COUNT.with(|count| count.set(None));
        COUNT.with(|count| count.replace(None).unwrap())
    }
    pub fn finish_with_deallocs() -> (u64, u64) {
        REALLOC_COUNT.with(|count| count.set(None));
        let allocs = COUNT.with(|count| count.replace(None).unwrap());
        let deallocs = DEALLOC_COUNT.with(|count| count.replace(None).unwrap());
        (allocs, deallocs)
    }
    pub fn finish_detailed() -> (u64, u64, u64) {
        let total_allocs = COUNT.with(|count| count.replace(None).unwrap());
        let reallocs = REALLOC_COUNT.with(|count| count.replace(None).unwrap());
        let deallocs = DEALLOC_COUNT.with(|count| count.replace(None).unwrap());
        (total_allocs - reallocs, reallocs, deallocs)
    }
}

#[test]
fn first_and_repeated_reset_renders_allocate_nothing_with_routing_and_filters() {
    static FILTERS: AtomicU32 = AtomicU32::new(0);
    static GROUPS: AtomicU32 = AtomicU32::new(0);
    extern "C" fn callback(kind: i32, _: u64, data: *mut f32, _: i32, _: i32, _: i64) {
        if kind == protocol::callback::PREPARE_RENDER_BUFFER {
            // SAFETY: preparation lends one writable success value on the caller.
            unsafe {
                *data = 1.0;
            }
        }
        if kind == protocol::callback::SOURCE_FILTER {
            FILTERS.fetch_add(1, Ordering::Relaxed);
        }
        if kind == protocol::callback::GROUP_OUTPUT {
            GROUPS.fetch_add(1, Ordering::Relaxed);
        }
    }
    // Mono and 5.1 also lend the scripts layout-sized buffers (on an eight-channel device).
    for speaker_mode in [
        mixer::speaker_mode::STEREO,
        mixer::speaker_mode::MONO,
        mixer::speaker_mode::MODE_5POINT1,
    ] {
        let engine = Engine::with_virtual_channels(
            ProjectAudioSettings {
                dsp_buffer_size: 2048,
                speaker_mode,
                ..Default::default()
            },
            false,
            mixer::MAX_OUTPUT_CHANNELS,
        );
        assert_eq!(engine.mixer().config.speaker_mode, speaker_mode);
        for iteration in 0..3 {
            let before_filters = FILTERS.load(Ordering::Relaxed);
            let before_groups = GROUPS.load(Ordering::Relaxed);
            {
                let mut mixer = engine.mixer();
                mixer.set_callback(Some(callback));
                mixer.listener_filter = true;
                mixer.configure_group(serde_json::from_value(serde_json::json!({
                "handle": 4, "mixer": 4, "parent": 0, "muted": false, "bypass": false, "observe": true, "effects": []
            })).unwrap()).unwrap();
                mixer.add_clip(1, Clip::new(1, 48000, vec![0.125; 48000]));
                mixer.update_source(
                    9,
                    SourceParams {
                        clip: 1,
                        group: 4,
                        flags: protocol::source_flags::FILTER | protocol::source_flags::LOOP,
                        ..Default::default()
                    },
                );
                mixer.command(
                    9,
                    &AudioSourceCommand {
                        kind: command::PLAY,
                        ..Default::default()
                    },
                );
                mixer.add_clip(
                    2,
                    Clip {
                        channels: 1,
                        rate: 48000,
                        frames: 5000,
                        stream: true,
                        ..Default::default()
                    },
                );
                mixer.update_source(
                    10,
                    SourceParams {
                        clip: 2,
                        group: 4,
                        pitch: -3.0,
                        flags: protocol::source_flags::LOOP,
                        ..Default::default()
                    },
                );
                mixer.command(
                    10,
                    &AudioSourceCommand {
                        kind: command::PLAY,
                        ..Default::default()
                    },
                );
                mixer.update_source(
                    11,
                    SourceParams {
                        group: 4,
                        flags: protocol::source_flags::FILTER,
                        ..Default::default()
                    },
                );
                mixer.command(
                    11,
                    &AudioSourceCommand {
                        kind: command::PLAY,
                        ..Default::default()
                    },
                );
                mixer.update_suspension();
                if iteration == 2 {
                    mixer.add_clip(3, Clip::new(1, 48000, vec![0.25]));
                    for _ in 0..4 {
                        mixer.command(
                            9,
                            &AudioSourceCommand {
                                kind: command::PLAY_ONE_SHOT,
                                clip: 3,
                                volume_scale: 1.0,
                                ..Default::default()
                            },
                        );
                    }
                    mixer.update_suspension();
                    mixer.render(&mut [0.0; 512], 2);
                    mixer.command(
                        9,
                        &AudioSourceCommand {
                            kind: command::PLAY_ONE_SHOT,
                            clip: 3,
                            volume_scale: 1.0,
                            ..Default::default()
                        },
                    );
                    mixer.update_suspension();
                }
            }
            assert!(engine.capture_start());
            assert!(engine.reset_with_capture_tail(engine.configuration(), true));
            assert!(FILTERS.load(Ordering::Relaxed) > before_filters);
            assert!(GROUPS.load(Ordering::Relaxed) > before_groups);
            let worker = engine.reset_worker.lock().unwrap();
            assert_eq!(
                worker.as_ref().unwrap().allocations.load(Ordering::Relaxed),
                0,
                "speaker mode {speaker_mode}"
            );
        }
    }
}

#[test]
fn managed_preparation_failure_preserves_capture_clock_and_playback() {
    static ALLOW: AtomicBool = AtomicBool::new(false);
    static DELIVERED: AtomicU32 = AtomicU32::new(0);
    extern "C" fn callback(kind: i32, _: u64, data: *mut f32, _: i32, _: i32, _: i64) {
        if kind == protocol::callback::PREPARE_RENDER_BUFFER && ALLOW.load(Ordering::Relaxed) {
            // SAFETY: preparation lends one writable success value on the caller.
            unsafe {
                *data = 1.0;
            }
        }
        if kind == protocol::callback::LISTENER_FILTER {
            DELIVERED.fetch_add(1, Ordering::Relaxed);
        }
    }
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    {
        let mut mixer = engine.mixer();
        mixer.set_callback(Some(callback));
        mixer.listener_filter = true;
        mixer.add_clip(1, Clip::new(1, 48000, vec![0.125; 48000]));
        mixer.update_source(
            9,
            SourceParams {
                clip: 1,
                ..Default::default()
            },
        );
        mixer.command(
            9,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        mixer.update_suspension();
    }
    let before = engine.configuration();
    let requested = AudioConfiguration {
        sample_rate: 44100,
        ..before
    };
    assert!(engine.capture_start());
    assert!(!engine.reset_with_capture_tail(requested, true));
    assert_eq!(engine.configuration(), before);
    assert_eq!(engine.dsp_time(), 0.0);
    assert!(engine.capturing.load(Ordering::Acquire));
    assert_eq!(engine.mixer().source_state(9).main, voice_state::PLAYING);
    assert_eq!(DELIVERED.load(Ordering::Relaxed), 0);
    ALLOW.store(true, Ordering::Relaxed);
    assert!(engine.reset_with_capture_tail(requested, true));
    assert_eq!(engine.configuration(), requested);
    assert!(!engine.capturing.load(Ordering::Acquire));
    assert_eq!(engine.mixer().source_state(9).main, voice_state::NONE);
    assert_eq!(DELIVERED.load(Ordering::Relaxed), 1);
}

#[test]
fn capture_start_waits_for_the_in_flight_mixer_and_clock_update() {
    use std::{sync::mpsc, time::Duration};

    let engine = Arc::new(Engine::new(ProjectAudioSettings::default(), false));
    let mut mixer = engine.mixer();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    let capture = engine.clone();
    let thread = std::thread::spawn(move || {
        entered_tx.send(()).unwrap();
        let started = capture.capture_start();
        started_tx.send((started, capture.dsp_time())).unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let early = started_rx.recv_timeout(Duration::from_millis(100));
    let flag_during_device_block = engine.capturing.load(Ordering::Acquire);
    mixer.render(&mut vec![0.0; 2048], 2);
    engine.clock.store(&mixer);
    let completed_device_time = engine.dsp_time();
    drop(mixer);
    let started = match early {
        Ok(value) => value,
        Err(_) => started_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
    };
    thread.join().unwrap();
    assert!(
        early.is_err(),
        "capture returned while the device still owned the mixer"
    );
    assert!(!flag_during_device_block);
    assert!(started.0);
    assert!(completed_device_time > 0.0);
    assert_eq!(started.1, completed_device_time);
}

#[test]
fn offline_capture_preserves_native_partial_buffers_and_pending_sample_counts() {
    let reference = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/mixerfilters/Reference/unity-6000.0.71f1/renderer-api");
    let header: serde_json::Value =
        serde_json::from_slice(&std::fs::read(reference.join("capture.json")).unwrap()).unwrap();
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            ..Default::default()
        },
        false,
    );
    assert!(!engine.capture_stop());
    assert!(engine.capture_start());
    assert!(!engine.capture_start());
    // The measured property round trip truncates the requested duration at the existing
    // rational-time tick rate. Keep the exact float passed to AudioRenderer after that view.
    let ticks = ((1024.0f32 / 48000.0) as f64 * 141120000.0) as i64;
    let duration = (ticks as f64 / 141120000.0) as f32;
    let restored_ticks = (duration as f64 * 141120000.0) as i64;
    let duration = (restored_ticks as f64 / 141120000.0) as f32;
    assert_eq!(
        engine.capture_sample_count(duration),
        header["count.started"].as_u64().unwrap() as u32
    );
    for length in [0, 1, 2, 2046, 2047, 2048, 2049, 2050, 4096] {
        let mut actual = vec![123.0; length];
        let output = engine.capture_render(length, Vec::new(), duration).unwrap();
        assert!(output.ok);
        actual[..output.samples.len()].copy_from_slice(&output.samples);
        let expected = std::fs::read(reference.join(format!("render_{length}.f32"))).unwrap();
        let failures: Vec<_> = expected
            .chunks_exact(4)
            .zip(actual)
            .enumerate()
            .filter_map(|(i, (bytes, value))| {
                let native = f32::from_le_bytes(bytes.try_into().unwrap());
                (value != native).then_some((i, native, value))
            })
            .collect();
        assert!(
            failures.is_empty(),
            "length {length}, every failing (sample, Native, engine): {failures:?}"
        );
        assert_eq!(
            engine.capture_sample_count(duration),
            header[format!("count.{length}")].as_u64().unwrap() as u32
        );
    }
    assert!(engine.capture_stop());
    assert!(!engine.capture_stop());
}

#[test]
fn requests_above_the_driver_capabilities_run_at_them() {
    use mixer::speaker_mode::*;
    let modes = [
        MONO,
        STEREO,
        QUAD,
        SURROUND,
        MODE_5POINT1,
        MODE_7POINT1,
        PROLOGIC,
    ];
    // Device channels -> (capabilities, active layout per requested mode), as recorded.
    for (device, capabilities, active) in [
        (1, STEREO, [1, 2, 2, 2, 2, 2, 7]),
        (2, STEREO, [1, 2, 2, 2, 2, 2, 7]),
        (3, STEREO, [1, 2, 2, 2, 2, 2, 7]),
        (4, QUAD, [1, 2, 3, 3, 3, 3, 7]),
        (5, STEREO, [1, 2, 2, 2, 2, 2, 7]),
        (6, MODE_5POINT1, [1, 2, 3, 4, 5, 5, 7]),
        (7, STEREO, [1, 2, 2, 2, 2, 2, 7]),
        (8, MODE_7POINT1, [1, 2, 3, 4, 5, 6, 7]),
    ] {
        assert_eq!(driver_capabilities(device), capabilities);
        for (requested, active) in modes.into_iter().zip(active) {
            assert_eq!(
                active_speaker_mode(requested, device),
                active,
                "{device} {requested}"
            );
        }
    }
}

#[test]
fn reads_the_audio_manager() {
    let text = "AudioManager:\n  m_Volume: 0.5\n  Rolloff Scale: 2\n  Doppler Factor: 0\n  Default Speaker Mode: 1\n  m_SampleRate: 44100\n  m_DSPBufferSize: 1024\n  m_VirtualVoiceCount: 64\n  m_RealVoiceCount: 8\n  m_DisableAudio: 1\n  m_RequestedDSPBufferSize: 256\n";
    let value = unbound_yaml::parse_value(text).unwrap();
    let s = ProjectAudioSettings::from_value(value.get("AudioManager").unwrap());
    assert_eq!(s.volume, 0.5);
    assert_eq!(s.rolloff_scale, 2.0);
    assert_eq!(s.doppler_factor, 0.0);
    assert_eq!(s.speaker_mode, 1);
    assert_eq!(s.sample_rate, 44100);
    assert_eq!(s.dsp_buffer_size, 256);
    assert_eq!((s.virtual_voices, s.real_voices), (64, 8));
    assert!(s.disable_audio);
}

#[test]
fn the_virtual_device_advances_in_whole_buffers() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 1000,
            dsp_buffer_size: 100,
            ..ProjectAudioSettings::default()
        },
        false,
    );
    let packet = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    // Each frame's real time as it starts, in whole buffers, owing the rest to the next one.
    engine.advance(0.15);
    assert_eq!(engine.dsp_time(), 0.1);
    engine.advance(0.06);
    assert_eq!(engine.dsp_time(), 0.2);
    // The frame's audio update adds nothing, whatever its packet says.
    assert_eq!(
        engine
            .frame(&AudioFramePacket {
                delta_time: 5.0,
                ..packet
            })
            .dsp_time,
        0.2
    );
    engine.advance(0.25);
    assert_eq!(engine.dsp_time(), 0.4);
    engine.advance(0.06);
    assert_eq!(engine.dsp_time(), 0.5);
    engine.advance(-1.0);
    assert_eq!(engine.dsp_time(), 0.5);

    // A clip ends on the virtual clock.
    {
        let mut mixer = engine.mixer();
        mixer.add_clip(1, Clip::new(1, 1000, vec![0.0; 250]));
        mixer.update_source(
            9,
            SourceParams {
                clip: 1,
                ..SourceParams::default()
            },
        );
        mixer.command(
            9,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
    }
    // Frames as the player loop runs them: the audio update of the frame that played it, then
    // the clock as each next frame starts and its audio update at its end.
    engine.frame(&packet);
    engine.advance(0.2);
    engine.frame(&packet);
    assert_eq!(engine.mixer().source_state(9).main, voice_state::PLAYING);
    engine.advance(0.1);
    engine.frame(&packet);
    assert_eq!(engine.mixer().source_state(9).main, voice_state::NONE);
}

#[test]
fn measured_buffer_requests_survive_startup_and_reset() {
    let settings = ProjectAudioSettings {
        dsp_buffer_size: 32,
        ..Default::default()
    };
    let legacy = Engine::new(settings.clone(), false);
    assert_eq!(legacy.configuration().dsp_buffer_size, 64);
    let measured = Engine::new_with_output_rules(
        settings,
        false,
        unbound_compat::AudioOutputRules::for_version(unbound_compat::UnityVersion::new(
            6000, 0, 71,
        )),
    );
    assert_eq!(measured.configuration().dsp_buffer_size, 32);
    for size in [340, 8192, 32, 97] {
        let mut config = measured.configuration();
        config.dsp_buffer_size = size;
        assert!(measured.reset(config));
        assert_eq!(measured.configuration().dsp_buffer_size, size);
    }
}

#[test]
fn reset_keeps_the_clock_and_stops_voices() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 1000,
            dsp_buffer_size: 100,
            ..ProjectAudioSettings::default()
        },
        false,
    );
    engine.advance(1.0);
    let mut configuration = engine.configuration();
    assert_eq!(configuration.sample_rate, 1000);
    assert!(engine.capture_start());
    configuration.sample_rate = 2000;
    assert!(engine.reset(configuration));
    assert!(!engine.capturing.load(Ordering::Acquire));
    assert_eq!(engine.configuration().sample_rate, 2000);
    assert_eq!(engine.dsp_time(), 1.0);
}

#[test]
fn reset_finishes_the_captured_old_buffer_before_reconfiguring() {
    static CALLER: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
    static SAME_THREAD: AtomicBool = AtomicBool::new(true);
    *CALLER.lock().unwrap() = Some(std::thread::current().id());
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    static SAMPLE: AtomicU32 = AtomicU32::new(0);
    extern "C" fn callback(kind: i32, _: u64, data: *mut f32, frames: i32, _: i32, _: i64) {
        if kind == protocol::callback::PREPARE_RENDER_BUFFER {
            // SAFETY: preparation lends one writable success value on the caller.
            unsafe {
                *data = 1.0;
            }
        }
        if kind == protocol::callback::LISTENER_FILTER {
            SAME_THREAD.store(
                *CALLER.lock().unwrap() == Some(std::thread::current().id()),
                Ordering::Relaxed,
            );
            FRAMES.fetch_add(frames as u32, Ordering::Relaxed);
            // SAFETY: the mixer lends the complete output buffer for this callback.
            SAMPLE.store(
                unsafe { *data.add((frames as usize - 1) * 2) }.to_bits(),
                Ordering::Relaxed,
            );
        }
    }
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 1000,
            dsp_buffer_size: 100,
            ..Default::default()
        },
        false,
    );
    {
        let mut mixer = engine.mixer();
        mixer.listener_filter = true;
        mixer.set_callback(Some(callback));
        mixer.add_clip(1, Clip::new(2, 1000, vec![0.125; 2000]));
        mixer.update_source(
            9,
            SourceParams {
                clip: 1,
                ..Default::default()
            },
        );
        mixer.command(
            9,
            &AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        mixer.update_suspension();
    }
    FRAMES.store(0, Ordering::Relaxed);
    SAMPLE.store(0, Ordering::Relaxed);
    assert!(engine.capture_start());
    let configuration = AudioConfiguration {
        sample_rate: 2000,
        ..engine.configuration()
    };
    assert!(engine.reset_with_capture_tail(configuration, true));
    assert!(!SAME_THREAD.load(Ordering::Relaxed));
    assert_eq!(FRAMES.load(Ordering::Relaxed), 100);
    assert_eq!(f32::from_bits(SAMPLE.load(Ordering::Relaxed)), 0.125);
    assert_eq!(engine.dsp_time(), 0.1);
    assert_eq!(engine.mixer().source_state(9).main, voice_state::NONE);
    assert!(!engine.capturing.load(Ordering::Acquire));
    // An ordinary reset has no captured output to finish.
    assert!(engine.reset_with_capture_tail(configuration, true));
    assert_eq!(FRAMES.load(Ordering::Relaxed), 100);
    assert_eq!(engine.dsp_time(), 0.1);
}

#[test]
fn reset_rejects_oversized_chorus_before_changing_the_configuration() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine
        .mixer()
        .configure_group(
            serde_json::from_value(serde_json::json!({
                "handle": 1, "parent": 0, "muted": false, "bypass": false,
                "effects": [{ "id": "chorus", "kind": "Chorus", "chorus": {
                    "dry": 0.5, "wet1": 0.5, "wet2": 0.5, "wet3": 0.5,
                    "delay": 40.0, "rate": 0.8, "depth": 0.03 } }]
            }))
            .unwrap(),
        )
        .unwrap();
    let before = engine.configuration();
    assert!(engine.capture_start());
    assert!(!engine.reset(AudioConfiguration {
        sample_rate: i32::MAX as u32,
        ..before
    }));
    assert_eq!(engine.configuration(), before);
    assert!(engine.capturing.load(Ordering::Acquire));
}

#[test]
fn rejected_reset_buffer_preserves_capture_and_does_not_process_the_old_output() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine
        .mixer()
        .configure_group(
            serde_json::from_value(serde_json::json!({
                "handle": 1, "parent": 0, "muted": false, "bypass": false,
                "effects": [{ "id": "chorus", "kind": "Chorus", "chorus": {
                    "dry": 0.5, "wet1": 0.5, "wet2": 0.5, "wet3": 0.5,
                    "delay": 40.0, "rate": 0.8, "depth": 0.03 } }]
            }))
            .unwrap(),
        )
        .unwrap();
    let before = engine.configuration();
    assert!(engine.capture_start());
    assert!(!engine.reset_with_capture_tail(
        AudioConfiguration {
            dsp_buffer_size: u32::MAX,
            ..before
        },
        true
    ));
    assert_eq!(engine.configuration(), before);
    assert_eq!(engine.dsp_time(), 0.0);
    assert!(engine.capturing.load(Ordering::Acquire));
}

#[test]
fn oversized_closing_buffer_fails_without_allocating_or_changing_capture() {
    let engine = Engine::new(
        ProjectAudioSettings {
            dsp_buffer_size: u32::MAX,
            ..Default::default()
        },
        false,
    );
    assert!(engine.capture_start());
    let before = engine.configuration();
    let valid = AudioConfiguration {
        dsp_buffer_size: 1024,
        ..before
    };
    assert!(!engine.reset_with_capture_tail(valid, true));
    assert_eq!(engine.configuration(), before);
    assert_eq!(engine.dsp_time(), 0.0);
    assert!(engine.capturing.load(Ordering::Acquire));
    assert!(engine.capture_stop());
    assert!(engine.reset_with_capture_tail(valid, true));
    assert_eq!(engine.configuration().dsp_buffer_size, 1024);
}

#[test]
fn reset_rejects_oversized_echo_before_changing_the_configuration() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    for delay in [500.0, 5000.0] {
        let spec = serde_json::from_value(serde_json::json!({
            "handle": 1, "parent": 0, "muted": false, "bypass": false,
            "effects": [{ "id": "echo", "kind": "Echo", "delay": delay }]
        }))
        .unwrap();
        engine.mixer().configure_group(spec).unwrap();
        let before = engine.configuration();
        if !engine.capturing.load(Ordering::Acquire) {
            assert!(engine.capture_start());
        }
        assert!(!engine.reset(AudioConfiguration {
            sample_rate: i32::MAX as u32,
            ..before
        }));
        assert_eq!(engine.configuration(), before);
        assert!(engine.capturing.load(Ordering::Acquire));
    }
    assert!(engine.reset(AudioConfiguration {
        sample_rate: 44100,
        ..engine.configuration()
    }));
    assert_eq!(engine.configuration().sample_rate, 44100);
}

// ------------------------------------------------------------------ RT lock-free & re-entrancy tests

static REENTRANT_TEST_LOCK: Mutex<()> = Mutex::new(());
static REENTRANT_ENGINE: RwLock<Option<Arc<Engine>>> = RwLock::new(None);
static REENTRANT_FILTER_CALLS: AtomicU32 = AtomicU32::new(0);
static REENTRANT_PCM_CALLS: AtomicU32 = AtomicU32::new(0);
static REENTRANT_SAW_PLAYING: AtomicBool = AtomicBool::new(false);
static REENTRANT_RELEASE_ON_CALL: AtomicBool = AtomicBool::new(false);
static REENTRANT_SLEEP_MS: AtomicU64 = AtomicU64::new(0);

extern "C" fn reentrant_test_callback(
    kind: i32,
    handle: u64,
    data: *mut f32,
    frames: i32,
    channels: i32,
    _arg: i64,
) {
    let sleep_ms = REENTRANT_SLEEP_MS.load(Ordering::Acquire);
    if sleep_ms > 0 && kind == callback::SOURCE_FILTER {
        std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
    }
    let engine = REENTRANT_ENGINE
        .read()
        .unwrap()
        .as_ref()
        .cloned()
        .expect("test engine installed");
    match kind {
        callback::SOURCE_FILTER => {
            let call = REENTRANT_FILTER_CALLS.fetch_add(1, Ordering::Relaxed);
            let _dsp = engine.dsp_time();
            let state = engine.source_state(handle);
            if state.main == voice_state::PLAYING {
                REENTRANT_SAW_PLAYING.store(true, Ordering::Release);
            }
            // Re-entrantly mutate volume, pitch, group gain, clip data, and seek.
            let new_vol = if call % 2 == 0 { 0.5 } else { 0.25 };
            let _ = engine.update_source(
                handle,
                SourceParams {
                    clip: 1,
                    group: 5,
                    volume: new_vol,
                    pitch: 1.25,
                    flags: source_flags::FILTER | source_flags::LOOP | source_flags::KEEP_OUTPUT,
                    ..Default::default()
                },
            );
            engine.update_group(5, 0.75, 1.0);
            let mut clip_sample = [0.0f32; 2];
            let _ = engine.clip_data(1, 0, &mut clip_sample, false);
            clip_sample[0] = 0.25;
            let _ = engine.clip_data(1, 0, &mut clip_sample, true);
            let mut out_probe = [0.0f32; 8];
            let _ = engine.output_data(handle, 0, &mut out_probe, -1);
            let _ = engine.output_data(0, 0, &mut out_probe, -1);
            let _ = engine.frame(&AudioFramePacket {
                listener_volume: 1.0,
                flags: frame_flags::HAS_LISTENER,
                ..Default::default()
            });
            if REENTRANT_RELEASE_ON_CALL.load(Ordering::Acquire) {
                engine.release_source(handle);
                engine.release_clip(1);
            }
            if !data.is_null() && frames > 0 && channels > 0 {
                let slice =
                    unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
                for sample in slice {
                    *sample += 0.125;
                }
            }
        }
        callback::PCM_READ => {
            REENTRANT_PCM_CALLS.fetch_add(1, Ordering::Relaxed);
            let _dsp = engine.dsp_time();
            let st = engine.source_state(10);
            if st.main == voice_state::PLAYING {
                REENTRANT_SAW_PLAYING.store(true, Ordering::Release);
            }
            let _ = engine.update_source(
                10,
                SourceParams {
                    clip: handle,
                    group: 5,
                    volume: 0.8,
                    pitch: 1.0,
                    flags: source_flags::LOOP,
                    ..Default::default()
                },
            );
            let _ = engine.source_command(
                10,
                AudioSourceCommand {
                    kind: command::SEEK,
                    time: 16.0,
                    ..Default::default()
                },
            );
            engine.update_group(5, 0.9, 1.0);
            if REENTRANT_RELEASE_ON_CALL.load(Ordering::Acquire) {
                engine.release_source(10);
                engine.release_clip(handle);
            }
            if !data.is_null() && frames > 0 && channels > 0 {
                let slice =
                    unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
                slice.fill(0.2);
            }
        }
        _ => {}
    }
}

#[test]
fn reentrant_source_filter_and_pcm_reader_callbacks_never_deadlock_realtime_or_virtual() {
    let _serial = REENTRANT_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for realtime_mode in [false, true] {
        REENTRANT_FILTER_CALLS.store(0, Ordering::Release);
        REENTRANT_PCM_CALLS.store(0, Ordering::Release);
        REENTRANT_SAW_PLAYING.store(false, Ordering::Release);
        REENTRANT_RELEASE_ON_CALL.store(false, Ordering::Release);
        REENTRANT_SLEEP_MS.store(0, Ordering::Release);

        let engine = Arc::new(Engine::new(
            ProjectAudioSettings {
                sample_rate: 48000,
                dsp_buffer_size: 256,
                ..Default::default()
            },
            false,
        ));
        if realtime_mode {
            engine.has_device_flag.store(true, Ordering::Release);
            engine.mixer().discard_output = false;
        }
        *REENTRANT_ENGINE.write().unwrap() = Some(engine.clone());
        engine.set_callback(Some(reentrant_test_callback));
        engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 48000]));
        engine.add_clip(
            2,
            Clip {
                channels: 1,
                rate: 48000,
                frames: 8192,
                stream: true,
                ..Default::default()
            },
        );
        assert_eq!(
            engine.update_source(
                9,
                SourceParams {
                    clip: 1,
                    group: 5,
                    volume: 1.0,
                    pitch: 1.0,
                    flags: source_flags::FILTER | source_flags::LOOP | source_flags::KEEP_OUTPUT,
                    ..Default::default()
                },
            ),
            0
        );
        assert_eq!(
            engine.update_source(
                10,
                SourceParams {
                    clip: 2,
                    group: 5,
                    volume: 1.0,
                    pitch: 1.0,
                    flags: source_flags::LOOP,
                    ..Default::default()
                },
            ),
            0
        );
        assert_eq!(
            engine.source_command(
                9,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
        assert_eq!(
            engine.source_command(
                10,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
        // Submit voices via frame update.
        let _ = engine.frame(&AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        });
        assert_eq!(engine.source_state(9).main, voice_state::PLAYING);
        assert_eq!(engine.source_state(10).main, voice_state::PLAYING);

        if realtime_mode {
            let mut render = engine.build_render_fn();
            let handle = std::thread::spawn(move || {
                let mut out = vec![0.0f32; 512 * 2];
                for _ in 0..4 {
                    render(&mut out, 2);
                }
                out
            });
            let out = handle.join().expect("RT render thread must not deadlock");
            assert!(out.iter().any(|&s| s.abs() > 0.01));
        } else {
            engine.advance(0.05);
        }

        assert!(REENTRANT_FILTER_CALLS.load(Ordering::Acquire) > 0);
        assert!(REENTRANT_PCM_CALLS.load(Ordering::Acquire) > 0);
        assert!(REENTRANT_SAW_PLAYING.load(Ordering::Acquire));
        assert!(engine.dsp_time() > 0.0);

        *REENTRANT_ENGINE.write().unwrap() = None;
    }
}

#[test]
fn callback_releasing_source_and_clip_mid_render_resumes_safely() {
    let _serial = REENTRANT_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    REENTRANT_FILTER_CALLS.store(0, Ordering::Release);
    REENTRANT_PCM_CALLS.store(0, Ordering::Release);
    REENTRANT_RELEASE_ON_CALL.store(true, Ordering::Release);
    REENTRANT_SLEEP_MS.store(0, Ordering::Release);

    let engine = Arc::new(Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    ));
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    *REENTRANT_ENGINE.write().unwrap() = Some(engine.clone());
    engine.set_callback(Some(reentrant_test_callback));
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 48000]));
    engine.add_clip(
        2,
        Clip {
            channels: 1,
            rate: 48000,
            frames: 8192,
            stream: true,
            ..Default::default()
        },
    );
    engine.update_source(
        9,
        SourceParams {
            clip: 1,
            flags: source_flags::FILTER | source_flags::LOOP,
            ..Default::default()
        },
    );
    engine.update_source(
        10,
        SourceParams {
            clip: 2,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );
    engine.source_command(
        9,
        AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    engine.source_command(
        10,
        AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];
    // First render triggers callbacks which release both sources and clips mid-render.
    render(&mut out, 2);
    assert!(REENTRANT_FILTER_CALLS.load(Ordering::Acquire) > 0);
    assert!(REENTRANT_PCM_CALLS.load(Ordering::Acquire) > 0);
    // Subsequent render drains the queued releases and produces clean silence with no panic.
    out.fill(99.0);
    render(&mut out, 2);
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(engine.source_state(9).main, voice_state::NONE);
    assert_eq!(engine.source_state(10).main, voice_state::NONE);

    REENTRANT_RELEASE_ON_CALL.store(false, Ordering::Release);
    *REENTRANT_ENGINE.write().unwrap() = None;
}

#[test]
fn concurrent_main_thread_and_rt_audio_thread_stress_and_gc_stall_isolation() {
    let _serial = REENTRANT_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    REENTRANT_FILTER_CALLS.store(0, Ordering::Release);
    REENTRANT_PCM_CALLS.store(0, Ordering::Release);
    REENTRANT_RELEASE_ON_CALL.store(false, Ordering::Release);
    REENTRANT_SLEEP_MS.store(0, Ordering::Release);

    let engine = Arc::new(Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    ));
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    *REENTRANT_ENGINE.write().unwrap() = Some(engine.clone());
    engine.set_callback(Some(reentrant_test_callback));
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 48000]));
    engine.add_clip(
        2,
        Clip {
            channels: 1,
            rate: 48000,
            frames: 8192,
            stream: true,
            ..Default::default()
        },
    );
    engine.update_source(
        9,
        SourceParams {
            clip: 1,
            group: 5,
            flags: source_flags::FILTER | source_flags::LOOP | source_flags::KEEP_OUTPUT,
            ..Default::default()
        },
    );
    engine.update_source(
        10,
        SourceParams {
            clip: 2,
            group: 5,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );
    engine.source_command(
        9,
        AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    engine.source_command(
        10,
        AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });

    let stop = Arc::new(AtomicBool::new(false));
    let rt_stop = stop.clone();
    let mut render = engine.build_render_fn();
    let rt_thread = std::thread::spawn(move || {
        let mut out = vec![0.0f32; 256 * 2];
        let mut blocks = 0u64;
        while !rt_stop.load(Ordering::Acquire) {
            render(&mut out, 2);
            blocks += 1;
        }
        blocks
    });

    // Concurrent main-thread + peer-thread mutations and queries against live RT thread.
    for i in 0..500u32 {
        engine.update_source(
            9,
            SourceParams {
                clip: 1,
                group: 5,
                volume: (i % 10) as f32 * 0.1,
                pitch: 0.5 + (i % 5) as f32 * 0.25,
                flags: source_flags::FILTER | source_flags::LOOP | source_flags::KEEP_OUTPUT,
                ..Default::default()
            },
        );
        engine.update_group(5, 0.5 + (i % 4) as f32 * 0.1, 1.0);
        let _ = engine.source_state(9);
        let _ = engine.source_state(10);
        let mut probe = [0.0f32; 16];
        let _ = engine.output_data(9, 0, &mut probe, -1);
        let _ = engine.clip_data(1, 0, &mut probe[..4], false);
        if i % 25 == 0 {
            let _ = engine.source_command(
                9,
                AudioSourceCommand {
                    kind: command::PAUSE,
                    ..Default::default()
                },
            );
            assert_eq!(engine.source_state(9).main, voice_state::PAUSED);
            let _ = engine.source_command(
                9,
                AudioSourceCommand {
                    kind: command::UNPAUSE,
                    ..Default::default()
                },
            );
            assert_eq!(engine.source_state(9).main, voice_state::PLAYING);
        }
        if i % 50 == 0 {
            let _ = engine.frame(&AudioFramePacket {
                listener_volume: 1.0,
                flags: frame_flags::HAS_LISTENER,
                ..Default::default()
            });
        }
    }

    // Simulate a 40ms CoreCLR GC pause inside OnAudioFilterRead and prove the main thread
    // does not stall on the mixer render mutex.
    REENTRANT_SLEEP_MS.store(40, Ordering::Release);
    let before_calls = REENTRANT_FILTER_CALLS.load(Ordering::Acquire);
    let wait_start = std::time::Instant::now();
    while REENTRANT_FILTER_CALLS.load(Ordering::Acquire) == before_calls
        && wait_start.elapsed() < std::time::Duration::from_secs(2)
    {
        std::thread::yield_now();
    }
    let main_start = std::time::Instant::now();
    for _ in 0..50 {
        engine.update_source(
            9,
            SourceParams {
                clip: 1,
                group: 5,
                volume: 0.75,
                flags: source_flags::FILTER | source_flags::LOOP | source_flags::KEEP_OUTPUT,
                ..Default::default()
            },
        );
        engine.update_group(5, 1.0, 1.0);
        let _ = engine.source_state(9);
        let _ = engine.dsp_time();
        let _ = engine.frame(&AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        });
    }
    let main_elapsed = main_start.elapsed();
    REENTRANT_SLEEP_MS.store(0, Ordering::Release);
    stop.store(true, Ordering::Release);
    let blocks = rt_thread.join().unwrap();
    assert!(blocks > 0);
    assert!(
        main_elapsed < std::time::Duration::from_millis(25),
        "main thread stalled for {main_elapsed:?} during a 40ms audio callback pause"
    );

    *REENTRANT_ENGINE.write().unwrap() = None;
}

#[test]
fn rt_command_drain_and_render_allocates_nothing_in_steady_state() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(1, 48000, vec![0.5; 48000]));
    engine.update_source(
        7,
        SourceParams {
            clip: 1,
            group: 2,
            volume: 0.8,
            flags: source_flags::LOOP | source_flags::KEEP_OUTPUT,
            ..Default::default()
        },
    );
    engine.update_group(2, 0.9, 1.0);
    engine.source_command(
        7,
        AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];
    // Warmup first render to install source/group entries.
    render(&mut out, 2);

    // Enqueue steady-state mutations and verify RT drain + render allocates 0 bytes.
    for step in 0..8 {
        engine.update_source(
            7,
            SourceParams {
                clip: 1,
                group: 2,
                volume: 0.25 + step as f32 * 0.05,
                flags: source_flags::LOOP | source_flags::KEEP_OUTPUT,
                ..Default::default()
            },
        );
        engine.update_group(2, 0.8, 1.0);
        engine.source_command(
            7,
            AudioSourceCommand {
                kind: command::SEEK,
                time: (step * 100) as f64,
                ..Default::default()
            },
        );
        let _ = engine.frame(&AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        });
        allocations::start();
        render(&mut out, 2);
        let allocs = allocations::finish();
        assert_eq!(allocs, 0, "step {step} allocated on RT audio thread");
        assert!(out.iter().any(|&s| s != 0.0));
    }
}

#[test]
fn rt_idle_multichannel_source_is_not_rejected_until_playing_in_prologic_mode() {
    let engine = Engine::new_with_output_rules(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            speaker_mode: mixer::speaker_mode::PROLOGIC,
            ..Default::default()
        },
        false,
        unbound_compat::AudioOutputRules {
            multichannel_voices: true,
            ..Default::default()
        },
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(4, 48000, vec![0.25; 4 * 4800]));
    let params_3d = SourceParams {
        clip: 1,
        volume: 1.0,
        pitch: 1.0,
        spatial_blend: 1.0,
        spatial_blend_scalar: Some(1.0),
        flags: source_flags::LOOP,
        ..Default::default()
    };
    let params_2d = SourceParams {
        spatial_blend: 0.0,
        spatial_blend_scalar: Some(0.0),
        ..params_3d.clone()
    };
    // Idle 3D multichannel source in Prologic mode must not be rejected on update_source.
    assert_eq!(engine.update_source(11, params_3d.clone()), 0);
    // Attempting to PLAY a 3D multichannel source in Prologic mode is rejected.
    assert_eq!(
        engine.source_command(
            11,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        mixer::INPUT_UNSUPPORTED
    );

    // Start playback in 2D (supported in Prologic), render so the voice is active,
    // then switching the playing multichannel voice to 3D must return INPUT_UNSUPPORTED.
    assert_eq!(engine.update_source(11, params_2d), 0);
    assert_eq!(
        engine.source_command(
            11,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });
    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];
    render(&mut out, 2);
    assert_eq!(
        engine.update_source(11, params_3d),
        mixer::INPUT_UNSUPPORTED
    );
}

#[test]
fn rt_output_data_after_release_does_not_resurrect_source() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(1, 48000, vec![0.5; 4800]));
    assert_eq!(
        engine.update_source(
            42,
            SourceParams {
                clip: 1,
                volume: 1.0,
                flags: source_flags::KEEP_OUTPUT,
                ..Default::default()
            },
        ),
        0
    );
    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];
    render(&mut out, 2);

    // Release source, then immediately query output_data before the next RT drain:
    // even with a previously installed KEEP_OUTPUT ring, output_data must return false.
    engine.release_source(42);
    let mut probe = [0.0f32; 8];
    assert!(!engine.output_data(42, 0, &mut probe, -1));
    render(&mut out, 2);

    assert!(engine.mixer().source(42).is_none());
    assert_eq!(engine.source_state(42).main, voice_state::NONE);
}

#[test]
fn plugin_metadata_and_buffer_queries_do_not_deadlock_inside_audio_callback() {
    let engine = Arc::new(Engine::new(ProjectAudioSettings::default(), false));
    // Hold the mixer mutex while another thread executes callback-safe queries.
    let _mixer_guard = engine.mixer();
    let engine_ref = engine.clone();
    let handle = std::thread::spawn(move || {
        let _guard = queue::AudioCallbackGuard::enter();
        let _ = engine_ref.spatializer_plugin_names();
        let _ = engine_ref.spatializer_plugin_name();
        let _ = engine_ref.mixer_effect_names();
        assert!(engine_ref.mixer_effect_params("NonExistent").is_none());
        assert!(engine_ref.mixer_effect_can_be_sidechain_target("Duck Volume"));
        assert!(engine_ref.mixer_effect_can_be_sidechain_target("Receive"));
        assert!(!engine_ref.mixer_effect_can_be_sidechain_target("NonExistent"));
        let mut buf = [0.0f32; 4];
        assert!(!engine_ref.mixer_effect_get_float_buffer_into(1, "NonExistent", "buf", &mut buf));
    });
    handle
        .join()
        .expect("plugin queries must never deadlock on mixer mutex");
}

#[test]
fn deterministic_offline_rendering_remains_bit_exact_through_command_queue() {
    let run = || {
        let engine = Engine::new(
            ProjectAudioSettings {
                sample_rate: 48000,
                dsp_buffer_size: 256,
                ..Default::default()
            },
            false,
        );
        assert!(engine.capture_start());
        engine.add_clip(1, Clip::new(1, 48000, vec![0.375; 48000]));
        engine.update_source(
            3,
            SourceParams {
                clip: 1,
                group: 1,
                volume: 0.6,
                pitch: 1.1,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        engine.update_group(1, 0.85, 1.0);
        assert_eq!(
            engine.source_command(
                3,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
        let _ = engine.frame(&AudioFramePacket {
            listener_volume: 0.9,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        });
        let first = engine
            .capture_render(256 * 2, Vec::new(), 256.0 / 48000.0)
            .unwrap();
        engine.update_source(
            3,
            SourceParams {
                clip: 1,
                group: 1,
                volume: 0.3,
                pitch: 0.9,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        let second = engine
            .capture_render(256 * 2, Vec::new(), 256.0 / 48000.0)
            .unwrap();
        (first.samples, second.samples)
    };
    let (a1, a2) = run();
    let (b1, b2) = run();
    assert_eq!(
        a1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        b1.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
    );
    assert_eq!(
        a2.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        b2.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
    );
    assert!(a1.iter().any(|&v| v != 0.0));
}

#[test]
fn publish_after_mixer_update_skips_unchanged_idle_sources_and_tracks_transitions() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    // 2048-frame clip at 48 kHz so two 1024-frame buffers finish a non-looping voice.
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 2048]));
    engine.add_clip(2, Clip::new(1, 48000, vec![0.5; 2048]));

    // Register 200 idle sources and 2 active sources (one one-shot/finite, one looping).
    for h in 100..300u64 {
        engine.update_source(
            h,
            SourceParams {
                clip: 1,
                volume: 1.0,
                pitch: 1.0,
                ..Default::default()
            },
        );
    }
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            ..Default::default()
        },
    );
    engine.update_source(
        2,
        SourceParams {
            clip: 2,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );

    // Every idle source reports stopped with is_virtual = 1 (clip assigned) and cmd_queue empty.
    assert!(!engine.cmd_queue.has_pending());
    for h in 100..300u64 {
        let st = engine.source_state(h);
        assert_eq!(st.main, voice_state::NONE);
        assert_eq!(st.is_virtual, 1);
    }

    // With all 202 sources already published and idle, changed-state snapshot emits 0 entries.
    {
        let mut mixer = engine.mixer();
        let mut out = Vec::new();
        mixer.snapshot_source_states_changed(&mut out);
        assert!(
            out.is_empty(),
            "unchanged idle sources must not emit snapshots: got {}",
            out.len()
        );
    }

    // Play both active sources and check play -> advance -> pause -> unpause -> loop -> completion.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(engine.source_state(1).main, voice_state::PLAYING);
    assert_eq!(engine.source_state(2).main, voice_state::PLAYING);

    // Submit deferred voices via a listener frame, matching engine runtime cadence.
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });

    // Sub-buffer advance (buffers == 0) preserves state without advancing playback.
    engine.advance(0.001);
    assert_eq!(engine.source_state(1).position, 0.0);

    // Advance one 1024-frame DSP buffer: both active voices advance to 1024.
    engine.advance(1024.0 / 48000.0 + 1e-6);
    assert_eq!(engine.source_state(1).main, voice_state::PLAYING);
    assert!((engine.source_state(1).position - 1024.0).abs() < 1e-3);
    assert_eq!(engine.source_state(2).main, voice_state::PLAYING);
    assert!((engine.source_state(2).position - 1024.0).abs() < 1e-3);

    // Pause source 1, advance two buffers: source 1 stays paused at 1024 while source 2 loops.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PAUSE,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(engine.source_state(1).main, voice_state::PAUSED);
    engine.advance(2048.0 / 48000.0 + 1e-6);
    assert_eq!(engine.source_state(1).main, voice_state::PAUSED);
    assert!((engine.source_state(1).position - 1024.0).abs() < 1e-3);
    assert_eq!(engine.source_state(2).main, voice_state::PLAYING);
    assert!((engine.source_state(2).position - 1024.0).abs() < 1e-3);

    // Unpause source 1 and let it finish naturally; stop source 2 explicitly.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::UNPAUSE,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(engine.source_state(1).main, voice_state::PLAYING);
    engine.advance(2048.0 / 48000.0 + 1e-6);
    assert_eq!(engine.source_state(1).main, voice_state::NONE);
    assert_eq!(engine.source_state(2).main, voice_state::PLAYING);

    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(engine.source_state(2).main, voice_state::NONE);
    assert_eq!(engine.source_state(2).position, 0.0);

    // After everything stopped and settled, changed-state snapshot is empty again.
    {
        let mut mixer = engine.mixer();
        let mut out = Vec::new();
        mixer.snapshot_source_states_changed(&mut out);
        assert!(out.is_empty());
    }
}

#[test]
fn rt_publish_with_many_idle_sources_tracks_active_transitions_without_allocating() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 2048]));

    // Pre-register 200 idle sources and 1 active source on the control thread.
    for h in 100..300u64 {
        engine.update_source(
            h,
            SourceParams {
                clip: 1,
                volume: 1.0,
                pitch: 1.0,
                ..Default::default()
            },
        );
    }
    engine.update_source(
        7,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            ..Default::default()
        },
    );

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 1024 * 2];
    // Warm up one RT block so all initial commands drain.
    render(&mut out, 2);

    // Enqueue Play on source 7, render two blocks until natural completion, with zero RT allocs.
    assert_eq!(
        engine.source_command(
            7,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(engine.source_state(7).main, voice_state::PLAYING);
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });

    allocations::start();
    render(&mut out, 2);
    let allocs_block1 = allocations::finish();
    assert_eq!(allocs_block1, 0, "block 1 allocated on RT thread");
    assert_eq!(engine.source_state(7).main, voice_state::PLAYING);
    assert!((engine.source_state(7).position - 1024.0).abs() < 1e-3);

    allocations::start();
    render(&mut out, 2);
    let allocs_block2 = allocations::finish();
    assert_eq!(allocs_block2, 0, "block 2 allocated on RT thread");
    assert_eq!(engine.source_state(7).main, voice_state::NONE);
    assert_eq!(engine.source_state(150).main, voice_state::NONE);
    assert_eq!(engine.source_state(150).is_virtual, 1);
}

#[test]
fn rt_component_source_publishes_virtual_state_after_natural_completion() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 2048]));

    // Register a component source (`FILTER` enables component_playback so `completed_main` stays
    // populated until `update_suspension()` clears it on a subsequent `frame()`).
    engine.update_source(
        7,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::FILTER,
            ..Default::default()
        },
    );

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 1024 * 2];
    render(&mut out, 2);

    assert_eq!(
        engine.source_command(
            7,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let _ = engine.frame(&frame_pkt);

    // Render 2 blocks (2048 frames) so the non-looping clip finishes naturally at `end == T`.
    render(&mut out, 2);
    render(&mut out, 2);

    // Tick 1 after completion (`mixer.frames == T`): `update_suspension()` releases the stream
    // while retaining `completed_main`, so `has_channel == 0` and `is_virtual == 0`.
    let _ = engine.frame(&frame_pkt);
    allocations::start();
    render(&mut out, 2);
    assert_eq!(allocations::finish(), 0, "post-completion tick 1 allocated");
    let pub_after_tick1 = engine.source_state(7);
    let mix_after_tick1 = engine.mixer().source_state(7);
    assert_eq!(pub_after_tick1.main, mix_after_tick1.main);
    assert_eq!(pub_after_tick1.has_channel, mix_after_tick1.has_channel);
    assert_eq!(pub_after_tick1.is_virtual, mix_after_tick1.is_virtual);
    assert_eq!(
        pub_after_tick1.position.to_bits(),
        mix_after_tick1.position.to_bits()
    );

    // Tick 2 after completion (`mixer.frames > T`): `update_suspension()` clears `completed_main`,
    // transitioning the idle source back to `is_virtual == 1`. PublishedState must match Mixer.
    let _ = engine.frame(&frame_pkt);
    allocations::start();
    render(&mut out, 2);
    assert_eq!(allocations::finish(), 0, "post-completion tick 2 allocated");
    let pub_after_tick2 = engine.source_state(7);
    let mix_after_tick2 = engine.mixer().source_state(7);
    assert_eq!(pub_after_tick2.main, voice_state::NONE);
    assert_eq!(pub_after_tick2.has_channel, 0);
    assert_eq!(pub_after_tick2.is_virtual, 1);
    assert_eq!(pub_after_tick2.main, mix_after_tick2.main);
    assert_eq!(pub_after_tick2.has_channel, mix_after_tick2.has_channel);
    assert_eq!(pub_after_tick2.is_virtual, mix_after_tick2.is_virtual);
    assert_eq!(
        pub_after_tick2.position.to_bits(),
        mix_after_tick2.position.to_bits()
    );
}

#[test]
fn rt_heavy_command_drain_reverb_echo_ring_zone_and_plugin_allocate_and_free_nothing_on_rt() {
    use crate::plugin::{
        UnityAudioEffectDefinition, UnityAudioEffectState, UnityAudioParameterDefinition,
        definition_flags,
    };
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::AtomicUsize;

    static CREATE_CALLS: AtomicUsize = AtomicUsize::new(0);
    static RELEASE_CALLS: AtomicUsize = AtomicUsize::new(0);
    static PROCESS_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn create_rt_spat(_state: *mut UnityAudioEffectState) -> i32 {
        CREATE_CALLS.fetch_add(1, Ordering::Relaxed);
        0
    }
    unsafe extern "C" fn release_rt_spat(_state: *mut UnityAudioEffectState) -> i32 {
        RELEASE_CALLS.fetch_add(1, Ordering::Relaxed);
        0
    }
    unsafe extern "C" fn process_rt_spat(
        _state: *mut UnityAudioEffectState,
        in_buf: *mut f32,
        out_buf: *mut f32,
        length: u32,
        in_ch: i32,
        out_ch: i32,
    ) -> i32 {
        PROCESS_CALLS.fetch_add(1, Ordering::Relaxed);
        let n = (length as usize) * (in_ch.min(out_ch).max(0) as usize);
        unsafe {
            std::ptr::copy_nonoverlapping(in_buf, out_buf, n);
        }
        0
    }
    static mut DEF: UnityAudioEffectDefinition = unsafe { std::mem::zeroed() };
    static mut PTRS: [*mut UnityAudioEffectDefinition; 1] = [std::ptr::null_mut(); 1];
    unsafe extern "C" fn get_rt_spat_defs(out: *mut *mut *mut UnityAudioEffectDefinition) -> i32 {
        unsafe {
            let name = b"RtZeroAllocSpat\0";
            DEF.structsize = std::mem::size_of::<UnityAudioEffectDefinition>() as u32;
            DEF.paramstructsize = std::mem::size_of::<UnityAudioParameterDefinition>() as u32;
            DEF.numparameters = 0;
            DEF.flags = definition_flags::IS_SPATIALIZER;
            DEF.create = Some(create_rt_spat);
            DEF.release = Some(release_rt_spat);
            DEF.process = Some(process_rt_spat);
            for (i, &b) in name.iter().enumerate() {
                DEF.name[i] = b as c_char;
            }
            PTRS[0] = &raw mut DEF;
            *out = (&raw mut PTRS).cast();
        }
        1
    }

    CREATE_CALLS.store(0, Ordering::Relaxed);
    RELEASE_CALLS.store(0, Ordering::Relaxed);
    PROCESS_CALLS.store(0, Ordering::Relaxed);

    let settings = ProjectAudioSettings {
        spatializer_plugin: "RtZeroAllocSpat".into(),
        ..Default::default()
    };
    let engine = Engine::new(settings, false);
    assert_eq!(
        unsafe { engine.register_audio_plugin(get_rt_spat_defs as *const c_void) },
        1
    );
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip(1, Clip::new(2, 48000, vec![0.25; 4096 * 2]));

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 1024 * 2];
    render(&mut out, 2);

    let reverb_desc = protocol::AudioFilterDescriptor {
        id: 101,
        kind: protocol::filter_kind::REVERB,
        reverb: [
            0.0, -1000.0, -100.0, 1.49, 0.83, -2602.0, 0.007, 200.0, 0.011, 100.0, 100.0, 5000.0,
            0.0, 250.0,
        ],
        ..Default::default()
    };
    let echo_desc = protocol::AudioFilterDescriptor {
        id: 102,
        kind: protocol::filter_kind::ECHO,
        delay: 120.0,
        decay: 0.5,
        dry_mix: 1.0,
        wet_mix: 0.5,
        ..Default::default()
    };
    let lp_desc = protocol::AudioFilterDescriptor {
        id: 103,
        kind: protocol::filter_kind::LOWPASS,
        cutoff: 2000.0,
        resonance: 1.0,
        ..Default::default()
    };

    // 1) Calling thread prepares SharedRing (128 KB), SfxReverb, Echo, LowPass, and C-plugin
    // spatializer; RT drain & render must perform ZERO allocations and ZERO C-plugin create/release.
    let creates_before = CREATE_CALLS.load(Ordering::Relaxed);
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            spatial_blend: 1.0,
            flags: source_flags::KEEP_OUTPUT
                | source_flags::SPATIALIZE
                | source_flags::LOOP
                | source_flags::EFFECT_TRANSITIONS,
            filters: vec![reverb_desc, echo_desc, lp_desc],
            ..Default::default()
        },
    );
    assert_eq!(
        CREATE_CALLS.load(Ordering::Relaxed),
        creates_before + 1,
        "C spatializer plugin must be instantiated on the calling thread"
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );

    // Also activate listener reverb + reverb zone on the calling thread via `frame()`.
    let listener_filters = [reverb_desc];
    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER | frame_flags::ZONE_STARTUP,
        filters: listener_filters.as_ptr(),
        filter_count: listener_filters.len() as i32,
        zone: reverb_desc,
        ..Default::default()
    };
    let _ = engine.frame(&frame_pkt);

    let creates_on_rt_start = CREATE_CALLS.load(Ordering::Relaxed);
    let releases_on_rt_start = RELEASE_CALLS.load(Ordering::Relaxed);
    allocations::start();
    render(&mut out, 2);
    let (allocs_activate, deallocs_activate) = allocations::finish_with_deallocs();
    assert_eq!(
        (allocs_activate, deallocs_activate),
        (0, 0),
        "RT drain of SharedRing + SfxReverb + Echo + LowPass + ZoneReverb + C-plugin allocated or freed"
    );
    assert_eq!(
        CREATE_CALLS.load(Ordering::Relaxed),
        creates_on_rt_start,
        "C-plugin create must not run on the RT audio thread"
    );
    assert_eq!(
        RELEASE_CALLS.load(Ordering::Relaxed),
        releases_on_rt_start,
        "C-plugin release must not run on the RT audio thread"
    );
    assert!(
        PROCESS_CALLS.load(Ordering::Relaxed) > 0,
        "spatializer plugin should have processed audio"
    );
    assert!(
        out.iter().any(|&s| s.abs() > 1e-4),
        "expected audible output"
    );

    // 2) Grow Echo delay & retune reverb/lowpass: preallocated spare Echo history + zero-alloc
    // in-place filter update must allocate nothing on RT and retire the old Echo history off-RT.
    let mut grown_echo = echo_desc;
    grown_echo.delay = 400.0;
    let mut retuned_lp = lp_desc;
    retuned_lp.cutoff = 800.0;
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 0.8,
            pitch: 1.0,
            spatial_blend: 1.0,
            flags: source_flags::KEEP_OUTPUT
                | source_flags::SPATIALIZE
                | source_flags::LOOP
                | source_flags::EFFECT_TRANSITIONS,
            filters: vec![reverb_desc, grown_echo, retuned_lp],
            ..Default::default()
        },
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "RT Echo delay growth & filter retune allocated or freed"
    );

    // 3) Tear down spatializer, source filters, listener filters, and zone reverb: RT must push
    // displaced DSP/plugins to `retire_queue` with ZERO RT allocations and ZERO RT deallocations.
    engine.source_set_spatialize(1, false);
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            filters: Vec::new(),
            ..Default::default()
        },
    );
    let clear_frame = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let _ = engine.frame(&clear_frame);

    let releases_before_teardown = RELEASE_CALLS.load(Ordering::Relaxed);
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "RT full filter/zone/spatializer teardown allocated or freed"
    );
    assert_eq!(
        RELEASE_CALLS.load(Ordering::Relaxed),
        releases_before_teardown,
        "C-plugin release must be deferred off the RT audio thread via retire_queue"
    );

    // 4) Re-attach filters, then release the source: `ReleaseSource` drained on RT must neither
    // allocate nor free `PublishedSource::known_filters` or `Source` on the RT thread.
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            filters: vec![lp_desc],
            ..Default::default()
        },
    );
    render(&mut out, 2);
    engine.release_source(1);
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "RT ReleaseSource allocated or freed"
    );

    // Calling thread reclaims retired payloads on the next `frame()`.
    let _ = engine.frame(&clear_frame);
    assert!(
        RELEASE_CALLS.load(Ordering::Relaxed) > releases_before_teardown,
        "retired C-plugin must be released on the control thread"
    );
}

#[test]
fn stream_state_ring_wraparound_and_seek_allocate_nothing_and_preserve_samples() {
    use std::sync::atomic::AtomicUsize;

    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);

    // Deterministic stereo ramp across 65,536 frames (4 full STREAM_RING_FRAMES wraps).
    let total_frames = mixer::STREAM_CHUNK * 16;
    let cursor = Arc::new(AtomicUsize::new(0));
    let provider_cursor = cursor.clone();
    let provider = StreamProvider(Arc::new(move |dst: &mut [f32]| {
        let mut idx = provider_cursor.load(Ordering::Relaxed);
        for frame in dst.chunks_exact_mut(2) {
            let v = (idx % 1024) as f32 / 1024.0;
            frame[0] = v;
            frame[1] = -v;
            idx += 1;
        }
        provider_cursor.store(idx, Ordering::Relaxed);
    }));

    let mut clip = Clip {
        channels: 2,
        rate: 48000,
        frames: total_frames,
        samples: Vec::new(),
        stream: true,
        provider: Some(provider),
        ambisonic: false,
        disallows_negative_pitch: false,
    };
    clip.stream = true;
    engine.add_clip(10, clip);

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 1024 * 2];
    render(&mut out, 2);

    engine.update_source(
        1,
        SourceParams {
            clip: 10,
            volume: 1.0,
            pitch: 1.0,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let _ = engine.frame(&frame_pkt);

    // Render 48 blocks (49,152 frames = 3 full wraps of the 16,384-frame ring) with ZERO RT
    // allocations or deallocations.
    let mut checked_samples = 0usize;
    for block in 0..48usize {
        allocations::start();
        render(&mut out, 2);
        let (allocs, deallocs) = allocations::finish_with_deallocs();
        assert_eq!(
            (allocs, deallocs),
            (0, 0),
            "streamed ring block {block} allocated or freed on RT thread"
        );
        // After the 64-frame startup gain ramp completes (block >= 1), samples must match the
        // deterministic ramp bit-for-bit across ring wraparound boundaries.
        if block >= 1 {
            for (f, pair) in out.chunks_exact(2).enumerate() {
                let global_frame = block * 1024 + f;
                let expected = (global_frame % 1024) as f32 / 1024.0;
                assert!(
                    (pair[0] - expected).abs() < 1e-6 && (pair[1] + expected).abs() < 1e-6,
                    "ring wraparound mismatch at block {block} frame {f}: got {:?}, expected ({expected}, {})",
                    pair,
                    -expected
                );
                checked_samples += 1;
            }
        }
    }
    assert_eq!(checked_samples, 47 * 1024);

    // Verify ring state actually wrapped cleanly without reallocating.
    {
        let mixer = engine.mixer();
        let (cap, _read_frame, len_frames) = mixer
            .source(1)
            .and_then(mixer::Source::main_stream_ring_stats)
            .expect("stream voice still active");
        assert!(cap >= mixer::STREAM_CHUNK * 4);
        assert!(len_frames <= cap);
    }

    // Mid-stream SEEK must reuse the ring in place with zero RT allocations or deallocations.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::SEEK,
                time: 4096.0,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "stream SEEK allocated or freed on RT thread"
    );

    // Seek near the end of the finite streamed clip and let it complete naturally on RT:
    // `Box<StreamState>` must be pushed to `retire_queue`, never freed on the RT thread.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::SEEK,
                time: (total_frames - 512) as f64,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "natural completion of streamed voice allocated or freed on RT thread"
    );
    assert_eq!(engine.source_state(1).main, voice_state::NONE);
    let _ = engine.frame(&frame_pkt);
}

#[test]
fn rt_callback_never_blocks_on_contended_locks_and_survives_concurrent_clip_registration() {
    let engine = Arc::new(Engine::new(ProjectAudioSettings::default(), false));
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip(1, Clip::new(2, 48000, vec![0.4; 48000 * 2]));

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 512 * 2];
    render(&mut out, 2);

    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });
    render(&mut out, 2);
    assert!(out.iter().any(|&s| s.abs() > 0.1));

    // 1) While `mixer` mutex is held by another thread, RT callback returns silence immediately.
    {
        let _hold_mixer = engine.mixer.lock().unwrap();
        out.fill(1.0);
        let t0 = std::time::Instant::now();
        render(&mut out, 2);
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(50),
            "RT callback blocked on mixer lock"
        );
        assert!(out.iter().all(|&s| s == 0.0));
    }

    // 2) While `clip_store.write()` is held (e.g. asset loading), RT callback returns silence
    // immediately AND does not evict the active voice.
    {
        let _hold_store = engine.clip_store.write().unwrap();
        out.fill(1.0);
        let t0 = std::time::Instant::now();
        render(&mut out, 2);
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(50),
            "RT callback blocked on clip_store write lock"
        );
        assert!(out.iter().all(|&s| s == 0.0));
    }
    // After releasing clip_store, the voice continues playing cleanly!
    render(&mut out, 2);
    assert!(
        out.iter().any(|&s| s.abs() > 0.1),
        "voice must survive temporary clip_store contention without eviction"
    );

    // 3) While `published.write()` is held, RT callback still renders audio without blocking
    // and flushes pending state on the next uncontended quantum.
    {
        let _hold_pub = engine.published.write().unwrap();
        out.fill(0.0);
        let t0 = std::time::Instant::now();
        render(&mut out, 2);
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(50),
            "RT callback blocked on published write lock"
        );
        assert!(
            out.iter().any(|&s| s.abs() > 0.1),
            "RT callback should still produce audio when only PublishedState is contended"
        );
    }

    // 4) Concurrent clip registration / release storm while RT audio renders continuously.
    let stop = Arc::new(AtomicBool::new(false));
    let bg_engine = engine.clone();
    let bg_stop = stop.clone();
    let loader = std::thread::spawn(move || {
        let mut handle = 1000u64;
        while !bg_stop.load(Ordering::Relaxed) {
            bg_engine.add_clip(handle, Clip::new(2, 48000, vec![0.1; 4096]));
            if handle > 1008 {
                bg_engine.release_clip(handle - 8);
            }
            handle += 1;
        }
    });

    let mut audible_blocks = 0usize;
    for _ in 0..200 {
        render(&mut out, 2);
        if out.iter().any(|&s| s.abs() > 0.1) {
            audible_blocks += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    loader.join().unwrap();
    assert!(
        audible_blocks > 50,
        "expected continuous audio rendering during concurrent clip loads (got {audible_blocks}/200 audible blocks)"
    );

    // 5) Even if `clip_store.write()` is acquired during `command_prepared` on the RT thread,
    // caller-snapshotted `ClipCommandMeta` prevents `PLAY`, `PLAY_ONE_SHOT`, and `SEEK` from
    // dropping commands or corrupting seek positions to `0.0`.
    engine.update_source(
        2,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::SEEK,
                time: 12345.0,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip: 1,
                volume_scale: 0.5,
                ..Default::default()
            },
        ),
        1
    );
    {
        // Hold `clip_store.write()` while draining commands with `rt_nonblocking = true`.
        let _hold_store = engine.clip_store.write().unwrap();
        let mut mixer = engine.mixer.lock().unwrap();
        mixer.rt_nonblocking = true;
        let mut scratch = DrainScratch::new();
        drain_commands_locked(
            &mut mixer,
            &engine.cmd_queue,
            Some(&engine.retire_queue),
            &engine.published,
            &engine.has_completed_stream_tokens,
            &engine.config_snapshot,
            &engine.clock,
            &mut scratch,
            false,
        );
        mixer.rt_nonblocking = false;
        drop(_hold_store);
        let state = mixer.source_state(2);
        assert_eq!(
            state.main,
            voice_state::PLAYING,
            "PLAY must not be dropped on transient clip_store contention"
        );
        assert!(
            (state.position - 12345.0).abs() < 1e-3,
            "SEEK must preserve position instead of clamping to 0.0 (got {})",
            state.position
        );
        assert_eq!(
            state.one_shots, 1,
            "PLAY_ONE_SHOT must not be dropped on transient clip_store contention"
        );
    }
}

struct RtTestCompressedDecoder {
    samples: Arc<[f32]>,
    channels: usize,
    cursor: usize,
}

impl mixer::CompressedDecoder for RtTestCompressedDecoder {
    fn seek(&mut self, frame: usize) -> anyhow::Result<()> {
        let total = self.samples.len() / self.channels.max(1);
        self.cursor = frame.min(total);
        Ok(())
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let ch = self.channels.max(1);
        let total = self.samples.len() / ch;
        let avail = total.saturating_sub(self.cursor);
        let take = (out.len() / ch).min(avail);
        if take == 0 {
            return 0;
        }
        let start = self.cursor * ch;
        out[..take * ch].copy_from_slice(&self.samples[start..start + take * ch]);
        self.cursor += take;
        take
    }
}

struct RtTestCompressedSource {
    samples: Arc<[f32]>,
    channels: usize,
    resident_bytes: usize,
}

impl mixer::CompressedClipSource for RtTestCompressedSource {
    fn resident_bytes(&self) -> usize {
        self.resident_bytes
    }

    fn open_decoder(&self) -> anyhow::Result<Box<dyn mixer::CompressedDecoder>> {
        Ok(Box::new(RtTestCompressedDecoder {
            samples: self.samples.clone(),
            channels: self.channels,
            cursor: 0,
        }))
    }
}

#[test]
fn compressed_voice_rt_render_seek_loop_and_completion_allocate_nothing() {
    let total_frames = 48_000usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(total_frames * channels);
    for i in 0..total_frames {
        let t = i as f32 / 48_000.0;
        samples.push((t * 440.0 * std::f32::consts::TAU).sin() * 0.5);
        samples.push((t * 554.37 * std::f32::consts::TAU).cos() * 0.5);
    }
    let source: Arc<dyn mixer::CompressedClipSource> = Arc::new(RtTestCompressedSource {
        samples: samples.into(),
        channels,
        resident_bytes: 20_000,
    });

    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip_compressed(1, Clip::unloaded(channels, 48_000, total_frames), source);
    assert_eq!(engine.clip_memory(), (1, 20_000));

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 512 * 2];
    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let _ = engine.frame(&frame_pkt);
    render(&mut out, 2);

    // Start looping compressed main voice; pre-fill and worker registration happen on the calling
    // thread, so even the very first RT render block allocates and frees nothing.
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&frame_pkt);

    // 1. Steady-state RT render across multiple blocks (starting from block 0) allocates and
    //    frees nothing.
    allocations::start();
    let mut peak = 0.0f32;
    for _ in 0..8 {
        render(&mut out, 2);
        for &s in &out {
            peak = peak.max(s.abs());
        }
    }
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "steady-state compressed RT render allocated or freed"
    );
    assert!(
        peak > 0.1,
        "async compressed voice should produce audible output (peak={peak})"
    );

    // 1b. Concurrent PlayOneShot compressed voice: even the very first one-shot allocates and
    //     frees nothing on RT thanks to calling-thread capacity pre-allocation.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip: 1,
                volume_scale: 0.4,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&frame_pkt);
    allocations::start();
    for _ in 0..5 {
        render(&mut out, 2);
    }
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "first and concurrent compressed PlayOneShot RT render allocated or freed"
    );

    // 2. Mid-playback SEEK (near end to exercise loop wraparound) allocates/frees nothing on RT.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::SEEK,
                time: (total_frames - 256) as f64,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "compressed SEEK allocated or freed on RT thread"
    );
    // Let the background DecodeWorker process the seek and refill across loop wrap.
    std::thread::sleep(std::time::Duration::from_millis(15));
    allocations::start();
    let mut post_seek_peak = 0.0f32;
    for _ in 0..4 {
        render(&mut out, 2);
        for &s in &out {
            post_seek_peak = post_seek_peak.max(s.abs());
        }
    }
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "compressed loop wraparound allocated or freed on RT thread"
    );
    assert!(
        post_seek_peak > 0.1,
        "compressed loop wraparound should stay audible (peak={post_seek_peak})"
    );

    // 3. Pausing and resuming via PLAY must retire any unused prepared compressed stream off RT.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PAUSE,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "compressed PAUSE allocated or freed on RT thread"
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "resuming paused compressed voice allocated or freed on RT thread"
    );

    // 4. Disable LOOP, seek near EOF, and let voice complete naturally on RT: Box<StreamState>
    //    must be retired to retire_queue, never freed on RT.
    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            flags: 0,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::SEEK,
                time: (total_frames - 256) as f64,
                ..Default::default()
            },
        ),
        1
    );
    allocations::start();
    render(&mut out, 2);
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "natural completion of compressed voice allocated or freed on RT thread"
    );
    assert_eq!(engine.source_state(1).main, voice_state::NONE);
    let _ = engine.frame(&frame_pkt);
}

#[test]
fn compressed_clip_data_releases_clip_store_lock_before_decoding() {
    use std::sync::{Condvar, Mutex};

    struct BlockingCompressedSource {
        samples: Arc<[f32]>,
        channels: usize,
        entered: Arc<(Mutex<bool>, Condvar)>,
        release: Arc<(Mutex<bool>, Condvar)>,
    }

    impl mixer::CompressedClipSource for BlockingCompressedSource {
        fn resident_bytes(&self) -> usize {
            1024
        }

        fn open_decoder(&self) -> anyhow::Result<Box<dyn mixer::CompressedDecoder>> {
            {
                let (lock, cv) = &*self.entered;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
            {
                let (lock, cv) = &*self.release;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
            }
            Ok(Box::new(RtTestCompressedDecoder {
                samples: self.samples.clone(),
                channels: self.channels,
                cursor: 0,
            }))
        }
    }

    let frames = 2048usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let v = (i as f32 / frames as f32) * 0.5;
        samples.push(v);
        samples.push(-v);
    }
    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let source: Arc<dyn mixer::CompressedClipSource> = Arc::new(BlockingCompressedSource {
        samples: samples.clone().into(),
        channels,
        entered: entered.clone(),
        release: release.clone(),
    });

    let engine = Arc::new(Engine::new(ProjectAudioSettings::default(), false));
    engine.mixer().discard_output = false;
    engine.has_device_flag.store(true, Ordering::Release);
    engine.add_clip_compressed(1, Clip::unloaded(channels, 48_000, frames), source);
    engine.add_clip(2, Clip::new(1, 48_000, vec![0.4; 48_000]));

    // Empty GetData succeeds immediately without even opening the decoder.
    assert!(engine.clip_data(1, 0, &mut [], false));

    // Start clip 2 playing so RT render must acquire `clip_store.try_read()`.
    engine.update_source(
        5,
        SourceParams {
            clip: 2,
            volume: 1.0,
            pitch: 1.0,
            flags: source_flags::LOOP,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.source_command(
            5,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });
    let mut render = engine.build_render_fn();

    // Spawn a thread blocked inside `Engine::clip_data` decoding clip 1.
    let engine_bg = engine.clone();
    let reader = std::thread::spawn(move || {
        let mut buf = vec![0.0f32; 128 * channels];
        let ok = engine_bg.clip_data(1, 64, &mut buf, false);
        (ok, buf)
    });

    // Wait until the decoder is actively executing inside `clip_data`.
    {
        let (lock, cv) = &*entered;
        let mut guard = lock.lock().unwrap();
        while !*guard {
            guard = cv.wait(guard).unwrap();
        }
    }

    // While `clip_data` is blocked decoding, both `clip_store.write()` (via `add_clip`) and RT
    // `render()` (via `clip_store.try_read()`) must succeed immediately without blocking.
    engine.add_clip(3, Clip::new(1, 48_000, vec![0.1; 1024]));
    let mut out = vec![0.0f32; 512 * 2];
    render(&mut out, 2);
    let peak = out.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
    assert!(
        peak > 0.1,
        "RT render must not stall while another thread decodes clip_data (peak={peak})"
    );

    // Unblock `clip_data` and verify exact decoded samples.
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let (ok, buf) = reader.join().unwrap();
    assert!(ok);
    for f in 0..128 {
        assert!((buf[f * 2] - samples[(64 + f) * 2]).abs() < 1e-6);
        assert!((buf[f * 2 + 1] - samples[(64 + f) * 2 + 1]).abs() < 1e-6);
    }
}

#[test]
fn compressed_stream_non_rt_async_catches_up_past_full_ring_without_circular_wait() {
    let frames = 65_536usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let v = ((i as f32 * 0.001).sin()) * 0.5;
        samples.push(v);
        samples.push(-v * 0.5);
    }
    let source = RtTestCompressedSource {
        samples: samples.clone().into(),
        channels,
        resident_bytes: 4096,
    };
    let worker = mixer::DecodeWorker::spawn().unwrap();
    let mut stream =
        mixer::CompressedStream::new_async(&source, channels, frames, 0, false, &worker).unwrap();

    // Jump > 2 full SPSC rings ahead of `read_pos == 0` in non-RT mode (simulating offline
    // `AudioRenderer` capture or virtual fallback after an RT underrun). Must advance `read_pos`
    // cleanly instead of hitting the 2 s worker wait deadline.
    let target = (mixer::COMPRESSED_RING_FRAMES as u64) * 2 + 123;
    let start = std::time::Instant::now();
    stream.ensure(target + 1, false, false);
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "non-RT catch-up stalled for {elapsed:?} (circular wait on full SPSC ring)"
    );
    let (l0, r0) = stream.frame(target);
    let (l1, r1) = stream.frame(target + 1);
    let idx0 = (target as usize) * channels;
    let idx1 = ((target + 1) as usize) * channels;
    assert!(
        (l0 - samples[idx0]).abs() < 1e-6,
        "l0={l0} vs {}",
        samples[idx0]
    );
    assert!(
        (r0 - samples[idx0 + 1]).abs() < 1e-6,
        "r0={r0} vs {}",
        samples[idx0 + 1]
    );
    assert!(
        (l1 - samples[idx1]).abs() < 1e-6,
        "l1={l1} vs {}",
        samples[idx1]
    );
    assert!(
        (r1 - samples[idx1 + 1]).abs() < 1e-6,
        "r1={r1} vs {}",
        samples[idx1 + 1]
    );
}

#[test]
fn short_looping_compressed_clip_prefills_wraps_with_zero_first_block_underrun() {
    let frames = 256usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let phase = (i as f32 / frames as f32) * std::f32::consts::TAU;
        let v = 0.25 + 0.5 * phase.sin();
        samples.push(v);
        samples.push(-v);
    }
    let source = RtTestCompressedSource {
        samples: samples.clone().into(),
        channels,
        resident_bytes: 256,
    };

    // 1. Verify `prepare_for_worker(..., looping = true)` synchronously prefills wrapped loops
    //    (4096 frames = 16 full loops of a 256-frame clip) before any background worker runs.
    let (ring, _state) =
        mixer::CompressedStream::prepare_for_worker(&source, channels, frames, 0, true).unwrap();
    let _ = ring;

    // 2. Verify an RT 1024-frame first block (4 wraps) matches an uncompressed PCM reference
    //    engine sample-for-sample with audible output across every wrap.
    let settings = ProjectAudioSettings {
        sample_rate: 48_000,
        dsp_buffer_size: 1024,
        ..Default::default()
    };
    let engine_comp = Engine::new(settings.clone(), false);
    let engine_ref = Engine::new(settings, false);
    for eng in [&engine_comp, &engine_ref] {
        eng.mixer().discard_output = false;
        eng.has_device_flag.store(true, Ordering::Release);
    }
    engine_comp.add_clip_compressed(
        1,
        Clip::unloaded(channels, 48_000, frames),
        Arc::new(source),
    );
    engine_ref.add_clip(1, Clip::new(channels, 48_000, samples));

    let mut render_comp = engine_comp.build_render_fn();
    let mut render_ref = engine_ref.build_render_fn();
    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let mut warmup = vec![0.0f32; 1024 * 2];
    for (eng, render) in [
        (&engine_comp, &mut render_comp),
        (&engine_ref, &mut render_ref),
    ] {
        let _ = eng.frame(&frame_pkt);
        render(&mut warmup, 2);
        eng.update_source(
            9,
            SourceParams {
                clip: 1,
                volume: 1.0,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        assert_eq!(
            eng.source_command(
                9,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
        let _ = eng.frame(&frame_pkt);
    }

    let mut out_comp = vec![0.0f32; 1024 * 2];
    let mut out_ref = vec![0.0f32; 1024 * 2];
    render_comp(&mut out_comp, 2);
    render_ref(&mut out_ref, 2);

    let max_diff = out_comp
        .iter()
        .zip(&out_ref)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_diff < 1e-5,
        "first-block short-loop RT output diverged from PCM reference (max_diff={max_diff})"
    );
    for wrap in 0..4 {
        let slice = &out_comp[wrap * frames * 2..(wrap + 1) * frames * 2];
        let peak = slice.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(
            peak > 0.5,
            "wrap {wrap} in first RT block underran (peak={peak})"
        );
    }
}

#[test]
fn rt_play_one_shot_burst_and_empty_capacity_params_allocate_and_free_nothing() {
    let settings = ProjectAudioSettings {
        sample_rate: 48_000,
        dsp_buffer_size: 1024,
        ..Default::default()
    };
    let engine = Engine::new(settings, false);
    engine.mixer().discard_output = false;
    engine.set_meter_enabled(true);

    // Pre-register a stereo decoded clip and a compressed clip plus 32 idle sources so the
    // mixer's source map has ample pre-existing capacity and many idle entries.
    let frames = 4096usize;
    let mut pcm = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = ((i as f32 / 48_000.0) * 440.0 * std::f32::consts::TAU).sin() * 0.25;
        pcm.push(s);
        pcm.push(-s);
    }
    engine.add_clip(1, Clip::new(2, 48_000, pcm.clone()));
    engine.add_clip_compressed(
        2,
        Clip::unloaded(2, 48_000, frames),
        Arc::new(RtTestCompressedSource {
            samples: pcm.into(),
            channels: 2,
            resident_bytes: 1024,
        }),
    );

    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    for h in 1..=32u64 {
        engine.update_source(
            h,
            SourceParams {
                clip: 1,
                volume: 0.5,
                pitch: 1.0,
                ..Default::default()
            },
        );
    }
    let _ = engine.frame(&frame_pkt);

    // Switch into live real-time mode.
    engine.has_device_flag.store(true, Ordering::Release);
    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 512 * 2];
    render(&mut out, 2);

    // 1. First PlayOneShot and a burst of 12 concurrent PlayOneShots (crossing cap 0 -> 8 -> 16)
    //    must perform zero RT allocations and zero RT deallocations.
    for i in 0..12 {
        assert_eq!(
            engine.source_command(
                1,
                AudioSourceCommand {
                    kind: command::PLAY_ONE_SHOT,
                    clip: if i % 2 == 0 { 1 } else { 2 },
                    volume_scale: 0.1,
                    ..Default::default()
                },
            ),
            1
        );
    }
    let _ = engine.frame(&frame_pkt);
    allocations::start();
    for _ in 0..6 {
        render(&mut out, 2);
    }
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "first and burst PlayOneShot commands allocated or freed on RT thread"
    );
    assert!(
        out.iter().any(|&s| s.abs() > 0.01),
        "PlayOneShot burst should be audible"
    );
    // Reclaim retired backing Vecs on the control thread.
    let _ = engine.frame(&frame_pkt);

    // 2. Replacing SourceParams whose Vecs are empty-with-capacity (`len == 0, cap > 0`) must
    //    retire them off-thread instead of dropping them on the RT audio thread.
    engine.update_source(
        2,
        SourceParams {
            clip: 1,
            volume: 0.6,
            pitch: 1.0,
            filters: Vec::with_capacity(4),
            rolloff_curve: Vec::with_capacity(8),
            spatial_blend_curve: Vec::with_capacity(8),
            spread_curve: Vec::with_capacity(8),
            ..Default::default()
        },
    );
    render(&mut out, 2);
    engine.update_source(
        2,
        SourceParams {
            clip: 1,
            volume: 0.4,
            pitch: 1.0,
            ..Default::default()
        },
    );
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "replacing empty-with-capacity SourceParams deallocated on RT thread"
    );

    // 3. Steady-state render with 30+ idle sources + metering does zero RT allocs/deallocs and
    //    polling `read_meter_peaks` succeeds cleanly.
    allocations::start();
    for _ in 0..8 {
        render(&mut out, 2);
    }
    assert_eq!(
        allocations::finish_with_deallocs(),
        (0, 0),
        "steady-state mixed idle/active RT render allocated or freed"
    );
    let (pk_l, pk_r, _) = engine.read_meter_peaks();
    assert!(pk_l.is_finite() && pk_r.is_finite());
}

#[test]
fn rt_command_bursts_across_capacity_boundaries_allocate_nothing_and_preserve_fifo() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    // Constant 0.5 mono clip so output PCM directly reflects the applied volume.
    engine.add_clip(1, Clip::new(1, 48000, vec![0.5; 48000]));

    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };

    // Pre-register 4 sources so steady-state bursts update existing sources.
    for handle in 1..=4u64 {
        engine.update_source(
            handle,
            SourceParams {
                clip: 1,
                volume: 0.25,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        assert_eq!(
            engine.source_command(
                handle,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
    }
    let _ = engine.frame(&frame_pkt);

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];
    render(&mut out, 2);

    // Measure every burst size across the 256 / 512 / 1024 / 1500 capacity boundaries.
    for &burst in &[256usize, 257, 512, 513, 1024, 1500] {
        let mut expected_vol = [0.0f32; 4];
        for i in 0..burst {
            let slot = i % 4;
            let handle = (slot + 1) as u64;
            let vol = 0.1 + ((i + 1) as f32 / (burst + 1) as f32) * 0.7;
            expected_vol[slot] = vol;
            engine.update_source(
                handle,
                SourceParams {
                    clip: 1,
                    volume: vol,
                    pitch: 1.0,
                    flags: source_flags::LOOP,
                    ..Default::default()
                },
            );
        }

        let mut total_allocs = 0u64;
        let mut total_reallocs = 0u64;
        let mut total_deallocs = 0u64;
        let mut blocks = 0usize;
        while engine.cmd_queue.has_pending() && blocks < 64 {
            allocations::start();
            render(&mut out, 2);
            let (a, r, d) = allocations::finish_detailed();
            total_allocs += a;
            total_reallocs += r;
            total_deallocs += d;
            blocks += 1;
        }
        assert!(
            !engine.cmd_queue.has_pending(),
            "burst {burst} did not finish draining within {blocks} blocks"
        );
        assert_eq!(
            (total_allocs, total_reallocs, total_deallocs),
            (0, 0, 0),
            "burst {burst} allocated/reallocated/freed on RT audio thread across {blocks} blocks"
        );

        // Verify strict FIFO: final volume on each source equals its exact last enqueued value,
        // and rendered PCM matches the summed source amplitudes (each playing constant 0.5).
        allocations::start();
        render(&mut out, 2);
        assert_eq!(
            allocations::finish_detailed(),
            (0, 0, 0),
            "post-burst steady render allocated on RT thread for burst {burst}"
        );
        // Equal-power mono-to-stereo center pan law scales each mono source by 1/sqrt(2) per channel.
        let expected_sum: f32 = expected_vol
            .iter()
            .map(|v| v * 0.5 * std::f32::consts::FRAC_1_SQRT_2)
            .sum();
        let last_sample = out[out.len() - 1];
        assert!(
            (last_sample - expected_sum).abs() < 0.02,
            "burst {burst}: expected steady PCM ~{expected_sum:.4}, got {last_sample:.4}"
        );

        // Confirm `in_flight` returned to 0 for every source.
        {
            let pub_state = engine.published.read().unwrap();
            for handle in 1..=4u64 {
                assert_eq!(
                    pub_state.sources.get(&handle).unwrap().in_flight,
                    0,
                    "burst {burst}: handle {handle} has leaked in_flight count"
                );
            }
        }
    }

    // Verify Play / Seek / Stop / Frame boundaries interspersed in a >256 burst are never dropped
    // or reordered.
    for i in 0..300 {
        engine.update_source(
            1,
            SourceParams {
                clip: 1,
                volume: 0.2 + (i as f32) * 0.001,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
    }
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::SEEK,
                time: 4096.0,
                ..Default::default()
            },
        ),
        1
    );
    assert_eq!(
        engine.source_command(
            2,
            AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&frame_pkt);
    for _ in 0..300 {
        engine.update_source(
            1,
            SourceParams {
                clip: 1,
                volume: 0.6,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
    }
    let mut blocks = 0usize;
    while engine.cmd_queue.has_pending() && blocks < 32 {
        allocations::start();
        render(&mut out, 2);
        assert_eq!(
            allocations::finish_detailed(),
            (0, 0, 0),
            "interleaved control burst allocated on block {blocks}"
        );
        blocks += 1;
    }
    assert!(!engine.cmd_queue.has_pending());
    assert_eq!(engine.source_state(2).main, voice_state::NONE);
    assert_eq!(engine.source_state(1).main, voice_state::PLAYING);
    assert!(
        engine.source_state(1).position >= 4096.0,
        "SEEK inside burst must not be dropped or reordered (got {})",
        engine.source_state(1).position
    );
}

#[test]
fn rt_burst_with_contended_publish_retire_backpressure_and_speaker_modes_allocates_nothing() {
    for (speaker_mode, channels) in [
        (mixer::speaker_mode::MONO, 1usize),
        (mixer::speaker_mode::STEREO, 2usize),
        (mixer::speaker_mode::MODE_5POINT1, 6usize),
    ] {
        let engine = Engine::with_virtual_channels(
            ProjectAudioSettings {
                sample_rate: 48000,
                dsp_buffer_size: 256,
                speaker_mode,
                ..Default::default()
            },
            false,
            channels,
        );
        engine.has_device_flag.store(true, Ordering::Release);
        engine.mixer().discard_output = false;
        engine.add_clip(1, Clip::new(1, 48000, vec![0.4; 48000]));

        let frame_pkt = AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        };
        engine.update_source(
            1,
            SourceParams {
                clip: 1,
                volume: 0.5,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        assert_eq!(
            engine.source_command(
                1,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
        let _ = engine.frame(&frame_pkt);

        let mut render = engine.build_render_fn();
        let mut out = vec![0.0f32; 256 * channels];
        render(&mut out, channels);

        // 1. Hold `published.read()` while rendering across a 1200-command burst so
        //    `published.try_write()` returns WouldBlock and `pending_in_flight` fills to capacity.
        for i in 0..1200 {
            engine.update_source(
                1,
                SourceParams {
                    clip: 1,
                    volume: 0.25 + (i as f32 / 1200.0) * 0.5,
                    pitch: 1.0,
                    flags: source_flags::LOOP,
                    ..Default::default()
                },
            );
        }
        {
            let _hold_published = engine.published.read().unwrap();
            for block in 0..6 {
                allocations::start();
                render(&mut out, channels);
                assert_eq!(
                    allocations::finish_detailed(),
                    (0, 0, 0),
                    "speaker_mode={speaker_mode} contended block {block} allocated on RT thread"
                );
                assert!(out.iter().any(|&s| s.abs() > 0.01));
            }
        }
        // Once published lock is released, all remaining commands drain cleanly with zero allocs.
        let mut blocks = 0;
        while engine.cmd_queue.has_pending() && blocks < 64 {
            allocations::start();
            render(&mut out, channels);
            assert_eq!(
                allocations::finish_detailed(),
                (0, 0, 0),
                "speaker_mode={speaker_mode} post-contention block {blocks} allocated on RT thread"
            );
            blocks += 1;
        }
        assert!(!engine.cmd_queue.has_pending());
        assert_eq!(engine.published.read().unwrap().sources[&1].in_flight, 0);

        // 2. Burst of 1300 heap-owning `SourceParams` updates (each retires `old_params` into
        //    `retire_queue`, exceeding its 1024-node pool) without calling `frame()` until mid-way:
        //    RT callback must apply backpressure with zero allocations, then finish draining cleanly
        //    once the control thread reclaims retired payloads.
        for i in 0..1300 {
            engine.update_source(
                1,
                SourceParams {
                    clip: 1,
                    volume: 0.2 + (i as f32 / 1300.0) * 0.6,
                    pitch: 1.0,
                    flags: source_flags::LOOP,
                    rolloff_curve: vec![1.0, 0.5],
                    ..Default::default()
                },
            );
        }
        for block in 0..8 {
            allocations::start();
            render(&mut out, channels);
            assert_eq!(
                allocations::finish_detailed(),
                (0, 0, 0),
                "speaker_mode={speaker_mode} retire-backpressure block {block} allocated on RT thread"
            );
        }
        // Reclaim retired payloads on the main thread (as `frame()` does), then finish draining.
        engine.reclaim_retired_payloads();
        let mut drain_blocks = 0;
        while engine.cmd_queue.has_pending() && drain_blocks < 64 {
            allocations::start();
            render(&mut out, channels);
            assert_eq!(
                allocations::finish_detailed(),
                (0, 0, 0),
                "speaker_mode={speaker_mode} post-reclaim block {drain_blocks} allocated on RT thread"
            );
            drain_blocks += 1;
        }
        assert!(!engine.cmd_queue.has_pending());
        engine.reclaim_retired_payloads();
        assert_eq!(engine.published.read().unwrap().sources[&1].in_flight, 0);
    }
}

#[test]
fn rt_release_source_burst_beyond_capacity_allocates_nothing_and_releases_all() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 48000]));

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];

    // KEEP_OUTPUT inserts through attach_source_output_ring before the parameter
    // update. Count that first block as well as the release burst.
    for h in 1..=160u64 {
        engine.update_source(
            h,
            SourceParams {
                clip: 1,
                volume: 0.5,
                pitch: 1.0,
                flags: source_flags::KEEP_OUTPUT,
                ..Default::default()
            },
        );
    }
    allocations::start();
    render(&mut out, 2);
    assert_eq!(allocations::finish_detailed(), (0, 0, 0));
    assert!(!engine.cmd_queue.has_pending());
    engine.reclaim_retired_payloads();

    // Release all 160 sources in one burst (> 64 `released` cap and > 128 `pending_released` cap).
    for h in 1..=160u64 {
        engine.release_source(h);
    }
    let mut blocks = 0;
    while engine.cmd_queue.has_pending() && blocks < 32 {
        allocations::start();
        render(&mut out, 2);
        assert_eq!(
            allocations::finish_detailed(),
            (0, 0, 0),
            "release burst block {blocks} allocated on RT thread"
        );
        blocks += 1;
    }
    assert!(!engine.cmd_queue.has_pending());
    engine.reclaim_retired_payloads();
    assert!(engine.published.read().unwrap().sources.is_empty());
    assert!(engine.mixer().source(1).is_none());
    assert!(engine.mixer().source(160).is_none());
}

#[test]
fn rt_dirty_handles_clip_store_contention_converges_published_state_without_allocs() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    // Short 10-frame non-looping clip: finishes within a single 256-frame render block so the
    // mixer returns to `main == NONE` (identical to pre-command `last_published`).
    engine.add_clip(1, Clip::new(1, 48000, vec![0.25; 10]));

    let frame_pkt = AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    };
    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];

    engine.update_source(
        1,
        SourceParams {
            clip: 1,
            volume: 1.0,
            pitch: 1.0,
            ..Default::default()
        },
    );
    let _ = engine.frame(&frame_pkt);
    render(&mut out, 2);
    assert_eq!(engine.source_state(1).main, voice_state::NONE);

    // Queue optimistic PLAY + Frame submission: control thread publishes `PLAYING` with
    // `in_flight == 1`. Holding `clip_store.write()` during the drain block causes
    // `snapshot_source_states_for_handles` to return `false` (`WouldBlock`) while `in_flight`
    // decrements back to 0.
    assert_eq!(
        engine.source_command(
            1,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        ),
        1
    );
    let _ = engine.frame(&frame_pkt);
    assert_eq!(engine.source_state(1).main, voice_state::PLAYING);

    {
        let _clip_write = engine.clip_store.write().unwrap();
        allocations::start();
        render(&mut out, 2);
        assert_eq!(
            allocations::finish_detailed(),
            (0, 0, 0),
            "clip_store-contended DirtyHandles publish allocated on RT thread"
        );
    }

    // Release `clip_store`: the 10-frame clip completes in this block, returning mixer state to
    // `NONE` (identical to pre-command `last_published`). Without `force_republish()` on the
    // contended `DirtyHandles` path, `snapshot_source_states_changed` would see `changed == false`
    // and leave `PublishedState` permanently stuck at optimistic `PLAYING`.
    allocations::start();
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_detailed(),
        (0, 0, 0),
        "post-contention reconciliation allocated on RT thread"
    );
    assert_eq!(
        engine.source_state(1).main,
        voice_state::NONE,
        "PublishedState stayed stuck at optimistic PLAYING after transient clip_store contention"
    );
}

#[test]
fn rt_more_than_256_active_sources_all_publish_without_starvation_or_allocs() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            real_voices: 32,
            virtual_voices: 512,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(1, 48000, vec![0.1; 48000]));

    let mut render = engine.build_render_fn();
    let mut out = vec![0.0f32; 256 * 2];

    const SOURCE_COUNT: u64 = 300;
    for h in 1..=SOURCE_COUNT {
        engine.update_source(
            h,
            SourceParams {
                clip: 1,
                volume: 0.2,
                pitch: 1.0,
                flags: source_flags::LOOP,
                ..Default::default()
            },
        );
        assert_eq!(
            engine.source_command(
                h,
                AudioSourceCommand {
                    kind: command::PLAY,
                    ..Default::default()
                },
            ),
            1
        );
    }
    let _ = engine.frame(&AudioFramePacket {
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        ..Default::default()
    });
    while engine.cmd_queue.has_pending() {
        render(&mut out, 2);
    }
    // Two warmup blocks so all 300 sources establish initial published positions.
    render(&mut out, 2);
    render(&mut out, 2);
    engine.reclaim_retired_payloads();

    let baseline_positions: Vec<f64> = (1..=SOURCE_COUNT)
        .map(|h| engine.source_state(h).position)
        .collect();

    // Two RT blocks must complete a full round-robin publish sweep across all 300 > 256 active
    // sources with zero allocations/reallocations/deallocations and zero starved sources.
    allocations::start();
    render(&mut out, 2);
    render(&mut out, 2);
    assert_eq!(
        allocations::finish_detailed(),
        (0, 0, 0),
        "publishing >256 active sources allocated on RT thread"
    );

    let mut advanced = 0usize;
    for (idx, &prev_pos) in baseline_positions.iter().enumerate() {
        let h = (idx as u64) + 1;
        let cur_pos = engine.source_state(h).position;
        if cur_pos > prev_pos {
            advanced += 1;
        }
    }
    assert_eq!(
        advanced, SOURCE_COUNT as usize,
        "all {SOURCE_COUNT} active sources must publish updated positions without starvation"
    );
}

#[test]
fn rt_source_growth_preserves_playback_without_heap_traffic() {
    let engine = Engine::new(
        ProjectAudioSettings {
            sample_rate: 48000,
            dsp_buffer_size: 256,
            real_voices: 256,
            virtual_voices: 512,
            ..Default::default()
        },
        false,
    );
    engine.has_device_flag.store(true, Ordering::Release);
    engine.mixer().discard_output = false;
    engine.add_clip(1, Clip::new(1, 48000, vec![0.125; 48000]));
    let mut render = engine.build_render_fn();
    let mut out = [0.0; 256 * 2];
    let mut previous = 0;
    // Cover both old Vec boundaries, plus the first two source table
    // boundaries on the pinned toolchain (112 and 224 usable buckets).
    for total in [64, 65, 112, 113, 128, 129, 160, 192, 224, 225, 256] {
        for handle in previous + 1..=total {
            engine.update_source(
                handle,
                SourceParams {
                    clip: 1,
                    volume: 1.0 / 64.0,
                    flags: source_flags::LOOP,
                    ..Default::default()
                },
            );
            assert_eq!(
                engine.source_command(
                    handle,
                    AudioSourceCommand {
                        kind: command::PLAY,
                        ..Default::default()
                    }
                ),
                1
            );
        }
        engine.frame(&AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        });
        allocations::start();
        render(&mut out, 2);
        assert_eq!(
            allocations::finish_detailed(),
            (0, 0, 0),
            "first block with {total} sources"
        );
        assert!(!engine.cmd_queue.has_pending());
        // The previous voices stay audible throughout the new voices' gain
        // ramp. By the last sample every centered mono voice must contribute.
        let gain = 0.125 / 64.0 * std::f32::consts::FRAC_1_SQRT_2;
        let floor = previous as f32 * gain;
        let expected = total as f32 * gain;
        assert!(
            out.iter()
                .all(|&v| v >= floor - 1e-5 && v <= expected + 1e-5)
        );
        assert!((out[out.len() - 1] - expected).abs() < 1e-5);
        for handle in 1..=total {
            let state = engine.source_state(handle);
            assert_eq!(state.main, voice_state::PLAYING);
            assert_eq!(state.is_virtual, 0);
            assert!(state.position > 0.0);
        }
        engine.reclaim_retired_payloads();
        previous = total;
    }
}

#[test]
fn rt_reentrant_source_growth_defers_in_fifo_until_control_prepares_storage() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.has_device_flag.store(true, Ordering::Release);
    let capacity = engine.mixer().source_capacity() as u64;
    let mut render = engine.build_render_fn();
    let mut out = [0.0; 256 * 2];
    let stop = AudioSourceCommand {
        kind: command::STOP,
        ..Default::default()
    };
    for handle in 1..=capacity {
        engine.source_command(handle, stop);
    }
    render(&mut out, 2);
    assert!(!engine.cmd_queue.has_pending());

    // A managed callback can submit a new handle while the mixer is full.
    // The following release must not pass the stalled insertion.
    let next = capacity + 1;
    allocations::start();
    {
        let _callback = queue::AudioCallbackGuard::enter();
        engine.source_set_spatialize(next, false);
        engine.release_source(1);
    }
    render(&mut out, 2);
    assert_eq!(allocations::finish_detailed(), (0, 0, 0));
    assert!(engine.cmd_queue.has_pending());
    assert!(engine.mixer.lock().unwrap().source(1).is_some());

    engine.frame(&AudioFramePacket::default());
    {
        let _busy = engine.config_snapshot.prepared_sources.lock().unwrap();
        allocations::start();
        render(&mut out, 2);
        assert_eq!(allocations::finish_detailed(), (0, 0, 0));
        assert!(engine.cmd_queue.has_pending());
    }
    allocations::start();
    render(&mut out, 2);
    assert_eq!(allocations::finish_detailed(), (0, 0, 0));
    assert!(!engine.cmd_queue.has_pending());
    assert!(engine.mixer().source(1).is_none());
    assert!(engine.mixer().source(next).is_some());
    engine.reclaim_retired_payloads();
}

#[test]
fn rt_full_source_table_reuses_released_slots_in_the_first_block() {
    let engine = Engine::new(ProjectAudioSettings::default(), false);
    engine.has_device_flag.store(true, Ordering::Release);
    let capacity = engine.mixer().source_capacity() as u64;
    let mut render = engine.build_render_fn();
    let mut out = [0.0; 256 * 2];
    let mut drain = || {
        allocations::start();
        render(&mut out, 2);
        assert_eq!(allocations::finish_detailed(), (0, 0, 0));
        assert!(!engine.cmd_queue.has_pending());
        engine.reclaim_retired_payloads();
    };

    for handle in 1..=capacity {
        engine.update_source(handle, SourceParams::default());
    }
    drain();

    // A deletion can leave a tombstone. Keep the population constant, first
    // resubmitting immediately, then replacing released handles in a later block.
    for handle in 1..=capacity {
        engine.release_source(handle);
        engine.update_source(handle, SourceParams::default());
        drain();
        assert!(engine.mixer().source(handle).is_some());
    }
    for handle in 1..=capacity {
        engine.release_source(handle);
        drain();
        engine.source_command(
            handle + capacity,
            AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        );
        drain();
        assert!(engine.mixer().source(handle + capacity).is_some());
    }
}
