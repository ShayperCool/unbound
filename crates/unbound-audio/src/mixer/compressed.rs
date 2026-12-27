//! Lock-free compressed and streaming audio clip playback.
//!
//! Asset clips configured with `CompressedInMemory` or `Streaming` retain only their compact
//! compressed bitstream (or file path, 0 resident audio bytes) in [`super::ClipStore`] instead of
//! decoding the entire multi-minute track into PCM in RAM. Each active voice owns a pre-allocated
//! power-of-two single-producer / single-consumer (SPSC) ring buffer filled either:
//! - asynchronously by [`DecodeWorker`] when running with a live real-time hardware audio device
//!   (zero allocations, zero deallocations, zero locks, and zero decoding on the audio thread), or
//! - synchronously inline when running on a virtual device, offline `AudioRenderer` capture, or
//!   direct [`super::Mixer`] unit tests (100% deterministic, zero underruns, no extra OS thread).
use anyhow::Result;
use std::{
    cell::UnsafeCell,
    collections::VecDeque,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Power-of-two ring capacity in frames per active compressed/streaming voice (~341 ms at 48 kHz).
pub(crate) const COMPRESSED_RING_FRAMES: usize = 16_384;
const COMPRESSED_RING_MASK: usize = COMPRESSED_RING_FRAMES - 1;
/// Decode granularity per refill step (in frames).
const DECODE_CHUNK_FRAMES: usize = 2048;
/// Initial frames pre-decoded on the control thread before handing a voice to the RT thread.
const PREFILL_FRAMES: usize = 4096;
/// Low-water threshold (in buffered frames) below which the RT thread wakes [`DecodeWorker`].
const WAKE_LOW_WATER_FRAMES: usize = COMPRESSED_RING_FRAMES / 2;

/// Sequential, seekable decoder instance owned by a single playing voice or [`DecodeWorker`].
pub trait CompressedDecoder: Send {
    /// Seeks to 0-based interleaved frame `frame`.
    fn seek(&mut self, frame: usize) -> Result<()>;

    /// Decodes up to `out.len() / channels` interleaved frames into `out`, returning the number
    /// of frames written (`0` indicates end-of-stream).
    fn read_frames(&mut self, out: &mut [f32]) -> usize;
}

/// Immutable, shareable compressed or file-backed audio clip source stored in [`super::ClipStore`].
pub trait CompressedClipSource: Send + Sync {
    /// Resident heap bytes retained by this clip source (`bytes.len()` for `CompressedInMemory`,
    /// `0` for disk `Streaming`).
    fn resident_bytes(&self) -> usize;

    /// Opens a fresh independent decoder positioned at frame 0.
    fn open_decoder(&self) -> Result<Box<dyn CompressedDecoder>>;
}

/// Lock-free wakeup handle shared between active [`CompressedStream`]s and [`DecodeWorker`].
pub(crate) struct DecodeWake {
    needs_work: AtomicBool,
    thread: OnceLock<std::thread::Thread>,
}

impl DecodeWake {
    fn new() -> Self {
        Self {
            needs_work: AtomicBool::new(false),
            thread: OnceLock::new(),
        }
    }

    /// Wait-free, zero-allocation wakeup safe to call on the real-time audio thread.
    #[inline]
    pub(crate) fn wake(&self) {
        // SeqCst forms a Dekker pair with `DecodeWorker`'s `needs_work.swap(false, SeqCst)` so
        // the worker cannot miss a wakeup due to store-load reordering on ARM64 or x86_64.
        if !self.needs_work.swap(true, Ordering::SeqCst)
            && let Some(thread) = self.thread.get()
        {
            thread.unpark();
        }
    }
}

/// Shared SPSC ring buffer between one producer (decoder) and one consumer (voice on audio thread).
///
/// Safety invariants:
/// - When `ack_gen == seek_gen`: standard SPSC ring. Consumer only reads slots in
///   `[read_pos, write_pos)` and writes `read_pos`; producer only writes slots in
///   `[write_pos, read_pos + COMPRESSED_RING_FRAMES)` and writes `write_pos`.
/// - When `ack_gen != seek_gen`: consumer has requested a seek and does NOT read `buf` or touch
///   `read_pos` until `ack_gen == local_gen`. Producer resets `read_pos = 0`, `write_pos = 0`,
///   seeks and prefills `buf`, re-verifies `seek_gen` hasn't advanced, and publishes `ack_gen`.
pub(crate) struct CompressedRing {
    buf: Box<[UnsafeCell<f32>]>,
    channels: usize,
    clip_frames: usize,
    read_pos: AtomicU64,
    write_pos: AtomicU64,
    seek_target: AtomicUsize,
    seek_gen: AtomicU64,
    ack_gen: AtomicU64,
    looping: AtomicBool,
    at_eof: AtomicBool,
    closed: AtomicBool,
}

// SAFETY: Access to `buf` is strictly partitioned between the single producer and single consumer
// via acquire/release atomic handoffs on `read_pos`, `write_pos`, `seek_gen`, and `ack_gen`.
unsafe impl Send for CompressedRing {}
unsafe impl Sync for CompressedRing {}

impl CompressedRing {
    fn new(channels: usize, clip_frames: usize, origin: usize, looping: bool) -> Self {
        let channels = channels.max(1);
        let len = COMPRESSED_RING_FRAMES * channels;
        let mut buf = Vec::with_capacity(len);
        for _ in 0..len {
            buf.push(UnsafeCell::new(0.0));
        }
        Self {
            buf: buf.into_boxed_slice(),
            channels,
            clip_frames,
            read_pos: AtomicU64::new(0),
            write_pos: AtomicU64::new(0),
            seek_target: AtomicUsize::new(origin.min(clip_frames)),
            seek_gen: AtomicU64::new(0),
            ack_gen: AtomicU64::new(0),
            looping: AtomicBool::new(looping),
            at_eof: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }

    #[inline]
    fn write_frames_at(&self, write_pos: u64, src: &[f32], frames: usize) {
        if frames == 0 {
            return;
        }
        let ch = self.channels;
        let start = (write_pos as usize) & COMPRESSED_RING_MASK;
        let first = (COMPRESSED_RING_FRAMES - start).min(frames);
        let second = frames - first;
        // SAFETY: Producer exclusively owns `[write_pos, write_pos + frames)` in `buf`.
        unsafe {
            let dst_base = self.buf.as_ptr() as *mut f32;
            std::ptr::copy_nonoverlapping(src.as_ptr(), dst_base.add(start * ch), first * ch);
            if second > 0 {
                std::ptr::copy_nonoverlapping(src.as_ptr().add(first * ch), dst_base, second * ch);
            }
        }
    }

    #[inline]
    fn write_zeros_at(&self, write_pos: u64, frames: usize) {
        if frames == 0 {
            return;
        }
        let ch = self.channels;
        let start = (write_pos as usize) & COMPRESSED_RING_MASK;
        let first = (COMPRESSED_RING_FRAMES - start).min(frames);
        let second = frames - first;
        // SAFETY: Producer exclusively owns `[write_pos, write_pos + frames)` in `buf`.
        unsafe {
            let dst_base = self.buf.as_ptr() as *mut f32;
            std::ptr::write_bytes(dst_base.add(start * ch), 0, first * ch);
            if second > 0 {
                std::ptr::write_bytes(dst_base, 0, second * ch);
            }
        }
    }

    #[inline]
    fn read_frame_slice(&self, logical_frame: u64, out: &mut [f32]) {
        let ch = self.channels;
        let slot = (logical_frame as usize) & COMPRESSED_RING_MASK;
        let copy = out.len().min(ch);
        // SAFETY: Caller verified `ack_gen == local_gen` and `read_pos <= logical_frame < write_pos`.
        unsafe {
            let src_base = (self.buf.as_ptr() as *const f32).add(slot * ch);
            std::ptr::copy_nonoverlapping(src_base, out.as_mut_ptr(), copy);
        }
    }

    #[inline]
    pub(crate) fn read_stereo(&self, logical_frame: u64) -> (f32, f32) {
        let ch = self.channels;
        let slot = (logical_frame as usize) & COMPRESSED_RING_MASK;
        // SAFETY: Caller verified `ack_gen == local_gen` and `read_pos <= logical_frame < write_pos`.
        unsafe {
            let ptr = (self.buf.as_ptr() as *const f32).add(slot * ch);
            if ch == 1 {
                let s = *ptr;
                (s, s)
            } else {
                (*ptr, *ptr.add(1))
            }
        }
    }
}

/// Producer-side decoding state for a single compressed voice.
pub(crate) struct CompressedDecoderState {
    decoder: Box<dyn CompressedDecoder>,
    scratch: Vec<f32>,
    channels: usize,
    cursor: usize,
    decoder_eof: bool,
    acked_gen: u64,
}

impl CompressedDecoderState {
    fn new(
        mut decoder: Box<dyn CompressedDecoder>,
        channels: usize,
        clip_frames: usize,
        origin: usize,
    ) -> Self {
        let channels = channels.max(1);
        let origin = origin.min(clip_frames);
        let mut decoder_eof = origin >= clip_frames;
        if origin > 0 && origin < clip_frames && decoder.seek(origin).is_err() {
            decoder_eof = true;
        }
        Self {
            decoder,
            scratch: vec![0.0; DECODE_CHUNK_FRAMES * channels],
            channels,
            cursor: origin,
            decoder_eof,
            acked_gen: 0,
        }
    }

    /// Services a pending seek or decodes up to `max_frames` into `ring`.
    /// Returns `true` if any work was performed.
    pub(crate) fn pump(&mut self, ring: &CompressedRing, max_frames: usize) -> bool {
        if ring.closed.load(Ordering::Acquire) {
            return false;
        }
        let req_gen = ring.seek_gen.load(Ordering::Acquire);
        if req_gen != self.acked_gen {
            return self.service_seek(ring, req_gen);
        }
        self.fill_available(ring, max_frames, req_gen)
    }

    fn service_seek(&mut self, ring: &CompressedRing, mut req_gen: u64) -> bool {
        loop {
            if ring.closed.load(Ordering::Acquire) {
                return false;
            }
            let target = ring
                .seek_target
                .load(Ordering::Acquire)
                .min(ring.clip_frames);
            self.cursor = target;
            self.decoder_eof = target >= ring.clip_frames;
            ring.at_eof.store(false, Ordering::Relaxed);
            if !self.decoder_eof && self.decoder.seek(target).is_err() {
                self.decoder_eof = true;
            }
            // Consumer does not access `read_pos`, `write_pos`, or `buf` while `ack_gen != seek_gen`.
            ring.read_pos.store(0, Ordering::Relaxed);
            ring.write_pos.store(0, Ordering::Relaxed);
            let _ = self.fill_available(ring, PREFILL_FRAMES, req_gen);
            let latest = ring.seek_gen.load(Ordering::Acquire);
            if latest != req_gen {
                req_gen = latest;
                continue;
            }
            self.acked_gen = req_gen;
            ring.ack_gen.store(req_gen, Ordering::Release);
            return true;
        }
    }

    fn fill_available(&mut self, ring: &CompressedRing, max_frames: usize, seek_gen: u64) -> bool {
        let mut did_work = false;
        let mut produced_total = 0usize;
        while produced_total < max_frames {
            if ring.closed.load(Ordering::Acquire)
                || ring.seek_gen.load(Ordering::Acquire) != seek_gen
            {
                break;
            }
            let read = ring.read_pos.load(Ordering::Acquire);
            let write = ring.write_pos.load(Ordering::Relaxed);
            let buffered = write.saturating_sub(read) as usize;
            let free = COMPRESSED_RING_FRAMES.saturating_sub(buffered);
            if free == 0 {
                break;
            }
            let want = free
                .min(DECODE_CHUNK_FRAMES)
                .min(max_frames - produced_total);
            if want == 0 {
                break;
            }
            if self.cursor >= ring.clip_frames {
                if ring.looping.load(Ordering::Acquire) && ring.clip_frames > 0 {
                    self.cursor = 0;
                    self.decoder_eof = false;
                    ring.at_eof.store(false, Ordering::Release);
                    if self.decoder.seek(0).is_err() {
                        self.decoder_eof = true;
                    }
                    continue;
                }
                // Stop writing at `clip_frames` so toggling `loop = true` mid-playback resumes
                // seamlessly from frame 0 with no gap; out-of-range reads already return 0.0.
                ring.at_eof.store(true, Ordering::Release);
                break;
            }
            let limit = want.min(ring.clip_frames - self.cursor);
            let written = if self.decoder_eof {
                ring.write_zeros_at(write, limit);
                self.cursor += limit;
                limit
            } else {
                let sample_limit = limit * self.channels;
                let got = self.decoder.read_frames(&mut self.scratch[..sample_limit]);
                if got == 0 {
                    self.decoder_eof = true;
                    ring.write_zeros_at(write, limit);
                    self.cursor += limit;
                    limit
                } else {
                    let got = got.min(limit);
                    ring.write_frames_at(write, &self.scratch[..got * self.channels], got);
                    self.cursor += got;
                    got
                }
            };
            if ring.seek_gen.load(Ordering::Acquire) != seek_gen {
                break;
            }
            ring.write_pos
                .store(write + written as u64, Ordering::Release);
            produced_total += written;
            did_work = true;
        }
        did_work
    }
}

struct WorkerEntry {
    ring: Arc<CompressedRing>,
    decoder: CompressedDecoderState,
}

/// Background decode worker thread owned lazily by [`crate::Engine`] when playing compressed or
/// streaming clips with a live real-time hardware output device.
pub(crate) struct DecodeWorker {
    wake: Arc<DecodeWake>,
    incoming: Arc<Mutex<VecDeque<WorkerEntry>>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DecodeWorker {
    pub(crate) fn spawn() -> std::io::Result<Self> {
        let wake = Arc::new(DecodeWake::new());
        let incoming = Arc::new(Mutex::new(VecDeque::<WorkerEntry>::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let w_wake = wake.clone();
        let w_incoming = incoming.clone();
        let w_shutdown = shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("unbound-audio-decode".into())
            .spawn(move || {
                let _ = w_wake.thread.set(std::thread::current());
                let mut active: Vec<WorkerEntry> = Vec::new();
                while !w_shutdown.load(Ordering::Acquire) {
                    w_wake.needs_work.swap(false, Ordering::SeqCst);
                    {
                        let mut queue = w_incoming.lock().unwrap_or_else(|e| e.into_inner());
                        while let Some(entry) = queue.pop_front() {
                            active.push(entry);
                        }
                    }
                    let mut any_work = false;
                    active.retain_mut(|entry| {
                        if entry.ring.closed.load(Ordering::Acquire) {
                            return false;
                        }
                        if entry.decoder.pump(&entry.ring, DECODE_CHUNK_FRAMES * 2) {
                            any_work = true;
                        }
                        !entry.ring.closed.load(Ordering::Acquire)
                    });
                    if !any_work
                        && !w_shutdown.load(Ordering::Acquire)
                        && !w_wake.needs_work.load(Ordering::SeqCst)
                    {
                        if active.is_empty() {
                            std::thread::park();
                        } else {
                            std::thread::park_timeout(Duration::from_millis(50));
                        }
                    }
                }
            })?;
        // Ensure `wake.thread` is published before returning so the very first wakeup never misses.
        let _ = wake.thread.set(thread.thread().clone());
        Ok(Self {
            wake,
            incoming,
            shutdown,
            thread: Some(thread),
        })
    }

    pub(crate) fn register(
        &self,
        ring: Arc<CompressedRing>,
        decoder: CompressedDecoderState,
    ) -> Arc<DecodeWake> {
        self.incoming
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(WorkerEntry { ring, decoder });
        self.wake.wake();
        self.wake.clone()
    }
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.wake.wake();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Consumer-side handle owned by a playing voice's [`super::StreamState`].
pub(crate) struct CompressedStream {
    ring: Arc<CompressedRing>,
    /// Present when running deterministically without a background [`DecodeWorker`].
    inline_decoder: Option<Box<CompressedDecoderState>>,
    /// Present when backed by [`DecodeWorker`] for live real-time audio.
    wake: Option<Arc<DecodeWake>>,
    local_gen: u64,
    cached_write: u64,
    initial_origin: usize,
    fresh_prefilled: bool,
}

impl std::fmt::Debug for CompressedStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompressedStream")
            .field("channels", &self.ring.channels)
            .field("clip_frames", &self.ring.clip_frames)
            .field("inline", &self.inline_decoder.is_some())
            .finish()
    }
}

impl CompressedStream {
    /// Creates a compressed stream with an inline synchronous decoder (deterministic virtual/test
    /// mode) and pre-fills the initial frames.
    pub(crate) fn new_inline(
        source: &dyn CompressedClipSource,
        channels: usize,
        clip_frames: usize,
        origin: usize,
        looping: bool,
    ) -> Result<Self> {
        let decoder = source.open_decoder()?;
        let ring = Arc::new(CompressedRing::new(channels, clip_frames, origin, looping));
        let mut state = Box::new(CompressedDecoderState::new(
            decoder,
            channels,
            clip_frames,
            origin,
        ));
        state.pump(&ring, PREFILL_FRAMES);
        let cached_write = ring.write_pos.load(Ordering::Acquire);
        Ok(Self {
            ring,
            inline_decoder: Some(state),
            wake: None,
            local_gen: 0,
            cached_write,
            initial_origin: origin.min(clip_frames),
            fresh_prefilled: true,
        })
    }

    /// Opens a decoder and pre-fills [`PREFILL_FRAMES`] on the calling thread *before* acquiring
    /// the [`DecodeWorker`] lock so blocking disk I/O never stalls other audio control calls.
    pub(crate) fn prepare_for_worker(
        source: &dyn CompressedClipSource,
        channels: usize,
        clip_frames: usize,
        origin: usize,
        looping: bool,
    ) -> Result<(Arc<CompressedRing>, CompressedDecoderState)> {
        let decoder = source.open_decoder()?;
        let ring = Arc::new(CompressedRing::new(channels, clip_frames, origin, looping));
        let mut state = CompressedDecoderState::new(decoder, channels, clip_frames, origin);
        state.pump(&ring, PREFILL_FRAMES);
        Ok((ring, state))
    }

    /// Registers a pre-filled ring and decoder state with `worker` so the real-time audio thread
    /// performs zero allocations, zero locks, and zero decoding.
    pub(crate) fn from_prepared_worker(
        ring: Arc<CompressedRing>,
        state: CompressedDecoderState,
        origin: usize,
        worker: &DecodeWorker,
    ) -> Self {
        let cached_write = ring.write_pos.load(Ordering::Acquire);
        let initial_origin = origin.min(ring.clip_frames);
        let wake = worker.register(ring.clone(), state);
        Self {
            ring,
            inline_decoder: None,
            wake: Some(wake),
            local_gen: 0,
            cached_write,
            initial_origin,
            fresh_prefilled: true,
        }
    }

    /// Creates a compressed stream pre-filled on the calling thread and registered with `worker`
    /// so the real-time audio thread performs zero allocations, zero locks, and zero decoding.
    #[cfg(test)]
    pub(crate) fn new_async(
        source: &dyn CompressedClipSource,
        channels: usize,
        clip_frames: usize,
        origin: usize,
        looping: bool,
        worker: &DecodeWorker,
    ) -> Result<Self> {
        let (ring, state) =
            Self::prepare_for_worker(source, channels, clip_frames, origin, looping)?;
        Ok(Self::from_prepared_worker(ring, state, origin, worker))
    }

    #[inline]
    pub(crate) fn is_inline(&self) -> bool {
        self.inline_decoder.is_some()
    }

    /// Transfers an inline decoder to `worker` (e.g. when a hardware device opens after playback
    /// started on a virtual clock).
    pub(crate) fn attach_worker(&mut self, worker: &DecodeWorker) {
        if let Some(decoder) = self.inline_decoder.take() {
            let wake = worker.register(self.ring.clone(), *decoder);
            self.wake = Some(wake);
        }
    }

    /// Marks the stream closed so any background worker stops decoding and reaps the entry
    /// promptly. Wait-free and zero-allocation (safe on RT).
    #[inline]
    pub(crate) fn mark_closed(&self) {
        self.ring.closed.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake.wake();
        }
    }

    /// Requests a wait-free, zero-allocation seek to `origin`.
    #[inline]
    pub(crate) fn seek_to(&mut self, origin: usize) {
        let target = origin.min(self.ring.clip_frames);
        if self.fresh_prefilled && target == self.initial_origin {
            self.fresh_prefilled = false;
            return;
        }
        self.fresh_prefilled = false;
        let next_gen = self.local_gen.wrapping_add(1);
        self.local_gen = next_gen;
        self.cached_write = 0;
        self.ring.seek_target.store(target, Ordering::Relaxed);
        self.ring.seek_gen.store(next_gen, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake.wake();
        }
    }

    /// Waits deterministically (off the RT thread) for `DecodeWorker` to satisfy `ready`, using a
    /// brief yield spin followed by short sleeps so slow disk reads or ADPCM/VBR seeks complete
    /// reliably during offline `AudioRenderer` capture or virtual-clock fallback.
    fn wait_for_worker_non_rt(
        &self,
        deadline: std::time::Instant,
        mut ready: impl FnMut(&CompressedRing) -> bool,
    ) {
        const SPIN_ITERS: usize = 256;
        for _ in 0..SPIN_ITERS {
            if ready(&self.ring) {
                return;
            }
            if let Some(wake) = &self.wake {
                wake.wake();
            }
            std::thread::yield_now();
        }
        while !ready(&self.ring) && std::time::Instant::now() < deadline {
            if let Some(wake) = &self.wake {
                wake.wake();
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Ensures frame `upto` is ready if possible.
    ///
    /// - When `rt_nonblocking` is `true`: strictly lock-free and wait-free; wakes the worker if
    ///   fill drops below [`WAKE_LOW_WATER_FRAMES`] (and not at non-looping EOF) or a seek is in
    ///   flight, never decodes inline.
    /// - When `rt_nonblocking` is `false`: decodes inline (or waits for the worker) so virtual
    ///   clocks, offline `AudioRenderer` captures, and tests are 100% deterministic.
    #[inline]
    pub(crate) fn ensure(&mut self, upto: u64, looping: bool, rt_nonblocking: bool) {
        self.fresh_prefilled = false;
        if self.ring.looping.load(Ordering::Relaxed) != looping {
            self.ring.looping.store(looping, Ordering::Release);
            if let Some(wake) = &self.wake {
                wake.wake();
            }
        }
        if let Some(decoder) = &mut self.inline_decoder {
            if !rt_nonblocking {
                while self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
                    if !decoder.pump(&self.ring, PREFILL_FRAMES) {
                        break;
                    }
                }
                self.cached_write = self.ring.write_pos.load(Ordering::Acquire);
                let min_read = upto.saturating_sub((COMPRESSED_RING_FRAMES - 1) as u64);
                while self.cached_write <= upto {
                    let read = self.ring.read_pos.load(Ordering::Relaxed);
                    if upto >= read.saturating_add(COMPRESSED_RING_FRAMES as u64)
                        && self.cached_write > read
                    {
                        let target_read = self.cached_write.min(min_read);
                        if target_read > read {
                            self.ring.read_pos.store(target_read, Ordering::Release);
                        }
                    }
                    let before = self.cached_write;
                    if !decoder.pump(&self.ring, DECODE_CHUNK_FRAMES) {
                        break;
                    }
                    self.cached_write = self.ring.write_pos.load(Ordering::Acquire);
                    if self.cached_write == before {
                        break;
                    }
                }
            }
            return;
        }
        // Async worker mode.
        let ack = self.ring.ack_gen.load(Ordering::Acquire);
        if ack != self.local_gen {
            if let Some(wake) = &self.wake {
                wake.wake();
            }
            if rt_nonblocking {
                return;
            }
            let local_gen = self.local_gen;
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            self.wait_for_worker_non_rt(deadline, |ring| {
                ring.ack_gen.load(Ordering::Acquire) == local_gen
                    || ring.closed.load(Ordering::Acquire)
            });
            if self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
                self.cached_write = 0;
                return;
            }
        }
        let mut write = self.ring.write_pos.load(Ordering::Acquire);
        self.cached_write = write;
        if !rt_nonblocking && write <= upto {
            // Advance `read_pos` whenever `upto` is at or beyond `read_pos + COMPRESSED_RING_FRAMES`
            // (e.g. after an RT underrun before offline capture or virtual fallback) so the worker
            // is never blocked on a full SPSC ring while this consumer waits for `write_pos > upto`.
            let min_read = upto.saturating_sub((COMPRESSED_RING_FRAMES - 1) as u64);
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while write <= upto {
                if (!looping && self.ring.at_eof.load(Ordering::Acquire))
                    || self.ring.closed.load(Ordering::Acquire)
                    || std::time::Instant::now() >= deadline
                {
                    break;
                }
                let mut read = self.ring.read_pos.load(Ordering::Relaxed);
                if upto >= read.saturating_add(COMPRESSED_RING_FRAMES as u64) && write > read {
                    let target_read = write.min(min_read);
                    if target_read > read {
                        self.ring.read_pos.store(target_read, Ordering::Release);
                        read = target_read;
                        if let Some(wake) = &self.wake {
                            wake.wake();
                        }
                    }
                }
                let ring_full_limit = read.saturating_add(COMPRESSED_RING_FRAMES as u64);
                let prev_write = write;
                self.wait_for_worker_non_rt(deadline, |ring| {
                    let w = ring.write_pos.load(Ordering::Acquire);
                    w > upto
                        || (w > prev_write && w >= ring_full_limit)
                        || (!looping && ring.at_eof.load(Ordering::Acquire))
                        || ring.closed.load(Ordering::Acquire)
                });
                write = self.ring.write_pos.load(Ordering::Acquire);
                if write == prev_write
                    && (upto < read.saturating_add(COMPRESSED_RING_FRAMES as u64) || write <= read)
                {
                    break;
                }
            }
            self.cached_write = write;
            return;
        }
        let read = self.ring.read_pos.load(Ordering::Relaxed);
        let buffered = write.saturating_sub(read) as usize;
        // Suppress low-water wakes once a non-looping clip has finished decoding to EOF so the
        // last ~170ms (or short clips) never spam wake/unpark syscalls from the RT audio thread.
        if buffered < WAKE_LOW_WATER_FRAMES
            && (looping || !self.ring.at_eof.load(Ordering::Acquire))
            && let Some(wake) = &self.wake
        {
            wake.wake();
        }
    }

    #[inline]
    pub(crate) fn frames(&self, i: u64, channels: usize) -> [f32; super::MAX_INPUT_CHANNELS] {
        let mut out = [0.0; super::MAX_INPUT_CHANNELS];
        if self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
            return out;
        }
        let read = self.ring.read_pos.load(Ordering::Relaxed);
        if i >= read && i < self.cached_write {
            let count = channels.min(super::MAX_INPUT_CHANNELS);
            self.ring.read_frame_slice(i, &mut out[..count]);
        }
        out
    }

    #[inline]
    pub(crate) fn ready_window(&self) -> Option<(&CompressedRing, u64, u64)> {
        if self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
            return None;
        }
        let read = self.ring.read_pos.load(Ordering::Relaxed);
        Some((&self.ring, read, self.cached_write))
    }

    #[inline]
    pub(crate) fn frame(&self, i: u64) -> (f32, f32) {
        if self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
            return (0.0, 0.0);
        }
        let read = self.ring.read_pos.load(Ordering::Relaxed);
        if i >= read && i < self.cached_write {
            self.ring.read_stereo(i)
        } else {
            (0.0, 0.0)
        }
    }

    #[inline]
    pub(crate) fn trim(&mut self, position: f64) {
        if self.ring.ack_gen.load(Ordering::Acquire) != self.local_gen {
            return;
        }
        let keep_from = position.floor().max(0.0) as u64;
        let clamped = keep_from.min(self.cached_write);
        let prev = self.ring.read_pos.load(Ordering::Relaxed);
        if clamped > prev {
            self.ring.read_pos.store(clamped, Ordering::Release);
            let buffered = self.cached_write.saturating_sub(clamped) as usize;
            if buffered < WAKE_LOW_WATER_FRAMES
                && (self.ring.looping.load(Ordering::Relaxed)
                    || !self.ring.at_eof.load(Ordering::Acquire))
                && let Some(wake) = &self.wake
            {
                wake.wake();
            }
        }
    }
}

impl Drop for CompressedStream {
    fn drop(&mut self) {
        self.mark_closed();
    }
}
