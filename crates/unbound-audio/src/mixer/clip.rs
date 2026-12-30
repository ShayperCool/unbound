use super::*;

pub const STREAM_CHUNK: usize = 4096;
/// Pre-allocated power-of-two ring capacity (in frames) for streamed clips so steady-state
/// playback performs zero reallocations and zero `Vec::drain` shifts on the audio thread.
pub(crate) const STREAM_RING_FRAMES: usize = STREAM_CHUNK * 4;

/// A streamed clip's data from the native side (a video's audio track): fills interleaved frames
/// in place of the managed PCM reader.
#[derive(Clone)]
pub struct StreamProvider(pub std::sync::Arc<dyn Fn(&mut [f32]) + Send + Sync>);

impl std::fmt::Debug for StreamProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamProvider")
    }
}

/// Decoded (or user-made) audio data.
#[derive(Debug, Clone, Default)]
pub struct Clip {
    pub channels: usize,
    pub rate: u32,
    pub frames: usize,
    /// Interleaved; empty for a streamed clip, whose data comes from its PCM reader.
    pub samples: Vec<f32>,
    pub stream: bool,
    /// A streamed clip's native source of data, read instead of its PCM reader.
    pub provider: Option<StreamProvider>,
    /// Whether the clip's `AudioImporter` marked it as ambisonic (`AudioClip.ambisonic`).
    pub ambisonic: bool,
    /// Compressed asset not decompressed on load: negative source pitch plays forward at +1x.
    pub disallows_negative_pitch: bool,
}

impl Clip {
    pub fn new(channels: usize, rate: u32, samples: Vec<f32>) -> Self {
        let channels = channels.max(1);
        Self {
            frames: samples.len() / channels,
            channels,
            rate,
            samples,
            stream: false,
            provider: None,
            ambisonic: false,
            disallows_negative_pitch: false,
        }
    }

    /// Metadata-only clip shell holding 0 bytes of decoded PCM until hydrated on demand.
    pub fn unloaded(channels: usize, rate: u32, frames: usize) -> Self {
        Self {
            frames,
            channels: channels.max(1),
            rate,
            samples: Vec::new(),
            stream: false,
            provider: None,
            ambisonic: false,
            disallows_negative_pitch: false,
        }
    }

    /// The requested input lanes of frame `i`; mono feeds both stereo inputs.
    pub(super) fn frame<const CHANNELS: usize>(
        &self,
        i: usize,
        pcm16: Option<&[i16]>,
    ) -> [f32; CHANNELS] {
        let base = i * self.channels;
        let mut frame = [0.0; CHANNELS];
        if let Some(samples) = pcm16.and_then(|s| s.get(base..base + self.channels)) {
            if self.channels == 1 {
                frame.fill(samples[0] as f32 * PCM16_INV_SCALE);
            } else {
                for (out, &sample) in frame.iter_mut().zip(samples) {
                    *out = sample as f32 * PCM16_INV_SCALE;
                }
            }
        } else if let Some(samples) = self.samples.get(base..base + self.channels) {
            if self.channels == 1 {
                frame.fill(samples[0]);
            } else {
                for (out, sample) in frame.iter_mut().zip(samples) {
                    *out = *sample;
                }
            }
        }
        frame
    }
}

/// Exact inverse of `32768.0` (a power of two, so `i16 as f32 * PCM16_INV_SCALE` is bit-identical
/// to `i16 as f32 / 32768.0` for all 65,536 `i16` values).
pub(super) const PCM16_INV_SCALE: f32 = 1.0 / 32768.0;

#[inline]
pub(super) fn f32_to_exact_pcm16(sample: f32) -> Option<i16> {
    if !sample.is_finite() {
        return None;
    }
    let scaled = sample * 32768.0;
    if scaled < i16::MIN as f32 || scaled > i16::MAX as f32 {
        return None;
    }
    let q = scaled.round() as i16;
    if ((q as f32) * PCM16_INV_SCALE).to_bits() == sample.to_bits() {
        Some(q)
    } else {
        None
    }
}

/// Prepared PCM storage for a clip, compacted outside the mixer lock so audio rendering is
/// never stalled by scanning, allocation, or deallocation.
pub enum PreparedClipPcm {
    Empty,
    F32(Vec<f32>),
    I16(Vec<i16>),
}

/// Validates and compacts `samples` into bit-exact 16-bit PCM iff every sample round-trips
/// bit-identically through `i16`. Probes all samples before allocating `Vec<i16>` so non-16-bit
/// clips never allocate a transient buffer.
pub fn prepare_clip_pcm(samples: Vec<f32>) -> PreparedClipPcm {
    if samples.is_empty() {
        return PreparedClipPcm::Empty;
    }
    if samples.iter().all(|&s| f32_to_exact_pcm16(s).is_some()) {
        let mut compact = Vec::with_capacity(samples.len());
        for &s in &samples {
            compact.push(f32_to_exact_pcm16(s).unwrap());
        }
        PreparedClipPcm::I16(compact)
    } else {
        PreparedClipPcm::F32(samples)
    }
}

/// Compacts finite normalized `[-1.0, 1.0]` asset PCM samples into 16-bit PCM (50% RAM reduction
/// vs `Vec<f32>`, matching Unity/FMOD PCM16 ~96 dB SNR and bit-exact for all 65,536 `i16` values).
/// Clips with HDR headroom (`abs > 1.0`) or non-finite samples stay in exact `F32`.
pub fn prepare_clip_pcm_compact(samples: Vec<f32>) -> PreparedClipPcm {
    if samples.is_empty() {
        return PreparedClipPcm::Empty;
    }
    if samples.iter().all(|&s| s.is_finite() && s.abs() <= 1.0) {
        let mut compact = Vec::with_capacity(samples.len());
        for &s in &samples {
            let q = (s * 32768.0)
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            compact.push(q);
        }
        PreparedClipPcm::I16(compact)
    } else {
        PreparedClipPcm::F32(samples)
    }
}

/// Payload freed by [`ClipStore::unload_clip_samples_unchecked`] / [`Mixer::unload_clip_samples`]
/// so callers can drop it outside mixer and clip-store locks.
pub enum UnloadedClipData {
    Pcm(PreparedClipPcm),
    Compressed(Arc<dyn CompressedClipSource>),
}

/// A streamed clip's data read ahead from its PCM reader into a power-of-two ring buffer, or from
/// a native [`CompressedStream`] for `CompressedInMemory` / `Streaming` asset clips.
/// The voice's position counts frames played since `origin`, the clip frame it started (or was
/// sought) at. Steady-state playback performs zero shifts and zero reallocations on the audio
/// thread.
#[derive(Debug, Default)]
pub(crate) struct StreamState {
    /// Interleaved ring storage of `capacity_frames * channels` samples (callback/provider streams).
    pub(super) buffer: Vec<f32>,
    /// Reusable single-chunk scratch used only when a read wraps across the physical end of
    /// `buffer` so `PCM_READ` / `StreamProvider` always receive a contiguous slice.
    chunk_scratch: Vec<f32>,
    /// Ring capacity in frames (0 until initialized, otherwise a power of two).
    capacity_frames: usize,
    /// Channel stride of `buffer`.
    channels: usize,
    /// Ring frame index corresponding to logical frame `base`.
    read_frame: usize,
    /// Number of valid buffered frames starting at `base`.
    len_frames: usize,
    pub(super) base: u64,
    /// The clip frame the next read starts at.
    pub(super) cursor: usize,
    pub(super) origin: usize,
    /// Set when a compressed voice reaches the end of its current loop iteration naturally
    /// (distinct from a scheduled `end_at` cutoff mid-loop).
    pub(super) completed_naturally: bool,
    /// Native compressed / file-streaming backend (None for callback/provider streams).
    compressed: Option<CompressedStream>,
}

impl StreamState {
    pub(super) fn at(origin: usize) -> Self {
        Self {
            cursor: origin,
            origin,
            ..Self::default()
        }
    }

    pub(crate) fn from_compressed(origin: usize, compressed: CompressedStream) -> Self {
        Self {
            cursor: origin,
            origin,
            compressed: Some(compressed),
            ..Self::default()
        }
    }

    #[inline]
    pub(crate) fn is_compressed(&self) -> bool {
        self.compressed.is_some()
    }

    #[inline]
    pub(crate) fn has_inline_compressed(&self) -> bool {
        self.compressed
            .as_ref()
            .is_some_and(CompressedStream::is_inline)
    }

    #[inline]
    pub(crate) fn mark_closed(&self) {
        if let Some(compressed) = &self.compressed {
            compressed.mark_closed();
        }
    }

    pub(crate) fn attach_worker(&mut self, worker: &DecodeWorker) {
        if let Some(compressed) = &mut self.compressed {
            compressed.attach_worker(worker);
        }
    }

    /// Pre-allocates a streamed clip's ring buffer on the calling thread so the audio thread
    /// performs zero allocations during `ensure()` and `trim()`.
    pub(crate) fn preallocated(origin: usize, channels: usize) -> Self {
        let mut state = Self::at(origin);
        let _ = state.prepare_ring(STREAM_RING_FRAMES, channels);
        state
    }

    /// Resets the ring cursor to a new clip `origin` in place, reusing the existing ring buffer
    /// without allocating or freeing on the real-time audio thread.
    pub(super) fn reset_to(&mut self, origin: usize) {
        self.read_frame = 0;
        self.len_frames = 0;
        self.base = 0;
        self.cursor = origin;
        self.origin = origin;
        self.completed_naturally = false;
        if let Some(compressed) = &mut self.compressed {
            compressed.seek_to(origin);
        }
    }

    /// Ensures the ring holds at least `min_frames` frames for `channels`, preserving any
    /// already-buffered frames. Used on the control thread (`prepare_capture_block`, command
    /// preparation) and as a fallback if a non-preallocated `StreamState` is used directly.
    pub(super) fn prepare_ring(
        &mut self,
        min_frames: usize,
        channels: usize,
    ) -> anyhow::Result<()> {
        let channels = channels.max(1);
        let needed_frames = min_frames.max(STREAM_RING_FRAMES).next_power_of_two();
        if self.capacity_frames >= needed_frames && self.channels == channels {
            return Ok(());
        }
        let samples = needed_frames
            .checked_mul(channels)
            .ok_or_else(|| anyhow::anyhow!("stream ring buffer size overflow"))?;
        let scratch_samples = STREAM_CHUNK
            .checked_mul(channels)
            .ok_or_else(|| anyhow::anyhow!("stream chunk scratch size overflow"))?;
        let mut new_buf = Vec::new();
        new_buf.try_reserve_exact(samples)?;
        new_buf.resize(samples, 0.0);
        if self.chunk_scratch.len() != scratch_samples {
            let mut scratch = Vec::new();
            scratch.try_reserve_exact(scratch_samples)?;
            scratch.resize(scratch_samples, 0.0);
            self.chunk_scratch = scratch;
        }
        if self.len_frames > 0 && self.capacity_frames > 0 && self.channels == channels {
            let mask = self.capacity_frames - 1;
            let first = (self.capacity_frames - self.read_frame).min(self.len_frames);
            let second = self.len_frames - first;
            new_buf[..first * channels].copy_from_slice(
                &self.buffer[self.read_frame * channels..(self.read_frame + first) * channels],
            );
            if second > 0 {
                let wrap_start = (self.read_frame + first) & mask;
                new_buf[first * channels..(first + second) * channels].copy_from_slice(
                    &self.buffer[wrap_start * channels..(wrap_start + second) * channels],
                );
            }
        } else {
            self.len_frames = 0;
        }
        self.buffer = new_buf;
        self.capacity_frames = needed_frames;
        self.channels = channels;
        self.read_frame = 0;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn ring_capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    #[cfg(test)]
    pub(crate) fn ring_read_frame(&self) -> usize {
        self.read_frame
    }

    #[cfg(test)]
    pub(crate) fn ring_len_frames(&self) -> usize {
        self.len_frames
    }
}

/// Thread-safe leaf storage for AudioClip metadata and PCM buffers, shared between the mixer and
/// control/microphone threads without contending on the mixer render lock or holding locks across
/// managed audio callbacks.
#[derive(Default)]
pub struct ClipStore {
    pub(crate) clips: HashMap<u64, Clip>,
    /// Compact 16-bit PCM storage for hydrated clips (`clip.samples` stays empty while resident
    /// here, halving RAM compared to `Vec<f32>`).
    pub(crate) clip_pcm16: HashMap<u64, Vec<i16>>,
    /// Compact compressed or disk-streaming sources for `CompressedInMemory` and `Streaming` clips
    /// (`clip.samples` and `clip_pcm16` stay empty while resident here, reducing RAM 5-20x+).
    pub(crate) clip_compressed: HashMap<u64, Arc<dyn CompressedClipSource>>,
    /// Backing asset GUID for project clips whose audio data can be loaded lazily
    /// and freed on `UnloadAudioData()` or stream completion.
    pub(crate) clip_backings: HashMap<u64, String>,
    /// Number of stored clips with more than 2 channels (lets `update_source` skip clip-store
    /// scans when every loaded clip is mono or stereo).
    pub(crate) multichannel_clips: usize,
}

type DisplacedClip = (
    Option<Clip>,
    Option<Vec<i16>>,
    Option<Arc<dyn CompressedClipSource>>,
);

impl ClipStore {
    #[inline]
    fn insert_clip_tracked(&mut self, handle: u64, clip: Clip) -> Option<Clip> {
        let new_multi = clip.channels > 2;
        let old_clip = self.clips.insert(handle, clip);
        let old_multi = old_clip.as_ref().is_some_and(|c| c.channels > 2);
        if new_multi && !old_multi {
            self.multichannel_clips += 1;
        } else if !new_multi && old_multi {
            self.multichannel_clips = self.multichannel_clips.saturating_sub(1);
        }
        old_clip
    }

    pub fn add_clip(&mut self, handle: u64, clip: Clip) {
        let _ = self.add_clip_replacing(handle, clip);
    }

    /// Inserts `clip` and returns any displaced clip/PCM so callers can deallocate outside locks.
    pub(crate) fn add_clip_replacing(&mut self, handle: u64, clip: Clip) -> DisplacedClip {
        self.clip_backings.remove(&handle);
        let old_pcm16 = self.clip_pcm16.remove(&handle);
        let old_compressed = self.clip_compressed.remove(&handle);
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16, old_compressed)
    }

    pub fn add_clip_pcm(&mut self, handle: u64, clip: Clip, pcm: PreparedClipPcm) {
        let _ = self.add_clip_pcm_replacing(handle, clip, pcm);
    }

    pub(crate) fn add_clip_pcm_replacing(
        &mut self,
        handle: u64,
        mut clip: Clip,
        pcm: PreparedClipPcm,
    ) -> DisplacedClip {
        self.clip_backings.remove(&handle);
        let old_compressed = self.clip_compressed.remove(&handle);
        let old_pcm16 = match pcm {
            PreparedClipPcm::Empty => {
                clip.samples = Vec::new();
                self.clip_pcm16.remove(&handle)
            }
            PreparedClipPcm::F32(samples) => {
                clip.frames = samples.len() / clip.channels.max(1);
                clip.samples = samples;
                self.clip_pcm16.remove(&handle)
            }
            PreparedClipPcm::I16(samples) => {
                clip.frames = samples.len() / clip.channels.max(1);
                clip.samples = Vec::new();
                self.clip_pcm16.insert(handle, samples)
            }
        };
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16, old_compressed)
    }

    pub fn add_clip_compressed(
        &mut self,
        handle: u64,
        clip: Clip,
        source: Arc<dyn CompressedClipSource>,
    ) {
        let _ = self.add_clip_compressed_replacing(handle, clip, source);
    }

    pub(crate) fn add_clip_compressed_replacing(
        &mut self,
        handle: u64,
        mut clip: Clip,
        source: Arc<dyn CompressedClipSource>,
    ) -> DisplacedClip {
        self.clip_backings.remove(&handle);
        clip.samples = Vec::new();
        let old_pcm16 = self.clip_pcm16.remove(&handle);
        let old_compressed = self.clip_compressed.insert(handle, source);
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16, old_compressed)
    }

    pub fn add_backed_clip(&mut self, handle: u64, clip: Clip, backing: String) {
        let _ = self.add_backed_clip_replacing(handle, clip, backing);
    }

    pub(crate) fn add_backed_clip_replacing(
        &mut self,
        handle: u64,
        clip: Clip,
        backing: String,
    ) -> DisplacedClip {
        let old_pcm16 = self.clip_pcm16.remove(&handle);
        let old_compressed = self.clip_compressed.remove(&handle);
        self.clip_backings.insert(handle, backing);
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16, old_compressed)
    }

    pub fn set_clip_provider(&mut self, handle: u64, provider: StreamProvider) -> bool {
        match self.clips.get_mut(&handle) {
            Some(clip) if clip.stream => {
                clip.provider = Some(provider);
                true
            }
            _ => false,
        }
    }

    pub fn clip_memory(&self) -> (usize, usize) {
        let f32_bytes: usize = self
            .clips
            .values()
            .map(|c| c.samples.len() * std::mem::size_of::<f32>())
            .sum();
        let i16_bytes: usize = self
            .clip_pcm16
            .values()
            .map(|s| s.len() * std::mem::size_of::<i16>())
            .sum();
        let compressed_bytes: usize = self
            .clip_compressed
            .values()
            .map(|s| s.resident_bytes())
            .sum();
        (self.clips.len(), f32_bytes + i16_bytes + compressed_bytes)
    }

    pub fn clip(&self, handle: u64) -> Option<&Clip> {
        self.clips.get(&handle)
    }

    pub fn clip_mut(&mut self, handle: u64) -> Option<&mut Clip> {
        self.clips.get_mut(&handle)
    }

    pub fn release_clip(&mut self, handle: u64) {
        let _ = self.release_clip_returning(handle);
    }

    pub(crate) fn release_clip_returning(
        &mut self,
        handle: u64,
    ) -> (
        Option<Clip>,
        Option<Vec<i16>>,
        Option<Arc<dyn CompressedClipSource>>,
        Option<String>,
    ) {
        let backing = self.clip_backings.remove(&handle);
        let pcm16 = self.clip_pcm16.remove(&handle);
        let compressed = self.clip_compressed.remove(&handle);
        let clip = self.clips.remove(&handle);
        if clip.as_ref().is_some_and(|c| c.channels > 2) {
            self.multichannel_clips = self.multichannel_clips.saturating_sub(1);
        }
        (clip, pcm16, compressed, backing)
    }

    pub fn clip_backing_if_unloaded(&self, handle: u64) -> Option<String> {
        let clip = self.clips.get(&handle)?;
        let has_pcm16 = self.clip_pcm16.get(&handle).is_some_and(|s| !s.is_empty());
        let has_compressed = self.clip_compressed.contains_key(&handle);
        if clip.stream
            || !clip.samples.is_empty()
            || has_pcm16
            || has_compressed
            || clip.frames == 0
        {
            return None;
        }
        self.clip_backings.get(&handle).cloned()
    }

    pub fn set_clip_pcm(
        &mut self,
        handle: u64,
        pcm: PreparedClipPcm,
    ) -> (bool, Option<PreparedClipPcm>) {
        let Some(clip) = self.clips.get_mut(&handle) else {
            return (false, Some(pcm));
        };
        let has_pcm16 = self.clip_pcm16.get(&handle).is_some_and(|s| !s.is_empty());
        if !clip.samples.is_empty() || has_pcm16 || self.clip_compressed.contains_key(&handle) {
            return (true, Some(pcm));
        }
        let channels = clip.channels.max(1);
        match pcm {
            PreparedClipPcm::Empty => {
                clip.frames = 0;
                clip.samples = Vec::new();
                self.clip_pcm16.remove(&handle);
            }
            PreparedClipPcm::F32(samples) => {
                clip.frames = samples.len() / channels;
                self.clip_pcm16.remove(&handle);
                clip.samples = samples;
            }
            PreparedClipPcm::I16(samples) => {
                clip.frames = samples.len() / channels;
                clip.samples = Vec::new();
                self.clip_pcm16.insert(handle, samples);
            }
        }
        (true, None)
    }

    pub fn set_clip_compressed(
        &mut self,
        handle: u64,
        source: Arc<dyn CompressedClipSource>,
    ) -> (bool, Option<Arc<dyn CompressedClipSource>>) {
        let Some(clip) = self.clips.get_mut(&handle) else {
            return (false, Some(source));
        };
        let has_pcm16 = self.clip_pcm16.get(&handle).is_some_and(|s| !s.is_empty());
        if !clip.samples.is_empty() || has_pcm16 || self.clip_compressed.contains_key(&handle) {
            return (true, Some(source));
        }
        clip.samples = Vec::new();
        self.clip_compressed.insert(handle, source);
        (true, None)
    }

    pub fn is_clip_compressed(&self, handle: u64) -> bool {
        self.clip_compressed.contains_key(&handle)
    }

    /// Replaces a compressed clip backing with full resident PCM (used when a long
    /// `DecompressOnLoad` clip started fast compressed playback and managed code subsequently
    /// invokes `GetData`/`SetData`). Returns `(installed_or_resident, displaced)` so displaced
    /// buffers are dropped outside the `ClipStore` write lock.
    pub fn replace_clip_compressed_with_pcm(
        &mut self,
        handle: u64,
        pcm: PreparedClipPcm,
    ) -> (bool, Option<UnloadedClipData>) {
        let Some(clip) = self.clips.get_mut(&handle) else {
            return (false, Some(UnloadedClipData::Pcm(pcm)));
        };
        let has_pcm16 = self.clip_pcm16.get(&handle).is_some_and(|s| !s.is_empty());
        if !clip.samples.is_empty() || has_pcm16 {
            return (true, Some(UnloadedClipData::Pcm(pcm)));
        }
        let displaced = self
            .clip_compressed
            .remove(&handle)
            .map(UnloadedClipData::Compressed);
        let channels = clip.channels.max(1);
        match pcm {
            PreparedClipPcm::Empty => {
                clip.frames = 0;
                clip.samples = Vec::new();
                self.clip_pcm16.remove(&handle);
            }
            PreparedClipPcm::F32(samples) => {
                clip.frames = samples.len() / channels;
                self.clip_pcm16.remove(&handle);
                clip.samples = samples;
            }
            PreparedClipPcm::I16(samples) => {
                clip.frames = samples.len() / channels;
                clip.samples = Vec::new();
                self.clip_pcm16.insert(handle, samples);
            }
        }
        (true, displaced)
    }

    pub fn unload_clip_samples_unchecked(
        &mut self,
        handle: u64,
    ) -> (bool, Option<UnloadedClipData>) {
        if !self.clip_backings.contains_key(&handle) {
            return (false, None);
        }
        let Some(clip) = self.clips.get_mut(&handle) else {
            return (false, None);
        };
        if !clip.samples.is_empty() {
            let old = std::mem::take(&mut clip.samples);
            return (true, Some(UnloadedClipData::Pcm(PreparedClipPcm::F32(old))));
        }
        if let Some(old) = self.clip_pcm16.remove(&handle) {
            return (true, Some(UnloadedClipData::Pcm(PreparedClipPcm::I16(old))));
        }
        if let Some(old) = self.clip_compressed.remove(&handle) {
            return (true, Some(UnloadedClipData::Compressed(old)));
        }
        (true, None)
    }

    /// Clones a compressed/streaming clip's source and dimensions so `GetData` can decode
    /// outside the `ClipStore` read lock without blocking clip writes or RT audio callbacks.
    pub(crate) fn compressed_read_info(
        &self,
        handle: u64,
    ) -> Option<(Arc<dyn CompressedClipSource>, usize, usize)> {
        let clip = self.clips.get(&handle)?;
        if clip.stream {
            return None;
        }
        let source = self.clip_compressed.get(&handle)?.clone();
        Some((source, clip.frames, clip.channels))
    }

    /// Read-only `GetData` for in-memory PCM (`f32`/`i16`) under a shared read lock.
    /// Callers should check [`Self::compressed_read_info`] first and decode compressed clips
    /// outside the lock via [`decode_compressed_clip_data`].
    pub fn clip_data_read(&self, handle: u64, offset: usize, data: &mut [f32]) -> bool {
        let Some(clip) = self.clips.get(&handle) else {
            return false;
        };
        if clip.stream {
            return false;
        }
        if let Some(pcm16) = self.clip_pcm16.get(&handle) {
            let total = pcm16.len();
            if total == 0 {
                return false;
            }
            let start = (offset % clip.frames.max(1)) * clip.channels;
            for (i, value) in data.iter_mut().enumerate() {
                let at = (start + i) % total;
                *value = (pcm16[at] as f32) * PCM16_INV_SCALE;
            }
            return true;
        }
        if let Some(source) = self.clip_compressed.get(&handle) {
            return decode_compressed_clip_data(
                source.as_ref(),
                clip.frames,
                clip.channels,
                offset,
                data,
            );
        }
        let total = clip.samples.len();
        if total == 0 {
            return false;
        }
        let start = (offset % clip.frames.max(1)) * clip.channels;
        for (i, value) in data.iter_mut().enumerate() {
            let at = (start + i) % total;
            *value = clip.samples[at];
        }
        true
    }

    /// Mutable `SetData` under an exclusive write lock.
    pub fn clip_data_write(&mut self, handle: u64, offset: usize, data: &[f32]) -> bool {
        let Some(clip) = self.clips.get_mut(&handle) else {
            return false;
        };
        if clip.stream || self.clip_compressed.contains_key(&handle) {
            return false;
        }
        if let Some(pcm16) = self.clip_pcm16.get_mut(&handle) {
            let total = pcm16.len();
            if total == 0 {
                return false;
            }
            let start = (offset % clip.frames.max(1)) * clip.channels;
            if data.iter().all(|&v| f32_to_exact_pcm16(v).is_some()) {
                for (i, &value) in data.iter().enumerate() {
                    let at = (start + i) % total;
                    pcm16[at] = f32_to_exact_pcm16(value).unwrap();
                }
                return true;
            }
            let promoted: Vec<f32> = pcm16
                .iter()
                .map(|&s| (s as f32) * PCM16_INV_SCALE)
                .collect();
            self.clip_pcm16.remove(&handle);
            clip.samples = promoted;
        }
        let total = clip.samples.len();
        if total == 0 {
            return false;
        }
        let start = (offset % clip.frames.max(1)) * clip.channels;
        for (i, &value) in data.iter().enumerate() {
            let at = (start + i) % total;
            clip.samples[at] = value;
        }
        true
    }
}

impl StreamState {
    /// Reads ahead into the pre-allocated ring buffer until cumulative frame `upto` is buffered.
    pub(super) fn ensure(
        &mut self,
        upto: u64,
        clip: &Clip,
        handle: u64,
        looping: bool,
        callback: Option<Callback>,
        rt_nonblocking: bool,
    ) {
        if let Some(compressed) = &mut self.compressed {
            compressed.ensure(upto, looping, rt_nonblocking);
            return;
        }
        let channels = clip.channels.max(1);
        if self.capacity_frames == 0 || self.channels != channels {
            let _ = self.prepare_ring(STREAM_RING_FRAMES, channels);
        }
        while self.base + self.len_frames as u64 <= upto {
            if self.cursor >= clip.frames {
                if looping {
                    self.cursor = 0;
                    if let Some(cb) = callback {
                        invoke_callback(
                            cb,
                            callback::PCM_SET_POSITION,
                            handle,
                            std::ptr::null_mut(),
                            0,
                            0,
                            0,
                        );
                    }
                } else {
                    if self.len_frames + STREAM_CHUNK > self.capacity_frames {
                        let _ = self.prepare_ring(self.len_frames + STREAM_CHUNK, channels);
                    }
                    let mask = self.capacity_frames - 1;
                    let write_frame = (self.read_frame + self.len_frames) & mask;
                    let first = (self.capacity_frames - write_frame).min(STREAM_CHUNK);
                    let second = STREAM_CHUNK - first;
                    self.buffer[write_frame * channels..(write_frame + first) * channels].fill(0.0);
                    if second > 0 {
                        self.buffer[..second * channels].fill(0.0);
                    }
                    self.len_frames += STREAM_CHUNK;
                    continue;
                }
            }
            let chunk = STREAM_CHUNK.min(clip.frames - self.cursor).max(1);
            if self.len_frames + chunk > self.capacity_frames {
                let _ = self.prepare_ring(self.len_frames + chunk, channels);
            }
            let mask = self.capacity_frames - 1;
            let write_frame = (self.read_frame + self.len_frames) & mask;
            let samples = chunk * channels;
            if write_frame + chunk <= self.capacity_frames {
                let dst =
                    &mut self.buffer[write_frame * channels..write_frame * channels + samples];
                dst.fill(0.0);
                if let Some(provider) = &clip.provider {
                    (provider.0)(dst);
                } else if let Some(cb) = callback {
                    invoke_callback(
                        cb,
                        callback::PCM_READ,
                        handle,
                        dst.as_mut_ptr(),
                        chunk as i32,
                        channels as i32,
                        self.cursor as i64,
                    );
                }
            } else {
                let dst = &mut self.chunk_scratch[..samples];
                dst.fill(0.0);
                if let Some(provider) = &clip.provider {
                    (provider.0)(dst);
                } else if let Some(cb) = callback {
                    invoke_callback(
                        cb,
                        callback::PCM_READ,
                        handle,
                        dst.as_mut_ptr(),
                        chunk as i32,
                        channels as i32,
                        self.cursor as i64,
                    );
                }
                let first = self.capacity_frames - write_frame;
                let second = chunk - first;
                self.buffer[write_frame * channels..self.capacity_frames * channels]
                    .copy_from_slice(&dst[..first * channels]);
                self.buffer[..second * channels].copy_from_slice(&dst[first * channels..samples]);
            }
            self.len_frames += chunk;
            self.cursor += chunk;
        }
    }

    /// The first `channels` (at most eight) samples of buffered frame `i`; zero outside it.
    pub(super) fn frames(&self, i: u64, channels: usize) -> [f32; MAX_INPUT_CHANNELS] {
        if let Some(compressed) = &self.compressed {
            return compressed.frames(i, channels);
        }
        let mut frame = [0.0; MAX_INPUT_CHANNELS];
        if self.capacity_frames == 0 {
            return frame;
        }
        if let Some(rel) = i.checked_sub(self.base) {
            let rel = rel as usize;
            if rel < self.len_frames {
                let slot = (self.read_frame + rel) & (self.capacity_frames - 1);
                let at = slot * self.channels;
                if let Some(samples) = self.buffer.get(at..at + channels) {
                    frame[..channels].copy_from_slice(samples);
                }
            }
        }
        frame
    }

    #[inline]
    pub(super) fn compressed_ready_window(
        &self,
    ) -> Option<(&compressed::CompressedRing, u64, u64)> {
        self.compressed.as_ref()?.ready_window()
    }

    #[inline]
    pub(super) fn callback_ready_window(
        &self,
    ) -> Option<(&[f32], usize, usize, u64, usize, usize)> {
        if self.compressed.is_some() || self.capacity_frames == 0 || self.channels == 0 {
            return None;
        }
        Some((
            &self.buffer,
            self.capacity_frames,
            self.channels,
            self.base,
            self.read_frame,
            self.len_frames,
        ))
    }

    pub(super) fn frame(&self, i: u64, channels: usize) -> (f32, f32) {
        if let Some(compressed) = &self.compressed {
            return compressed.frame(i);
        }
        if self.capacity_frames == 0 {
            return (0.0, 0.0);
        }
        let Some(rel) = i.checked_sub(self.base) else {
            return (0.0, 0.0);
        };
        let rel = rel as usize;
        if rel >= self.len_frames {
            return (0.0, 0.0);
        }
        let slot = (self.read_frame + rel) & (self.capacity_frames - 1);
        let at = slot * self.channels;
        match self.buffer.get(at..at + channels) {
            Some(s) if channels == 1 => (s[0], s[0]),
            Some(s) => (s[0], s[1]),
            None => (0.0, 0.0),
        }
    }

    /// O(1) ring read-cursor advance with zero memory shifts and zero reallocations.
    pub(super) fn trim(&mut self, position: f64, _channels: usize) {
        if let Some(compressed) = &mut self.compressed {
            compressed.trim(position);
            return;
        }
        let keep_from = position.floor().max(0.0) as u64;
        if keep_from > self.base {
            let drop = (keep_from - self.base) as usize;
            if drop >= self.len_frames {
                self.read_frame = 0;
                self.len_frames = 0;
            } else if self.capacity_frames > 0 {
                self.read_frame = (self.read_frame + drop) & (self.capacity_frames - 1);
                self.len_frames -= drop;
            }
            self.base += drop as u64;
        }
    }
}

/// Clones stream-clip metadata (zero heap allocations) so the [`ClipStore`] read lock can be
/// dropped before any `PCM_READ` / `PCM_SET_POSITION` callback runs.
pub(super) fn stream_clip_snapshot(clip: &Clip) -> Clip {
    Clip {
        channels: clip.channels,
        rate: clip.rate,
        frames: clip.frames,
        samples: Vec::new(),
        stream: clip.stream,
        ambisonic: clip.ambisonic,
        disallows_negative_pitch: clip.disallows_negative_pitch,
        provider: clip.provider.clone(),
    }
}

impl Mixer {
    pub(crate) fn clip_store(&self) -> Arc<RwLock<ClipStore>> {
        self.clip_store.clone()
    }

    pub fn add_clip(&mut self, handle: u64, clip: Clip) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip(handle, clip);
    }

    /// Registers an unbacked clip (such as an AssetBundle clip that must stay resident even after
    /// `AssetBundle.Unload(false)` closes the archive) with pre-compacted PCM.
    pub fn add_clip_pcm(&mut self, handle: u64, clip: Clip, pcm: PreparedClipPcm) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip_pcm(handle, clip, pcm);
    }

    /// Registers an unbacked compressed or disk-streaming clip source directly.
    pub fn add_clip_compressed(
        &mut self,
        handle: u64,
        clip: Clip,
        source: Arc<dyn CompressedClipSource>,
    ) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip_compressed(handle, clip, source);
    }

    /// Registers a clip backed by an imported asset key whose PCM can be hydrated on demand and
    /// released via [`Self::unload_clip_samples`].
    pub fn add_backed_clip(&mut self, handle: u64, clip: Clip, backing: String) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_backed_clip(handle, clip, backing);
    }

    /// Gives a streamed clip a native source of data; false for a missing or unstreamed clip.
    pub fn set_clip_provider(&mut self, handle: u64, provider: StreamProvider) -> bool {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_provider(handle, provider)
    }

    /// The clips held and the bytes of their samples (for the memory trace).
    pub fn clip_memory(&self) -> (usize, usize) {
        self.clip_store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clip_memory()
    }

    pub fn release_clip(&mut self, handle: u64) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .release_clip(handle);
    }

    /// True while any main or one-shot voice currently references `handle`.
    pub fn is_clip_in_use(&self, handle: u64) -> bool {
        self.sources.values().any(|s| {
            s.main.as_ref().is_some_and(|v| v.clip == handle)
                || s.one_shots.iter().any(|v| v.clip == handle)
        })
    }

    /// Returns the backing asset GUID when `handle` is an asset clip whose PCM samples
    /// are currently unloaded and non-empty in metadata.
    pub fn clip_backing_if_unloaded(&self, handle: u64) -> Option<String> {
        self.clip_store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clip_backing_if_unloaded(handle)
    }

    /// Installs pre-compacted PCM samples for a previously unloaded clip without overwriting
    /// samples that are already resident (preserving any `AudioClip.SetData` modifications).
    /// Returns `(installed_or_resident, displaced_pcm)` so any dropped buffer can be freed
    /// outside the mixer lock.
    pub fn set_clip_pcm(
        &mut self,
        handle: u64,
        pcm: PreparedClipPcm,
    ) -> (bool, Option<PreparedClipPcm>) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_pcm(handle, pcm)
    }

    /// Installs a compressed or file-streaming source for a previously unloaded backed clip.
    pub fn set_clip_compressed(
        &mut self,
        handle: u64,
        source: Arc<dyn CompressedClipSource>,
    ) -> (bool, Option<Arc<dyn CompressedClipSource>>) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_compressed(handle, source)
    }

    /// Convenience wrapper around [`Self::set_clip_pcm`] that prepares PCM and installs it.
    pub fn set_clip_samples(&mut self, handle: u64, samples: Vec<f32>) -> bool {
        self.set_clip_pcm(handle, prepare_clip_pcm(samples)).0
    }

    /// Releases the decoded PCM or compressed buffer of a backed clip when no active voice is
    /// playing it. Returns `(unloaded, freed)` so callers can drop it outside the mixer lock.
    pub fn unload_clip_samples(&mut self, handle: u64) -> (bool, Option<UnloadedClipData>) {
        if self.is_clip_in_use(handle) {
            return (false, None);
        }
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .unload_clip_samples_unchecked(handle)
    }

    /// Returns whether any active voice currently holds an inline compressed decoder.
    pub(crate) fn has_inline_compressed_voices(&self) -> bool {
        self.sources.values().any(|source| {
            source.main.iter().chain(&source.one_shots).any(|voice| {
                voice
                    .stream
                    .as_deref()
                    .is_some_and(StreamState::has_inline_compressed)
            })
        })
    }

    /// Moves any currently playing inline compressed voice decoders to `worker` (used before
    /// starting a live real-time hardware output device).
    pub(crate) fn attach_decode_worker(&mut self, worker: &DecodeWorker) {
        for source in self.sources.values_mut() {
            for voice in source.main.iter_mut().chain(&mut source.one_shots) {
                if let Some(stream) = &mut voice.stream {
                    stream.attach_worker(worker);
                }
            }
        }
    }

    /// `GetData`/`SetData`: `data.len()` samples from frame `offset` on, wrapping around the end
    /// of the clip. False for a missing or streamed clip.
    pub fn clip_data(&mut self, handle: u64, offset: usize, data: &mut [f32], write: bool) -> bool {
        if write {
            self.clip_store
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clip_data_write(handle, offset, data)
        } else {
            let compressed = {
                let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
                match store.compressed_read_info(handle) {
                    Some(info) => Some(info),
                    None => return store.clip_data_read(handle, offset, data),
                }
            };
            if let Some((source, frames, channels)) = compressed {
                decode_compressed_clip_data(source.as_ref(), frames, channels, offset, data)
            } else {
                false
            }
        }
    }
}

/// Decodes `GetData` samples from a compressed or disk-streaming clip outside any `ClipStore` lock.
pub(crate) fn decode_compressed_clip_data(
    source: &dyn CompressedClipSource,
    frames: usize,
    channels: usize,
    offset: usize,
    data: &mut [f32],
) -> bool {
    if frames == 0 {
        return false;
    }
    if data.is_empty() {
        return true;
    }
    let Ok(mut decoder) = source.open_decoder() else {
        return false;
    };
    let ch = channels.max(1);
    let mut frame = offset % frames;
    if frame > 0 && decoder.seek(frame).is_err() {
        return false;
    }
    let mut written = 0usize;
    let tmp_frames = data.len().div_ceil(ch).min(2048);
    let mut tmp = vec![0.0f32; tmp_frames * ch];
    while written < data.len() {
        let rem_frames = frames - frame;
        let want_frames = ((data.len() - written).div_ceil(ch))
            .min(2048)
            .min(rem_frames);
        if want_frames == 0 {
            frame = 0;
            if decoder.seek(0).is_err() {
                data[written..].fill(0.0);
                break;
            }
            continue;
        }
        let got = decoder.read_frames(&mut tmp[..want_frames * ch]);
        let usable = if got == 0 {
            tmp[..want_frames * ch].fill(0.0);
            want_frames
        } else {
            got.min(want_frames)
        };
        let copy = (usable * ch).min(data.len() - written);
        data[written..written + copy].copy_from_slice(&tmp[..copy]);
        written += copy;
        frame += usable;
        if frame >= frames && written < data.len() {
            frame = 0;
            if decoder.seek(0).is_err() {
                data[written..].fill(0.0);
                break;
            }
        }
    }
    true
}
