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

/// A streamed clip's data read ahead from its PCM reader into a power-of-two ring buffer.
/// The voice's position counts frames played since `origin`, the clip frame it started (or was
/// sought) at. Steady-state playback performs zero shifts and zero reallocations on the audio
/// thread.
#[derive(Debug, Default)]
pub(crate) struct StreamState {
    /// Interleaved ring storage of `capacity_frames * channels` samples.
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
}

impl StreamState {
    pub(super) fn at(origin: usize) -> Self {
        Self {
            cursor: origin,
            origin,
            ..Self::default()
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
    /// Lossless bit-exact 16-bit PCM storage for hydrated backed clips whose samples round-trip
    /// identically through `i16` (`clip.samples` stays empty while resident here, halving RAM).
    pub(crate) clip_pcm16: HashMap<u64, Vec<i16>>,
    /// Backing asset GUID for project clips whose PCM can be loaded lazily
    /// and freed on `UnloadAudioData()` or stream completion.
    pub(crate) clip_backings: HashMap<u64, String>,
    /// Number of stored clips with more than 2 channels (lets `update_source` skip clip-store
    /// scans when every loaded clip is mono or stereo).
    pub(crate) multichannel_clips: usize,
}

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
    pub(crate) fn add_clip_replacing(
        &mut self,
        handle: u64,
        clip: Clip,
    ) -> (Option<Clip>, Option<Vec<i16>>) {
        self.clip_backings.remove(&handle);
        let old_pcm16 = self.clip_pcm16.remove(&handle);
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16)
    }

    pub fn add_clip_pcm(&mut self, handle: u64, clip: Clip, pcm: PreparedClipPcm) {
        let _ = self.add_clip_pcm_replacing(handle, clip, pcm);
    }

    pub(crate) fn add_clip_pcm_replacing(
        &mut self,
        handle: u64,
        mut clip: Clip,
        pcm: PreparedClipPcm,
    ) -> (Option<Clip>, Option<Vec<i16>>) {
        self.clip_backings.remove(&handle);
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
        (old_clip, old_pcm16)
    }

    pub fn add_backed_clip(&mut self, handle: u64, clip: Clip, backing: String) {
        let _ = self.add_backed_clip_replacing(handle, clip, backing);
    }

    pub(crate) fn add_backed_clip_replacing(
        &mut self,
        handle: u64,
        clip: Clip,
        backing: String,
    ) -> (Option<Clip>, Option<Vec<i16>>) {
        let old_pcm16 = self.clip_pcm16.remove(&handle);
        self.clip_backings.insert(handle, backing);
        let old_clip = self.insert_clip_tracked(handle, clip);
        (old_clip, old_pcm16)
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
        (self.clips.len(), f32_bytes + i16_bytes)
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
    ) -> (Option<Clip>, Option<Vec<i16>>, Option<String>) {
        let backing = self.clip_backings.remove(&handle);
        let pcm16 = self.clip_pcm16.remove(&handle);
        let clip = self.clips.remove(&handle);
        if clip.as_ref().is_some_and(|c| c.channels > 2) {
            self.multichannel_clips = self.multichannel_clips.saturating_sub(1);
        }
        (clip, pcm16, backing)
    }

    pub fn clip_backing_if_unloaded(&self, handle: u64) -> Option<String> {
        let clip = self.clips.get(&handle)?;
        let has_pcm16 = self.clip_pcm16.get(&handle).is_some_and(|s| !s.is_empty());
        if clip.stream || !clip.samples.is_empty() || has_pcm16 || clip.frames == 0 {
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
        if !clip.samples.is_empty() || has_pcm16 {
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

    pub fn unload_clip_samples_unchecked(
        &mut self,
        handle: u64,
    ) -> (bool, Option<PreparedClipPcm>) {
        if !self.clip_backings.contains_key(&handle) {
            return (false, None);
        }
        let Some(clip) = self.clips.get_mut(&handle) else {
            return (false, None);
        };
        if !clip.samples.is_empty() {
            let old = std::mem::take(&mut clip.samples);
            return (true, Some(PreparedClipPcm::F32(old)));
        }
        if let Some(old) = self.clip_pcm16.remove(&handle) {
            return (true, Some(PreparedClipPcm::I16(old)));
        }
        (true, None)
    }

    /// Read-only `GetData` under a shared read lock (concurrent with the audio render thread).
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
        if clip.stream {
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
    ) {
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

    pub(super) fn frame(&self, i: u64, channels: usize) -> (f32, f32) {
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

    /// Convenience wrapper around [`Self::set_clip_pcm`] that prepares PCM and installs it.
    pub fn set_clip_samples(&mut self, handle: u64, samples: Vec<f32>) -> bool {
        self.set_clip_pcm(handle, prepare_clip_pcm(samples)).0
    }

    /// Releases the decoded PCM buffer of a backed clip when no active voice is playing it.
    /// Returns `(unloaded, freed_pcm)` so callers can drop the freed buffer outside the mixer lock.
    pub fn unload_clip_samples(&mut self, handle: u64) -> (bool, Option<PreparedClipPcm>) {
        if self.is_clip_in_use(handle) {
            return (false, None);
        }
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .unload_clip_samples_unchecked(handle)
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
            self.clip_store
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clip_data_read(handle, offset, data)
        }
    }
}
