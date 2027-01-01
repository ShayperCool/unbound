//! End-to-end integration tests for compressed mobile OGG/Vorbis audio playback:
//! verifies PCM parity, looping, `timeSamples` seeking, `PlayOneShot`, `PlayScheduled`,
//! concurrent multi-instance voices, and zero heap allocations/deallocations on the RT audio thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use unbound_mobile_runtime::audio::{
    AudioClipInfo, AudioDevice, AudioFilterDescriptor, AudioFramePacket, AudioSourceCommand,
    AudioSourcePacket, AudioSourceState, DeviceOpener, RenderFn, Vec3, command, engine,
    ffi_clip_data, ffi_decode_clip, ffi_dsp_time, ffi_frame, ffi_release_clip, ffi_release_source,
    ffi_source_command, ffi_source_state, ffi_update_source, frame_flags, init_device_with_opener,
    shutdown_device, source_flags, voice_state,
};

mod allocations {
    use super::*;

    thread_local! {
        static ALLOC_COUNT: Cell<Option<u64>> = const { Cell::new(None) };
        static DEALLOC_COUNT: Cell<Option<u64>> = const { Cell::new(None) };
    }

    struct CountingAllocator;

    #[global_allocator]
    static ALLOCATOR: CountingAllocator = CountingAllocator;

    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOC_COUNT.try_with(|c| {
                if let Some(n) = c.get() {
                    c.set(Some(n + 1));
                }
            });
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            let _ = DEALLOC_COUNT.try_with(|c| {
                if let Some(n) = c.get() {
                    c.set(Some(n + 1));
                }
            });
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let _ = ALLOC_COUNT.try_with(|c| {
                if let Some(n) = c.get() {
                    c.set(Some(n + 1));
                }
            });
            unsafe { System.realloc(ptr, layout, size) }
        }
    }

    pub fn start() {
        ALLOC_COUNT.with(|c| c.set(Some(0)));
        DEALLOC_COUNT.with(|c| c.set(Some(0)));
    }

    pub fn finish() -> (u64, u64) {
        let allocs = ALLOC_COUNT.with(|c| c.replace(None).unwrap_or(0));
        let deallocs = DEALLOC_COUNT.with(|c| c.replace(None).unwrap_or(0));
        (allocs, deallocs)
    }
}

struct CaptureDevice {
    sample_rate: u32,
    channels: usize,
}

impl AudioDevice for CaptureDevice {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn name(&self) -> String {
        "mobile-compressed-test-device".to_string()
    }
}

struct CaptureOpener {
    sample_rate: u32,
    render: Arc<Mutex<Option<RenderFn>>>,
}

impl DeviceOpener for CaptureOpener {
    fn open(
        &self,
        _sample_rate: Option<u32>,
        _buffer_size: u32,
        render: RenderFn,
    ) -> anyhow::Result<Box<dyn AudioDevice>> {
        *self.render.lock().unwrap() = Some(render);
        Ok(Box::new(CaptureDevice {
            sample_rate: self.sample_rate,
            channels: 2,
        }))
    }
}

fn default_frame_packet() -> AudioFramePacket {
    AudioFramePacket {
        delta_time: 1.0 / 60.0,
        listener_position: Vec3::default(),
        listener_forward: Vec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        },
        listener_up: Vec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
        listener_velocity: Vec3::default(),
        listener_volume: 1.0,
        flags: frame_flags::HAS_LISTENER,
        filter_count: 0,
        listener_plan: 0,
        filters: std::ptr::null(),
        zone: AudioFilterDescriptor::default(),
        listener_matrix: unbound_audio::plugin::IDENTITY_MATRIX,
    }
}

fn build_stereo_ogg(sample_rate: u32, frames: usize) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / sample_rate as f32;
        // Distinct tones on L/R channels with slow amplitude envelope so seek & loop positions are
        // clearly distinguishable.
        let env = 0.25 + 0.20 * (TAU * 0.5 * t).sin();
        pcm.push((TAU * 330.0 * t).sin() * env);
        pcm.push((TAU * 523.25 * t).sin() * env);
    }
    unbound_bundle::vorbis::encode_ogg(2, sample_rate, 0.35, &pcm).expect("encode OGG Vorbis")
}

#[test]
fn compressed_ogg_playback_parity_looping_seeking_scheduled_concurrent_and_zero_rt_allocs() {
    let rate = 48_000u32;
    let render_slot: Arc<Mutex<Option<RenderFn>>> = Arc::new(Mutex::new(None));
    let opener = Arc::new(CaptureOpener {
        sample_rate: rate,
        render: Arc::clone(&render_slot),
    });
    assert!(
        init_device_with_opener(opener),
        "test DeviceOpener must activate live RT engine mode"
    );

    // 4.0 s stereo 48 kHz OGG/Vorbis => 192_000 frames => 768_000 B PCM16 (> 512 KiB threshold).
    let frames = rate as usize * 4;
    let ogg_bytes = build_stereo_ogg(rate, frames);
    let pcm16_bytes = frames * 2 * std::mem::size_of::<i16>();
    assert!(ogg_bytes.len() * 8 < pcm16_bytes);

    let h_comp = 700_001u64;
    let h_pcm = 700_002u64;
    let src_comp = 700_101u64;
    let src_pcm = 700_102u64;
    let src_b = 700_103u64;
    let src_c = 700_104u64;
    let src_sched = 700_105u64;

    let baseline = engine().clip_memory().1;
    let mut info = AudioClipInfo::default();
    assert_eq!(
        unsafe {
            ffi_decode_clip(
                h_comp,
                ogg_bytes.as_ptr(),
                ogg_bytes.len() as i32,
                14, // OGGVORBIS
                0,
                &mut info,
            )
        },
        0
    );
    assert_eq!(info.frames, frames as i32);
    assert_eq!(info.channels, 2);
    assert_eq!(info.frequency, rate as i32);
    let length_sec = info.frames as f64 / info.frequency as f64;
    assert!((length_sec - 4.0).abs() < 1e-3);
    assert!(
        engine().is_clip_compressed(h_comp),
        "4s stereo OGG must be registered as compressed clip"
    );
    assert_eq!(
        engine().clip_memory().1 - baseline,
        ogg_bytes.len(),
        "compressed clip must hold only compact OGG bytes"
    );

    // Build an exact reference PCM16 clip from the same OGG via GetData for parity comparison.
    let mut ref_samples = vec![0.0f32; frames * 2];
    assert_eq!(
        unsafe {
            ffi_clip_data(
                h_comp,
                0,
                ref_samples.as_mut_ptr(),
                ref_samples.len() as i32,
                0,
            )
        },
        1
    );
    assert!(
        engine().is_clip_compressed(h_comp),
        "GetData must keep compressed OGG clip compressed"
    );
    let ref_pcm = unbound_audio::mixer::prepare_clip_pcm_compact(ref_samples);
    engine().add_clip_pcm(
        h_pcm,
        unbound_audio::Clip::unloaded(2, rate, frames),
        ref_pcm,
    );

    let frame = default_frame_packet();
    let mut render = render_slot
        .lock()
        .unwrap()
        .take()
        .expect("RenderFn captured");
    let block_frames = 512usize;
    let mut block_comp = vec![0.0f32; block_frames * 2];
    let mut block_pcm = vec![0.0f32; block_frames * 2];

    // Pre-create all sources before RT allocation measurement so HashMap capacity is warm.
    let make_pkt = |clip: u64, flags: u32| -> AudioSourcePacket {
        let mut pkt: AudioSourcePacket = unsafe { std::mem::zeroed() };
        pkt.clip = clip;
        pkt.volume = 1.0;
        pkt.pitch = 1.0;
        pkt.flags = flags;
        pkt
    };
    unsafe {
        ffi_update_source(src_comp, &make_pkt(h_comp, source_flags::LOOP));
        ffi_update_source(src_pcm, &make_pkt(h_pcm, source_flags::LOOP));
        ffi_update_source(src_b, &make_pkt(h_comp, source_flags::LOOP));
        ffi_update_source(src_c, &make_pkt(h_comp, 0));
        ffi_update_source(src_sched, &make_pkt(h_comp, 0));
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_comp, 2);

    // 1. Frame-by-frame audio parity: compressed OGG vs reference PCM16 playback.
    let play = AudioSourceCommand {
        kind: command::PLAY,
        ..Default::default()
    };
    let stop = AudioSourceCommand {
        kind: command::STOP,
        ..Default::default()
    };

    unsafe {
        ffi_source_command(src_comp, &play);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    let mut rendered_comp = Vec::with_capacity(block_frames * 2 * 4);
    for _ in 0..4 {
        render(&mut block_comp, 2);
        rendered_comp.extend_from_slice(&block_comp);
    }
    unsafe {
        ffi_source_command(src_comp, &stop);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_comp, 2); // drain stop

    unsafe {
        ffi_source_command(src_pcm, &play);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    let mut rendered_pcm = Vec::with_capacity(block_frames * 2 * 4);
    for _ in 0..4 {
        render(&mut block_pcm, 2);
        rendered_pcm.extend_from_slice(&block_pcm);
    }
    unsafe {
        ffi_source_command(src_pcm, &stop);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_pcm, 2); // drain stop

    let max_err = rendered_comp
        .iter()
        .zip(rendered_pcm.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    let comp_peak = rendered_comp.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        comp_peak > 0.1,
        "compressed OGG playback must produce audible stereo output (peak={comp_peak})"
    );
    assert!(
        max_err < 1e-3,
        "compressed OGG mixer output must match PCM16 playback (max_err={max_err})"
    );

    // 2. Individual voice controls before combined concurrent measurement:
    //    (a) timeSamples seek (`src_b` alone) must render mid-clip audio matching PCM16.
    let seek_mid = AudioSourceCommand {
        kind: command::SEEK,
        time: (frames / 2) as f64,
        ..Default::default()
    };
    unsafe {
        ffi_source_command(src_b, &play);
        ffi_source_command(src_b, &seek_mid);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_comp, 2); // dispatch SEEK to DecodeWorker
    std::thread::sleep(Duration::from_millis(25));
    let mut sought_peak = 0.0f32;
    for _ in 0..3 {
        render(&mut block_comp, 2);
        sought_peak = block_comp
            .iter()
            .map(|s| s.abs())
            .fold(sought_peak, f32::max);
    }
    assert!(
        sought_peak > 0.1,
        "mid-clip sought compressed OGG voice must produce audible output on its own (peak={sought_peak})"
    );
    let mut state_mid = AudioSourceState::default();
    unsafe {
        ffi_source_state(src_b, &mut state_mid);
        ffi_source_command(src_b, &stop);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    assert_eq!(state_mid.main, voice_state::PLAYING);
    assert!(
        state_mid.position >= (frames / 2) as f64,
        "mid-clip sought source timeSamples must advance from seek point, got {}",
        state_mid.position
    );
    render(&mut block_comp, 2); // drain stop

    //    (b) PlayScheduled (`src_sched` alone) must stay silent before dsp_time and become audible
    //        once dsp_time passes.
    let now_dsp_solo = ffi_dsp_time();
    let sched_solo = AudioSourceCommand {
        kind: command::PLAY,
        time: now_dsp_solo + 0.02, // ~960 frames (~1.88 blocks) from now
        ..Default::default()
    };
    unsafe {
        ffi_source_command(src_sched, &sched_solo);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_comp, 2); // 512 frames < 960 -> must still be silent
    let pre_sched_peak = block_comp.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    assert!(
        pre_sched_peak < 1e-5,
        "PlayScheduled compressed OGG must remain silent before scheduled dsp_time (peak={pre_sched_peak})"
    );
    let mut post_sched_peak = 0.0f32;
    for _ in 0..4 {
        render(&mut block_comp, 2);
        post_sched_peak = block_comp
            .iter()
            .map(|s| s.abs())
            .fold(post_sched_peak, f32::max);
    }
    assert!(
        post_sched_peak > 0.1,
        "PlayScheduled compressed OGG must produce audible output after scheduled dsp_time (peak={post_sched_peak})"
    );
    let mut state_sched = AudioSourceState::default();
    unsafe {
        ffi_source_state(src_sched, &mut state_sched);
        ffi_source_command(src_sched, &stop);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    assert_eq!(state_sched.main, voice_state::PLAYING);
    render(&mut block_comp, 2); // drain stop

    //    (c) Looping across clip end -> frame 0 (`src_comp` alone) must stay continuously audible
    //        with zero dropout across the wrap boundary.
    let seek_near_end = AudioSourceCommand {
        kind: command::SEEK,
        time: (frames - 1536) as f64,
        ..Default::default()
    };
    unsafe {
        ffi_source_command(src_comp, &play);
        ffi_source_command(src_comp, &seek_near_end);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    render(&mut block_comp, 2); // dispatch SEEK; position advances to ~frames - 1024
    std::thread::sleep(Duration::from_millis(25));
    for block_idx in 0..5 {
        render(&mut block_comp, 2); // crosses frames -> 0 on block 2 and continues past frame 0
        let peak = block_comp.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(
            peak > 0.05,
            "looping compressed OGG block {block_idx} across end->0 wrap must be audible (peak={peak})"
        );
    }
    let mut state_loop = AudioSourceState::default();
    unsafe {
        ffi_source_state(src_comp, &mut state_loop);
        ffi_source_command(src_comp, &stop);
        ffi_frame(&frame, std::ptr::null_mut());
    }
    assert_eq!(state_loop.main, voice_state::PLAYING);
    assert!(
        state_loop.position >= 0.0 && state_loop.position < 8192.0,
        "looping source timeSamples must wrap back near frame 0, got {}",
        state_loop.position
    );
    render(&mut block_comp, 2); // drain stop

    // 3. Combined multi-instance concurrent playback (looping wrap + mid-clip seek + PlayOneShot
    //    + PlayScheduled on the SAME compressed clip) with strict ZERO RT allocations/deallocations
    //    across both the loop wrap boundary and the scheduled start boundary.
    let one_shot = AudioSourceCommand {
        kind: command::PLAY_ONE_SHOT,
        clip: h_comp,
        volume_scale: 0.5,
        ..Default::default()
    };
    let now_dsp = ffi_dsp_time();
    let sched_start = AudioSourceCommand {
        kind: command::PLAY,
        time: now_dsp + 0.03, // ~1440 frames (~2.8 blocks), crosses inside measured RT window
        ..Default::default()
    };

    unsafe {
        // Source 1: looping starting 1536 frames before clip end; after 1 prime block (~512
        // frames), the wrap across `frames -> 0` occurs INSIDE the zero-alloc RT window.
        ffi_source_command(src_comp, &play);
        ffi_source_command(src_comp, &seek_near_end);
        // Source 2: concurrent instance starting mid-clip via timeSamples seek.
        ffi_source_command(src_b, &play);
        ffi_source_command(src_b, &seek_mid);
        // Source 3: PlayOneShot burst on the same compressed clip.
        ffi_source_command(src_c, &one_shot);
        ffi_source_command(src_c, &one_shot);
        // Source 4: PlayScheduled on the same compressed clip.
        ffi_source_command(src_sched, &sched_start);
        ffi_frame(&frame, std::ptr::null_mut());
    }

    // Render 1 priming block so the mixer dispatches SEEK commands to DecodeWorker, then wait
    // briefly for worker refill before entering the strict zero-alloc RT window.
    render(&mut block_comp, 2);
    std::thread::sleep(Duration::from_millis(25));

    let mut audible_blocks = 0usize;
    allocations::start();
    for _ in 0..8 {
        render(&mut block_comp, 2);
        if block_comp.iter().any(|&s| s.abs() > 0.05) {
            audible_blocks += 1;
        }
    }
    let (rt_allocs, rt_deallocs) = allocations::finish();
    assert_eq!(
        (rt_allocs, rt_deallocs),
        (0, 0),
        "RT audio mixing thread must perform zero allocations/deallocations across compressed OGG loop wrap, seek, one-shot, and scheduled start"
    );
    assert_eq!(
        audible_blocks, 8,
        "all 8 concurrent compressed OGG RT blocks must be audible"
    );

    // Reclaim any retired state on control thread and verify all concurrent sources are live.
    unsafe { ffi_frame(&frame, std::ptr::null_mut()) };
    unsafe {
        ffi_source_state(src_comp, &mut state_loop);
        ffi_source_state(src_b, &mut state_mid);
        ffi_source_state(src_sched, &mut state_sched);
    }
    assert_eq!(
        state_loop.main,
        voice_state::PLAYING,
        "looping compressed OGG source must remain playing past clip end"
    );
    assert!(
        state_loop.position >= 0.0 && state_loop.position < 8192.0,
        "looping source timeSamples must wrap back near frame 0 inside RT window, got {}",
        state_loop.position
    );
    assert_eq!(
        state_mid.main,
        voice_state::PLAYING,
        "mid-clip sought compressed OGG source must be playing"
    );
    assert!(
        state_mid.position >= (frames / 2) as f64,
        "mid-clip sought source timeSamples must advance from seek point, got {}",
        state_mid.position
    );
    assert_eq!(
        state_sched.main,
        voice_state::PLAYING,
        "PlayScheduled compressed OGG source must have started inside RT window"
    );

    // Clean up.
    for s in [src_comp, src_pcm, src_b, src_c, src_sched] {
        ffi_release_source(s);
    }
    ffi_release_clip(h_comp);
    ffi_release_clip(h_pcm);
    shutdown_device();
}
