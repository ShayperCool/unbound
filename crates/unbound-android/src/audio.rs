//! Android AAudio (`libaaudio.so`, API 26+) hardware audio output backend and C-ABI exports
//! backed by `unbound_mobile_runtime::audio`.

#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(target_os = "android")]
use std::sync::{Mutex, OnceLock};

use unbound_mobile_runtime::audio::{self as shared_audio, DEFAULT_SAMPLE_RATE};
pub use unbound_mobile_runtime::audio::{
    AudioCallback, AudioClipInfo, AudioFilterDescriptor, AudioFramePacket, AudioPlatformHooks,
    AudioSourceCommand, AudioSourcePacket, AudioSourceState, AudioStatus, Vec3, handle_audio_call,
};

/// Registers Android clip lookup & logging hooks with the shared mobile audio engine.
pub fn register_platform_hooks() {
    shared_audio::set_platform_hooks(AudioPlatformHooks {
        resolve_project_clip: crate::managed_host::resolve_packed_asset_file_by_guid,
        log_error: crate::android_log_error,
        platform_tag: "Android",
    });
}

#[cfg(target_os = "android")]
struct AndroidAudioDeviceState {
    stream_channels: AtomicU32,
    stream_format: AtomicU32,
    device_disconnected: AtomicBool,
    aaudio: Mutex<Option<aaudio::AAudioStreamHandle>>,
}

#[cfg(target_os = "android")]
fn android_device() -> &'static AndroidAudioDeviceState {
    static STATE: OnceLock<AndroidAudioDeviceState> = OnceLock::new();
    STATE.get_or_init(|| AndroidAudioDeviceState {
        stream_channels: AtomicU32::new(2),
        stream_format: AtomicU32::new(2), // AAUDIO_FORMAT_PCM_FLOAT
        device_disconnected: AtomicBool::new(false),
        aaudio: Mutex::new(None),
    })
}

/// Initializes the Android AAudio output stream (safe to call once at startup).
pub fn init_device() {
    register_platform_hooks();
    #[cfg(target_os = "android")]
    {
        let dev = android_device();
        let mut slot = dev.aaudio.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        match aaudio::AAudioStreamHandle::open_and_start(
            DEFAULT_SAMPLE_RATE,
            |rate, ch, fmt, burst| {
                dev.stream_channels.store(ch, Ordering::Release);
                dev.stream_format.store(fmt as u32, Ordering::Release);
                shared_audio::configure_device(rate, burst);
            },
        ) {
            Ok(stream) => {
                let rate = stream.sample_rate;
                let burst = stream.frames_per_burst;
                shared_audio::set_has_device(true);
                dev.device_disconnected.store(false, Ordering::Release);
                crate::android_log_info(&format!(
                    "Unbound: AAudio output stream started ({rate} Hz, {} ch, fmt={}, burst={burst} frames)",
                    stream.channels, stream.format
                ));
                *slot = Some(stream);
            }
            Err(err) => {
                crate::android_log_warn(&format!(
                    "Unbound: AAudio output unavailable ({err:#}); falling back to virtual audio clock"
                ));
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        shared_audio::configure_device(DEFAULT_SAMPLE_RATE, shared_audio::DEFAULT_DSP_BUFFER_SIZE);
    }
}

/// Pauses real-time AAudio output when Android suspends / pauses the Activity.
pub fn pause_device() {
    #[cfg(target_os = "android")]
    {
        let dev = android_device();
        if let Ok(mut slot) = dev.aaudio.lock()
            && let Some(stream) = slot.as_mut()
        {
            stream.pause();
            crate::android_log_info("Unbound: AAudio output stream paused");
        }
    }
}

/// Resumes (or reopens if disconnected) real-time AAudio output when Android resumes the Activity.
pub fn resume_device() {
    #[cfg(target_os = "android")]
    {
        let dev = android_device();
        if dev.device_disconnected.swap(false, Ordering::AcqRel) {
            if let Ok(mut slot) = dev.aaudio.lock() {
                *slot = None;
            }
            shared_audio::set_has_device(false);
            init_device();
            return;
        }
        if let Ok(mut slot) = dev.aaudio.lock() {
            if let Some(stream) = slot.as_mut() {
                if stream.resume() {
                    crate::android_log_info("Unbound: AAudio output stream resumed");
                } else {
                    *slot = None;
                    shared_audio::set_has_device(false);
                    drop(slot);
                    init_device();
                }
            } else {
                drop(slot);
                init_device();
            }
        }
    }
}

/// Stops and closes the AAudio stream on application exit.
pub fn shutdown_device() {
    #[cfg(target_os = "android")]
    {
        let dev = android_device();
        if let Ok(mut slot) = dev.aaudio.lock() {
            *slot = None;
        }
        shared_audio::set_has_device(false);
    }
}

#[cfg(target_os = "android")]
mod aaudio {
    use super::{android_device, shared_audio};
    use anyhow::{Result, bail};
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering;

    type AAudioStreamBuilder = c_void;
    type AAudioStream = c_void;
    type AAudioResult = i32;
    type AAudioDataCallbackResult = i32;

    const AAUDIO_OK: AAudioResult = 0;
    const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AAUDIO_USAGE_GAME: i32 = 14;
    const AAUDIO_CALLBACK_RESULT_CONTINUE: AAudioDataCallbackResult = 0;
    const AAUDIO_CALLBACK_RESULT_STOP: AAudioDataCallbackResult = 1;

    type DataCallbackFn = unsafe extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> AAudioDataCallbackResult;

    type ErrorCallbackFn = unsafe extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        error: AAudioResult,
    );

    struct AAudioFns {
        _lib: libloading::Library,
        create_builder: unsafe extern "C" fn(*mut *mut AAudioStreamBuilder) -> AAudioResult,
        delete_builder: unsafe extern "C" fn(*mut AAudioStreamBuilder) -> AAudioResult,
        set_direction: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_format: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_channel_count: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_sample_rate: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_performance_mode: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_sharing_mode: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_usage: Option<unsafe extern "C" fn(*mut AAudioStreamBuilder, i32)>,
        set_data_callback:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, DataCallbackFn, *mut c_void),
        set_error_callback:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, ErrorCallbackFn, *mut c_void),
        open_stream:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, *mut *mut AAudioStream) -> AAudioResult,
        request_start: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        request_pause: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        request_stop: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        close_stream: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        get_sample_rate: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_channel_count: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_format: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_frames_per_burst: unsafe extern "C" fn(*mut AAudioStream) -> i32,
    }

    unsafe impl Send for AAudioFns {}
    unsafe impl Sync for AAudioFns {}

    fn load_aaudio_fns() -> Result<&'static AAudioFns> {
        static FNS: OnceLock<std::result::Result<AAudioFns, String>> = OnceLock::new();
        let res = FNS.get_or_init(|| unsafe {
            let lib = libloading::Library::new("libaaudio.so")
                .map_err(|e| format!("dlopen libaaudio.so failed: {e}"))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get($name).map_err(|e| {
                        format!(
                            "missing export {}: {e}",
                            std::str::from_utf8($name).unwrap_or("?")
                        )
                    })?
                };
            }
            let set_usage = lib.get(b"AAudioStreamBuilder_setUsage\0").ok().map(|s| *s);
            Ok(AAudioFns {
                create_builder: sym!(b"AAudio_createStreamBuilder\0"),
                delete_builder: sym!(b"AAudioStreamBuilder_delete\0"),
                set_direction: sym!(b"AAudioStreamBuilder_setDirection\0"),
                set_format: sym!(b"AAudioStreamBuilder_setFormat\0"),
                set_channel_count: sym!(b"AAudioStreamBuilder_setChannelCount\0"),
                set_sample_rate: sym!(b"AAudioStreamBuilder_setSampleRate\0"),
                set_performance_mode: sym!(b"AAudioStreamBuilder_setPerformanceMode\0"),
                set_sharing_mode: sym!(b"AAudioStreamBuilder_setSharingMode\0"),
                set_usage,
                set_data_callback: sym!(b"AAudioStreamBuilder_setDataCallback\0"),
                set_error_callback: sym!(b"AAudioStreamBuilder_setErrorCallback\0"),
                open_stream: sym!(b"AAudioStreamBuilder_openStream\0"),
                request_start: sym!(b"AAudioStream_requestStart\0"),
                request_pause: sym!(b"AAudioStream_requestPause\0"),
                request_stop: sym!(b"AAudioStream_requestStop\0"),
                close_stream: sym!(b"AAudioStream_close\0"),
                get_sample_rate: sym!(b"AAudioStream_getSampleRate\0"),
                get_channel_count: sym!(b"AAudioStream_getChannelCount\0"),
                get_format: sym!(b"AAudioStream_getFormat\0"),
                get_frames_per_burst: sym!(b"AAudioStream_getFramesPerBurst\0"),
                _lib: lib,
            })
        });
        match res {
            Ok(fns) => Ok(fns),
            Err(msg) => bail!("{msg}"),
        }
    }

    unsafe extern "C" fn data_callback(
        _stream: *mut AAudioStream,
        _user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> AAudioDataCallbackResult {
        if audio_data.is_null() || num_frames <= 0 {
            return AAUDIO_CALLBACK_RESULT_CONTINUE;
        }
        let dev = android_device();
        let channels = (dev.stream_channels.load(Ordering::Acquire) as usize).max(1);
        let format = dev.stream_format.load(Ordering::Acquire) as i32;
        let total_samples = (num_frames as usize).saturating_mul(channels);

        if format == AAUDIO_FORMAT_PCM_FLOAT {
            let out =
                unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), total_samples) };
            shared_audio::render_realtime_interleaved_f32(out, channels);
            AAUDIO_CALLBACK_RESULT_CONTINUE
        } else if format == AAUDIO_FORMAT_PCM_I16 {
            let out_i16 =
                unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<i16>(), total_samples) };
            shared_audio::render_realtime_interleaved_i16(out_i16, channels);
            AAUDIO_CALLBACK_RESULT_CONTINUE
        } else {
            AAUDIO_CALLBACK_RESULT_STOP
        }
    }

    unsafe extern "C" fn error_callback(
        _stream: *mut AAudioStream,
        _user_data: *mut c_void,
        _error: AAudioResult,
    ) {
        android_device()
            .device_disconnected
            .store(true, Ordering::Release);
    }

    pub struct AAudioStreamHandle {
        fns: &'static AAudioFns,
        stream: *mut AAudioStream,
        pub sample_rate: u32,
        pub channels: u32,
        pub format: i32,
        pub frames_per_burst: u32,
    }

    unsafe impl Send for AAudioStreamHandle {}

    impl AAudioStreamHandle {
        pub fn open_and_start<F>(requested_rate: u32, before_start: F) -> Result<Self>
        where
            F: FnOnce(u32, u32, i32, u32),
        {
            let fns = load_aaudio_fns()?;
            let mut builder: *mut AAudioStreamBuilder = std::ptr::null_mut();
            let rc = unsafe { (fns.create_builder)(&mut builder) };
            if rc != AAUDIO_OK || builder.is_null() {
                bail!("AAudio_createStreamBuilder failed with {rc}");
            }
            let channels: u32 = 2;
            unsafe {
                (fns.set_direction)(builder, AAUDIO_DIRECTION_OUTPUT);
                (fns.set_format)(builder, AAUDIO_FORMAT_PCM_FLOAT);
                (fns.set_channel_count)(builder, channels as i32);
                (fns.set_sample_rate)(builder, requested_rate as i32);
                (fns.set_performance_mode)(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
                (fns.set_sharing_mode)(builder, AAUDIO_SHARING_MODE_SHARED);
                if let Some(set_usage) = fns.set_usage {
                    set_usage(builder, AAUDIO_USAGE_GAME);
                }
                (fns.set_data_callback)(builder, data_callback, std::ptr::null_mut());
                (fns.set_error_callback)(builder, error_callback, std::ptr::null_mut());
            }
            let mut stream: *mut AAudioStream = std::ptr::null_mut();
            let open_rc = unsafe { (fns.open_stream)(builder, &mut stream) };
            unsafe {
                (fns.delete_builder)(builder);
            }
            if open_rc != AAUDIO_OK || stream.is_null() {
                bail!("AAudioStreamBuilder_openStream failed with {open_rc}");
            }
            let actual_rate = unsafe { (fns.get_sample_rate)(stream) }.max(8000) as u32;
            let actual_channels = unsafe { (fns.get_channel_count)(stream) }.max(1) as u32;
            let actual_format = unsafe { (fns.get_format)(stream) };
            let burst = unsafe { (fns.get_frames_per_burst)(stream) }.max(0) as u32;
            if actual_format != AAUDIO_FORMAT_PCM_FLOAT && actual_format != AAUDIO_FORMAT_PCM_I16 {
                unsafe {
                    (fns.close_stream)(stream);
                }
                bail!("unsupported AAudio stream format {actual_format}");
            }
            before_start(actual_rate, actual_channels, actual_format, burst);
            let start_rc = unsafe { (fns.request_start)(stream) };
            if start_rc != AAUDIO_OK {
                unsafe {
                    (fns.close_stream)(stream);
                }
                bail!("AAudioStream_requestStart failed with {start_rc}");
            }
            Ok(Self {
                fns,
                stream,
                sample_rate: actual_rate,
                channels: actual_channels,
                format: actual_format,
                frames_per_burst: burst,
            })
        }

        pub fn pause(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    (self.fns.request_pause)(self.stream);
                }
            }
        }

        pub fn resume(&mut self) -> bool {
            if self.stream.is_null() {
                return false;
            }
            unsafe { (self.fns.request_start)(self.stream) == AAUDIO_OK }
        }
    }

    impl Drop for AAudioStreamHandle {
        fn drop(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    (self.fns.request_stop)(self.stream);
                    (self.fns.close_stream)(self.stream);
                }
                self.stream = std::ptr::null_mut();
            }
        }
    }
}

// ============================================================================
// NativeApi C exports (called by `Unbound.AndroidHost/AndroidEntry.cs`)
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_import_clip(
    handle: u64,
    guid: *const u8,
    guid_len: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    register_platform_hooks();
    unsafe { shared_audio::ffi_import_clip(handle, guid, guid_len, out_info) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_decode_clip(
    handle: u64,
    data: *const u8,
    len: i32,
    audio_type: i32,
    header_only: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    register_platform_hooks();
    unsafe { shared_audio::ffi_decode_clip(handle, data, len, audio_type, header_only, out_info) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_create_clip(
    handle: u64,
    frames: i32,
    channels: i32,
    frequency: i32,
    stream: i32,
) {
    shared_audio::ffi_create_clip(handle, frames, channels, frequency, stream);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_clip_data(
    handle: u64,
    offset_frames: i32,
    data: *mut f32,
    len: i32,
    write: i32,
) -> i32 {
    unsafe { shared_audio::ffi_clip_data(handle, offset_frames, data, len, write) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_release_clip(handle: u64) {
    shared_audio::ffi_release_clip(handle);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_update_source(
    handle: u64,
    packet: *const AudioSourcePacket,
) -> i32 {
    unsafe { shared_audio::ffi_update_source(handle, packet) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_source_command(
    handle: u64,
    cmd: *const AudioSourceCommand,
) -> i32 {
    unsafe { shared_audio::ffi_source_command(handle, cmd) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_source_state(
    handle: u64,
    out_state: *mut AudioSourceState,
) {
    unsafe { shared_audio::ffi_source_state(handle, out_state) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_release_source(handle: u64) {
    shared_audio::ffi_release_source(handle);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_update_group(handle: u64, gain: f32, pitch: f32) {
    shared_audio::ffi_update_group(handle, gain, pitch);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_frame(
    packet: *const AudioFramePacket,
    out_status: *mut AudioStatus,
) {
    unsafe { shared_audio::ffi_frame(packet, out_status) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_dsp_time() -> f64 {
    shared_audio::ffi_dsp_time()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_advance(real_delta: f64) {
    shared_audio::ffi_advance(real_delta);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_output_data(
    handle: u64,
    channel: i32,
    data: *mut f32,
    len: i32,
    window: i32,
) -> i32 {
    unsafe { shared_audio::ffi_output_data(handle, channel, data, len, window) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_set_callback(cb: Option<AudioCallback>) {
    shared_audio::ffi_set_callback(cb);
}
